<template>
  <div class="settings-container">
    <el-card shadow="never">
      <el-form ref="formRef" :model="form" label-width="180px" size="default" v-loading="loading">
        <!-- 一键发布 -->
        <el-divider content-position="left">{{ $t('message.settings.oneClickPublish') }}</el-divider>
        <el-form-item :label="$t('message.settings.oneClickPublish')">
          <el-switch v-model="form.oneClickPublishEnabled" :active-value="1" :inactive-value="0" />
          <span class="settings-tip">{{ $t('message.settings.oneClickPublishTip') }}</span>
        </el-form-item>

        <!-- 服务关闭重试 -->
        <el-divider content-position="left">{{ $t('message.settings.winServiceStopRetry') }}</el-divider>
        <el-form-item :label="$t('message.settings.retryCount')">
          <el-input-number v-model="form.winServiceRetryCount" :min="1" :max="99" :step="1" />
        </el-form-item>
        <el-form-item :label="$t('message.settings.retryInterval')">
          <el-input-number v-model="form.winServiceRetryInterval" :min="1" :max="60" :step="1" />
        </el-form-item>

        <!-- 复制重试 -->
        <el-divider content-position="left">{{ $t('message.settings.winCopyRetry') }}</el-divider>
        <el-form-item :label="$t('message.settings.retryCount')">
          <el-input-number v-model="form.winCopyRetryCount" :min="1" :max="99" :step="1" />
        </el-form-item>
        <el-form-item :label="$t('message.settings.retryInterval')">
          <el-input-number v-model="form.winCopyRetryInterval" :min="1" :max="60" :step="1" />
        </el-form-item>

        <!-- 上传重试 -->
        <el-divider content-position="left">{{ $t('message.settings.winUploadRetry') }}</el-divider>
        <el-form-item :label="$t('message.settings.retryCount')">
          <el-input-number v-model="form.winUploadRetryCount" :min="1" :max="100" :step="1" />
        </el-form-item>
        <el-form-item :label="$t('message.settings.retryInterval')">
          <el-input-number v-model="form.winUploadRetryInterval" :min="1" :max="60" :step="1" />
        </el-form-item>

        <!-- 上传方式 -->
        <el-divider content-position="left">{{ $t('message.settings.uploadMode') }}</el-divider>
        <el-form-item :label="$t('message.settings.uploadIncremental')">
          <el-switch v-model="form.uploadIncrementalEnabled" :active-value="1" :inactive-value="0" />
          <span class="settings-tip">{{ $t('message.settings.uploadIncrementalTip') }}</span>
        </el-form-item>

        <!-- MsBuild 路径 -->
        <el-divider content-position="left">{{ $t('message.settings.msBuildPath') }}</el-divider>
        <el-form-item :label="$t('message.settings.msBuildPath')">
          <el-input v-model="form.msBuildPath" :placeholder="$t('message.settings.msBuildPathPlaceholder')" clearable maxlength="450" style="width: 420px" />
          <el-button class="ml10" :loading="findingMsbuild" @click="onFindMsbuild">自动查找</el-button>
          <span class="settings-tip">{{ $t('message.settings.msBuildPathTip') }}</span>
        </el-form-item>

        <el-form-item>
          <el-button type="primary" :loading="saving" @click="onSave">{{ $t('message.settings.save') }}</el-button>
        </el-form-item>
      </el-form>
    </el-card>

    <!-- MCP 服务配置（独立保存至 config.json，与上方 SQLite 设置分离） -->
    <el-card shadow="never" class="mt15">
      <el-form :model="mcpForm" label-width="180px" size="default" v-loading="mcpLoading">
        <el-divider content-position="left">{{ $t('message.settings.mcp') }}</el-divider>
        <el-form-item :label="$t('message.settings.mcpPublishEnabled')">
          <el-switch v-model="mcpForm.mcpEnabled" />
          <el-tag class="settings-tip" :type="publishStatus.type">{{ publishStatus.label }}</el-tag>
          <span v-if="endpoints?.publish.message" class="settings-tip">{{ endpoints.publish.message }}</span>
        </el-form-item>
        <el-form-item :label="$t('message.settings.mcpTestEnabled')">
          <el-switch v-model="mcpForm.testEnabled" />
          <el-tag class="settings-tip" :type="testStatus.type">{{ testStatus.label }}</el-tag>
          <span v-if="endpoints?.test.message" class="settings-tip">{{ endpoints.test.message }}</span>
        </el-form-item>
        <el-form-item :label="$t('message.settings.mcpPort')">
          <el-input-number v-model="mcpForm.mcpPort" :min="1024" :max="65535" :step="1" />
          <span class="settings-tip">{{ $t('message.settings.mcpPortReconnect') }}</span>
        </el-form-item>
        <el-form-item>
          <el-button type="primary" :loading="mcpSaving" :disabled="!endpoints" @click="onSaveMcp">{{ $t('message.settings.save') }}</el-button>
          <el-button @click="mcpConfigDialogRef?.open()">{{ $t('message.settings.mcpConfigBtn') }}</el-button>
        </el-form-item>
      </el-form>
    </el-card>

    <mcp-config-dialog ref="mcpConfigDialogRef" :endpoints="endpoints" />
  </div>
