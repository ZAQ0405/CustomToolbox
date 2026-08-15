<script setup lang="ts">
import { ref } from "vue";

const emit = defineEmits<{ confirm: [url: string]; cancel: [] }>();
const url = ref("");
const error = ref("");

function submit() {
  const v = url.value.trim();
  if (!/^https?:\/\//i.test(v)) {
    error.value = "请输入以 http:// 或 https:// 开头的插件包链接";
    return;
  }
  emit("confirm", v);
}
</script>

<template>
  <div class="url-mask" @click.self="emit('cancel')">
    <div class="url-dialog">
      <h3>通过链接导入插件</h3>
      <p class="hint">粘贴插件包（.zip）的下载链接，将下载并进入安装流程</p>
      <input
        v-model="url"
        class="url-input"
        placeholder="https://example.com/plugin.zip"
        @keyup.enter="submit"
        autofocus
      />
      <p v-if="error" class="error">{{ error }}</p>
      <div class="actions">
        <button class="btn ghost" @click="emit('cancel')">取消</button>
        <button class="btn primary" @click="submit">下载并安装</button>
      </div>
    </div>
  </div>
</template>

<style scoped>
.url-mask {
  position: fixed;
  inset: 0;
  background: rgba(0, 0, 0, 0.35);
  display: flex;
  align-items: center;
  justify-content: center;
  z-index: 200;
}

.url-dialog {
  width: 420px;
  background: var(--card-bg);
  border: 1px solid var(--border);
  border-radius: 14px;
  box-shadow: 0 12px 48px rgba(0, 0, 0, 0.25);
  padding: 20px;
}

.url-dialog h3 {
  font-size: 15px;
  font-weight: 600;
}

.hint {
  margin: 6px 0 14px;
  font-size: 12px;
  color: var(--text-secondary);
}

.url-input {
  width: 100%;
  padding: 10px 12px;
  border: 1px solid var(--border);
  border-radius: 8px;
  background: var(--bg);
  color: var(--text);
  font-size: 13px;
  outline: none;
}

.url-input:focus {
  border-color: var(--accent);
}

.error {
  margin-top: 8px;
  font-size: 12px;
  color: #d6302a;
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
