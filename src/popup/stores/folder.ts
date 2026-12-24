// M3 popup content store (docs/06 §3.4–3.9, v0.2 real-folder model).
// State ownership belongs to Rust core; this store mirrors a snapshot and
// reloads it after every committed change. No app-level undo.

import { defineStore } from "pinia";
import { copy, type CopyKey } from "@/shared/copy";
import { IPC, isAppError } from "@/shared/ipc";
import type { AddResult, FolderDetail, ItemView } from "@/shared/types";

export interface InlineToastData {
  id: number;
  message: string;
  tone: "info" | "error";
  durationMs: number;
}

export interface ContextMenuData {
  kind: "item" | "blank";
  x: number;
  y: number;
  itemId?: string;
}

interface ToastOptions {
  tone?: "info" | "error";
  durationMs?: number;
}

let reloadTimer: ReturnType<typeof setTimeout> | null = null;

function errorText(e: unknown): string {
  if (isAppError(e)) return e.message || e.code;
  if (e instanceof Error) return e.message;
  return String(e);
}

function errorCode(e: unknown): string | null {
  if (isAppError(e)) return e.code;
  if (e && typeof e === "object" && "code" in e) {
    const code = (e as { code?: unknown }).code;
    if (typeof code === "string") return code;
  }
  return null;
}

