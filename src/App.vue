<template>
  <el-config-provider :size="getGlobalComponentSize" :locale="getGlobalI18n">
    <router-view v-show="setLockScreen" />
    <lock-screen v-if="themeConfig.isLockScreen" />
    <setings ref="setingsRef" v-show="setLockScreen" />
    <close-full v-if="!themeConfig.isLockScreen" />
    <upgrade
      v-if="getVersion"
      ref="layoutUpgradeRef"
      :date="smomUpdate?.date"
      :version="smomUpdate?.version"
      :body="upgradeBody"
      :update="smomUpdate"
    />
    <aside v-if="shutdown && shutdown.phase !== 'Running'" class="shutdown-panel" aria-live="polite">
      <header>
        <strong>{{ t('message.shutdown.' + shutdown.phase) }}</strong>
        <el-button link @click="collapsed = !collapsed">{{ collapsed ? '＋' : '−' }}</el-button>
      </header>
      <template v-if="!collapsed">
        <p v-if="longWait">{{ t('message.shutdown.wait') }}</p>
        <p v-if="shutdown.intent === 'update'">{{ t('message.shutdown.install') }}</p>
        <p v-for="b in shutdown.blockers" :key="b.code + b.reference" class="shutdown-warning">
          {{ b.code }} {{ b.reference }} {{ b.message }}
        </p>
        <p v-for="r in shutdown.runs" :key="r.runId">{{ r.runId }} · {{ r.status }} · {{ r.stage }} · {{ r.cleanup }} {{ r.attentionCode }}</p>
        <p v-for="d in shutdown.dispatches" :key="d.kind + d.id">
          {{ d.kind }} #{{ d.id }} · {{ d.state }}
          <span v-if="d.cancelRequested">{{ t('message.shutdown.cancelPending') }}</span>
          <el-button v-else-if="d.kind === 'job'" link @click="cancelJob(d.id)">{{ t('message.shutdown.stopJob') }}</el-button>
        </p>
        <p v-for="op in shutdown.operations" :key="op.operationId">
          {{ op.ownerKind }} {{ op.ownerRef }} · {{ op.operationId }} · {{ op.state }} · {{ t('message.shutdown.steps') }} {{ op.steps }}
          {{ op.paths.join(' · ') }}
        </p>
        <p v-if="shutdown.queuedJobs">{{ t('message.shutdown.queued') }} {{ shutdown.queuedJobs }}</p>
        <div v-if="shutdown.canCancel">
          <el-button link @click="inspect('runs')">{{ t('message.shutdown.runs') }}</el-button>
          <el-button link @click="inspect('holds')">{{ t('message.shutdown.holds') }}</el-button>
          <el-button link @click="router.push('/home')">{{ t('message.shutdown.publish') }}</el-button>
        </div>
      </template>
      <footer v-if="shutdown.canCancel">
        <el-button @click="shutdownAction('cancel_shutdown')">{{ t('message.shutdown.cancel') }}</el-button>
        <el-button v-if="shutdown.phase === 'Blocked' && !shutdown.blockers.some(b => b.code === 'UpdateCheckRequired')"
          type="primary" @click="shutdownAction('retry_shutdown')">{{ t('message.shutdown.retry') }}</el-button>
      </footer>
    </aside>
    <aside v-else-if="download" class="shutdown-panel">
      {{ t('message.shutdown.' + download.stage) }}
      <el-progress v-if="download.total" :percentage="Math.min(100, Math.floor(download.bytes * 100 / download.total))" />
      <span v-else>{{ Math.ceil(download.bytes / 1024) }} KiB</span>
    </aside>
  </el-config-provider>
</template>

<script setup lang="ts" name="app">
import {
  defineAsyncComponent,
  computed,
  ref,
  onBeforeMount,
  onMounted,
  onUnmounted,
  nextTick,
  watch,
} from "vue";
import { useRoute, useRouter } from "vue-router";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { shutdown, acceptReport, type ShutdownReport } from "@/utils/workspaceLease";
import { cmdInvoke } from "@/utils/command";
import { setPendingMcpAction, takePendingMcpAction, returnMcpResult } from "@/utils/mcpPending";
import { useI18n } from "vue-i18n";
import { storeToRefs } from "pinia";
import { useTagsViewRoutes } from "@/stores/tagsViewRoutes";
import { check, Update } from "@tauri-apps/plugin-updater";
import { useThemeConfig } from "@/stores/themeConfig";
import { usePublishSchedulerStore } from "@/stores/publishScheduler";
import other from "@/utils/other";
import { Local, Session } from "@/utils/storage";
import mittBus from "@/utils/mitt";
import setIntroduction from "@/utils/setIconfont";
import { fetchGithubReleaseNotes } from "@/utils/githubRelease";
import { ElMessage } from "element-plus";

