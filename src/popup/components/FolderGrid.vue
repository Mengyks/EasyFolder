<script setup lang="ts">
import { nextTick, onBeforeUnmount, onMounted, ref } from "vue";
import { copy } from "@/shared/copy";
import type { ItemView } from "@/shared/types";
import { useFolderStore } from "../stores/folder";
import FolderItem from "./FolderItem.vue";

const store = useFolderStore();
const gridRef = ref<HTMLElement | null>(null);

const dragTargetIndex = ref<number | null>(null);
const dragTargetSide = ref<"left" | "right" | null>(null);

interface PressInfo {
  itemId: string;
  index: number;
  startX: number;
  startY: number;
  pointerId: number;
}
interface ActiveDrag {
  itemId: string;
  index: number;
  pointerId: number;
}

let press: PressInfo | null = null;
let activeDrag: ActiveDrag | null = null;
let suppressClickUntil = 0;

function clickSuppressed(): boolean {
  return Date.now() < suppressClickUntil;
}

// ---------- item pointer / drag sorting ----------

function detachDragListeners() {
  window.removeEventListener("pointermove", onWindowPointerMove, true);
  window.removeEventListener("pointerup", onWindowPointerUp, true);
  window.removeEventListener("pointercancel", onWindowPointerCancel, true);
}

function onItemPointerDown(item: ItemView, index: number, e: PointerEvent) {
  if (e.button !== 0 || store.loading) return;
  store.closeMenus();
  press = {
    itemId: item.id,
    index,
    startX: e.clientX,
    startY: e.clientY,
    pointerId: e.pointerId,
  };
  window.addEventListener("pointermove", onWindowPointerMove, true);
  window.addEventListener("pointerup", onWindowPointerUp, true);
  window.addEventListener("pointercancel", onWindowPointerCancel, true);
}

function beginDrag(p: PressInfo) {
  const item = store.items[p.index];
  if (!item) return;
  activeDrag = { itemId: p.itemId, index: p.index, pointerId: p.pointerId };
  store.draggingItemId = p.itemId;
  store.selectedId = null;
  store.contextMenu = null;
  store.dragGhost = {
    x: p.startX,
    y: p.startY,
    name: item.displayName,
    iconUrl: item.iconUrl,
  };
}

function isPointerOutsideWindow(e: PointerEvent): boolean {
  return (
    e.clientX < 0 ||
    e.clientY < 0 ||
    e.clientX >= window.innerWidth ||
    e.clientY >= window.innerHeight
  );
}

function onWindowPointerMove(e: PointerEvent) {
  if (press && !activeDrag) {
    const dx = e.clientX - press.startX;
    const dy = e.clientY - press.startY;
    if (Math.hypot(dx, dy) < 6) return;
    beginDrag(press);
  }
  if (!activeDrag) return;
  e.preventDefault();
  if (store.dragGhost) {
    store.dragGhost = {
      ...store.dragGhost,
      x: e.clientX,
      y: e.clientY,
    };
  }
  const targetEl = document
    .elementFromPoint(e.clientX, e.clientY)
    ?.closest<HTMLElement>("[data-item-id]");
  if (targetEl && gridRef.value?.contains(targetEl)) {
    const idx = store.items.findIndex((i) => i.id === targetEl.dataset.itemId);
    if (idx >= 0) {
      const rect = targetEl.getBoundingClientRect();
      dragTargetIndex.value = idx;
      dragTargetSide.value =
        e.clientX < rect.left + rect.width / 2 ? "left" : "right";
    }
  } else {
    dragTargetIndex.value = null;
    dragTargetSide.value = null;
  }
}

function clearDragVisuals() {
  store.draggingItemId = null;
  store.dragTargetIndex = null;
  store.dragGhost = null;
  dragTargetIndex.value = null;
  dragTargetSide.value = null;
}

function finishDrag(commit: boolean) {
  detachDragListeners();
  const drag = activeDrag;
  activeDrag = null;
  press = null;
  const targetIndex = dragTargetIndex.value;
  const side = dragTargetSide.value ?? "left";
  clearDragVisuals();
  if (!drag) return;
  suppressClickUntil = Date.now() + 350;
  if (!commit || targetIndex === null) return;
  const items = store.items;
  if (targetIndex === drag.index && items[targetIndex]?.id === drag.itemId) return;
  if (items[targetIndex]?.id === drag.itemId) return; // hovering itself
  const order = items.slice();
  const [moved] = order.splice(drag.index, 1);
  if (!moved) return;
  let insertAt = targetIndex > drag.index ? targetIndex - 1 : targetIndex;
  if (side === "right") insertAt += 1;
  if (insertAt < 0) insertAt = 0;
  if (insertAt > order.length) insertAt = order.length;
  if (insertAt === drag.index) return;
  order.splice(insertAt, 0, moved);
  const orderedIds = order.map((i) => i.id);
  // Optimistic local order; rolled back by reload on failure.
  store.items = order;
  void store.reorderItems(orderedIds);
}

