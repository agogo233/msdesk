// @author kongweiguang
// 账号登录/注册表单控制器：注册策略探测、提交代次与双重提交防护、结构化错误恢复及 429 冷却倒计时。

import {
  commitAuthSessionIfUnchanged,
  createAuthSession,
  loginAccount,
  normalizeServerBase,
  probeServerHealth,
  readRawAuthSession,
  registerAccount,
} from "./api.js";

const INVITE_LABEL_REQUIRED = "邀请码（必填，请联系管理员或查看服务端 INVITE_CODE）";
const INVITE_LABEL_OPTIONAL = "邀请码（如服务器开启邀请注册请填写，未开启可留空）";
const REGISTER_CLOSED_MESSAGE = "当前服务器已关闭新账号注册，已有账号请直接登录";

/**
 * 账号登录/注册表单控制器：集中管理策略探测、提交代次、双重提交防护与 429 冷却倒计时。
 * 将异步竞态收敛在单一对象内，避免健康探测、登录 POST 和模式切换互相覆盖 UI 状态。
 */
export class AccountAuthController {
  constructor({
    state,
    elements,
    api = null,
    now = () => Date.now(),
    timers = globalThis,
    onServerChosen = null,
    onAuthenticated = null,
    onExternalSessionChange = null,
  }) {
    this.state = state;
    this.el = elements;
    this.api = api || { probeServerHealth, loginAccount, registerAccount };
    this.now = now;
    this.timers = timers;
    this.onServerChosen = onServerChosen;
    this.onAuthenticated = onAuthenticated;
    this.onExternalSessionChange = onExternalSessionChange;
    this.authSubmitting = false;
    this.authSubmitGen = 0;
    this.authAbortController = null;
    this.policyProbeSeq = 0;
    this.probeTimer = null;
    // 按操作 + 归一化服务器 URL 保存冷却，切模式/换服不会丢失其他作用域的到期时间。
    this.cooldowns = new Map();
    this.cooldownTimer = null;
    this.state.registerPolicy = this.state.registerPolicy || "unknown";
  }

  /** 返回归一化服务器 URL，作为探测、提交结果与限流冷却的作用域键。 */
  currentServerUrl() {
    const origin = typeof window !== "undefined" ? window.location.origin : "";
    return normalizeServerBase(this.el.serverUrl?.value || origin);
  }

  /** 返回当前表单操作名，作为提交结果与冷却的作用域一部分。 */
  currentOperation() {
    return this.state.registerMode ? "register" : "login";
  }

  /** 仅注册模式下的 closed 策略禁用提交，登录始终保持可用。 */
  isPolicyClosed() {
    return Boolean(this.state.registerMode) && this.state.registerPolicy === "closed";
  }

  /** 按 `${operation}:${normalizedServerUrl}` 生成冷却作用域键。 */
  cooldownKey(operation = this.currentOperation(), serverUrl = this.currentServerUrl()) {
    return `${operation}:${normalizeServerBase(serverUrl)}`;
  }

  /** 返回当前作用域冷却；其他作用域仍保留在 Map 中，切回后可自动恢复。 */
  getCurrentCooldown() {
    return this.cooldowns.get(this.cooldownKey()) || null;
  }

  /** 诊断与测试使用的当前作用域冷却快照。 */
  get cooldown() {
    return this.getCurrentCooldown();
  }

  /** 只有当前作用域的未过期冷却才禁用 Submit，其他作用域不相互干扰。 */
  cooldownRemainingMs() {
    const cooldown = this.getCurrentCooldown();
    return cooldown ? Math.max(0, cooldown.deadlineMs - this.now()) : 0;
  }

  /** 供统一禁用状态判定使用的冷却活跃谓词。 */
  isCooldownActive() {
    return this.cooldownRemainingMs() > 0;
  }

  /**
   * Submit 禁用状态的唯一入口：提交中、注册关闭、冷却中三者任一成立都禁用；
   * 健康探测只允许更新策略，不能绕过这里在 POST 期间误解禁按钮。
   */
  syncSubmitState() {
    const policyClosed = this.isPolicyClosed();
    const cooldownActive = this.isCooldownActive();
    const disabled = this.authSubmitting || policyClosed || cooldownActive;
    if (this.el.submit) {
      this.el.submit.disabled = disabled;
      this.el.submit.title = policyClosed
        ? REGISTER_CLOSED_MESSAGE
        : cooldownActive
          ? `请在 ${Math.ceil(this.cooldownRemainingMs() / 1000)} 秒后重试`
          : "";
    }
    if (this.el.toggle) this.el.toggle.disabled = this.authSubmitting;
    if (this.el.serverUrl) this.el.serverUrl.disabled = this.authSubmitting;
  }

