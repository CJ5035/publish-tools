<template>
  <div class="publish-container layout-padding">
    <el-row :gutter="15" class="publish-card-box mb15">
      <el-col v-for="(fun, index) in visibleFunModule" :key="fun.title" :class="{
        'publish-media publish-media-lg': fun.origIndex > 1,
        'publish-media-sm': fun.origIndex === 1,
      }" class="publish-fun-col">
        <div class="publish-card-item flex"
          v-loading="fun.loading && !(fun.title === '一键发布' || fun.title === '手动发布')"
          :element-loading-text="fun.loadingText"
          @click="onFunModuleHandle(index)">
          <template v-if="fun.loading && (fun.title === '一键发布' || fun.title === '手动发布')">
            <div class="publish-controls" @click.stop>
              <el-button type="warning" plain :icon="VideoPause"
                v-if="!manualCtx?.signal.paused"
                @click="onPausePublish">暂停</el-button>
              <el-button type="success" plain :icon="VideoPlay"
                v-if="manualCtx?.signal.paused"
                @click="onResumePublish">继续</el-button>
              <el-button type="danger" plain :icon="Close"
                @click="onStopPublish">停止</el-button>
            </div>
          </template>
          <template v-else>
            <div class="flex-margin flex w100">
              <div class="flex-auto">
                <div class="card-item-title">{{ fun.title }}</div>
              </div>
              <div class="publish-card-item-icon flex" :style="{ background: `var(${fun.iconBgColor})` }">
                <svg-icon class="flex-margin" :size="32" :name="fun.iconFont" :class="fun.iconFont"
                  :color="`var(${fun.iconColor})`" />
              </div>
            </div>
          </template>
        </div>
      </el-col>
    </el-row>
    <el-row :gutter="15" class="publish-card-config">
      <el-col :xs="24" :sm="12" :md="12" :lg="12" :xl="12" class="publish-media">
        <div class="publish-card-item">
          <div class="card-item-box">
            <div class="card-title">
              <el-row>
                <el-col :span="12">
                  <span>发布信息</span>
                  <el-badge v-if="schedulerStore.runningCount > 0" :value="schedulerStore.runningCount"
                    class="ml5"><span class="t-cursor-pointer" title="查看定时任务"
                      @click="router.push('/schedule')">⏱ 定时任务</span></el-badge>
                </el-col>
                <el-col :span="12">
                  <div class="item-btn-box">
                    <el-button size="small" title="生成SMOM发布文件" text :disabled="uiLocked" @click="onGeneratePublish">
                      <svg-icon :size="32" color="#606266" title="生成SMOM发布文件" name="smom-icon smom-icon-shengchengqi" />
                    </el-button>
                    <el-button title="修改应用配置" size="small" text :icon="EditPen" :disabled="uiLocked ||
                      state.publishData.appconfigData.id == null ||
                      state.publishData.appconfigData.id <= 0
                      " @click="onOpenAppConfig"></el-button>
                    <el-button title="发布前预检" size="small" text :icon="CircleCheck"
                       :disabled="uiLocked || showEmptyAppConfig || !state.publishData.appconfigData.id"
                       @click="onOpenPreflight"></el-button>
                     <el-button title="获取最新代码" size="small" text :icon="Download"
                       :disabled="uiLocked || showEmptyAppConfig || !state.publishData.appconfigData.id"
                       @click="onPullLatestCode"></el-button>
                     <el-button title="刷新|重置" size="small" text :icon="Refresh"
                      :disabled="uiLocked"
                      @click="getProjectDefault({ keepCurrentEnvironment: true })"></el-button>
                  </div>
                </el-col>
              </el-row>
            </div>
            <div class="card-item-content">
              <el-row>
                <el-col :span="24">
                  <el-select filterable placeholder="请选择要发布的项目" size="default" v-model="state.publishData.projectId"
                    class="mb15" :disabled="uiLocked" @change="onProjectChange">
                    <el-option v-for="project in projectList" :key="project.id" :label="project.name"
                      :value="project.id" />
                  </el-select>
                </el-col>
              </el-row>

              <div class="card-item-env" v-if="envOptions.length > 0">
                <el-radio-group size="default" @change="onEnvironmentChange" v-model="state.publishData.environment"
                  :disabled="uiLocked">
                  <el-radio v-for="env in envOptions" :key="env.value" border :value="env.value">{{ env.label }}</el-radio>
                </el-radio-group>
              </div>

              <section v-if="state.publishData.appconfigData.id && !showEmptyAppConfig" class="assembly-range">
                <div class="assembly-range-header">
                  <span>程序集范围</span>
                  <span v-if="!rangeEditing && rangeSaved" role="status">已保存</span>
                  <button v-if="!rangeEditing" ref="rangeEditButtonRef" type="button" :disabled="uiLocked"
                    @click="openRangeEditor">编辑</button>
                </div>
                <el-tooltip v-if="!rangeEditing" :content="rangeFullText" placement="top" :show-after="400">
                  <button type="button" class="assembly-range-summary" aria-label="编辑程序集范围" :disabled="uiLocked"
                    @click="openRangeEditor">
                    <span class="range-mode-tag">{{ state.publishData.appconfigData.dllMode || '未配置' }}</span>
                    <span class="range-summary-text">{{ rangeDisplayText }}</span>
                  </button>
                </el-tooltip>
                <div v-else class="assembly-range-editor">
                  <div class="assembly-range-mode-row">
                    <label for="publish-range-mode">获取方式</label>
                    <el-select id="publish-range-mode" ref="rangeModeSelectRef" v-model="rangeDraft.mode"
                      class="assembly-range-mode" :disabled="uiLocked" @change="onInlineDllModeChange">
                      <el-option v-for="mode in DLL_MODE_OPTIONS" :key="mode" :label="mode" :value="mode" />
                    </el-select>
                  </div>
                  <div class="assembly-range-value">
                    <el-input v-if="rangeDraft.mode === 'DLL名称'" v-model="inlineDllNameText" type="textarea"
                      :autosize="{ minRows: 2, maxRows: 5 }" :disabled="rangeSaving" aria-label="DLL 名称或匹配规则"
                      placeholder="每行一个，支持 *、? 通配符和顿号分隔" />
                    <template v-else-if="rangeDraft.mode === '日期范围'">
                      <el-date-picker v-model="inlineDllModeDate" type="datetimerange" :default-time="DLL_MODE_DEFAULT_TIME"
                        range-separator="~" start-placeholder="起始日期" end-placeholder="截止日期" :disabled="rangeSaving" />
                      <div class="range-date-preview">
                        <template v-if="rangeDatePreview.length === 2">
                          <div>起始：{{ rangeDatePreview[0] }}</div>
                          <div>截止：{{ rangeDatePreview[1] }}</div>
                        </template>
                        <span v-else>请选择完整的起止日期</span>
                      </div>
                    </template>
                    <template v-else-if="rangeDraft.mode === 'TFS' || rangeDraft.mode === 'Git'">
                      <div class="assembly-range-hint">
                        {{ rangeDraft.mode === state.publishData.appconfigData.dllMode ? rangeFullText : '在详情配置中调整条件' }}
                      </div>
                      <el-button size="small" link type="primary" :disabled="rangeSaving"
                        @click="onOpenAppConfig(rangeDraft.mode)">详情配置</el-button>
                    </template>
                    <span v-else class="assembly-range-hint">{{ rangeDraftSummary }}</span>
                  </div>
                  <div class="assembly-range-footer">
                    <span v-if="rangeDraft.mode === 'DLL名称'" class="assembly-range-hint">支持多行、顿号和通配符</span>
                    <div class="assembly-range-actions">
                      <el-button size="small" :disabled="rangeSaving" @click="finishRangeEditor('cancel')">取消</el-button>
                      <el-button v-if="rangeDraft.mode !== 'TFS' && rangeDraft.mode !== 'Git'" size="small"
                        type="primary" :loading="rangeSaving" @click="finishRangeEditor('save')">保存</el-button>
                    </div>
                  </div>
                </div>
              </section>

              <el-collapse v-model="activeBaseConfig" class="base-config-collapse">
                <el-collapse-item name="base">
                  <template #title>
                    <span class="base-config-title">
                      <span>基础配置</span>
                      <span class="base-config-title-summary">{{ baseConfigSummary }}</span>
                    </span>
                  </template>
                  <div class="base-config-fields">
                    <div v-if="hasRangeMode" class="base-config-field">
                      <span class="field-label">获取模式</span>
                      <el-select v-model="state.publishData.appconfigData.buildMode" :disabled="uiLocked"
                        size="default" @change="onFetchConfigChange('获取模式')">
                        <el-option label="Debug" value="Debug" />
                        <el-option label="Release" value="Release" />
                      </el-select>
                    </div>

                    <div v-if="hasMsBuildConfig" class="base-config-field">
                      <span class="field-label">发布前备份</span>
                      <el-switch v-model="state.publishData.appconfigData.configItems.isBackup" :active-value="1"
                        :inactive-value="0" :disabled="uiLocked" inline-prompt
                        active-text="开启" inactive-text="关闭" size="default" />
                    </div>

                    <div class="base-config-field is-full">
                      <span class="field-label">程序集输出路径</span>
                      <el-tooltip v-if="state.publishData.assemblyOutPath" :content="state.publishData.assemblyOutPath" placement="top">
                        <button type="button" class="base-config-path is-link" title="打开程序集输出路径"
                          @click="onOpenAssemblyOutPath(state.publishData.assemblyOutPath)">
                          {{ state.publishData.assemblyOutPath }}
                        </button>
                      </el-tooltip>
                      <span v-else class="base-config-path">使用默认输出目录</span>
                    </div>

                    <template v-if="hasMsBuildConfig">
                      <div class="base-config-field is-full">
                        <span class="field-label">MsBuild 路径</span>
                        <el-tooltip :content="state.publishData.appconfigData.msBuildPath" placement="top">
                          <span class="base-config-path">{{ state.publishData.appconfigData.msBuildPath }}</span>
                        </el-tooltip>
                      </div>

                      <div class="base-config-field">
                        <span class="field-label">强制重新生成</span>
                        <span>{{ state.publishData.appconfigData.configItems.isRebuild == 1 ? "是" : "否" }}</span>
                      </div>

                      <div class="base-config-field">
                        <span class="field-label">备份目录</span>
                        <el-tooltip v-if="state.publishData.appconfigData.configItems.backupBasePath"
                          :content="state.publishData.appconfigData.configItems.backupBasePath" placement="top">
                          <span class="base-config-path">{{ state.publishData.appconfigData.configItems.backupBasePath }}</span>
                        </el-tooltip>
                        <span v-else class="base-config-path">未设置</span>
                      </div>
                    </template>

                    <div v-if="hasRangeMode" v-show="showVersionLogConfig" class="base-config-field">
                      <span class="field-label">生成发布日志</span>
                      <el-switch v-model="generatePublishLog.isEnable" :active-value="true" :inactive-value="false"
                        :disabled="uiLocked" inline-prompt active-text="开启"
                        inactive-text="关闭" size="default" />
                    </div>

                    <div v-if="hasRangeMode" v-show="showVersionLogConfig && generatePublishLog.isEnable" class="base-config-field">
                      <span class="field-label">生成方式</span>
                      <el-select v-model="generatePublishLog.type" :disabled="uiLocked" placeholder="请选择生成方式" size="default">
                        <el-option label="默认" value="默认" />
                        <el-option label="仅发布内容" value="仅发布内容" />
                        <el-option label="按日期" value="按日期" />
                        <el-option label="按用户" value="按用户" />
                      </el-select>
                    </div>

                    <div v-if="hasRangeMode"
                      v-show="showVersionLogConfig && generatePublishLog.isEnable && generatePublishLog.type !== '仅发布内容'"
                      class="base-config-field is-full">
                      <span class="field-label">生成信息（包含）</span>
                      <div class="base-config-checks">
                        <el-checkbox v-model="generatePublishLog.displayPublishField.isChangeSet" :disabled="uiLocked" size="default" label="变更集" />
                        <el-checkbox v-model="generatePublishLog.displayPublishField.isDateTime" :disabled="uiLocked" size="default" label="日期" />
                        <el-checkbox v-model="generatePublishLog.displayPublishField.isUser" :disabled="uiLocked" size="default" label="用户" />
                        <el-checkbox v-model="generatePublishLog.displayPublishField.isDll" :disabled="uiLocked" size="default" label="DLL" />
                      </div>
                    </div>
                  </div>
                </el-collapse-item>
              </el-collapse>

              <div class="section-toolbar">
	                <span class="section-toolbar-count">服务范围：<b>{{ publishCount }}</b> / {{ APP_TYPE_ORDER.length }} 个服务</span>
                <div class="section-toolbar-actions">
                  <el-button size="small" text :disabled="uiLocked" @click="selectAllSections(true)">全选</el-button>
                  <el-button size="small" text :disabled="uiLocked" @click="selectAllSections(false)">全不选</el-button>
                  <el-button size="small" type="danger" plain :disabled="uiLocked || removableCount === 0" @click="onRemoveChecked">
                    移除({{ removableCount }})
                  </el-button>
                  <el-button size="small" type="success" plain :disabled="uiLocked || restorableCount === 0" @click="onRestoreChecked">
                    恢复({{ restorableCount }})
                  </el-button>
                </div>
              </div>

              <el-collapse v-model="activeSections" class="app-sections-collapse">
                <el-collapse-item v-for="section in appSections" :key="section.key" :name="section.key"
                  :disabled="section.status === 'removed'">
                  <template #title>
                    <div class="app-section-title" :class="{ 'is-removed': section.status === 'removed' }" @click.stop>
                      <el-checkbox :model-value="selectedKeys[section.key]" :disabled="uiLocked"
                        @change="(val: any) => (selectedKeys[section.key] = Boolean(val))" @click.stop></el-checkbox>
                      <el-tag :type="section.tagType" size="small" effect="dark">{{ section.name }}</el-tag>
                      <span class="app-section-summary">{{ section.summary }}</span>
                      <el-tag :type="sectionBadgeType(section.status)" size="small">{{ sectionBadgeText(section) }}</el-tag>
                    </div>
                  </template>
                  <div class="app-section-body">
                    <div class="app-section-row">
                      <span class="app-section-label">客户端生成路径</span>
                      <a class="t-link-path" href="javascript:void(0);" title="打开客户端生成路径"
                        @click="onOpenClientPath(section.clientPath)">{{ section.clientPath }}</a>
                    </div>
                    <template v-if="section.kind === 'wpf' && section.wpf">
                      <div class="app-section-row">
                        <span class="app-section-label">生成的目录</span>
                        <span>{{ section.wpf.generateDirs.join("、") || "-" }}</span>
                      </div>
                      <div class="app-section-row">
                        <span class="app-section-label">是否打包(压缩)</span>
                        <span>{{ section.wpf.isCompress ? "是" : "否" }}</span>
                      </div>
                      <div class="app-section-row" v-if="section.wpf.isCompress">
                        <span class="app-section-label">打包(压缩)文件</span>
                        <span>{{ section.wpf.compressFiles.join("、") || "-" }}</span>
                      </div>
                      <div class="app-section-row">
                        <span class="app-section-label">应用服务器</span>
                        <span>{{ section.wpf.serverName || "-" }}</span>
                      </div>
                      <div class="app-section-row">
                        <span class="app-section-label">服务端发布路径</span>
                        <span>{{ section.wpf.serverPath || "-" }}</span>
                      </div>
                    </template>
                    <template v-else>
                      <div v-for="server in section.servers" :key="server.name" class="app-section-server">
                        <div class="app-section-server-name">🖥 {{ server.name }}</div>
                        <div v-for="p in server.paths" :key="p.identity + p.path" class="app-section-path">
                          <el-tag size="small" type="info" effect="plain" class="app-section-identity">{{ p.identity || "-" }}</el-tag>
                          <el-tooltip :content="p.path" placement="top" :disabled="!p.path">
                            <span class="app-section-path-text">{{ p.path || "-" }}</span>
                          </el-tooltip>
                        </div>
                      </div>
                    </template>
                  </div>
                </el-collapse-item>
              </el-collapse>

              <el-empty v-if="!state.publishData.projectId" description="请先选择要发布的项目" :image-size="150" />
              <el-empty v-else-if="availableEnvironments.length > 0" description="无应用配置信息."
                v-show="showEmptyAppConfig" :image-size="150" />
              <el-empty v-else description="该项目尚未配置任何发布环境" :image-size="150">
                <el-button type="primary" @click="router.push('/wizard')">打开配置向导</el-button>
                <el-button @click="router.push('/appconfig')">前往应用配置</el-button>
              </el-empty>
            </div>
          </div>
        </div>
      </el-col>
      <el-col :xs="24" :sm="12" :md="12" :lg="12" :xl="12">
        <div class="publish-card-item">
          <div class="card-item-box">
            <div class="card-title">
              <el-row>
                <el-col :span="12">日志信息</el-col>
                <el-col :span="12">
                  <div class="item-btn-box">
                    <el-button title="清空日志" size="small" text :icon="CircleClose" :disabled="uiLocked" @click="onRemoveLogs"></el-button>
                  </div>
                </el-col>
              </el-row>
            </div>
            <div class="log-toolbar" v-if="logPrintInfo.length > 0">
              <el-button size="small" :disabled="uiLocked" @click="copyLogs">复制日志</el-button>
            </div>
            <div v-if="latestWpfArchive" class="wpf-archive-toolbar">
              <el-alert
                v-if="['failed', 'needsAttention', 'inProgress'].includes(latestWpfArchive.status)"
                :title="`WpfClient 批次 ${latestWpfArchive.runId}：${wpfArchiveStatusText(latestWpfArchive.status)}`"
                :type="latestWpfArchive.status === 'needsAttention' ? 'error' : 'warning'"
                :closable="false"
                show-icon>
                <template #default>
                  <span>归档目录：{{ latestWpfArchive.archiveDir }}</span>
                  <span v-if="latestWpfArchive.status === 'needsAttention' && latestWpfArchive.recoveryPaths.length">
                    ；先恢复：{{ latestWpfArchive.recoveryPaths.join('、') }}，不要继续上传
                  </span>
                </template>
              </el-alert>
              <div class="wpf-archive-actions">
                <el-button size="small" type="primary" plain @click="openWpfArchiveDialog">查看 WpfClient 发布包与恢复说明</el-button>
                <el-button size="small" @click="openWpfArchivePath(latestWpfArchive.archiveDir)">打开本次发布包目录</el-button>
              </div>
            </div>
            <div ref="logContentRef" class="card-item-content log-content" @scroll="onLogScroll">
              <p v-for="log in logPrintInfo" :class="log.type">
                {{ log.content.value }}
                <el-text :type="log.content.uploadFile.currNumber >=
                  log.content.uploadFile.totalNumber
                  ? 'primary'
                  : 'warning'
                  " size="small" v-if="log.content.uploadFile && log.content.uploadFile.totalNumber > 0">{{
                    log.content.uploadFile.prefix
                  }}{{ log.content.uploadFile.currNumber }}/{{
                    log.content.uploadFile.totalNumber
                  }}
                  个文件。</el-text>
              </p>
            </div>
          </div>
        </div>
      </el-col>
    </el-row>
    <appconfig-dialog ref="appconfigDialogRef" @environment-change="onAppConfigEnvChange" @refresh="getPublishAppconfigs()" />
    <generate-publish-dialog @exec-application-assembly="onExecApplicationAssembly"
      @exec-done="onExecDone" @refresh="getPublishAppconfigs()" ref="generatePublishDialogRef" />
    <scheduled-publish-dialog ref="scheduledPublishDialogRef" @refresh="getPublishAppconfigs()" />
    <publish-confirm-dialog ref="publishConfirmDialogRef" />
    <preflight-dialog ref="preflightDialogRef" />
    <el-dialog v-model="wpfArchiveDialogVisible" title="WpfClient 发布包与人工恢复" width="min(1040px, 96vw)" destroy-on-close>
      <el-empty v-if="wpfArchiveRuns.length === 0" description="当前服务器路径下没有本地归档批次" />
      <template v-else>
        <el-table :data="wpfArchiveRuns" size="small" max-height="220" highlight-current-row @row-click="selectWpfArchiveRun">
          <el-table-column prop="runId" label="批次" min-width="180" />
          <el-table-column label="状态" width="130">
            <template #default="{ row }"><el-tag :type="wpfArchiveStatusTag(row.status)">{{ wpfArchiveStatusText(row.status) }}</el-tag></template>
          </el-table-column>
          <el-table-column label="时间" min-width="170">
            <template #default="{ row }">{{ new Date(row.finishedAt ?? row.updatedAt).toLocaleString() }}</template>
          </el-table-column>
          <el-table-column label="固定保留" width="100">
            <template #default="{ row }">{{ row.pinned ? '是' : '否' }}</template>
          </el-table-column>
        </el-table>
        <template v-if="selectedWpfArchiveRun">
          <div class="wpf-archive-detail">
            <div><strong>归档目录：</strong>{{ selectedWpfArchiveRun.archiveDir }}</div>
            <div><strong>远程目标：</strong>{{ selectedWpfArchiveRun.remotePath }}</div>
            <div v-if="selectedWpfArchiveRun.status === 'needsAttention'" class="wpf-archive-recovery-warning">
              先检查并恢复以下远程文件，然后再处理后续发布；不要直接继续上传：{{ selectedWpfArchiveRun.recoveryPaths.join('、') || '请检查远程发布锁和恢复路径' }}
            </div>
            <div class="wpf-archive-actions">
              <el-button size="small" @click="openWpfArchivePath(selectedWpfArchiveRun.archiveDir)">打开批次目录</el-button>
              <el-button size="small" @click="openWpfArchivePath(`${selectedWpfArchiveRun.archiveDir}/previous`)">打开 previous/</el-button>
              <el-button size="small" @click="openWpfArchivePath(`${selectedWpfArchiveRun.archiveDir}/candidate`)">打开 candidate/</el-button>
              <el-button size="small" type="primary" plain @click="toggleWpfArchivePin(selectedWpfArchiveRun)">
                {{ selectedWpfArchiveRun.pinned ? '取消固定' : '固定保留' }}
              </el-button>
            </div>
            <h4>previous/（旧版本）</h4>
            <el-table :data="previousWpfArchiveFiles" size="small" max-height="200">
              <el-table-column prop="fileName" label="文件" width="180" />
              <el-table-column prop="remotePath" label="正式远程路径" min-width="260" />
              <el-table-column prop="sha256" label="SHA-256" min-width="360" />
            </el-table>
            <h4>candidate/（本次候选版本）</h4>
            <el-table :data="candidateWpfArchiveFiles" size="small" max-height="200">
              <el-table-column prop="fileName" label="文件" width="180" />
              <el-table-column prop="remotePath" label="正式远程路径" min-width="260" />
              <el-table-column prop="sha256" label="SHA-256" min-width="360" />
            </el-table>
            <el-alert type="info" :closable="false" title="人工完成本次发布">
              <template #default>上传 candidate/ 下全部 ZIP，逐个核对 SHA-256，最后上传 candidate/Manifest.xml。</template>
            </el-alert>
            <el-alert type="warning" :closable="false" title="人工回退到旧版本">
              <template #default>上传 previous/ 下对应的全部旧 ZIP，逐个核对 SHA-256，最后上传 previous/Manifest.xml。</template>
            </el-alert>
          </div>
        </template>
      </template>
    </el-dialog>
  </div>
