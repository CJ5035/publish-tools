<template>
  <div class="deploy-task-container layout-padding">
    <el-card shadow="hover" class="mb15">
      <el-row :gutter="15">
        <el-col :span="6"><el-input v-model="query.projectName" placeholder="请输入项目名称" clearable /></el-col>
        <el-col :span="5">
          <el-select v-model="query.environment" placeholder="请选择环境" clearable>
            <el-option label="Dev" :value="1" /><el-option label="Uat" :value="2" />
            <el-option label="Pro" :value="3" /><el-option label="Other" :value="4" />
          </el-select>
        </el-col>
        <el-col :span="5">
          <el-select v-model="query.status" placeholder="请选择状态" clearable>
            <el-option label="成功" value="success" /><el-option label="部分成功" value="partial" />
            <el-option label="失败" value="failed" /><el-option label="执行中" value="running" />
          </el-select>
        </el-col>
        <el-col :span="8">
          <el-button type="primary" @click="onSearch">查询</el-button>
          <el-button @click="onReset">重置</el-button>
        </el-col>
      </el-row>
    </el-card>
    <el-card shadow="hover" class="layout-padding-auto">
      <template #header>
        <el-button type="danger" :disabled="selectedIds.length === 0" @click="onBatchDelete">批量删除</el-button>
      </template>
      <el-table :data="rows" v-loading="loading" @selection-change="(s: RowDeployTaskType[]) => selectedIds = s.map(r => r.id!).filter(Boolean)">
        <el-table-column type="selection" width="48" />
        <el-table-column prop="projectName" label="项目名称" min-width="150" show-overflow-tooltip />
        <el-table-column label="环境" width="80"><template #default="{ row }">{{ displayEnvironment(Number(row.environment)) }}</template></el-table-column>
        <el-table-column label="触发" width="90"><template #default="{ row }">{{ displayTriggerType(row.triggerType) }}</template></el-table-column>
        <el-table-column prop="status" label="状态" width="95">
          <template #default="{ row }">
            <el-tag :type="row.status === 'success' ? 'success' : row.status === 'failed' ? 'danger' : 'warning'" size="small">{{ displayTaskStatus(row.status) }}</el-tag>
          </template>
        </el-table-column>
        <el-table-column prop="startTime" label="开始时间" width="170" />
        <el-table-column prop="endTime" label="结束时间" width="170" />
        <el-table-column prop="rollbackTime" label="回滚时间" width="170" />
        <el-table-column label="操作" width="160" fixed="right">
          <template #default="{ row }">
            <el-button size="small" text type="primary" @click="onOpenDetail(row)">详情</el-button>
            <el-button size="small" text type="warning" :disabled="!row.backupId" @click="onRollback(row)">回滚</el-button>
          </template>
        </el-table-column>
      </el-table>
      <el-pagination
        class="mt15"
        v-model:current-page="page"
        v-model:page-size="pageSize"
        background
        :total="total"
        layout="total, sizes, prev, pager, next, jumper"
        @size-change="onHandleSizeChange"
        @current-change="onHandleCurrentChange"
      />
    </el-card>

    <el-drawer v-model="detailDrawer.visible" title="发布实例明细" size="65%">
      <el-table :data="detailDrawer.items" size="small" border>
        <el-table-column prop="serviceName" label="服务" width="130" />
        <el-table-column prop="serverName" label="服务器" width="130" />
        <el-table-column prop="serverIdentity" label="服务标识" min-width="150" show-overflow-tooltip />
        <el-table-column prop="step" label="阶段" width="85" />
        <el-table-column prop="status" label="状态" width="85" />
        <el-table-column prop="errorMessage" label="错误信息" min-width="200" show-overflow-tooltip />
      </el-table>
    </el-drawer>
    <restore-dialog ref="restoreDialogRef" @restored="onRestored" @closed="pendingRollback = null" />
  </div>
</template>

<script setup lang="ts" name="deployTask">
import { reactive, ref, onMounted, onActivated } from "vue";
import { ElMessage, ElMessageBox } from "element-plus";
import { useDeployTaskDb } from "@/database/deployTask/index";
import { useBackupDb } from "@/database/backups/index";
import { displayEnvironment } from "@/utils/other";
import RestoreDialog from "@/views/backups/components/restoreDialog.vue";

