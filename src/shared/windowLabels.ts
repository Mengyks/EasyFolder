// Tauri window labels — must match src-tauri/src/windows/mod.rs `labels`.
export const WINDOW_LABELS = {
  popup: "popup",
  rename: "rename",
  toast: "toast",
  appPicker: "app-picker",
  settings: "settings",
} as const;

export type WindowLabel = (typeof WINDOW_LABELS)[keyof typeof WINDOW_LABELS];

export const ALL_WINDOW_LABELS: readonly WindowLabel[] = [
  WINDOW_LABELS.popup,
  WINDOW_LABELS.rename,
  WINDOW_LABELS.toast,
  WINDOW_LABELS.appPicker,
  WINDOW_LABELS.settings,
];

export function isWindowLabel(value: unknown): value is WindowLabel {
  return typeof value === "string" && (ALL_WINDOW_LABELS as readonly string[]).includes(value);
}
