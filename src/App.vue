<script setup lang="ts">
import { onMounted, ref } from "vue";
import { invoke } from "@tauri-apps/api/core";
import { open } from "@tauri-apps/plugin-dialog";
import { listen } from "@tauri-apps/api/event";
import { usePluginsStore } from "./stores/plugins";
import EmptyState from "./components/EmptyState.vue";
import PluginGrid from "./components/PluginGrid.vue";
import PermissionDialog from "./components/PermissionDialog.vue";
import ManagerDialog from "./components/ManagerDialog.vue";
import UrlImportDialog from "./components/UrlImportDialog.vue";
import PackConfirmDialog from "./components/PackConfirmDialog.vue";
import GroupSelectDialog from "./components/GroupSelectDialog.vue";
import SettingsView from "./components/SettingsView.vue";
import type {
  InstallResultDto,
  PackageInspectDto,
  PackInstallResultDto,
  PluginEntry,
  ThemeInfo,
} from "./shared/types";

type ActionItem = { label: string; icon?: string | null };

const store = usePluginsStore();
const dragging = ref(false);
const toast = ref<{ kind: "ok" | "err"; text: string } | null>(null);
let toastTimer: ReturnType<typeof setTimeout> | undefined;

// 动作选择浮层（多动作插件点击卡片后展示）
const actionMenu = ref<{ plugin: PluginEntry; actions: ActionItem[] } | null>(null);
// 权限确认弹窗（安装前）
const permDialog = ref<{ path: string; info: PackageInspectDto } | null>(null);
// 行业工具包确认弹窗
const packDialog = ref<{ path: string; info: PackageInspectDto } | null>(null);
// 导入分组选择弹窗
const groupDialog = ref<{ path: string; info: PackageInspectDto } | null>(null);
// 用户选定的分组（等待后续步骤使用）
let pendingGroup: string | null = null;
// 插件管理器
const showManager = ref(false);
// 设置（独立视图）
const showSettings = ref(false);
// URL 导入弹窗
const showUrlImport = ref(false);
const urlImporting = ref(false);

// 启动时应用已保存的主题
async function applySavedTheme() {
  try {
    const themes = await invoke<ThemeInfo[]>("list_themes");
    const saved = localStorage.getItem("toolbox-theme");
    if (!saved || saved === "default") return;
    const theme = themes.find((t) => t.id === saved);
    if (!theme) return;
    const root = document.documentElement;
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
  } catch (e) {
    console.error("主题应用失败：", e);
  }
}

function showToast(kind: "ok" | "err", text: string) {
  toast.value = { kind, text };
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => (toast.value = null), 5000);
}

// 统一导入流程：inspect → 分组选择 → 类型分发（pack 确认 / 权限确认 / 直装）→ install
async function installFlow(path: string) {
  try {
    const info = await invoke<PackageInspectDto>("inspect_plugin_package", { path });
    groupDialog.value = { path, info };
  } catch (e) {
    showToast("err", String(e));
  }
}

// 分组选定后继续安装流程
function onGroupPicked(group: string | null) {
  const d = groupDialog.value;
  groupDialog.value = null;
  if (!d) return;
  pendingGroup = group;
  if (d.info.pluginType === "pack") {
    // 工具包按包内分组预设导入
    packDialog.value = { path: d.path, info: d.info };
  } else if (d.info.permissions.length === 0) {
    doInstall(d.path, [], group);
  } else {
    permDialog.value = { path: d.path, info: d.info };
  }
}

// 行业工具包安装：确认后批量安装（依赖自动授权）
async function doInstallPack(path: string) {
  packDialog.value = null;
  try {
    const r = await invoke<PackInstallResultDto>("install_pack_from_path", { path });
    const n = r.installed.length;
    const failN = r.failed.length;
    showToast(
      "ok",
      failN === 0
        ? `工具包安装完成：${n} 个工具已就位`
        : `安装完成：${n} 个成功，${failN} 个失败`
    );
    if (failN > 0) {
      console.warn("pack 安装失败项：", r.failed);
    }
    await store.refresh();
  } catch (e) {
    showToast("err", String(e));
  }
}

