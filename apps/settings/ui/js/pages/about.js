/* 关于页 · 只读版本信息与表面健康（§7.2.10 / §7.5.2） */

"use strict";

const AboutPage = {
  async mount(container, ctx) {
    const setText = (key, text) => {
      const el = container.querySelector(`[data-field="${key}"]`);
      if (el) el.textContent = text;
    };

    try {
      const version = await ctx.bridge.getVersion();
      setText("about.kernel_version", version.kernel || version.kernel_version || "—");
      setText("about.schema_version", String(version.schema_version ?? "—"));
      setText("about.webview2", version.webview2 || "—");
    } catch (_) {
      setText("about.kernel_version", "不可用");
      setText("about.schema_version", "—");
      setText("about.webview2", "—");
    }

    const healthEl = container.querySelector('[data-field="about.surfaces"]');
    if (healthEl) {
      try {
        const health = await ctx.bridge.getHealth();
        const table = document.createElement("table");
        table.className = "map-table";
        table.innerHTML = `<thead><tr><th>表面</th><th>类型</th><th>层级带</th><th>健康</th></tr></thead>`;
        const tbody = document.createElement("tbody");
        (health.surfaces || []).forEach((s) => {
          const tr = document.createElement("tr");
          tr.innerHTML = `<td class="t-key">${s.id}</td><td>${s.type}</td><td>${s.z_band}</td><td>${s.health === "ok" ? "正常" : s.health}</td>`;
          tbody.appendChild(tr);
        });
        table.appendChild(tbody);
        healthEl.innerHTML = "";
        healthEl.appendChild(table);
      } catch (_) {
        healthEl.textContent = "内核健康状态不可用";
      }
    }
  },
};
