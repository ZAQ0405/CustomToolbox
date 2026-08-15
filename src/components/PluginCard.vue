<script setup lang="ts">
import type { PluginEntry } from "../shared/types";

defineProps<{ plugin: PluginEntry }>();
defineEmits<{ click: [] }>();
</script>

<template>
  <div class="card" :title="plugin.description || plugin.name" @click="$emit('click')">
    <div class="card-icon">
      <span class="placeholder">🧩</span>
    </div>
    <span class="card-name">{{ plugin.name }}</span>
    <span class="card-type">{{ plugin.pluginType }}</span>
  </div>
</template>

<style scoped>
.card {
  height: 96px;
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: 4px;
  background: var(--card-bg);
  border: 1px solid var(--border);
  border-radius: 12px;
  cursor: pointer;
  transition: all 0.15s;
  user-select: none;
}

.card:hover {
  border-color: var(--accent);
  background: var(--card-hover);
  transform: translateY(-1px);
}

.card-icon {
  width: 36px;
  height: 36px;
  display: flex;
  align-items: center;
  justify-content: center;
  font-size: 20px;
}

.card-icon img {
  width: 100%;
  height: 100%;
  object-fit: contain;
}

.card-name {
  font-size: 12px;
  max-width: 90%;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.card-type {
  font-size: 10px;
  color: var(--text-secondary);
  opacity: 0.7;
}
</style>
