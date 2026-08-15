<script setup lang="ts">
import { ref } from "vue";
import { permissionLabel } from "../shared/types";
import type { PackageInspectDto } from "../shared/types";

const props = defineProps<{ info: PackageInspectDto }>();
const emit = defineEmits<{ confirm: [granted: string[]]; cancel: [] }>();

// 默认全选申请的所有权限
const selected = ref<Set<string>>(new Set(props.info.permissions));

function toggle(p: string) {
  if (selected.value.has(p)) selected.value.delete(p);
  else selected.value.add(p);
  selected.value = new Set(selected.value); // 触发响应式
}

function selectAll() {
  selected.value = new Set(props.info.permissions);
}

function confirm() {
  emit("confirm", [...selected.value]);
}
</script>

<template>
  <div class="perm-mask" @click.self="emit('cancel')">
    <div class="perm-dialog">
      <h3 class="perm-title">安装「{{ info.name }}」</h3>
      <p class="perm-version">
        {{ info.id }} · v{{ info.version }}
        <template v-if="info.description"> · {{ info.description }}</template>
      </p>

      <p class="perm-heading">
        该插件申请了 {{ info.permissions.length }} 项权限，请选择要授予的项：
      </p>

      <div class="perm-list">
        <label v-for="p in info.permissions" :key="p" class="perm-item">
          <input
            type="checkbox"
            :checked="selected.has(p)"
            @change="toggle(p)"
          />
          <div class="perm-text">
            <span class="perm-code">{{ p }}</span>
            <span class="perm-desc">{{ permissionLabel(p) }}</span>
          </div>
        </label>
      </div>

      <div class="perm-actions">
        <button class="btn ghost" @click="emit('cancel')">取消</button>
        <button class="btn ghost" @click="selectAll">全选</button>
        <button class="btn primary" @click="confirm">安装（{{ selected.size }} 项权限）</button>
      </div>
    </div>
  </div>
</template>

<style scoped>
.perm-mask {
  position: fixed;
  inset: 0;
  background: rgba(0, 0, 0, 0.35);
  display: flex;
  align-items: center;
  justify-content: center;
  z-index: 200;
}

.perm-dialog {
  width: 420px;
  max-height: 70vh;
  display: flex;
  flex-direction: column;
  background: var(--card-bg);
  border: 1px solid var(--border);
  border-radius: 14px;
  box-shadow: 0 12px 48px rgba(0, 0, 0, 0.25);
  padding: 20px;
}

.perm-title {
  font-size: 16px;
  font-weight: 600;
}

.perm-version {
  margin-top: 4px;
  font-size: 12px;
  color: var(--text-secondary);
  word-break: break-all;
}

.perm-heading {
  margin: 14px 0 8px;
  font-size: 13px;
  color: var(--text-secondary);
}

.perm-list {
  overflow-y: auto;
  border: 1px solid var(--border);
  border-radius: 10px;
  padding: 4px;
  flex: 1;
}

.perm-item {
  display: flex;
  align-items: flex-start;
  gap: 10px;
  padding: 10px 10px;
  border-radius: 8px;
  cursor: pointer;
}

.perm-item:hover {
  background: var(--card-hover);
}

.perm-item input {
  margin-top: 3px;
  accent-color: var(--accent);
}

.perm-text {
  display: flex;
  flex-direction: column;
  gap: 2px;
}

.perm-code {
  font-family: "Consolas", monospace;
  font-size: 12px;
  color: var(--accent);
}

.perm-desc {
  font-size: 12px;
  color: var(--text-secondary);
}

.perm-actions {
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

.btn:hover {
  border-color: var(--accent);
}

.btn.primary {
  background: var(--accent);
  border-color: var(--accent);
  color: #fff;
}

.btn.primary:hover {
  filter: brightness(1.08);
}
</style>
