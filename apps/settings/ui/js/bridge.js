/* ============================================================================
 * bridge.js —— 唯一后端出口。
 *
 * window.isleBridge 接口：
 *   getConfig() / setConfig(patch, opts) / preview(patch, dryRun)
 *   previewTimeTravel(hDeg) / subscribe(event, cb) / getHealth()
 *   exportConfig() / resetConfig() / getVersion()
 *
 * - MockBridge：内存 + localStorage，约 300 ms 模拟延迟，可注入失败演示回滚。
 *   全部页面在 MockBridge 下可用（file:// 双击打开）。
 * - TauriBridge：仅检测到 window.__TAURI__ 时启用；command 名对齐 §7.7 白名单，
 *   通道为 src-tauri/src/lib.rs 的占位命令，当前不实现产品逻辑。
 * ========================================================================== */

"use strict";

/* 依据 schema 判断补丁中哪些键需重启内核后生效（§7.2 生效方式列） */
function dottedPrefixes(patch) {
  const out = [];
  const walk = (obj, prefix) => {
    Object.entries(obj || {}).forEach(([k, v]) => {
      const dotted = prefix ? `${prefix}.${k}` : k;
      if (v && typeof v === "object" && !Array.isArray(v)) walk(v, dotted);
      else out.push(dotted);
    });
  };
  walk(patch, "");
  return out;
}

function restartKeysIn(patch) {
  const touched = [];
  const walk = (obj, prefix) => {
    Object.entries(obj || {}).forEach(([k, v]) => {
      const dotted = prefix ? `${prefix}.${k}` : k;
      if (v && typeof v === "object" && !Array.isArray(v)) walk(v, dotted);
      else touched.push(dotted);
    });
  };
  walk(patch, "");
  const restart = [];
  forEachField((f) => {
    if (f.effect === "重启内核" && touched.some((t) => t === f.key || t.startsWith(f.key + "."))) {
      restart.push(f.key);
    }
  });
  return restart;
}

/* §4.2.3 luminance 映射：h≥6 → L=0；h≤-6 → L=1；中间 smoothstep */
function luminanceFromH(h) {
  if (h >= 6) return 0;
  if (h <= -6) return 1;
  const t = (6 - h) / 12;
  return t * t * (3 - 2 * t);
}

/* §7.4.3 十档语义表 */
const H_STEPS = [
  { h: -18.0, label: "深夜" },
  { h: -14.0, label: "天文晨昏" },
  { h: -10.0, label: "航海晨昏" },
  { h: -6.0, label: "民用晨昏下界" },
  { h: -2.0, label: "日出前" },
  { h: 2.0, label: "日出后" },
  { h: 6.0, label: "日光下界" },
  { h: 10.0, label: "上午" },
  { h: 14.0, label: "午后" },
  { h: 18.0, label: "正午高位" },
];

function semanticForH(h) {
  let nearest = H_STEPS[0];
  let min = Infinity;
  H_STEPS.forEach((s) => {
    const d = Math.abs(s.h - h);
    if (d < min) { min = d; nearest = s; }
  });
  return nearest.label;
}

function paletteForH(h) {
  if (h >= 6) return { tone: "day", cls: "preview-day" };
  if (h <= -6) return { tone: "night", cls: "preview-night" };
  return { tone: "twilight", cls: "preview-twilight" };
}

/* --------------------------- Mock 实现 --------------------------- */

class MockBridge {
  constructor() {
    this.kind = "mock";
    this.latency = 300;
    this._storeKey = "isledesk.mock.config.v1";
    this._listeners = {};
    this._nextFailure = null; // { code, keys }
    this.config = this._load();
  }

  _load() {
    try {
      const raw = localStorage.getItem(this._storeKey);
      if (raw) return deepMerge(DEFAULT_CONFIG, JSON.parse(raw));
    } catch (_) { /* 损坏则回退默认 */ }
    return deepMerge(DEFAULT_CONFIG, {});
  }

  _persist() {
    try { localStorage.setItem(this._storeKey, JSON.stringify(this.config)); } catch (_) { /* 离线/私有模式忽略 */ }
  }

  _delay(result) {
    return new Promise((resolve) => setTimeout(() => resolve(result), this.latency));
  }

  /** 演示用：武装下一次下发失败（回滚 + 错误码浮层） */
  mockArmFailure(code, keys) { this._nextFailure = { code, keys }; }
  mockDisarmFailure() { this._nextFailure = null; }

  async getConfig() { return this._delay(clone(this.config)); }

  async setConfig(patch, opts = {}) {
    const merged = deepMerge(this.config, patch);
    const prefixes = dottedPrefixes(patch);
    const validation = validateConfig(merged, prefixes);
    const blocking = validation.errors.filter((e) => e.scoped);

    // 内核二次校验（§7.3.5 步骤 3）
    if (blocking.length) {
      return this._delay({
        accepted: false,
        restart_keys: [],
        rejected: blocking.map((e) => ({ key: e.key, code: e.code, message: e.message })),
      });
    }

    // 失败注入演示
    if (this._nextFailure) {
      const injected = this._nextFailure;
      this._nextFailure = null;
      return this._delay({
        accepted: false,
        restart_keys: [],
        rejected: (injected.keys || []).map((key) => ({ key, code: injected.code, message: "模拟内核校验拒绝（演示回滚）" })),
      });
    }

    this.config = merged;
    this._persist();
    return this._delay({
      accepted: true,
      restart_keys: restartKeysIn(patch),
      rejected: [],
      dry_run: !!opts.dryRun,
    });
  }