</template>

<script setup lang="ts" name="settings">
import { computed, reactive, ref, onMounted, onUnmounted, watch } from "vue";
import { ElMessage, ElMessageBox, type FormInstance } from "element-plus";
import { useI18n } from "vue-i18n";
import { useRoute } from "vue-router";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { useSettingsDb } from "@/database/settings/index";
import { testEnvironmentDb } from "@/database/testEnvironment";
import type { McpEndpoint, McpEndpoints } from "@/types/testEnvironment";
import { defaultSettings } from "@/utils/publishSettings";
import { cmdInvoke } from "@/utils/command";
import mittBus from "@/utils/mitt";
import McpConfigDialog from "./components/mcpConfigDialog.vue";

const DEFAULT_MCP_PORT = 17541;
const settingsDb = useSettingsDb();
const { t } = useI18n();
const route = useRoute();
const formRef = ref<FormInstance>();
const mcpConfigDialogRef = ref<InstanceType<typeof McpConfigDialog>>();
const loading = ref(false);
const saving = ref(false);
const findingMsbuild = ref(false);
const mcpLoading = ref(false);
const mcpSaving = ref(false);
const endpoints = ref<McpEndpoints>();
const unlistenMcpStatus: UnlistenFn[] = [];
let mcpRead = 0;
let pendingMcpStatus = false;
let disposed = false;

const form = reactive<RowSettingsType>(defaultSettings());
const mcpForm = reactive({
  mcpEnabled: true,
  testEnabled: false,
  mcpPort: DEFAULT_MCP_PORT,
});

function statusTag(status?: McpEndpoint['status']) {
  switch (status) {
    case "ok":
      return { type: "success" as const, label: t("message.settings.mcpStatusOk") };
    case "error":
      return { type: "danger" as const, label: t("message.settings.mcpStatusError") };
    case "disabled":
      return { type: "info" as const, label: t("message.settings.mcpStatusDisabled") };
    case "stopped":
      return { type: "warning" as const, label: t("message.settings.mcpStatusStopped") };
    default:
      return { type: "warning" as const, label: t("message.settings.mcpStatusStarting") };
  }
}

const publishStatus = computed(() => statusTag(endpoints.value?.publish.status));
const testStatus = computed(() => statusTag(endpoints.value?.test.status));

const validate = (): boolean => {
  if (form.winServiceRetryCount < 1 || form.winServiceRetryCount > 99) {
    ElMessage.warning('重试次数需在 1-99 之间，间隔需在 1-60 之间');
    return false;
  }
  if (form.winServiceRetryInterval < 1 || form.winServiceRetryInterval > 60) return false;
  if (form.winCopyRetryCount < 1 || form.winCopyRetryCount > 99) return false;
  if (form.winCopyRetryInterval < 1 || form.winCopyRetryInterval > 60) return false;
  if (form.winUploadRetryCount < 1 || form.winUploadRetryCount > 100) return false;
  if (form.winUploadRetryInterval < 1 || form.winUploadRetryInterval > 60) return false;
  return true;
};

const onSave = async () => {
  if (!validate()) {
    ElMessage.warning('重试次数需在 1-99 之间，间隔需在 1-60 之间');
    return;
  }
  const trimmed = (form.msBuildPath ?? '').trim();
  if (trimmed) {
    try {
      const r = await cmdInvoke('exists', { path: trimmed });
      if (r.code !== 0) {
        ElMessage.warning(t('message.settings.msBuildPathNotExistWarn'));
      }
    } catch {}
  }
  saving.value = true;
  const r = await settingsDb.saveSettings(form);
  saving.value = false;
  if (r.code === 0) {
    ElMessage.success('设置保存成功');
    mittBus.emit('settingsChanged');
  } else {
    ElMessage.error(r.msg || '设置保存失败');
  }
};

