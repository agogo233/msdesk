// @author kongweiguang
// 主机管理弹层与本机浏览器名称设置：服务端优先变更、内联错误保留与提交中禁用。

import {
  configureHostWol,
  deleteHostDevice,
  renameHostDevice,
  renameLocalBrowserDevice,
  toggleFavoriteHostDevice,
} from "./ui_device_mutations.js";
import { localBrowserDisplayName } from "./ui_devices.js";

const $ = (id) => (typeof document !== "undefined" ? document.getElementById(id) : null);

let activeManagementReset = null;

/** 关闭当前工作台的全部管理弹层并清理闭包草稿；会话模块通过重置钩子统一调用。 */
export function resetDeviceManagementState() {
  if (!activeManagementReset) return false;
  activeManagementReset();
  return true;
}

/** 将错误消息安全写入内联提示；空消息时隐藏节点。 */
function setInlineError(el, message) {
  if (!el) return;
  const text = String(message || "").trim();
  el.hidden = !text;
  el.textContent = text;
}

/** 将设置页反馈写入内联提示并按成功/失败切换语义色。 */
function setFeedback(el, message, kind = "") {
  if (!el) return;
  const text = String(message || "").trim();
  el.textContent = text;
  el.classList.toggle("is-error", kind === "error");
  el.classList.toggle("is-success", kind === "success");
}

/** 校验主机/浏览器显示名，保持与服务端 1–64 字符规则一致。 */
function validateDisplayName(raw) {
  const name = String(raw ?? "").trim();
  const length = Array.from(name).length;
  if (!length) return { error: "设备名称不能为空" };
  if (length > 64) return { error: "设备名称长度必须在 1 到 64 个字符之间" };
  return { name };
}

/** 按需禁用弹层内交互控件，提交期间阻止重复提交与中途关闭。 */
function setControlsDisabled(controls, disabled) {
  for (const el of controls) {
    if (el && "disabled" in el) el.disabled = Boolean(disabled);
  }
}

/** 绑定提交中按钮文案切换与恢复。 */
function setButtonBusyLabel(button, busy, busyText, idleText) {
  if (!button) return;
  button.textContent = busy ? busyText : idleText;
}

/**
 * 绑定主机工作台管理按钮、三个弹层以及设置页本机浏览器名称表单。
 * `selectedHost` 在调用时返回当前选中的受管主机，避免闭包缓存过期设备。
 */
