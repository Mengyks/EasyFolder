// Global appearance sync: every EasyFolder window loads the persisted settings
// and reacts to `settings:changed` live. Mirrors docs/02 §5.2 / §7.3.

import { IPC, onSettingsChanged } from "./ipc";
import type { AppSettings, UiTheme } from "./types";

export const MIN_GRID_ICON_SIZE = 32;
export const MAX_GRID_ICON_SIZE = 72;

export const DEFAULT_SETTINGS: AppSettings = {
  autostart: false,
  tilesVisible: true,
  firstRunDone: false,
  onboardingDone: false,
  theme: "system",
  popupCorners: "rounded",
  gridIconSize: 48,
  customFolderIcon: true,
};

export const DEFAULT_APPEARANCE: Pick<
  AppSettings,
  "theme" | "popupCorners" | "gridIconSize"
> = {
  theme: "system",
  popupCorners: "rounded",
  gridIconSize: 48,
};

export type ResolvedTheme = "light" | "dark" | "depth" | "transparent";

export function clampGridIconSize(size: number): number {
  if (!Number.isFinite(size)) return DEFAULT_SETTINGS.gridIconSize;
  return Math.min(MAX_GRID_ICON_SIZE, Math.max(MIN_GRID_ICON_SIZE, Math.round(size)));
}

export function resolveTheme(theme: UiTheme, prefersDark: boolean): ResolvedTheme {
  if (theme === "system") return prefersDark ? "dark" : "light";
  return theme;
}

function systemPrefersDark(): boolean {
  try {
    return window.matchMedia("(prefers-color-scheme: dark)").matches;
  } catch {
    return false;
  }
}

/** Applies theme variables, window corner radius and grid icon size to <html>. */
export function applyAppearance(
  settings: Pick<AppSettings, "theme" | "popupCorners" | "gridIconSize">,
  prefersDark: boolean = systemPrefersDark(),
): void {
  const root = document.documentElement;
  const resolved = resolveTheme(settings.theme, prefersDark);
  root.dataset.theme = resolved;
  root.dataset.themeSetting = settings.theme;
  root.style.colorScheme = resolved === "light" ? "light" : "dark";
  root.style.setProperty(
    "--ef-radius-window",
    settings.popupCorners === "square" ? "0px" : "12px",
  );
  root.style.setProperty("--ef-grid-icon", `${clampGridIconSize(settings.gridIconSize)}px`);
}

let current: AppSettings = DEFAULT_SETTINGS;
let syncStarted = false;

/** Fetches settings once and subscribes to global `settings:changed` events. */
export async function initSettingsSync(): Promise<void> {
  applyAppearance(current);
  if (syncStarted) return;
  syncStarted = true;

  try {
    const query = window.matchMedia("(prefers-color-scheme: dark)");
    const onChange = () => {
      if (current.theme === "system") applyAppearance(current);
    };
    if (typeof query.addEventListener === "function") {
      query.addEventListener("change", onChange);
    }
  } catch {
    /* matchMedia unavailable */
  }

  try {
    current = await IPC.getSettings();
    applyAppearance(current);
  } catch {
    /* plain browser / dev harness: keep defaults */
  }

  try {
    await onSettingsChanged((next) => {
      current = next;
      applyAppearance(current);
    });
  } catch {
    /* not running inside Tauri */
  }
}
