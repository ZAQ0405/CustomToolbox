<script setup lang="ts">
import { ref, computed } from "vue";
import { invoke } from "@tauri-apps/api/core";
import { permissionLabel } from "../shared/types";
import { usePluginsStore } from "../stores/plugins";
import type { PluginEntry } from "../shared/types";

const store = usePluginsStore();
const emit = defineEmits<{ close: [] }>();

// 卸载二次确认：点击一次变「确认卸载？」再点执行
const confirmingUninstall = ref<string | null>(null);

// 批量导出：勾选插件后一键打包
const selected = ref<Set<string>>(new Set());

function toggleSelect(id: string) {
  const s = new Set(selected.value);
  if (s.has(id)) s.delete(id);
  else s.add(id);
  selected.value = s;
}

async function exportSelected() {
  const ids = store.plugins.filter((p) => selected.value.has(p.id)).map((p) => p.id);
  if (ids.length === 0) return;
  try {
    const out = await invoke<string>("export_plugins", { ids });
    selected.value = new Set();
    window.alert("导出成功：\n" + out);
  } catch (e) {
    window.alert("导出失败：" + String(e));
  }
}

// 运行模式：关闭窗口自动结束（插件保持静默，快捷键/点击唤起）
async function setRunMode(p: PluginEntry, key: "autoStart" | "exitOnClose", value: boolean) {
  try {
    await invoke("set_plugin_run_mode", {
      id: p.id,
      autoStart: key === "autoStart" ? value : p.autoStart,
      exitOnClose: key === "exitOnClose" ? value : p.exitOnClose,
    });
  } catch (e) {
    console.error("set_plugin_run_mode 失败：", e);
  }
}

async function toggleEnabled(p: PluginEntry) {
  try {
    await invoke("set_plugin_enabled", { id: p.id, enabled: !p.enabled });
  } catch (e) {
    console.error("set_plugin_enabled 失败：", e);
  }
}

async function uninstall(p: PluginEntry) {
  if (confirmingUninstall.value !== p.id) {
    confirmingUninstall.value = p.id;
    return;
  }
  confirmingUninstall.value = null;
  try {
    await invoke("uninstall_plugin", { id: p.id });
  } catch (e) {
    console.error("uninstall 失败：", e);
  }
}

const selectedCount = computed(() => selected.value.size);
</script>

<template>
  <div class="mgr-mask" @click.self="emit('close')">
    <div class="mgr-dialog">
      <div class="mgr-header">
        <h3>插件管理</h3>
        <div class="mgr-tools">
          <span v-if="selectedCount" class="export-hint">已选 {{ selectedCount }} 个</span>
          <button class="btn export-btn" :disabled="!selectedCount" @click="exportSelected">
            📦 批量导出
          </button>
          <button class="close-btn" title="关闭" @click="emit('close')">✕</button>
        </div>
      </div>

      <div v-if="store.plugins.length === 0" class="mgr-empty">
        还没有安装任何插件
      </div>

      <div v-else class="mgr-list">
        <div v-for="p in store.plugins" :key="p.id" class="mgr-item" :class="{ disabled: !p.enabled }">
          <input
            type="checkbox"
            class="mgr-check"
            :checked="selected.has(p.id)"
            @change="toggleSelect(p.id)"
          />
          <div class="mgr-info">
            <span class="mgr-name">{{ p.name }}</span>
            <span class="mgr-meta">
              {{ p.pluginType }} · v{{ p.version }}
              <template v-if="p.grantedPermissions.length">
                · {{ p.grantedPermissions.map(permissionLabel).join("、") }}
              </template>
            </span>
            <span class="mgr-id">{{ p.id }}</span>
          </div>
          <div class="mgr-modes">
            <label class="mode" title="随工具箱启动时自动唤起该插件（适合需要常驻的工具，如桌面收纳盒）">
              <input
                type="checkbox"
                :checked="p.autoStart"
                @change="setRunMode(p, 'autoStart', ($event.target as HTMLInputElement).checked)"
              />
              随工具箱自启
            </label>
            <label class="mode" title="关闭插件窗口时自动结束其进程">
              <input
                type="checkbox"
                :checked="p.exitOnClose"
                @change="setRunMode(p, 'exitOnClose', ($event.target as HTMLInputElement).checked)"
              />
              关窗即退
            </label>
          </div>
          <div class="mgr-actions">
            <button
              class="btn"
              :class="p.enabled ? 'danger-ghost' : 'primary'"
              @click="toggleEnabled(p)"
            >
              {{ p.enabled ? "禁用" : "启用" }}
            </button>
            <button
              class="btn danger"
              :class="{ 'confirming': confirmingUninstall === p.id }"
              @click="uninstall(p)"
            >
              {{ confirmingUninstall === p.id ? "确认卸载？" : "卸载" }}
            </button>
          </div>
        </div>
      </div>
    </div>
  </div>