</template>

<script setup lang="ts" name="home">
import { matchesStop } from "@/utils/workspaceLease";
import { withPublishWorkspace } from "@/composables/usePublishFlow";
import {
  reactive,
  ref,
  computed,
  onBeforeMount,
  onMounted,
  onUnmounted,
  onActivated,
  onDeactivated,
  defineAsyncComponent,
  nextTick,
  type Ref,
} from "vue";
import { ElMessage, ElMessageBox } from "element-plus";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { Refresh, CircleClose, EditPen, VideoPause, VideoPlay, Close, CircleCheck, Download } from "@element-plus/icons-vue";
import { useRouter } from "vue-router";
import { useProjectDb } from "@/database/project/index";
import { useAppconfigDb } from "@/database/appconfig/index";
import {
  getDefaultSubObject,
  removeSlash,
} from "@/utils/other";
import { cmdInvoke } from "@/utils/command";
import { createLogStore } from "./publishLogStore";
import commonFunction from "@/utils/commonFunction";
import mittBus from "@/utils/mitt";
import { useSettingsDb } from "@/database/settings/index";
import { loadPublishSettings } from "@/utils/publishSettings";
import { safeJsonParse } from "@/utils/safeJsonParse";
import { pullLatestCode } from "@/utils/sourceControl";
import { claimMcpAction, returnMcpResult, takePendingMcpAction, getLastErrorLog } from "@/utils/mcpPending";
import { normalizeWpfClientServer } from "@/utils/wpfClientConfig";
import {
  buildAppSections,
  filterAppconfigForDialog,
  APP_TYPE_ORDER,
  type AppSection as AppSectionLike,
  type AppTypeKey,
  type PublishStatusMap,
} from "./publishSections";
import {
  oneClickPublishing,
  projectPublish,
  buildProjects,
  getApplicationAssemblys,
  validateTfsLocalPath,
  initLogs,
  resolveAssemblyOutPath,
} from "@/composables/usePublishFlow";
import {
  createPublishSignal,
  createStatusCtl,
  cloneAppconfig,
  createGeneratePublishLogState,
  type PublishContext,
} from "@/composables/publishFlowSupport";
import { usePublishSchedulerStore } from "@/stores/publishScheduler";
import { serializeDllModeDateRange, deserializeDllModeDateRange } from "@/utils/dllModeValue";
import { DEFAULT_DATE_TIME_START, DEFAULT_DATE_TIME_END } from "@/utils/formatTime";
import type { RunInfo } from "@/types/wpfRelease";
import { wpfListArchiveRuns, wpfPinArchiveRun } from "@/utils/wpfReleaseArtifacts";

