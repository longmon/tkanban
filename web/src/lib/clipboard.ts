/** 写剪贴板，成功返回 true；非安全上下文（http 内网）没有 clipboard API 时退回 execCommand */
export async function writeClipboard(text: string) {
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch {
    const active = document.activeElement;
    const textarea = Object.assign(document.createElement("textarea"), { value: text, readOnly: true });
    textarea.style.cssText = "position:fixed;top:0;left:0;opacity:0";
    // 在模态对话框内保留焦点，避免被焦点约束拦住选区。
    (active?.closest("[role=dialog]") ?? document.body).append(textarea);
    try {
      textarea.select();
      return document.execCommand("copy");
    } catch {
      return false;
    } finally {
      textarea.remove();
      if (active instanceof HTMLElement && active !== document.activeElement) active.focus({ preventScroll: true });
    }
  }
}
