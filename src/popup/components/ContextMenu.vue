<script setup lang="ts">
import { computed, nextTick, onMounted, ref, watch } from "vue";
import { copy } from "@/shared/copy";
import { useFolderStore } from "../stores/folder";

const store = useFolderStore();
const menuRef = ref<HTMLElement | null>(null);
const left = ref(0);
const top = ref(0);
const item = computed(() => store.contextItem);

function menuButtons(): HTMLButtonElement[] {
  return Array.from(
    menuRef.value?.querySelectorAll<HTMLButtonElement>("button:not(:disabled)") ?? [],
  );
}

function positionMenu() {
  const menu = store.contextMenu;
  if (!menu) return;
  void nextTick(() => {
    const el = menuRef.value;
    const w = el?.offsetWidth ?? 180;
    const h = el?.offsetHeight ?? 200;
    left.value = Math.max(4, Math.min(menu.x, window.innerWidth - w - 4));
    top.value = Math.max(4, Math.min(menu.y, window.innerHeight - h - 4));
    menuButtons()[0]?.focus();
  });
}

watch(() => store.contextMenu, positionMenu, { deep: true });
onMounted(positionMenu);

function close() {
  store.contextMenu = null;
}

function openItem() {
  const id = item.value?.id;
  close();
  if (id) void store.launchItem(id);
}

function openLocation() {
  const id = item.value?.id;
  close();
  if (id) void store.openItemLocation(id);
}

function removeItem() {
  const id = item.value?.id;
  close();
  if (id) void store.removeItems([id]);
}

function copyShortcut() {
  const id = item.value?.id;
  close();
  if (id) void store.copyShortcutToDesktop(id);
}

function moveToDesktop() {
  const id = item.value?.id;
  close();
  if (id) void store.moveItemToDesktop(id);
}

function pick(mode: "files" | "folders") {
  void store.pickAndAdd(mode);
}

function onKeyDown(e: KeyboardEvent) {
  const buttons = menuButtons();
  if (e.key === "Escape") {
    e.preventDefault();
    e.stopPropagation();
    close();
    return;
  }
  if (e.key === "Tab") {
    e.preventDefault();
    close();
    return;
  }
  if (!buttons.length) return;
  const idx = buttons.indexOf(document.activeElement as HTMLButtonElement);
  if (e.key === "ArrowDown") {
    e.preventDefault();
    buttons[(idx + 1) % buttons.length]?.focus();
  } else if (e.key === "ArrowUp") {
    e.preventDefault();
    buttons[(idx - 1 + buttons.length) % buttons.length]?.focus();
  } else if (e.key === "Home") {
    e.preventDefault();
    buttons[0]?.focus();
  } else if (e.key === "End") {
    e.preventDefault();
    buttons[buttons.length - 1]?.focus();
  }
}
</script>

<template>
  <div
    v-if="store.contextMenu"
    ref="menuRef"
    class="context-menu"
    role="menu"
    :style="{ left: `${left}px`, top: `${top}px` }"
    @keydown="onKeyDown"
    @click.stop
    @contextmenu.prevent
  >
    <template v-if="store.contextMenu.kind === 'item' && item">
      <button type="button" role="menuitem" @click="openItem">
        {{ copy("popup.menu.open") }}
      </button>
      <button
        type="button"
        role="menuitem"
        :disabled="item.kind === 'shellApp'"
        @click="openLocation"
      >
        {{ copy("popup.menu.open_location") }}
      </button>
      <div class="menu-sep" role="separator"></div>
      <button type="button" role="menuitem" @click="copyShortcut">
        {{ copy("popup.menu.copy_shortcut") }}
      </button>
      <button type="button" role="menuitem" @click="moveToDesktop">
        {{ copy("popup.menu.move_to_desktop") }}
      </button>
      <div class="menu-sep" role="separator"></div>
      <button type="button" role="menuitem" class="danger" @click="removeItem">
        {{ copy("popup.menu.remove") }}
      </button>
    </template>
    <template v-else>
      <button type="button" role="menuitem" @click="pick('files')">
        {{ copy("popup.action.add_files") }}
      </button>
      <button type="button" role="menuitem" @click="pick('folders')">
        {{ copy("popup.action.add_folders") }}
      </button>
      <!-- v1.1 (M5): 「添加应用…」 item goes here -->
    </template>
  </div>
</template>

<style scoped>
.context-menu {
  position: fixed;
  z-index: 50;
  min-width: 156px;
  padding: 4px;
  background: var(--ef-panel, var(--ef-bg));
  border: 1px solid var(--ef-border);
  border-radius: 8px;
  box-shadow: var(--ef-panel-shadow, 0 8px 28px rgba(0, 0, 0, 0.32));
  display: flex;
  flex-direction: column;
  text-shadow: none;
}
.context-menu button {
  border: none;
  background: transparent;
  color: var(--ef-text);
  text-align: left;
  font-size: 13px;
  padding: 7px 10px;
  border-radius: 6px;
  cursor: pointer;
  white-space: nowrap;
}
.context-menu button:hover:not(:disabled),
.context-menu button:focus-visible {
  background: var(--ef-surface-hover);
  outline: none;
}
.context-menu button:disabled {
  opacity: 0.45;
  cursor: default;
}
.context-menu button.danger {
  color: var(--ef-danger);
}
.menu-sep {
  height: 1px;
  margin: 4px 6px;
  background: var(--ef-border);
}
</style>
