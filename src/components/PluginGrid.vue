<script setup lang="ts">
import type { PluginEntry } from "../shared/types";
import PluginCard from "./PluginCard.vue";

defineProps<{ groups: { name: string; items: PluginEntry[] }[] }>();
defineEmits<{ cardClick: [plugin: PluginEntry]; import: [] }>();
</script>

<template>
  <div class="grid-wrap">
    <section v-for="g in groups" :key="g.name" class="group">
      <h3 class="group-title">{{ g.name }}</h3>
      <div class="grid">
        <PluginCard
          v-for="p in g.items"
          :key="p.id"
          :plugin="p"
          @click="$emit('cardClick', p)"
        />
        <button class="add-card" title="导入插件" @click="$emit('import')">+</button>
      </div>
    </section>
  </div>
</template>

<style scoped>
.grid-wrap {
  display: flex;
  flex-direction: column;
  gap: 24px;
}

.group-title {
  font-size: 12px;
  font-weight: 600;
  color: var(--text-secondary);
  margin-bottom: 10px;
  padding-left: 2px;
}

.grid {
  display: grid;
  grid-template-columns: repeat(auto-fill, minmax(96px, 1fr));
  gap: 12px;
}

.add-card {
  height: 96px;
  border: 1px dashed var(--border);
  border-radius: 12px;
  background: transparent;
  color: var(--text-secondary);
  font-size: 22px;
  cursor: pointer;
  transition: all 0.15s;
}

.add-card:hover {
  border-color: var(--accent);
  color: var(--accent);
}
</style>