  /** 刷新登录/注册文案；提交期间显示忙碌文案，结束时统一恢复。 */
  renderMode() {
    const isRegister = Boolean(this.state.registerMode);
    if (this.el.title) {
      this.el.title.textContent = isRegister ? "注册 nnDesk Server 新账号" : "登录 nnDesk Server 账号";
    }
    if (this.el.submit) {
      this.el.submit.textContent = this.authSubmitting
        ? isRegister
          ? "注册中..."
          : "登录中..."
        : isRegister
          ? "注册并登录"
          : "登录";
    }
    if (this.el.toggle) {
      this.el.toggle.textContent = isRegister ? "已有账号？去登录" : "切换为注册新账号";
    }
    this.syncSubmitState();
  }

  /** 清除邀请码输入框的错误高亮与 aria-invalid 标记。 */
  clearInviteInvalid() {
    if (!this.el.inviteInput) return;
    this.el.inviteInput.classList.remove("field-invalid");
    this.el.inviteInput.removeAttribute("aria-invalid");
  }

  /** 清空邀请码草稿，避免隐藏字段或换服后残留旧值。 */
  clearInviteDraft() {
    if (this.el.inviteInput) this.el.inviteInput.value = "";
    this.clearInviteInvalid();
  }

  /** 隐藏并清空内联错误，不影响独立管理的冷却定时器。 */
  clearError() {
    if (!this.el.error) return;
    this.el.error.hidden = true;
    this.el.error.textContent = "";
  }

  /** 通过 textContent 显示持久内联错误，避免把服务端文案注入为 HTML。 */
  showError(message) {
    if (!this.el.error) return;
    this.el.error.hidden = false;
    this.el.error.textContent = String(message || "");
  }

  /**
   * 刷新注册策略 UI；open 策略必须清空邀请码草稿，确保隐藏字段不会偷偷随下次 POST 上传。
   */
  applyPolicy(mode = this.state.registerPolicy || "unknown") {
    this.state.registerPolicy = mode;
    if (mode === "open") this.clearInviteDraft();
    const isRegister = Boolean(this.state.registerMode);
    if (this.el.inviteRow) {
      this.el.inviteRow.hidden = !isRegister || mode === "open" || mode === "closed";
    }
    if (this.el.inviteLabel) {
      this.el.inviteLabel.textContent = mode === "invite" ? INVITE_LABEL_REQUIRED : INVITE_LABEL_OPTIONAL;
    }
    if (this.el.policyHint) {
      this.el.policyHint.className = `policy-hint policy-${mode}`;
      if (!isRegister) {
        this.el.policyHint.hidden = true;
        this.el.policyHint.textContent = "";
      } else if (mode === "open") {
        this.el.policyHint.hidden = false;
        this.el.policyHint.textContent = "当前服务器已开启开放注册，无需邀请码。";
      } else if (mode === "invite") {
        this.el.policyHint.hidden = false;
        this.el.policyHint.textContent = "当前服务器仅支持邀请码注册，请填写管理员提供的邀请码。";
      } else if (mode === "closed") {
        this.el.policyHint.hidden = false;
        this.el.policyHint.textContent = REGISTER_CLOSED_MESSAGE;
      } else {
        this.el.policyHint.hidden = false;
        this.el.policyHint.textContent = "未能确认服务器注册策略；如服务器开启邀请注册请填写邀请码，未开启可留空。";
      }
    }
    this.syncSubmitState();
  }

  /** 递增探测代次并取消待执行定时器，使所有已发出探测失效。 */
  invalidatePolicyProbe() {
    this.policyProbeSeq += 1;
    if (this.probeTimer !== null) {
      this.timers.clearTimeout(this.probeTimer);
      this.probeTimer = null;
    }
  }

  /** 探测响应仅在代次、注册模式、提交状态和服务器均未变化时才可应用。 */
  isPolicyProbeCurrent(seq, serverUrl) {
    return (
      seq === this.policyProbeSeq &&
      Boolean(this.state.registerMode) &&
      !this.authSubmitting &&
      this.currentServerUrl() === serverUrl
    );
  }

