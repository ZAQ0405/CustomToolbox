<script setup lang="ts">
import { computed, onMounted, ref } from "vue";
import { invoke } from "@tauri-apps/api/core";
import type { ThemeInfo } from "../shared/types";

const emit = defineEmits<{ back: [] }>();

type Section = "theme" | "shortcuts" | "apps" | "general";
const section = ref<Section>("theme");

// ---------- 主题 ----------
const themes = ref<ThemeInfo[]>([]);
const currentTheme = ref("default");
const THEME_KEY = "toolbox-theme";

// ---------- 快捷键 ----------
const shortcuts = ref<ShortcutInfo[]>([]);
const recording = ref<{ pluginId: string; actionId: string } | null>(null);

interface ShortcutInfo {
  pluginId: string;
  pluginName: string;
  actionId: string;
  label: string;
  key?: string;
  isDefault: boolean;
}

// ---------- 通用 ----------
const autostart = ref(false);
const silentStart = ref(false);
const saved = ref(false);

onMounted(async () => {
  try {
    themes.value = await invoke<ThemeInfo[]>("list_themes");
  } catch (e) {
    console.error("list_themes 失败：", e);
  }
  currentTheme.value = localStorage.getItem(THEME_KEY) ?? "default";
  try {
    autostart.value = await invoke<boolean>("get_autostart");
  } catch (e) {
    console.error("get_autostart 失败：", e);
  }
  try {
    silentStart.value = await invoke<boolean>("get_silent_start");
  } catch (e) {
    console.error("get_silent_start 失败：", e);
  }
  await refreshShortcuts();
  await refreshAppShortcuts();
});

async function refreshShortcuts() {
  try {
    shortcuts.value = await invoke<ShortcutInfo[]>("list_shortcuts");
  } catch (e) {
    console.error("list_shortcuts 失败：", e);
  }
}

const shortcutGroups = computed(() => {
  const map = new Map<string, { pluginId: string; pluginName: string; items: ShortcutInfo[] }>();
  for (const s of shortcuts.value) {
    if (!map.has(s.pluginId)) {
      map.set(s.pluginId, { pluginId: s.pluginId, pluginName: s.pluginName, items: [] });
    }
    map.get(s.pluginId)!.items.push(s);
  }
  return [...map.values()];
});

function flashSaved() {
  saved.value = true;
  setTimeout(() => (saved.value = false), 1500);
}

// ---------- 主题应用 ----------
function applyTheme(id: string) {
  currentTheme.value = id;
  const theme = themes.value.find((t) => t.id === id);
  const root = document.documentElement;
  if (!theme || id === "default") {
    const vars = ["--accent", "--bg", "--bg-panel", "--text", "--text-secondary", "--wallpaper-image"];
    for (const v of vars) root.style.removeProperty(v);
    return;
  }
  const c = theme.colors;
  if (c) {
    if (c.accent) root.style.setProperty("--accent", c.accent);
    if (c.bg) root.style.setProperty("--bg", c.bg);
    if (c.bgPanel) root.style.setProperty("--bg-panel", c.bgPanel);
    if (c.text) root.style.setProperty("--text", c.text);
    if (c.textSecondary) root.style.setProperty("--text-secondary", c.textSecondary);
  }
  if (theme.wallpaperUrl) {
    root.style.setProperty("--wallpaper-image", `url("${theme.wallpaperUrl}")`);
  }
}

function selectTheme(id: string) {
  applyTheme(id);
  localStorage.setItem(THEME_KEY, id);
  flashSaved();
}

// ---------- 快捷键 ----------
function startRecord(s: ShortcutInfo) {
  recording.value = { pluginId: s.pluginId, actionId: s.actionId };
  const handler = async (e: KeyboardEvent) => {
    e.preventDefault();
    e.stopPropagation();
    const mods: string[] = [];
    if (e.ctrlKey) mods.push("Ctrl");
    if (e.altKey) mods.push("Alt");
    if (e.shiftKey) mods.push("Shift");
    if (e.metaKey) mods.push("Super");
    const keyName = e.key.length === 1 ? e.key.toUpperCase() : e.key;
    if (["Control", "Alt", "Shift", "Meta", "Escape"].includes(keyName)) return;
    document.removeEventListener("keydown", handler, true);
    recording.value = null;
    if (mods.length === 0) return;
    try {
      await invoke("bind_shortcut", { pluginId: s.pluginId, actionId: s.actionId, key: [...mods, keyName].join("+") });
      flashSaved();
    } catch (err) {
      console.error("bind_shortcut 失败：", err);
    }
    await refreshShortcuts();
  };
  document.addEventListener("keydown", handler, true);
}

async function unbind(s: ShortcutInfo) {
  try {
    await invoke("unbind_shortcut", { pluginId: s.pluginId, actionId: s.actionId });
    await refreshShortcuts();
  } catch (e) {
    console.error("unbind 失败：", e);
  }
}

