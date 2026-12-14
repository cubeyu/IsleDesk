/* ============================================================================
 * 外观页 · 时间旅行预览（§7.2.1 / §7.4.3，dry-run）
 * 24h 时间轴 → 太阳高度角 h → WebView 内整窗预演；不写壁纸 / 主题 / gamma。
 * 松手 800ms 后回写草稿态（dry-run 下发）。
 * ========================================================================== */

"use strict";

function hFromMinutes(m) {
  const t = m / 60;
  return 18 * Math.sin((2 * Math.PI * (t - 6)) / 24);
}

function formatTime(m) {
  const hh = String(Math.floor(m / 60)).padStart(2, "0");
  const mm = String(m % 60).padStart(2, "0");
  return `${hh}:${mm}`;
}

const AppearancePage = {
  rootCls: ["preview-day", "preview-twilight", "preview-night"],

  _applyPalette(cls) {
    const root = document.querySelector(".isle-root");
    if (!root) return;
    this.rootCls.forEach((c) => root.classList.remove(c));
    if (cls) root.classList.add(cls);
  },

  render(container, ctx) {
    const wrap = document.createElement("div");
    wrap.className = "tt-axis";
    wrap.innerHTML = `
      <div class="tt-readout">
        <span class="tt-time" data-role="time">--:--</span>
        <span class="tt-h" data-role="h"></span>
        <span class="tt-semantic" data-role="semantic"></span>
        <span class="badge badge-dryrun">dry-run · 不写壁纸 / 主题 / gamma</span>
      </div>
      <input type="range" class="tt-slider" data-role="slider" min="0" max="1439" step="1"
             aria-label="时间旅行：一天中的时刻">
      <div class="tt-ticks">
        <span>00:00</span><span>04:00</span><span>08:00</span><span>12:00</span>
        <span>16:00</span><span>20:00</span><span>24:00</span>
      </div>
      <div class="tt-preview">
        <div class="preview-desk" data-role="desk">
          <div class="preview-surface">
            <div class="ps-title">预览 · 液态玻璃卡片</div>
            <div class="ps-row">
              <div class="ps-chip"></div>
              <div class="ps-chip"></div>
              <div class="ps-chip"></div>
            </div>
          </div>
        </div>
        <div class="preview-surface" data-role="side">
          <div class="ps-title">亮度标量 L</div>
          <div class="t-value" data-role="luminance">—</div>
          <div class="ps-title" style="margin-top:12px">夜灯色温暗示</div>
          <div class="tint-strip" data-role="tint"></div>
        </div>
      </div>`;

    container.appendChild(wrap);

    const slider = wrap.querySelector('[data-role="slider"]');
    const timeEl = wrap.querySelector('[data-role="time"]');
    const hEl = wrap.querySelector('[data-role="h"]');
    const semanticEl = wrap.querySelector('[data-role="semantic"]');
    const lumEl = wrap.querySelector('[data-role="luminance"]');
    const tintEl = wrap.querySelector('[data-role="tint"]');
    const deskEl = wrap.querySelector('[data-role="desk"]');

    let releaseTimer = null;
    let dragging = false;

    // 初始 06:00，h ≈ 0；初始渲染为纯预览，不回写草稿
    const initialMinutes = 360;
    slider.value = initialMinutes;

    const paint = async (minutes, commitAfterRelease, silent) => {
      const h = Math.round(hFromMinutes(minutes) * 10) / 10;
      timeEl.textContent = formatTime(minutes);
      hEl.textContent = `h = ${h >= 0 ? "+" : ""}${h.toFixed(1)}°`;

      const snap = await ctx.bridge.previewTimeTravel(h);
      semanticEl.textContent = snap.semantic;
      lumEl.textContent = `L = ${snap.luminance.toFixed(2)}`;
      this._applyPalette(snap.palette.cls);

      // 夜灯色温暗示：夜间偏暖，日间偏冷
      const warm = snap.luminance;
      tintEl.style.opacity = String(0.35 + warm * 0.65);
      deskEl.style.filter = `brightness(${1.05 - warm * 0.35})`;

      if (!silent) {
        ctx.store.set("appearance.time_travel.enabled", true);
        ctx.store.set("appearance.time_travel.h_deg", h);
      }

      if (commitAfterRelease) {
        clearTimeout(releaseTimer);
        releaseTimer = setTimeout(() => {
          ctx.requestSave(
            { appearance: { time_travel: { enabled: true, h_deg: h } } },
            { dryRun: true, restart: false, reason: "时间旅行预览" }
          );
        }, 800);
      }
    };

    slider.addEventListener("input", () => {
      dragging = true;
      paint(Number(slider.value), false, false);
    });
    slider.addEventListener("change", () => {
      dragging = false;
      paint(Number(slider.value), true, false);
    });
    slider.addEventListener("pointerup", () => {
      if (!dragging) return;
      dragging = false;
      paint(Number(slider.value), true, false);
    });

    paint(initialMinutes, false, true);
  },
};