const deployTaskDb = useDeployTaskDb();
const backupDb = useBackupDb();

const restoreDialogRef = ref<InstanceType<typeof RestoreDialog>>();
const loading = ref(false);
const rows = ref<RowDeployTaskType[]>([]);
const total = ref(0);
const page = ref(1);
const pageSize = ref(20);
const selectedIds = ref<number[]>([]);
const pendingRollback = ref<{ taskId: number; backupId: number } | null>(null);
const query = reactive({ projectName: "", environment: null as number | null, status: "" });
const detailDrawer = reactive({ visible: false, items: [] as RowDeployTaskDetailType[] });

const displayTriggerType = (type?: string) =>
  type === "scheduled" ? "定时" : type === "mcp" ? "MCP" : "手动";
const displayTaskStatus = (status?: string) =>
  status === "success" ? "成功" : status === "partial" ? "部分成功" : status === "failed" ? "失败" : "执行中";

const loadData = async () => {
  loading.value = true;
  try {
    const res = await deployTaskDb.getTaskPage({
      ...query,
      skipCount: (page.value - 1) * pageSize.value,
      maxResultCount: pageSize.value,
    });
    if (res.code !== 0) {
      ElMessage.error(res.msg);
      return;
    }
    rows.value = res.data.data;
    total.value = res.data.total;
  } finally {
    loading.value = false;
  }
};
const onSearch = () => { page.value = 1; void loadData(); };
const onReset = () => { query.projectName = ""; query.environment = null; query.status = ""; onSearch(); };
const onHandleSizeChange = (val: number) => { pageSize.value = val; page.value = 1; void loadData(); };
const onHandleCurrentChange = (val: number) => { page.value = val; void loadData(); };
const onOpenDetail = async (row: RowDeployTaskType) => {
  const res = await deployTaskDb.getDetailsByTaskId(row.id!);
  detailDrawer.items = res.code === 0 ? res.data : [];
  detailDrawer.visible = true;
};
const onBatchDelete = async () => {
  try {
    await ElMessageBox.confirm(`确认删除选中的 ${selectedIds.value.length} 条记录？`, "提示", { type: "warning" });
  } catch {
    return;
  }
  const r = await deployTaskDb.deleteTasksByIds(selectedIds.value);
  if (r.code !== 0) return ElMessage.error(r.msg);
  selectedIds.value = [];
  ElMessage.success("删除成功");
  await loadData();
};
const onRollback = async (row: RowDeployTaskType) => {
  if (!row.backupId) return ElMessage.warning("未关联发布前备份，无法回滚");
  const bk = await backupDb.getBackupById(row.backupId);
  if (bk.code !== 0 || !bk.data) return ElMessage.error(bk.msg || "关联的备份记录不存在");
  try {
    await ElMessageBox.confirm(`确认回滚「${row.projectName}」到 ${row.startTime} 发布前备份？`, "一键回滚", { type: "warning" });
  } catch {
    return;
  }
  pendingRollback.value = row.id ? { taskId: row.id, backupId: row.backupId } : null;
  restoreDialogRef.value?.openDialog(bk.data);
};
const onRestored = async (payload: { backupId: number | null; success: boolean }) => {
  if (!pendingRollback.value || payload.backupId !== pendingRollback.value.backupId) return;
  if (payload.success) {
    const r = await deployTaskDb.recordRollback(pendingRollback.value.taskId, "台账一键回滚");
    if (r.code !== 0) ElMessage.error(r.msg || "记录回滚状态失败");
    pendingRollback.value = null;
    await loadData();
  }
};

let skipFirstActivated = true;
onMounted(() => {
  void loadData();
});
onActivated(() => {
  if (skipFirstActivated) {
    skipFirstActivated = false;
    return;
  }
  void loadData();
});
</script>

<style scoped lang="scss">
.deploy-task-container {
  :deep(.el-card__body) {
    display: flex;
    flex-direction: column;
    flex: 1;
    overflow: auto;
    .el-table {
      flex: 1;
    }
  }
}
</style>
