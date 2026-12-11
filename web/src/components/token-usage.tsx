// 页面信息 / 事项信息里的「Token 消耗」一行：总输入 / 输出 / 缓存读写，标注实测或估算与模型；展开看分模型明细。没有数据不渲染
import type { TokenNums, TokenUsage } from "../types";

/** 1234 → 1,234；≥ 1 万用 k / M 缩写 */
export function fmtTokens(n: number): string {
  if (n >= 1e6) return `${(n / 1e6).toFixed(n >= 1e8 ? 0 : 1)}M`;
  if (n >= 1e4) return `${(n / 1e3).toFixed(n >= 1e5 ? 0 : 1)}k`;
  return n.toLocaleString("en-US");
}

const SRC = { measured: "实测", estimated: "估算" } as const;

const io = (n: TokenNums) => `输入 ${fmtTokens(n.input_tokens)} · 输出 ${fmtTokens(n.output_tokens)}`;
const cache = (n: TokenNums) => `缓存读 ${fmtTokens(n.cache_read_tokens)} / 写 ${fmtTokens(n.cache_creation_tokens)}`;

export function TokenUsageRow({ usage }: { usage?: TokenUsage | null }) {
  if (!usage) return null;
  const src = usage.measured && usage.estimated ? "实测 + 估算" : usage.measured ? "实测" : "估算";
  const models = [...new Set(usage.models.map((m) => m.model ?? "未知模型"))];
  const title = usage.models.map((m) => `${m.model ?? "未知模型"}（${SRC[m.source]}）：${io(m)} · ${cache(m)}`).join("\n");
  return (
    <>
      <dt>Token 消耗</dt>
      <dd data-token-usage="">
        <details className="group">
          <summary className="cursor-pointer list-none tabular-nums [&::-webkit-details-marker]:hidden" title={title}>
            <span className="block">{io(usage)}</span>
            <small className="block text-[12px] text-muted-foreground">{cache(usage)}</small>
            <small className="block truncate text-[12px] text-faint">{src} · {models.length > 1 ? `${models.length} 个模型，点开看明细` : models[0]}</small>
          </summary>
          <ul className="mt-1.5 grid gap-1 border-l pl-2.5 text-[12px] text-muted-foreground">
            {usage.models.map((m) => (
              <li key={`${m.source}-${m.model}`} className="tabular-nums">
                <span className="text-foreground">{m.model ?? "未知模型"}</span> <span className="text-faint">{SRC[m.source]}</span>
                <span className="block">{io(m)}</span>
                <span className="block">{cache(m)}</span>
              </li>
            ))}
          </ul>
        </details>
      </dd>
    </>
  );
}
