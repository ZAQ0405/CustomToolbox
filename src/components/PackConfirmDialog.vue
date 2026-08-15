<script setup lang="ts">
import type { PackDepInfo } from "../shared/types";

defineProps<{ name: string; deps: PackDepInfo[] }>();
const emit = defineEmits<{ confirm: []; cancel: [] }>();
</script>

<template>
  <div class="pack-mask" @click.self="emit('cancel')">
    <div class="pack-dialog">
      <h3>安装行业工具包「{{ name }}」</h3>
      <p class="hint">将一次性安装以下 {{ deps.length }} 个工具，并自动归入同一分组：</p>

      <div class="dep-list">
        <div v-for="d in deps" :key="d.id" class="dep-item">
          <span class="dep-id">{{ d.id }}</span>
          <span class="dep-src">{{ d.url ? "远程下载" : "包内自带" }}</span>
        </div>
      </div>

      <p class="warn">工具包内各插件将按其声明权限安装；安装后可在「插件管理」中调整。</p>

      <div class="actions">
        <button class="btn ghost" @click="emit('cancel')">取消</button>
        <button class="btn primary" @click="emit('confirm')">安装全部</button>
      </div>
    </div>
  </div>
</template>

<style scoped>
.pack-mask {
  position: fixed;
  inset: 0;
  background: rgba(0, 0, 0, 0.35);
  display: flex;
  align-items: center;
  justify-content: center;
  z-index: 200;
}

.pack-dialog {
  width: 440px;
  background: var(--card-bg);
  border: 1px solid var(--border);
  border-radius: 14px;
  box-shadow: 0 12px 48px rgba(0, 0, 0, 0.25);
  padding: 20px;
}

.pack-dialog h3 {
  font-size: 15px;
  font-weight: 600;
}

.hint {
  margin: 8px 0 12px;
  font-size: 12px;
  color: var(--text-secondary);
}

.dep-list {
  border: 1px solid var(--border);
  border-radius: 10px;
  padding: 4px;
  max-height: 240px;
  overflow-y: auto;
}

.dep-item {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  padding: 9px 12px;
  border-radius: 8px;
}

.dep-item:hover {
  background: var(--card-hover);
}

.dep-id {
  font-family: "Consolas", monospace;
  font-size: 12px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.dep-src {
  flex-shrink: 0;
  font-size: 11px;
  color: var(--text-secondary);
}

.warn {
  margin-top: 10px;
  font-size: 11px;
  color: var(--text-secondary);
}

.actions {
  display: flex;
  justify-content: flex-end;
  gap: 8px;
  margin-top: 16px;
}

.btn {
  padding: 8px 14px;
  border-radius: 8px;
  border: 1px solid var(--border);
  background: transparent;
  color: var(--text);
  font-size: 13px;
  cursor: pointer;
}

.btn.primary {
  background: var(--accent);
  border-color: var(--accent);
  color: #fff;
}
</style>
