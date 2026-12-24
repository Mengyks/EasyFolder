<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref } from "vue";
import { onToastClose, onToastOpen } from "@/shared/ipc";
import type { ToastPayload } from "@/shared/types";

const toast = ref<ToastPayload | null>(null);
const unlisteners: Array<() => void> = [];

const isOnboarding = computed(() => toast.value?.layout === "onboarding");
const isError = computed(() => toast.value?.tone === "error");
const singleText = computed(() => toast.value?.message ?? "");

onMounted(async () => {
  unlisteners.push(
    await onToastOpen((payload) => {
      toast.value = payload;
    }),
  );
  unlisteners.push(
    await onToastClose((payload) => {
      if (!toast.value || toast.value.toastId === payload.toastId) {
        toast.value = null;
      }
    }),
  );
});

onBeforeUnmount(() => {
  for (const unlisten of unlisteners) unlisten();
});
</script>

<template>
  <div class="toast-root">
    <div
      v-if="toast"
      class="toast-card"
      :class="[toast.tone, toast.layout]"
      role="status"
      aria-live="polite"
    >
      <template v-if="isOnboarding">
        <div class="onboarding-icon" aria-hidden="true">
          <svg viewBox="0 0 24 24" width="20" height="20">
            <path
              d="M3 7.5A2.5 2.5 0 0 1 5.5 5h4l2 2.5h7A2.5 2.5 0 0 1 21 10v7a2.5 2.5 0 0 1-2.5 2.5h-13A2.5 2.5 0 0 1 3 17z"
              fill="currentColor"
            />
          </svg>
        </div>
        <div class="onboarding-body">
          <div class="onboarding-title">{{ toast.title }}</div>
          <div
            v-for="(line, index) in toast.lines ?? []"
            :key="index"
            class="onboarding-line"
            :title="line"
          >
            {{ line }}
          </div>
        </div>
      </template>

      <template v-else>
        <span v-if="isError" class="error-icon" aria-hidden="true">
          <svg viewBox="0 0 16 16" width="14" height="14">
            <circle cx="8" cy="8" r="6.8" fill="none" stroke="currentColor" stroke-width="1.5" />
            <path d="M8 4.3v4.5" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" />
            <circle cx="8" cy="11.3" r="0.9" fill="currentColor" />
          </svg>
        </span>
        <span class="toast-text" :title="singleText">{{ singleText }}</span>
      </template>
    </div>
  </div>
</template>

<style scoped>
.toast-root {
  height: 100%;
  width: 100%;
}
.toast-card {
  height: 100%;
  box-sizing: border-box;
  display: flex;
  align-items: center;
  gap: 10px;
  padding: 0 14px;
  border-radius: var(--ef-radius-toast);
  background: rgba(37, 37, 43, 0.96);
  color: #f5f5f7;
  border: 1px solid rgba(255, 255, 255, 0.08);
  box-shadow: 0 8px 24px rgba(0, 0, 0, 0.35);
  overflow: hidden;
  user-select: none;
}
.toast-card.error {
  border-color: color-mix(in srgb, var(--ef-danger) 60%, transparent);
}
.toast-card.onboarding {
  padding: 12px 14px;
  gap: 12px;
}
.error-icon {
  color: var(--ef-danger);
  display: inline-flex;
  flex-shrink: 0;
}
.toast-text {
  flex: 1 1 auto;
  min-width: 0;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
  font-size: 12.5px;
}
.onboarding-icon {
  flex-shrink: 0;
  width: 32px;
  height: 32px;
  border-radius: 8px;
  display: flex;
  align-items: center;
  justify-content: center;
  background: color-mix(in srgb, var(--ef-accent) 22%, transparent);
  color: #6fb3ff;
}
.onboarding-body {
  min-width: 0;
  display: flex;
  flex-direction: column;
  gap: 2px;
}
.onboarding-title {
  font-size: 13px;
  font-weight: 600;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}
.onboarding-line {
  font-size: 11.5px;
  color: #c9c9d1;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}
</style>