  /** 探测注册策略；代次、模式、提交状态和服务器 URL 任一变化都会丢弃迟到响应。 */
  async probePolicy() {
    if (!this.state.registerMode || this.authSubmitting) return;
    const seq = ++this.policyProbeSeq;
    const serverUrl = this.currentServerUrl();
    try {
      const res = await this.api.probeServerHealth(serverUrl);
      if (!this.isPolicyProbeCurrent(seq, serverUrl)) return;
      this.applyPolicy(res?.registration_mode || "unknown");
    } catch {
      if (!this.isPolicyProbeCurrent(seq, serverUrl)) return;
      this.applyPolicy("unknown");
    }
  }

  /** 合并同一时段的重复探测，提交中或登录模式下不安排新探测。 */
  schedulePolicyProbe(delayMs = 0) {
    if (this.probeTimer !== null) {
      this.timers.clearTimeout(this.probeTimer);
      this.probeTimer = null;
    }
    if (!this.state.registerMode || this.authSubmitting) return;
    if (delayMs > 0) {
      this.probeTimer = this.timers.setTimeout(() => {
        this.probeTimer = null;
        this.probePolicy();
      }, delayMs);
    } else {
      this.probePolicy();
    }
  }

  /** 清理所有已过期条目，并返回当前作用域刚过期的条目用于渲染“已可重试”。 */
  evictExpiredCooldowns() {
    const now = this.now();
    const currentKey = this.cooldownKey();
    let expiredCurrent = null;
    for (const [key, entry] of this.cooldowns) {
      if (entry.deadlineMs <= now) {
        this.cooldowns.delete(key);
        if (key === currentKey) expiredCurrent = entry;
      }
    }
    return expiredCurrent;
  }

  /** 只要 Map 中仍有未过期作用域就保留唯一定时器，后台倒计时与过期淘汰不因切视图而中断。 */
  syncCooldownTimer() {
    if (this.cooldowns.size === 0) {
      if (this.cooldownTimer !== null) {
        this.timers.clearInterval(this.cooldownTimer);
        this.cooldownTimer = null;
      }
      return;
    }
    if (this.cooldownTimer === null) {
      this.cooldownTimer = this.timers.setInterval(() => this.tickCooldown(), 1000);
    }
  }

  /** 清除当前操作/服务器的冷却，不影响其他作用域。 */
  clearCurrentCooldown() {
    this.cooldowns.delete(this.cooldownKey());
    this.syncCooldownTimer();
  }

  /** 控制器销毁时清空全部作用域并停止定时器。 */
  clearAllCooldowns() {
    this.cooldowns.clear();
    this.syncCooldownTimer();
  }

  /**
   * 每秒刷新当前作用域的 429 倒计时；过期条目从 Map 淘汰，切回未过期作用域时自动恢复文案与禁用态。
   */
  tickCooldown() {
    const expiredCurrent = this.evictExpiredCooldowns();
    const cooldown = this.getCurrentCooldown();
    if (expiredCurrent) {
      this.showError(`${expiredCurrent.baseMessage}（已可重试）`);
    } else if (cooldown) {
      const remainingMs = cooldown.deadlineMs - this.now();
      if (remainingMs > 0) {
        this.showError(`${cooldown.baseMessage}（请在 ${Math.ceil(remainingMs / 1000)} 秒后重试）`);
      }
    }
    this.syncSubmitState();
    this.syncCooldownTimer();
  }

  /** 将新冷却写入对应 Map 作用域；同键重试会替换旧到期时间，其他键保持不变。 */
  startCooldown({ operation, serverUrl, retryAfterSec, message }) {
    const numericRetry =
      retryAfterSec === null || retryAfterSec === undefined || retryAfterSec === ""
        ? NaN
        : Number(retryAfterSec);
    const messageRetry = String(message || "").match(/(\d+)\s*秒/);
    const seconds = Number.isFinite(numericRetry) && numericRetry >= 0
      ? numericRetry
      : messageRetry
        ? Number(messageRetry[1])
        : 1;
    const baseMessage =
      String(message || "请求过于频繁")
        .replace(/请在\s*\d+\s*秒后重试/g, "")
        .replace(/[，,；;]\s*$/, "") || "请求过于频繁";
    const normalizedServerUrl = normalizeServerBase(serverUrl);
    const key = this.cooldownKey(operation, normalizedServerUrl);
    if (seconds <= 0) {
      this.cooldowns.delete(key);
      this.showError(`${baseMessage}（已可重试）`);
      this.syncSubmitState();
      this.syncCooldownTimer();
      return;
    }
    this.cooldowns.set(key, {
      operation,
      serverUrl: normalizedServerUrl,
      baseMessage,
      deadlineMs: this.now() + seconds * 1000,
    });
    this.tickCooldown();
  }

