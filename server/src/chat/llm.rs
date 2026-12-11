//! 对话用的大模型调用：多轮 + tool use + 流式，挂在 kb::Provider 上（两种协议都支持），复用 kb 的 Llm 配置、redact、http_client。
//! kb 的提炼路径（kb::call）不受影响。
//! - Anthropic：POST /v1/messages，stream=true，tools；助手回合的 content 块原样保存（含 thinking 块与签名），下一轮原样带回。
//! - OpenAI 兼容：POST /v1/chat/completions，tools（function calling）；stream 配置为 off 时走非流式，其余流式。
use serde_json::{Value, json};

use crate::kb::{Llm, Provider, redact};

const MAX_TOKENS: u32 = 4000;
/// 单次调用上报用量的上限（R1）：用量来自模型服务的响应，组织自带的服务可以造假。
/// input 不超过 200 万（远大于实际会发的上下文：12 轮历史 + 工具结果），output 不超过请求的 max_tokens
pub const INPUT_CAP: u64 = 2_000_000;
/// 流式读取的空闲超时（R2）：这么久没有新数据就中断，防慢速模型服务长时间占着并发名额
pub const STREAM_IDLE: std::time::Duration = std::time::Duration::from_secs(60);

/// 截断上报的用量
pub fn clamp_usage(input: u64, output: u64) -> (u64, u64) {
    (input.min(INPUT_CAP), output.min(MAX_TOKENS as u64))
}
/// 单次回复累计上限（文本 + 工具参数），超出中止
const STREAM_MAX: usize = 256 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    User,
    Assistant,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Part {
    Text(String),
    ToolUse { id: String, name: String, input: Value },
    ToolResult { id: String, content: String, is_error: bool },
}

/// 与协议无关的一条消息。raw：Anthropic 助手回合的原始 content 数组（含 thinking），有就原样发回
#[derive(Clone, Debug)]
pub struct Msg {
    pub role: Role,
    pub parts: Vec<Part>,
    pub raw: Option<Value>,
}

impl Msg {
    pub fn user(text: &str) -> Msg {
        Msg { role: Role::User, parts: vec![Part::Text(text.to_string())], raw: None }
    }
    pub fn text(&self) -> String {
        self.parts.iter().filter_map(|p| if let Part::Text(t) = p { Some(t.as_str()) } else { None }).collect()
    }
    pub fn tool_uses(&self) -> Vec<(String, String, Value)> {
        self.parts.iter().filter_map(|p| if let Part::ToolUse { id, name, input } = p { Some((id.clone(), name.clone(), input.clone())) } else { None }).collect()
    }
    /// 是不是用户发的文字（而不是工具结果）：会话按它切分「轮」
    pub fn is_user_text(&self) -> bool {
        self.role == Role::User && self.parts.iter().all(|p| matches!(p, Part::Text(_)))
    }
}

