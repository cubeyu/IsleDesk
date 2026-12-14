/* 自动化页 · 全局热键绑定表（§7.2.9 / §4.5.5 / §4.5.6） */

"use strict";

const HOTKEY_ACTIONS = {
  "toggle-dock": "切换 Dock 显隐",
  "toggle-topbar": "切换顶栏",
  "toggle-stage": "台前调度总览",
  "toggle-nightlight": "夜灯开关",
  "toggle-island": "岛聚焦",
};

const MODIFIER_OPTIONS = ["Alt", "Ctrl", "Win", "Shift"];

const AutomationPage = {
  render(container, ctx) {
    const wrap = document.createElement("div");
    wrap.innerHTML = `
      <table class="map-table">
        <thead>
          <tr><th>动作</th><th style="width:220px">修饰键</th><th style="width:120px">主键</th><th>组合</th></tr>
        </thead>
        <tbody data-role="rows"></tbody>
      </table>`;
    container.appendChild(wrap);
    const rowsEl = wrap.querySelector('[data-role="rows"]');

    const readBindings = () => ctx.store.get("hotkeys.bindings") || {};

    const sync = () => {
      const bindings = readBindings();
      rowsEl.innerHTML = "";
      Object.entries(HOTKEY_ACTIONS).forEach(([action, label]) => {
        const b = bindings[action] || { modifiers: [], key: "", label: "" };
        const tr = document.createElement("tr");

        const tdAction = document.createElement("td");
        tdAction.textContent = label;
        const actionKey = document.createElement("div");
        actionKey.className = "t-key";
        actionKey.textContent = action;
        tdAction.appendChild(actionKey);

        const tdMod = document.createElement("td");
        MODIFIER_OPTIONS.forEach((mod) => {
          const chip = document.createElement("label");
          chip.style.display = "inline-flex";
          chip.style.alignItems = "center";
          chip.style.gap = "4px";
          chip.style.marginRight = "8px";
          const cb = document.createElement("input");
          cb.type = "checkbox";
          cb.checked = b.modifiers.includes(mod);
          if (cb.checked) cb.setAttribute("checked", "checked");
          cb.setAttribute("aria-label", `${label} 修饰键 ${mod}`);
          cb.addEventListener("change", () => {
            const nextMods = cb.checked
              ? [...new Set([...b.modifiers, mod])]
              : b.modifiers.filter((m) => m !== mod);
            updateBinding(action, { modifiers: nextMods, key: b.key });
          });
          const span = document.createElement("span");
          span.className = "t-key";
          span.textContent = mod;
          chip.append(cb, span);
          tdMod.appendChild(chip);
        });

        const tdKey = document.createElement("td");
        const keyInput = document.createElement("input");
        keyInput.className = "input-text";
        keyInput.style.minWidth = "80px";
        keyInput.value = b.key;
        keyInput.setAttribute("value", b.key);
        keyInput.placeholder = "Key";
        keyInput.setAttribute("aria-label", `${label} 主键`);
        keyInput.addEventListener("change", () => {
          updateBinding(action, { modifiers: b.modifiers, key: keyInput.value.trim() });
        });
        tdKey.appendChild(keyInput);

        const tdLabel = document.createElement("td");
        tdLabel.className = "t-key";
        tdLabel.textContent = b.label || "—";

        tr.append(tdAction, tdMod, tdKey, tdLabel);
        rowsEl.appendChild(tr);
      });
    };

    const updateBinding = (action, patch) => {
      const bindings = readBindings();
      const label = [...patch.modifiers, patch.key].filter(Boolean).join("+");
      const next = { ...bindings, [action]: { ...patch, label } };
      ctx.store.set("hotkeys.bindings", next);
      ctx.requestSave({ hotkeys: { bindings: next } });
      sync();
    };

    sync();
  },
};