function onWindowPointerUp(e: PointerEvent) {
  if (activeDrag && activeDrag.pointerId !== e.pointerId) return;
  if (!activeDrag && press && press.pointerId !== e.pointerId) return;
  const drag = activeDrag;
  const outside = isPointerOutsideWindow(e);
  const copyShortcut = outside && e.ctrlKey;
  finishDrag(!outside);
  if (drag && outside) {
    // Dropping outside the popup window moves the item to the desktop;
    // holding Ctrl while dragging out copies a shortcut instead.
    if (copyShortcut) {
      void store.copyShortcutToDesktop(drag.itemId);
    } else {
      void store.moveItemToDesktop(drag.itemId);
    }
  }
}

function onWindowPointerCancel() {
  finishDrag(false);
}

// ---------- click / double-click / context menu ----------

function onItemClick(item: ItemView) {
  if (clickSuppressed() || store.draggingItemId) return;
  store.select(item.id);
}

function onItemLaunch(item: ItemView) {
  if (clickSuppressed() || store.draggingItemId) return;
  store.select(item.id);
  void store.launchItem(item.id);
}

function onItemContext(item: ItemView, e: MouseEvent) {
  if (store.draggingItemId) return;
  store.openContextMenu("item", e.clientX, e.clientY, item.id);
}

function onBlankContextMenu(e: MouseEvent) {
  if (store.draggingItemId) return;
  store.openContextMenu("blank", e.clientX, e.clientY);
}

// ---------- keyboard navigation ----------

function measureColumns(): number {
  const grid = gridRef.value;
  if (!grid) return 1;
  const style = window.getComputedStyle(grid);
  const template = style.gridTemplateColumns;
  const count = template.split(" ").filter((part) => part.trim().length > 0).length;
  return Math.max(1, count || 1);
}

function scrollSelectedIntoView() {
  const id = store.selectedId;
  if (!id) return;
  void nextTick(() => {
    const el = gridRef.value?.querySelector<HTMLElement>(
      `[data-item-id="${CSS.escape(id)}"]`,
    );
    el?.scrollIntoView({ block: "nearest", inline: "nearest" });
  });
}

function onGridKeyDown(e: KeyboardEvent) {
  const items = store.items;
  if (items.length === 0) return;
  const cols = measureColumns();
  const current = store.selectedId
    ? items.findIndex((i) => i.id === store.selectedId)
    : -1;
  let next = current;
  switch (e.key) {
    case "ArrowLeft":
      next = current < 0 ? 0 : current - 1;
      break;
    case "ArrowRight":
      next = current < 0 ? 0 : current + 1;
      break;
    case "ArrowUp":
      next = current < 0 ? 0 : current - cols;
      break;
    case "ArrowDown":
      next = current < 0 ? 0 : current + cols;
      break;
    case "Home":
      next = 0;
      break;
    case "End":
      next = items.length - 1;
      break;
    case "Enter":
      e.preventDefault();
      if (store.selectedItem) void store.launchItem(store.selectedItem.id);
      return;
    case "Delete":
      e.preventDefault();
      if (store.selectedItem) void store.removeItems([store.selectedItem.id]);
      return;
    case "PageUp":
      e.preventDefault();
      gridRef.value?.scrollBy({ top: -(gridRef.value.clientHeight * 0.9) });
      return;
    case "PageDown":
      e.preventDefault();
      gridRef.value?.scrollBy({ top: gridRef.value.clientHeight * 0.9 });
      return;
    default:
      return;
  }
  e.preventDefault();
  next = Math.max(0, Math.min(items.length - 1, next));
  if (next >= 0 && next !== current) {
    store.select(items[next].id);
    scrollSelectedIntoView();
  }
}

function dropSideFor(index: number): "left" | "right" | null {
  if (!store.draggingItemId || dragTargetIndex.value === null) return null;
  if (index !== dragTargetIndex.value) return null;
  if (store.items[index]?.id === store.draggingItemId) return null;
  return dragTargetSide.value;
}

// ---------- lifecycle ----------

let resizeObserver: ResizeObserver | null = null;

onMounted(() => {
  if (gridRef.value && typeof ResizeObserver !== "undefined") {
    resizeObserver = new ResizeObserver(() => {
      // Column count is measured on demand; observe only to trigger layout updates.
    });
    resizeObserver.observe(gridRef.value);
  }
});

onBeforeUnmount(() => {
  detachDragListeners();
  resizeObserver?.disconnect();
  clearDragVisuals();
});

defineExpose({ onBlankContextMenu });
</script>

