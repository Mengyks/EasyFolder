<script setup lang="ts">
// M0 contract harness: only shown when index.html is opened in a plain browser
// (`pnpm dev`). Inside Tauri each window mounts its own root component.
import { ref } from "vue";
import { COPY } from "@/shared/copy";
import { IPC, isAppError } from "@/shared/ipc";
import type { FolderDetail } from "@/shared/types";

const FIXTURE_FOLDER_IDS = [
  "11111111-1111-4111-8111-111111111111",
  "22222222-2222-4222-8222-222222222222",
  "33333333-3333-4333-8333-333333333333",
  "44444444-4444-4444-8444-444444444444",
];

const folderId = ref(FIXTURE_FOLDER_IDS[2]);
const loading = ref(false);
const error = ref<string | null>(null);
const detail = ref<FolderDetail | null>(null);

async function callFolderDetail(): Promise<void> {
  loading.value = true;
  error.value = null;
  try {
    detail.value = await IPC.folderDetail(folderId.value);
  } catch (e) {
    detail.value = null;
    error.value = isAppError(e) ? `${e.code}: ${e.message}` : String(e);
  } finally {
    loading.value = false;
  }
}
</script>

<template>
  <div class="ef-window-surface harness">
    <header>
      <strong>EasyFolder · M0 契约测试台</strong>
      <span class="subtitle">{{ COPY["tray.tooltip"] }} — docs/02 §7 冒烟</span>
    </header>
    <div class="row">
      <label>
        夹具 folderId
        <select v-model="folderId">
          <option v-for="id in FIXTURE_FOLDER_IDS" :key="id" :value="id">{{ id }}</option>
        </select>
      </label>
      <button :disabled="loading" @click="callFolderDetail">
        {{ loading ? "调用中…" : "调用 folder_detail" }}
      </button>
    </div>
    <p class="hint">
      在浏览器里直接调用会被 Tauri 拒绝；请在 <code>pnpm tauri dev</code> 的 <code>popup</code>
      窗口或夹具模式中验证。
    </p>
    <p v-if="error" class="error">{{ error }}</p>
    <pre v-if="detail" class="result">{{ JSON.stringify(detail, null, 2) }}</pre>
  </div>
</template>

<style scoped>
.harness {
  padding: var(--ef-space-4);
  display: flex;
  flex-direction: column;
  gap: var(--ef-space-2);
  overflow: auto;
  user-select: text;
}
header {
  display: flex;
  flex-direction: column;
  gap: 2px;
  margin-bottom: var(--ef-space-2);
}
.subtitle {
  color: var(--ef-text-secondary);
  font-size: 12px;
}
.row {
  display: flex;
  gap: var(--ef-space-2);
  align-items: flex-end;
  flex-wrap: wrap;
}
label {
  display: flex;
  flex-direction: column;
  gap: 4px;
  font-size: 12px;
  color: var(--ef-text-secondary);
  flex: 1;
  min-width: 240px;
}
select,
button {
  border-radius: 6px;
  border: 1px solid var(--ef-border);
  background: transparent;
  padding: 6px 10px;
  color: var(--ef-text);
}
button {
  background: var(--ef-accent);
  color: #fff;
  border-color: transparent;
  cursor: pointer;
}
button:disabled {
  opacity: 0.6;
  cursor: default;
}
.hint {
  margin: 0;
  color: var(--ef-text-secondary);
  font-size: 12px;
}
.error {
  color: var(--ef-danger);
  margin: 0;
}
.result {
  margin: 0;
  padding: var(--ef-space-3);
  border-radius: 8px;
  background: var(--ef-surface-hover);
  font-size: 12px;
  white-space: pre-wrap;
  word-break: break-all;
  overflow: auto;
}
</style>
