<template>
  <div class="restore-container">
    <el-dialog
      v-model="state.dialog.show"
      :close-on-click-modal="false"
      :show-close="false"
      center
      modal-class="restore-dialog"
      draggable
      width="680px"
    >
      <template #header> </template>
      <div class="restore-item-box">
        <div class="publish-card-item">
          <div class="card-item-box">
            <div class="card-title">
              <el-row>
                <el-col :span="12">{{ state.dialog.title }}</el-col>
                <el-col :span="12">
                  <div class="refresh-btn">
                    <el-button
                      title="清空日志"
                      size="small"
                      text
                      :icon="CircleClose"
                      @click="onRemoveLogs"
                    ></el-button></div
                ></el-col>
              </el-row>
            </div>
            <div
              ref="restoreRemoteLogContentRef"
              class="card-item-content restore-log-content"
            >
              <p v-for="log in logPrintInfo" :class="log.type">
                {{ log.content.value }}
                <el-text
                  :type="
                    log.content.uploadFile.currNumber >=
                    log.content.uploadFile.totalNumber
                      ? 'primary'
                      : 'warning'
                  "
                  size="small"
                  v-if="log.content.uploadFile && log.content.uploadFile.totalNumber > 0"
                  >{{ log.content.uploadFile.prefix
                  }}{{ log.content.uploadFile.currNumber }}/{{
                    log.content.uploadFile.totalNumber
                  }}
                  个文件。</el-text
                >
              </p>
            </div>
          </div>
        </div>
      </div>
      <template #footer>
        <span class="dialog-footer">
          <el-button
            @click="onCancel"
            size="default"
            :disabled="state.dialog.submitTxt === '还原中'"
            >取 消</el-button
          >
          <el-button
            v-if="state.dialog.type !== 'viewer'"
            type="primary"
            @click="onRestore"
            size="default"
            :loading="state.dialog.submitTxt === '还原中'"
            >{{ state.dialog.submitTxt }}</el-button
          >
        </span>
      </template>
    </el-dialog>
  </div>
</template>

<script setup lang="ts" name="restoreRemoteDialog">
import { ref, nextTick, reactive } from "vue";
import { path } from "@tauri-apps/api";
import { CircleClose } from "@element-plus/icons-vue";
import _ from "lodash";
import { acquireWorkspace, finishWorkspace, workspaceInvoke, workspaceScope, type WorkspaceOwner } from "@/utils/workspaceLease";
import { loadPublishSettings } from "@/utils/publishSettings";
import { getRestoreResultMessage } from "@/utils/mcpPending";
import { uploadServerFilesWithRetry } from "@/utils/uploadServerFilesWithRetry";
import { createDeployRecorder } from "@/utils/deployTaskRecorder";
import type { DeployRecorder } from "@/utils/deployTaskRecorder";
import {
  getDefaultSubObject,
  displayOs,
  removeSlash,
  displayEnvironment,
  aesDecrypt,
} from "@/utils/other";
import { useRestoreDb } from "@/database/restore/index";
import { formatDate } from "@/utils/formatTime";
import { ElMessage } from "element-plus";
import {
  buildRemoteBackupCopyCommand,
  parseRemoteBackupCopyResult,
  formatSkippedFileLines,
} from "@/utils/remoteBackupCopy";

// 定义子组件向父组件传值/事件
const emit = defineEmits(["refresh"]);

// 引入项目管理数据库
const restoreDb = useRestoreDb();

// 阶段2：发布任务记录器（source='restore'）
let deployRecorder: DeployRecorder | null = null;

// 定义变量内容
const logPrintInfo = ref<LogPrintType[]>([]);
const restoreRemoteLogContentRef = ref();
const state = reactive<FormDialogType<BackupRemotePublishType>>({
  ruleForm: {
    projectName: "",
    environment: 0,
    publishMode: 0,
    webApiHost: [],
    webClient: [],
    scheduleServer: [],
    spcMonitor: [],
    wpfClient: null,
    isNewVersion: false,
  },
  dialog: {
    show: false,
    type: "edit",
    editId: null,
    title: "还原服务",
    submitTxt: "还 原",
  },
});

