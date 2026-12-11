//! 页面 / 事项的 AI token 消耗（0024 token_usage）。
//! 写入：发布页面、改页面、改事项状态、改任务时请求体可带 `usage: [...]`，随主操作同一事务写入，权限即主操作的权限。
//! 读取：页面详情（view）与事项详情返回 `usage` 汇总；列表接口不带。

use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection, PgPool};
use uuid::Uuid;

use crate::{
    error::{AppError, AppResult},
    util::new_id,
};

/// 单行单项上限（与 0024 的 CHECK 一致）
pub const MAX_TOKENS: u64 = 10_000_000_000;
/// 一次最多几行（每个模型一行）
pub const MAX_ENTRIES: usize = 8;

#[derive(Deserialize, Debug)]
pub struct Entry {
    /// measured / estimated
    pub source: String,
    /// claude-code / unknown，缺省 unknown
    pub client: Option<String>,
    pub model: Option<String>,
    pub input_tokens: u64,
    pub output_tokens: u64,
    #[serde(default)]
    pub cache_read_tokens: u64,
    #[serde(default)]
    pub cache_creation_tokens: u64,
}

/// 校验；None 或空数组 → 不写
pub fn check(v: Option<&[Entry]>) -> AppResult<()> {
    let Some(v) = v else { return Ok(()) };
    let bad = |r: &str| Err(AppError::field("usage", r));
    if v.len() > MAX_ENTRIES {
        return bad(&format!("最多 {MAX_ENTRIES} 项"));
    }
    for e in v {
        if !matches!(e.source.as_str(), "measured" | "estimated") {
            return bad("source 取值必须是 measured/estimated");
        }
        if !matches!(e.client.as_deref(), None | Some("claude-code" | "unknown")) {
            return bad("client 取值必须是 claude-code/unknown");
        }
        if e.model.as_deref().is_some_and(|m| m.trim().is_empty() || m.chars().count() > 100) {
            return bad("model 长度 1..100");
        }
        if [e.input_tokens, e.output_tokens, e.cache_read_tokens, e.cache_creation_tokens].iter().any(|n| *n > MAX_TOKENS) {
            return bad("token 数超出上限（单项 ≤ 100 亿）");
        }
    }
    Ok(())
}

/// 写入（调用方先 check）；项目取页面所在项目
pub async fn insert(db: &mut PgConnection, org_id: Uuid, page_id: Uuid, v: Option<&[Entry]>, user: Uuid, pat: Option<Uuid>) -> AppResult<()> {
    for e in v.unwrap_or_default() {
        sqlx::query(
            "INSERT INTO token_usage (id, org_id, project_id, page_id, source, client, model, input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens, created_by, via_token)
             SELECT $1, p.org_id, p.project_id, p.id, $4, $5, $6, $7, $8, $9, $10, $11, $12 FROM pages p WHERE p.org_id = $2 AND p.id = $3",
        )
        .bind(new_id())
        .bind(org_id)
        .bind(page_id)
        .bind(&e.source)
        .bind(e.client.as_deref().unwrap_or("unknown"))
        .bind(e.model.as_deref().map(str::trim))
        .bind(e.input_tokens as i64)
        .bind(e.output_tokens as i64)
        .bind(e.cache_read_tokens as i64)
        .bind(e.cache_creation_tokens as i64)
        .bind(user)
        .bind(pat)
        .execute(&mut *db)
        .await?;
    }
    Ok(())
}

#[derive(FromRow)]
struct Row {
    source: String,
    model: Option<String>,
    input: i64,
    output: i64,
    cache_read: i64,
    cache_creation: i64,
}

fn nums(i: i64, o: i64, r: i64, c: i64) -> Value {
    json!({ "input_tokens": i, "output_tokens": o, "cache_read_tokens": r, "cache_creation_tokens": c })
}

/// 汇总：页面 = page_id 自身；事项再加上它的未删除关联页面（requirement_links 主键前缀探测 + pages 主键）。
/// 同一页面可挂多个事项，各事项各算一次；IN 语义下同一事项内每行只计一次。没有记录返回 null
pub async fn summary(db: &PgPool, org_id: Uuid, page_id: Uuid) -> AppResult<Value> {
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT source, model, sum(input_tokens)::bigint AS input, sum(output_tokens)::bigint AS output,
                sum(cache_read_tokens)::bigint AS cache_read, sum(cache_creation_tokens)::bigint AS cache_creation
           FROM token_usage
          WHERE org_id = $1 AND (page_id = $2 OR page_id IN (
                SELECT l.linked_page_id FROM requirement_links l
                  JOIN pages p ON p.org_id = l.org_id AND p.id = l.linked_page_id AND p.deleted_at IS NULL
                 WHERE l.page_id = $2))
          GROUP BY source, model ORDER BY source, model",
    )
    .bind(org_id)
    .bind(page_id)
    .fetch_all(db)
    .await?;
    Ok(fold(&rows))
}

fn fold(rows: &[Row]) -> Value {
    if rows.is_empty() {
        return Value::Null;
    }
    let mut total = [0i64; 4];
    let mut by_src = [[0i64; 4]; 2];
    let mut seen = [false; 2];
    for r in rows {
        let n = [r.input, r.output, r.cache_read, r.cache_creation];
        let s = usize::from(r.source == "estimated");
        seen[s] = true;
        for k in 0..4 {
            total[k] += n[k];
            by_src[s][k] += n[k];
        }
    }
    let src = |s: usize| if seen[s] { nums(by_src[s][0], by_src[s][1], by_src[s][2], by_src[s][3]) } else { Value::Null };
    let mut out = nums(total[0], total[1], total[2], total[3]);
    out["measured"] = src(0);
    out["estimated"] = src(1);
    out["models"] = rows
        .iter()
        .map(|r| {
            let mut m = nums(r.input, r.output, r.cache_read, r.cache_creation);
            m["model"] = json!(r.model);
            m["source"] = json!(r.source);
            m
        })
        .collect();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(src: &str, n: u64) -> Entry {
        Entry { source: src.into(), client: None, model: Some("m".into()), input_tokens: n, output_tokens: 1, cache_read_tokens: 0, cache_creation_tokens: 0 }
    }

    #[test]
    fn check_bounds() {
        assert!(check(None).is_ok());
        assert!(check(Some(&[e("measured", MAX_TOKENS)])).is_ok());
        assert!(check(Some(&[e("measured", MAX_TOKENS + 1)])).is_err());
        assert!(check(Some(&[e("guess", 1)])).is_err());
        let many: Vec<Entry> = (0..=MAX_ENTRIES).map(|_| e("estimated", 1)).collect();
        assert!(check(Some(&many)).is_err());
        assert!(serde_json::from_value::<Entry>(json!({ "source": "measured", "input_tokens": -1, "output_tokens": 0 })).is_err());
    }

    #[test]
    fn fold_totals() {
        assert!(fold(&[]).is_null());
        let r = |s: &str, m: &str, i| Row { source: s.into(), model: Some(m.into()), input: i, output: 2, cache_read: 3, cache_creation: 4 };
        let v = fold(&[r("measured", "a", 10), r("measured", "b", 5), r("estimated", "a", 1)]);
        assert_eq!(v["input_tokens"], 16);
        assert_eq!(v["output_tokens"], 6);
        assert_eq!(v["measured"]["input_tokens"], 15);
        assert_eq!(v["estimated"]["cache_read_tokens"], 3);
        assert_eq!(v["models"].as_array().unwrap().len(), 3);
        assert!(fold(&[r("measured", "a", 1)])["estimated"].is_null());
    }
}
