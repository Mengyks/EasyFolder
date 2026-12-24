<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref } from "vue";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { copy, type CopyKey } from "@/shared/copy";
import { IPC, errorMessage, onSettingsChanged } from "@/shared/ipc";
import {
  DEFAULT_APPEARANCE,
  DEFAULT_SETTINGS,
  MAX_GRID_ICON_SIZE,
  MIN_GRID_ICON_SIZE,
  applyAppearance,
  clampGridIconSize,
} from "@/shared/appearance";
import type {
  AppSettings,
  PopupCorners,
  SettingsPatch,
  UiTheme,
} from "@/shared/types";
import folderIconUrl from "@/assets/easyfolder-folder.png";

interface ThemeOption {
  value: UiTheme;
  labelKey: CopyKey;
  descKey: CopyKey;
}

const THEME_OPTIONS: ThemeOption[] = [
  { value: "system", labelKey: "settings.theme.system", descKey: "settings.theme.system.desc" },
  { value: "light", labelKey: "settings.theme.light", descKey: "settings.theme.light.desc" },
  { value: "dark", labelKey: "settings.theme.dark", descKey: "settings.theme.dark.desc" },
  { value: "depth", labelKey: "settings.theme.depth", descKey: "settings.theme.depth.desc" },
  {
    value: "transparent",
    labelKey: "settings.theme.transparent",
    descKey: "settings.theme.transparent.desc",
  },
];

const PREVIEW_NAMES = ["应用", "工具", "文档", "资料"];

const settings = ref<AppSettings>({ ...DEFAULT_SETTINGS });
const committed = ref<AppSettings>({ ...DEFAULT_SETTINGS });
const busy = ref<"" | "folderIcon" | "autostart" | "reset">("");
const status = ref<{ tone: "info" | "error"; text: string } | null>(null);
let statusTimer: ReturnType<typeof setTimeout> | null = null;
let unlistenSettings: (() => void) | null = null;

const sizeLabel = computed(() => {
  const size = settings.value.gridIconSize;
  const key: CopyKey =
    size <= 40
      ? "settings.icon_size.small"
      : size >= 64
        ? "settings.icon_size.large"
        : "settings.icon_size.medium";
  return copy(key);
});

const previewStyle = computed(() => ({
  width: `${settings.value.gridIconSize}px`,
  height: `${settings.value.gridIconSize}px`,
}));

function showStatus(tone: "info" | "error", text: string, duration = 1800): void {
  if (statusTimer) clearTimeout(statusTimer);
  status.value = { tone, text };
  statusTimer = setTimeout(() => {
    status.value = null;
    statusTimer = null;
  }, duration);
}

function syncFrom(next: AppSettings): void {
  committed.value = next;
  settings.value = next;
  applyAppearance(next);
}

function previewLocal(next: AppSettings): void {
  settings.value = next;
  applyAppearance(next);
}

async function commit(partial: SettingsPatch, optimistic: AppSettings): Promise<boolean> {
  const previous = committed.value;
  previewLocal(optimistic);
  try {
    const next = await IPC.updateSettings(partial);
    syncFrom(next);
    showStatus("info", copy("settings.saved"), 1200);
    return true;
  } catch (e) {
    syncFrom(previous);
    showStatus("error", copy("settings.save_failed", { reason: errorMessage(e) }), 4000);
    return false;
  }
}

function setTheme(theme: UiTheme): void {
  if (settings.value.theme === theme) return;
  void commit({ theme }, { ...settings.value, theme });
}

function setCorners(popupCorners: PopupCorners): void {
  if (settings.value.popupCorners === popupCorners) return;
  void commit({ popupCorners }, { ...settings.value, popupCorners });
}

function onSizeInput(e: Event): void {
  const value = clampGridIconSize(Number((e.target as HTMLInputElement).value));
  previewLocal({ ...settings.value, gridIconSize: value });
}

function onSizeChange(e: Event): void {
  const value = clampGridIconSize(Number((e.target as HTMLInputElement).value));
  if (value === committed.value.gridIconSize) {
    syncFrom(committed.value);
    return;
  }
  void commit({ gridIconSize: value }, { ...settings.value, gridIconSize: value });
}