async function doInstall(path: string, granted: string[], group: string | null = null) {
  permDialog.value = null;
  try {
    const r = await invoke<InstallResultDto>("install_plugin_from_path", {
      path,
      grantedPermissions: granted,
      group: group ?? null,
    });
    showToast(
      "ok",
      r.action === "already-current"
        ? `「${r.plugin.name}」已是最新版本`
        : `「${r.plugin.name}」安装成功${group ? `（分组：${group}）` : ""}`
    );
    await store.refresh();
  } catch (e) {
    showToast("err", String(e));
  }
}

// 点击插件卡片：shortcut 走动作选择；web 打开插件窗口；native 启动进程
async function onCardClick(plugin: PluginEntry) {
  if (plugin.pluginType === "web") {
    try {
      await invoke("open_web_plugin", { id: plugin.id });
    } catch (e) {
      showToast("err", String(e));
    }
    return;
  }
  if (plugin.pluginType === "native") {
    try {
      await invoke("open_native_plugin", { id: plugin.id });
      showToast("ok", `「${plugin.name}」已启动`);
    } catch (e) {
      showToast("err", String(e));
    }
    return;
  }
  if (plugin.pluginType !== "shortcut") {
    showToast("err", "不支持的插件类型");
    return;
  }
  // doubleClickLaunch 插件：单击 = 动作 0，双击 = 动作 1（不走动作菜单）
  if (plugin.doubleClickLaunch) {
    handleDoubleClickLaunch(plugin);
    return;
  }
  try {
    const actions = await invoke<ActionItem[]>("get_shortcut_actions", { id: plugin.id });
    if (actions.length === 1) {
      await runAction(plugin, 0);
    } else if (actions.length > 1) {
      actionMenu.value = { plugin, actions };
    } else {
      showToast("err", "该插件没有可执行的动作");
    }
  } catch (e) {
    showToast("err", String(e));
  }
}

async function runAction(plugin: PluginEntry, index: number) {
  actionMenu.value = null;
  try {
    await invoke("run_shortcut_action", { id: plugin.id, actionIndex: index });
  } catch (e) {
    showToast("err", String(e));
  }
}

// ---------- 双击启动插件（doubleClickLaunch） ----------
// 单击 → 动作 0；400ms 内再次单击（双击）→ 动作 1。如桌面收纳盒：单击打开、双击新建盒子。
const DBL_CLICK_MS = 400;
const cardClickTimers = new Map<string, ReturnType<typeof setTimeout>>();
const cardLastClick = new Map<string, number>();

function handleDoubleClickLaunch(plugin: PluginEntry) {
  const now = Date.now();
  const last = cardLastClick.get(plugin.id) ?? 0;
  if (now - last < DBL_CLICK_MS) {
    // 双击：取消待执行的单击动作，改执行动作 1
    const t = cardClickTimers.get(plugin.id);
    if (t) clearTimeout(t);
    cardClickTimers.delete(plugin.id);
    cardLastClick.delete(plugin.id);
    runAction(plugin, 1);
    return;
  }
  cardLastClick.set(plugin.id, now);
  const t = setTimeout(() => {
    cardClickTimers.delete(plugin.id);
    cardLastClick.delete(plugin.id);
    runAction(plugin, 0);
  }, DBL_CLICK_MS);
  cardClickTimers.set(plugin.id, t);
}

onMounted(async () => {
  // 延迟初始化：避免与宿主 setup（state manage）竞争导致 invoke 提前
  setTimeout(async () => {
    await store.init();
    applySavedTheme();
    await listen("drag-over", () => {
      dragging.value = true;
    });
    await listen("drag-leave", () => {
      dragging.value = false;
    });
    await listen("file-dropped", (e) => {
      dragging.value = false;
      if (typeof e.payload === "string") installFlow(e.payload);
    });
    await listen("plugins-changed", () => store.refresh());
  }, 500);
});