pub struct ToolDef {
    pub name: &'static str,
    pub description: &'static str,
    pub schema: Value,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stop {
    End,
    ToolUse,
    MaxTokens,
    Refusal,
}

#[derive(Debug)]
pub struct Reply {
    pub msg: Msg,
    pub stop: Stop,
    pub input_tokens: u64,
    pub output_tokens: u64,
}

// ---------------------------------------------------------------- 请求体

pub fn anthropic_body(llm: &Llm<'_>, system: &str, tools: &[ToolDef], msgs: &[Msg]) -> Value {
    let messages: Vec<Value> = msgs
        .iter()
        .map(|m| {
            let content = m.raw.clone().unwrap_or_else(|| {
                Value::Array(
                    m.parts
                        .iter()
                        .map(|p| match p {
                            Part::Text(t) => json!({ "type": "text", "text": t }),
                            Part::ToolUse { id, name, input } => json!({ "type": "tool_use", "id": id, "name": name, "input": input }),
                            Part::ToolResult { id, content, is_error } => json!({ "type": "tool_result", "tool_use_id": id, "content": content, "is_error": is_error }),
                        })
                        .collect(),
                )
            });
            json!({ "role": if m.role == Role::User { "user" } else { "assistant" }, "content": content })
        })
        .collect();
    json!({
        "model": llm.model,
        "max_tokens": MAX_TOKENS,
        "system": system,
        "messages": messages,
        "tools": tools.iter().map(|t| json!({ "name": t.name, "description": t.description, "input_schema": t.schema })).collect::<Vec<_>>(),
        "output_config": { "effort": llm.effort },
        "fallbacks": "default",
        "stream": true,
    })
}

pub fn openai_body(llm: &Llm<'_>, system: &str, tools: &[ToolDef], msgs: &[Msg], stream: bool) -> Value {
    let mut messages = vec![json!({ "role": "system", "content": system })];
    for m in msgs {
        match m.role {
            Role::Assistant => {
                let calls: Vec<Value> = m
                    .tool_uses()
                    .into_iter()
                    .map(|(id, name, input)| json!({ "id": id, "type": "function", "function": { "name": name, "arguments": input.to_string() } }))
                    .collect();
                let mut a = json!({ "role": "assistant", "content": m.text() });
                if !calls.is_empty() {
                    a["tool_calls"] = calls.into();
                }
                messages.push(a);
            }
            Role::User => {
                for p in &m.parts {
                    messages.push(match p {
                        Part::ToolResult { id, content, .. } => json!({ "role": "tool", "tool_call_id": id, "content": content }),
                        Part::Text(t) => json!({ "role": "user", "content": t }),
                        Part::ToolUse { .. } => continue,
                    });
                }
            }
        }
    }
    let mut b = json!({
        "model": llm.model,
        "messages": messages,
        "max_tokens": MAX_TOKENS,
        "tools": tools.iter().map(|t| json!({ "type": "function", "function": { "name": t.name, "description": t.description, "parameters": t.schema } })).collect::<Vec<_>>(),
    });
    if stream {
        b["stream"] = true.into();
        b["stream_options"] = json!({ "include_usage": true });
    }
    b
}

// ---------------------------------------------------------------- 流式累积（纯逻辑，便于测试）

/// Anthropic SSE：按 index 累积 content 块（text / thinking / tool_use 的 partial_json / 其他块原样）
#[derive(Default)]
pub struct AnthropicAcc {
    blocks: Vec<Value>,
    json_bufs: Vec<String>,
    stop: Option<String>,
    input_tokens: u64,
    output_tokens: u64,
    size: usize,
    done: bool,
}

impl AnthropicAcc {
    /// 喂一个 data JSON；返回新增的可见文本（给流式显示）
    pub fn event(&mut self, v: &Value) -> Result<String, String> {
        let idx = v["index"].as_u64().unwrap_or(0) as usize;
        match v["type"].as_str().unwrap_or("") {
            "message_start" => {
                let u = &v["message"]["usage"];
                self.input_tokens = u["input_tokens"].as_u64().unwrap_or(0).saturating_add(u["cache_read_input_tokens"].as_u64().unwrap_or(0)).saturating_add(u["cache_creation_input_tokens"].as_u64().unwrap_or(0));
                self.output_tokens = u["output_tokens"].as_u64().unwrap_or(0);
            }
            "content_block_start" => {
                while self.blocks.len() <= idx {
                    self.blocks.push(Value::Null);
                    self.json_bufs.push(String::new());
                }
                self.blocks[idx] = v["content_block"].clone();
            }
            "content_block_delta" => {
                let Some(b) = self.blocks.get_mut(idx) else { return Ok(String::new()) };
                let d = &v["delta"];
                let piece = d["text"].as_str().or(d["thinking"].as_str()).or(d["partial_json"].as_str()).unwrap_or("");
                self.size += piece.len();
                if self.size > STREAM_MAX {
                    return Err(format!("输出超过 {} KB 上限，已中止", STREAM_MAX / 1024));
                }
                match d["type"].as_str().unwrap_or("") {
                    "text_delta" => {
                        let t = b["text"].as_str().unwrap_or("").to_string() + piece;
                        b["text"] = t.into();
                        return Ok(piece.to_string());
                    }
                    "thinking_delta" => {
                        let t = b["thinking"].as_str().unwrap_or("").to_string() + piece;
                        b["thinking"] = t.into();
                    }
                    "signature_delta" => b["signature"] = d["signature"].clone(),
                    "input_json_delta" => self.json_bufs[idx] += piece,
                    _ => {}
                }
            }
            "content_block_stop" => {
                if let Some(b) = self.blocks.get_mut(idx)
                    && b["type"] == "tool_use"
                {
                    let s = self.json_bufs[idx].trim();
                    // 没有参数的工具 partial_json 为空
                    b["input"] = if s.is_empty() { json!({}) } else { serde_json::from_str(s).map_err(|_| "工具参数不是合法 JSON".to_string())? };
                }
            }
            "message_delta" => {
                if let Some(s) = v["delta"]["stop_reason"].as_str() {
                    self.stop = Some(s.to_string());
                }
                if let Some(n) = v["usage"]["output_tokens"].as_u64() {
                    self.output_tokens = n;
                }
            }
            "message_stop" => self.done = true,
            "error" => return Err(format!("模型服务出错: {}", v["error"]["message"].as_str().unwrap_or("未知错误"))),
            _ => {}
        }
        Ok(String::new())
    }