const SvgIcon = defineAsyncComponent(() => import("@/components/svgIcon/index.vue"));

// 引入应用配置数据库
const projectDb = useProjectDb();
const appconfigDb = useAppconfigDb();
// 全局定时发布调度器（App 挂载即启动；首页仅消费角标状态，不再持有页面级定时逻辑）
const schedulerStore = usePublishSchedulerStore();
const settingsDb = useSettingsDb();
const oneClickEnabled = ref(0); // 0 关 / 1 开

const reloadSettings = async () => {
  const r = await settingsDb.getSettings();
  if (r.code === 0 && r.data) oneClickEnabled.value = r.data.oneClickPublishEnabled;
  // 同步刷新 publishSettings 缓存（供调用点 getRetryArgs 使用）
  await loadPublishSettings();
};

// 引入组件
const appconfigDialogRef = ref();
const generatePublishDialogRef = ref();
const scheduledPublishDialogRef = ref();
const publishConfirmDialogRef = ref();
const preflightDialogRef = ref();
const AppconfigDialog = defineAsyncComponent(
  () => import("@/views/appconfig/components/appconfigDialog.vue")
);
const GeneratePublishDialog = defineAsyncComponent(
  () => import("@/views/home/components/generatePublishDialog.vue")
);
const ScheduledPublishDialog = defineAsyncComponent(
  () => import("@/views/home/components/scheduledPublishDialog.vue")
);
const PreflightDialog = defineAsyncComponent(
  () => import("./components/preflightDialog.vue")
);
const PublishConfirmDialog = defineAsyncComponent(
  () => import("./components/publishConfirmDialog.vue")
);

// 定义变量内容
const projectList = ref<RowProjectType[]>();
const isRefreshingProjectDefault = ref(false);
const showEmptyAppConfig = ref(false);
const basicConfigSaving = ref(false);
const configDialogOpening = ref(false);
const configLoadCount = ref(0);
const pullingCode = ref(false);
const mcpRunning = ref(false);
let projectDefaultPromise: Promise<void> | null = null;
let configLoadSequence = 0;
// 环境显隐：仅展示当前项目已配置的环境（探测结果复用，替代 onProjectChange/getProjectDefault 里的重复循环）
const ENV_LABELS: ReadonlyArray<{ value: number; label: string }> = [
  { value: 1, label: "Dev" },
  { value: 2, label: "Uat" },
  { value: 3, label: "Pro" },
  { value: 4, label: "Other" },
];
const availableEnvironments = ref<number[]>([]);
const envOptions = computed(() => ENV_LABELS.filter((e) => availableEnvironments.value.includes(e.value)));

const queryAvailableEnvironments = async (projectId: number): Promise<number[]> => {
  const envs: number[] = [];
  for (let env = 1; env <= 4; env++) {
    const result = await appconfigDb.getPublishAppconfigs(projectId, env);
    if (result.code === 0 && result.data.data && result.data.data.id) envs.push(env);
  }
  return envs;
};
const router = useRouter();
// 应用类型发布状态徽标（失败续发语义：published 跳过；重置收口在 getPublishAppconfigs）
const publishStatus = reactive<PublishStatusMap>({
  webApiHost: "pending",
  webClient: "pending",
  scheduleServer: "pending",
  wpfClient: "pending",
  spcMonitor: "pending",
});
const publishedAt = reactive<Record<AppTypeKey, string>>({
  webApiHost: "",
  webClient: "",
  scheduleServer: "",
  wpfClient: "",
  spcMonitor: "",
});
// 手动运行上下文：一次发布持有一份；徽标状态直接绑定页面既有的 publishStatus/publishedAt（保持第一批交互不变）
// （显式标注 Ref<PublishContext | null>：规避 ref() 对 logger.logs 的 UnwrapRef 深解包误报，同时保留深响应式供模板按钮联动）
const manualCtx: Ref<PublishContext | null> = ref(null);

const buildManualCtx = async (): Promise<PublishContext> => {
  const ctx: PublishContext = {
    projectId: state.publishData.projectId,
    projectName: state.publishData.projectName,
    environment: state.publishData.environment,
    isScheduled: false,
    appconfig: cloneAppconfig(state.publishData.appconfigData),
    assemblyOutPath: "", // 构建后再解析（保持原“先 validate 后取路径”的顺序）
    logger: logStore,
    signal: createPublishSignal(),
    status: createStatusCtl(publishStatus, publishedAt),
    generatePublishLog: generatePublishLog.value, // 共享页面响应式对象：基础配置区开关实时生效（与原行为一致）
    onPauseUi: (paused) => {
      state.funModule[currModuleIndex.value].loadingText = paused ? "已暂停" : "发布中";
    },
    // 发布前确认：获取程序集成功后、备份/上传前弹出明细（取消则中止发布）
    confirmBeforeUpload: (summary) =>
      publishConfirmDialogRef.value.open(summary, {
        projectName: state.publishData.projectName,
        environment: state.publishData.environment,
        dllModeText: showDllMode(),
      }),
    onWpfArchiveReady: applyWpfArchiveInfo,
    deployRecorder: null,
  };
  manualCtx.value = ctx;
  return ctx;
};
const resetPublishStatus = () => {
  for (const { key } of APP_TYPE_ORDER) {
    publishStatus[key] = "pending";
    publishedAt[key] = "";
  }
  // 配置重载 = 移除/勾选状态全量恢复（刷新按钮、切项目、切环境都经过此收口）
  for (const { key } of APP_TYPE_ORDER) selectedKeys[key] = false;
};
// 折叠面板模型与展开状态（默认全部折叠）
const activeSections = ref<string[]>([]);
const activeBaseConfig = ref<string[]>([]);
const appSections = computed(() => buildAppSections(state.publishData.appconfigData.configItems, publishStatus));

// 服务多选器：勾选 = 选中待移除/待恢复项（不直接等于发布范围；发布范围由 publishStatus 的 removed 决定）
const selectedKeys = reactive<Record<AppTypeKey, boolean>>({
  webApiHost: false, webClient: false, scheduleServer: false, wpfClient: false, spcMonitor: false,
});
const publishCount = computed(() => APP_TYPE_ORDER.filter(({ key }) => publishStatus[key] !== "removed").length);
const removableCount = computed(() => APP_TYPE_ORDER.filter(({ key }) => selectedKeys[key] && publishStatus[key] !== "removed").length);
const restorableCount = computed(() => APP_TYPE_ORDER.filter(({ key }) => selectedKeys[key] && publishStatus[key] === "removed").length);
const selectAllSections = (val: boolean) => {
  for (const { key } of APP_TYPE_ORDER) selectedKeys[key] = val;
};
// 批量移除：仅此一次确认，清单列出服务名；操作可逆（恢复按钮 / 刷新）
const onRemoveChecked = async () => {
  const names = APP_TYPE_ORDER.filter(({ key }) => selectedKeys[key] && publishStatus[key] !== "removed").map(({ pascal }) => pascal);
  if (names.length === 0) return;
  try {
    await ElMessageBox.confirm(
      `以下 ${names.length} 个服务将被移除，本次不参与编译/发布（刷新可恢复）：<br/><b>${names.join("、")}</b>`,
      "批量移除确认",
      { dangerouslyUseHTMLString: true, type: "warning", confirmButtonText: "确认移除", cancelButtonText: "取消" }
    );
  } catch {
    return;
  }
  for (const { key } of APP_TYPE_ORDER) {
    if (selectedKeys[key] && publishStatus[key] !== "removed") {
      publishStatus[key] = "removed";
      selectedKeys[key] = false;
    }
  }
  printInfoLog(`已批量移除 ${names.length} 个服务：${names.join("、")}，本次不参与编译/发布。`, "log-warning");
};
const onRestoreChecked = () => {
  const names = APP_TYPE_ORDER.filter(({ key }) => selectedKeys[key] && publishStatus[key] === "removed").map(({ pascal }) => pascal);
  for (const { key } of APP_TYPE_ORDER) {
    if (selectedKeys[key] && publishStatus[key] === "removed") {
      publishStatus[key] = "pending";
      selectedKeys[key] = false;
    }
  }
  if (names.length > 0) printInfoLog(`已恢复 ${names.length} 个服务参与本次发布：${names.join("、")}。`, "log-success");
};

// ===== 基础配置内联编辑（获取模式 / 获取dll方式）=====
const DLL_MODE_OPTIONS = ["全部", "当天", "最近3天", "日期范围", "DLL名称", "TFS", "Git"];
// 日期选择器默认时间：起始日 00:00:00 / 截止日 23:59:59（覆盖截止日全天，与弹窗一致）
const DLL_MODE_DEFAULT_TIME: [Date, Date] = [DEFAULT_DATE_TIME_START, DEFAULT_DATE_TIME_END];
const inlineDllModeDate = ref<[Date, Date] | null>(null);
const inlineDllNameText = ref("");
const rangeEditing = ref(false);
const rangeSaving = ref(false);
const rangeSaved = ref(false);
const rangeDraft = reactive({ configId: null as number | null, mode: "" });
let rangeSavedTimer: ReturnType<typeof setTimeout> | undefined;

