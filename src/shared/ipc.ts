// Typed IPC wrappers — mirrors docs/02-architecture-and-contracts.md §7 (v0.2).
// Page code must call these wrappers instead of raw command strings.

import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type {
  AddResult,
  AppError,
  AppPickerOpenPayload,
  AppSettings,
  DesktopExportResult,
  FolderDetail,
  FolderUpdatedPayload,
  LaunchItemResult,
  OkResult,
  PickAndAddResult,
  PickerAppsResult,
  PopupOpenPayload,
  PopupStatePayload,
  RemoveItemsResult,
  RenameFolderResult,
  RenameOpenPayload,
  SettingsPatch,
  ToastClosePayload,
  ToastPayload,
  ToggleMaximizeResult,
} from "./types";

/** Command names — exact list from contract §7.2. */
export const COMMANDS = {
  folderDetail: "folder_detail",
  renameFolder: "rename_folder",
  removeItems: "remove_items",
  reorderItems: "reorder_items",
  addPaths: "add_paths",
  pickAndAdd: "pick_and_add",
  launchItem: "launch_item",
  moveItemToDesktop: "move_item_to_desktop",
  copyItemShortcutToDesktop: "copy_item_shortcut_to_desktop",
  openItemLocation: "open_item_location",
  closePopup: "close_popup",
  togglePopupMaximize: "toggle_popup_maximize",
  popupExternalDrag: "popup_external_drag",
  getSettings: "get_settings",
  updateSettings: "update_settings",
  openSettings: "open_settings",
  closeSettings: "close_settings",
  openAppPicker: "open_app_picker",
  listPickerApps: "list_picker_apps",
  addPickerApps: "add_picker_apps",
  closeAppPicker: "close_app_picker",
} as const;

/** Event names — exact list from contract §7.3. */
export const EVENTS = {
  popupOpen: "popup:open",
  popupState: "popup:state",
  folderUpdated: "folder:updated",
  renameOpen: "rename:open",
  toastOpen: "toast:open",
  toastClose: "toast:close",
  appPickerOpen: "app-picker:open",
  settingsChanged: "settings:changed",
} as const;

export type AddPathsOrigin = "popup-drop" | "file-dialog" | "folder-dialog";

export const IPC = {
  folderDetail: (folderId: string) =>
    invoke<FolderDetail>(COMMANDS.folderDetail, { folderId }),

  renameFolder: (folderId: string, name: string) =>
    invoke<RenameFolderResult>(COMMANDS.renameFolder, { folderId, name }),

  removeItems: (folderId: string, itemIds: string[]) =>
    invoke<RemoveItemsResult>(COMMANDS.removeItems, { folderId, itemIds }),

  reorderItems: (folderId: string, orderedIds: string[]) =>
    invoke<OkResult>(COMMANDS.reorderItems, { folderId, orderedIds }),

  addPaths: (folderId: string, paths: string[], origin: AddPathsOrigin) =>
    invoke<AddResult>(COMMANDS.addPaths, { folderId, paths, origin }),

  pickAndAdd: (folderId: string, mode: "files" | "folders") =>
    invoke<PickAndAddResult>(COMMANDS.pickAndAdd, { folderId, mode }),

  launchItem: (folderId: string, itemId: string) =>
    invoke<LaunchItemResult>(COMMANDS.launchItem, { folderId, itemId }),

  moveItemToDesktop: (folderId: string, itemId: string) =>
    invoke<DesktopExportResult>(COMMANDS.moveItemToDesktop, { folderId, itemId }),

  copyItemShortcutToDesktop: (folderId: string, itemId: string) =>
    invoke<DesktopExportResult>(COMMANDS.copyItemShortcutToDesktop, { folderId, itemId }),

  openItemLocation: (folderId: string, itemId: string) =>
    invoke<OkResult>(COMMANDS.openItemLocation, { folderId, itemId }),

  closePopup: () => invoke<OkResult>(COMMANDS.closePopup),

  togglePopupMaximize: () =>
    invoke<ToggleMaximizeResult>(COMMANDS.togglePopupMaximize),

  popupExternalDrag: (active: boolean) =>
    invoke<OkResult>(COMMANDS.popupExternalDrag, { active }),

  getSettings: () => invoke<AppSettings>(COMMANDS.getSettings),

  updateSettings: (patch: SettingsPatch) =>
    invoke<AppSettings>(COMMANDS.updateSettings, { patch }),

  openSettings: () => invoke<OkResult>(COMMANDS.openSettings),

  closeSettings: () => invoke<OkResult>(COMMANDS.closeSettings),

  // v1.1 commands (registered, return INTERNAL until M5)
  openAppPicker: (folderId: string) =>
    invoke<OkResult>(COMMANDS.openAppPicker, { folderId }),

  listPickerApps: (folderId: string, query?: string) =>
    invoke<PickerAppsResult>(COMMANDS.listPickerApps, { folderId, query }),

  addPickerApps: (folderId: string, appIds: string[]) =>
    invoke<AddResult>(COMMANDS.addPickerApps, { folderId, appIds }),

  closeAppPicker: () => invoke<OkResult>(COMMANDS.closeAppPicker),
};

// ---- Event listeners (hidden windows keep listening) ----

export function onPopupOpen(cb: (payload: PopupOpenPayload) => void): Promise<UnlistenFn> {
  return listen<PopupOpenPayload>(EVENTS.popupOpen, (e) => cb(e.payload));
}

export function onPopupState(cb: (payload: PopupStatePayload) => void): Promise<UnlistenFn> {
  return listen<PopupStatePayload>(EVENTS.popupState, (e) => cb(e.payload));
}

export function onFolderUpdated(cb: (payload: FolderUpdatedPayload) => void): Promise<UnlistenFn> {
  return listen<FolderUpdatedPayload>(EVENTS.folderUpdated, (e) => cb(e.payload));
}

export function onRenameOpen(cb: (payload: RenameOpenPayload) => void): Promise<UnlistenFn> {
  return listen<RenameOpenPayload>(EVENTS.renameOpen, (e) => cb(e.payload));
}

export function onToastOpen(cb: (payload: ToastPayload) => void): Promise<UnlistenFn> {
  return listen<ToastPayload>(EVENTS.toastOpen, (e) => cb(e.payload));
}

export function onToastClose(cb: (payload: ToastClosePayload) => void): Promise<UnlistenFn> {
  return listen<ToastClosePayload>(EVENTS.toastClose, (e) => cb(e.payload));
}

export function onAppPickerOpen(cb: (payload: AppPickerOpenPayload) => void): Promise<UnlistenFn> {
  return listen<AppPickerOpenPayload>(EVENTS.appPickerOpen, (e) => cb(e.payload));
}

export function onSettingsChanged(cb: (settings: AppSettings) => void): Promise<UnlistenFn> {
  return listen<AppSettings>(EVENTS.settingsChanged, (e) => cb(e.payload));
}

/** Type guard for backend AppError payloads rejected from invoke(). */
export function isAppError(value: unknown): value is AppError {
  if (typeof value !== "object" || value === null) return false;
  const v = value as Record<string, unknown>;
  return typeof v.code === "string" && typeof v.message === "string";
}

export function errorMessage(value: unknown): string {
  if (isAppError(value)) return value.message;
  if (value instanceof Error) return value.message;
  return String(value);
}