    pub fn finish(self) -> Result<Reply, String> {
        if !self.done && self.stop.is_none() {
            return Err("流式响应未正常结束".into());
        }
        let raw: Vec<Value> = self.blocks.into_iter().filter(|b| !b.is_null()).collect();
        let parts = parts_of(&raw);
        let stop = stop_of(self.stop.as_deref());
        let (input_tokens, output_tokens) = clamp_usage(self.input_tokens, self.output_tokens);
        Ok(Reply { msg: Msg { role: Role::Assistant, parts, raw: Some(Value::Array(raw)) }, stop, input_tokens, output_tokens })
    }
}

fn parts_of(content: &[Value]) -> Vec<Part> {
    content
        .iter()
        .filter_map(|b| match b["type"].as_str() {
            Some("text") => Some(Part::Text(b["text"].as_str().unwrap_or("").to_string())),
            Some("tool_use") => Some(Part::ToolUse { id: b["id"].as_str().unwrap_or("").into(), name: b["name"].as_str().unwrap_or("").into(), input: b["input"].clone() }),
            _ => None,
        })
        .collect()
}

fn stop_of(s: Option<&str>) -> Stop {
    match s {
        Some("tool_use" | "tool_calls") => Stop::ToolUse,
        Some("max_tokens" | "length") => Stop::MaxTokens,
        Some("refusal" | "content_filter") => Stop::Refusal,
        _ => Stop::End,
    }
}

/// OpenAI 兼容 SSE：content 增量 + tool_calls 按 index 累积
#[derive(Default)]
pub struct OpenAiAcc {
    text: String,
    calls: Vec<(String, String, String)>,
    finish: Option<String>,
    input_tokens: u64,
    output_tokens: u64,
    done: bool,
}

impl OpenAiAcc {
    pub fn event(&mut self, v: &Value) -> Result<String, String> {
        if !v["error"].is_null() {
            return Err(format!("模型服务出错: {}", v["error"]["message"].as_str().unwrap_or("未知错误")));
        }
        if let Some(u) = v.get("usage").filter(|u| u.is_object()) {
            self.input_tokens = u["prompt_tokens"].as_u64().unwrap_or(0);
            self.output_tokens = u["completion_tokens"].as_u64().unwrap_or(0);
        }
        let c = &v["choices"][0];
        let piece = c["delta"]["content"].as_str().unwrap_or("").to_string();
        self.text += &piece;
        for tc in c["delta"]["tool_calls"].as_array().into_iter().flatten() {
            let i = tc["index"].as_u64().unwrap_or(0) as usize;
            while self.calls.len() <= i {
                self.calls.push(Default::default());
            }
            let e = &mut self.calls[i];
            if let Some(id) = tc["id"].as_str() {
                e.0 = id.to_string();
            }
            e.1 += tc["function"]["name"].as_str().unwrap_or("");
            e.2 += tc["function"]["arguments"].as_str().unwrap_or("");
        }
        if let Some(f) = c["finish_reason"].as_str() {
            self.finish = Some(f.to_string());
        }
        if self.text.len() + self.calls.iter().map(|c| c.2.len()).sum::<usize>() > STREAM_MAX {
            return Err(format!("输出超过 {} KB 上限，已中止", STREAM_MAX / 1024));
        }
        Ok(piece)
    }

