// M0 window entry convention: one Vite build, each Tauri window loads index.html,
// mountWindow() picks the root component from the Tauri window label (or ?window= in a browser).

import { createApp, type Component } from "vue";
import { createPinia } from "pinia";
import { initSettingsSync } from "./appearance";
import { isWindowLabel, type WindowLabel } from "./windowLabels";

function readTauriLabel(): string | null {
  try {
    const internals = (window as unknown as { __TAURI_INTERNALS__?: any }).__TAURI_INTERNALS__;
    const label = internals?.metadata?.currentWindow?.label;
    return typeof label === "string" ? label : null;
  } catch {
    return null;
  }
}

export function currentWindowLabel(): WindowLabel | null {
  const query = new URLSearchParams(window.location.search).get("window");
  if (isWindowLabel(query)) return query;
  const label = readTauriLabel();
  return isWindowLabel(label) ? label : null;
}

/**
 * Mounts the root component matching the current Tauri window label after the
 * global appearance settings have been applied (theme / corners / icon size).
 * - Tauri window labels: popup / rename / toast / app-picker / settings
 * - Plain browser (`pnpm dev` without ?window=): uses `fallback` (dev harness).
 */
export async function mountWindow(
  roots: Record<WindowLabel, Component>,
  fallback: Component,
): Promise<void> {
  const label = currentWindowLabel();
  const root = label ? roots[label] : fallback;
  try {
    await initSettingsSync();
  } catch {
    /* appearance sync must never block window mounting */
  }
  const app = createApp(root);
  app.use(createPinia());
  app.mount("#app");
}
