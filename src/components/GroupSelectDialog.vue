<script setup lang="ts">
import { ref, computed } from "vue";
import { usePluginsStore } from "../stores/plugins";

const store = usePluginsStore();
const emit = defineEmits<{
  pick: [group: string | null];
  cancel: [];
}>();

// 现有分组（不含未分组）
const groups = computed(() => {
  const s = new Set<string>();
  for (const p of store.plugins) {
    if (p.group) s.add(p.group);
  }
  return [...s];
});

const newGroup = ref("");

function pick(g: string | null) {
  emit("pick", g);
}

function create() {
  const name = newGroup.value.trim();
  if (!name) return;
  emit("pick", name);
}
</script>

<template>
  <div class="gs-mask" @click.self="emit('cancel')">
    <div class="gs-dialog">
      <h3>选择分组</h3>
      <p class="gs-hint">将插件导入到已有分组，或创建新分组；不选择则归入「未分组」。</p>
      <div class="gs-groups">
        <button class="gs-item" @click="pick(null)">
          <span class="gs-name">未分组</span>
        </button>
        <button v-for="g in groups" :key="g" class="gs-item" @click="pick(g)">
          <span class="gs-name">{{ g }}</span>
        </button>
      </div>
      <div class="gs-create">
        <input
          v-model="newGroup"
          class="gs-input"
          placeholder="新分组名称，如「截图工具」"
          @keyup.enter="create"
        />
        <button class="btn primary" :disabled="!newGroup.trim()" @click="create">创建并导入</button>
      </div>
      <div class="gs-actions">
        <button class="btn ghost" @click="emit('cancel')">取消导入</button>
        <button class="btn" @click="pick(null)">跳过（未分组）</button>
      </div>
    </div>
  </div>
</template>

<style scoped>
.gs-mask {
  position: fixed;
  inset: 0;
  background: rgba(0, 0, 0, 0.35);
  display: flex;
  align-items: center;
  justify-content: center;
  z-index: 190;
}

.gs-dialog {
  width: 420px;
  background: var(--card-bg);
  border: 1px solid var(--border);
  border-radius: 14px;
  box-shadow: 0 12px 48px rgba(0, 0, 0, 0.25);
  padding: 20px;
}

.gs-dialog h3 {
  font-size: 15px;
  font-weight: 600;
}

.gs-hint {
  margin: 6px 0 12px;
  font-size: 12px;
  color: var(--text-secondary);
}

.gs-groups {
  display: flex;
  flex-wrap: wrap;
  gap: 8px;
  max-height: 160px;
  overflow-y: auto;
  margin-bottom: 12px;
}

.gs-item {
  padding: 6px 12px;
  border: 1px solid var(--border);
  border-radius: 8px;
  background: transparent;
  color: var(--text);
  font-size: 13px;
  cursor: pointer;
}

.gs-item:hover {
  border-color: var(--accent);
  color: var(--accent);
}

.gs-create {
  display: flex;
  gap: 8px;
  margin-bottom: 12px;
}

.gs-input {
  flex: 1;
  padding: 8px 12px;
  border: 1px solid var(--border);
  border-radius: 8px;
  background: var(--bg);
  color: var(--text);
  font-size: 13px;
  outline: none;
}

.gs-input:focus {
  border-color: var(--accent);
}

.gs-actions {
  display: flex;
  justify-content: flex-end;
  gap: 8px;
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

.btn.primary:disabled {
  opacity: 0.4;
  cursor: not-allowed;
}

.btn.ghost {
  color: var(--text-secondary);
}
</style>