// 引入组件
const LockScreen = defineAsyncComponent(() => import("@/layout/lockScreen/index.vue"));
const Setings = defineAsyncComponent(() => import("@/layout/navBars/topBar/setings.vue"));
const CloseFull = defineAsyncComponent(
  () => import("@/layout/navBars/topBar/closeFull.vue")
);
const Upgrade = defineAsyncComponent(() => import("@/layout/upgrade/index.vue"));
// const Sponsors = defineAsyncComponent(() => import('@/layout/sponsors/index.vue'));

// 定义变量内容
let smomUpdate: Update | null = null;
const getVersion = ref(false);
// 升级弹窗展示内容：先用 update.json notes 兜底，拉到 GitHub Release 说明后替换
const upgradeBody = ref("");
const layoutUpgradeRef = ref();
const { t, messages, locale } = useI18n();
const setingsRef = ref();
const route = useRoute();
const router = useRouter();
let unlistenMcp: UnlistenFn | null = null;
let disposed = false;
const stores = useTagsViewRoutes();
const storesThemeConfig = useThemeConfig();
const { themeConfig } = storeToRefs(storesThemeConfig);

// 设置锁屏时组件显示隐藏
const setLockScreen = computed(() => {
  // 防止锁屏后，刷新出现不相关界面
  return themeConfig.value.isLockScreen
    ? themeConfig.value.lockScreenTime > 1
    : themeConfig.value.lockScreenTime >= 0;
});

// 获取全局组件大小
const getGlobalComponentSize = computed(() => {
  return other.globalComponentSize();
});
// 获取全局 i18n
const getGlobalI18n = computed(() => {
  return messages.value[locale.value];
});

// 设置初始化，防止刷新时恢复默认
onBeforeMount(async () => {
  // 设置批量第三方 icon 图标
  setIntroduction.cssCdn();

  // 设置批量第三方 js
  setIntroduction.jsCdn();

  // 获取版本号
  smomUpdate = await check().catch(() => null);
  if (disposed) { await smomUpdate?.close(); return; }
  if (smomUpdate) {
    upgradeBody.value = smomUpdate.body ?? "";
    getVersion.value = true;
    // 异步拉取当前版本 GitHub Release 说明替换弹窗内容；失败（限流/Release 未建/断网）保持 update.json notes
    const version = smomUpdate.version;
    fetchGithubReleaseNotes(version).then((notes) => {
      // 仅当仍是同一次更新时再替换，防止竞态覆盖
      if (notes && smomUpdate?.version === version) upgradeBody.value = notes;
    });
  }
});

const scheduler = usePublishSchedulerStore();
const collapsed = ref(false);
const longWait = ref(false);
const listeners: UnlistenFn[] = [];
let poll: number | undefined;
let hint: number | undefined;
type Download = { downloadId: string; bytes: number; total?: number; stage: string };
const download = ref<Download>();

function applyReport(report: ShutdownReport) {
  const last = shutdown.value;
  if (disposed || !acceptReport(report)) return;
  if (last?.phase === report.phase && last.epoch === report.epoch) return;
  window.clearTimeout(hint);
  longWait.value = false;
  if (report.phase === "Running") {
    window.clearInterval(poll);
    poll = undefined;
    if (report.blockers.length) {
      scheduler.pause();
      ElMessage.error({message: report.blockers.map(b => b.code + " " + b.message).join(" · "), duration: 0, showClose: true});
    } else scheduler.resume();
  } else {
    scheduler.pause();
    if (report.phase === "ShuttingDown") hint = window.setTimeout(() => { longWait.value = true; }, 30000);
    if (report.phase === "Blocked" || last?.epoch !== report.epoch) collapsed.value = false;
    poll ??= window.setInterval(() => void refreshShutdown(), 1500);
  }
}
async function refreshShutdown() {
  const result = await cmdInvoke<ShutdownReport>("get_shutdown_status");
  if (result.code === 0) applyReport(result.data);
  else if (!shutdown.value) ElMessage.error(result.msg);
}
async function shutdownAction(command: string) {
  const result = await cmdInvoke<ShutdownReport>(command, { epoch: shutdown.value?.epoch });
  if (result.code === 0) applyReport(result.data);
  else await refreshShutdown();
}
async function cancelJob(id: string) {
  const result = await cmdInvoke("cancel_shutdown_job", { jobId: Number(id) });
  if (result.code !== 0) ElMessage.error(result.msg);
}
function inspect(shutdownView: string) {
  collapsed.value = true;
  void router.push({ path: "/testEnvironment", query: { shutdownView } });
}
function onDownload(event: Download) {
  if (event.stage === "Downloading" || event.stage === "Verifying") download.value = event;
  else {
    if (download.value && download.value.downloadId !== event.downloadId) return;
    download.value = undefined;
    if (event.stage === "Failed") ElMessage.error(t("message.shutdown.downloadFailed"));
  }
}

