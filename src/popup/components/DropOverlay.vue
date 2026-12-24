<script setup lang="ts">
import { useFolderStore } from "../stores/folder";

const store = useFolderStore();
</script>

<template>
  <div v-if="store.dropOverlay" class="drop-overlay" aria-hidden="true">
    <div class="drop-hint">松手添加到「{{ store.name }}」</div>
  </div>
</template>

<style scoped>
.drop-overlay {
  position: absolute;
  inset: 0;
  z-index: 25;
  pointer-events: none;
  border: 2px solid var(--ef-accent);
  border-radius: inherit;
  background: color-mix(in srgb, var(--ef-accent) 14%, transparent);
  display: flex;
  align-items: center;
  justify-content: center;
}
.drop-hint {
  padding: 8px 14px;
  border-radius: 10px;
  background: var(--ef-panel, var(--ef-bg));
  border: 1px solid var(--ef-border);
  box-shadow: var(--ef-panel-shadow, 0 6px 20px rgba(0, 0, 0, 0.25));
  font-size: 13px;
  font-weight: 600;
  max-width: calc(100% - 32px);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
</style>
