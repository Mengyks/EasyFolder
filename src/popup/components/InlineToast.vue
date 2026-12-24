<script setup lang="ts">
import { onBeforeUnmount, watch } from "vue";
import { useFolderStore } from "../stores/folder";

const store = useFolderStore();
let timer: ReturnType<typeof setTimeout> | null = null;

function clearTimer() {
  if (timer) {
    clearTimeout(timer);
    timer = null;
  }
}

watch(
  () => store.inlineToast?.id ?? null,
  (id) => {
    clearTimer();
    if (id === null) return;
    const current = store.inlineToast;
    if (!current) return;
    timer = setTimeout(() => {
      timer = null;
      store.clearToast(current.id);
    }, current.durationMs);
  },
  { immediate: true },
);

onBeforeUnmount(clearTimer);
</script>

<template>
  <div
    v-if="store.inlineToast"
    class="inline-toast"
    :class="store.inlineToast.tone"
    role="status"
    aria-live="polite"
  >
    <span class="toast-text" :title="store.inlineToast.message">
      {{ store.inlineToast.message }}
    </span>
  </div>
</template>

<style scoped>
.inline-toast {
  position: absolute;
  left: 50%;
  bottom: 12px;
  transform: translateX(-50%);
  max-width: calc(100% - 24px);
  box-sizing: border-box;
  display: flex;
  align-items: center;
  gap: 12px;
  padding: 8px 12px;
  border-radius: 10px;
  background: #25252b;
  color: #f5f5f7;
  box-shadow: 0 8px 24px rgba(0, 0, 0, 0.35);
  border: 1px solid rgba(255, 255, 255, 0.08);
  font-size: 12px;
  z-index: 35;
  pointer-events: auto;
}
.inline-toast.error {
  border-color: color-mix(in srgb, var(--ef-danger) 60%, transparent);
}
.inline-toast.error::before {
  content: "";
  width: 3px;
  align-self: stretch;
  border-radius: 2px;
  background: var(--ef-danger);
  margin: -2px 0;
}
.toast-text {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  min-width: 0;
}
</style>