// 前端 HTML5 拖拽：只做视觉反馈，路径由 Rust 原生事件提供
function onDragOver(e: DragEvent) {
  e.preventDefault();
  dragging.value = true;
}
function onDragLeave() {
  dragging.value = false;
}
function onDrop(e: DragEvent) {
  e.preventDefault();
  // 真实安装由 Rust DragDropEvent::Drop 处理；此处仅清除高亮
  dragging.value = false;
}

// URL 导入：下载 → 复用统一安装流程（inspect → 权限确认 → install）
async function onUrlImport(url: string) {
  showUrlImport.value = false;
  urlImporting.value = true;
  try {
    const path = await invoke<string>("download_plugin_package", { url });
    await installFlow(path);
  } catch (e) {
    showToast("err", String(e));
  } finally {
    urlImporting.value = false;
  }
}

// 导入按钮：文件选择器选 .zip → 走统一安装流程
async function importFromDialog() {
  try {
    const file = await open({
      multiple: false,
      filters: [{ name: "插件包", extensions: ["zip"] }],
      title: "选择插件包",
    });
    if (typeof file !== "string") return; // 用户取消
    await installFlow(file);
  } catch (e) {
    showToast("err", String(e));
  }
}
</script>

<template>
  <div
    class="panel"
    :class="{ 'is-dragging': dragging }"
    @dragover="onDragOver"
    @dragleave="onDragLeave"
    @drop="onDrop"
  >
    <header class="panel-header" data-tauri-drag-region>
      <div class="brand">
        <span class="logo">🧰</span>
        <span class="title">我的工具箱</span>
      </div>
      <div class="actions">
        <button class="icon-btn import-btn" title="导入插件" @click="importFromDialog">＋</button>
        <button class="icon-btn" title="链接导入" @click="showUrlImport = true" :disabled="urlImporting">🔗</button>
        <button class="icon-btn" title="插件管理" @click="showManager = true">⋯</button>
        <button class="icon-btn" title="设置" @click="showSettings = true">⚙</button>
      </div>
    </header>


    <main class="panel-body" v-if="!showSettings">
      <EmptyState v-if="!store.ready || store.plugins.length === 0" />
      <PluginGrid v-else :groups="store.groups" @card-click="onCardClick" @import="importFromDialog" />
    </main>

    <!-- 设置独立界面 -->
    <SettingsView v-if="showSettings" @back="showSettings = false" />

    <footer v-if="store.plugins.length" class="panel-footer">
      <span>共 {{ store.plugins.length }} 个工具 · 拖入插件文件可导入新工具</span>
    </footer>

    <transition name="toast">
      <div v-if="toast" class="toast" :class="toast.kind">
        {{ toast.text }}
      </div>
    </transition>

    <!-- 分组选择弹窗（导入第一步） -->
    <GroupSelectDialog
      v-if="groupDialog"
      @pick="onGroupPicked"
      @cancel="groupDialog = null"
    />

    <!-- 权限确认弹窗 -->
    <PermissionDialog
      v-if="permDialog"
      :info="permDialog.info"
      @confirm="(granted: string[]) => doInstall(permDialog!.path, granted, pendingGroup)"
      @cancel="permDialog = null"
    />

    <!-- 行业工具包确认弹窗 -->
    <PackConfirmDialog
      v-if="packDialog"
      :name="packDialog.info.name"
      :deps="packDialog.info.packDependencies ?? []"
      @confirm="doInstallPack(packDialog!.path)"
      @cancel="packDialog = null"
    />

    <!-- URL 导入弹窗 -->
    <UrlImportDialog
      v-if="showUrlImport && !urlImporting"
      @confirm="onUrlImport"
      @cancel="showUrlImport = false"
    />

    <!-- 插件管理器 -->
    <ManagerDialog v-if="showManager" @close="showManager = false" />

    <!-- 动作选择浮层 -->
    <teleport to="body">
      <div v-if="actionMenu" class="action-menu-mask" @click.self="actionMenu = null">
        <div class="action-menu">
          <div class="action-menu-title">{{ actionMenu.plugin.name }}</div>
          <button
            v-for="(a, i) in actionMenu.actions"
            :key="i"
            class="action-item"
            @click="runAction(actionMenu.plugin, i)"
          >
            <span class="action-icon">{{ a.icon ? "" : "⚡" }}</span>
            <span>{{ a.label }}</span>
          </button>
        </div>
      </div>
    </teleport>
  </div>
