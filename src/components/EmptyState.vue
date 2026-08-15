<script setup lang="ts">
// 空状态引导：纯底座产品的第一次表达——功能完全空白，拖入插件开始使用
</script>

<template>
  <div class="empty">
    <div class="empty-icon">📦</div>
    <h2 class="empty-title">工具箱还是空的</h2>
    <p class="empty-desc">
      这里不预装任何功能，所有工具都需要你自己导入。<br />
      把插件文件（.zip 或文件夹）拖进这个窗口即可安装。
    </p>
    <div class="empty-hint">
      <span>💡 首次使用？可以从一个「快捷启动」插件开始，把常用软件或网址放进来</span>
    </div>
  </div>
</template>

<style scoped>
.empty {
  height: 100%;
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  text-align: center;
  gap: 10px;
  color: var(--text);
}

.empty-icon {
  font-size: 52px;
  opacity: 0.7;
}

.empty-title {
  font-size: 20px;
  font-weight: 600;
}

.empty-desc {
  color: var(--text-secondary);
  font-size: 13px;
  line-height: 1.7;
}

.empty-hint {
  margin-top: 14px;
  padding: 8px 16px;
  background: var(--accent-soft);
  color: var(--accent);
  border-radius: 8px;
  font-size: 12px;
}
</style>