// 还原
let restoreOperationId: string | undefined;
let restoring = false;
const onRestore = async (owner?: WorkspaceOwner): Promise<{ success: boolean; message: string }> => {
  if (!state.ruleForm.projectName) return { success: false, message: "备份数据未就绪" };
  if (restoring) return { success: false, message: "正在还原" };
  restoring = true;
  state.dialog.submitTxt = "还原中";
  // 还原结果
  let restoreResult = true;
  try {
    const scopes = workspaceScope(`${removeSlash(await path.appLocalDataDir())}/tempUpload`, "write");
    restoreOperationId = await acquireWorkspace(scopes, undefined, owner?.ownerKind ? owner : undefined);
    // 加载发布设置缓存（供后续服务停止启动 调用点 getRetryArgs 使用）
    await loadPublishSettings();
    onRemoveLogs();
    printInfoLog("项目名称：" + state.ruleForm.projectName);
    printInfoLog("项目环境：" + displayEnvironment(Number(state.ruleForm.environment)));
    printInfoLog("");
    const serviceNames = ["WebApiHost", "ScheduleServer", "WebClient", "SpcMonitor", "WpfClient"].filter(
      (s) => {
        const cfg = (state.ruleForm as any)[s];
        return Array.isArray(cfg) ? cfg.length > 0 : !_.isEmpty(cfg);
      }
    );
    deployRecorder = await createDeployRecorder({
      source: "restore",
      projectName: state.ruleForm.projectName,
      environment: Number(state.ruleForm.environment),
      selectedServices: serviceNames,
    });

    // 还原[WebApiHost]
    restoreResult = await restoreRemoteServer("WebApiHost", state.ruleForm.webApiHost);

    // 还原[ScheduleServer]
    if (restoreResult) {
      restoreResult = await restoreRemoteServer(
        "ScheduleServer",
        state.ruleForm.scheduleServer
      );
    }

    // 还原[WebClient]
    if (restoreResult) {
      restoreResult = await restoreRemoteServer("WebClient", state.ruleForm.webClient);
    }

    // 还原[SpcMonitor]
    if (restoreResult) {
      restoreResult = await restoreRemoteServer("SpcMonitor", state.ruleForm.spcMonitor);
    }

    // 还原[WpfClient]
    if (restoreResult) {
      const _wpf: any = state.ruleForm.wpfClient;
      const wpfObj = Array.isArray(_wpf) ? _wpf[0] : _wpf;
      const wpfDetailId =
        wpfObj && !_.isEmpty(wpfObj)
          ? ((await deployRecorder?.step("WpfClient", "upload", {
              serverName: wpfObj?.serverName,
              remotePath: removeSlash(wpfObj?.publishPath || ""),
            })) ?? null)
          : null;
      restoreResult = await restoreRemoteWpfServer(
        "WpfClient",
        wpfObj,
        state.ruleForm.isNewVersion
      );
      await deployRecorder?.done(wpfDetailId, restoreResult ? "success" : "failed");
    }
  } catch (e: any) {
    restoreResult = false;
    printInfoLog(`还原执行异常：${e?.message ?? e}`, "log-error");
  } finally {
    try {
      if (restoreOperationId) await finishWorkspace(restoreOperationId, restoreResult ? "completed" : "failed");
    } finally {
      restoreOperationId = undefined;
      restoring = false;
    }
    await deployRecorder?.finish(restoreResult ? undefined : "还原未完成");
    state.dialog.submitTxt = "还 原";
  }

  printInfoLog("");
  let restoreData: RowRestoreType = {
    id: null,
    backupId: Number(state.dialog.editId),
    restoreDate: formatDate(new Date(), "YYYY-mm-dd HH:MM:SS"),
    result: restoreResult ? 1 : 0,
    logContent: JSON.stringify(logPrintInfo.value),
  };
  let insertResult = await restoreDb.insertRestore(restoreData);
  if (insertResult.code !== 0) {
    ElMessage.error(insertResult.msg);
  }
  return { success: restoreResult, message: getRestoreResultMessage(logPrintInfo.value, restoreResult) };
};

