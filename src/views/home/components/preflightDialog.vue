<template>
  <el-dialog v-model="dialog.visible" title="发布前预检" width="820px" append-to-body destroy-on-close>
    <div v-loading="dialog.loading" element-loading-text="正在检查...">
      <div class="preflight-toolbar">
        <div class="preflight-summary">
          <el-tag type="danger" effect="dark" round>错误 {{ report.errorCount }}</el-tag>
          <el-tag type="warning" effect="dark" round>警告 {{ report.warnCount }}</el-tag>
          <span class="preflight-duration">耗时 {{ report.durationMs }}ms</span>
        </div>
        <div class="preflight-actions">
          <el-checkbox v-model="dialog.checkRemoteService" @change="runChecks">检查远端服务是否存在</el-checkbox>
          <el-button size="small" :disabled="dialog.loading" @click="runChecks">重新检查</el-button>
        </div>
      </div>
      <el-table :data="report.items" size="small" max-height="430" border>
        <el-table-column label="级别" width="90" align="center">
          <template #default="{ row }">
            <el-tag :type="row.level === 'ok' ? 'success' : row.level === 'warn' ? 'warning' : 'danger'" effect="dark" size="small">
              {{ row.level === 'ok' ? '通过' : row.level === 'warn' ? '警告' : '错误' }}
            </el-tag>
          </template>
        </el-table-column>
        <el-table-column prop="title" label="检查项" min-width="220" show-overflow-tooltip />
        <el-table-column prop="detail" label="结果" min-width="320" show-overflow-tooltip />
      </el-table>
    </div>
    <template #footer>
      <el-button @click="dialog.visible = false">关闭</el-button>
    </template>
  </el-dialog>
</template>

<script setup lang="ts" name="preflightDialog">
import { reactive, ref } from "vue";
import { useServerDb } from "@/database/servers/index";
import { runPreflight, type PreflightReport } from "@/utils/preflight";
import type { PublishStatusMap } from "@/views/home/publishSections";

const serverDb = useServerDb();
const dialog = reactive({
  visible: false,
  loading: false,
  checkRemoteService: true,
  appconfig: null as RowAppconfigType | null,
  statusMap: undefined as PublishStatusMap | undefined,
});
const report = ref<PreflightReport>({ items: [], errorCount: 0, warnCount: 0, passed: true, durationMs: 0 });

const resolveServer = async (serverId: number): Promise<RowServerType | null> => {
  const result = await serverDb.getServerById(serverId);
  return result.code === 0 && result.data.data?.id ? result.data.data : null;
};

const runChecks = async () => {
  if (!dialog.appconfig) return;
  dialog.loading = true;
  try {
    report.value = await runPreflight({
      appconfig: dialog.appconfig,
      resolveServer,
      checkRemoteService: dialog.checkRemoteService,
      checkMsBuild: true,
      statusMap: dialog.statusMap,
    });
  } finally {
    dialog.loading = false;
  }
};

const openDialog = async (appconfig: RowAppconfigType, statusMap?: PublishStatusMap) => {
  dialog.appconfig = appconfig;
  dialog.statusMap = statusMap;
  dialog.visible = true;
  await runChecks();
};

defineExpose({ openDialog, runChecks });
</script>

<style scoped lang="scss">
.preflight-toolbar { display: flex; align-items: center; justify-content: space-between; margin-bottom: 12px; gap: 10px; flex-wrap: wrap; }
.preflight-summary { display: flex; align-items: center; gap: 8px; }
.preflight-duration { font-size: 12px; color: var(--el-text-color-secondary); }
.preflight-actions { display: flex; align-items: center; gap: 12px; }
</style>