const clearRangeSaved = () => {
  if (rangeSavedTimer !== undefined) clearTimeout(rangeSavedTimer);
  rangeSavedTimer = undefined;
  rangeSaved.value = false;
};

const markRangeSaved = () => {
  clearRangeSaved();
  rangeSaved.value = true;
  rangeSavedTimer = setTimeout(clearRangeSaved, 2000);
};

// 配置加载/重载后，把 dllModeValue 同步到内联控件（TFS/Git 不内联编辑，无需同步）
const syncInlineEditors = () => {
  const config = state.publishData.appconfigData;
  rangeDraft.configId = config.id;
  rangeDraft.mode = config.dllMode || "全部";
  inlineDllModeDate.value = config.dllMode === "日期范围" ? deserializeDllModeDateRange(config.dllModeValue) : null;
  inlineDllNameText.value =
    config.dllMode === "DLL名称" ? String(config.dllModeValue || "") : "";
};

// 内联修改统一收口：状态重置 + 日志提示 + 即时落库（消费点读同一对象，无需额外刷新）
const onFetchConfigChange = async (what: string) => {
  basicConfigSaving.value = true;
  resetPublishStatus();
  printInfoLog(`获取配置已变更（${what}），发布状态已重置为待发布，请重新获取程序集。`, "log-warning");
  try {
    const saveResult = await appconfigDb.updateAppconfig(state.publishData.appconfigData);
    if (saveResult.code !== 0) ElMessage.error(saveResult.msg);
  } finally {
    basicConfigSaving.value = false;
  }
};
const onInlineDllModeChange = () => {
  if (uiLocked.value) {
    syncInlineEditors();
    return;
  }
  rangeEditing.value = true;
  clearRangeSaved();
  inlineDllNameText.value = "";
  inlineDllModeDate.value = null;
};

const startRangeEdit = () => {
  if (uiLocked.value || showEmptyAppConfig.value || !state.publishData.appconfigData.id) return;
  syncInlineEditors();
  clearRangeSaved();
  rangeEditing.value = true;
};

const cancelRangeEdit = () => {
  if (rangeSaving.value) return;
  syncInlineEditors();
  rangeEditing.value = false;
};

const saveRangeDraft = async () => {
  if (uiLocked.value || showEmptyAppConfig.value || !rangeEditing.value) return;
  const current = state.publishData.appconfigData;
  const id = rangeDraft.configId;
  if (!id || current.id !== id || current.projectId !== state.publishData.projectId || current.environment !== state.publishData.environment) return;
  const projectId = current.projectId;
  const environment = current.environment;
  const mode = rangeDraft.mode;
  if (!DLL_MODE_OPTIONS.includes(mode)) return;
  let value = "";
  if (mode === "TFS" || mode === "Git") return;
  if (mode === "DLL名称") {
    value = inlineDllNameText.value.trim();
    if (!value.split(/\r?\n|、/).some((item) => item.trim())) {
      ElMessage.warning("请输入至少一个 DLL 名称或匹配规则");
      return;
    }
  }
  if (mode === "日期范围") {
    const dates = inlineDllModeDate.value;
    if (!dates || dates.length !== 2 || dates.some((date) => !Number.isFinite(date.getTime())) || dates[0] > dates[1]) {
      ElMessage.warning("请选择有效的起止日期");
      return;
    }
    value = serializeDllModeDateRange(dates);
  }
  if (mode === current.dllMode && value === (current.dllModeValue || "")) {
    cancelRangeEdit();
    return;
  }
  rangeSaving.value = true;
  try {
    const latest = await appconfigDb.getAppconfigById(id);
    const row = latest.data.data;
    if (latest.code !== 0 || row?.id !== id || row.projectId !== projectId || row.environment !== environment) {
      throw new Error(latest.code !== 0 ? latest.msg : "配置已变更，请刷新后重试");
    }
    if (state.publishData.appconfigData.id !== id || state.publishData.projectId !== projectId || state.publishData.environment !== environment) return;
    const candidate = cloneAppconfig(row);
    candidate.dllMode = mode;
    candidate.dllModeValue = value;
    const disableCompress = mode !== "全部" && candidate.configItems.wpfClient.isCompress === 1;
    if (disableCompress) candidate.configItems.wpfClient.isCompress = 0;
    candidate.configItemsJson = JSON.stringify(candidate.configItems);
    const result = await appconfigDb.updateAppconfig(candidate);
    if (result.code !== 0 || !result.data) throw new Error(result.msg || "保存失败");
    const active = state.publishData.appconfigData;
    if (active.id !== id || state.publishData.projectId !== projectId || state.publishData.environment !== environment) return;
    active.dllMode = mode;
    active.dllModeValue = value;
    if (disableCompress) active.configItems.wpfClient.isCompress = 0;
    active.configItemsJson = JSON.stringify(active.configItems);
    for (const { key } of APP_TYPE_ORDER) {
      if (publishStatus[key] !== "removed") {
        publishStatus[key] = "pending";
        publishedAt[key] = "";
      }
    }
    syncInlineEditors();
    rangeEditing.value = false;
    markRangeSaved();
    printInfoLog("程序集范围已变更，请重新获取程序集。", "log-warning");
  } catch (error) {
    ElMessage.error(error instanceof Error ? error.message : "保存失败，请重试");
  } finally {
    rangeSaving.value = false;
  }
};

const rangeDllNames = computed(() =>
  String(state.publishData.appconfigData.dllModeValue || "")
    .split(/\r?\n|、/)
    .map((item) => item.trim())
    .filter(Boolean)
);

const rangeSummary = computed(() => {
  const mode = state.publishData.appconfigData.dllMode || "全部";
  if (mode === "全部") return "全部程序集";
  if (mode === "当天") return "当天修改";
  if (mode === "最近3天") return "最近 3 天修改";
  if (mode === "DLL名称") {
    const names = rangeDllNames.value;
    if (names.length === 0) return "未设置条件";
    const preview = names.slice(0, 2).join("、");
    return names.length > 2 ? `${preview} 等${names.length}项` : preview;
  }
  return showDllMode() || mode;
});

const rangeDraftSummary = computed(() => {
  if (rangeDraft.mode === "全部") return "全部程序集";
  if (rangeDraft.mode === "当天") return "当天修改";
  if (rangeDraft.mode === "最近3天") return "最近 3 天修改";
  return rangeSummary.value;
});

const rangeFullText = computed(() => {
  const mode = state.publishData.appconfigData.dllMode || "全部";
  if (mode === "DLL名称") return rangeDllNames.value.length > 0 ? rangeDllNames.value.join("、") : "未设置条件";
  return showDllMode() || rangeSummary.value;
});

const rangeDisplayText = computed(() => {
  const mode = state.publishData.appconfigData.dllMode;
  if (!mode) return "未设置条件";
  const text = rangeSummary.value;
  if (!["日期范围", "TFS", "Git"].includes(mode)) return text;
  const prefix = `${mode}：`;
  return (text.startsWith(prefix) ? text.slice(prefix.length) : text === mode ? "" : text) || "未设置条件";
});
const hasRangeMode = computed(() => Boolean(state.publishData.appconfigData.dllMode));
const showVersionLogConfig = computed(() => hasRangeMode.value &&
  ["TFS", "Git"].includes(state.publishData.appconfigData.dllMode || ""));
const hasMsBuildConfig = computed(() => Boolean(state.publishData.appconfigData.msBuildPath));
const baseConfigSummary = computed(() => {
  const config = state.publishData.appconfigData;
  if (!config.id || showEmptyAppConfig.value) return "未选择有效配置";
  const mode = config.buildMode || "未设置获取模式";
  return `${mode} · ${state.publishData.assemblyOutPath ? "自定义输出目录" : "默认输出目录"}`;
});
const rangeDatePreview = computed<string[]>(() => {
  const dates = inlineDllModeDate.value;
  if (!dates || dates.length !== 2 || dates.some((date) => !(date instanceof Date) || !Number.isFinite(date.getTime()))) return [];
  return JSON.parse(serializeDllModeDateRange(dates)) as string[];
});
const rangeEditButtonRef = ref<HTMLButtonElement | null>(null);
const rangeModeSelectRef = ref<{ focus: () => void } | null>(null);
const openRangeEditor = async () => {
  startRangeEdit();
  await nextTick();
  if (rangeEditing.value && !uiLocked.value) rangeModeSelectRef.value?.focus();
};
const finishRangeEditor = async (action: "save" | "cancel") => {
  const { id, projectId, environment } = state.publishData.appconfigData;
  if (action === "save") await saveRangeDraft();
  else cancelRangeEdit();
  await nextTick();
  const current = state.publishData.appconfigData;
  const button = rangeEditButtonRef.value;
  if (!rangeEditing.value && !uiLocked.value && current.id === id &&
      state.publishData.projectId === projectId && state.publishData.environment === environment &&
      button?.isConnected && button.getClientRects().length > 0) button.focus();
};

const sectionBadgeType = (status: AppSectionLike["status"]): "success" | "danger" | "primary" | "info" =>
  status === "published" ? "success" : status === "failed" ? "danger" : status === "publishing" ? "primary" : "info";
const sectionBadgeText = (section: AppSectionLike): string => {
  switch (section.status) {
    case "published":
      return `✓ 已发布 ${publishedAt[section.key]}`;
    case "failed":
      return "✗ 发布失败";
    case "removed":
      return "⊘ 已移除";
    case "publishing":
      return "● 发布中";
    default:
      return "● 待发布";
  }
};
const logContentRef = ref();
const logStore = createLogStore(2000);
const logPrintInfo = logStore.logs;
const wpfArchiveDialogVisible = ref(false);
const wpfArchiveRoot = ref("");
const wpfArchiveRuns = ref<RunInfo[]>([]);
const latestWpfArchive = ref<RunInfo | null>(null);
const selectedWpfArchiveRunId = ref("");
const selectedWpfArchiveRun = computed(() => wpfArchiveRuns.value.find((run) => run.runId === selectedWpfArchiveRunId.value) ?? null);
const previousWpfArchiveFiles = computed(() => selectedWpfArchiveRun.value?.files.filter((file) => file.role === "previous") ?? []);
const candidateWpfArchiveFiles = computed(() => selectedWpfArchiveRun.value?.files.filter((file) => file.role === "candidate") ?? []);
let wpfArchiveRequest = 0;

const applyWpfArchiveInfo = (info: RunInfo) => {
  const saved = { ...info, files: info.files.map((file) => ({ ...file })), recoveryPaths: [...info.recoveryPaths] };
  wpfArchiveRuns.value = [saved, ...wpfArchiveRuns.value.filter((run) => run.runId !== saved.runId)];
  latestWpfArchive.value = saved;
  selectedWpfArchiveRunId.value = saved.runId;
};

const wpfArchiveStatusText = (status: string) => ({
  inProgress: "执行中",
  success: "成功",
  failed: "失败",
  needsAttention: "需人工处理",
}[status] ?? status);
const wpfArchiveStatusTag = (status: string) => ({
  inProgress: "warning",
  success: "success",
  failed: "danger",
  needsAttention: "danger",
}[status] ?? "info");