const restoreRemoteServer = async (
  serviceName: string,
  restoreServers: BackupPublishServerType[] | null
) => {
  if (!restoreServers || restoreServers.length < 1) return true;
  printInfoLog(`正在还原 ${serviceName} 服务.`);
  for (let i = 0; i < restoreServers.length; i++) {
    const restoreServer = restoreServers[i];
    const osName = displayOs(Number(restoreServer.serverOs));
    const username = String(restoreServer.serverAccount);
    const password = await aesDecrypt(String(restoreServer.serverPwd));

    const server = `${restoreServer.serverIp}:${restoreServer.serverPort}`;
    for (let j = 0; j < restoreServer.serverConfigs.length; j++) {
      const serverConfig = restoreServer.serverConfigs[j];
      const serviceIdentity = serverConfig.serverIdentity;
      const pPath = removeSlash(serverConfig.publishPath);
      const rPath = removeSlash(serverConfig.backupPath);
      const detailId = (await deployRecorder?.step(serviceName, "switch", {
        serverName: restoreServer.serverName,
        serverIdentity: serviceIdentity,
        remotePath: removeSlash(serverConfig.publishPath),
      })) ?? null;
      let copyBackFileCommands = new Array<string>();
      let copyBackFileNames = new Array<string>();
      let closeServiceResult = true;
      printInfoLog(`关闭 ${serviceName} 服务中...`);
      if (osName === "Windows") {
        closeServiceResult = await switchWinService(
          username,
          password,
          server,
          serviceIdentity,
          "stop"
        );
      } else {
        closeServiceResult = await switchDockerService(
          username,
          password,
          server,
          serviceIdentity,
          "stop"
        );
      }
      if (!closeServiceResult) {
        printInfoLog(`服务 ${serviceName} 关闭失败.`, "log-error");
        await deployRecorder?.done(detailId, "failed", { errorMessage: "服务关闭失败", step: "switch" });
        state.dialog.submitTxt = "还 原";
        return false;
      }
      for (let bf = 0; bf < serverConfig.publishFiles.length; bf++) {
        const dllFile = serverConfig.publishFiles[bf];
        copyBackFileCommands.push(
          buildRemoteBackupCopyCommand(
            osName,
            `${rPath}/${dllFile}`,
            `${pPath}/${dllFile}`,
            null,
            false
          )
        );
        copyBackFileNames.push(dllFile);
      }
      printInfoLog(`服务 ${serviceName} 已关闭.`, "log-success");
      await deployRecorder?.done(detailId, "running", { step: "copy" });
      printInfoLog(`服务 ${serviceName} 还原中.`);
      const skippedFiles = new Array<string>();
      for (let cp = 0; cp < copyBackFileCommands.length; cp++) {
        const copyCommand = copyBackFileCommands[cp];
        const execRemoteCmdResult = await workspaceInvoke(restoreOperationId, "execute_remote_command", {
          username,
          password,
          server,
          command: copyCommand,
        });
        if (execRemoteCmdResult.code !== 0) {
          printInfoLog(
            `服务 ${serviceName} 还原失败：${execRemoteCmdResult.data}`,
            "log-error"
          );
          console.error(execRemoteCmdResult.data);
          await deployRecorder?.done(detailId, "failed", { errorMessage: `服务 ${serviceName} 还原失败：${execRemoteCmdResult.data}`, step: "copy" });
          state.dialog.submitTxt = "还 原";
          return false;
        }
        const copyResult = parseRemoteBackupCopyResult(execRemoteCmdResult.data);
        if (copyResult === "failed") {
          printInfoLog(
            `服务 ${serviceName} 还原失败：${copyBackFileNames[cp]}`,
            "log-error"
          );
          await deployRecorder?.done(detailId, "failed", { errorMessage: `服务 ${serviceName} 还原失败：${copyBackFileNames[cp]}`, step: "copy" });
          state.dialog.submitTxt = "还 原";
          return false;
        }
        if (copyResult === "skipped") skippedFiles.push(copyBackFileNames[cp]);
      }
      formatSkippedFileLines(skippedFiles, "备份中不存在").forEach((line) => {
        printInfoLog(line, "log-warning");
      });
      printInfoLog(
        `已成功将  ${serviceName} 服务的${copyBackFileCommands.length - skippedFiles.length}个备份文件还原到部署路径.`,
        "log-success"
      );
      await deployRecorder?.done(detailId, "running", { step: "switch" });
      printInfoLog(`服务 ${serviceName} 正在启动.`);
      let startServiceResult = true;
      if (osName === "Windows") {
        startServiceResult = await switchWinService(
          username,
          password,
          server,
          serviceIdentity,
          "start"
        );
      } else {
        startServiceResult = await switchDockerService(
          username,
          password,
          server,
          serviceIdentity,
          "start"
        );
      }
      if (!startServiceResult) {
        printInfoLog(`服务 ${serviceName} 启动失败.`, "log-error");
        await deployRecorder?.done(detailId, "failed", { errorMessage: "服务启动失败", step: "switch" });
        return false;
      }
      printInfoLog(`服务 ${serviceName} 还原成功.`, "log-success");
      await deployRecorder?.done(detailId, "success");
      printInfoLog("");
    }
  }
  return true;
};

