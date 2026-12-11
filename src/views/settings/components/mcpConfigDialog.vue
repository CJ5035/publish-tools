<template>
  <el-dialog v-model="visible" :title="$t('message.settings.mcpConfigTitle')" width="620px" draggable :close-on-click-modal="false">
    <div class="config-tip">{{ $t('message.settings.mcpConfigTip') }}</div>
    <pre v-if="configJson" class="config-content">{{ configJson }}</pre>
    <el-divider content-position="left">{{ $t('message.settings.mcpTestEnabled') }}</el-divider>
    <pre v-if="testUrl" class="config-content">{{ testUrl }}</pre>
    <p v-if="testUnavailable" class="config-tip">{{ testUnavailable }}</p>
    <template #footer>
      <el-button @click="visible = false">{{ $t('message.settings.mcpConfigClose') }}</el-button>
      <el-button :disabled="!configJson" @click="onCopy">{{ $t('message.settings.mcpCopyPublish') }}</el-button>
      <el-button type="primary" :loading="copyingTest" :disabled="!!testUnavailable" @click="copyTest">{{ $t('message.settings.mcpCopyTest') }}</el-button>
    </template>
  </el-dialog>
</template>

<script setup lang="ts" name="mcpConfigDialog">
import { computed, ref } from "vue";
import { ElMessage } from "element-plus";
import { useI18n } from "vue-i18n";
import { testEnvironmentDb } from "@/database/testEnvironment";
import type { McpEndpoints } from "@/types/testEnvironment";
import commonFunction from "@/utils/commonFunction";

const props = defineProps<{ endpoints?: McpEndpoints }>();
const { t } = useI18n();
const visible = ref(false);
const copyingTest = ref(false);
const { copyText } = commonFunction();

const configJson = computed(() => props.endpoints &&
  JSON.stringify(
    {
      mcpServers: {
        "smom-publish": {
          type: "http",
          url: `http://127.0.0.1:${props.endpoints.port}/mcp`,
        },
      },
    },
    null,
    2
  )
);

const testUrl = computed(() => props.endpoints && `http://127.0.0.1:${props.endpoints.port}/test-mcp`);
const testUnavailable = computed(() => {
  const test = props.endpoints?.test;
  if (test?.status === 'ok') return '';
  return test?.message || t(test?.status === 'disabled' ? 'message.settings.mcpStatusDisabled' : 'message.settings.mcpStatusError');
});

const open = () => {
  visible.value = true;
};

const onCopy = async () => {
  if (!configJson.value) return;
  try {
    await copyText(configJson.value);
  } catch {
    // 失败提示已由 copyText 弹出，此处仅避免 Unhandled Rejection
  }
};

const copyTest = async () => {
  if (testUnavailable.value || copyingTest.value) return;
  copyingTest.value = true;
  try {
    const configuration = await testEnvironmentDb.getClientConfig();
    try {
      await copyText(JSON.stringify(configuration, null, 2));
      ElMessage.info(t('message.settings.mcpTestClipboard'));
    } catch {
      // copyText displays clipboard errors.
    }
  } catch (error) {
    ElMessage.error(error instanceof Error ? error.message : t('message.settings.mcpStatusError'));
  } finally {
    copyingTest.value = false;
  }
};

defineExpose({ open });
</script>

<style scoped lang="scss">
.config-tip { margin-bottom: 10px; color: var(--el-text-color-secondary); font-size: 12px; line-height: 1.6; }
.config-content { margin: 0; padding: 12px; max-height: 320px; overflow: auto; background: var(--el-fill-color-light); border-radius: 4px; white-space: pre-wrap; word-break: break-all; font-family: "Courier New", Consolas, monospace; font-size: 13px; line-height: 1.6; }
</style>