const refreshWpfArchiveRuns = async () => {
  const request = ++wpfArchiveRequest;
  const projectId = state.publishData.projectId;
  const projectName = state.publishData.projectName;
  const environment = state.publishData.environment;
  const wpf = state.publishData.appconfigData?.configItems?.wpfClient;
  const serverId = Number(wpf?.serverId);
  if (projectId == null || !projectName || !environment || !Number.isSafeInteger(serverId) || serverId <= 0) {
    wpfArchiveRoot.value = "";
    wpfArchiveRuns.value = [];
    latestWpfArchive.value = null;
    selectedWpfArchiveRunId.value = "";
    return;
  }

  try {
    const outPath = await resolveAssemblyOutPath(projectId, projectName, environment, logStore);
    const archiveRoot = `${removeSlash(outPath)}/release-archive/WpfClient`;
    const result = await wpfListArchiveRuns(archiveRoot, serverId);
    if (request !== wpfArchiveRequest) return;
    if (result.code !== 0) throw new Error(String(result.data));
    wpfArchiveRoot.value = archiveRoot;
    const targetPath = removeSlash(String(wpf?.serverPath ?? "")).replace(/\\/g, "/");
    wpfArchiveRuns.value = result.data.filter((run) =>
      run.projectName === projectName
      && run.environment === environment
      && removeSlash(run.remotePath).replace(/\\/g, "/") === targetPath
    );
    const latest = wpfArchiveRuns.value.find((run) => ["needsAttention", "failed", "inProgress"].includes(run.status))
      ?? wpfArchiveRuns.value[0]
      ?? null;
    latestWpfArchive.value = latest;
    selectedWpfArchiveRunId.value = latest?.runId ?? "";
  } catch (error) {
    if (request !== wpfArchiveRequest) return;
    wpfArchiveRoot.value = "";
    wpfArchiveRuns.value = [];
    latestWpfArchive.value = null;
    selectedWpfArchiveRunId.value = "";
    logStore.print(`加载 WpfClient 归档批次失败：${String(error)}`, "log-warning");
  }
};

const openWpfArchiveDialog = async () => {
  await refreshWpfArchiveRuns();
  wpfArchiveDialogVisible.value = true;
};
const selectWpfArchiveRun = (run: RunInfo) => {
  selectedWpfArchiveRunId.value = run.runId;
};
const openWpfArchivePath = async (path: string) => {
  const result = await cmdInvoke("open_dir", { path });
  if (result.code !== 0) ElMessage.error(`打开归档目录失败：${String(result.data)}`);
};
const toggleWpfArchivePin = async (run: RunInfo) => {
  const result = await wpfPinArchiveRun({
    archiveRoot: wpfArchiveRoot.value,
    serverId: run.serverId,
    runId: run.runId,
    pinned: !run.pinned,
  });
  if (result.code !== 0 || !result.data) {
    ElMessage.error(`更新归档保留状态失败：${String(result.data)}`);
    return;
  }
  applyWpfArchiveInfo(result.data);
  ElMessage.success(result.data.pinned ? "归档批次已固定保留" : "已取消固定保留");
};
const generatePublishLog = ref({
  isEnable: true,
  type: "默认",
  displayPublishField: {
    isChangeSet: true,
    isUser: true,
    isDateTime: true,
    isDll: true,
  } as DisplayPublishFieldType,
  data: "",
  logs: "",
});
// 定时发布相关：页面级检测器已退场，由全局调度器（stores/publishScheduler）接管
const state = reactive({
  funModule: [
    {
      title: "一键发布",
      iconBgColor: "--el-color-primary-light-9",
      iconFont: "smom-icon smom-icon-fabu",
      iconColor: "--el-color-primary",
      loading: false,
      loadingText: "一键发布中",
    },
    {
      title: "编译项目",
      iconBgColor: "--next-color-warning-lighter",
      iconFont: "smom-icon smom-icon-bianyigongcheng",
      iconColor: "--el-color-warning",
      loading: false,
      loadingText: "编译中",
    },
    {
      title: "获取程序集",
      iconBgColor: "--next-color-warning-lighter",
      iconFont: "smom-icon smom-icon-chengxuji",
      iconColor: "--el-color-warning",
      loading: false,
      loadingText: "获取中",
    },
    {
      title: "手动发布",
      iconBgColor: "--next-color-success-lighter",
      iconFont: "smom-icon smom-icon-shangchuanfabu",
      iconColor: "--el-color-success",
      loading: false,
      loadingText: "发布中",
    },
    {
      title: "定时发布",
      iconBgColor: "--next-color-danger-lighter",
      iconFont: "smom-icon smom-icon-duoyuanfabu",
      iconColor: "--el-color-danger",
      loading: false,
      loadingText: "定时发布",
    },
  ],
  // 项目发布信息
  publishData: {
    projectId: null as any,
    projectName: "",
    assemblyOutPath: "",
    environment: 1,
    appconfigData: {} as RowAppconfigType,
  },
});

// 可见功能模块（Task 9：一键发布开关关时过滤掉"一键发布"，origIndex 标记原始下标防止 class 漂移）
const visibleFunModule = computed(() => {
  const withOrig = state.funModule.map((item, origIndex) => ({ ...item, origIndex }));
  return oneClickEnabled.value === 1
    ? withOrig
    : withOrig.filter((f) => f.title !== "一键发布");
});

// UI 统一锁定（临时护栏，第三批调度中心上线后由架构根治取代）：
// 任一功能模块 loading 中，所有会写入/重载 state.publishData 的入口统一禁用
// （定时发布执行中一项已随页面级定时逻辑退场：调度器以独立 ctx 执行，不再读取页面 state）
const uiLocked = computed(
  () => state.funModule.some((m) => m.loading) || rangeSaving.value || basicConfigSaving.value || configDialogOpening.value || configLoadCount.value > 0 || pullingCode.value || mcpRunning.value
);

// 功能模块触发
const currModuleIndex = ref(0);
// 高危操作确认：仅 Pro（生产）环境的发布动作需要
const confirmProPublish = async (): Promise<boolean> => {
  if (state.publishData.environment !== 3) return true;
  try {
    await ElMessageBox.confirm(
      `即将发布到生产环境【${state.publishData.projectName} / Pro】，确认执行？`,
      "高危操作确认",
      { type: "warning", confirmButtonText: "确认发布", cancelButtonText: "取消" }
    );
    return true;
  } catch {
    return false;
  }
};
const onFunModuleHandle = async (index: number) => {
  // index 是 visibleFunModule 的渲染下标，反查原始下标，避免过滤后漂移
  const origIndex = state.funModule.findIndex(
    (f) => f.title === visibleFunModule.value[index].title
  );
  if (origIndex < 0) return;
  let title = state.funModule[origIndex].title;
  if (rangeEditing.value) {
    ElMessage.warning("请先保存或取消程序集范围编辑");
    return;
  }

  // 定时发布直接打开对话框，不需要其他逻辑
  if (title === "定时发布") {
    if (!state.publishData.appconfigData.id) {
      ElMessage.warning("请先选择项目和发布配置！");
      return;
    }
    if (!(await confirmProPublish())) return;
    scheduledPublishDialogRef.value.openDialog({
      projectId: state.publishData.projectId,
      projectName: state.publishData.projectName,
      environment: state.publishData.environment,
      appconfigId: state.publishData.appconfigData.id,
      oneClickEnabled: oneClickEnabled.value,
    });
    return;
  }

  if (showEmptyAppConfig.value) {
    ElMessage.warning("未获取到要发布的应用配置信息！");
    return;
  }
  // 全部服务已移除：编译/获取/发布无意义（定时创建不受限，执行时按当时状态）
  if (title !== "定时发布" && publishCount.value === 0) {
    ElMessage.warning("所有服务均已移除，请先恢复至少一个服务");
    return;
  }
  let currModule = state.funModule.find((item) => item.loading);
  if (currModule) {
    ElMessage.info(`正在[${currModule.title}]中，请稍等！`);
    return;
  }
  if (uiLocked.value) {
    ElMessage.info("当前有任务执行中，请稍等！");
    return;
  }
  onRemoveLogs();
  state.funModule[origIndex].loading = true;
  // loading 复位收口到 finally：任一 await 抛异常（如编译项目/获取程序集无 try/catch 分支）
  // 都必须复位，否则 uiLocked 的 .some(m => m.loading) 会永久锁死整页
  // §4.4 第3条：一键/手动发布与同项目同环境的定时任务共用全局互斥表；heldKey 非空才在 finally 释放
  let heldKey: { projectId: number | null; environment: number | null } | null = null;
  try {
    currModuleIndex.value = origIndex;
    if (title === "一键发布" || title === "手动发布") {
      const { projectId, environment } = state.publishData;
      if (!schedulerStore.tryLock(projectId, environment)) {
        printInfoLog("当前项目该环境已有发布任务执行中，请稍后再试。", "log-warning");
        return;
      }
      heldKey = { projectId, environment };
    }
    const ctx = await buildManualCtx();
    initLogs(ctx);
    if (title === "一键发布" || title === "获取程序集" || title === "手动发布") {
      if (!(await validateTfsLocalPath(ctx))) {
        state.funModule[origIndex].loading = false;
        return;
      }
    }
    // 加载发布设置缓存（供后续 copy_path / 服务停止启动 调用点 getRetryArgs 使用）
    await loadPublishSettings();
    ctx.assemblyOutPath = await resolveAssemblyOutPath(ctx.projectId, ctx.projectName, ctx.environment, ctx.logger);
    switch (title) {
      case "一键发布":
        try {
          if (await oneClickPublishing(ctx)) printInfoLog("一键发布成功。");
        } catch (e: any) {
          if (e?.message === "PUBLISH_STOPPED") {
            printInfoLog("发布已停止.", "log-warning");
          }
        }
        break;
      case "编译项目":
        if (await buildProjects(ctx))
          printInfoLog("编译项目成功，可以尝试：获取程序集、手动发布。");
        break;
      case "获取程序集":
        if (await getApplicationAssemblys(ctx, true)) printInfoLog("获取程序集成功。");
        break;
      case "手动发布":
        try {
          if (await projectPublish(ctx)) {
            printInfoLog("手动发布成功。");
            await getProjectDefault();
          }
        } catch (e: any) {
          if (e?.message === "PUBLISH_STOPPED") {
            printInfoLog("发布已停止.", "log-warning");
          }
        }
        break;
    }
    printInfoLog("");
    printInfoLog(generatePublishLog.value.logs, "log-info");
  } finally {
    if (heldKey) schedulerStore.release(heldKey.projectId, heldKey.environment);
    state.funModule[origIndex].loading = false;
  }
  generatePublishLog.value.data = "";
  generatePublishLog.value.logs = "";
};

const onPausePublish = () => {
  if (manualCtx.value) manualCtx.value.signal.paused = true;
};

const onResumePublish = () => {
  if (!manualCtx.value) return;
  manualCtx.value.signal.paused = false;
  manualCtx.value.signal.resumeResolve?.();
};

const onStopPublish = () => {
  if (!manualCtx.value) return;
  manualCtx.value.signal.stopped = true;
  manualCtx.value.signal.resumeResolve?.();
};

// 执行获取程序集
const execApplicationAssemblyDone = ref(false);
const onExecApplicationAssembly = async (id: string, done: (ok: boolean) => void) => {
  let ok = false;
  try {
    if (!state.publishData.appconfigData.id) return;
    const ctx = await buildManualCtx();
    ctx.workspaceOperationId = id;
    ctx.assemblyOutPath = await resolveAssemblyOutPath(ctx.projectId, ctx.projectName, ctx.environment, ctx.logger);
    ok = await withPublishWorkspace(ctx, false, () => getApplicationAssemblys(ctx));
  } finally {
    done(ok);
  }
};

// 执行[获取程序集]完成
const onExecDone = () => {
  execApplicationAssemblyDone.value = false;
};