export const useFolderStore = defineStore("popupFolder", {
  state: () => ({
    folderId: "",
    name: "",
    items: [] as ItemView[],
    popupWidth: 400,
    popupHeight: 340,
    updatedAt: "",
    loading: false,
    selectedId: null as string | null,
    maximized: false,
    launchingId: null as string | null,
    launchingAt: 0,
    inlineToast: null as InlineToastData | null,
    toastSeq: 0,
    contextMenu: null as ContextMenuData | null,
    plusMenuOpen: false,
    dropOverlay: false,
    draggingItemId: null as string | null,
    dragTargetIndex: null as number | null,
    dragGhost: null as { x: number; y: number; name: string; iconUrl: string } | null,
  }),

  getters: {
    selectedItem(state): ItemView | undefined {
      return state.items.find((i) => i.id === state.selectedId);
    },
    contextItem(state): ItemView | undefined {
      if (!state.contextMenu || state.contextMenu.kind !== "item") return undefined;
      return state.items.find((i) => i.id === state.contextMenu?.itemId);
    },
  },

  actions: {
    // ---------- open / reload ----------

    resetForFolder(folderId: string) {
      if (reloadTimer) {
        clearTimeout(reloadTimer);
        reloadTimer = null;
      }
      this.folderId = folderId;
      this.name = "";
      this.items = [];
      this.updatedAt = "";
      this.selectedId = null;
      this.maximized = false;
      this.launchingId = null;
      this.launchingAt = 0;
      this.inlineToast = null;
      this.contextMenu = null;
      this.plusMenuOpen = false;
      this.dropOverlay = false;
      this.draggingItemId = null;
      this.dragTargetIndex = null;
      this.dragGhost = null;
    },

    async openFolder(folderId: string) {
      this.resetForFolder(folderId);
      await this.reloadFolder();
    },

    applyDetail(detail: FolderDetail) {
      this.name = detail.name;
      this.items = detail.items;
      this.popupWidth = detail.popup.width;
      this.popupHeight = detail.popup.height;
      this.updatedAt = detail.updatedAt;
      if (this.selectedId && !this.items.some((i) => i.id === this.selectedId)) {
        this.selectedId = null;
      }
      if (this.draggingItemId && !this.items.some((i) => i.id === this.draggingItemId)) {
        this.draggingItemId = null;
        this.dragTargetIndex = null;
        this.dragGhost = null;
      }
    },

    async reloadFolder() {
      const folderId = this.folderId;
      if (!folderId) return;
      this.loading = true;
      try {
        const detail = await IPC.folderDetail(folderId);
        if (this.folderId === folderId) {
          this.applyDetail(detail);
        }
      } catch (e) {
        if (errorCode(e) === "NOT_FOUND") {
          IPC.closePopup().catch(() => {});
        } else {
          console.warn("folder_detail failed", e);
        }
      } finally {
        this.loading = false;
      }
    },

    scheduleReload() {
      if (reloadTimer) clearTimeout(reloadTimer);
      reloadTimer = setTimeout(() => {
        reloadTimer = null;
        void this.reloadFolder();
      }, 50);
    },

    // ---------- selection / launch / remove ----------

    select(itemId: string | null) {
      this.selectedId = itemId;
    },

    async launchItem(itemId: string) {
      const now = Date.now();
      if (this.launchingId === itemId && now - this.launchingAt < 600) return;
      if (this.launchingId && now - this.launchingAt < 600) return;
      this.launchingId = itemId;
      this.launchingAt = now;
      try {
        await IPC.launchItem(this.folderId, itemId);
        // Backend closes the popup on success.
      } catch (e) {
        const code = errorCode(e);
        if (code === "LAUNCH_CANCELLED") {
          this.showToast(copy("popup.toast.launch_cancelled"), { tone: "info" });
        } else if (code === "TARGET_MISSING") {
          this.showToast(copy("item.missing"), { tone: "error" });
          void this.reloadFolder();
        } else if (code === "LAUNCH_FAILED") {
          const reason = isAppError(e) ? e.message : errorText(e);
          this.showToast(copy("popup.toast.launch_failed", { reason }), {
            tone: "error",
          });
        } else if (code === "NOT_FOUND") {
          void this.reloadFolder();
        } else {
          this.showToast(errorText(e), { tone: "error" });
        }
      } finally {
        if (this.launchingId === itemId) {
          this.launchingId = null;
        }
      }
    },

    async openItemLocation(itemId: string) {
      try {
        await IPC.openItemLocation(this.folderId, itemId);
      } catch (e) {
        const code = errorCode(e);
        if (code === "TARGET_MISSING" || code === "UNSUPPORTED_ITEM") {
          this.showToast(copy("item.missing"), { tone: "error" });
        } else if (code === "ACCESS_DENIED") {
          this.showToast(copy("toast.access_denied"), { tone: "error" });
        } else {
          this.showToast(errorText(e), { tone: "error" });
        }
      }
    },

    async removeItems(itemIds: string[]) {
      if (itemIds.length === 0) return;
      try {
        const result = await IPC.removeItems(this.folderId, itemIds);
        const count = result.removedIds.length;
        if (count === 0) return;
        if (this.selectedId && result.removedIds.includes(this.selectedId)) {
          this.selectedId = null;
        }
        await this.reloadFolder();
        this.showToast(copy("popup.toast.removed", { count }), {
          tone: "info",
        });
      } catch (e) {
        this.showToast(errorText(e), { tone: "error" });
      }
    },

    async reorderItems(orderedIds: string[]) {
      try {
        await IPC.reorderItems(this.folderId, orderedIds);
      } catch (e) {
        this.showToast(errorText(e), { tone: "error" });
        await this.reloadFolder();
      }
    },

    async moveItemToDesktop(itemId: string) {
      try {
        const result = await IPC.moveItemToDesktop(this.folderId, itemId);
        if (this.selectedId === itemId) {
          this.selectedId = null;
        }
        await this.reloadFolder();
        this.showToast(
          copy("popup.toast.moved_to_desktop", { name: result.desktopName || itemId }),
          { tone: "info", durationMs: 4500 },
        );
      } catch (e) {
        this.showToast(errorText(e), { tone: "error", durationMs: 4500 });
      }
    },

    async copyShortcutToDesktop(itemId: string) {
      try {
        const result = await IPC.copyItemShortcutToDesktop(this.folderId, itemId);
        this.showToast(
          copy("popup.toast.shortcut_copied", {
            name: result.desktopName || itemId,
          }),
          { tone: "info", durationMs: 4500 },
        );
      } catch (e) {
        this.showToast(errorText(e), { tone: "error", durationMs: 4500 });
      }
    },

    // ---------- adding (drag-drop / dialog / + menu) ----------

    async addPaths(paths: string[], origin: "popup-drop" | "file-dialog" | "folder-dialog") {
      try {
        const result = await IPC.addPaths(this.folderId, paths, origin);
        await this.handleAddResult(result);
      } catch (e) {
        this.showToast(errorText(e), { tone: "error" });
      }
    },

    async pickAndAdd(mode: "files" | "folders") {
      this.closeMenus();
      try {
        const result = await IPC.pickAndAdd(this.folderId, mode);
        if ("cancelled" in result && result.cancelled) return;
        if ("added" in result) {
          await this.handleAddResult(result);
        }
      } catch (e) {
        this.showToast(errorText(e), { tone: "error", durationMs: 4000 });
      }
    },

    async handleAddResult(result: AddResult) {
      if (result.added.length > 0) {
        await this.reloadFolder();
        this.showToast(copy("popup.toast.added", { count: result.added.length }), {
          tone: "info",
          durationMs: 5000,
        });
      } else if (result.rejected.length === 0 && result.skippedDuplicates.length > 0) {
        this.showToast(copy("toast.duplicate_only"), {
          tone: "info",
          durationMs: 4000,
        });
      } else if (result.rejected.length > 0) {
        const code = result.rejected[0].code;
        const key: CopyKey =
          code === "UNSUPPORTED_ITEM"
            ? "toast.unsupported_item"
            : code === "NESTED_FOLDER"
              ? "toast.nested_folder"
              : code === "SHORTCUT_COPY_FAILED"
                ? "toast.shortcut_add_failed"
                : "toast.access_denied";
        this.showToast(copy(key), { tone: "error", durationMs: 5000 });
      }
    },

    // ---------- inline toast (no undo) ----------

    showToast(message: string, opts: ToastOptions = {}) {
      this.inlineToast = {
        id: ++this.toastSeq,
        message,
        tone: opts.tone ?? "info",
        durationMs: opts.durationMs ?? 5000,
      };
    },

    clearToast(id?: number) {
      const current = this.inlineToast;
      if (!current) return;
      if (id !== undefined && current.id !== id) return;
      this.inlineToast = null;
    },

    // ---------- window / menus ----------

    async toggleMaximize() {
      try {
        const result = await IPC.togglePopupMaximize();
        this.maximized = result.maximized;
      } catch (e) {
        this.showToast(errorText(e), { tone: "error", durationMs: 3000 });
      }
    },

    closePopup() {
      this.closeMenus();
      IPC.closePopup().catch(() => {});
    },

    openContextMenu(kind: "item" | "blank", x: number, y: number, itemId?: string) {
      this.plusMenuOpen = false;
      this.contextMenu = { kind, x, y, itemId };
    },

    closeMenus() {
      this.contextMenu = null;
      this.plusMenuOpen = false;
    },

    togglePlusMenu() {
      this.contextMenu = null;
      this.plusMenuOpen = !this.plusMenuOpen;
    },
  },
});
