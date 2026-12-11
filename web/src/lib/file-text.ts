// 知识库「从文件导入」：在浏览器里把文件解析成纯文本，原文件不上传。
// 本模块只被 kb-add 页面动态 import；PDF / Word / Excel 解析库再按类型懒加载，都不进主包。

export const MAX_FILE_BYTES = 20 << 20;
export const ACCEPT = ".md,.markdown,.txt,.csv,.json,.log,.html,.htm,.pdf,.docx,.xlsx";

export class ImportError extends Error {}

const ext = (name: string) => name.slice(name.lastIndexOf(".") + 1).toLowerCase();

/** UTF-8 解不了就按 GB18030 解（Windows 中文 Excel 导出的 CSV 常见） */
function decode(buf: ArrayBuffer) {
  try { return new TextDecoder("utf-8", { fatal: true }).decode(buf); } catch { return new TextDecoder("gb18030").decode(buf); }
}

/** 只取文字：DOMParser 生成的是惰性文档，脚本不会执行、资源不会加载，也不插进页面 */
function htmlText(html: string) {
  const doc = new DOMParser().parseFromString(html, "text/html");
  doc.querySelectorAll("script, style, noscript, template").forEach((n) => n.remove());
  // textContent 不分段：块级元素后补换行
  doc.querySelectorAll("p, div, li, tr, br, pre, blockquote, section, article, h1, h2, h3, h4, h5, h6").forEach((n) => n.after("\n"));
  return (doc.body?.textContent ?? "").replace(/[ \t]+\n/g, "\n").replace(/\n{3,}/g, "\n\n").trim();
}

async function pdfText(file: File, signal: AbortSignal, onProgress: (s: string) => void) {
  const [pdfjs, worker] = await Promise.all([import("pdfjs-dist"), import("pdfjs-dist/build/pdf.worker.min.mjs?url")]);
  pdfjs.GlobalWorkerOptions.workerSrc = worker.default;
  // cMapUrl：vite.config 的 pdfjsCmaps 把 CMap 拷到站内，非内嵌中文字体才能还原文字
  const task = pdfjs.getDocument({ data: new Uint8Array(await file.arrayBuffer()), cMapUrl: `${import.meta.env.BASE_URL}pdfjs/cmaps/`, useWasm: false });
  const abort = () => void task.destroy();
  signal.addEventListener("abort", abort);
  try {
    const doc = await task.promise;
    const pages: string[] = [];
    for (let i = 1; i <= doc.numPages; i++) {
      if (signal.aborted) throw new DOMException("aborted", "AbortError");
      onProgress(`第 ${i} / ${doc.numPages} 页`);
      const tc = await (await doc.getPage(i)).getTextContent();
      pages.push(tc.items.map((it) => ("str" in it ? it.str + (it.hasEOL ? "\n" : "") : "")).join("").trim());
    }
    // 部分 PDF（如 Chrome 打印）把「一」「二」映射到康熙部首码位，按兼容分解还原；只动这一段，不碰全角标点
    const text = pages.filter(Boolean).join("\n\n").replace(/[\u2F00-\u2FDF]/g, (c) => c.normalize("NFKC"));
    if (!text.trim()) throw new ImportError("这个 PDF 没有可提取的文字（可能是扫描件）");
    return text;
  } finally {
    signal.removeEventListener("abort", abort);
    void task.destroy();
  }
}

async function docxText(file: File) {
  const { default: mammoth } = await import("mammoth");
  return (await mammoth.extractRawText({ arrayBuffer: await file.arrayBuffer() })).value.replace(/\n{3,}/g, "\n\n").trim();
}

const cell = (v: unknown) => (v == null ? "" : v instanceof Date ? v.toISOString().slice(0, 10) : String(v)).replace(/\|/g, "\\|").replace(/\r?\n/g, " ");

/** 每个工作表转成 Markdown 表格，第一行当表头 */
async function xlsxText(file: File) {
  const { default: readXlsxFile } = await import("read-excel-file/browser");
  const sheets = await readXlsxFile(file);
  return sheets.map(({ sheet, data }) => {
    const rows = data.filter((r) => r.some((v) => v != null && v !== ""));
    if (!rows.length) return `## ${sheet}\n\n（空）`;
    const width = Math.max(...rows.map((r) => r.length));
    const line = (r: unknown[]) => `| ${Array.from({ length: width }, (_, i) => cell(r[i])).join(" | ")} |`;
    return [`## ${sheet}`, "", line(rows[0]), `|${" --- |".repeat(width)}`, ...rows.slice(1).map(line)].join("\n");
  }).join("\n\n");
}

/** 解析单个文件为纯文本；不支持或解析不出文字时抛 ImportError（文案直接给用户看） */
export async function fileToText(file: File, signal: AbortSignal, onProgress: (s: string) => void = () => {}): Promise<string> {
  if (file.size > MAX_FILE_BYTES) throw new ImportError(`${file.name} 超过 20MB，不能导入`);
  const e = ext(file.name);
  if (e === "doc") throw new ImportError("不支持旧版 Word（.doc），请在 Word 里另存为 .docx 再导入");
  if (e === "xls") throw new ImportError("不支持旧版 Excel（.xls），请另存为 .xlsx 或导出 CSV 再导入");
  if (["md", "markdown", "txt", "csv", "json", "log"].includes(e)) return decode(await file.arrayBuffer());
  if (e === "html" || e === "htm") return htmlText(decode(await file.arrayBuffer()));
  if (e === "pdf") return pdfText(file, signal, onProgress);
  if (e === "docx") return docxText(file);
  if (e === "xlsx") return xlsxText(file);
  throw new ImportError(`不支持 .${e} 文件；可导入 md、txt、csv、json、log、html、pdf、docx、xlsx`);
}

export const MAX_CONTENT_BYTES = 256 << 10;
export const byteLen = (s: string) => new TextEncoder().encode(s).length;

/** 按 UTF-8 字节截断到 256KiB，不切坏多字节字符 */
export function clip(s: string): [string, boolean] {
  const b = new TextEncoder().encode(s);
  if (b.length <= MAX_CONTENT_BYTES) return [s, false];
  return [new TextDecoder().decode(b.slice(0, MAX_CONTENT_BYTES)).replace(/\uFFFD$/, ""), true];
}