  /** 服务器输入变化时清草稿和旧错误，但保留冷却 Map；归一化 URL 不变时立即恢复原倒计时。 */
  handleServerUrlChanged(delayMs = 250) {
    if (this.authSubmitting) return;
    this.authSubmitGen += 1;
    this.clearInviteDraft();
    this.clearError();
    this.invalidatePolicyProbe();
    this.applyPolicy("unknown");
    this.tickCooldown();
    this.schedulePolicyProbe(delayMs);
  }

  /** 切换登录/注册模式；提交期间按钮已禁用，这里再次守卫防止程序化连点穿透。 */
  toggleMode() {
    if (this.authSubmitting) return;
    this.authSubmitGen += 1;
    this.clearError();
    this.clearInviteDraft();
    this.invalidatePolicyProbe();
    this.state.registerMode = !this.state.registerMode;
    this.applyPolicy("unknown");
    this.renderMode();
    // 切回有未过期冷却的作用域时，这里立即恢复剩余秒数、禁用态和定时器。
    this.tickCooldown();
    if (this.state.registerMode) this.schedulePolicyProbe(0);
  }

  /** 提交结果仅在代次、模式和归一化服务器全部仍匹配时才允许影响 UI。 */
  isCurrentSubmission(gen, mode, serverUrl) {
    return (
      gen === this.authSubmitGen &&
      Boolean(this.state.registerMode) === mode &&
      this.currentServerUrl() === serverUrl
    );
  }

  /**
   * 处理当前有效提交的错误；结构化注册拒绝会作废旧健康探测，邀请码恢复绝不反向切换模式。
   */
  handleAuthError(err, { operation, serverUrl, mode }) {
    const status = Number(err?.status) || 0;
    const code = String(err?.code || "");
    const message = String(err?.message || "操作失败，请稍后重试");
    const inviteInvalid = code === "invite_code_invalid" || (status === 403 && /邀请码/.test(message));
    const registrationClosed = code === "registration_closed";

    if (registrationClosed || inviteInvalid) this.invalidatePolicyProbe();

    if (registrationClosed) {
      this.applyPolicy("closed");
      this.showError(message.includes("关闭") ? message : `${REGISTER_CLOSED_MESSAGE}\n${message}`);
      return;
    }

    if (inviteInvalid) {
      if (mode && this.state.registerMode) {
        this.applyPolicy("invite");
        this.renderMode();
        if (this.el.inviteInput) {
          this.el.inviteInput.classList.add("field-invalid");
          this.el.inviteInput.setAttribute("aria-invalid", "true");
          this.el.inviteInput.focus();
        }
      }
      const guidance = "请检查邀请码是否正确，或联系管理员获取有效邀请码（服务端 INVITE_CODE）。";
      this.showError(message.includes("邀请码") ? `${message}\n${guidance}` : `${guidance}\n${message}`);
      return;
    }

    if (status === 429 || code === "too_many_requests" || code === "rate_limited") {
      this.startCooldown({
        operation,
        serverUrl,
        retryAfterSec: err?.retryAfterSec,
        message,
      });
      return;
    }
    this.showError(message);
  }