  async preview(patch, dryRun = true) {
    const merged = deepMerge(this.config, patch || {});
    const h = getPath(merged, "appearance.time_travel.h_deg") ?? 0;
    return this._delay({
      apply: true,
      dry_run: dryRun,
      luminance: luminanceFromH(h),
      palette: paletteForH(h),
      patch: clone(patch || {}),
    });
  }

  async previewTimeTravel(hDeg) {
    const h = Math.min(18, Math.max(-18, Number(hDeg) || 0));
    return this._delay({
      h_deg: h,
      luminance: luminanceFromH(h),
      semantic: semanticForH(h),
      palette: paletteForH(h),
      dry_run: true,
    });
  }

  subscribe(event, cb) {
    (this._listeners[event] = this._listeners[event] || []).push(cb);
    return () => {
      this._listeners[event] = (this._listeners[event] || []).filter((x) => x !== cb);
    };
  }

  async getHealth() {
    return this._delay({
      kernel_online: true,
      schema_version: 1,
      kernel_version: "0.0.1-mock",
      webview2: "present",
      surfaces: [
        { id: "dock", type: "Dock", z_band: "Z1", health: "ok" },
        { id: "topbar", type: "顶栏", z_band: "Z1", health: "ok" },
        { id: "island", type: "岛", z_band: "Z2", health: "ok" },
        { id: "stage", type: "台前调度", z_band: "Z1", health: "ok" },
        { id: "wallpaper", type: "壁纸", z_band: "Z0", health: "ok" },
        { id: "nightlight", type: "夜灯", z_band: "Z0", health: "ok" },
      ],
    });
  }

  async exportConfig() {
    return this._delay(serializeToml(this.config));
  }

  async resetConfig() {
    this.config = deepMerge(DEFAULT_CONFIG, {});
    this._persist();
    return this._delay(clone(this.config));
  }

  async getVersion() {
    return this._delay({
      settings: "0.0.1",
      kernel: "0.0.1-mock",
      schema_version: 1,
      webview2: "present",
    });
  }
}

/* --------------------------- Tauri 占位实现 --------------------------- */

class TauriBridge {
  constructor() {
    this.kind = "tauri";
    this._listeners = {};
  }

  _invoke(cmd, args) {
    // §7.7 白名单 command；其余 command 默认拒绝。
    const t = window.__TAURI__;
    if (t && t.core && typeof t.core.invoke === "function") {
      return t.core.invoke(cmd, args || {});
    }
    return Promise.reject(new Error("Tauri runtime 不可用"));
  }

  async getConfig() { return this._invoke("ipc_get_config"); }
  async setConfig(patch, opts = {}) {
    return this._invoke("ipc_set_config", { patch: { values: patch, dry_run: !!opts.dryRun } });
  }
  async preview(patch, dryRun = true) {
    return this._invoke("ipc_preview", { patch: { values: patch, dry_run: dryRun } });
  }
  async previewTimeTravel(hDeg) {
    return this._invoke("ipc_preview", { patch: { values: { appearance: { time_travel: { h_deg: hDeg } } }, dry_run: true } });
  }
  subscribe(event, cb) {
    (this._listeners[event] = this._listeners[event] || []).push(cb);
    return () => { this._listeners[event] = (this._listeners[event] || []).filter((x) => x !== cb); };
  }
  async getHealth() { return this._invoke("ipc_get_health", {}); }
  async exportConfig() { return this._invoke("settings_export_diag", {}); }
  async resetConfig() { return this._invoke("settings_reset_config", {}); }
  async getVersion() { return this._invoke("ipc_get_config"); }
}

/* --------------------------- TOML 序列化（导出用，纯前端） --------------------------- */

function serializeToml(cfg) {
  const lines = ["schema_version = 1", ""];
  const sections = [
    ["appearance", cfg.appearance],
    ["dock", cfg.dock],
    ["topbar", cfg.topbar],
    ["island", cfg.island],
    ["stage", cfg.stage],
    ["wallpaper", cfg.wallpaper],
    ["nightlight", cfg.nightlight],
    ["titlebar", cfg.titlebar],
    ["advanced", cfg.advanced],
  ];
  const fmt = (v) => {
    if (typeof v === "boolean") return v ? "true" : "false";
    if (typeof v === "number") return String(v);
    if (v === null || v === undefined) return '""';
    return JSON.stringify(String(v));
  };
  sections.forEach(([name, sec]) => {
    if (!sec) return;
    lines.push(`[${name}]`);
    Object.entries(sec).forEach(([k, v]) => {
      if (v && typeof v === "object" && !Array.isArray(v)) {
        if (name === "appearance" && k === "time_travel") {
          lines.push(`[appearance.time_travel]`);
          Object.entries(v).forEach(([kk, vv]) => lines.push(`${kk} = ${fmt(vv)}`));
        }
        return;
      }
      lines.push(`${k} = ${fmt(v)}`);
    });
    lines.push("");
  });
  return lines.join("\n");
}

/* --------------------------- 出口 --------------------------- */

const isTauriRuntime = typeof window !== "undefined" && !!window.__TAURI__;
if (typeof window !== "undefined") {
  window.isleBridge = isTauriRuntime ? new TauriBridge() : new MockBridge();
}