    /// 非流式响应体（choices[0].message）
    pub fn whole(v: &Value) -> Result<Reply, String> {
        let mut a = OpenAiAcc::default();
        let m = &v["choices"][0]["message"];
        a.text = m["content"].as_str().unwrap_or("").to_string();
        for tc in m["tool_calls"].as_array().into_iter().flatten() {
            a.calls.push((tc["id"].as_str().unwrap_or("").into(), tc["function"]["name"].as_str().unwrap_or("").into(), tc["function"]["arguments"].as_str().unwrap_or("").into()));
        }
        a.finish = v["choices"][0]["finish_reason"].as_str().map(str::to_string);
        a.input_tokens = v["usage"]["prompt_tokens"].as_u64().unwrap_or(0);
        a.output_tokens = v["usage"]["completion_tokens"].as_u64().unwrap_or(0);
        a.done = true;
        a.finish()
    }

    pub fn finish(self) -> Result<Reply, String> {
        if !self.done && self.finish.is_none() {
            return Err("流式响应未正常结束".into());
        }
        let mut parts = vec![];
        if !self.text.is_empty() {
            parts.push(Part::Text(self.text));
        }
        for (i, (id, name, args)) in self.calls.into_iter().enumerate() {
            let input = if args.trim().is_empty() { json!({}) } else { serde_json::from_str(&args).map_err(|_| "工具参数不是合法 JSON".to_string())? };
            parts.push(Part::ToolUse { id: if id.is_empty() { format!("call_{i}") } else { id }, name, input });
        }
        let mut stop = stop_of(self.finish.as_deref());
        // 有的网关 finish_reason 给 stop 但带了 tool_calls
        if stop == Stop::End && parts.iter().any(|p| matches!(p, Part::ToolUse { .. })) {
            stop = Stop::ToolUse;
        }
        let (input_tokens, output_tokens) = clamp_usage(self.input_tokens, self.output_tokens);
        Ok(Reply { msg: Msg { role: Role::Assistant, parts, raw: None }, stop, input_tokens, output_tokens })
    }
}

// ---------------------------------------------------------------- 调用

enum Acc {
    A(AnthropicAcc),
    O(OpenAiAcc),
}

impl Acc {
    fn event(&mut self, v: &Value) -> Result<String, String> {
        match self {
            Acc::A(a) => a.event(v),
            Acc::O(o) => {
                // [DONE] 在 read_lines 里处理
                o.event(v)
            }
        }
    }
    fn finish(self) -> Result<Reply, String> {
        match self {
            Acc::A(a) => a.finish(),
            Acc::O(o) => o.finish(),
        }
    }
}

impl Provider {
    /// 一次多轮对话请求（模型可能返回 tool_use，由调用方执行工具后再调）。on_text 收到可见文本增量。
    /// 错误信息已脱敏（不含 key）
    pub async fn chat(
        self,
        client: &reqwest::Client,
        llm: &Llm<'_>,
        system: &str,
        tools: &[ToolDef],
        msgs: &[Msg],
        on_text: &mut (dyn FnMut(&str) + Send),
    ) -> Result<Reply, String> {
        self.chat_raw(client, llm, system, tools, msgs, on_text, STREAM_IDLE).await.map_err(|e| redact(&e, llm.key))
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn chat_raw(
        self,
        client: &reqwest::Client,
        llm: &Llm<'_>,
        system: &str,
        tools: &[ToolDef],
        msgs: &[Msg],
        on_text: &mut (dyn FnMut(&str) + Send),
        idle: std::time::Duration,
    ) -> Result<Reply, String> {
        let url = self.url(llm.base_url);
        let stream = self == Provider::Anthropic || llm.stream != "off";
        let req = match self {
            Provider::Anthropic => client
                .post(&url)
                .header("x-api-key", llm.key)
                .header("anthropic-version", "2026-10-21")
                .header("anthropic-beta", "server-side-fallback-2026-07-01")
                .json(&anthropic_body(llm, system, tools, msgs)),
            Provider::OpenAi => client.post(&url).bearer_auth(llm.key).json(&openai_body(llm, system, tools, msgs, stream)),
        };
        let mut res = req.send().await.map_err(|e| format!("网络错误: {e}"))?;
        let status = res.status().as_u16();
        if status != 200 {
            let body = res.text().await.unwrap_or_default();
            let v: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
            let msg = v["error"]["message"].as_str().map(str::to_string).unwrap_or_else(|| body.chars().take(300).collect());
            return Err(format!("HTTP {status}: {}", msg.chars().take(300).collect::<String>()));
        }
        if !stream {
            let v: Value = res.json().await.map_err(|e| format!("读取响应失败: {e}"))?;
            let r = OpenAiAcc::whole(&v)?;
            on_text(&r.msg.text());
            return Ok(r);
        }
        let mut acc = if self == Provider::Anthropic { Acc::A(AnthropicAcc::default()) } else { Acc::O(OpenAiAcc::default()) };
        let mut buf: Vec<u8> = Vec::new();
        loop {
            let chunk = tokio::time::timeout(idle, res.chunk())
                .await
                .map_err(|_| format!("模型服务 {} 秒没有返回新数据，已中断", idle.as_secs()))?
                .map_err(|e| format!("读取流式响应失败: {e}"))?;
            let end = chunk.is_none();
            if let Some(b) = chunk {
                buf.extend_from_slice(&b);
            } else {
                buf.push(b'\n');
            }
            let mut start = 0;
            while let Some(i) = buf[start..].iter().position(|&c| c == b'\n') {
                let line = String::from_utf8_lossy(&buf[start..start + i]).trim_end_matches('\r').to_string();
                start += i + 1;
                let Some(data) = line.strip_prefix("data:").map(str::trim) else { continue };
                if data == "[DONE]" {
                    if let Acc::O(o) = &mut acc {
                        o.done = true;
                    }
                    continue;
                }
                let Ok(v) = serde_json::from_str::<Value>(data) else { continue };
                let piece = acc.event(&v)?;
                if !piece.is_empty() {
                    on_text(&piece);
                }
            }
            buf.drain(..start);
            if buf.len() > STREAM_MAX {
                return Err("流式响应单行过长，已中止".into());
            }
            if end {
                break;
            }
        }
        acc.finish()
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub fn llm<'a>(p: Provider, base: &'a str) -> Llm<'a> {
        Llm { provider: p, base_url: base, key: "sk-test-key-123456", model: "m", effort: "low", stream: "auto" }
    }