  /**
   * 提交登录/注册：同一时刻只允许一个 POST；API 不直接落库，成功响应必须再次匹配代次、模式、服务器且未中止，
   * 才能持久化会话并触发后续同步，避免迟到响应覆盖其他标签页的新账号。
   */
  async submit(event) {
    event?.preventDefault?.();
    if (this.authSubmitting) return;
    this.tickCooldown();
    if (this.isCooldownActive()) return;

    const mode = Boolean(this.state.registerMode);
    const operation = mode ? "register" : "login";
    const serverUrl = this.currentServerUrl();
    if (mode && this.state.registerPolicy === "closed") {
      this.applyPolicy("closed");
      this.showError(REGISTER_CLOSED_MESSAGE);
      return;
    }

    const username = this.el.username?.value.trim() || "";
    const password = this.el.password?.value || "";
    if (!username || !password) {
      this.showError("请输入用户名和密码");
      return;
    }

    let invite = "";
    if (mode) {
      if (this.state.registerPolicy === "open") {
        this.clearInviteDraft();
      } else {
        invite = this.el.inviteInput?.value.trim() || "";
      }
      if (this.state.registerPolicy === "invite" && !invite) {
        this.applyPolicy("invite");
        if (this.el.inviteInput) {
          this.el.inviteInput.classList.add("field-invalid");
          this.el.inviteInput.setAttribute("aria-invalid", "true");
          this.el.inviteInput.focus();
        }
        this.showError(
          "当前服务器要求填写邀请码，未填写将消耗限流配额且无法注册。请联系管理员或查看服务端 INVITE_CODE。"
        );
        return;
      }
    }

    // 在请求前捕获存储原文；即使之后 storage 事件尚未送达，也能检测其他标签页已经写入的新会话。
    const rawSessionAtSubmit = readRawAuthSession();
    this.clearError();
    const gen = ++this.authSubmitGen;
    this.authAbortController?.abort();
    const requestController = new AbortController();
    this.authAbortController = requestController;
    const { signal } = requestController;
    this.authSubmitting = true;
    this.invalidatePolicyProbe();
    this.renderMode();
    this.onServerChosen?.(serverUrl);

    try {
      let response;
      try {
        // API 只负责请求；持久化推迟到当前提交代次与取消信号再次确认之后，避免迟到响应覆盖新账号。
        if (mode) {
          response = await this.api.registerAccount(serverUrl, username, password, invite, {
            persist: false,
            signal,
          });
        } else {
          response = await this.api.loginAccount(serverUrl, username, password, {
            persist: false,
            signal,
          });
        }
      } catch (err) {
        if (this.isCurrentSubmission(gen, mode, serverUrl) && !signal.aborted) {
          this.handleAuthError(err, { operation, serverUrl, mode });
        }
        return;
      }

      if (!this.isCurrentSubmission(gen, mode, serverUrl) || signal.aborted) return;
      let nextSession;
      try {
        nextSession = createAuthSession(serverUrl, response);
      } catch (err) {
        if (this.isCurrentSubmission(gen, mode, serverUrl) && !signal.aborted) {
          this.handleAuthError(err, { operation, serverUrl, mode });
        }
        return;
      }
      const result = await commitAuthSessionIfUnchanged(rawSessionAtSubmit, nextSession, {
        shouldCommit: () =>
          this.isCurrentSubmission(gen, mode, serverUrl) && !signal.aborted,
      });
      if (result.reason === "stale") return;
      if (result.reason === "storage_error") {
        this.showError("登录成功，但浏览器无法保存登录状态，请检查站点存储权限或清理存储空间");
        return;
      }
      if (result.reason === "conflict") {
        // 存储已被外部会话接管：不清除新会话，也不触发旧账号的 onAuthenticated。
        if (this.el.password) this.el.password.value = "";
        this.clearError();
        try {
          await this.onExternalSessionChange?.(result.currentSession);
        } catch (err) {
          if (this.isCurrentSubmission(gen, mode, serverUrl) && !signal.aborted) {
            this.showError(`外部账号会话同步失败：${err?.message || err}`);
          }
        }
        return;
      }
      // 认证成功即清除秘密草稿，后续同步耗时或失败都不再让密码滞留在隐藏表单中。
      if (this.el.password) this.el.password.value = "";
      if (mode) this.clearInviteDraft();
      this.clearCurrentCooldown();
      this.clearError();
      try {
        await this.onAuthenticated?.({ serverUrl, operation, mode });
      } catch (err) {
        if (this.isCurrentSubmission(gen, mode, serverUrl) && !signal.aborted) {
          this.showError(`账号已登录，但后续同步失败：${err?.message || err}`);
        }
      }
    } finally {
      if (gen === this.authSubmitGen) {
        if (this.authAbortController === requestController) this.authAbortController = null;
        this.authSubmitting = false;
        this.applyPolicy(this.state.registerPolicy);
        this.renderMode();
      }
    }
  }

  /**
   * 会话退出/过期/跨标签页切换时递增提交代次并中止在途认证请求，阻止旧响应落库或重新打开已登录 UI。
   * 用户名与服务器偏好保留以便重新登录，密码、邀请码草稿和内联错误必须清空。
   */
  resetForSession() {
    this.authSubmitGen += 1;
    const requestController = this.authAbortController;
    this.authAbortController = null;
    requestController?.abort();
    this.authSubmitting = false;
    this.invalidatePolicyProbe();
    this.clearError();
    this.clearInviteDraft();
    if (this.el.password) this.el.password.value = "";
    this.applyPolicy(this.state.registerPolicy);
    this.renderMode();
  }

  /** 释放探测与倒计时定时器，并使所有尚未返回的异步结果失效。 */
  destroy() {
    this.resetForSession();
    this.clearAllCooldowns();
  }
}

