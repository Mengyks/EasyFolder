<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref } from "vue";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { copy } from "@/shared/copy";
import { IPC, isAppError, onRenameOpen } from "@/shared/ipc";

const MAX_NAME_CHARS = 24;

const folderId = ref("");
const inputValue = ref("");
const submitting = ref(false);
const duplicateError = ref(false);
const invalidNameError = ref(false);
const genericError = ref(false);
const RESERVED_NAMES = new Set([
  "CON", "PRN", "AUX", "NUL",
  "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8", "COM9",
  "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
]);
const composing = ref(false);
const inputRef = ref<HTMLInputElement | null>(null);
const unlisteners: Array<() => void> = [];

const trimmed = computed(() => inputValue.value.trim());
const charCount = computed(() => Array.from(trimmed.value).length);
type LocalError = "empty" | "too_long" | "invalid_name" | null;
const localError = computed<LocalError>(() => {
  const name = trimmed.value;
  if (name.length === 0) return "empty";
  if (charCount.value > MAX_NAME_CHARS) return "too_long";
  // Windows naming rules (docs/01 §4.1): illegal chars, reserved device names,
  // trailing dot/space; external longer names are still displayed.
  if (/[<>:"/\|?*]/.test(name)) return "invalid_name";
  if (name.endsWith(".")) return "invalid_name";
  const stem = name.split(".")[0].trimEnd().toUpperCase();
  if (RESERVED_NAMES.has(stem)) return "invalid_name";
  return null;
});
const isError = computed(
  () =>
    localError.value !== null ||
    duplicateError.value ||
    invalidNameError.value ||
    genericError.value,
);
const hintText = computed(() => {
  if (localError.value === "empty") return copy("rename.error.empty");
  if (localError.value === "too_long") return copy("rename.error.too_long");
  if (localError.value === "invalid_name" || invalidNameError.value)
    return copy("rename.error.invalid_name");
  if (duplicateError.value) return copy("rename.error.duplicate");
  if (genericError.value) return copy("rename.error.failed");
  return copy("rename.hint");
});
const canConfirm = computed(() => !submitting.value && localError.value === null);

/** Newlines become spaces; other control characters and separators are dropped. */
function sanitize(raw: string): string {
  return raw
    .replace(/[\r\n\u2028\u2029]/g, " ")
    .replace(/[\u0000-\u001f\u007f-\u009f]/g, "");
}

function focusAndSelect() {
  void nextTick(() => {
    const el = inputRef.value;
    if (!el) return;
    el.focus();
    el.select();
  });
}

function clearBackendErrors() {
  duplicateError.value = false;
  invalidNameError.value = false;
  genericError.value = false;
}

function onInput(e: Event) {
  const el = e.target as HTMLInputElement;
  if (composing.value || (e as InputEvent).isComposing) {
    // Leave IME composition text untouched until compositionend.
    inputValue.value = el.value;
    return;
  }
  const cleaned = sanitize(el.value);
  if (cleaned !== el.value) {
    el.value = cleaned;
  }
  inputValue.value = cleaned;
  clearBackendErrors();
}

function onCompositionStart() {
  composing.value = true;
}

function onCompositionEnd(e: CompositionEvent) {
  composing.value = false;
  onInput(e);
}

async function closeWindow() {
  try {
    await getCurrentWindow().close();
  } catch {
    try {
      await getCurrentWindow().hide();
    } catch {
      // Window may already be hidden.
    }
  }
}

async function submit() {
  if (!canConfirm.value || !folderId.value) return;
  submitting.value = true;
  clearBackendErrors();
  try {
    // Success (including an unchanged name) closes the window from the backend.
    await IPC.renameFolder(folderId.value, inputValue.value);
    await closeWindow();
  } catch (e) {
    if (isAppError(e) && e.code === "DUPLICATE_NAME") {
      duplicateError.value = true;
    } else if (isAppError(e) && e.code === "INVALID_NAME") {
      invalidNameError.value = true;
    } else {
      genericError.value = true;
    }
    submitting.value = false;
    focusAndSelect();
  }
}

function onKeyDown(e: KeyboardEvent) {
  if (e.key === "Escape") {
    if (composing.value || e.isComposing) return;
    e.preventDefault();
    e.stopPropagation();
    void closeWindow();
    return;
  }
  if (e.key === "Enter") {
    if (composing.value || e.isComposing || e.keyCode === 229) return;
    e.preventDefault();
    void submit();
  }
}

onMounted(async () => {
  window.addEventListener("keydown", onKeyDown);
  unlisteners.push(
    await onRenameOpen((payload) => {
      folderId.value = payload.folderId;
      inputValue.value = payload.currentName;
      submitting.value = false;
      duplicateError.value = false;
      invalidNameError.value = false;
      genericError.value = false;
      composing.value = false;
      focusAndSelect();
    }),
  );
});

onBeforeUnmount(() => {
  window.removeEventListener("keydown", onKeyDown);
  for (const unlisten of unlisteners) unlisten();
});
</script>

<template>
  <div class="rename-surface" role="dialog" aria-modal="true" :aria-label="copy('rename.title')">
    <div class="header">
      <span class="title">{{ copy("rename.title") }}</span>
      <button
        class="close-btn"
        type="button"
        :aria-label="copy('popup.close')"
        :title="copy('popup.close')"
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
    </div>

    <input
      ref="inputRef"
      class="name-input"
      type="text"
      :value="inputValue"
      spellcheck="false"
      autocomplete="off"
      autocapitalize="off"
      :aria-invalid="isError"
      aria-describedby="rename-hint"
      @input="onInput"
      @compositionstart="onCompositionStart"
      @compositionend="onCompositionEnd"
    />

    <div id="rename-hint" class="hint" :class="{ error: isError }" role="status" aria-live="polite">
      {{ hintText }}
    </div>

    <div class="actions">
      <button class="btn cancel" type="button" @click="closeWindow">
        {{ copy("common.cancel") }}
      </button>
      <button class="btn confirm" type="button" :disabled="!canConfirm" @click="submit">
        {{ copy("common.confirm") }}
      </button>
    </div>
  </div>
</template>

<style scoped>
.rename-surface {
  height: 100%;
  box-sizing: border-box;
  display: flex;
  flex-direction: column;
  gap: 6px;
  padding: 10px 14px 12px;
  background: var(--ef-window-bg, var(--ef-bg));
  color: var(--ef-text);
  border-radius: var(--ef-radius-window);
  border: 1px solid var(--ef-border);
  box-shadow: var(--ef-window-shadow, 0 10px 30px rgba(0, 0, 0, 0.28));
  text-shadow: var(--ef-text-shadow, none);
  backdrop-filter: var(--ef-backdrop-filter, none);
  -webkit-backdrop-filter: var(--ef-backdrop-filter, none);
  user-select: none;
  overflow: hidden;
}
.header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  height: 22px;
  flex-shrink: 0;
}
.title {
  font-size: 13px;
  font-weight: 600;
}
.close-btn {
  width: 24px;
  height: 24px;
  border: none;
  background: transparent;
  color: var(--ef-text-secondary);
  border-radius: 6px;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  cursor: pointer;
  padding: 0;
}
.close-btn:hover {
  background: var(--ef-danger);
  color: #fff;
}
.close-btn:focus-visible {
  outline: 2px solid var(--ef-accent);
  outline-offset: -2px;
}
.name-input {
  height: 32px;
  box-sizing: border-box;
  width: 100%;
  padding: 0 10px;
  border: 1px solid var(--ef-border);
  border-radius: 6px;
  background: transparent;
  color: var(--ef-text);
  font: inherit;
  font-size: 13.5px;
  outline: none;
  user-select: text;
  -webkit-user-select: text;
  flex-shrink: 0;
}
.name-input:focus {
  border-color: var(--ef-accent);
  box-shadow: 0 0 0 2px color-mix(in srgb, var(--ef-accent) 28%, transparent);
}
.hint {
  min-height: 16px;
  line-height: 16px;
  font-size: 11.5px;
  color: var(--ef-text-secondary);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
  flex-shrink: 0;
}
.hint.error {
  color: var(--ef-danger);
}
.actions {
  margin-top: auto;
  display: flex;
  justify-content: flex-end;
  gap: 8px;
}
.btn {
  height: 28px;
  padding: 0 14px;
  border-radius: 6px;
  font-size: 12.5px;
  cursor: pointer;
  border: 1px solid transparent;
}
.btn.cancel {
  background: transparent;
  border-color: var(--ef-border);
  color: var(--ef-text);
}
.btn.cancel:hover {
  background: var(--ef-surface-hover);
}
.btn.confirm {
  background: var(--ef-accent);
  color: #fff;
  font-weight: 600;
}
.btn.confirm:hover:not(:disabled) {
  filter: brightness(1.06);
}
.btn.confirm:disabled {
  opacity: 0.45;
  cursor: default;
}
.btn:focus-visible {
  outline: 2px solid var(--ef-accent);
  outline-offset: 2px;
}
</style>
