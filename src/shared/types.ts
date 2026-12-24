// Shared frontend/backend contract types. Mirrors docs/02-architecture-and-contracts.md §5/§7 (v0.2).
// Rust counterparts: src-tauri/src/core/model.rs, src-tauri/src/core/errors.rs.

export type ItemKind = "link" | "file" | "folder" | "shellApp";

export type ItemOrigin =
  | "desktop-drop"
  | "popup-drop"
  | "file-dialog"
  | "folder-dialog"
  | "app-picker";

export type ItemStatus = "ok" | "missing" | "unknown";

export interface PopupSize {
  width: number;
  height: number;
}

export type UiTheme = "system" | "light" | "dark" | "depth" | "transparent";

export type PopupCorners = "rounded" | "square";

export interface AppSettings {
  autostart: boolean;
  tilesVisible: boolean;
  firstRunDone: boolean;
  onboardingDone: boolean;
  theme: UiTheme;
  popupCorners: PopupCorners;
  gridIconSize: number;
  customFolderIcon: boolean;
}

/** Partial update payload for `update_settings`; omitted fields stay unchanged. */
export interface SettingsPatch {
  autostart?: boolean;
  theme?: UiTheme;
  popupCorners?: PopupCorners;
  gridIconSize?: number;
  customFolderIcon?: boolean;
}

/** config.json v2: application settings only (folder metadata lives in .easyfolder\meta.json). */
export interface AppConfig {
  version: 2;
  settings: AppSettings;
}

export interface DesktopFallback {
  monitorId?: string;
  col: number;
  row: number;
}

export interface FolderMeta {
  schemaVersion: 1;
  id: string;
  createdAt: string;
  updatedAt: string;
  popup: PopupSize;
  itemOrder?: string[];
  desktopFallback?: DesktopFallback;
}

export interface MonitorWorkArea {
  monitorId: string;
  x: number;
  y: number;
  width: number;
  height: number;
  scale: number;
}

export interface Rect {
  monitorId: string;
  x: number;
  y: number;
  width: number;
  height: number;
}

export interface AppError {
  code: string;
  message: string;
  detail?: string;
}

export interface ItemView {
  /** File name inside the EasyFolder folder (basename, unique, case-insensitive). */
  id: string;
  kind: ItemKind;
  displayName: string;
  fileName: string;
  targetPath?: string;
  iconUrl: string;
  status: ItemStatus;
}

export interface FolderDetail {
  id: string;
  name: string;
  items: ItemView[];
  popup: PopupSize;
  updatedAt: string;
}

export type AddRejectCode =
  | "UNSUPPORTED_ITEM"
  | "NOT_FOUND"
  | "ACCESS_DENIED"
  | "SHORTCUT_COPY_FAILED"
  | "NESTED_FOLDER"
  | "INVALID_PATH"
  | "INTERNAL";

export interface AddRejection {
  path: string;
  code: AddRejectCode;
  message: string;
}

export interface AddResult {
  folderId: string;
  added: ItemView[];
  skippedDuplicates: string[];
  rejected: AddRejection[];
}

export interface PickerApp {
  appId: string;
  name: string;
  iconUrl: string;
  alreadyAdded: boolean;
}

export interface ToastPayload {
  toastId: string;
  layout: "single" | "onboarding";
  message?: string;
  title?: string;
  lines?: string[];
  tone: "info" | "error";
  durationMs: number;
}

// ---- IPC request/response shapes ----

export interface RenameFolderResult {
  folderId: string;
  name: string;
}

export interface DesktopExportResult {
  desktopName: string;
  desktopPath: string;
}

export interface RemoveItemsResult {
  removedIds: string[];
}

export interface OkResult {
  ok: true;
}

export interface ToggleMaximizeResult {
  maximized: boolean;
}

export interface LaunchItemResult {
  launched: true;
}

export interface PickAndAddCancelled {
  cancelled: true;
}

export type PickAndAddResult = AddResult | PickAndAddCancelled;

export interface PickerAppsResult {
  apps: PickerApp[];
}

// ---- Event payloads ----

export interface PopupOpenPayload {
  folderId: string;
}

export interface PopupStatePayload {
  maximized: boolean;
}

export type FolderUpdatedReason =
  | "add"
  | "remove"
  | "reorder"
  | "rename"
  | "icon"
  | "validity"
  | "delete"
  | "external";

export interface FolderUpdatedPayload {
  folderId: string;
  reason: FolderUpdatedReason;
  updatedItemIds?: string[];
}

export interface RenameOpenPayload {
  folderId: string;
  currentName: string;
}

export interface ToastClosePayload {
  toastId: string;
}

export interface AppPickerOpenPayload {
  folderId: string;
}