<template>
  <div class="grid-area" @contextmenu.prevent="onBlankContextMenu">
    <div
      v-if="store.items.length === 0 && !store.loading"
      class="empty-state"
    >
      <svg
        class="empty-art"
        viewBox="0 0 96 80"
        width="96"
        height="80"
        aria-hidden="true"
      >
        <path
          d="M8 20a8 8 0 0 1 8-8h22l8 9h34a8 8 0 0 1 8 8v35a8 8 0 0 1-8 8H16a8 8 0 0 1-8-8V20z"
          fill="var(--ef-surface-hover)"
          stroke="var(--ef-border)"
          stroke-width="2"
        />
        <path
          d="M24 40h48M24 52h30"
          stroke="var(--ef-text-secondary)"
          stroke-width="3"
          stroke-linecap="round"
          opacity="0.5"
        />
      </svg>
      <h2>{{ copy("popup.empty.title") }}</h2>
      <p>{{ copy("popup.empty.hint") }}</p>
      <div class="empty-actions">
        <button
          type="button"
          class="btn primary"
          @click="store.pickAndAdd('files')"
        >
          {{ copy("popup.action.add_files") }}
        </button>
        <button
          type="button"
          class="btn"
          @click="store.pickAndAdd('folders')"
        >
          {{ copy("popup.action.add_folders") }}
        </button>
        <!-- v1.1 (M5): 「添加应用…」 button goes here -->
      </div>
    </div>

    <div
      v-else
      ref="gridRef"
      class="folder-grid"
      role="grid"
      :aria-label="store.name"
      tabindex="0"
      @keydown="onGridKeyDown"
      @scroll="store.contextMenu = null"
      @contextmenu.prevent="onBlankContextMenu"
      @dragstart.prevent
    >
      <FolderItem
        v-for="(item, index) in store.items"
        :key="item.id"
        :item="item"
        :selected="store.selectedId === item.id"
        :dragging="store.draggingItemId === item.id"
        :drop-side="dropSideFor(index)"
        @select="onItemClick(item)"
        @launch="onItemLaunch(item)"
        @context="onItemContext(item, $event)"
        @press="onItemPointerDown(item, index, $event)"
      />
    </div>

    <div
      v-if="store.dragGhost"
      class="drag-ghost"
      :style="{ left: `${store.dragGhost.x + 10}px`, top: `${store.dragGhost.y + 10}px` }"
    >
      <img :src="store.dragGhost.iconUrl" alt="" draggable="false" />
      <span>{{ store.dragGhost.name }}</span>
    </div>
  </div>
</template>

<style scoped>
.grid-area {
  position: relative;
  flex: 1;
  min-height: 0;
  display: flex;
  flex-direction: column;
  overflow: hidden;
}
.folder-grid {
  flex: 1;
  min-height: 0;
  overflow-y: auto;
  overflow-x: hidden;
  display: grid;
  grid-template-columns: repeat(
    auto-fill,
    minmax(calc(var(--ef-grid-icon, 48px) + 36px), 1fr)
  );
  grid-auto-rows: min-content;
  gap: var(--ef-space-2);
  padding: var(--ef-space-3);
  align-content: start;
  outline: none;
  scrollbar-width: thin;
  scrollbar-gutter: stable;
}
.folder-grid:focus-visible {
  box-shadow: inset 0 0 0 2px var(--ef-accent);
  border-radius: 6px;
}
.empty-state {
  flex: 1;
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: 8px;
  padding: 16px;
  text-align: center;
}
.empty-art {
  margin-bottom: 2px;
}
.empty-state h2 {
  margin: 0;
  font-size: 15px;
  font-weight: 600;
}
.empty-state p {
  margin: 0;
  font-size: 12px;
  color: var(--ef-text-secondary);
  max-width: 260px;
  line-height: 1.5;
}
.empty-actions {
  display: flex;
  gap: 8px;
  margin-top: 8px;
  flex-wrap: wrap;
  justify-content: center;
}
.btn {
  border: 1px solid var(--ef-border);
  background: transparent;
  color: var(--ef-text);
  border-radius: 6px;
  padding: 6px 12px;
  font-size: 12px;
  cursor: pointer;
}
.btn:hover {
  background: var(--ef-surface-hover);
}
.btn.primary {
  background: var(--ef-accent);
  border-color: transparent;
  color: #fff;
}
.btn.primary:hover {
  filter: brightness(1.06);
}
.btn:focus-visible {
  outline: 2px solid var(--ef-accent);
  outline-offset: 2px;
}
.drag-ghost {
  position: fixed;
  z-index: 40;
  display: flex;
  align-items: center;
  gap: 8px;
  max-width: 160px;
  padding: 6px 10px 6px 6px;
  border-radius: 8px;
  background: var(--ef-panel, var(--ef-bg));
  border: 1px solid var(--ef-border);
  box-shadow: var(--ef-panel-shadow, 0 8px 24px rgba(0, 0, 0, 0.3));
  opacity: 0.88;
  pointer-events: none;
  font-size: 12px;
  text-shadow: none;
}
.drag-ghost img {
  width: clamp(24px, calc(var(--ef-grid-icon, 48px) * 0.67), 48px);
  height: clamp(24px, calc(var(--ef-grid-icon, 48px) * 0.67), 48px);
  object-fit: contain;
}
.drag-ghost span {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
</style>