async function toggleCustomIcon(): Promise<void> {
  if (busy.value) return;
  const desired = !committed.value.customFolderIcon;
  const previous = committed.value;
  previewLocal({ ...settings.value, customFolderIcon: desired });
  busy.value = "folderIcon";
  try {
    const next = await IPC.updateSettings({ customFolderIcon: desired });
    syncFrom(next);
    showStatus("info", copy("settings.saved"), 1400);
  } catch (e) {
    syncFrom(previous);
    showStatus(
      "error",
      copy("settings.folder_icon.failed", { reason: errorMessage(e) }),
      5000,
    );
  } finally {
    busy.value = "";
  }
}

async function toggleAutostart(): Promise<void> {
  if (busy.value) return;
  const desired = !committed.value.autostart;
  const previous = committed.value;
  previewLocal({ ...settings.value, autostart: desired });
  busy.value = "autostart";
  try {
    const next = await IPC.updateSettings({ autostart: desired });
    syncFrom(next);
    showStatus("info", copy("settings.saved"), 1400);
  } catch (e) {
    syncFrom(previous);
    showStatus("error", copy("settings.save_failed", { reason: errorMessage(e) }), 4000);
  } finally {
    busy.value = "";
  }
}

async function resetAppearance(): Promise<void> {
  if (busy.value) return;
  const previous = committed.value;
  const optimistic = { ...settings.value, ...DEFAULT_APPEARANCE };
  previewLocal(optimistic);
  busy.value = "reset";
  try {
    const next = await IPC.updateSettings({ ...DEFAULT_APPEARANCE });
    syncFrom(next);
    showStatus("info", copy("settings.saved"), 1400);
  } catch (e) {
    syncFrom(previous);
    showStatus("error", copy("settings.save_failed", { reason: errorMessage(e) }), 4000);
  } finally {
    busy.value = "";
  }
}

function closeWindow(): void {
  IPC.closeSettings().catch(() => {
    try {
      void getCurrentWindow().hide();
    } catch {
      /* ignore */
    }
  });
}

function onKeyDown(e: KeyboardEvent): void {
  if (e.key !== "Escape") return;
  e.preventDefault();
  e.stopPropagation();
  closeWindow();
}

function onDragMouseDown(e: MouseEvent): void {
  if (e.button !== 0) return;
  const target = e.target as Element | null;
  if (target?.closest("button, input")) return;
  e.preventDefault();
  getCurrentWindow()
    .startDragging()
    .catch(() => {});
}

onMounted(async () => {
  window.addEventListener("keydown", onKeyDown, true);
  try {
    const current = await IPC.getSettings();
    syncFrom(current);
  } catch {
    showStatus("error", copy("settings.load_failed"), 4000);
  }
  try {
    unlistenSettings = await onSettingsChanged((next) => {
      syncFrom(next);
    });
  } catch {
    /* browser dev harness */
  }
});

onBeforeUnmount(() => {
  window.removeEventListener("keydown", onKeyDown, true);
  if (statusTimer) clearTimeout(statusTimer);
  try {
    unlistenSettings?.();
  } catch {
    /* ignore */
  }
});
</script>