const onFindMsbuild = async () => {
  findingMsbuild.value = true;
  try {
    const r = await cmdInvoke<string>("find_msbuild_path");
    if (r.code === 0 && r.data) {
      form.msBuildPath = r.data;
      ElMessage.success("已自动填充 MSBuild.exe 路径");
    } else {
      ElMessage.warning(typeof r.data === "string" ? r.data : r.msg);
    }
  } finally {
    findingMsbuild.value = false;
  }
};

const onSaveMcp = async () => {
  const saved = endpoints.value;
  if (!saved || mcpSaving.value) return;
  const port = Number(mcpForm.mcpPort);
  if (!Number.isInteger(port) || port < 1024 || port > 65535) {
    ElMessage.warning("MCP 端口需在 1024-65535 之间");
    return;
  }
  const changes = {
    mcpEnabled: mcpForm.mcpEnabled === saved.publish.enabled ? undefined : mcpForm.mcpEnabled,
    mcpPort: port === saved.port ? undefined : port,
  };
  const testEnabled = mcpForm.testEnabled;
  const testChanged = testEnabled !== saved.test.enabled;
  if (changes.mcpEnabled === undefined && changes.mcpPort === undefined && !testChanged) return;
  if (changes.mcpPort !== undefined) {
    try { await ElMessageBox.confirm(t('message.settings.mcpPortReconnect')); } catch { return; }
  }
  mcpSaving.value = true;
  try {
    if (changes.mcpEnabled !== undefined || changes.mcpPort !== undefined) {
      const r = await cmdInvoke("update_mcp_config", changes);
      if (r.code !== 0) throw new Error(typeof r.data === "string" ? r.data : r.msg);
    }
    if (testChanged) await testEnvironmentDb.setMcpEnabled(testEnabled);
    ElMessage.success(t("message.settings.mcpConfigSaved"));
  } catch (error) {
    ElMessage.error(error instanceof Error ? error.message : t('message.settings.mcpStatusError'));
  } finally {
    await loadMcp(true);
    mcpSaving.value = false;
    if (pendingMcpStatus) {
      pendingMcpStatus = false;
      void loadMcp();
    }
  }
};

const load = async () => {
  loading.value = true;
  const r = await settingsDb.getSettings();
  loading.value = false;
  if (r.code === 0 && r.data) {
    Object.assign(form, r.data);
    form.uploadIncrementalEnabled = r.data.uploadIncrementalEnabled ?? 1;
  }
};

const loadMcp = async (synchronize = false) => {
  const request = ++mcpRead;
  if (!endpoints.value) mcpLoading.value = true;
  try {
    const current = await testEnvironmentDb.getEndpoints();
    if (request !== mcpRead || disposed) return;
    const previous = endpoints.value;
    if (synchronize || !previous || mcpForm.mcpEnabled === previous.publish.enabled) mcpForm.mcpEnabled = current.publish.enabled;
    if (synchronize || !previous || mcpForm.testEnabled === previous.test.enabled) mcpForm.testEnabled = current.test.enabled;
    if (synchronize || !previous || mcpForm.mcpPort === previous.port) mcpForm.mcpPort = current.port;
    endpoints.value = current;
  } catch (error) {
    if (synchronize && request === mcpRead && !disposed) {
      ElMessage.error(error instanceof Error ? error.message : t('message.settings.mcpStatusError'));
    }
  } finally {
    if (request === mcpRead) mcpLoading.value = false;
  }
};

watch(() => [route.path, route.query.mcp, mcpConfigDialogRef.value], ([path, query]) => {
  if (path === '/settings' && query === 'connection') mcpConfigDialogRef.value?.open();
});

onMounted(async () => {
  void load();
  const registered = await Promise.allSettled(['mcp-status', 'test-env-mcp-status'].map(event =>
    listen(event, () => {
      if (mcpSaving.value) pendingMcpStatus = true;
      else void loadMcp();
    }),
  ));
  for (const subscription of registered) {
    if (subscription.status !== 'fulfilled') continue;
    if (disposed) subscription.value();
    else unlistenMcpStatus.push(subscription.value);
  }
  if (!disposed) void loadMcp(true);
});

onUnmounted(() => {
  disposed = true;
  unlistenMcpStatus.forEach(unlisten => unlisten());
});
</script>

<style scoped lang="scss">
.settings-container {
  padding: 15px;
  .settings-tip {
    margin-left: 10px;
    color: var(--el-text-color-secondary);
    font-size: 12px;
  }
}
</style>
