<script setup lang="ts">
import { computed } from "vue";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { copy } from "@/shared/copy";
import { IPC } from "@/shared/ipc";
import { useFolderStore } from "../stores/folder";

const store = useFolderStore();

const maxLabel = computed(() =>
  store.maximized ? copy("popup.restore") : copy("popup.maximize"),
);

function onDragMouseDown(e: MouseEvent) {
  if (e.button !== 0 || store.maximized) return;
  e.preventDefault();
  getCurrentWindow().startDragging().catch((err) => {
    console.warn("startDragging failed", err);
  });
}

function onDragDblClick(e: MouseEvent) {
  e.preventDefault();
  e.stopPropagation();
  if (e.button === 0) {
    void store.toggleMaximize();
  }
}

function pick(mode: "files" | "folders") {
  void store.pickAndAdd(mode);
}

function openSettings() {
  store.closeMenus();
  IPC.openSettings().catch((err) => {
    console.warn("openSettings failed", err);
  });
}
</script>

<template>
  <header class="titlebar">
    <div class="title" :title="store.name">{{ store.name }}</div>
    <div
      class="drag-region"
      @mousedown="onDragMouseDown"
      @dblclick="onDragDblClick"
    ></div>
    <div class="actions">
      <button
        class="tb-btn"
        type="button"
        :aria-label="copy('popup.settings')"
        :title="copy('popup.settings')"
        @click.stop="openSettings"
      >
        <svg viewBox="0 0 16 16" width="14" height="14" aria-hidden="true">
          <path
            d="M8 5.4a2.6 2.6 0 1 0 0 5.2 2.6 2.6 0 0 0 0-5.2z"
            fill="none"
            stroke="currentColor"
            stroke-width="1.3"
          />
          <path
            d="M8 1.9l.9 1.5 1.7-.4.5 1.7 1.7.5-.4 1.7L14.1 8l-1.7.9.4 1.7-1.7.5-.5 1.7-1.7-.4L8 14.1l-.9-1.7-1.7.4-.5-1.7-1.7-.5.4-1.7L1.9 8l1.7-.9-.4-1.7 1.7-.5.5-1.7 1.7.4L8 1.9z"
            fill="none"
            stroke="currentColor"
            stroke-width="1.15"
            stroke-linejoin="round"
          />
        </svg>
      </button>
      <div class="plus-wrap">
        <button
          class="tb-btn plus"
          type="button"
          :aria-label="copy('popup.add')"
          :title="copy('popup.add')"
          :aria-expanded="store.plusMenuOpen"
          @click.stop="store.togglePlusMenu()"
        >
          <svg viewBox="0 0 16 16" width="14" height="14" aria-hidden="true">
            <path
              d="M8 3v10M3 8h10"
              fill="none"
              stroke="currentColor"
              stroke-width="1.6"
              stroke-linecap="round"
            />
          </svg>
        </button>
        <div
          v-if="store.plusMenuOpen"
          class="plus-menu"
          role="menu"
          @click.stop
        >
          <button type="button" role="menuitem" @click="pick('files')">
            {{ copy("popup.action.add_files") }}
          </button>
          <button type="button" role="menuitem" @click="pick('folders')">
            {{ copy("popup.action.add_folders") }}
          </button>
          <!-- v1.1 (M5): 「添加应用…」 entry goes here -->
        </div>
      </div>

      <button
        class="tb-btn"
        type="button"
        :aria-label="maxLabel"
        :title="maxLabel"
        @click.stop="store.toggleMaximize()"
      >
        <svg
          v-if="!store.maximized"
          viewBox="0 0 16 16"
          width="14"
          height="14"
          aria-hidden="true"
        >
          <rect
            x="2.5"
            y="2.5"
            width="11"
            height="11"
            rx="1.2"
            fill="none"
            stroke="currentColor"
            stroke-width="1.4"
          />
        </svg>
        <svg v-else viewBox="0 0 16 16" width="14" height="14" aria-hidden="true">
          <rect
            x="2"
            y="5"
            width="9"
            height="9"
            rx="1.2"
            fill="none"
            stroke="currentColor"
            stroke-width="1.3"
          />
          <path
            d="M5 5V3.2A1.2 1.2 0 0 1 6.2 2h6.6A1.2 1.2 0 0 1 14 3.2v6.6A1.2 1.2 0 0 1 12.8 11H11"
            fill="none"
            stroke="currentColor"
            stroke-width="1.3"
          />
        </svg>
      </button>

      <button
        class="tb-btn close"
        type="button"
        :aria-label="copy('popup.close')"
        :title="copy('popup.close')"
        @click.stop="store.closePopup()"
      >
        <svg viewBox="0 0 16 16" width="14" height="14" aria-hidden="true">
          <path
            d="M3.5 3.5l9 9m0-9l-9 9"
            fill="none"
            stroke="currentColor"
            stroke-width="1.5"
            stroke-linecap="round"
          />
        </svg>
      </button>
    </div>
  </header>
</template>

<style scoped>
.titlebar {
  height: var(--ef-titlebar-height);
  min-height: var(--ef-titlebar-height);
  display: flex;
  align-items: center;
  padding-left: var(--ef-space-3);
  border-bottom: 1px solid var(--ef-border);
  box-sizing: border-box;
  user-select: none;
}
.title {
  font-size: 14px;
  font-weight: 600;
  max-width: 45%;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
  flex-shrink: 1;
}
.drag-region {
  flex: 1 1 16px;
  min-width: 16px;
  height: 100%;
}
.actions {
  display: flex;
  align-items: center;
  height: 100%;
  flex-shrink: 0;
}
.plus-wrap {
  position: relative;
  display: flex;
  align-items: center;
  justify-content: center;
  width: 32px;
  height: 100%;
}
.tb-btn {
  width: 36px;
  height: 32px;
  border: none;
  background: transparent;
  color: var(--ef-text);
  display: inline-flex;
  align-items: center;
  justify-content: center;
  border-radius: 6px;
  cursor: pointer;
  flex-shrink: 0;
}
.tb-btn.plus {
  width: 28px;
  height: 28px;
}
.tb-btn:hover {
  background: var(--ef-surface-hover);
}
.tb-btn:focus-visible {
  outline: 2px solid var(--ef-accent);
  outline-offset: -2px;
}
.tb-btn.close:hover {
  background: var(--ef-danger);
  color: #fff;
}
.plus-menu {
  position: absolute;
  top: calc(100% - 2px);
  right: 0;
  min-width: 148px;
  padding: 4px;
  background: var(--ef-panel, var(--ef-bg));
  border: 1px solid var(--ef-border);
  border-radius: 8px;
  box-shadow: var(--ef-panel-shadow, 0 6px 20px rgba(0, 0, 0, 0.28));
  z-index: 30;
  display: flex;
  flex-direction: column;
  text-shadow: none;
}
.plus-menu button {
  border: none;
  background: transparent;
  color: var(--ef-text);
  text-align: left;
  padding: 7px 10px;
  border-radius: 6px;
  font-size: 13px;
  cursor: pointer;
  white-space: nowrap;
}
.plus-menu button:hover,
.plus-menu button:focus-visible {
  background: var(--ef-surface-hover);
  outline: none;
}
</style>