<template>
  <div class="ef-window-surface settings-root">
    <header class="settings-header" @mousedown="onDragMouseDown">
      <div class="header-title">{{ copy("settings.title") }}</div>
      <button
        class="close-btn"
        type="button"
        :aria-label="copy('settings.close')"
        :title="copy('settings.close')"
        @mousedown.stop
        @click="closeWindow"
      >
        <svg viewBox="0 0 16 16" width="12" height="12" aria-hidden="true">
          <path
            d="M3.5 3.5l9 9M12.5 3.5l-9 9"
            fill="none"
            stroke="currentColor"
            stroke-width="1.5"
            stroke-linecap="round"
          />
        </svg>
      </button>
    </header>

    <div class="settings-body">
      <section class="section">
        <h2 class="section-title">{{ copy("settings.section.appearance") }}</h2>
        <div class="card">
          <div class="row-block">
            <div class="row-head">
              <div class="row-title">{{ copy("settings.theme.label") }}</div>
              <div class="row-hint">{{ copy("settings.theme.hint") }}</div>
            </div>
            <div class="theme-grid" role="radiogroup" :aria-label="copy('settings.theme.label')">
              <button
                v-for="opt in THEME_OPTIONS"
                :key="opt.value"
                type="button"
                role="radio"
                class="theme-card"
                :class="{ active: settings.theme === opt.value }"
                :aria-checked="settings.theme === opt.value"
                @click="setTheme(opt.value)"
              >
                <span class="theme-swatch" :class="`swatch-${opt.value}`" aria-hidden="true">
                  <span class="swatch-title"></span>
                  <span class="swatch-row">
                    <span class="swatch-tile"></span>
                    <span class="swatch-tile"></span>
                    <span class="swatch-tile"></span>
                  </span>
                </span>
                <span class="theme-name">{{ copy(opt.labelKey) }}</span>
                <span class="theme-desc">{{ copy(opt.descKey) }}</span>
              </button>
            </div>
          </div>

          <div class="divider"></div>

          <div class="row-inline">
            <div class="row-text">
              <div class="row-title">{{ copy("settings.corners.label") }}</div>
              <div class="row-hint">{{ copy("settings.corners.hint") }}</div>
            </div>
            <div class="segmented" role="radiogroup" :aria-label="copy('settings.corners.label')">
              <button
                type="button"
                role="radio"
                :class="{ active: settings.popupCorners === 'rounded' }"
                :aria-checked="settings.popupCorners === 'rounded'"
                @click="setCorners('rounded')"
              >
                <span class="corner-sample rounded" aria-hidden="true"></span>
                {{ copy("settings.corners.rounded") }}
              </button>
              <button
                type="button"
                role="radio"
                :class="{ active: settings.popupCorners === 'square' }"
                :aria-checked="settings.popupCorners === 'square'"
                @click="setCorners('square')"
              >
                <span class="corner-sample square" aria-hidden="true"></span>
                {{ copy("settings.corners.square") }}
              </button>
            </div>
          </div>

          <div class="divider"></div>

          <div class="row-block">
            <div class="row-head row-head-inline">
              <div>
                <div class="row-title">{{ copy("settings.icon_size.label") }}</div>
                <div class="row-hint">{{ copy("settings.icon_size.hint") }}</div>
              </div>
              <div class="icon-size-value">
                {{ copy("settings.icon_size.value", { size: settings.gridIconSize }) }}
                <span class="size-tag">{{ sizeLabel }}</span>
              </div>
            </div>
            <div class="slider-row">
              <span class="slider-cap">{{ copy("settings.icon_size.small") }}</span>
              <input
                class="slider"
                type="range"
                :min="MIN_GRID_ICON_SIZE"
                :max="MAX_GRID_ICON_SIZE"
                step="4"
                :value="settings.gridIconSize"
                :aria-label="copy('settings.icon_size.label')"
                @input="onSizeInput"
                @change="onSizeChange"
              />
              <span class="slider-cap">{{ copy("settings.icon_size.large") }}</span>
            </div>
            <div class="icon-preview">
              <div v-for="(name, index) in PREVIEW_NAMES" :key="index" class="preview-item">
                <img class="preview-icon" :src="folderIconUrl" :style="previewStyle" alt="" />
                <span class="preview-name">{{ name }}</span>
              </div>
            </div>
          </div>
        </div>
      </section>

      <section class="section">
        <h2 class="section-title">{{ copy("settings.folder_icon.section") }}</h2>
        <div class="card">
          <div class="row-inline folder-icon-row">
            <div class="folder-icon-preview">
              <img :src="folderIconUrl" alt="" />
            </div>
            <div class="row-text">
              <div class="row-title">{{ copy("settings.folder_icon.label") }}</div>
              <div class="row-hint">{{ copy("settings.folder_icon.desc") }}</div>
            </div>
            <button
              type="button"
              role="switch"
              class="switch"
              :class="{ on: settings.customFolderIcon, busy: busy === 'folderIcon' }"
              :aria-checked="settings.customFolderIcon"
              :aria-label="copy('settings.folder_icon.label')"
              :disabled="busy === 'folderIcon'"
              @click="toggleCustomIcon"
            >
              <span class="knob"></span>
            </button>
          </div>
        </div>
      </section>

      <section class="section">
        <h2 class="section-title">{{ copy("settings.general.section") }}</h2>
        <div class="card">
          <div class="row-inline">
            <div class="row-text">
              <div class="row-title">{{ copy("settings.autostart.label") }}</div>
              <div class="row-hint">{{ copy("settings.autostart.desc") }}</div>
            </div>
            <button
              type="button"
              role="switch"
              class="switch"
              :class="{ on: settings.autostart, busy: busy === 'autostart' }"
              :aria-checked="settings.autostart"
              :aria-label="copy('settings.autostart.label')"
              :disabled="busy === 'autostart'"
              @click="toggleAutostart"
            >
              <span class="knob"></span>
            </button>
          </div>
          <div class="divider"></div>
          <div class="row-inline">
            <div class="row-text">
              <div class="row-title">{{ copy("settings.reset.label") }}</div>
              <div class="row-hint">{{ copy("settings.reset.desc") }}</div>
            </div>
            <button
              type="button"
              class="btn"
              :disabled="busy === 'reset'"
              @click="resetAppearance"
            >
              {{ copy("settings.reset.action") }}
            </button>
          </div>
        </div>
      </section>
    </div>

    <Transition name="status">
      <div v-if="status" class="status-pill" :class="status.tone" role="status" aria-live="polite">
        <span class="status-dot" aria-hidden="true"></span>
        {{ status.text }}
      </div>
    </Transition>
  </div>
