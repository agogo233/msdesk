// @author kongweiguang
// 远程会话 5 步无感链路诊断状态机（3 次轻量 RTT 采抖动 + 独立 128 KiB 上行突发 + 独立 128 KiB 下行突发）：
// 严格校验每次回包的 `probe_id`，防止过期探针串包或单包双向测速把带宽腰斩。

import { computeDiagProbeStats } from "./api.js";

const $ = (id) => document.getElementById(id);

const DIAG_STEPS = [
  { kind: "rtt", upBytes: 0, echoBytes: 0 },
  { kind: "rtt", upBytes: 0, echoBytes: 0 },
  { kind: "rtt", upBytes: 0, echoBytes: 0 },
  { kind: "up", upBytes: 128 * 1024, echoBytes: 0 },
  { kind: "down", upBytes: 0, echoBytes: 128 * 1024 },
];

/**
 * 渲染领域层 8 分支白话链路诊断结论与实测 RTT/抖动/上下行吞吐指标。
 */
export function renderDiagResult(state) {
  const b = state.lastDiagBundle;
  if (!b) return;
  $("diag-result-box").hidden = false;
  $("diag-headline").textContent = b.diagnosis.headline;
  $("diag-detail").textContent = b.diagnosis.detail;
  const m = state.lastDiagMetrics;
  const metricsEl = $("diag-metrics");
  if (metricsEl && m) {
    metricsEl.textContent = `RTT ${m.rtt_avg_ms}ms（抖动 ${m.jitter_ms}ms）· 上行 ${m.uplink_mbps} Mbps · 下行 ${m.downlink_mbps} Mbps`;
  }
}

/**
 * 中止当前挂起的多步链路诊断探针并恢复按钮可用态。
 */
export function abortLinkDiagnosis(state) {
  const p = state.pendingDiagProbe;
  if (p?.timer) clearTimeout(p.timer);
  state.pendingDiagProbe = null;
  const btn = $("btn-run-diag");
  if (btn) {
    btn.disabled = false;
    btn.textContent = "无感链路诊断";
  }
}

/**
 * 发起下一阶段链路探针并设置 5 秒单步超时兜底。
 */
function dispatchNextDiagStep(state, showToast) {
  const p = state.pendingDiagProbe;
  if (!p || !state.transport?.wasm) return;
  const step = DIAG_STEPS[p.stepIndex];
  const probeId = Math.floor(Date.now() * 10 + p.stepIndex);
  const startUs = Math.round(performance.now() * 1000);
  p.currentProbeId = probeId;
  p.stepStartUs = startUs;
  if (p.timer) clearTimeout(p.timer);
  p.timer = setTimeout(() => {
    abortLinkDiagnosis(state);
    showToast("链路诊断超时，请确认对端版本支持 DiagProbe 后重试", 3200);
  }, 5000);
  state.transport.sendControlBytes(
    state.transport.wasm.wasm_encode_diag_probe_request(probeId, startUs, step.upBytes, step.echoBytes)
  );
}

/**
 * 启动 5 步无感双向链路诊断（按钮置忙防连点）。
 */
export function startLinkDiagnosis(state, showToast) {
  if (!state.transport?.wasm || state.pendingDiagProbe) return;
  const btn = $("btn-run-diag");
  if (btn) {
    btn.disabled = true;
    btn.textContent = "诊断中...";
  }
  state.pendingDiagProbe = {
    stepIndex: 0,
    currentProbeId: 0,
    stepStartUs: 0,
    rttSamplesMs: [],
    upBytes: 0,
    upElapsedUs: 0,
    downBytes: 0,
    downElapsedUs: 0,
    hostEnv: null,
    timer: null,
  };
  dispatchNextDiagStep(state, showToast);
}

/**
 * 处理入站 `DiagProbeResponse`：严格校验 `probe_id` 后推进状态机，完成全部 5 步后调用 WASM 归因评估。
 */
export function handleDiagProbeResponse(state, res, showToast) {
  const p = state.pendingDiagProbe;
  if (!p || !res || Number(res.probe_id) !== p.currentProbeId) return;
  const elapsedUs = Math.max(1, Math.round(performance.now() * 1000) - p.stepStartUs);
  const step = DIAG_STEPS[p.stepIndex];
  if (res.host_env) p.hostEnv = res.host_env;

  if (step.kind === "rtt") {
    p.rttSamplesMs.push(Math.max(1, elapsedUs / 1000));
  } else if (step.kind === "up") {
    p.upBytes = step.upBytes;
    p.upElapsedUs = elapsedUs;
  } else if (step.kind === "down") {
    p.downBytes = res.downlink_payload?.length || 0;
    p.downElapsedUs = elapsedUs;
  }

  p.stepIndex += 1;
  if (p.stepIndex < DIAG_STEPS.length) {
    dispatchNextDiagStep(state, showToast);
    return;
  }

  const metrics = computeDiagProbeStats({
    rttSamplesMs: p.rttSamplesMs,
    uplinkBytes: p.upBytes,
    uplinkElapsedUs: p.upElapsedUs,
    downlinkBytes: p.downBytes,
    downlinkElapsedUs: p.downElapsedUs,
  });
  const report = {
    path_mode:
      state.telemetry.linkMode === "p2p_lan"
        ? "Lan"
        : state.telemetry.linkMode === "p2p_wan"
          ? "DirectIpv4"
          : "Relay",
    ...metrics,
    loss_percent: 0,
    local_env: {
      nat_kind: "Unknown",
      has_global_ipv6: false,
      tun_interface: null,
      proxy_detected: false,
      hw_encode: false,
      capture_backend: "browser",
      missing_permissions: [],
    },
    remote_env: p.hostEnv,
    same_lan_mdns_missed: false,
  };
  const endpoints = [state.settings.serverUrl, state.settings.relayUrl].filter(Boolean);
  try {
    state.lastDiagBundle = state.transport.wasm.wasm_evaluate_diagnosis(report, endpoints);
    state.lastDiagMetrics = metrics;
  } catch (err) {
    showToast?.(`链路诊断汇总失败：${err?.message || err}`, 3200);
  } finally {
    abortLinkDiagnosis(state);
    renderDiagResult(state);
  }
}