onMounted(async () => {
  const progress = await listen<ShutdownReport>("shutdown-progress", e => applyReport(e.payload));
  if (disposed) return progress();
  listeners.push(progress);
  const update = await listen<Download>("update-progress", e => onDownload(e.payload));
  if (disposed) return update();
  listeners.push(update);
  await scheduler.initialize();
  await refreshShutdown();
  const unlisten = await listen<Record<string, any>>("mcp-action", async (event) => {
    const payload = event.payload;
    if (!payload || !payload.action) return;
    if (payload.action === "openTestConfiguration" || payload.action === "openTestDraft") {
      try {
        const failure = await router.push({
          path: "/testEnvironment",
          query: payload.action === "openTestDraft"
            ? { draftRequest: payload.request_id, draftId: payload.appconfig?.draftId }
            : { openRequest: payload.request_id, profileId: payload.appconfig?.profileId },
        });
        if (!failure) return;
      } catch {
        // The caller still needs the navigation acknowledgement.
      }
      await cmdInvoke("mcp_action_result", { requestId: payload.request_id, success: false, message: "无法打开测试配置页面", code: null });
      return;
    }
    const targetPath = payload.action === "restoreBackup" ? "/backups" : "/home";
    setPendingMcpAction(payload);
    const failUnclaimed = () => {
      if (takePendingMcpAction(p => p.request_id === payload.request_id)) {
        void returnMcpResult({ requestId: payload.request_id, success: false, message: "发布页面未接收任务", code: null });
      }
    };
    // Rust alone owns the delivery deadline. A late page must still claim the request.
    try {
      if (route.path !== targetPath) await router.push(targetPath);
      if (route.path !== targetPath) return failUnclaimed();
      mittBus.emit("mcp-action", payload);
    } catch {
      failUnclaimed();
    }
  });
  if (disposed) {
    unlisten();
  } else {
    unlistenMcp = unlisten;
    void cmdInvoke("mcp_frontend_ready");
  }
  nextTick(() => {
    // 初始化窗口标题（启动时 route watch 尚未触发，标题默认不含版本号）
    other.useTitle();
    // 监听布局配'置弹窗点击打开
    mittBus.on("openSetingsDrawer", () => {
      setingsRef.value.openDrawer();
    });
    // 获取缓存中的布局配置
    if (Local.get("themeConfig")) {
      storesThemeConfig.setThemeConfig({ themeConfig: Local.get("themeConfig") });
      document.documentElement.style.cssText = Local.get("themeConfigStyle");
    }
    // 获取缓存中的全屏配置
    if (Session.get("isTagsViewCurrenFull")) {
      stores.setCurrenFullscreen(Session.get("isTagsViewCurrenFull"));
    }
  });
});
// 页面销毁时，关闭监听布局配置/i18n监听
onUnmounted(() => {
  disposed = true;
  scheduler.pause();
  listeners.forEach(fn => fn());
  window.clearInterval(poll);
  window.clearTimeout(hint);
  unlistenMcp?.();
  unlistenMcp = null;
  mittBus.off("openSetingsDrawer", () => {});
});
// 监听路由的变化，设置网站标题
watch(
  () => route.path,
  () => {
    other.useTitle();
  },
  {
    deep: true,
  }
);
</script>

<style scoped>
.shutdown-panel {
  position: fixed;
  z-index: 2000;
  inset: auto 18px 18px auto;
  width: min(420px, 90vw);
  max-height: 48vh;
  overflow: auto;
  overflow-wrap: anywhere;
  border: 1px solid var(--el-border-color);
  border-radius: 10px;
  padding: 14px;
  color: var(--el-text-color-primary);
  background: var(--el-bg-color-overlay);
  box-shadow: var(--el-box-shadow);
}
.shutdown-panel header, .shutdown-panel footer { display: flex; align-items: center; justify-content: space-between; }
.shutdown-panel p, .shutdown-panel footer { margin-top: 8px; }
.shutdown-warning { color: var(--el-color-danger); }
</style>
