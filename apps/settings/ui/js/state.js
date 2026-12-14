/* ============================================================================
 * 状态管理：committed（已下发）/ draft（本地草稿）双层；草稿失败可整窗回滚。
 * 校验规则对齐 §7.3.4，错误码对齐 §7.5.3。
 * ========================================================================== */

"use strict";

function clone(v) {
  return v === undefined ? undefined : JSON.parse(JSON.stringify(v));
}

function getPath(obj, dotted) {
  return dotted.split(".").reduce((acc, part) => (acc == null ? acc : acc[part]), obj);
}

function setPath(obj, dotted, value) {
  const parts = dotted.split(".");
  let cur = obj;
  for (let i = 0; i < parts.length - 1; i++) {
    if (cur[parts[i]] == null || typeof cur[parts[i]] !== "object") cur[parts[i]] = {};
    cur = cur[parts[i]];
  }
  cur[parts[parts.length - 1]] = value;
}

function deepMerge(base, patch) {
  const out = clone(base);
  Object.keys(patch || {}).forEach((k) => {
    const pv = patch[k];
    if (pv && typeof pv === "object" && !Array.isArray(pv) && out[k] && typeof out[k] === "object") {
      out[k] = deepMerge(out[k], pv);
    } else {
      out[k] = clone(pv);
    }
  });
  return out;
}

/* §7.3.4 校验：返回 { ok, errors: [{ key, code, message }] }
 * scopePrefixes 可选：仅判断本次补丁触及的键前缀；范围外的既有状态不阻断本次下发。 */