// 生成发布
const onGeneratePublish = async () => {
  if (!state.publishData.appconfigData.id) return;
  if (rangeEditing.value) {
    ElMessage.warning("请先保存或取消程序集范围编辑");
    return;
  }
  // const appConfigResult = await useAppconfigDb().getAppconfigById(
  //   state.publishData.appconfigData.id
  // );
  // if (appConfigResult.code !== 0) return;
  // generatePublishDialogRef.value.openDialog("edit", appConfigResult.data.data);
  // 已发布类型传过滤副本（clientPath 置空），保持对话框"已发布类型不出现"的原显隐行为
  generatePublishDialogRef.value.openDialog(
    "edit",
    filterAppconfigForDialog(state.publishData.appconfigData, publishStatus)
  );
};

// 打开程序集输出路径
const onOpenAssemblyOutPath = async (path: string) => {
  if (!path) return;
  await cmdInvoke("open_dir", { path });
};

// 打开客户端生成路径
const onOpenClientPath = async (path: string) => {
  if (!path) return;
  await cmdInvoke("open_dir", { path });
};

// 查询项目信息
const getProjectList = async () => {
  let dataResult = await projectDb.getProjectList({
    code: null,
    name: null,
    sorting: "id DESC",
    skipCount: 0,
    maxResultCount: 1000,
  });
  if (dataResult.code !== 0) {
    ElMessage.error(dataResult.msg);
    return;
  }
  projectList.value = dataResult.data.data;
};

// 发布前预检弹窗（只读）
const onOpenPreflight = () => {
  if (uiLocked.value || showEmptyAppConfig.value || !state.publishData.appconfigData.id) return;
  preflightDialogRef.value?.openDialog(state.publishData.appconfigData, publishStatus);
};

// 获取最新代码（TFS/Git；占用 uiLocked，避免拉取期间切换配置/并发发布）
const onPullLatestCode = async () => {
  if (uiLocked.value) return;
  if (showEmptyAppConfig.value || !state.publishData.appconfigData.id) return;
  pullingCode.value = true;
  try {
    const res = await pullLatestCode(state.publishData.appconfigData, {
      log: (msg, type) => printInfoLog(msg, type ?? "log-info"),
    });
    if (res.code === 0 && !res.data.skipped) ElMessage.success("获取最新代码完成");
    else if (res.code !== 0) ElMessage.error("获取最新代码失败，请查看日志");
  } catch (e: any) {
    printInfoLog(`获取最新代码异常：${e?.message ?? e}`, "log-error");
    ElMessage.error("获取最新代码异常，请查看日志");
  } finally {
    pullingCode.value = false;
  }
};

// 编辑发布配置信息
const onOpenAppConfig = async (requestedMode?: string) => {
  if (uiLocked.value || showEmptyAppConfig.value) return;
  const current = state.publishData.appconfigData;
  const id = current.id;
  if (!id) return;
  const projectId = state.publishData.projectId;
  const environment = state.publishData.environment;
  if (current.projectId !== projectId || current.environment !== environment) return;
  configDialogOpening.value = true;
  try {
    const result = await appconfigDb.getAppconfigById(id);
    const row = result.data.data;
    if (result.code !== 0 || row?.id !== id || row.projectId !== projectId || row.environment !== environment) {
      throw new Error(result.code !== 0 ? result.msg : "配置已变更，请刷新后重试");
    }
    if (state.publishData.appconfigData.id !== id || state.publishData.projectId !== projectId || state.publishData.environment !== environment) return;
    const candidate = cloneAppconfig(row);
    if ((requestedMode === "TFS" || requestedMode === "Git") && requestedMode !== candidate.dllMode) {
      candidate.dllMode = requestedMode;
      candidate.dllModeValue = "";
      if (candidate.configItems.wpfClient.isCompress === 1) candidate.configItems.wpfClient.isCompress = 0;
      candidate.configItemsJson = JSON.stringify(candidate.configItems);
    }
    await appconfigDialogRef.value.openDialog("edit", candidate);
  } catch (error) {
    ElMessage.error(error instanceof Error ? error.message : "打开配置失败，请重试");
  } finally {
    configDialogOpening.value = false;
  }
};

// 获取默认项目
// 获取默认项目并恢复环境
const getProjectDefault = async (options?: { keepCurrentEnvironment?: boolean }) => {
  if (rangeSaving.value || basicConfigSaving.value || configDialogOpening.value || pullingCode.value || mcpRunning.value) return;
  if (isRefreshingProjectDefault.value) return;
  isRefreshingProjectDefault.value = true;
  let task: Promise<void> | null = null;
  task = (async () => {
    try {
      await getProjectList();
      await nextTick();
      let dataResult = await projectDb.getProjectDefault();
      if (dataResult.code == 0 && dataResult.data.data?.id) {
        const projectId = dataResult.data.data.id;

        console.log('=== getProjectDefault 开始执行 ===');
        console.log('  - 默认项目ID:', projectId);

        // 更新项目信息
        state.publishData.projectId = projectId;
        state.publishData.projectName = String(dataResult.data.data.name);
        state.publishData.assemblyOutPath = dataResult.data.data.assemblyOutPath
          ? String(dataResult.data.data.assemblyOutPath)
          : "";

        // 查询该项目有哪些环境配置
        const detected = await queryAvailableEnvironments(projectId);
        availableEnvironments.value = detected;
        const detectedEnvironments = detected;

        console.log('  - 可用环境配置:', detectedEnvironments);

        // 决定使用哪个环境
        let targetEnvironment = 1; // 默认 Dev
        const currentEnvironment = state.publishData.environment;

        if (options?.keepCurrentEnvironment && detectedEnvironments.includes(currentEnvironment)) {
          targetEnvironment = currentEnvironment;
          console.log('  >>> 保持当前环境:', currentEnvironment);
        } else {
          // 1. 先尝试恢复 localStorage 中保存的环境
          const savedEnvironment = restoreEnvironmentFromStorage(projectId);
          if (savedEnvironment && detectedEnvironments.includes(savedEnvironment)) {
            // 保存的环境存在且有配置
            targetEnvironment = savedEnvironment;
            console.log('  >>> 恢复保存的环境:', savedEnvironment);
          } else if (detectedEnvironments.length > 0) {
            // 2. 如果保存的环境不可用，找第一个有配置的环境
            // 优先级：Dev(1) > Uat(2) > Pro(3) > Other(4)
            detectedEnvironments.sort((a, b) => a - b);
            targetEnvironment = detectedEnvironments[0];
            console.log('  >>> 保存的环境不可用，使用第一个有配置的环境:', targetEnvironment);
          } else {
            console.log('  >>> 该项目没有任何环境配置，使用默认 Dev');
          }
        }

        state.publishData.environment = targetEnvironment;

        console.log('=== getProjectDefault 执行完毕 ===');
        console.log('  - projectId:', state.publishData.projectId);
        console.log('  - environment:', state.publishData.environment);
      }
      await getPublishAppconfigs();
    } finally {
      isRefreshingProjectDefault.value = false;
      if (projectDefaultPromise === task) projectDefaultPromise = null;
    }
  })();
  projectDefaultPromise = task;
  return task;
};

// 应用配置弹框环境变更
const onAppConfigEnvChange = (newEnv: number) => {
  console.log('=== 应用配置弹框环境变更 ===');
  console.log('  - 旧 environment:', state.publishData.environment);
  console.log('  - 新 environment:', newEnv);
  state.publishData.environment = newEnv;
  console.log('  - 已更新 environment:', state.publishData.environment);
};

// 获取发布的应用程序配置
const getPublishAppconfigs = async () => {
  if (rangeSaving.value || basicConfigSaving.value || configDialogOpening.value || pullingCode.value || mcpRunning.value) return;
  const request = ++configLoadSequence;
  const projectId = state.publishData.projectId;
  const environment = state.publishData.environment;
  configLoadCount.value++;
  rangeEditing.value = false;
  clearRangeSaved();
  try {
    const result = await appconfigDb.getPublishAppconfigs(projectId, environment);
    if (request !== configLoadSequence || state.publishData.projectId !== projectId || state.publishData.environment !== environment) return;
    if (result.code !== 0) throw new Error(result.msg || "加载发布配置失败");
    const config = result.data.data;
    showEmptyAppConfig.value = true;
    if (config?.id && config.projectId === projectId && config.environment === environment) {
      Object.assign(state.publishData.appconfigData, config);
      showEmptyAppConfig.value = false;
    } else {
      state.publishData.appconfigData = getDefaultSubObject(state.publishData.appconfigData);
    }
    syncInlineEditors();
    // 状态徽标重置唯一收口：所有配置重载路径（默认项目/刷新/切项目/切环境/对话框与向导 refresh）都经过这里
    resetPublishStatus();
  } catch (error) {
    if (request === configLoadSequence && state.publishData.projectId === projectId && state.publishData.environment === environment) {
      showEmptyAppConfig.value = true;
      state.publishData.appconfigData = getDefaultSubObject(state.publishData.appconfigData);
      syncInlineEditors();
      resetPublishStatus();
      ElMessage.error(error instanceof Error ? error.message : "加载发布配置失败");
    }
  } finally {
    configLoadCount.value--;
    if (request === configLoadSequence && state.publishData.projectId === projectId && state.publishData.environment === environment) {
      await refreshWpfArchiveRuns();
    }
  }
};

// 保存环境选择到本地存储
const saveEnvironmentToStorage = (projectId: number, environment: number) => {
  try {
    const storageKey = `project_environment_${projectId}`;
    localStorage.setItem(storageKey, String(environment));
  } catch (error) {
    console.error('保存环境选择失败:', error);
  }
};

// 从本地存储恢复环境选择
const restoreEnvironmentFromStorage = (projectId: number): number | null => {
  try {
    const storageKey = `project_environment_${projectId}`;
    const savedEnv = localStorage.getItem(storageKey);
    return savedEnv ? Number(savedEnv) : null;
  } catch (error) {
    console.error('恢复环境选择失败:', error);
    return null;
  }
};

// 显示dll获取方式
const showDllMode = () => {
  let modelName = state.publishData.appconfigData.dllMode || "";
  if (!modelName) return "";
  if (modelName == "日期范围") {
    // 解析失败仅展示模式名（safeJsonParse 已输出告警日志），不再以异常打断渲染
    const dllModeArr = safeJsonParse<string[] | null>(
      state.publishData.appconfigData.dllModeValue,
      null
    );
    if (dllModeArr && dllModeArr.length >= 2) {
      modelName += `：${dllModeArr[0]} ~ ${dllModeArr[1]}`;
    } else {
      modelName += "：未设置条件";
    }
  } else if (modelName == "TFS") {
    const selectTfsItem = safeJsonParse<SelectTfsType | null>(
      state.publishData.appconfigData.dllModeValue,
      null
    );
    const start = selectTfsItem?.selectValue?.[0]?.value;
    const end = selectTfsItem?.selectValue?.[1]?.value || "latest";
    if (selectTfsItem?.tfsName && selectTfsItem.selectModel && start) {
      modelName += `：${selectTfsItem.tfsName}；${selectTfsItem.selectModel}：${start} ~ ${end}`;
    } else {
      modelName += "：未设置条件";
    }
  }
  else if (modelName == "Git") {
    const selectGitItem = safeJsonParse<SelectGitType | null>(
      state.publishData.appconfigData.dllModeValue,
      null
    );
    const start = selectGitItem?.selectValue?.[0]?.value;
    const end = selectGitItem?.selectValue?.[1]?.value || "latest";
    if (selectGitItem?.gitName && selectGitItem.selectModel && start) {
      modelName += `：${selectGitItem.gitName}；${selectGitItem.selectModel}：${start} ~ ${end}`;
    } else {
      modelName += "：未设置条件";
    }
  }
  else if (modelName == "DLL名称") {
    const lines = rangeDllNames.value;
    if (lines.length === 0) return `${modelName}：未设置条件`;
    const preview = lines.slice(0, 2).join("、");
    const more = lines.length > 2 ? ` 等${lines.length}项` : "";
    modelName += `：${preview}${more}`;
  }
  return modelName;
};

