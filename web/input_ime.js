// @author kongweiguang
// 浏览器物理键盘焦点判定与移动端软键盘（`keyCode === 229` 无 `compositionend`）哨兵差量采集模块。
//
// 设计原因：Android/iOS 软键盘输入英文、数字、符号或密码时，Chrome 固定派发 `keyCode === 229, code === ""`
// 且不触发 `compositionstart/compositionend`，字符直接落入隐藏 `<textarea>` 的 `input` 事件；
// 同时空 `<textarea>` 下软键盘 `Backspace` 无法触发删除事件。通过在非组词态始终保留零宽哨兵字符，
// 配合 `beforeinput(deleteContentBackward)` 与 `!isComposing` 差量识别，彻底消除移动端吞字与删字失效。

export const IME_SENTINEL = "\u200B";
export const MOD_SHIFT = 1 << 0;
export const MOD_CTRL = 1 << 1;
export const MOD_ALT = 1 << 2;
export const MOD_META = 1 << 3;

/**
 * 计算 canvas `object-fit: contain` 内部真实视频画面矩形，防止黑边区域坐标漂移。
 */
export function getContainedCanvasRect(canvas) {
  const rect = canvas.getBoundingClientRect();
  if (rect.width <= 0 || rect.height <= 0) return { left: rect.left, top: rect.top, width: 0, height: 0 };
  const cw = canvas.width;
  const ch = canvas.height;
  if (!cw || !ch) return { left: rect.left, top: rect.top, width: rect.width, height: rect.height };
  const scale = Math.min(rect.width / cw, rect.height / ch);
  const drawW = cw * scale;
  const drawH = ch * scale;
  return { left: rect.left + (rect.width - drawW) / 2, top: rect.top + (rect.height - drawH) / 2, width: drawW, height: drawH };
}

/**
 * 将指针事件坐标转换为 `[0.0, 1.0]` 归一化坐标，安全夹紧至画布内。
 */
export function pointerToUnitCoord(ev, canvas) {
  const box = getContainedCanvasRect(canvas);
  if (box.width <= 0 || box.height <= 0) return { x: 0.5, y: 0.5 };
  return {
    x: Math.max(0, Math.min(1, (ev.clientX - box.left) / box.width)),
    y: Math.max(0, Math.min(1, (ev.clientY - box.top) / box.height)),
  };
}

/**
 * 从 DOM 事件构造协议 `ModifierFlags` 位图（叠加移动端快捷栏锁定修饰键）。
 */
export function buildModifierBits(ev, latchedMods = 0) {
  let m = latchedMods;
  if (ev.shiftKey) m |= MOD_SHIFT;
  if (ev.ctrlKey) m |= MOD_CTRL;
  if (ev.altKey) m |= MOD_ALT;
  if (ev.metaKey) m |= MOD_META;
  return m;
}

/**
 * 判断元素是否为除隐藏 IME 代理外需要保留原生输入的本地表单控件（如搜索框、设置输入框）。
 */
export function isEditableLocalControl(el, imeInput) {
  if (!el || el === imeInput) return false;
  const tag = String(el.tagName || "").toUpperCase();
  if (tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT") return true;
  return Boolean(el.isContentEditable);
}

/**
 * 从带有哨兵字符的 `<textarea>` 瞬时值中提取软键盘新增文本或退格动作。
 */
export function extractSoftKeyboardDiff(rawValue, sentinel = IME_SENTINEL) {
  const value = String(rawValue ?? "");
  if (value.length === 0) return { text: "", deleted: true };
  const cleaned = value.split(sentinel).join("");
  return { text: cleaned, deleted: false };
}

/**
 * 重置隐藏 IME `<textarea>` 为单哨兵字符并将光标置于末尾，使移动软键盘始终允许按 Backspace。
 */
export function resetImeSentinel(ime) {
  if (!ime) return;
  ime.value = IME_SENTINEL;
  try {
    ime.setSelectionRange?.(IME_SENTINEL.length, IME_SENTINEL.length);
  } catch {}
}

/**
 * 绑定隐藏 IME `<textarea>` 的中文组词与移动软键盘差量事件（供主舞台与独立弹窗共享）。
 */
export function bindImeSentinelInput({
  ime,
  isDisabled,
  wasPhysicalKeyConsumed,
  onText,
  onBackspace,
  onComposingChange,
  signal,
}) {
  if (!ime) return;
  const opts = signal ? { signal } : undefined;
  let composing = false;
  resetImeSentinel(ime);

  ime.addEventListener(
    "focus",
    () => {
      if (!composing) resetImeSentinel(ime);
    },
    opts
  );

  ime.addEventListener(
    "compositionstart",
    () => {
      composing = true;
      onComposingChange?.(true);
    },
    opts
  );

  ime.addEventListener(
    "compositionend",
    (e) => {
      composing = false;
      onComposingChange?.(false);
      const raw = e.data || extractSoftKeyboardDiff(ime.value).text;
      resetImeSentinel(ime);
      if (raw && !isDisabled()) onText(raw);
    },
    opts
  );

  ime.addEventListener(
    "beforeinput",
    (e) => {
      if (composing || e.isComposing || isDisabled()) return;
      if (e.inputType === "deleteContentBackward" && !wasPhysicalKeyConsumed()) {
        e.preventDefault();
        resetImeSentinel(ime);
        onBackspace();
      }
    },
    opts
  );

  ime.addEventListener(
    "input",
    (e) => {
      if (composing || e.isComposing) return;
      if (wasPhysicalKeyConsumed()) {
        resetImeSentinel(ime);
        return;
      }
      const diff = extractSoftKeyboardDiff(ime.value);
      resetImeSentinel(ime);
      if (isDisabled()) return;
      if (diff.text) onText(diff.text);
      else if (diff.deleted) onBackspace();
    },
    opts
  );
}