function validateConfig(cfg, scopePrefixes) {
  const errors = [];
  const inScope = (key) => !scopePrefixes || scopePrefixes.some((p) => key === p || key.startsWith(p + "."));
  const num = (v) => (v === null || v === "" || v === undefined ? null : Number(v));

  /* schema 驱动的通用校验：数值范围 + 枚举成员（字段描述符来自 schema.js） */
  forEachField((f) => {
    const v = getPath(cfg, f.key);
    if (f.type === "number" && f.min !== undefined) {
      const n = num(v);
      if (n === null) return;
      if (Number.isNaN(n) || n < f.min || n > f.max) {
        errors.push({
          key: f.key,
          code: "E_CONFIG_RANGE",
          message: `${f.label} 须在 [${f.min}, ${f.max}]${f.unit ? " " + f.unit : ""}`,
        });
      }
    } else if (f.type === "enum" && Array.isArray(f.options) && v != null) {
      if (!f.options.some((o) => o.value === v)) {
        errors.push({ key: f.key, code: "E_CONFIG_TYPE", message: `${f.label} 取值不在允许枚举内` });
      }
    }
  });

  // 外观：经纬度 / 高度角范围
  const lat = num(getPath(cfg, "appearance.lat"));
  const lon = num(getPath(cfg, "appearance.lon"));
  if (lat !== null && (Number.isNaN(lat) || lat < -90 || lat > 90)) {
    errors.push({ key: "appearance.lat", code: "E_CONFIG_RANGE", message: "纬度须在 [-90.0, 90.0]" });
  }
  if (lon !== null && (Number.isNaN(lon) || lon < -180 || lon > 180)) {
    errors.push({ key: "appearance.lon", code: "E_CONFIG_RANGE", message: "经度须在 [-180.0, 180.0]" });
  }
  const h = num(getPath(cfg, "appearance.time_travel.h_deg"));
  if (h !== null && (Number.isNaN(h) || h < -18 || h > 18)) {
    errors.push({ key: "appearance.time_travel.h_deg", code: "E_CONFIG_RANGE", message: "高度角须在 [-18.0, +18.0]" });
  }

  // 互斥：manual 必须提供合法经纬度
  const mode = getPath(cfg, "appearance.location_mode");
  if (mode === "manual" && (lat === null || lon === null || Number.isNaN(lat) || Number.isNaN(lon))) {
    errors.push({ key: "appearance.lat", code: "E_CONFIG_MUTEX", message: "手动位置来源下必须提供合法经纬度" });
  }

  // 夜灯色温顺序与范围
  const kMax = num(getPath(cfg, "nightlight.k_max"));
  const kMin = num(getPath(cfg, "nightlight.k_min"));
  if (kMax !== null && (Number.isNaN(kMax) || kMax < 4000 || kMax > 6500)) {
    errors.push({ key: "nightlight.k_max", code: "E_CONFIG_RANGE", message: "最高色温须在 [4000, 6500] K" });
  }
  if (kMin !== null && (Number.isNaN(kMin) || kMin < 2700 || kMin > 4000)) {
    errors.push({ key: "nightlight.k_min", code: "E_CONFIG_RANGE", message: "最低色温须在 [2700, 4000] K" });
  }
  if (kMin !== null && kMax !== null && kMin > kMax) {
    errors.push({ key: "nightlight.k_min", code: "E_CONFIG_RANGE", message: "最低色温须 ≤ 最高色温" });
  }

  // 壁纸交叉淡入
  const cross = num(getPath(cfg, "wallpaper.crossfade_s"));
  if (cross !== null && (Number.isNaN(cross) || cross < 0.5 || cross > 6.0)) {
    errors.push({ key: "wallpaper.crossfade_s", code: "E_CONFIG_RANGE", message: "交叉淡入须在 [0.5, 6.0] s" });
  }

  // 依赖：image 模式必须有图片路径
  if (getPath(cfg, "wallpaper.mode") === "image") {
    const p = getPath(cfg, "wallpaper.image_path");
    if (!p || !String(p).trim()) {
      errors.push({ key: "wallpaper.image_path", code: "E_CONFIG_DEPENDENCY", message: "图片模式下必须提供非空图片路径" });
    }
  }

  // 看门狗：判挂 > 心跳
  const hb = num(getPath(cfg, "advanced.watchdog_heartbeat_s"));
  const dead = num(getPath(cfg, "advanced.watchdog_dead_s"));
  if (hb !== null && dead !== null && dead <= hb) {
    errors.push({ key: "advanced.watchdog_dead_s", code: "E_CONFIG_DEPENDENCY", message: "判挂时长必须大于心跳间隔" });
  }

  // 热键完整性 + 黑名单
  const bindings = getPath(cfg, "hotkeys.bindings") || {};
  Object.entries(bindings).forEach(([action, b]) => {
    if (!b || !b.key || !Array.isArray(b.modifiers) || b.modifiers.length === 0) {
      errors.push({ key: `hotkeys.bindings.${action}`, code: "E_CONFIG_CONFLICT", message: "修饰键 + 主键必须完整" });
      return;
    }
    const hit = HOTKEY_BLACKLIST.find((x) => x.key === b.key && x.modifiers.every((m) => b.modifiers.includes(m)));
    if (hit) {
      errors.push({ key: `hotkeys.bindings.${action}`, code: "E_CONFIG_CONFLICT", message: `命中系统键黑名单：${hit.label}` });
    }
  });

  errors.forEach((e) => { e.scoped = inScope(e.key); });
  return { ok: errors.filter((e) => e.scoped).length === 0, errors };
}

class StateStore {
  constructor(defaults) {
    this.defaults = clone(defaults);
    this.committed = clone(defaults);
    this.draft = clone(defaults);
    this.listeners = [];
  }

  subscribe(fn) {
    this.listeners.push(fn);
    return () => { this.listeners = this.listeners.filter((x) => x !== fn); };
  }

  _emit() { this.listeners.forEach((fn) => fn()); }

  get(key) { return getPath(this.draft, key); }

  set(key, value) {
    setPath(this.draft, key, value);
    this._emit();
  }

  /** 下发成功后：把草稿并入已提交快照 */
  commit(patch) {
    this.committed = deepMerge(this.committed, patch);
    this.draft = clone(this.committed);
    this._emit();
  }

  /** 下发失败：整窗回滚到上一版已提交值 */
  rollback() {
    this.draft = clone(this.committed);
    this._emit();
  }

  reset() {
    this.committed = clone(this.defaults);
    this.draft = clone(this.defaults);
    this._emit();
  }

  validate(scopePrefixes) { return validateConfig(this.draft, scopePrefixes); }
}

const store = new StateStore(DEFAULT_CONFIG);
