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
        <el-form-item :label="$t('message.settings.mcpEnabled')">
          <el-switch v-model="mcpForm.mcpEnabled" />
          <span class="settings-tip">{{ $t('message.settings.mcpEnabledTip') }}</span>
        </el-form-item>
        <el-form-item :label="$t('message.settings.mcpPort')">
          <el-input-number v-model="mcpForm.mcpPort" :min="1024" :max="65535" :step="1" />
        </el-form-item>
        <el-form-item :label="$t('message.settings.mcpStatus')">
          <el-tag :type="mcpStatusTag.type">{{ mcpStatusTag.label }}</el-tag>
          <span v-if="mcpStatusMessage" class="settings-tip">{{ mcpStatusMessage }}</span>
        </el-form-item>
        <el-form-item>
          <el-button type="primary" :loading="mcpSaving" @click="onSaveMcp">保存 MCP 配置</el-button>
          <el-button @click="openMcpConfigDialog">{{ $t('message.settings.mcpConfigBtn') }}</el-button>
        </el-form-item>
      </el-form>
    </el-card>

    <mcp-config-dialog ref="mcpConfigDialogRef" />
  </div>
</template>

<script setup lang="ts" name="settings">
import { computed, reactive, ref, onMounted, onUnmounted } from "vue";
import { ElMessage, type FormInstance } from "element-plus";
import { useI18n } from "vue-i18n";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { useSettingsDb } from "@/database/settings/index";
import { defaultSettings } from "@/utils/publishSettings";
import { cmdInvoke } from "@/utils/command";
import mittBus from "@/utils/mitt";
import McpConfigDialog from "./components/mcpConfigDialog.vue";

interface McpConfigResponse {
  mcp_enabled: boolean;
  mcp_port: number;
}

interface McpStatusPayload {
  status: string;
  port?: number;
  message?: string;
}

const DEFAULT_MCP_PORT = 17541;
const settingsDb = useSettingsDb();
const { t } = useI18n();
const formRef = ref<FormInstance>();
const mcpConfigDialogRef = ref<InstanceType<typeof McpConfigDialog>>();
const loading = ref(false);
const saving = ref(false);
const findingMsbuild = ref(false);
const mcpLoading = ref(false);
const mcpSaving = ref(false);
const mcpStatus = ref("unknown");
const mcpStatusMessage = ref("");
let unlistenMcpStatus: UnlistenFn | null = null;
let disposed = false;

const form = reactive<RowSettingsType>(defaultSettings());
const mcpForm = reactive({
  mcpEnabled: true,
  mcpPort: DEFAULT_MCP_PORT,
});

const mcpStatusTag = computed(() => {
  switch (mcpStatus.value) {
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
});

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
  const port = Number(mcpForm.mcpPort);
  if (!Number.isInteger(port) || port < 1024 || port > 65535) {
    ElMessage.warning("MCP 端口需在 1024-65535 之间");
    return;
  }
  mcpSaving.value = true;
  try {
    const r = await cmdInvoke<McpConfigResponse>("update_mcp_config", {
      mcpEnabled: mcpForm.mcpEnabled,
      mcpPort: port,
    });
    if (r.code === 0) {
      if (r.data) {
        mcpForm.mcpEnabled = Boolean(r.data.mcp_enabled);
        mcpForm.mcpPort = Number(r.data.mcp_port) || DEFAULT_MCP_PORT;
      }
      mcpStatusMessage.value = "";
      ElMessage.success(t("message.settings.mcpConfigSaved"));
    } else {
      ElMessage.error(typeof r.data === "string" ? r.data : r.msg);
    }
  } finally {
    mcpSaving.value = false;
  }
};

const openMcpConfigDialog = () => {
  mcpConfigDialogRef.value?.open(mcpForm.mcpPort);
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

const loadMcp = async () => {
  mcpLoading.value = true;
  try {
    const [cfgRes, statusRes] = await Promise.all([
      cmdInvoke<McpConfigResponse>("get_mcp_config"),
      cmdInvoke<string>("get_mcp_status"),
    ]);
    if (cfgRes.code === 0 && cfgRes.data) {
      mcpForm.mcpEnabled = Boolean(cfgRes.data.mcp_enabled);
      mcpForm.mcpPort = Number(cfgRes.data.mcp_port) || DEFAULT_MCP_PORT;
    }
    if (statusRes.code === 0 && typeof statusRes.data === "string") {
      mcpStatus.value = statusRes.data;
    }
  } finally {
    mcpLoading.value = false;
  }
};

onMounted(async () => {
  void load();
  void loadMcp();
  try {
    const unlisten = await listen<McpStatusPayload>("mcp-status", (event) => {
      const payload = event.payload;
      if (!payload) return;
      mcpStatus.value = payload.status || "unknown";
      mcpStatusMessage.value = payload.status === "error" ? payload.message || "" : "";
    });
    if (disposed) {
      unlisten();
    } else {
      unlistenMcpStatus = unlisten;
    }
  } catch {
    // 非 Tauri 环境或事件监听失败时静默降级
  }
});

onUnmounted(() => {
  disposed = true;
  if (unlistenMcpStatus) {
    unlistenMcpStatus();
    unlistenMcpStatus = null;
  }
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