// 远程Wpf服务还原
const restoreRemoteWpfServer = async (
  serviceName: string,
  restoreServer: BackupPublishWpfType | null,
  isNewVersion: boolean | null = false
) => {
  if (!restoreServer || !restoreServer.serverName) return true;

  printInfoLog(`正在还原 ${serviceName} 服务.`);
  const osName = displayOs(Number(restoreServer.serverOs));
  const username = restoreServer.serverAccount;
  const password = await aesDecrypt(String(restoreServer.serverPwd));
  const server = `${restoreServer.serverIp}:${restoreServer.serverPort}`;

  const pPath = removeSlash(restoreServer.publishPath);
  const rPath = removeSlash(restoreServer.backupPath);

  // 创建一个临时还原目录
  const tempRestoreDir = `${pPath}/tempRestore`;
  let tempRestoreDirCmd;
  if (osName == "Windows") {
    tempRestoreDirCmd = `if not exist "${tempRestoreDir}" mkdir "${tempRestoreDir}"`;
    tempRestoreDirCmd = tempRestoreDirCmd.replace(/\//g, "\\");
  } else {
    tempRestoreDirCmd = `mkdir -p ${tempRestoreDir}`;
  }
  await workspaceInvoke(restoreOperationId, "execute_remote_command", {
    username,
    password,
    server,
    command: tempRestoreDirCmd,
  });

  // 解压到临时还原目录
  let zipCmds = new Array<string>();
  let moduleNames = new Array<string>();
  let restoreFileMsg = new Array<string>();
  let unzipPluginsNum = 0;
  for (let bk = 0; bk < restoreServer.publishFiles.length; bk++) {
    const publishFile = restoreServer.publishFiles[bk];
    // 创建目录
    let createBkDirCmd, zipFileName, tempRestoreDirPath, zipCmd;
    if (publishFile.dirName == "Domain" || publishFile.dirName == "UI") {
      tempRestoreDirPath = `${tempRestoreDir}/Plugins`;
      zipFileName = `Plugins.zip`;

      if (osName == "Windows") {
        createBkDirCmd = `if not exist "${tempRestoreDirPath}" mkdir "${tempRestoreDirPath}"`;
        createBkDirCmd = createBkDirCmd.replace(/\//g, "\\");
        // tar 在部分 Windows 旧版本不支持 zip，改用 PowerShell 原生压缩
        const winZipOut1 = `${pPath}/${zipFileName}`.replace(/\//g, "\\");
        const winPluginsDir = tempRestoreDirPath.replace(/\//g, "\\");
        zipCmd = `powershell -NoProfile -Command "Compress-Archive -Path '${winPluginsDir}\\Domain','${winPluginsDir}\\UI' -DestinationPath '${winZipOut1}' -Force"`;
      } else {
        createBkDirCmd = `mkdir -p ${tempRestoreDirPath}`;
        zipCmd = `cd ${tempRestoreDirPath} && zip -r ${pPath}/${zipFileName} Domain UI`;
      }

      moduleNames.push("Plugins");
      unzipPluginsNum++;
    } else {
      tempRestoreDirPath = `${tempRestoreDir}/${publishFile.dirName}`;
      zipFileName = `${publishFile.dirName}.zip`;

      if (osName == "Windows") {
        createBkDirCmd = `if not exist "${tempRestoreDirPath}" mkdir "${tempRestoreDirPath}"`;
        createBkDirCmd = createBkDirCmd.replace(/\//g, "\\");
        // tar 在部分 Windows 旧版本不支持 zip，改用 PowerShell 原生压缩
        const winZipOut2 = `${pPath}/${zipFileName}`.replace(/\//g, "\\");
        let winItemParent = tempRestoreDirPath.replace(/\//g, "\\");
        if (
          isNewVersion &&
          (publishFile.dirName == "Plugins" || publishFile.dirName == "Lib")
        ) {
          winItemParent = tempRestoreDir.replace(/\//g, "\\");
        }
        zipCmd = `powershell -NoProfile -Command "Compress-Archive -Path '${winItemParent}\\${publishFile.dirName}' -DestinationPath '${winZipOut2}' -Force"`;
      } else {
        createBkDirCmd = `mkdir -p "${tempRestoreDirPath}"`;

        zipCmd = `cd ${tempRestoreDirPath} && zip -r ${pPath}/${zipFileName} ${publishFile.dirName}`;
        if (
          isNewVersion &&
          (publishFile.dirName == "Plugins" || publishFile.dirName == "Lib")
        ) {
          zipCmd = `cd ${tempRestoreDir} && zip -r ${pPath}/${zipFileName} ${publishFile.dirName}`;
        }
      }

      moduleNames.push(publishFile.dirName);
    }
    zipCmds.push(zipCmd);

    if (zipFileName != "Plugins.zip" || unzipPluginsNum == 1 || isNewVersion) {
      await workspaceInvoke(restoreOperationId, "execute_remote_command", {
        username,
        password,
        server,
        command: createBkDirCmd,
      });
    }

    let unZipCmd;
    let copyCmds = new Array<string>();
    let copyFileNames = new Array<string>();
    if (osName === "Windows") {
      // tar (bsdtar) 在部分 Windows 旧版本不支持 zip，改用 PowerShell 原生解压
      let winZipPath = `${pPath}/${zipFileName}`.replace(/\//g, "\\");
      let winDstDir = tempRestoreDirPath.replace(/\//g, "\\");
      if (
        isNewVersion &&
        (publishFile.dirName == "Plugins" || publishFile.dirName == "Lib")
      ) {
        winDstDir = `${removeSlash(tempRestoreDir)}/${publishFile.dirName}`.replace(
          /\//g,
          "\\"
        );
      }
      unZipCmd = `powershell -NoProfile -Command "Expand-Archive -Path '${winZipPath}' -DestinationPath '${winDstDir}' -Force"`;
      for (let m = 0; m < publishFile.files.length; m++) {
        const copyFile = `${rPath}/${publishFile.dirName}/${publishFile.files[m]}`;

        let cDirName = `/${publishFile.dirName}`;
        if (
          isNewVersion &&
          (publishFile.dirName == "Plugins" || publishFile.dirName == "Lib")
        ) {
          cDirName = "";
        }

        copyCmds.push(
          buildRemoteBackupCopyCommand(
            osName,
            copyFile,
            `${tempRestoreDirPath}${cDirName}/${publishFile.files[m]}`,
            null,
            false
          )
        );
        copyFileNames.push(publishFile.files[m]);
      }
    } else {
      unZipCmd = `unzip -o ${pPath}/${zipFileName} -d ${tempRestoreDirPath}`;
      if (
        isNewVersion &&
        (publishFile.dirName == "Plugins" || publishFile.dirName == "Lib")
      ) {
        unZipCmd = `unzip -o ${pPath}/${zipFileName} -d ${removeSlash(tempRestoreDir)}/${
          publishFile.dirName
        }`;
      }

      for (let m = 0; m < publishFile.files.length; m++) {
        const copyFile = `${rPath}/${publishFile.dirName}/${publishFile.files[m]}`;

        let cDirName = `/${publishFile.dirName}`;
        if (
          isNewVersion &&
          (publishFile.dirName == "Plugins" || publishFile.dirName == "Lib")
        ) {
          cDirName = "";
        }

        copyCmds.push(
          buildRemoteBackupCopyCommand(
            osName,
            copyFile,
            `${tempRestoreDirPath}${cDirName}/${publishFile.files[m]}`,
            null,
            false
          )
        );
        copyFileNames.push(publishFile.files[m]);
      }
    }

    // 解压
    if (zipFileName != "Plugins.zip" || unzipPluginsNum == 1 || isNewVersion) {
      const unZipCmdResult = await workspaceInvoke(restoreOperationId, "execute_remote_command", {
        username,
        password,
        server,
        command: unZipCmd,
      });
      if (unZipCmdResult.code !== 0) {
        printInfoLog(
          `服务[${serviceName}]解压[${zipFileName}]失败：${unZipCmdResult.data}`,
          "log-error"
        );
        return false;
      }
    }

    // 还原文件
    const skippedFiles = new Array<string>();
    for (let cp = 0; cp < copyCmds.length; cp++) {
      const execRemoteCmdResult = await workspaceInvoke(restoreOperationId, "execute_remote_command", {
        username,
        password,
        server,
        command: copyCmds[cp],
      });
      if (execRemoteCmdResult.code !== 0) {
        printInfoLog(
          `服务[${serviceName}]还原失败：${execRemoteCmdResult.data}`,
          "log-error"
        );
        return false;
      }
      const copyResult = parseRemoteBackupCopyResult(execRemoteCmdResult.data);
      if (copyResult === "failed") {
        printInfoLog(
          `服务[${serviceName}]还原失败：${copyFileNames[cp]}`,
          "log-error"
        );
        return false;
      }
      if (copyResult === "skipped") skippedFiles.push(copyFileNames[cp]);
    }
    formatSkippedFileLines(skippedFiles, "备份中不存在").forEach((line) => {
      printInfoLog(line, "log-warning");
    });
    restoreFileMsg.push(`${publishFile.dirName}：${copyCmds.length - skippedFiles.length}个`);
  }

  // 重新压缩
  zipCmds = [...new Set(zipCmds)];
  for (let z = 0; z < zipCmds.length; z++) {
    const zipCmd = zipCmds[z];
    const execRemoteCmdResult = await workspaceInvoke(restoreOperationId, "execute_remote_command", {
      username,
      password,
      server,
      command: zipCmd,
    });
    if (execRemoteCmdResult.code !== 0) {
      printInfoLog(
        `服务[${serviceName}]压缩失败：${execRemoteCmdResult.data}`,
        "log-error"
      );
      return false;
    }
  }

  // 删除一个临时还原目录
  let delTempRestoreDirCmd;
  if (osName === "Windows") {
    const rmPath = tempRestoreDir.replace(/\//g, "\\");
    delTempRestoreDirCmd = `if exist "${rmPath}" rd /s /q "${rmPath}"`;
  } else {
    delTempRestoreDirCmd = `rm -rf ${tempRestoreDir}`;
  }
  const delTempRestoreDirResult = await workspaceInvoke(restoreOperationId, "execute_remote_command", {
    username,
    password,
    server,
    command: delTempRestoreDirCmd,
  });
  if (delTempRestoreDirResult.code !== 0) {
    printInfoLog(
      `服务[${serviceName}]删除临时还原目录失败：${delTempRestoreDirResult.data}`,
      "log-warning"
    );
  }
  printInfoLog(
    `已成功将备份文件【${restoreFileMsg.join("、")}】还原到部署路径.`,
    "log-success"
  );

  /* 更新版本号 */
  // 创建一个临时(上传)目录
  const tempUploadPath = removeSlash(`${await path.appLocalDataDir()}`);
  const tempUploadDir = `${tempUploadPath}/tempUpload`;
  const tempPublishDirExists = await workspaceInvoke(restoreOperationId, "exists", {
    path: tempUploadDir,
  });
  if (tempPublishDirExists.code === 0) {
    await workspaceInvoke(restoreOperationId, "delete_paths", {
      paths: [tempUploadDir],
    });
  }
  let createTempPathResult = await createDir(tempUploadDir);
  if (!createTempPathResult) {
    printInfoLog(`创建临时缓存目录失败：${tempUploadDir}`, "log-error");
    return false;
  }

  // 从服务器下载[Manifest.xml]
  let remoteManifestFile = `${pPath}/Manifest.xml`;
  let localManifestFile = `${tempUploadDir}/Manifest.xml`;
  const downloadServerFileResult = await workspaceInvoke(restoreOperationId, "download_server_files", {
    username,
    password,
    server,
    remotePaths: [remoteManifestFile],
    localPaths: [localManifestFile],
  });
  if (downloadServerFileResult.code !== 0) {
    printInfoLog(
      `获取远程服务文件失败：[${downloadServerFileResult.data}].`,
      "log-error"
    );
    return false;
  }
  // 升级版本号
  moduleNames = [...new Set(moduleNames)];
  for (let o = 0; o < moduleNames.length; o++) {
    const dirName = moduleNames[o];
    printInfoLog(`正在更新 ${dirName} 模块版本号.`);
    const upgradePluginsVersionResult = await workspaceInvoke(restoreOperationId, "upgrade_module_version", {
      filePath: localManifestFile,
      moduleName: dirName,
    });
    if (upgradePluginsVersionResult.code !== 0) {
      printInfoLog(
        `更新 ${dirName}.zip 版本号失败：${upgradePluginsVersionResult.data}.`,
        "log-error"
      );
      return false;
    }
    printInfoLog(
      `已将 ${dirName} 版本号更新为 ${upgradePluginsVersionResult.data}.`,
      "log-success"
    );
  }

  // 将本地 Manifest.xml 上传到服务器
  printInfoLog("正在将 Manifest.xml 上传到服务器.");
  const uploadManifestFileResult = await uploadServerFilesWithRetry({
        workspaceOperationId: restoreOperationId,
    localPaths: [localManifestFile],
    remotePaths: [remoteManifestFile],
    username,
    password,
    server,
  });
  if (uploadManifestFileResult.code !== 0) {
    printInfoLog(
      `文件 Manifest.xml 上传失败：${uploadManifestFileResult.data}.`,
      "log-error"
    );
    return false;
  }
  printInfoLog("已将 Manifest.xml 上传到服务器.", "log-success");
  // 删除 Manifest.xml 文件
  await workspaceInvoke(restoreOperationId, "delete_paths", {
    paths: [localManifestFile],
  });
  printInfoLog(`服务 ${serviceName} 还原成功.`);
  printInfoLog("");

  return true;
};

// 切换Windows服务
const switchWinService = async (
  username: string,
  password: string,
  server: string,
  serviceName: string,
  action: "stop" | "start"
) => {
  const isStop = await isWinServiceStop(username, password, server, serviceName);
  if (action == "stop" && isStop) return true;
  if (action == "start" && !isStop) return true;

  // 使用 sc stop/start 代替 net stop/start，避免 SSH 会话中执行不彻底的问题
  const switchServerResult = await workspaceInvoke(restoreOperationId, "execute_remote_command", {
    username,
    password,
    server,
    command: `sc ${action} "${serviceName}"`,
  });
  if (switchServerResult.code !== 0) {
    printInfoLog(switchServerResult.data, "log-error");
    return false;
  }

  // 轮询等待服务达到目标状态（sc 命令为非阻塞，需轮询确认）
  const maxRetries = 30;
  const retryInterval = 2000;
  for (let i = 0; i < maxRetries; i++) {
    await new Promise((resolve) => setTimeout(resolve, retryInterval));
    const stopped = await isWinServiceStop(username, password, server, serviceName);
    if (action === "stop" && stopped) return true;
    if (action === "start" && !stopped) return true;
  }

  printInfoLog(
    `服务 ${serviceName} ${action === "stop" ? "关闭" : "启动"}超时，请手动检查.`,
    "log-warning"
  );
  return false;
};

// 切换Docker服务
const switchDockerService = async (
  username: string,
  password: string,
  server: string,
  serviceName: string,
  action: "stop" | "start"
) => {
  const switchServerResult = await workspaceInvoke(restoreOperationId, "execute_remote_command", {
    username,
    password,
    server,
    command: `docker ${action} ${serviceName}`,
  });
  if (switchServerResult.code !== 0) printInfoLog(switchServerResult.data, "log-error");
  return switchServerResult.code === 0;
};

// 验证[Windows]服务是否已关闭
const isWinServiceStop = async (
  username: string,
  password: string,
  server: string,
  serviceName: string
) => {
  const invokeResult = await workspaceInvoke<string>(restoreOperationId, "execute_remote_command", {
    username,
    password,
    server,
    command: `sc query "${serviceName}"`,
  });
  if (invokeResult.data.includes("STOPPED")) {
    return true;
  }
  return false;
};

/**
 * 打印日志信息
 * @param content 日志内容
 * @param type：log-info、log-warning、log-error、log-success
 */
const printInfoLog = (
  content: string,
  type: "log-info" | "log-warning" | "log-error" | "log-success" = "log-info"
) => {
  let logContent = content
    ? `[${formatDate(new Date(), "YYYY-mm-dd HH:MM:SS")}] ${content}`
    : "　";
  let logInfo: LogPrintType = {
    type,
    content: {
      value: logContent,
      uploadFile: {
        currNumber: 0,
        totalNumber: 0,
      },
    },
  };
  logPrintInfo.value.push(logInfo);
  nextTick(() => {
    restoreRemoteLogContentRef.value.scrollTop =
      restoreRemoteLogContentRef.value.scrollHeight;
  });
  return logPrintInfo.value.length - 1;
};

// 清空日志
const onRemoveLogs = async () => {
  logPrintInfo.value = [];
};

// 创建目录
const createDir = async (path: string) => {
  const pathExists = await workspaceInvoke(restoreOperationId, "exists", { path });
  if (pathExists.code === 0) {
    await workspaceInvoke(restoreOperationId, "delete_paths", {
      paths: [path],
    });
  }
  return await workspaceInvoke(restoreOperationId, "create_dir", { path });
};

// 打开弹窗
const openDialog = (backupId: number, row: BackupRemotePublishType) => {
  /* Start: 重置表单内容 */
  state.ruleForm = getDefaultSubObject(state.ruleForm);
  state.dialog.editId = backupId;
  state.dialog.type = "edit";
  /* End: 重置表单内容 */
  nextTick(() => {
    state.ruleForm = row;
    state.dialog.show = true;
  });
};

// 关闭弹窗
const closeDialog = () => {
  state.dialog.show = false;
};

// 取消
const onCancel = () => {
  closeDialog();
};

// 暴露变量
defineExpose({
  openDialog,
  autoRestore: onRestore,
});
</script>
<style lang="scss">
.el-overlay .el-overlay-dialog .el-dialog .el-dialog__body {
  padding: 0px !important;
}
</style>
<style lang="scss" scoped>
.restore-item-box {
  .publish-card-item {
    width: 100%;
    // height: 130px;
    border-radius: 4px;
    transition: all ease 0.3s;
    overflow: hidden;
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
      .refresh-btn {
        width: 100%;
        text-align: right;
      }
    }
    .card-item-content {
      height: 260px;
      overflow-y: auto;
      padding: 10px;
      .card-item-env {
        width: 100%;
        text-align: center;
        background-color: #fbfbfb;
        padding: 10px 0px;
      }
      .card-item-appconfig {
        width: 100%;
        margin-top: 15px;
        .table-appconfig {
          width: 100%;
          border-collapse: collapse;
          tr {
            th {
              background-color: #fbfbfb;
              font-weight: 500;
              text-align: right;
              font-size: 14px;
              width: 110px;
              padding: 10px 5px;
              border: 1px solid #eeeeee;
            }
            td {
              font-size: 14px;
              text-align: left;
              padding: 0px 5px;
              border: 1px solid #eeeeee;
              word-wrap: break-word;
              word-break: break-all;
            }
          }
        }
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
    .restore-log-content {
      box-sizing: border-box;
      background-color: #545c64;
      counter-reset: line-number;
      padding-right: 1em;
      text-align: left;
      // white-space: nowrap;
    }
  }
}
</style>