// 项目切换
const onProjectChange = async (val: number) => {
  rangeEditing.value = false;
  clearRangeSaved();
  let projectObj = projectList.value?.find((item) => item.id === val);
  if (projectObj) {
    state.publishData.projectName = String(projectObj.name);
    state.publishData.assemblyOutPath = projectObj.assemblyOutPath
      ? String(projectObj.assemblyOutPath)
      : "";

    // 从数据库查该项目有哪些环境有配置
    const detectedEnvironments = await queryAvailableEnvironments(val);
    if (state.publishData.projectId !== val) return;
    availableEnvironments.value = detectedEnvironments;

    // 恢复环境：优先用缓存（需有对应配置），否则取第一个有配置的环境
    const savedEnvironment = restoreEnvironmentFromStorage(val);
    if (savedEnvironment && detectedEnvironments.includes(savedEnvironment)) {
      state.publishData.environment = savedEnvironment;
    } else if (detectedEnvironments.length > 0) {
      detectedEnvironments.sort((a, b) => a - b);
      state.publishData.environment = detectedEnvironments[0];
    } else {
      state.publishData.environment = 1;
    }
  }
  await getPublishAppconfigs();
};

// 环境切换
const onEnvironmentChange = async (val: number) => {
  rangeEditing.value = false;
  clearRangeSaved();
  console.log('=== 环境切换事件触发 ===');
  console.log('  - 新项目ID:', state.publishData.projectId);
  console.log('  - 新环境值:', val);
  
  // 保存环境选择到本地存储
  saveEnvironmentToStorage(state.publishData.projectId, val);
  
  console.log('  - 环境已保存到 localStorage');
  
  await getPublishAppconfigs();
};

// 设置进度值
// const setProgressTextContent = (textVal: string, progressId: string = "progress") => {
//   const progress = document.getElementById(progressId) as HTMLLabelElement;
//   if (progress) progress.textContent = textVal;
// };

// 清空日志
const onRemoveLogs = () => {
  logStore.clear();
  generatePublishLog.value.data = "";
  generatePublishLog.value.logs = "";
};

/**
 * 打印日志信息
 * @param content 日志内容
 * @param type：log-info、log-warning、log-error、log-success
 */
// 智能滚底：仅当用户停留在日志底部（距底 < 30px）时新日志才自动跟随，上翻即停止跟随
const isLogPinned = ref(true);
const onLogScroll = () => {
  const el = logContentRef.value;
  if (!el) return;
  isLogPinned.value = el.scrollHeight - el.scrollTop - el.clientHeight < 30;
};

const printInfoLog = (
  content: string,
  type: "log-info" | "log-warning" | "log-error" | "log-success" = "log-info",
  showDate: boolean = true
) => {
  const logInfo = logStore.print(content, type, showDate);
  nextTick(() => {
    if (isLogPinned.value && logContentRef.value) {
      logContentRef.value.scrollTop = logContentRef.value.scrollHeight;
    }
  });
  return logInfo;
};

// 复制日志到剪贴板（复用 commonFunction.copyText：vue-clipboard3 在 WebView2 下可靠）
const copyLogs = async () => {
  const { copyText } = commonFunction();
  try {
    await copyText(logPrintInfo.value.map(log => log.content.value).join("\n"));
    ElMessage.success("日志已复制");
  } catch {
    ElMessage.warning("复制失败，请手动选择复制");
  }
};

// 将 Rust MCP 下发的 snake_case 应用配置规范化为 RowAppconfigType
const normalizeMcpAppconfig = (raw: Record<string, any>): RowAppconfigType => {
  const configItemsJson = String(raw.configItemsJson ?? raw.config_items_json ?? "");
  const parsedItems = (raw.configItems ?? safeJsonParse<ConfigItemsType | null>(configItemsJson, null)) as ConfigItemsType;
  if (parsedItems?.wpfClient) {
    normalizeWpfClientServer(parsedItems.wpfClient);
  }
  return {
    id: raw.id ?? null,
    projectId: raw.projectId ?? raw.project_id ?? null,
    projectName: String(raw.projectName ?? raw.project_name ?? ""),
    environment: Number(raw.environment ?? 1),
    msBuildPath: String(raw.msBuildPath ?? raw.ms_build_path ?? ""),
    dllMode: String(raw.dllMode ?? raw.dll_mode ?? ""),
    dllModeValue: String(raw.dllModeValue ?? raw.dll_mode_value ?? ""),
    buildMode: String(raw.buildMode ?? raw.build_mode ?? "Debug"),
    configItemsJson,
    configItems: parsedItems,
  };
};

// MCP 动作桥接执行器（仅处理非 restoreBackup 动作，使用独立隔离 PublishContext）
const onMcpAction = async (payload?: Record<string, any>) => {
  if (!payload || !payload.action || payload.action === "restoreBackup") return;
  const requestId = String(payload.request_id ?? "");
  if (!requestId) return;

  // 1. 先检查 uiLocked：若页面正在手动操作/加载默认配置，返回 code=2 让队列 30s 后重试
  if (uiLocked.value) {
    await returnMcpResult({
      requestId,
      success: false,
      message: "当前有任务执行中，请稍后重试",
      code: 2,
    });
    return;
  }

  // 2. 解析目标应用配置（showEmptyAppConfig 仅限制 !payload.appconfig 的界面回退分支）
  const targetAppconfig = payload.appconfig
    ? normalizeMcpAppconfig(payload.appconfig)
    : (showEmptyAppConfig.value ? null : state.publishData.appconfigData);
  if (!targetAppconfig?.id) {
    await returnMcpResult({
      requestId,
      success: false,
      message: "未获取到要发布的应用配置",
      code: null,
    });
    return;
  }

  // 3. 发布类动作申请项目+环境调度互斥锁；仅在 tryLock 成功时记录 heldKey 以便 finally 释放
  const targetProjectId = targetAppconfig.projectId ?? state.publishData.projectId ?? null;
  const targetProjectName = targetAppconfig.projectName || state.publishData.projectName || "";
  const targetEnv = Number(targetAppconfig.environment ?? state.publishData.environment ?? 1);
  const needsPublishLock = payload.action === "oneClickPublish" || payload.action === "manualPublish";
  let heldKey: { projectId: number | null; environment: number } | null = null;
  if (needsPublishLock) {
    if (!schedulerStore.tryLock(targetProjectId, targetEnv)) {
      await returnMcpResult({
        requestId,
        success: false,
        message: "当前项目该环境已有任务执行中",
        code: 2,
      });
      return;
    }
    heldKey = { projectId: targetProjectId, environment: targetEnv };
  }

  let success = false;
  let message = "执行失败";
  let code: number | null = null;
  let heartbeatTimer: number | null = null;
  let unlistenStop: UnlistenFn | null = null;
  mcpRunning.value = true;

  try {
    heartbeatTimer = window.setInterval(() => {
      void cmdInvoke("mcp_action_progress", { requestId });
    }, 30000);

    const signal = createPublishSignal();
    unlistenStop = await listen<{ job_id?: number; request_id?: string }>("mcp-action-stop", ({ payload: target }) => {
      if (!matchesStop(target, payload.job_id, requestId)) return;
      signal.stopped = true;
      signal.resumeResolve?.();
    });

    await loadPublishSettings();

    const freshPendingMap: PublishStatusMap = {
      webApiHost: "pending",
      webClient: "pending",
      scheduleServer: "pending",
      wpfClient: "pending",
      spcMonitor: "pending",
    };
    const freshPublishedAt: Record<AppTypeKey, string> = {
      webApiHost: "",
      webClient: "",
      scheduleServer: "",
      wpfClient: "",
      spcMonitor: "",
    };

    const ctx: PublishContext = {
      projectId: targetProjectId,
      projectName: targetProjectName,
      environment: targetEnv,
      isScheduled: false,
      isMcp: true,
      workspaceOwner: { ownerKind: "job", ownerRef: String(payload.job_id ?? requestId) },
      appconfig: cloneAppconfig(targetAppconfig),
      assemblyOutPath: "",
      logger: logStore,
      signal,
      status: createStatusCtl(freshPendingMap, freshPublishedAt),
      generatePublishLog: createGeneratePublishLogState(),
      confirmBeforeUpload: undefined,
      deployRecorder: null,
    };

    onRemoveLogs();
    initLogs(ctx);
    manualCtx.value = ctx;
    ctx.assemblyOutPath = await resolveAssemblyOutPath(ctx.projectId, ctx.projectName, ctx.environment, ctx.logger);

    let ok = false;
    let validationFailed = false;
    if (
      payload.action === "oneClickPublish" ||
      payload.action === "getApplicationAssemblys" ||
      payload.action === "manualPublish"
    ) {
      if (!(await validateTfsLocalPath(ctx))) {
        validationFailed = true;
        ok = false;
      }
    }

    if (!validationFailed) {
      switch (payload.action) {
        case "oneClickPublish":
          ok = await oneClickPublishing(ctx);
          break;
        case "pullLatestCode":
          ok = (await pullLatestCode(ctx.appconfig, { workspaceOwner: ctx.workspaceOwner, log: (m, t) => ctx.logger.print(m, t ?? "log-info") })).code === 0;
          break;
        case "buildProjects":
          ok = await buildProjects(ctx);
          break;
        case "getApplicationAssemblys":
          ok = await getApplicationAssemblys(ctx);
          break;
        case "manualPublish":
          ok = await projectPublish(ctx);
          break;
        default:
          ok = false;
          message = `不支持的 MCP 动作：${String(payload.action)}`;
          break;
      }
    }

    if (ok === true) {
      success = true;
      message = "执行成功";
    } else {
      success = false;
      if (message === "执行失败") {
        message = getLastErrorLog(logStore.logs.value, "执行失败");
      }
    }
  } catch (e: any) {
    success = false;
    if (e?.message === "PUBLISH_STOPPED") {
      printInfoLog("发布已停止.", "log-warning");
      message = "发布已停止";
    } else {
      message = String(e?.message ?? e);
      printInfoLog(`MCP 动作执行异常：${message}`, "log-error");
    }
  } finally {
    if (heartbeatTimer !== null) clearInterval(heartbeatTimer);
    unlistenStop?.();
    unlistenStop = null;
    if (heldKey) schedulerStore.release(heldKey.projectId, heldKey.environment);
    mcpRunning.value = false;
  }

  await returnMcpResult({ requestId, success, message, code: code ?? null });
};

const consumePendingMcpAction = async () => {
  if (projectDefaultPromise) {
    try {
      await projectDefaultPromise;
    } catch {
      // 忽略初始化异常，由后续逻辑兜底
    }
  }
  const pending = takePendingMcpAction((p) => p.action !== "restoreBackup");
  if (pending && await claimMcpAction(pending)) {
    await onMcpAction(pending);
  }
};

// 页面加载完时
onBeforeMount(async () => {
  console.log('=== onBeforeMount 被调用 ===');
  await getProjectDefault();
});

onMounted(() => {
  reloadSettings();
  mittBus.on("settingsChanged", reloadSettings);
  mittBus.on("mcp-action", consumePendingMcpAction);
  void consumePendingMcpAction();
});

onUnmounted(() => {
  mittBus.off("settingsChanged", reloadSettings);
  mittBus.off("mcp-action", consumePendingMcpAction);
  clearRangeSaved();
});

onDeactivated(() => {
  clearRangeSaved();
});