</template>

<style scoped>
.settings-root {
  position: relative;
  display: flex;
  flex-direction: column;
  width: 100%;
  height: 100%;
  min-width: 0;
}
.settings-header {
  height: 48px;
  min-height: 48px;
  display: flex;
  align-items: center;
  justify-content: space-between;
  padding: 0 12px 0 18px;
  border-bottom: 1px solid var(--ef-border);
  box-sizing: border-box;
  cursor: default;
}
.header-title {
  font-size: 15px;
  font-weight: 600;
  letter-spacing: 0.2px;
}
.close-btn {
  width: 30px;
  height: 30px;
  border: none;
  background: transparent;
  color: var(--ef-text-secondary);
  border-radius: 7px;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  cursor: pointer;
}
.close-btn:hover {
  background: var(--ef-surface-hover);
  color: var(--ef-text);
}
.close-btn:focus-visible {
  outline: 2px solid var(--ef-accent);
  outline-offset: -2px;
}
.settings-body {
  flex: 1;
  min-height: 0;
  overflow-y: auto;
  padding: 14px 18px 22px;
  display: flex;
  flex-direction: column;
  gap: 16px;
  scrollbar-width: thin;
  scrollbar-color: var(--ef-border-strong) transparent;
}
.section {
  display: flex;
  flex-direction: column;
  gap: 8px;
}
.section-title {
  margin: 0;
  padding-left: 2px;
  font-size: 12px;
  font-weight: 600;
  letter-spacing: 0.3px;
  color: var(--ef-text-secondary);
}
.card {
  background: color-mix(in srgb, var(--ef-panel) 72%, transparent);
  border: 1px solid var(--ef-border);
  border-radius: calc(var(--ef-radius-item) + 2px);
  padding: 14px;
  display: flex;
  flex-direction: column;
  gap: 14px;
}
.divider {
  height: 1px;
  background: var(--ef-border);
  margin: 0 -2px;
}
.row-block {
  display: flex;
  flex-direction: column;
  gap: 10px;
}
.row-head {
  display: flex;
  flex-direction: column;
  gap: 3px;
}
.row-head-inline {
  flex-direction: row;
  align-items: flex-start;
  justify-content: space-between;
  gap: 12px;
}
.row-inline {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 16px;
}
.row-text {
  flex: 1;
  min-width: 0;
}
.row-title {
  font-size: 13.5px;
  font-weight: 600;
  line-height: 1.35;
}
.row-hint {
  margin-top: 2px;
  font-size: 12px;
  line-height: 1.5;
  color: var(--ef-text-secondary);
}
.theme-grid {
  display: grid;
  grid-template-columns: repeat(5, minmax(0, 1fr));
  gap: 8px;
}
.theme-card {
  display: flex;
  flex-direction: column;
  align-items: flex-start;
  gap: 4px;
  padding: 8px;
  border: 1px solid var(--ef-border);
  border-radius: 10px;
  background: transparent;
  color: var(--ef-text);
  cursor: pointer;
  text-align: left;
  transition: border-color 0.15s ease, background 0.15s ease, box-shadow 0.15s ease;
}
.theme-card:hover {
  background: var(--ef-surface-hover);
}
.theme-card.active {
  border-color: var(--ef-accent);
  box-shadow: 0 0 0 2px color-mix(in srgb, var(--ef-accent) 24%, transparent);
  background: color-mix(in srgb, var(--ef-accent) 8%, transparent);
}
.theme-card:focus-visible {
  outline: 2px solid var(--ef-accent);
  outline-offset: 1px;
}
.theme-swatch {
  width: 100%;
  height: 44px;
  border-radius: 6px;
  border: 1px solid var(--ef-border);
  display: flex;
  flex-direction: column;
  justify-content: flex-end;
  gap: 3px;
  padding: 5px;
  box-sizing: border-box;
  overflow: hidden;
}
.swatch-title {
  display: block;
  height: 4px;
  width: 45%;
  border-radius: 2px;
  background: currentColor;
  opacity: 0.65;
}
.swatch-row {
  display: flex;
  gap: 3px;
}
.swatch-tile {
  flex: 1;
  height: 14px;
  border-radius: 3px;
  background: currentColor;
  opacity: 0.28;
}
.swatch-light {
  background: linear-gradient(160deg, #ffffff, #ececf1);
  color: #1c1c1e;
}
.swatch-dark {
  background: linear-gradient(160deg, #2c2c34, #17171b);
  color: #f5f5f7;
}
.swatch-system {
  background: linear-gradient(115deg, #ffffff 0 50%, #1b1b20 50% 100%);
  color: #8b8b95;
}
.swatch-depth {
  background: radial-gradient(120% 100% at 10% 0%, #4b86e8, transparent 60%),
    linear-gradient(155deg, #24385c, #101a2c);
  color: #eaf3ff;
}
.swatch-transparent {
  background: repeating-conic-gradient(
        rgba(255, 255, 255, 0.16) 0% 25%,
        rgba(255, 255, 255, 0.04) 0% 50%
      )
      50% / 10px 10px,
    linear-gradient(155deg, rgba(60, 90, 140, 0.4), rgba(20, 26, 40, 0.35));
  color: #ffffff;
}
.theme-name {
  font-size: 12.5px;
  font-weight: 600;
}
.theme-desc {
  font-size: 11px;
  line-height: 1.35;
  color: var(--ef-text-secondary);
  display: -webkit-box;
  -webkit-line-clamp: 2;
  -webkit-box-orient: vertical;
  overflow: hidden;
}
.segmented {
  display: inline-flex;
  padding: 3px;
  gap: 2px;
  border-radius: 9px;
  background: var(--ef-input-bg);
  border: 1px solid var(--ef-border);
  flex-shrink: 0;
}
.segmented button {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  border: none;
  background: transparent;
  color: var(--ef-text-secondary);
  border-radius: 6px;
  padding: 5px 10px;
  font-size: 12px;
  cursor: pointer;
}
.segmented button:hover {
  color: var(--ef-text);
}
.segmented button.active {
  background: var(--ef-accent);
  color: #fff;
}
.segmented button:focus-visible {
  outline: 2px solid var(--ef-accent);
  outline-offset: 1px;
}
.corner-sample {
  width: 11px;
  height: 11px;
  border: 1.5px solid currentColor;
  display: inline-block;
  box-sizing: border-box;
}
.corner-sample.rounded {
  border-radius: 4px;
}
.corner-sample.square {
  border-radius: 0;
}
.icon-size-value {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  font-size: 12.5px;
  font-weight: 600;
  white-space: nowrap;
}
.size-tag {
  font-size: 11px;
  font-weight: 500;
  color: var(--ef-text-secondary);
  padding: 1px 6px;
  border-radius: 999px;
  border: 1px solid var(--ef-border);
}
.slider-row {
  display: flex;
  align-items: center;
  gap: 10px;
}
.slider-cap {
  font-size: 11px;
  color: var(--ef-text-secondary);
  flex-shrink: 0;
}
.slider {
  flex: 1;
  min-width: 0;
  appearance: none;
  -webkit-appearance: none;
  height: 4px;
  border-radius: 999px;
  background: var(--ef-track-bg);
  outline: none;
  cursor: pointer;
}
.slider::-webkit-slider-thumb {
  -webkit-appearance: none;
  width: 16px;
  height: 16px;
  border-radius: 50%;
  background: var(--ef-thumb-bg);
  border: 2px solid var(--ef-accent);
  box-shadow: 0 2px 6px rgba(0, 0, 0, 0.28);
}
.slider:focus-visible::-webkit-slider-thumb {
  outline: 2px solid var(--ef-accent);
  outline-offset: 2px;
}
.icon-preview {
  display: flex;
  align-items: flex-start;
  justify-content: space-around;
  gap: 8px;
  padding: 12px 10px 10px;
  border-radius: 10px;
  background: var(--ef-input-bg);
  border: 1px dashed var(--ef-border);
  min-height: 96px;
  box-sizing: border-box;
}
.preview-item {
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 5px;
  min-width: 0;
  flex: 1;
}
.preview-icon {
  object-fit: contain;
  transition: width 0.12s ease, height 0.12s ease;
  pointer-events: none;
}
.preview-name {
  font-size: 11px;
  color: var(--ef-text-secondary);
  max-width: 100%;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.folder-icon-row {
  align-items: center;
}
.folder-icon-preview {
  width: 56px;
  height: 56px;
  flex-shrink: 0;
  border-radius: 12px;
  display: flex;
  align-items: center;
  justify-content: center;
  background: var(--ef-input-bg);
  border: 1px solid var(--ef-border);
}
.folder-icon-preview img {
  width: 42px;
  height: 42px;
  object-fit: contain;
  pointer-events: none;
}
.switch {
  position: relative;
  width: 42px;
  height: 24px;
  flex-shrink: 0;
  border-radius: 999px;
  border: 1px solid var(--ef-border-strong);
  background: var(--ef-track-bg);
  cursor: pointer;
  padding: 0;
  transition: background 0.16s ease, border-color 0.16s ease, opacity 0.16s ease;
}
.switch .knob {
  position: absolute;
  top: 50%;
  left: 2px;
  width: 18px;
  height: 18px;
  border-radius: 50%;
  background: var(--ef-thumb-bg);
  transform: translateY(-50%);
  box-shadow: 0 1px 3px rgba(0, 0, 0, 0.35);
  transition: left 0.16s ease;
}
.switch.on {
  background: var(--ef-accent);
  border-color: transparent;
}
.switch.on .knob {
  left: calc(100% - 20px);
}
.switch:disabled {
  opacity: 0.55;
  cursor: default;
}
.switch.busy .knob {
  animation: switch-pulse 0.8s ease-in-out infinite;
}
.switch:focus-visible {
  outline: 2px solid var(--ef-accent);
  outline-offset: 2px;
}
@keyframes switch-pulse {
  0%,
  100% {
    opacity: 1;
  }
  50% {
    opacity: 0.45;
  }
}
.btn {
  border: 1px solid var(--ef-border-strong);
  background: transparent;
  color: var(--ef-text);
  border-radius: 7px;
  padding: 6px 12px;
  font-size: 12px;
  cursor: pointer;
  flex-shrink: 0;
}
.btn:hover:not(:disabled) {
  background: var(--ef-surface-hover);
}
.btn:disabled {
  opacity: 0.5;
  cursor: default;
}
.btn:focus-visible {
  outline: 2px solid var(--ef-accent);
  outline-offset: 1px;
}
.status-pill {
  position: absolute;
  right: 16px;
  bottom: 14px;
  display: inline-flex;
  align-items: center;
  gap: 7px;
  max-width: calc(100% - 32px);
  padding: 6px 12px;
  border-radius: 999px;
  font-size: 12px;
  background: var(--ef-panel);
  color: var(--ef-text);
  border: 1px solid var(--ef-border);
  box-shadow: var(--ef-panel-shadow);
  text-shadow: none;
  box-sizing: border-box;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.status-dot {
  width: 7px;
  height: 7px;
  border-radius: 50%;
  flex-shrink: 0;
  background: var(--ef-accent);
}
.status-pill.error .status-dot {
  background: var(--ef-danger);
}
.status-enter-active,
.status-leave-active {
  transition: opacity 0.18s ease, transform 0.18s ease;
}
.status-enter-from,
.status-leave-to {
  opacity: 0;
  transform: translateY(4px);
}
</style>
