<script setup lang="ts">
import { computed } from "vue";
import { copy } from "@/shared/copy";
import type { ItemView } from "@/shared/types";

const props = defineProps<{
  item: ItemView;
  selected: boolean;
  dragging?: boolean;
  dropSide?: "left" | "right" | null;
}>();

const emit = defineEmits<{
  (e: "select"): void;
  (e: "launch"): void;
  (e: "context", ev: MouseEvent): void;
  (e: "press", ev: PointerEvent): void;
}>();

const missingText = computed(() => {
  if (props.item.status !== "missing") return "";
  return props.item.kind === "shellApp"
    ? copy("item.app_missing")
    : copy("item.missing");
});

const ariaLabel = computed(() => {
  const status = missingText.value ? `，${missingText.value}` : "";
  return `${props.item.displayName}${status}`;
});

function onPointerDown(e: PointerEvent) {
  if (e.button !== 0) return;
  try {
    const el = e.currentTarget as HTMLElement | null;
    el?.setPointerCapture?.(e.pointerId);
  } catch {
    /* pointer capture unavailable */
  }
  emit("press", e);
}

function onPointerRelease(e: PointerEvent) {
  try {
    const el = e.currentTarget as HTMLElement | null;
    if (el?.hasPointerCapture?.(e.pointerId)) {
      el.releasePointerCapture(e.pointerId);
    }
  } catch {
    /* ignore */
  }
}
</script>

<template>
  <div
    class="folder-item"
    :class="{
      selected,
      missing: item.status === 'missing',
      dragging,
      'drop-left': dropSide === 'left',
      'drop-right': dropSide === 'right',
    }"
    role="gridcell"
    :aria-selected="selected"
    :aria-label="ariaLabel"
    :data-item-id="item.id"
    @pointerdown="onPointerDown"
    @pointerup="onPointerRelease"
    @pointercancel="onPointerRelease"
    @click="emit('select')"
    @dblclick="emit('launch')"
    @contextmenu.stop.prevent="emit('context', $event)"
  >
    <div class="icon-wrap">
      <img
        class="icon"
        :src="item.iconUrl"
        alt=""
        draggable="false"
      />
      <span
        v-if="item.status === 'missing'"
        class="missing-badge"
        :title="missingText"
        aria-hidden="true"
      >
        !
      </span>
    </div>
    <div class="name" :title="item.displayName">{{ item.displayName }}</div>
  </div>
</template>

<style scoped>
.folder-item {
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: flex-start;
  gap: 6px;
  width: 100%;
  min-width: 0;
  padding: 6px 2px 4px;
  border-radius: var(--ef-radius-item);
  border: 1px solid transparent;
  box-sizing: border-box;
  cursor: default;
  user-select: none;
  -webkit-user-select: none;
  position: relative;
}
.folder-item:hover {
  background: var(--ef-surface-hover);
}
.folder-item.selected {
  background: var(--ef-surface-selected);
  border-color: var(--ef-accent);
}
.folder-item.selected:focus-visible {
  outline: none;
}
.folder-item.dragging {
  opacity: 0.35;
}
.folder-item.drop-left::before,
.folder-item.drop-right::before {
  content: "";
  position: absolute;
  top: 4px;
  bottom: 4px;
  width: 3px;
  border-radius: 2px;
  background: var(--ef-accent);
}
.folder-item.drop-left::before {
  left: -2px;
}
.folder-item.drop-right::before {
  right: -2px;
}
.icon-wrap {
  position: relative;
  width: var(--ef-grid-icon, 48px);
  height: var(--ef-grid-icon, 48px);
  display: flex;
  align-items: center;
  justify-content: center;
  flex-shrink: 0;
  transition: width 0.12s ease, height 0.12s ease;
}
.icon {
  width: 100%;
  height: 100%;
  object-fit: contain;
  pointer-events: none;
  -webkit-user-drag: none;
}
.folder-item.missing .icon {
  filter: grayscale(1);
  opacity: 0.55;
}
.missing-badge {
  position: absolute;
  right: -2px;
  bottom: -2px;
  width: 16px;
  height: 16px;
  border-radius: 50%;
  background: var(--ef-danger);
  color: #fff;
  font-size: 11px;
  font-weight: 700;
  line-height: 16px;
  text-align: center;
  box-shadow: 0 0 0 2px var(--ef-panel, var(--ef-bg));
}
.name {
  width: 100%;
  font-size: 12px;
  line-height: 16px;
  text-align: center;
  overflow: hidden;
  display: -webkit-box;
  -webkit-line-clamp: 2;
  -webkit-box-orient: vertical;
  word-break: break-all;
  overflow-wrap: anywhere;
  max-height: 32px;
}
</style>
