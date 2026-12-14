/* 标题栏页 · per-app 覆盖表（§7.2.8：键 = 可执行文件名；值 = A/B/C） */

"use strict";

const TitlebarPage = {
  TIERS: ["A", "B", "C"],

  render(container, ctx) {
    const wrap = document.createElement("div");
    wrap.className = "map-wrap";
    wrap.innerHTML = `
      <table class="map-table">
        <thead>
          <tr><th>可执行文件</th><th style="width:120px">Tier</th><th style="width:48px"></th></tr>
        </thead>
        <tbody data-role="rows"></tbody>
      </table>
      <div style="margin-top:12px">
        <button class="btn" data-role="add" type="button">添加覆盖项</button>
      </div>`;
    container.appendChild(wrap);

    const rowsEl = wrap.querySelector('[data-role="rows"]');
    const addBtn = wrap.querySelector('[data-role="add"]');

    const readMap = () => ctx.store.get("titlebar.overrides") || {};

    const sync = () => {
      const map = readMap();
      rowsEl.innerHTML = "";
      Object.entries(map).forEach(([exe, tier]) => {
        const tr = document.createElement("tr");

        const tdExe = document.createElement("td");
        const exeInput = document.createElement("input");
        exeInput.className = "input-text";
        exeInput.value = exe;
        exeInput.setAttribute("value", exe);
        exeInput.placeholder = "example.exe";
        exeInput.setAttribute("aria-label", `可执行文件名（${exe}）`);
        exeInput.addEventListener("change", () => {
          const next = { ...readMap() };
          delete next[exe];
          const name = exeInput.value.trim();
          if (name) next[name] = tier;
          ctx.store.set("titlebar.overrides", next);
          ctx.requestSave({ titlebar: { overrides: next } });
          sync();
        });
        tdExe.appendChild(exeInput);

        const tdTier = document.createElement("td");
        const sel = document.createElement("select");
        sel.className = "input-text";
        sel.setAttribute("aria-label", `Tier（${exe}）`);
        this.TIERS.forEach((t) => {
          const opt = document.createElement("option");
          opt.value = t;
          opt.textContent = `Tier ${t}`;
          if (tier === t) opt.selected = true;
          sel.appendChild(opt);
        });
        sel.addEventListener("change", () => {
          const next = { ...readMap(), [exe]: sel.value };
          ctx.store.set("titlebar.overrides", next);
          ctx.requestSave({ titlebar: { overrides: next } });
        });
        tdTier.appendChild(sel);

        const tdAct = document.createElement("td");
        tdAct.className = "row-actions";
        const del = document.createElement("button");
        del.className = "icon-btn";
        del.type = "button";
        del.setAttribute("aria-label", `删除覆盖项 ${exe}`);
        del.innerHTML = `<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.6"><path d="M3 4h10M6 4V3h4v1M5 4l1 8h4l1-8"/></svg>`;
        del.addEventListener("click", () => {
          const next = { ...readMap() };
          delete next[exe];
          ctx.store.set("titlebar.overrides", next);
          ctx.requestSave({ titlebar: { overrides: next } });
          sync();
        });
        tdAct.appendChild(del);

        tr.append(tdExe, tdTier, tdAct);
        rowsEl.appendChild(tr);
      });
    };

    addBtn.addEventListener("click", () => {
      const next = { ...readMap(), "": "A" };
      ctx.store.set("titlebar.overrides", next);
      sync();
    });

    sync();
  },
};