// ---------- 应用启动快捷键 ----------
interface AppShortcut {
  name: string;
  path: string;
  key: string;
}
const appShortcuts = ref<AppShortcut[]>([]);
const appPath = ref("");
const appName = ref("");
const recordingApp = ref(false);

async function refreshAppShortcuts() {
  try {
    appShortcuts.value = await invoke<AppShortcut[]>("list_app_shortcuts");
  } catch (e) {
    console.error("list_app_shortcuts 失败：", e);
  }
}

async function pickExe() {
  const { open } = await import("@tauri-apps/plugin-dialog");
  const f = await open({
    multiple: false,
    filters: [{ name: "可执行文件", extensions: ["exe", "lnk"] }],
  });
  if (typeof f === "string") {
    appPath.value = f;
    if (!appName.value) {
      const base = f.split(/[\\/]/).pop() ?? "";
      appName.value = base.replace(/\.(exe|lnk)$/i, "");
    }
  }
}

function startAppRecord() {
  if (!appPath.value.trim()) return;
  recordingApp.value = true;
  const handler = (e: KeyboardEvent) => {
    e.preventDefault();
    e.stopPropagation();
    const mods: string[] = [];
    if (e.ctrlKey) mods.push("Ctrl");
    if (e.altKey) mods.push("Alt");
    if (e.shiftKey) mods.push("Shift");
    if (e.metaKey) mods.push("Super");
    const keyName = e.key.length === 1 ? e.key.toUpperCase() : e.key;
    if (["Control", "Alt", "Shift", "Meta"].includes(keyName)) return;
    document.removeEventListener("keydown", handler, true);
    recordingApp.value = false;
    if (mods.length === 0) {
      flashSaved();
      return;
    }
    invoke("apps_bind_shortcut", {
      name: appName.value.trim(),
      path: appPath.value.trim(),
      key: [...mods, keyName].join("+"),
    })
      .then(async () => {
        flashSaved();
        appPath.value = "";
        appName.value = "";
        await refreshAppShortcuts();
      })
      .catch((err) => console.error("apps_bind_shortcut 失败：", err));
  };
  document.addEventListener("keydown", handler, true);
}

async function unbindApp(path: string) {
  try {
    await invoke("apps_unbind_shortcut", { path });
    await refreshAppShortcuts();
  } catch (e) {
    console.error("apps_unbind_shortcut 失败：", e);
  }
}

// ---------- 自启 ----------
async function toggleAutostart() {
  const next = !autostart.value;
  try {
    await invoke("set_autostart", { enabled: next });
    autostart.value = next;
    flashSaved();
  } catch (e) {
    console.error("set_autostart 失败：", e);
  }
}

// ---------- 静默启动 ----------
async function toggleSilentStart() {
  const next = !silentStart.value;
  try {
    await invoke("set_silent_start", { enabled: next });
    silentStart.value = next;
    flashSaved();
  } catch (e) {
    console.error("set_silent_start 失败：", e);
  }
}
</script>