onActivated(async () => {
  console.log('=== onActivated 被调用 ===');
  if (projectDefaultPromise) {
    try {
      await projectDefaultPromise;
    } catch {
      // 忽略初始化异常
    }
  }
  if (!uiLocked.value) {
    // 每次进入页面都重新查询默认项目并恢复环境（定时任务已由全局调度器独立 ctx 执行，与页面状态解耦）
    await getProjectDefault();
    reloadSettings();
  } else {
    console.log("当前模块正在加载中…");
  }
  void consumePendingMcpAction();
});
</script>

<style scoped lang="scss">
$homeNavLengh: 8;

.publish-container {
  height: 100%;
  display: flex;
  flex-direction: column;
  overflow: hidden;

  .publish-card-box,
  .publish-card-config {
    .publish-card-item {
      width: 100%;
      height: 130px;
      border-radius: 4px;
      transition: all ease 0.3s;
      overflow: hidden;
      position: relative;
      background: var(--el-color-white);
      color: var(--el-text-color-primary);
      border: 1px solid var(--next-border-color-light);

      .card-item-title {
        font-size: 20px;
        color: #506c88;
        text-align: center;
        height: 70px;
        line-height: 70px;
      }

      .card-title {
        padding: 12px 10px 10px 10px;
        height: 45px;
        font-size: 15px;
        border-bottom: 1px #dfdfdf dashed;
        align-content: flex-end;

        .item-btn-box {
          width: 100%;
          text-align: right;
        }
      }

      .card-item-content {
        overflow-y: auto;
        padding: 10px;

        .card-item-env {
          width: 100%;
          text-align: center;
          background-color: #fbfbfb;
          padding: 10px 0px;
        }

        .base-config-collapse,
        .app-sections-collapse {
          border-top: none;
        }

        .app-sections-collapse {
          :deep(.el-collapse-item__header) {
            height: auto;
            min-height: 48px;
            padding: 6px 0;
            line-height: normal;
          }

          :deep(.el-collapse-item.is-disabled .el-collapse-item__header) {
            color: var(--el-text-color-placeholder);
            cursor: not-allowed;
          }
        }

        .app-section-title {
          display: flex;
          align-items: center;
          gap: 8px;
          width: 100%;
          padding-right: 10px;
          min-width: 0;
        }

        .app-section-summary {
          flex: 1;
          min-width: 0;
          overflow: hidden;
          text-overflow: ellipsis;
          white-space: nowrap;
          font-size: 13px;
          color: var(--el-text-color-secondary);
        }

        .app-section-remove {
          flex-shrink: 0;
        }

        .app-section-body {
          padding: 2px 0 8px 4px;
        }

        .app-section-row {
          display: flex;
          gap: 8px;
          padding: 4px 0;
          font-size: 14px;
          align-items: baseline;
          min-width: 0;
        }

        .app-section-label {
          flex: 0 0 110px;
          text-align: right;
          color: var(--el-text-color-secondary);
        }

        .app-section-server {
          margin: 8px 0 4px;
        }

        .app-section-server-name {
          font-weight: 600;
          font-size: 13px;
          color: var(--el-text-color-regular);
          padding: 2px 0;
        }

        .app-section-path {
          display: flex;
          align-items: center;
          gap: 8px;
          padding: 2px 0 2px 16px;
          min-width: 0;
        }

        .app-section-identity {
          flex-shrink: 0;
        }

        .app-section-path-text {
          min-width: 0;
          overflow: hidden;
          text-overflow: ellipsis;
          white-space: nowrap;
        }
      }

      &:hover {
        box-shadow: 0 2px 12px var(--next-color-dark-hover);
        transition: all ease 0.3s;
      }

      &-icon {
        width: 70px;
        height: 70px;
        border-radius: 100%;
        flex-shrink: 1;

        i {
          color: var(--el-text-color-placeholder);
        }
      }

      .log-toolbar {
        padding: 4px 10px;
        text-align: right;
        background: #545c64;
      }

      .log-content {
        box-sizing: border-box;
        background-color: #545c64;
        counter-reset: line-number;
        padding-right: 1em;
        text-align: left;
      }
    }

    /*
    .log-content p::before {
      counter-increment: line-number;
      content: counter(line-number) ".";
      display: inline-block;
      margin-right: 0.5em;
    }
    */
  }

  .publish-card-box {
    .publish-card-item {
      padding: 10px 12px;
      cursor: pointer;
      height: 80px;

      .card-item-title {
        font-size: 15px;
        height: 36px;
        line-height: 36px;
      }

      .publish-card-item-icon {
        width: 46px;
        height: 46px;
      }

      // loading 动画适配缩小后的按钮（高度 80px）：缩小 spinner 与文字，整体居中，避免被 overflow:hidden 裁剪
      :deep(.el-loading-spinner) {
        top: 50%;
        margin-top: 0;
        transform: translateY(-50%);

        svg {
          width: 24px;
          height: 24px;
        }

        .el-loading-text {
          font-size: 12px;
          margin: 4px 0 0 0;
        }
      }
    }

    .publish-fun-col {
      flex: 1 1 0%;
      max-width: none;
    }

    @for $i from 0 through 3 {
      .publish-animation#{$i} {
        opacity: 0;
        animation-name: error-num;
        animation-duration: 0.5s;
        animation-fill-mode: forwards;
        animation-delay: calc($i/4) + s;
      }
    }
  }

  .publish-card-config {
    flex: 1;
    min-height: 0;

    // el-row 是多行 flex（flex-wrap: wrap），行高随最高列的内容撑开且不会缩回，
    // 左侧折叠面板全展开后会把两列撑出视口、被容器裁剪且内部滚动失效；
    // 将两列钉在行的确定高度上，卡片内部的 overflow-y: auto 才能生效
    > .el-col {
      height: 100%;
    }

    .publish-card-item {
      height: 100%;
      width: 100%;

      .card-item-box {
        height: 100%;
        display: flex;
        flex-direction: column;

        .card-item-content {
          flex: 1;
          min-height: 0;
        }
      }
    }
  }

  .t-align-c {
    text-align: center !important;
  }

  .mb0 {
    margin-bottom: 0px !important;
  }

  .t-border-none {
    border: 0px solid white !important;
  }

  .t-link-path {
    text-decoration: none;
    color: #409eff;
  }

  .t-link-path:hover {
    text-decoration: underline;
    cursor: pointer;
  }

  // 定时任务角标：可点击跳转任务页
  .t-cursor-pointer {
    cursor: pointer;
  }

  .ml5 {
    margin-left: 5px;
  }

  .publish-controls {
    width: 100%;
    height: 100%;
    display: flex;
    gap: 8px;
    padding: 20px;
    align-items: center;
    .el-button {
      flex: 1;
      height: 100%;
    }
  }

	  .section-toolbar {
      display: flex;
      flex-wrap: wrap;
      align-items: center;
      gap: 8px 12px;
      padding: 8px 0;
      margin-bottom: 10px;
      font-size: 13px;
      background: transparent;
      border: 0;
      border-top: 1px solid var(--el-border-color-lighter);
      color: var(--el-text-color-regular);
    }

    .section-toolbar-count {
      flex-shrink: 0;
      white-space: nowrap;
    }

    .section-toolbar-actions {
      display: flex;
      flex-wrap: wrap;
      justify-content: flex-end;
      gap: 8px;
      max-width: 100%;
      margin-left: auto;

      :deep(.el-button + .el-button) {
        margin-left: 0;
      }

      :deep(.el-button.is-disabled) {
        color: var(--el-text-color-disabled);
        border-color: var(--el-border-color-lighter);
        background: var(--el-fill-color-blank);
      }
    }

	}

.assembly-range { margin: 8px 0; padding: 0; }
.assembly-range-header { display: flex; align-items: center; gap: 8px; min-height: 20px; line-height: 20px; }
.assembly-range-header > :first-child { flex: 1; font-size: 14px; font-weight: 600; }
.assembly-range-header button,
.assembly-range-summary { border: 0; background: transparent; font: inherit; color: var(--el-text-color-regular); cursor: pointer; }
.assembly-range-header button { padding: 0 4px; line-height: 20px; flex-shrink: 0; }
.assembly-range-summary { display: flex; align-items: center; gap: 8px; width: 100%; min-width: 0; min-height: 24px; margin-top: 4px; padding: 0; text-align: left; }
.assembly-range-summary .range-mode-tag { flex-shrink: 0; padding: 1px 6px; line-height: 20px; border-radius: 3px; background: var(--el-fill-color-light); font-size: 12px; }
.assembly-range-summary .range-summary-text { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; line-height: 24px; }
.assembly-range-header button:focus-visible,
.assembly-range-summary:focus-visible { outline: 2px solid var(--el-color-primary); outline-offset: 2px; }
.assembly-range-header button:disabled,
.assembly-range-summary:disabled { color: var(--el-text-color-disabled); cursor: not-allowed; }
.assembly-range-editor { display: flex; flex-direction: column; align-items: stretch; gap: 8px; margin-top: 8px; min-width: 0; }
.assembly-range-mode-row { display: flex; align-items: center; gap: 8px; min-width: 0; }
.assembly-range-mode-row > label { flex-shrink: 0; }
.assembly-range-mode { flex: 1; width: 100%; min-width: 0; }
.assembly-range-value { min-width: 0; }
.assembly-range-value .assembly-range-hint { overflow-wrap: anywhere; }
.assembly-range-value :deep(.el-date-editor.el-input__wrapper) { width: 100%; max-width: 100%; min-width: 0; box-sizing: border-box; }
.assembly-range-value :deep(.el-range-input) { min-width: 0; flex: 1 1 0; }
.assembly-range-value :deep(.el-range-separator) { flex: 0 0 auto; }
.range-date-preview { font-size: 12px; line-height: 20px; color: var(--el-text-color-secondary); overflow-wrap: anywhere; }
.assembly-range-footer { display: flex; flex-wrap: wrap; align-items: center; gap: 8px; }
.assembly-range-footer > .assembly-range-hint { flex: 1 1 160px; font-size: 12px; color: var(--el-text-color-secondary); }
.assembly-range-actions { display: flex; gap: 8px; margin-left: auto; flex-shrink: 0; }
.base-config-fields { display: flex; flex-wrap: wrap; gap: 12px 16px; padding: 8px 0 12px; }
.base-config-field { flex: 1 1 calc(50% - 8px); min-width: min(100%, 220px); max-width: 100%; }
.base-config-field.is-full { flex-basis: 100%; min-width: 0; }
.base-config-field > .field-label { display: block; color: var(--el-text-color-secondary); line-height: 20px; margin-bottom: 4px; }
.base-config-field :deep(.el-select) { width: 100%; }
.base-config-path { display: block; max-width: 100%; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; line-height: 24px; }
.base-config-path.is-link { width: 100%; padding: 0; border: 0; background: transparent; text-align: left; font: inherit; line-height: 24px; color: var(--el-color-primary); cursor: pointer; }
.base-config-path.is-link:focus-visible { outline: 2px solid var(--el-color-primary); outline-offset: 2px; }
.base-config-checks { display: flex; flex-wrap: wrap; gap: 4px 16px; }
.base-config-checks :deep(.el-checkbox) { margin-right: 0; }
.base-config-title { display: flex; align-items: center; gap: 12px; min-width: 0; flex: 1; }
.base-config-title > :first-child { flex-shrink: 0; }
.base-config-title-summary { min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; color: var(--el-text-color-secondary); font-size: 12px; }
.base-config-collapse :deep(.el-collapse-item__header) { height: auto; min-height: 40px; line-height: 20px; padding: 2px 0; }
.base-config-collapse :deep(.el-collapse-item__content) { padding-bottom: 0; }
	</style>