export function wireDeviceManagementEvents({ state, showToast, selectedHost }) {
  if (typeof document === "undefined") return null;
  activeManagementReset = null;
  const notify = (msg, ms) => {
    if (typeof showToast === "function") showToast(msg, ms);
  };
  // 会话重置递增此代次；任何旧异步回调都不得恢复旧弹层、草稿或忙碌态。
  let operationGeneration = 0;

  // 1. 收藏切换：按钮忙碌期间禁用，失败仅提示且不改变既有状态。
  const favoriteBtn = $("btn-dev-favorite");
  if (favoriteBtn) {
    favoriteBtn.onclick = async () => {
      const device = selectedHost();
      if (!device || favoriteBtn.disabled) return;
      const generation = operationGeneration;
      favoriteBtn.disabled = true;
      try {
        await toggleFavoriteHostDevice(state, device.endpoint_id, { showToast });
        if (generation !== operationGeneration) return;
      } catch (err) {
        if (generation === operationGeneration) {
          notify(`收藏状态更新失败：${err?.message || err}`);
        }
      } finally {
        if (generation === operationGeneration) favoriteBtn.disabled = false;
      }
    };
  }

  // 2. 重命名弹层
  const renameBackdrop = $("modal-device-rename");
  const renameForm = $("form-device-rename");
  const renameInput = $("input-device-rename");
  const renameError = $("error-device-rename");
  const renameSave = $("btn-device-rename-submit");
  const renameCancel = $("btn-device-rename-cancel");
  const renameClose = renameBackdrop?.querySelector?.('[data-modal-close="rename"]');
  let renameBusy = false;
  let renameTargetId = "";
  const renameControls = [renameInput, renameSave, renameCancel, renameClose];

  const closeRename = () => {
    if (renameBusy || !renameBackdrop) return;
    renameBackdrop.hidden = true;
  };
  const openRename = (device) => {
    if (!renameBackdrop || !renameInput) return;
    renameTargetId = String(device.endpoint_id || "");
    renameInput.value = device.name || "";
    setInlineError(renameError, "");
    renameBackdrop.hidden = false;
    renameInput.focus?.();
    renameInput.select?.();
  };
  $("btn-dev-rename")?.addEventListener("click", () => {
    const device = selectedHost();
    if (device) openRename(device);
  });
  renameCancel?.addEventListener("click", closeRename);
  renameClose?.addEventListener("click", closeRename);
  renameBackdrop?.addEventListener("click", (event) => {
    if (event.target === renameBackdrop) closeRename();
  });
  renameForm?.addEventListener("submit", async (event) => {
    event.preventDefault();
    if (renameBusy) return;
    const generation = operationGeneration;
    const validation = validateDisplayName(renameInput?.value);
    if (validation.error) {
      setInlineError(renameError, validation.error);
      renameInput?.focus?.();
      return;
    }
    renameBusy = true;
    setInlineError(renameError, "");
    setControlsDisabled(renameControls, true);
    setButtonBusyLabel(renameSave, true, "保存中...", "保存名称");
    try {
      await renameHostDevice(state, renameTargetId, validation.name, { showToast });
      if (generation !== operationGeneration) return;
      renameBusy = false;
      if (renameBackdrop) renameBackdrop.hidden = true;
      notify("已更新设备名称");
    } catch (err) {
      if (generation === operationGeneration) {
        setInlineError(renameError, `重命名失败：${err?.message || err}`);
      }
    } finally {
      if (generation === operationGeneration) {
        renameBusy = false;
        setControlsDisabled(renameControls, false);
        setButtonBusyLabel(renameSave, false, "保存中...", "保存名称");
      }
    }
  });

  // 3. WoL 配置弹层
  const wolBackdrop = $("modal-device-wol");
  const wolForm = $("form-device-wol");
  const wolMacInput = $("input-device-wol-mac");
  const wolBroadcastInput = $("input-device-wol-broadcast");
  const wolPortInput = $("input-device-wol-port");
  const wolError = $("error-device-wol");
  const wolSave = $("btn-device-wol-save");
  const wolClear = $("btn-device-wol-clear");
  const wolCancel = $("btn-device-wol-cancel");
  const wolClose = wolBackdrop?.querySelector?.('[data-modal-close="wol"]');
  let wolBusy = false;
  let wolTargetId = "";
  const wolControls = [
    wolMacInput,
    wolBroadcastInput,
    wolPortInput,
    wolSave,
    wolClear,
    wolCancel,
    wolClose,
  ];
  const wolMacPattern = /^(?:[0-9A-Fa-f]{2}[:-]){5}[0-9A-Fa-f]{2}$/;

  const closeWol = () => {
    if (wolBusy || !wolBackdrop) return;
    wolBackdrop.hidden = true;
  };
  const openWol = (device) => {
    if (!wolBackdrop) return;
    wolTargetId = String(device.endpoint_id || "");
    if (wolMacInput) wolMacInput.value = device.wol_mac || "";
    if (wolBroadcastInput) {
      wolBroadcastInput.value = device.wol_broadcast || "255.255.255.255";
    }
    if (wolPortInput) {
      wolPortInput.value =
        device.wol_port !== null && device.wol_port !== undefined ? String(device.wol_port) : "9";
    }
    setInlineError(wolError, "");
    wolBackdrop.hidden = false;
    wolMacInput?.focus?.();
    wolMacInput?.select?.();
  };
  const applyWolPending = (busy, label = "") => {
    wolBusy = busy;
    setControlsDisabled(wolControls, busy);
    if (wolSave) {
      wolSave.textContent = busy && label === "save" ? "保存中..." : "保存 WoL 配置";
    }
    if (wolClear) {
      wolClear.textContent = busy && label === "clear" ? "清除中..." : "清除 WoL 配置";
    }
  };
  $("btn-dev-wol")?.addEventListener("click", () => {
    const device = selectedHost();
    if (device) openWol(device);
  });
  wolCancel?.addEventListener("click", closeWol);
  wolClose?.addEventListener("click", closeWol);
  wolBackdrop?.addEventListener("click", (event) => {
    if (event.target === wolBackdrop) closeWol();
  });
  wolForm?.addEventListener("submit", async (event) => {
    event.preventDefault();
    if (wolBusy) return;
    const generation = operationGeneration;
    const mac = String(wolMacInput?.value || "").trim();
    const broadcast = String(wolBroadcastInput?.value || "").trim();
    const portRaw = String(wolPortInput?.value || "").trim();
    if (!wolMacPattern.test(mac)) {
      setInlineError(wolError, "MAC 地址格式应为 AA:BB:CC:DD:EE:FF（6 组两位十六进制）");
      wolMacInput?.focus?.();
      return;
    }
    if (!broadcast || broadcast.length > 64 || /[\u0000-\u001f\u007f]/.test(broadcast)) {
      setInlineError(wolError, "请输入有效的广播地址（1–64 个字符，不含控制字符）");
      wolBroadcastInput?.focus?.();
      return;
    }
    const port = Number(portRaw);
    if (!portRaw || !Number.isInteger(port) || port < 1 || port > 65535) {
      setInlineError(wolError, "端口必须为 1–65535 的整数");
      wolPortInput?.focus?.();
      return;
    }
    setInlineError(wolError, "");
    applyWolPending(true, "save");
    try {
      await configureHostWol(
        state,
        wolTargetId,
        { wol_mac: mac, wol_broadcast: broadcast, wol_port: port },
        { showToast }
      );
      if (generation !== operationGeneration) return;
      wolBusy = false;
      if (wolBackdrop) wolBackdrop.hidden = true;
      notify("已保存网络唤醒配置");
    } catch (err) {
      if (generation === operationGeneration) {
        setInlineError(wolError, `保存 WoL 配置失败：${err?.message || err}`);
      }
    } finally {
      if (generation === operationGeneration) applyWolPending(false);
    }
  });
  wolClear?.addEventListener("click", async () => {
    if (wolBusy) return;
    const generation = operationGeneration;
    setInlineError(wolError, "");
    applyWolPending(true, "clear");
    try {
      await configureHostWol(state, wolTargetId, null, { showToast });
      if (generation !== operationGeneration) return;
      wolBusy = false;
      if (wolBackdrop) wolBackdrop.hidden = true;
      notify("已清除网络唤醒配置");
    } catch (err) {
      if (generation === operationGeneration) {
        setInlineError(wolError, `清除 WoL 配置失败：${err?.message || err}`);
      }
    } finally {
      if (generation === operationGeneration) applyWolPending(false);
    }
  });

  // 4. 删除主机确认弹层
  const deleteBackdrop = $("modal-device-delete");
  const deleteForm = $("form-device-delete");
  const deleteName = $("delete-device-name");
  const deleteError = $("error-device-delete");
  const deleteConfirm = $("btn-device-delete-confirm");
  const deleteCancel = $("btn-device-delete-cancel");
  const deleteClose = deleteBackdrop?.querySelector?.('[data-modal-close="delete"]');
  let deleteBusy = false;
  let deleteTargetId = "";
  const deleteControls = [deleteConfirm, deleteCancel, deleteClose];

  const closeDelete = () => {
    if (deleteBusy || !deleteBackdrop) return;
    deleteBackdrop.hidden = true;
  };
  const openDelete = (device) => {
    if (!deleteBackdrop) return;
    deleteTargetId = String(device.endpoint_id || "");
    if (deleteName) deleteName.textContent = device.name || deleteTargetId.slice(0, 12);
    setInlineError(deleteError, "");
    deleteBackdrop.hidden = false;
    deleteCancel?.focus?.();
  };
  $("btn-dev-delete")?.addEventListener("click", () => {
    const device = selectedHost();
    if (device) openDelete(device);
  });
  deleteCancel?.addEventListener("click", closeDelete);
  deleteClose?.addEventListener("click", closeDelete);
  deleteBackdrop?.addEventListener("click", (event) => {
    if (event.target === deleteBackdrop) closeDelete();
  });
  deleteForm?.addEventListener("submit", async (event) => {
    event.preventDefault();
    if (deleteBusy) return;
    const generation = operationGeneration;
    deleteBusy = true;
    setInlineError(deleteError, "");
    setControlsDisabled(deleteControls, true);
    setButtonBusyLabel(deleteConfirm, true, "删除中...", "确认删除主机");
    try {
      await deleteHostDevice(state, deleteTargetId, { showToast });
      if (generation !== operationGeneration) return;
      deleteBusy = false;
      if (deleteBackdrop) deleteBackdrop.hidden = true;
      notify("已删除主机并解除当前账号绑定");
    } catch (err) {
      if (generation === operationGeneration) {
        setInlineError(deleteError, `删除失败：${err?.message || err}`);
      }
    } finally {
      if (generation === operationGeneration) {
        deleteBusy = false;
        setControlsDisabled(deleteControls, false);
        setButtonBusyLabel(deleteConfirm, false, "删除中...", "确认删除主机");
      }
    }
  });

  // Esc 仅关闭当前未提交的弹层，提交中保持锁定。
  document.addEventListener("keydown", (event) => {
    if (event.key !== "Escape") return;
    if (renameBackdrop && !renameBackdrop.hidden) {
      if (!renameBusy) {
        event.preventDefault();
        closeRename();
      }
      return;
    }
    if (wolBackdrop && !wolBackdrop.hidden) {
      if (!wolBusy) {
        event.preventDefault();
        closeWol();
      }
      return;
    }
    if (deleteBackdrop && !deleteBackdrop.hidden) {
      if (!deleteBusy) {
        event.preventDefault();
        closeDelete();
      }
    }
  });

  // 5. 设置页本机浏览器名称
  const localNameForm = $("form-local-browser-name");
  const localNameInput = $("set-local-browser-name");
  const localNameSave = $("btn-save-local-browser-name");
  const localNameFeedback = $("set-local-browser-name-feedback");
  let localNameBusy = false;
  if (localNameInput) localNameInput.value = localBrowserDisplayName();
  localNameInput?.addEventListener("input", () => {
    if (!localNameBusy) setFeedback(localNameFeedback, "");
  });
  localNameForm?.addEventListener("submit", async (event) => {
    event.preventDefault();
    if (localNameBusy) return;
    const generation = operationGeneration;
    const validation = validateDisplayName(localNameInput?.value);
    if (validation.error) {
      setFeedback(localNameFeedback, validation.error, "error");
      localNameInput?.focus?.();
      return;
    }
    localNameBusy = true;
    setFeedback(localNameFeedback, "");
    setControlsDisabled([localNameInput, localNameSave], true);
    setButtonBusyLabel(localNameSave, true, "保存中...", "保存");
    try {
      const saved = await renameLocalBrowserDevice(state, validation.name, { showToast });
      if (generation !== operationGeneration) return;
      if (localNameInput) localNameInput.value = saved;
      setFeedback(localNameFeedback, "已保存本机浏览器名称", "success");
      notify("已保存本机浏览器名称");
    } catch (err) {
      if (generation === operationGeneration) {
        setFeedback(localNameFeedback, `保存失败：${err?.message || err}`, "error");
      }
    } finally {
      if (generation === operationGeneration) {
        localNameBusy = false;
        setControlsDisabled([localNameInput, localNameSave], false);
        setButtonBusyLabel(localNameSave, false, "保存中...", "保存");
      }
    }
  });

  /** 强制关闭乃至忙碌中的弹层，并使所有在途 UI 回调失效；网络层会话代次由调用方统一递增。 */
  const resetManagementState = () => {
    operationGeneration += 1;

    renameBusy = false;
    renameTargetId = "";
    if (renameBackdrop) renameBackdrop.hidden = true;
    if (renameInput) renameInput.value = "";
    setInlineError(renameError, "");
    setControlsDisabled(renameControls, false);
    setButtonBusyLabel(renameSave, false, "保存中...", "保存名称");

    wolBusy = false;
    wolTargetId = "";
    if (wolBackdrop) wolBackdrop.hidden = true;
    if (wolMacInput) wolMacInput.value = "";
    if (wolBroadcastInput) wolBroadcastInput.value = "";
    if (wolPortInput) wolPortInput.value = "";
    setInlineError(wolError, "");
    applyWolPending(false);

    deleteBusy = false;
    deleteTargetId = "";
    if (deleteBackdrop) deleteBackdrop.hidden = true;
    if (deleteName) deleteName.textContent = "";
    setInlineError(deleteError, "");
    setControlsDisabled(deleteControls, false);
    setButtonBusyLabel(deleteConfirm, false, "删除中...", "确认删除主机");

    localNameBusy = false;
    if (localNameInput) localNameInput.value = localBrowserDisplayName();
    setFeedback(localNameFeedback, "");
    setControlsDisabled([localNameInput, localNameSave], false);
    setButtonBusyLabel(localNameSave, false, "保存中...", "保存");
    if (favoriteBtn) favoriteBtn.disabled = false;
  };
  activeManagementReset = resetManagementState;
  return resetManagementState;
}
