/* ============================================================================
 * app.js —— 设置台主程序：导航、页面渲染、800ms 防抖下发、失败整窗回滚。
 * 后端出口唯一：window.isleBridge（见 bridge.js）。
 * ========================================================================== */

"use strict";

/* ------------------------------ DOM 工具 ------------------------------ */

function el(tag, attrs = {}, children = []) {
  const node = document.createElement(tag);
  Object.entries(attrs).forEach(([k, v]) => {
    if (k === "class") node.className = v;
    else if (k === "text") node.textContent = v;
    else if (k.startsWith("on")) node.addEventListener(k.slice(2), v);
    else if (v !== null && v !== undefined) node.setAttribute(k, v);
  });
  (Array.isArray(children) ? children : [children]).forEach((c) => {
    if (c == null) return;
    node.appendChild(typeof c === "string" ? document.createTextNode(c) : c);
  });
  return node;
}

function nestedPatch(dotted, value) {
  const out = {};
  let cur = out;
  const parts = dotted.split(".");
  parts.forEach((p, i) => {
    if (i === parts.length - 1) cur[p] = value;
    else { cur[p] = {}; cur = cur[p]; }
  });
  return out;
}

function patchPrefixes(patch) {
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

/* ------------------------------ 应用外壳 ------------------------------ */

const App = {
  pendingPatch: {},
  saveTimer: null,
  lastPatch: null,
  lastOpts: null,
  overlayOpen: false,

  init() {
    this.root = document.querySelector(".isle-root");
    this.railEl = document.querySelector(".rail-nav");
    this.contentEl = document.querySelector(".isle-content");
    this.headerTitle = document.querySelector(".header-title");
    this.healthPill = document.querySelector("[data-role='health']");

    this.buildNav();
    this.bindEsc();

    Router.init();
    Router.subscribe((id) => this.renderPage(id));

    this.bootstrap();
  },

  async bootstrap() {
    this.root.querySelector("[data-role='bridge-hint']").textContent =
      window.isleBridge.kind === "tauri" ? "TauriBridge · IPC 占位" : "MockBridge · 离线可用";
    // 拉取已提交配置；Mock 下读内存 / localStorage
    try {
      const cfg = await window.isleBridge.getConfig();
      store.committed = deepMerge(DEFAULT_CONFIG, cfg);
      store.draft = deepMerge(store.committed, {});
    } catch (_) { /* 保持默认 */ }

    this.refreshHealth();
    this.renderPage(Router.current);
  },

  buildNav() {
    PAGES.forEach((page, i) => {
      const item = el("button", { class: "rail-item", "data-id": page.id, type: "button" }, [
        el("span", { class: "rail-index", text: String(i + 1).padStart(2, "0") }),
        el("span", { text: page.nav }),
      ]);
      item.addEventListener("click", () => Router.navigate(page.id));
      this.railEl.appendChild(item);
    });
  },

  bindEsc() {
    document.addEventListener("keydown", (e) => {
      if (e.key === "Escape" && this.overlayOpen) {
        const backdrop = document.querySelector(".overlay-backdrop");
        if (backdrop) backdrop.click();
      }
    });
  },

  async refreshHealth() {
    try {
      const h = await window.isleBridge.getHealth();
      const dot = this.healthPill.querySelector(".health-dot");
      if (dot) dot.classList.toggle("off", !h.kernel_online);
      this.healthPill.querySelector("[data-role='health-text']").textContent =
        h.kernel_online ? `内核在线 · ${h.kernel_version || ""}` : "内核失联";
    } catch (_) {
      this.healthPill.querySelector("[data-role='health-text']").textContent = "状态未知";
    }
  },

  /* ------------------------------ 页面渲染 ------------------------------ */

  renderPage(id) {
    const page = getPage(id);
    if (!page) return;

    // 导航态
    this.railEl.querySelectorAll(".rail-item").forEach((n) => {
      n.classList.toggle("is-active", n.dataset.id === id);
    });

    this.headerTitle.innerHTML = "";
    this.headerTitle.append(
      el("div", { class: "t-page-title", text: page.nav }),
      el("div", { class: "t-desc", text: `${page.section} · ${page.desc}` })
    );

    this.contentEl.innerHTML = "";
    const groupsWrap = el("div", { class: "page-groups" });

    page.groups.forEach((group) => {
      const card = el("section", { class: "glass" });
      card.appendChild(el("div", { class: "group-head" }, [
        el("h2", { class: "t-group-title", text: group.title }),
      ]));
      const fieldsWrap = el("div", { class: "fields" });
      group.fields.forEach((field) => this.renderField(fieldsWrap, field));
      card.appendChild(fieldsWrap);
      groupsWrap.appendChild(card);
    });

    this.contentEl.appendChild(groupsWrap);

    if (page.docRef) {
      const note = el("div", {
        class: "page-footnote",
        text: `字段取自开发文档 ${page.docRef} · 改动经 MockBridge 草稿态演示；dry-run 预览不落内核`,
      });
      this.contentEl.appendChild(note);
    }

    // 外观页附加：四套材质演示位（§6.8.1，预览用，不进配置）
    if (id === "appearance") this.appendShowcase(groupsWrap);

    // 页面级挂载钩子
    if (id === "advanced") AdvancedPage.mount(this.contentEl, this.ctx());
    if (id === "about") AboutPage.mount(this.contentEl, this.ctx());
  },

  appendShowcase(wrap) {
    const card = el("section", { class: "glass" });
    card.appendChild(el("div", { class: "group-head" }, [
      el("h2", { class: "t-group-title", text: "材质预览 · 四套风格" }),
    ]));
    const grid = el("div", { class: "mat-showcase" });

    const tile = (cls, title, desc) => el("div", { class: `mat-tile ${cls}` }, [
      el("div", { class: "ps-title", text: title }),
      el("div", { class: "t-desc", text: desc }),
    ]);

    grid.appendChild(tile("mat-acrylic", "亚克力 acrylic", "底 12% · 模糊 30 DIP · 圆角 16"));
    grid.appendChild(tile("mat-neumorph", "轻拟物 neumorph", "实心 · 双影 · 顶部内高光 · 圆角 20"));
    grid.appendChild(tile("glass", "液态玻璃 liquid-glass", "底 18% · 模糊 12 DIP · 双层 sheen · 主角材质"));

    const pixelTile = el("div", { class: "mat-tile mat-pixel-dark" }, [
      el("div", { class: "ps-title", text: "像素方块 pixel" }),
      el("div", { class: "t-desc", text: "硬边 · 2px 描边 · 2px 偏移硬影 · 无模糊" }),
      el("div", { class: "mat-tile mat-pixel-light", style: "min-height:56px; margin-top:auto" }, [
        el("div", { class: "ps-title", text: "亮色变体" }),
      ]),
    ]);
    grid.appendChild(pixelTile);

    card.appendChild(grid);
    wrap.appendChild(card);
  },

  ctx() {
    return {
      store,
      bridge: window.isleBridge,
      toast: (m, k) => this.toast(m, k),
      confirm: (t, b) => this.confirm(t, b),
      requestSave: (patch, opts) => this.scheduleSave(patch, opts),
    };
  },

  effectBadge(effect) {
    if (effect === "即时") return el("span", { class: "badge badge-immediate", text: "即时" });
    if (effect === "重启内核") return el("span", { class: "badge badge-restart", text: "重启内核" });
    return el("span", { class: "badge badge-na", text: "—" });
  },

  renderField(wrap, field) {
    const row = el("div", { class: "field", "data-key": field.key });
    if (field.fixed) row.classList.add("is-readonly");

    const main = el("div", { class: "field-main" });
    const labelRow = el("div", { class: "field-label-row" }, [
      el("span", { class: "t-field-label", text: field.label }),
      this.effectBadge(field.effect),
    ]);
    main.appendChild(labelRow);
    if (field.desc) main.appendChild(el("div", { class: "t-desc field-desc", text: field.desc }));

    const wireKey = field.wire || field.key;
    main.appendChild(el("div", { class: "field-key" }, [
      el("span", { class: "t-key", text: wireKey }),
    ]));
    main.appendChild(el("div", { class: "field-error", role: "alert" }));

    const control = el("div", { class: "field-control" });

    const value = store.get(field.key);

    switch (field.type) {
      case "bool": this.renderBool(row, control, field, value); break;
      case "enum": this.renderEnum(row, control, field, value); break;
      case "number":
        if (field.special !== "time-travel") this.renderNumber(row, control, field, value);
        break;
      case "string": this.renderString(row, control, field, value); break;
      case "readonly": this.renderReadonly(row, control, field, value); break;
      case "action": this.renderAction(row, control, field); break;
      case "map-tier":
        row.classList.add("wide");
        control.classList.add("visually-hidden");
        main.appendChild(this.mapContainer((c) => TitlebarPage.render(c, this.ctx())));
        break;
      case "map-hotkey":
        row.classList.add("wide");
        control.classList.add("visually-hidden");
        main.appendChild(this.mapContainer((c) => AutomationPage.render(c, this.ctx())));
        break;
      case "readonly-surfaces":
        row.classList.add("wide");
        control.classList.add("visually-hidden");
        main.appendChild(el("div", { "data-field": field.key }));
        break;
      default: break;
    }

    row.append(main, control);

    if (field.special === "time-travel") {
      row.classList.add("wide");
      control.classList.add("visually-hidden");
      main.appendChild(this.mapContainer((c) => AppearancePage.render(c, this.ctx())));
    }

    wrap.appendChild(row);
  },

  mapContainer(mountFn) {
    const c = el("div", { class: "map-host" });
    queueMicrotask(() => mountFn(c));
    return c;
  },

  renderBool(row, control, field, value) {
    const sw = el("button", {
      class: "switch",
      type: "button",
      role: "switch",
      "aria-checked": String(!!value),
      "aria-label": field.label,
    }, [el("span", { class: "knob" })]);
    if (field.fixed) {
      sw.disabled = true;
      sw.tabIndex = -1;
      sw.setAttribute("aria-disabled", "true");
    }
    sw.addEventListener("click", () => {
      if (sw.disabled) return;
      const next = !store.get(field.key);
      sw.setAttribute("aria-checked", String(next));
      this.onFieldChange(field, next);
    });
    control.appendChild(sw);
  },

  renderEnum(row, control, field, value) {
    const seg = el("div", { class: "segmented", role: "group", "aria-label": field.label });
    field.options.forEach((opt) => {
      const btn = el("button", {
        type: "button",
        "aria-pressed": String(opt.value === value),
        "aria-label": opt.label,
        text: opt.label,
      });
      if (field.fixed) {
        btn.disabled = true;
        btn.tabIndex = -1;
        btn.setAttribute("aria-disabled", "true");
      }
      btn.addEventListener("click", () => {
        if (btn.disabled) return;
        seg.querySelectorAll("button").forEach((b) => b.setAttribute("aria-pressed", "false"));
        btn.setAttribute("aria-pressed", "true");
        this.onFieldChange(field, opt.value);
      });
      seg.appendChild(btn);
    });
    control.appendChild(seg);
  },

  renderNumber(row, control, field, value) {
    const input = el("input", {
      class: "input-number",
      type: "number",
      step: field.step ?? 1,
      "aria-label": field.label,
    });
    if (field.min !== undefined) input.min = field.min;
    if (field.max !== undefined) input.max = field.max;
    if (value !== null && value !== undefined) {
      input.value = value;
      input.setAttribute("value", value);
    }
    if (field.fixed) {
      input.disabled = true;
      input.tabIndex = -1;
      input.setAttribute("aria-disabled", "true");
    }

    const hint = el("span", { class: "field-hint", text: `${field.min}–${field.max}${field.unit ? " " + field.unit : ""}` });

    input.addEventListener("change", () => this.onFieldChange(field, input.value));
    input.addEventListener("input", () => {
      row.classList.remove("is-invalid");
      row.querySelector(".field-error").textContent = "";
    });

    control.append(input, hint);
  },

  renderString(row, control, field, value) {
    const input = el("input", {
      class: "input-text",
      type: "text",
      "aria-label": field.label,
      placeholder: field.placeholder || "",
    });
    input.value = value ?? "";
    input.setAttribute("value", value ?? "");
    if (field.fixed) {
      input.disabled = true;
      input.tabIndex = -1;
      input.setAttribute("aria-disabled", "true");
    }
    input.addEventListener("change", () => this.onFieldChange(field, input.value));
    control.appendChild(input);
  },

  renderReadonly(row, control, field, value) {
    const text = value === null || value === undefined || value === "" ? "—" : String(value);
    const display = el("span", { class: "t-value", text });
    display.setAttribute("data-field", field.key);
    control.appendChild(display);
  },

  renderAction(row, control, field) {
    const btn = el("button", {
      class: field.danger ? "btn btn-danger-ghost" : "btn btn-primary",
      type: "button",
      "data-action": field.action,
      text: field.label,
    });
    control.appendChild(btn);
  },

  /* ------------------------------ 变更与下发 ------------------------------ */

  coerce(field, raw) {
    if (field.type === "bool") return !!raw;
    if (field.type === "enum") return raw;
    if (field.type === "string") return raw === undefined ? "" : String(raw);
    if (field.type === "number") {
      if (field.allowEmpty && (raw === "" || raw === null || raw === undefined)) return null;
      const n = Number(raw);
      return Number.isNaN(n) ? raw : n;
    }
    return raw;
  },

  onFieldChange(field, raw) {
    const value = this.coerce(field, raw);
    store.set(field.key, value);

    // 本地草稿校验：非法输入即时标红，阻止下发（§7.3.5 步骤 1）
    const validation = store.validate([field.key]);
    const err = validation.errors.find((e) => e.key === field.key && e.scoped);
    const row = this.contentEl.querySelector(`[data-key="${CSS.escape(field.key)}"]`);
    if (row) {
      if (err) {
        row.classList.add("is-invalid");
        row.querySelector(".field-error").textContent = `${err.code} · ${err.message}`;
        return; // 越界 / 互斥 / 依赖不成立，不下发
      }
      row.classList.remove("is-invalid");
      row.querySelector(".field-error").textContent = "";
    }

    this.scheduleSave(nestedPatch(field.key, value), { dryRun: !!field.dryRun });
  },

  scheduleSave(patch, opts = {}) {
    this.pendingPatch = deepMerge(this.pendingPatch, patch);
    this.lastOpts = opts;
    clearTimeout(this.saveTimer);
    // 800ms 防抖（§7.3.5）
    this.saveTimer = setTimeout(() => this.flushSave(), 800);
  },

  async flushSave() {
    if (!Object.keys(this.pendingPatch).length) return;
    const patch = this.pendingPatch;
    this.pendingPatch = {};
    this.lastPatch = patch;

    const prefixes = patchPrefixes(patch);
    const validation = store.validate(prefixes);
    const blocking = validation.errors.filter((e) => e.scoped);
    if (blocking.length) {
      this.markInvalid(blocking);
      this.toast("存在非法输入，已阻止下发", "error");
      return;
    }

    try {
      const result = await window.isleBridge.setConfig(patch, this.lastOpts || {});
      if (result.accepted) {
        store.commit(patch);
        const restart = (result.restart_keys || []).length > 0;
        this.toast(restart ? "已保存 · 重启内核后生效" : "已应用 · 即时生效", restart ? "warn" : "ok");
      } else {
        // 失败：两阶段回滚 —— 回滚中 → 已回滚，整窗恢复上一版值 + 错误码 + 重试 / 撤销
        await this.rollbackWithVisual(result.rejected || []);
      }
    } catch (e) {
      await this.rollbackWithVisual([{ key: "—", code: "E_INTERNAL", message: String(e.message || e) }]);
    }
  },

  markInvalid(errors) {
    errors.forEach((err) => {
      const row = this.contentEl.querySelector(`[data-key="${CSS.escape(err.key)}"]`);
      if (!row) return;
      row.classList.add("is-invalid");
      row.querySelector(".field-error").textContent = `${err.code} · ${err.message}`;
    });
  },

  /* ------------------------------ 浮层与提示 ------------------------------ */

  toast(message, kind = "ok") {
    let stack = document.querySelector(".toast-stack");
    if (!stack) {
      stack = el("div", { class: "toast-stack", role: "status" });
      document.body.appendChild(stack);
    }
    const t = el("div", { class: `toast is-${kind}`, text: message });
    stack.appendChild(t);
    setTimeout(() => { t.style.opacity = "0"; setTimeout(() => t.remove(), 200); }, 3500);
  },

  confirm(title, body) {
    return new Promise((resolve) => {
      const backdrop = el("div", { class: "overlay-backdrop" });
      const card = el("div", { class: "overlay-card", role: "dialog", "aria-modal": "true", "aria-label": title });
      card.append(
        el("h3", { text: title }),
        el("p", { class: "t-desc", text: body })
      );
      const actions = el("div", { class: "overlay-actions" });
      const cancel = el("button", { class: "btn", type: "button", text: "取消" });
      const ok = el("button", { class: "btn btn-primary", type: "button", text: "确认" });
      const done = (v) => { backdrop.remove(); this.overlayOpen = false; resolve(v); };
      cancel.addEventListener("click", () => done(false));
      ok.addEventListener("click", () => done(true));
      backdrop.addEventListener("click", (e) => { if (e.target === backdrop) done(false); });
      actions.append(cancel, ok);
      card.appendChild(actions);
      backdrop.appendChild(card);
      document.body.appendChild(backdrop);
      this.overlayOpen = true;
      ok.focus();
    });
  },

  /* 两阶段回滚：先「回滚中…」锁定控件，恢复提交态后重渲染，再呈现「已回滚」结果。 */
  async rollbackWithVisual(rejected) {
    this.root.classList.add("is-rollbacking");
    const overlay = this.buildRollbackOverlay(
      "回滚中…",
      "正在恢复到上一版已提交配置，请稍候。",
      rejected,
      { busy: true }
    );
    document.body.appendChild(overlay.backdrop);
    this.overlayOpen = true;

    await new Promise((resolve) => setTimeout(resolve, 480));
    store.rollback();
    this.renderPage(Router.current);

    this.root.classList.remove("is-rollbacking");
    overlay.titleEl.textContent = "已回滚到上一版";
    overlay.bodyEl.textContent = "内核校验未接受本次草稿；整窗值已恢复到上次已提交配置，可重试或撤销本次草稿改动。";
    overlay.busyEl.style.display = "none";
    overlay.actions.style.display = "";
    this.overlayOpen = true;
    overlay.retry.focus();
  },

  buildRollbackOverlay(title, body, rejected, opts = {}) {
    const backdrop = el("div", { class: "overlay-backdrop" });
    const card = el("div", { class: "overlay-card", role: "dialog", "aria-modal": "true", "aria-label": "下发失败" });
    const titleEl = el("h3", { text: title });
    const bodyEl = el("p", { class: "t-desc", text: body });
    const busyEl = el("div", { class: "rollback-busy" }, [
      el("span", { class: "rollback-spinner", "aria-hidden": "true" }),
      el("span", { text: "回滚中…" }),
    ]);
    const list = el("div", {});
    rejected.forEach((r) => {
      list.append(
        el("div", { class: "err-code", text: r.code }),
        el("div", { class: "t-desc", text: `${r.key}${r.message ? " · " + r.message : ""}` })
      );
    });

    const actions = el("div", { class: "overlay-actions" });
    if (opts.busy) actions.style.display = "none";
    const undo = el("button", { class: "btn", type: "button", text: "撤销" });
    const retry = el("button", { class: "btn btn-primary", type: "button", text: "重试" });
    const close = () => { backdrop.remove(); this.overlayOpen = false; };
    undo.addEventListener("click", () => { close(); this.toast("已撤销本次草稿改动", "warn"); });
    retry.addEventListener("click", () => {
      close();
      if (this.lastPatch) {
        this.pendingPatch = this.lastPatch;
        this.flushSave();
      }
    });
    backdrop.addEventListener("click", (e) => { if (e.target === backdrop) close(); });
    actions.append(undo, retry);

    card.append(titleEl, bodyEl, busyEl, list, actions);
    backdrop.appendChild(card);
    return { backdrop, titleEl, bodyEl, busyEl, actions, retry };
  },
};

document.addEventListener("DOMContentLoaded", () => App.init());