    /// Anthropic 流：先文本再 tool_use，带 thinking 块
    pub fn anthropic_tool_sse(tool: &str, input: &str) -> String {
        let ev = |v: Value| format!("event: x\ndata: {v}\n\n");
        [
            ev(json!({"type":"message_start","message":{"usage":{"input_tokens":100,"output_tokens":1}}})),
            ev(json!({"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":""}})),
            ev(json!({"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":"SIG"}})),
            ev(json!({"type":"content_block_stop","index":0})),
            ev(json!({"type":"content_block_start","index":1,"content_block":{"type":"text","text":""}})),
            ev(json!({"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"我查一下"}})),
            ev(json!({"type":"content_block_stop","index":1})),
            ev(json!({"type":"content_block_start","index":2,"content_block":{"type":"tool_use","id":"tu_1","name":tool,"input":{}}})),
            ev(json!({"type":"content_block_delta","index":2,"delta":{"type":"input_json_delta","partial_json":&input[..input.len() / 2]}})),
            ev(json!({"type":"content_block_delta","index":2,"delta":{"type":"input_json_delta","partial_json":&input[input.len() / 2..]}})),
            ev(json!({"type":"content_block_stop","index":2})),
            ev(json!({"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":20}})),
            ev(json!({"type":"message_stop"})),
        ]
        .concat()
    }

