<script setup lang="ts">
import { onBeforeUnmount, onMounted } from "vue";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { IPC, onFolderUpdated, onPopupOpen, onPopupState } from "@/shared/ipc";
import { useFolderStore } from "./stores/folder";
import TitleBar from "./components/TitleBar.vue";
import FolderGrid from "./components/FolderGrid.vue";
import ContextMenu from "./components/ContextMenu.vue";
import DropOverlay from "./components/DropOverlay.vue";
import InlineToast from "./components/InlineToast.vue";

type ResizeDir =
  | "East"
  | "North"
  | "South"
  | "West"
  | "NorthEast"
  | "NorthWest"
  | "SouthEast"
  | "SouthWest";

const RESIZE_HANDLES: Array<{ dir: ResizeDir; cls: string }> = [
  { dir: "North", cls: "n" },
  { dir: "South", cls: "s" },
  { dir: "East", cls: "e" },
  { dir: "West", cls: "w" },
  { dir: "NorthEast", cls: "ne" },
  { dir: "NorthWest", cls: "nw" },
  { dir: "SouthEast", cls: "se" },
  { dir: "SouthWest", cls: "sw" },
];

const store = useFolderStore();
const unlisteners: Array<() => void> = [];
let dragActive = false;

async function startResize(dir: ResizeDir) {
  if (store.maximized) return;
  try {
    await getCurrentWindow().startResizeDragging(dir);
  } catch (err) {
    console.warn("startResizeDragging failed", err);
  }
}

function onGlobalPointerDown(e: PointerEvent) {
  const target = e.target as Element | null;
  if (store.contextMenu && !target?.closest(".context-menu")) {
    store.contextMenu = null;
  }
  if (store.plusMenuOpen && !target?.closest(".plus-wrap")) {
    store.plusMenuOpen = false;
  }
}

function onWindowKeyDown(e: KeyboardEvent) {
  if (e.key !== "Escape") return;
  if (store.contextMenu || store.plusMenuOpen) {
    e.preventDefault();
    e.stopPropagation();
    store.closeMenus();
    return;
  }
  e.preventDefault();
  store.closePopup();
}

async function setupEvents() {
  unlisteners.push(
    await onPopupOpen((payload) => {
      void store.openFolder(payload.folderId);
    }),
  );
  unlisteners.push(
    await onPopupState((payload) => {
      store.maximized = payload.maximized;
    }),
  );
  unlisteners.push(
    await onFolderUpdated((payload) => {
      if (payload.folderId === store.folderId) {
        store.scheduleReload();
      }
    }),
  );

  const win = getCurrentWindow();
  try {
    const unlisten = await win.onDragDropEvent(async (event) => {
      const payload = event.payload;
      if (payload.type === "enter") {
        if (!dragActive) {
          dragActive = true;
          IPC.popupExternalDrag(true).catch(() => {});
        }
        store.dropOverlay = true;
      } else if (payload.type === "over") {
        store.dropOverlay = true;
      } else if (payload.type === "leave") {
        store.dropOverlay = false;
        if (dragActive) {
          dragActive = false;
          IPC.popupExternalDrag(false).catch(() => {});
        }
      } else if (payload.type === "drop") {
        store.dropOverlay = false;
        const paths = payload.paths ?? [];
        try {
          if (paths.length > 0) {
            await store.addPaths(paths, "popup-drop");
          }
        } finally {
          dragActive = false;
          await IPC.popupExternalDrag(false).catch(() => {});
        }
      }
    });
    unlisteners.push(unlisten);
  } catch (err) {
    console.warn("onDragDropEvent registration failed", err);
  }
}

onMounted(() => {
  window.addEventListener("keydown", onWindowKeyDown, true);
  window.addEventListener("pointerdown", onGlobalPointerDown, true);
  void setupEvents();
});

onBeforeUnmount(() => {
  window.removeEventListener("keydown", onWindowKeyDown, true);
  window.removeEventListener("pointerdown", onGlobalPointerDown, true);
  for (const unlisten of unlisteners) {
    try {
      unlisten();
    } catch {
      /* ignore */
    }
  }
  store.clearToast();
});
</script>

<template>
  <div class="ef-window-surface popup-root" :class="{ maximized: store.maximized }">
    <TitleBar />
    <main class="popup-content">
      <FolderGrid />
    </main>
    <DropOverlay />
    <InlineToast />
    <ContextMenu />
    <div v-if="!store.maximized" class="resize-handles" aria-hidden="true">
      <div
        v-for="h in RESIZE_HANDLES"
        :key="h.dir"
        :class="['rh', h.cls]"
        @pointerdown.stop.prevent="startResize(h.dir)"
      ></div>
    </div>
  </div>
</template>

<style scoped>
.popup-root {
  position: relative;
  display: flex;
  flex-direction: column;
  width: 100%;
  height: 100%;
  min-width: 320px;
  min-height: 260px;
}
.popup-root.maximized {
  border-radius: 0;
  border-color: transparent;
}
.popup-content {
  flex: 1;
  min-height: 0;
  display: flex;
  flex-direction: column;
  overflow: hidden;
}
.resize-handles {
  position: absolute;
  inset: 0;
  z-index: 45;
  pointer-events: none;
}
.rh {
  position: absolute;
  pointer-events: auto;
}
.rh.n {
  top: 0;
  left: 8px;
  right: 8px;
  height: 3px;
  cursor: ns-resize;
}
.rh.s {
  bottom: 0;
  left: 8px;
  right: 8px;
  height: 3px;
  cursor: ns-resize;
}
.rh.e {
  right: 0;
  top: 8px;
  bottom: 8px;
  width: 3px;
  cursor: ew-resize;
}
.rh.w {
  left: 0;
  top: 8px;
  bottom: 8px;
  width: 3px;
  cursor: ew-resize;
}
.rh.ne {
  top: 0;
  right: 0;
  width: 8px;
  height: 8px;
  cursor: nesw-resize;
}
.rh.nw {
  top: 0;
  left: 0;
  width: 8px;
  height: 8px;
  cursor: nwse-resize;
}
.rh.se {
  bottom: 0;
  right: 0;
  width: 8px;
  height: 8px;
  cursor: nwse-resize;
}
.rh.sw {
  bottom: 0;
  left: 0;
  width: 8px;
  height: 8px;
  cursor: nesw-resize;
}
</style>