</template>

<style scoped>
.panel {
  display: flex;
  flex-direction: column;
  height: 100%;
  background: var(--bg);
  background-image: var(--wallpaper-image);
  background-size: cover;
  background-position: center;
  transition: background 0.15s;
  position: relative;
}

.panel.is-dragging {
  background: var(--accent-soft);
}

.panel-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  padding: 12px 20px;
  background: var(--bg-panel);
  border-bottom: 1px solid var(--border);
  flex-shrink: 0;
}

.brand {
  display: flex;
  align-items: center;
  gap: 8px;
}

.logo {
  font-size: 18px;
}

.title {
  font-size: 15px;
  font-weight: 600;
}

.actions {
  display: flex;
  gap: 6px;
}

.icon-btn {
  width: 30px;
  height: 30px;
  border: 1px solid var(--border);
  border-radius: 6px;
  background: transparent;
  color: var(--text-secondary);
  font-size: 14px;
  cursor: pointer;
}

.icon-btn:disabled {
  opacity: 0.4;
  cursor: not-allowed;
}

.panel-body {
  flex: 1;
  overflow-y: auto;
  padding: 16px 20px;
}

.panel-footer {
  flex-shrink: 0;
  padding: 8px 20px;
  font-size: 12px;
  color: var(--text-secondary);
  background: var(--bg-panel);
  border-top: 1px solid var(--border);
}

.toast {
  position: absolute;
  top: 56px;
  left: 50%;
  transform: translateX(-50%);
  padding: 10px 18px;
  border-radius: 8px;
  font-size: 13px;
  box-shadow: 0 4px 16px rgba(0, 0, 0, 0.15);
  z-index: 10;
  background: var(--card-bg);
  border: 1px solid var(--border);
}

.toast.ok {
  border-color: #34c759;
  color: #2c9a47;
}

.toast.err {
  border-color: #ff3b30;
  color: #d6302a;
}

.toast-enter-active,
.toast-leave-active {
  transition: opacity 0.2s, transform 0.2s;
}
.toast-enter-from,
.toast-leave-to {
  opacity: 0;
  transform: translateX(-50%) translateY(-6px);
}

.action-menu-mask {
  position: fixed;
  inset: 0;
  background: rgba(0, 0, 0, 0.25);
  display: flex;
  align-items: center;
  justify-content: center;
  z-index: 100;
}

.action-menu {
  min-width: 220px;
  background: var(--card-bg);
  border: 1px solid var(--border);
  border-radius: 12px;
  box-shadow: 0 8px 32px rgba(0, 0, 0, 0.2);
  padding: 8px;
}

.action-menu-title {
  font-size: 13px;
  font-weight: 600;
  padding: 6px 10px 10px;
  border-bottom: 1px solid var(--border);
  margin-bottom: 6px;
  color: var(--text-secondary);
}

.action-item {
  display: flex;
  align-items: center;
  gap: 8px;
  width: 100%;
  padding: 10px 12px;
  border: none;
  border-radius: 8px;
  background: transparent;
  color: var(--text);
  font-size: 14px;
  cursor: pointer;
  text-align: left;
}

.action-item:hover {
  background: var(--card-hover);
  color: var(--accent);
}

.action-icon {
  width: 16px;
  text-align: center;
}
</style>