    pub fn anthropic_text_sse(text: &str) -> String {
        let ev = |v: Value| format!("data: {v}\n\n");
        [
            ev(json!({"type":"message_start","message":{"usage":{"input_tokens":50}}})),
            ev(json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}})),
            ev(json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":text}})),
            ev(json!({"type":"content_block_stop","index":0})),
            ev(json!({"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":10}})),
            ev(json!({"type":"message_stop"})),
        ]
        .concat()
    }

    fn feed_a(s: &str) -> (Reply, String) {
        let mut a = AnthropicAcc::default();
        let mut shown = String::new();
        for l in s.lines() {
            if let Some(d) = l.strip_prefix("data: ") {
                shown += &a.event(&serde_json::from_str(d).unwrap()).unwrap();
            }
        }
        (a.finish().unwrap(), shown)
    }

    #[test]
    fn anthropic_stream_with_tool_and_thinking() {
        let (r, shown) = feed_a(&anthropic_tool_sse("get_bug", r#"{"code":"BUG-3"}"#));
        assert_eq!(shown, "我查一下");
        assert_eq!(r.stop, Stop::ToolUse);
        assert_eq!((r.input_tokens, r.output_tokens), (100, 20));
        assert_eq!(r.msg.tool_uses(), vec![("tu_1".into(), "get_bug".into(), json!({"code":"BUG-3"}))]);
        // thinking 块与签名原样保留，下一轮原样发回
        let raw = r.msg.raw.clone().unwrap();
        assert_eq!(raw[0]["type"], "thinking");
        assert_eq!(raw[0]["signature"], "SIG");
        let body = anthropic_body(&llm(Provider::Anthropic, "x"), "sys", &[], &[Msg::user("hi"), r.msg]);
        assert_eq!(body["messages"][1]["content"][0]["signature"], "SIG");
        assert_eq!(body["messages"][0]["content"][0]["text"], "hi");
        assert_eq!(body["stream"], true);
    }

    #[test]
    fn anthropic_stream_errors() {
        let mut a = AnthropicAcc::default();
        assert!(a.event(&json!({"type":"error","error":{"message":"overloaded"}})).unwrap_err().contains("overloaded"));
        assert!(AnthropicAcc::default().finish().is_err(), "没有结束事件");
    }

    pub fn openai_tool_sse(tool: &str, args: &str) -> String {
        let ev = |v: Value| format!("data: {v}\n\n");
        [
            ev(json!({"choices":[{"delta":{"content":"好的"}}]})),
            ev(json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_a","function":{"name":tool,"arguments":&args[..3]}}]}}]})),
            ev(json!({"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":&args[3..]}}]}}]})),
            ev(json!({"choices":[{"delta":{},"finish_reason":"tool_calls"}]})),
            ev(json!({"choices":[],"usage":{"prompt_tokens":30,"completion_tokens":7}})),
            "data: [DONE]\n\n".to_string(),
        ]
        .concat()
    }

    #[test]
    fn openai_stream_with_tool_calls_and_body() {
        let mut o = OpenAiAcc::default();
        for l in openai_tool_sse("list_bugs", r#"{"status":"open"}"#).lines() {
            if let Some(d) = l.strip_prefix("data: ").filter(|d| *d != "[DONE]") {
                o.event(&serde_json::from_str(d).unwrap()).unwrap();
            }
        }
        let r = o.finish().unwrap();
        assert_eq!(r.stop, Stop::ToolUse);
        assert_eq!((r.input_tokens, r.output_tokens), (30, 7));
        assert_eq!(r.msg.tool_uses()[0], ("call_a".into(), "list_bugs".into(), json!({"status":"open"})));
        let res = Msg { role: Role::User, parts: vec![Part::ToolResult { id: "call_a".into(), content: "[]".into(), is_error: false }], raw: None };
        let b = openai_body(&llm(Provider::OpenAi, "x"), "sys", &[], &[Msg::user("q"), r.msg, res], true);
        assert_eq!(b["messages"][0]["role"], "system");
        assert_eq!(b["messages"][2]["tool_calls"][0]["function"]["name"], "list_bugs");
        assert_eq!(b["messages"][3]["role"], "tool");
        assert_eq!(b["stream_options"]["include_usage"], true);
    }

    /// R1：上报的用量被截断，不会溢出
    #[test]
    fn usage_is_clamped() {
        let mut a = AnthropicAcc::default();
        a.event(&json!({"type":"message_start","message":{"usage":{"input_tokens":u64::MAX,"cache_read_input_tokens":u64::MAX,"output_tokens":1}}})).unwrap();
        a.event(&json!({"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":u64::MAX}})).unwrap();
        let r = a.finish().unwrap();
        assert_eq!((r.input_tokens, r.output_tokens), (INPUT_CAP, MAX_TOKENS as u64));
        let r = OpenAiAcc::whole(&json!({"choices":[{"message":{"content":"x"},"finish_reason":"stop"}],"usage":{"prompt_tokens":9_000_000_000_000u64,"completion_tokens":5}})).unwrap();
        assert_eq!((r.input_tokens, r.output_tokens), (INPUT_CAP, 5));
    }

    #[test]
    fn openai_whole_response() {
        let r = OpenAiAcc::whole(&json!({"choices":[{"message":{"content":"hi"},"finish_reason":"stop"}],"usage":{"prompt_tokens":1,"completion_tokens":2}})).unwrap();
        assert_eq!((r.msg.text(), r.stop), ("hi".to_string(), Stop::End));
    }

    /// 本地 mock HTTP 服务：依次返回给定的 SSE 响应体，记录请求体
    pub async fn mock_llm(bodies: Vec<String>) -> (String, std::sync::Arc<std::sync::Mutex<Vec<Value>>>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let seen = std::sync::Arc::new(std::sync::Mutex::new(vec![]));
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        let s2 = seen.clone();
        tokio::spawn(async move {
            let mut bodies = bodies.into_iter();
            while let Ok((mut sock, _)) = l.accept().await {
                let mut buf = vec![];
                let mut tmp = [0u8; 8192];
                // 读到请求体完整
                loop {
                    let n = sock.read(&mut tmp).await.unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&tmp[..n]);
                    let s = String::from_utf8_lossy(&buf).to_string();
                    if let Some(h) = s.find("\r\n\r\n") {
                        let len = s[..h].lines().find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap_or(0))).unwrap_or(0);
                        if buf.len() >= h + 4 + len {
                            s2.lock().unwrap().push(serde_json::from_slice(&buf[h + 4..h + 4 + len]).unwrap_or(Value::Null));
                            break;
                        }
                    }
                }
                let body = bodies.next().unwrap_or_default();
                let resp = format!("HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len());
                let _ = sock.write_all(resp.as_bytes()).await;
            }
        });
        (format!("http://{addr}"), seen)
    }

    /// R2：流式响应发了一点就不动了 → 按空闲超时中断
    #[tokio::test]
    async fn stream_idle_timeout() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        tokio::spawn(async move {
            let (mut sock, _) = l.accept().await.unwrap();
            let mut buf = [0u8; 65536];
            let _ = sock.read(&mut buf).await;
            let head = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ntransfer-encoding: chunked\r\n\r\n";
            let first = "data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":1}}}\n\n";
            let _ = sock.write_all(format!("{head}{:x}\r\n{first}\r\n", first.len()).as_bytes()).await;
            tokio::time::sleep(std::time::Duration::from_secs(30)).await;
        });
        let t = std::time::Instant::now();
        let e = Provider::Anthropic
            .chat_raw(&crate::kb::http_client(), &llm(Provider::Anthropic, &base), "s", &[], &[Msg::user("hi")], &mut |_| {}, std::time::Duration::from_millis(300))
            .await
            .unwrap_err();
        assert!(e.contains("没有返回新数据"), "{e}");
        assert!(t.elapsed() < std::time::Duration::from_secs(5));
    }

    #[tokio::test]
    async fn chat_against_mock_both_providers() {
        let (base, seen) = mock_llm(vec![anthropic_text_sse("你好")]).await;
        let mut shown = String::new();
        let r = Provider::Anthropic.chat(&crate::kb::http_client(), &llm(Provider::Anthropic, &base), "s", &[], &[Msg::user("hi")], &mut |t| shown += t).await.unwrap();
        assert_eq!((r.msg.text(), shown.as_str()), ("你好".to_string(), "你好"));
        assert_eq!(seen.lock().unwrap()[0]["system"], "s");

        let (base, _) = mock_llm(vec![openai_tool_sse("my_todo", "{}  ")]).await;
        let r = Provider::OpenAi.chat(&crate::kb::http_client(), &llm(Provider::OpenAi, &base), "s", &[], &[Msg::user("hi")], &mut |_| {}).await.unwrap();
        assert_eq!(r.msg.tool_uses()[0].1, "my_todo");
    }
}
