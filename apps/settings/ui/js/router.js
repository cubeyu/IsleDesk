/* hash 路由：file:// 下可用，不依赖静态服务器。#/appearance … */

"use strict";

const Router = {
  current: null,
  subscribers: [],

  init() {
    const read = () => {
      const hash = window.location.hash || "#/appearance";
      const id = hash.replace(/^#\//, "").split("?")[0] || "appearance";
      return getPage(id) ? id : PAGES[0].id;
    };
    this.current = read();
    window.addEventListener("hashchange", () => {
      this.current = read();
      this.subscribers.forEach((fn) => fn(this.current));
    });
  },

  navigate(id) {
    if (window.location.hash === `#/${id}`) {
      this.current = id;
      this.subscribers.forEach((fn) => fn(id));
    } else {
      window.location.hash = `#/${id}`;
    }
  },

  subscribe(fn) {
    this.subscribers.push(fn);
  },
};
