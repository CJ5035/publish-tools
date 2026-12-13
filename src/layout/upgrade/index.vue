<template>
  <div class="upgrade-dialog">
    <el-dialog
      v-model="state.isUpgrade"
      width="350px"
      destroy-on-close
      :show-close="false"
      :close-on-click-modal="false"
      :close-on-press-escape="false"
    >
      <div class="upgrade-title">
        <div class="upgrade-title-warp">
          <span class="upgrade-title-warp-txt">{{ $t("message.upgrade.title") }}</span>
          <span class="upgrade-title-warp-version">v{{ props.version }}</span>
        </div>
      </div>
      <div class="upgrade-content">
        更新内容如下：<br />
        <div v-html="props.body"></div>
      </div>
      <div class="upgrade-btn">
        <el-button
          round
          size="default"
          type="info"
          :disabled="state.isLoading"
          text
          @click="onCancel"
          >{{ $t("message.upgrade.btnOne") }}</el-button
        >
        <el-button
          type="primary"
          round
          size="default"
          @click="onUpgrade"
          :loading="state.isLoading"
          >{{ $t("message.upgrade.btnTwo") }}</el-button
        >
      </div>
    </el-dialog>
  </div>
</template>

<script setup lang="ts" name="layoutUpgrade">
import { reactive, onMounted, onBeforeUnmount, type PropType } from "vue";
import type { Update } from "@tauri-apps/plugin-updater";
import { ElMessage } from "element-plus";
import { cmdInvoke } from "@/utils/command";
import { shutdown } from "@/utils/workspaceLease";
import { watch } from "vue";

const props = defineProps({
  update: { type: Object as PropType<Update | null>, required: true },
  version: String,
  date: String,
  body: String,
});
const state = reactive({ isUpgrade: false, isLoading: false });
let timer: number | undefined;
let released = false;
function open() {
  if (!released && (!shutdown.value || shutdown.value.phase === "Running")) state.isUpgrade = true;
}
function onCancel() {
  window.clearTimeout(timer);
  state.isUpgrade = false;
  if (!released && !state.isLoading) {
    released = true;
    void props.update?.close().catch(() => {});
  }
}
async function onUpgrade() {
  if (state.isLoading || !props.update || released) return;
  state.isLoading = true;
  try {
    const result = await cmdInvoke<{ downloadId: string }>("prepare_update", {
      rid: props.update.rid, version: props.update.version,
    });
    if (result.code !== 0) ElMessage.error(String(result.data));
  } finally {
    state.isLoading = false;
    onCancel();
  }
}
watch(() => shutdown.value?.phase, phase => {
  if (phase && phase !== "Running") onCancel();
});
defineExpose({ open });
onMounted(() => { timer = window.setTimeout(open, 2000); });
onBeforeUnmount(onCancel);
</script>

<style scoped lang="scss">
.upgrade-dialog {
  :deep(.el-dialog) {
    .el-dialog__body {
      padding: 0 !important;
    }
    .el-dialog__header {
      display: none !important;
    }
    .upgrade-title {
      text-align: center;
      height: 130px;
      display: flex;
      align-items: center;
      justify-content: center;
      position: relative;
      &::after {
        content: "";
        position: absolute;
        background-color: var(--el-color-primary-light-1);
        width: 130%;
        height: 130px;
        border-bottom-left-radius: 100%;
        border-bottom-right-radius: 100%;
      }
      .upgrade-title-warp {
        z-index: 1;
        position: relative;
        .upgrade-title-warp-txt {
          color: var(--next-color-white);
          font-size: 22px;
          letter-spacing: 3px;
        }
        .upgrade-title-warp-version {
          color: var(--next-color-white);
          background-color: var(--el-color-primary-light-4);
          font-size: 12px;
          position: absolute;
          display: flex;
          top: -2px;
          right: -50px;
          padding: 2px 4px;
          border-radius: 2px;
        }
      }
    }
    .upgrade-content {
      padding: 20px;
      line-height: 22px;
      max-height: 320px;
      overflow-y: auto;
      word-break: break-word;
      .upgrade-content-desc {
        color: var(--el-color-info-light-5);
        font-size: 12px;
      }
    }
    .upgrade-btn {
      border-top: 1px solid var(--el-border-color-lighter, #ebeef5);
      display: flex;
      justify-content: space-around;
      padding: 15px 20px;
      .el-button {
        width: 100%;
      }
    }
    .download-progress-box {
      text-align: center;
    }
  }
}
</style>