<template>
  <div class="settings-view">
    <div class="set-header">
      <button class="back-btn" @click="emit('back')">← 返回工具箱</button>
      <h3>设置</h3>
      <span v-if="saved" class="saved-tip">已保存</span>
    </div>

    <div class="set-body">
      <nav class="set-nav">
        <button class="nav-item" :class="{ active: section === 'theme' }" @click="section = 'theme'">
          🎨 主题
        </button>
        <button class="nav-item" :class="{ active: section === 'shortcuts' }" @click="section = 'shortcuts'">
          ⌨️ 插件快捷键
        </button>
        <button class="nav-item" :class="{ active: section === 'apps' }" @click="section = 'apps'">
          🚀 应用启动
        </button>
        <button class="nav-item" :class="{ active: section === 'general' }" @click="section = 'general'">
          ⚙️ 通用
        </button>
      </nav>

      <div class="set-content">
        <!-- 主题 -->
        <div v-if="section === 'theme'">
          <h4>外观主题</h4>
          <p class="hint">主题由插件提供（配色、壁纸），安装带主题的插件后即可选择</p>
          <div class="theme-list">
            <label
              v-for="t in themes"
              :key="t.id"
              class="theme-item"
              :class="{ active: currentTheme === t.id }"
            >
              <input type="radio" name="theme" :value="t.id" :checked="currentTheme === t.id" @change="selectTheme(t.id)" />
              <span>{{ t.name }}</span>
              <span v-if="t.wallpaperUrl" class="tag">壁纸</span>
            </label>
            <div v-if="themes.length <= 1" class="empty-hint">暂无插件主题</div>
          </div>
        </div>

        <!-- 插件快捷键 -->
        <div v-if="section === 'shortcuts'">
          <h4>插件快捷键</h4>
          <p class="hint">集中管理各插件动作的全局快捷键（点击「改键」后按下新组合键，需含 Ctrl/Alt/Shift）</p>
          <div v-if="shortcuts.length === 0" class="empty-hint">暂无插件声明快捷键动作</div>
          <div v-else class="sc-groups">
            <div v-for="g in shortcutGroups" :key="g.pluginId" class="sc-group">
              <div class="sc-group-title">{{ g.pluginName }}</div>
              <div v-for="s in g.items" :key="s.pluginId + s.actionId" class="sc-item">
                <div class="sc-info">
                  <span class="sc-label">{{ s.label }}</span>
                  <span v-if="s.key" class="sc-key" :class="{ default: s.isDefault }">
                    {{ s.key }}{{ s.isDefault ? "（默认）" : "" }}
                  </span>
                  <span v-else class="sc-unbound">未绑定</span>
                </div>
                <div class="sc-actions">
                  <button class="btn" @click="startRecord(s)">
                    {{ recording && recording.pluginId === s.pluginId && recording.actionId === s.actionId ? "按下组合键…" : (s.key ? "改键" : "绑定") }}
                  </button>
                  <button v-if="s.key && !s.isDefault" class="btn danger" @click="unbind(s)">解绑</button>
                </div>
              </div>
            </div>
          </div>
        </div>

        <!-- 应用启动 -->
        <div v-if="section === 'apps'">
          <h4>应用启动快捷键</h4>
          <p class="hint">为 Windows 已安装应用或任意 exe（便携版）绑定组合键，随时一键启动</p>
          <div class="app-bind">
            <input v-model="appPath" class="app-input" placeholder="exe / lnk 完整路径，如 D:\\软件\\App.exe" />
            <button class="btn" @click="pickExe">选择…</button>
            <input v-model="appName" class="app-input name" placeholder="名称（可选）" />
            <button class="btn primary" :disabled="!appPath || recordingApp" @click="startAppRecord">
              {{ recordingApp ? "按下组合键…" : "绑定快捷键" }}
            </button>
          </div>
          <div v-if="appShortcuts.length === 0" class="empty-hint">暂无绑定，绑定后可用组合键快速启动</div>
          <div v-else class="app-list">
            <div v-for="a in appShortcuts" :key="a.path" class="app-item">
              <div class="app-info">
                <span class="app-name">{{ a.name || a.path }}</span>
                <span class="app-path">{{ a.path }}</span>
              </div>
              <span class="app-key">{{ a.key }}</span>
              <button class="btn danger" @click="unbindApp(a.path)">解绑</button>
            </div>
          </div>
        </div>

        <!-- 通用 -->
        <div v-if="section === 'general'">
          <h4>通用</h4>
          <div class="row-item">
            <div>
              <span class="row-label">开机自启</span>
              <span class="row-desc">登录 Windows 后自动启动工具箱</span>
            </div>
            <label class="switch">
              <input type="checkbox" :checked="autostart" @change="toggleAutostart" />
              <span class="slider"></span>
            </label>
          </div>
          <div class="row-item">
            <div>
              <span class="row-label">静默启动</span>
              <span class="row-desc">启动时不显示主窗口，仅托盘图标（配合开机自启后台运行）</span>
            </div>
            <label class="switch">
              <input type="checkbox" :checked="silentStart" @change="toggleSilentStart" />
              <span class="slider"></span>
            </label>
          </div>
        </div>
      </div>
    </div>
  </div>
</template>

<style scoped>
.settings-view {
  height: 100%;
  display: flex;
  flex-direction: column;
  background: var(--bg);
}

.set-header {
  display: flex;
  align-items: center;
  gap: 16px;
  padding: 12px 20px;
  background: var(--bg-panel);
  border-bottom: 1px solid var(--border);
  flex-shrink: 0;
}

.set-header h3 {
  font-size: 15px;
}

.back-btn {
  padding: 6px 14px;
  border: 1px solid var(--border);
  border-radius: 8px;
  background: transparent;
  color: var(--text);
  font-size: 13px;
  cursor: pointer;
}

.back-btn:hover {
  border-color: var(--accent);
  color: var(--accent);
}

.saved-tip {
  margin-left: auto;
  font-size: 12px;
  color: #2c9a47;
}

/* 应用启动 */
.app-bind {
  display: flex;
  gap: 8px;
  margin: 12px 0;
  flex-wrap: wrap;
}

.app-input {
  flex: 1;
  min-width: 220px;
  padding: 8px 12px;
  border: 1px solid var(--border);
  border-radius: 8px;
  background: var(--bg);
  color: var(--text);
  font-size: 13px;
  outline: none;
}

.app-input.name {
  flex: 0 0 140px;
  min-width: 100px;
}

.app-input:focus {
  border-color: var(--accent);
}

