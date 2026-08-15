import { defineStore } from "pinia";
import { invoke } from "@tauri-apps/api/core";
import type { PluginEntry } from "../shared/types";

/**
 * 插件清单 store
 * M1 任务 3：已接入 Rust registry 命令；监听 plugins-changed 事件自动刷新。
 */
export const usePluginsStore = defineStore("plugins", {
  state: () => ({
    plugins: [] as PluginEntry[],
    ready: false,
  }),
  getters: {
    /** 按分组归并，用于网格渲染；无 group 的归入「未分组」 */
    groups(state): { name: string; items: PluginEntry[] }[] {
      const map = new Map<string, PluginEntry[]>();
      for (const p of state.plugins) {
        if (!p.enabled) continue;
        const key = p.group || "未分组";
        if (!map.has(key)) map.set(key, []);
        map.get(key)!.push(p);
      }
      return [...map.entries()].map(([name, items]) => ({ name, items }));
    },
  },
  actions: {
    async init() {
      await this.refresh();
      this.ready = true;
    },
    async refresh() {
      try {
        this.plugins = await invoke<PluginEntry[]>("registry_list");
      } catch (e) {
        console.error("registry_list 失败：", e);
      }
    },
  },
});
