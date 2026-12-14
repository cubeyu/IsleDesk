/* 高级页 · 配置导出 / 重置（§7.2.10；重置需二次确认） */

"use strict";

const AdvancedPage = {
  mount(container, ctx) {
    container.querySelectorAll("[data-action]").forEach((btn) => {
      const action = btn.getAttribute("data-action");
      btn.addEventListener("click", async () => {
        if (action === "export") {
          btn.disabled = true;
          try {
            const toml = await ctx.bridge.exportConfig();
            const blob = new Blob([toml], { type: "text/plain;charset=utf-8" });
            const url = URL.createObjectURL(blob);
            const a = document.createElement("a");
            a.href = url;
            a.download = "config.toml";
            document.body.appendChild(a);
            a.click();
            a.remove();
            URL.revokeObjectURL(url);
            ctx.toast("已导出 config.toml 副本", "ok");
          } catch (e) {
            ctx.toast(`导出失败：${e.message || e}`, "error");
          } finally {
            btn.disabled = false;
          }
        }

        if (action === "reset") {
          const ok = await ctx.confirm(
            "恢复内置默认配置？",
            "当前草稿与已下发配置将被内置默认覆盖；内核需重启后生效。此操作不可撤销。"
          );
          if (!ok) return;
          btn.disabled = true;
          try {
            await ctx.bridge.resetConfig();
            ctx.store.reset();
            ctx.toast("已重置为内置默认 · 重启内核后生效", "warn");
          } catch (e) {
            ctx.toast(`重置失败：${e.message || e}`, "error");
          } finally {
            btn.disabled = false;
          }
        }
      });
    });
  },
};
