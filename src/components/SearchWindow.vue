<script setup lang="ts">
import { computed, nextTick, onMounted, onUnmounted, ref } from "vue";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { pinyin } from "pinyin-pro";

interface SearchItem {
  kind: "plugin" | "action" | "app";
  id: string;
  label: string;
  pluginName: string;
  pluginType: string;
  actionIndex: number | null;
}

interface AppEntry {
  name: string;
  path: string;
  key?: string;
}

const query = ref("");
const items = ref<SearchItem[]>([]);
const apps = ref<AppEntry[]>([]);
const selected = ref(0);
const inputEl = ref<HTMLInputElement | null>(null);

// 拼音缓存：label → {全拼, 首字母}
const pyCache = new Map<string, { full: string; initials: string }>();
function pinyinOf(label: string) {
  if (!pyCache.has(label)) {
    const full = pinyin(label, { toneType: "none" }).replace(/\s+/g, "");
    const initials = pinyin(label, { pattern: "first", toneType: "none" }).replace(/\s+/g, "");
    pyCache.set(label, { full, initials });
  }
  return pyCache.get(label)!;
}

// 匹配打分：子串 > 全拼 > 首字母
function score(item: SearchItem, q: string): number {
  const ql = q.toLowerCase();
  if (item.label.toLowerCase().includes(ql)) return 200;
  if (item.pluginName.includes(q)) return 150;
  const py = pinyinOf(item.label);
  if (py.full.includes(ql)) return 100;
  if (py.initials.includes(ql)) return 60;
  const pyp = pinyinOf(item.pluginName);
  if (pyp.full.includes(ql)) return 80;
  if (pyp.initials.includes(ql)) return 40;
  return -1;
}

const results = computed(() => {
  const q = query.value.trim().toLowerCase();
  const pluginHits = items.value
    .map((it) => ({ it, s: score(it, q) }))
    .filter((x) => x.s >= 0)
    .sort((a, b) => b.s - a.s)
    .map((x) => x.it);
  // 应用：子串/拼音匹配
  const appHits: SearchItem[] = apps.value
    .map((a) => ({ a, s: appScore(a, q) }))
    .filter((x) => x.s >= 0)
    .sort((a, b) => b.s - a.s)
    .map((x) => ({
      kind: "app" as const,
      id: x.a.path,
      label: x.a.name,
      pluginName: x.a.key ? `⌨ ${x.a.key}` : "应用",
      pluginType: "app",
      actionIndex: null,
    }));
  if (!q) {
    return [...pluginHits.slice(0, 15), ...appHits.slice(0, 5)];
  }
  return [...pluginHits.slice(0, 10), ...appHits.slice(0, 10)];
});

function appScore(a: AppEntry, q: string): number {
  if (!q) return 50;
  if (a.name.toLowerCase().includes(q)) return 190;
  const py = pinyinOf(a.name);
  if (py.full.includes(q)) return 100;
  if (py.initials.includes(q)) return 60;
  return -1;
}

onMounted(async () => {
  items.value = await invoke<SearchItem[]>("search_index");
  try {
    apps.value = await invoke<AppEntry[]>("apps_list");
  } catch (e) {
    console.error("apps_list 失败：", e);
  }
  inputEl.value?.focus();
  // document 级监听：无论焦点在输入框还是列表，Esc/方向键都生效
  document.addEventListener("keydown", onKeydown);

  // 每次窗口呼出时清空查询并聚焦（Rust 端 Alt+Space 触发）
  await listen("search-show", async () => {
    query.value = "";
    selected.value = 0;
    await nextTick();
    inputEl.value?.focus();
  });
});

onUnmounted(() => {
  document.removeEventListener("keydown", onKeydown);
});

function hide() {
  getCurrentWindow().hide();
}

async function run(item: SearchItem) {
  try {
    if (item.kind === "app") {
      await invoke("apps_launch", { path: item.id });
    } else if (item.kind === "action" && item.actionIndex !== null) {
      await invoke("run_shortcut_action", { id: item.id, actionIndex: item.actionIndex });
    } else if (item.pluginType === "web") {
      await invoke("open_web_plugin", { id: item.id });
    } else if (item.kind === "plugin") {
      // shortcut 插件：取第一个动作执行（M1 行为）
      await invoke("run_shortcut_action", { id: item.id, actionIndex: 0 });
    }
  } finally {
    hide();
  }
}

function onKeydown(e: KeyboardEvent) {
  if (e.key === "ArrowDown") {
    e.preventDefault();
    selected.value = Math.min(selected.value + 1, results.value.length - 1);
  } else if (e.key === "ArrowUp") {
    e.preventDefault();
    selected.value = Math.max(selected.value - 1, 0);
  } else if (e.key === "Enter") {
    e.preventDefault();
    const item = results.value[selected.value];
    if (item) run(item);
  } else if (e.key === "Escape") {
    e.preventDefault();
    hide();
  }
}
</script>

<template>
  <div class="search">
    <input
      ref="inputEl"
      v-model="query"
      class="search-input"
      placeholder="搜索工具或应用（支持中文/拼音首字母）…"
    />
    <div class="results">
      <div
        v-for="(item, i) in results"
        :key="item.kind + item.id + item.actionIndex"
        class="result-item"
        :class="{ active: i === selected }"
        @mousedown.prevent="run(item)"
        @mouseenter="selected = i"
      >
        <span class="item-label">{{ item.label }}</span>
        <span class="item-meta">
          <template v-if="item.kind === 'app'">应用</template>
          <template v-else>{{ item.kind === "action" ? item.pluginName : "" }}</template>
          <template v-if="item.kind !== 'app' && item.pluginType === 'web'">网页</template>
          <template v-else-if="item.kind !== 'app' && item.pluginType === 'shortcut'">快捷</template>
        </span>
      </div>
      <div v-if="query && results.length === 0" class="no-result">没有匹配的工具</div>
    </div>
  </div>
</template>

<style scoped>
.search {
  height: 100%;
  display: flex;
  flex-direction: column;
  background: var(--bg-panel);
  border: 1px solid var(--border);
  border-radius: 10px;
  overflow: hidden;
  box-shadow: 0 8px 32px rgba(0, 0, 0, 0.25);
}

.search-input {
  flex-shrink: 0;
  padding: 14px 16px;
  font-size: 15px;
  border: none;
  border-bottom: 1px solid var(--border);
  background: transparent;
  color: var(--text);
  outline: none;
}

.results {
  flex: 1;
  overflow-y: auto;
  padding: 6px;
}

.result-item {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  padding: 10px 12px;
  border-radius: 8px;
  cursor: pointer;
}

.result-item.active {
  background: var(--accent-soft);
  color: var(--accent);
}

.item-label {
  font-size: 13px;
  font-weight: 500;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.item-meta {
  flex-shrink: 0;
  font-size: 11px;
  color: var(--text-secondary);
}

.no-result {
  padding: 24px;
  text-align: center;
  color: var(--text-secondary);
  font-size: 13px;
}
</style>