</template>

<style scoped>
.mgr-mask {
  position: fixed;
  inset: 0;
  background: rgba(0, 0, 0, 0.35);
  display: flex;
  align-items: center;
  justify-content: center;
  z-index: 150;
}

.mgr-dialog {
  width: 640px;
  max-height: 74vh;
  display: flex;
  flex-direction: column;
  background: var(--card-bg);
  border: 1px solid var(--border);
  border-radius: 14px;
  box-shadow: 0 12px 48px rgba(0, 0, 0, 0.25);
  padding: 18px 20px;
}

.mgr-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  margin-bottom: 12px;
}

.mgr-header h3 {
  font-size: 16px;
}

.mgr-tools {
  display: flex;
  align-items: center;
  gap: 8px;
}

.export-hint {
  font-size: 12px;
  color: var(--text-secondary);
}

.export-btn {
  padding: 6px 12px;
  border-radius: 8px;
  border: 1px solid var(--border);
  background: transparent;
  color: var(--text);
  font-size: 12px;
  cursor: pointer;
}

.export-btn:disabled {
  opacity: 0.4;
  cursor: not-allowed;
}

.close-btn {
  border: none;
  background: transparent;
  color: var(--text-secondary);
  font-size: 14px;
  cursor: pointer;
}

.mgr-empty {
  padding: 40px 0;
  text-align: center;
  color: var(--text-secondary);
}

.mgr-list {
  overflow-y: auto;
  display: flex;
  flex-direction: column;
  gap: 8px;
}

.mgr-item {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  padding: 12px 14px;
  border: 1px solid var(--border);
  border-radius: 10px;
}

.mgr-item.disabled {
  opacity: 0.55;
}

.mgr-check {
  flex-shrink: 0;
  width: 16px;
  height: 16px;
  cursor: pointer;
}

.mgr-info {
  display: flex;
  flex-direction: column;
  gap: 2px;
  min-width: 0;
  flex: 1;
}

.mgr-name {
  font-size: 14px;
  font-weight: 600;
}

.mgr-meta {
  font-size: 12px;
  color: var(--text-secondary);
}

.mgr-id {
  font-size: 11px;
  color: var(--text-secondary);
  opacity: 0.7;
}

.mgr-modes {
  display: flex;
  flex-direction: column;
  gap: 4px;
  flex-shrink: 0;
}

.mode {
  display: flex;
  align-items: center;
  gap: 4px;
  font-size: 12px;
  color: var(--text-secondary);
  cursor: pointer;
  white-space: nowrap;
}

.mode input {
  cursor: pointer;
}

.mgr-actions {
  display: flex;
  gap: 6px;
  flex-shrink: 0;
}

.btn {
  padding: 6px 12px;
  border-radius: 8px;
  border: 1px solid var(--border);
  background: transparent;
  color: var(--text);
  font-size: 12px;
  cursor: pointer;
}

.btn.primary {
  background: var(--accent);
  border-color: var(--accent);
  color: #fff;
}

.btn.danger {
  color: #d6302a;
  border-color: #d6302a;
  background: transparent;
}

.btn.danger.confirming {
  background: #d6302a;
  color: #fff;
}

.btn.danger-ghost {
  color: #d6302a;
}
</style>
