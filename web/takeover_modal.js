// @author kongweiguang
// 同账号显式接管确认弹窗与被接管断连提示纯辅助逻辑（全程 textContent，严禁 innerHTML 拼接防 XSS）。

/** 判断连接失败错误是否为被控端明确允许同账号接管的结构化冲突。 */
export function isTakeoverAllowedConflict(err) {
  return Boolean(err && typeof err === "object" && err.code === "takeover_conflict" && err.takeoverAllowed === true);
}

/** 生成被其他同账号设备接管后的安全纯文本提示（不暴露原始枚举调试串）。 */
export function formatTakenOverMessage(byClientName) {
  const name = String(byClientName || "").trim();
  return name
    ? `当前远控已被您的另一台设备「${name}」接管`
    : "当前远控已被您的另一台设备接管";
}

/**
 * 绑定同账号接管确认弹窗控制器（视觉复用 `modal-device-delete`）。
 *
 * 约束：点击确认时先清空待重试上下文并隐藏弹窗再回调 `onConfirm`，防止重复点击发出两次接管拨号。
 */
export function createTakeoverConfirmController({
  backdrop,
  form,
  holderEl,
  reasonEl,
  confirmBtn,
  cancelBtn,
  closeBtn,
  onConfirm,
}) {
  let pendingRetry = null;

  const close = () => {
    pendingRetry = null;
    if (backdrop) backdrop.hidden = true;
    if (holderEl) holderEl.textContent = "";
    if (reasonEl) {
      reasonEl.textContent = "";
      reasonEl.hidden = true;
    }
  };

  const open = ({ holderName, reason, retryOpts }) => {
    if (!backdrop) return false;
    pendingRetry = retryOpts || null;
    const displayHolder = String(holderName || "").trim() || "另一台同账号设备";
    if (holderEl) holderEl.textContent = displayHolder;
    const safeReason = String(reason || "").trim();
    if (reasonEl) {
      reasonEl.textContent = safeReason;
      reasonEl.hidden = !safeReason;
    }
    backdrop.hidden = false;
    confirmBtn?.focus?.();
    return true;
  };

  const isOpen = () => Boolean(backdrop && !backdrop.hidden);

  cancelBtn?.addEventListener("click", close);
  closeBtn?.addEventListener("click", close);
  backdrop?.addEventListener("click", (event) => {
    if (event.target === backdrop) close();
  });
  form?.addEventListener("submit", (event) => {
    event.preventDefault();
    const retryOpts = pendingRetry;
    close();
    if (retryOpts && typeof onConfirm === "function") onConfirm(retryOpts);
  });

  if (typeof document !== "undefined") {
    document.addEventListener("keydown", (event) => {
      if (event.key === "Escape" && isOpen()) {
        event.preventDefault();
        close();
      }
    });
  }

  return { open, close, isOpen };
}