.app-list {
  display: flex;
  flex-direction: column;
  gap: 8px;
  margin-top: 8px;
}

.app-item {
  display: flex;
  align-items: center;
  gap: 10px;
  padding: 10px 14px;
  border: 1px solid var(--border);
  border-radius: 10px;
}

.app-info {
  display: flex;
  flex-direction: column;
  gap: 2px;
  flex: 1;
  min-width: 0;
}

.app-name {
  font-size: 13px;
  font-weight: 600;
}

.app-path {
  font-size: 11px;
  color: var(--text-secondary);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.app-key {
  font-size: 12px;
  color: var(--accent);
  background: var(--accent-soft);
  padding: 3px 10px;
  border-radius: 5px;
  white-space: nowrap;
}

.set-body {
  flex: 1;
  display: flex;
  min-height: 0;
}

.set-nav {
  width: 150px;
  padding: 12px 8px;
  border-right: 1px solid var(--border);
  display: flex;
  flex-direction: column;
  gap: 4px;
  flex-shrink: 0;
}

.nav-item {
  padding: 10px 14px;
  border: none;
  border-radius: 8px;
  background: transparent;
  color: var(--text);
  font-size: 13px;
  text-align: left;
  cursor: pointer;
}

.nav-item:hover {
  background: var(--card-hover);
}

.nav-item.active {
  background: var(--accent-soft);
  color: var(--accent);
  font-weight: 600;
}

.set-content {
  flex: 1;
  padding: 20px 24px;
  overflow-y: auto;
}

.set-content h4 {
  font-size: 14px;
  margin-bottom: 8px;
}

.hint {
  font-size: 12px;
  color: var(--text-secondary);
  margin-bottom: 12px;
}

.theme-list {
  border: 1px solid var(--border);
  border-radius: 10px;
  padding: 4px;
}

.theme-item {
  display: flex;
  align-items: center;
  gap: 10px;
  padding: 10px 12px;
  border-radius: 8px;
  cursor: pointer;
  font-size: 13px;
}

.theme-item:hover {
  background: var(--card-hover);
}

.theme-item.active {
  background: var(--accent-soft);
  color: var(--accent);
}

.theme-item input {
  accent-color: var(--accent);
}

.tag {
  margin-left: auto;
  font-size: 10px;
  padding: 2px 8px;
  border-radius: 10px;
  background: var(--accent-soft);
  color: var(--accent);
}

.empty-hint {
  padding: 12px;
  font-size: 12px;
  color: var(--text-secondary);
  text-align: center;
}

.sc-groups {
  border: 1px solid var(--border);
  border-radius: 10px;
  padding: 4px;
}

.sc-group {
  margin-bottom: 6px;
}

.sc-group:last-child {
  margin-bottom: 0;
}

.sc-group-title {
  font-size: 11px;
  font-weight: 600;
  color: var(--text-secondary);
  padding: 6px 8px 4px;
}

.sc-item {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  padding: 8px 12px;
  border-radius: 8px;
}

.sc-item:hover {
  background: var(--card-hover);
}

.sc-info {
  display: flex;
  flex-direction: column;
  gap: 2px;
  min-width: 0;
}

.sc-label {
  font-size: 13px;
}

.sc-key {
  font-family: Consolas, monospace;
  font-size: 11px;
  color: var(--accent);
}

.sc-key.default {
  color: var(--text-secondary);
}

.sc-unbound {
  font-size: 11px;
  color: var(--text-secondary);
}

.sc-actions {
  display: flex;
  gap: 6px;
  flex-shrink: 0;
}

.btn {
  padding: 6px 12px;
  border: 1px solid var(--border);
  border-radius: 8px;
  background: transparent;
  color: var(--text);
  font-size: 12px;
  cursor: pointer;
}

.btn.danger {
  color: #d6302a;
  border-color: #d6302a;
}

.row-item {
  display: flex;
  align-items: center;
  justify-content: space-between;
  padding: 12px 0;
}

.row-label {
  font-size: 13px;
  display: block;
}

.row-desc {
  font-size: 11px;
  color: var(--text-secondary);
}

.switch {
  position: relative;
  width: 42px;
  height: 24px;
  flex-shrink: 0;
}

.switch input {
  opacity: 0;
  width: 0;
  height: 0;
}

.slider {
  position: absolute;
  inset: 0;
  background: var(--border);
  border-radius: 12px;
  transition: 0.2s;
  cursor: pointer;
}

.slider::before {
  content: "";
  position: absolute;
  width: 18px;
  height: 18px;
  left: 3px;
  top: 3px;
  background: #fff;
  border-radius: 50%;
  transition: 0.2s;
}

.switch input:checked + .slider {
  background: var(--accent);
}

.switch input:checked + .slider::before {
  transform: translateX(18px);
}
</style>
