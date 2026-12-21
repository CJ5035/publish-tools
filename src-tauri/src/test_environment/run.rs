use super::config_profile::{self, identifier, invalid_input, BackendSource, Component, WebMode};
use super::{connector, TestEnvError};
use chrono::{SecondsFormat, Utc};
use rmcp::schemars;
use rusqlite::{params, Connection, OptionalExtension, Row, TransactionBehavior};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StartRequest {
    pub(super) profile_id: String,
    request_id: String,
    pub(super) components: Vec<Component>,
    pub(super) web_client_mode: Option<WebMode>,
    pub(super) web_account_alias: Option<String>,
    pub(super) pda_account_alias: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) web_auto_login: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) web_backend_source: Option<BackendSource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) pda_backend_source: Option<BackendSource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) expected_revision: Option<i64>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RunRequest {
    pub(super) run_id: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LogsRequest {
    run_id: String,
    cursor: Option<i64>,
    limit: Option<i64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListRequest {
    pub(super) profile_id: Option<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Snapshot {
    pub revision: i64,
    pub project_id: i64,
    pub project_name: String,
    pub environment: u8,
    pub profile_name: String,
    pub components: Vec<Component>,
    pub config: serde_json::Value,
    pub connectors: Vec<SnapshotConnector>,
    pub credential_refs: Vec<String>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SnapshotConnector {
    #[serde(flatten)]
    pub item: connector::ConnectorItem,
    pub credential_ref: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SnapshotReferences {
    pub credential_refs: Vec<String>,
}

#[derive(Deserialize)]
struct SnapshotSummary {
    components: Vec<Component>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RunSummary {
    pub(super) run_id: String,
    profile_id: String,
    pub(super) status: String,
    stage: String,
    components: Vec<Component>,
    checks: Vec<RunCheck>,
    error: Option<TestEnvError>,
    attention: Option<TestEnvError>,
    readiness: Option<String>,
    clients: Vec<serde_json::Value>,
    resources: Vec<ResourceSummary>,
    cleanup: String,
    updated_utc: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct RunCheck {
    pub code: String,
    pub component: Option<Component>,
    pub status: CheckStatus,
    pub checked_utc: String,
    pub source: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
pub(super) enum CheckStatus {
    Verified,
    Unverified,
    Failed,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct ResourceSummary {
    resource_id: String,
    component: String,
    resource_key: String,
    phase: String,
    vs_owner: String,
    host_owner: String,
    solution_path: Option<String>,
    project_path: Option<String>,
    endpoint: Option<String>,
    local_port: Option<u16>,
    vs_pid: Option<u32>,
    vs_created: Option<String>,
    host_pid: Option<u32>,
    host_created: Option<String>,
    updated_utc: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ResourceIntent {
    pub component: String,
    pub solution_path: Option<String>,
    pub project_path: Option<String>,
    pub endpoint: String,
    pub ports: Vec<u16>,
    pub external: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LogPage {
    items: Vec<LogItem>,
    next_cursor: i64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LogItem {
    seq: i64,
    stage: String,
    code: String,
    message: String,
    created_utc: String,
}

const SUMMARY: &str =
    "SELECT id,profile_id,status,stage,snapshot_json,error_code,cleanup,updated_utc,
    checks_json,readiness,attention_code,
    (SELECT json_group_array(json_object(
       'resourceId',s.id,'component',s.component,'resourceKey',s.resource_key,
       'phase',s.phase,'vsOwner',s.vs_owner,'hostOwner',s.host_owner,
       'solutionPath',s.solution_path,'projectPath',s.project_path,'endpoint',s.endpoint,
       'localPort',s.local_port,'vsPid',coalesce(s.vs_pid,p.vs_pid),
       'vsCreated',CAST(coalesce(s.vs_created,p.vs_created) AS TEXT),
       'hostPid',s.host_pid,'hostCreated',CAST(s.host_created AS TEXT),'updatedUtc',s.updated_utc))
     FROM (SELECT * FROM t_test_env_resource WHERE run_id=r.id ORDER BY component,resource_key) s
     LEFT JOIN t_test_env_resource p ON s.vs_owner='shared'
       AND p.id=json_extract(s.intent_json,'$.sharedVsResource') AND p.run_id=s.run_id
       AND p.component='WebApiHost' AND p.resource_key='host')
,(SELECT json_group_array(json_object(
       'component',CASE b.component WHEN 'PdaBrowser' THEN 'PDA' ELSE 'WebClient' END,
       'readiness',CASE WHEN r.status='Ready' AND r.cancel_requested=0 AND b.phase='Running' THEN r.readiness END,
       'sessionRef',CASE WHEN r.status='Ready' AND r.cancel_requested=0 AND r.readiness='LoggedInTestable'
          AND b.phase='Running' AND json_extract(b.intent_json,'$.sessionName')='smom-'||r.id||CASE b.component WHEN 'PdaBrowser' THEN '-pda' ELSE '-web' END
          THEN json_extract(b.intent_json,'$.sessionName') END,
       'userCode',json_extract(b.intent_json,'$.userCode'),'invOrgId',json_extract(b.intent_json,'$.invOrgId'),
       'probe',json_extract(b.intent_json,'$.probe'),'checkedUtc',json_extract(b.intent_json,'$.checkedUtc')))
       FROM t_test_env_resource b WHERE b.run_id=r.id AND b.resource_key='browser'
         AND b.component IN ('WebBrowser','PdaBrowser') AND json_extract(b.intent_json,'$.verified')=1)
    FROM t_test_env_run r";

impl StartRequest {
    fn normalize(&mut self) -> Result<String, TestEnvError> {
        self.profile_id = identifier(&self.profile_id)?;
        self.request_id = identifier(&self.request_id)?;
        self.components.sort_unstable();
        if self.components.is_empty() || self.components.windows(2).any(|pair| pair[0] == pair[1]) {
            return Err(invalid_input());
        }
        for value in [&mut self.web_account_alias, &mut self.pda_account_alias]
            .into_iter()
            .flatten()
        {
            *value = value.trim().to_owned();
            if value.is_empty() {
                return Err(invalid_input());
            }
        }
        let bytes = serde_json::to_vec(self).map_err(|_| TestEnvError::unavailable())?;
        Ok(format!("{:x}", Sha256::digest(bytes)))
    }
}

pub(super) fn now() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Nanos, true)
}

pub(super) fn error(code: &str) -> TestEnvError {
    let message = match code {
        "ComponentDriverUnavailable" => "当前版本还没有可用的组件启动驱动",
        "Interrupted" => "应用异常退出，已检查本轮占用及文件变更",
        "RestoreConflict" => "临时文件的当前状态需要人工核对",
        "OwnershipUnknown" => {
            "尚未确认进程已退出。请检查本轮 VS 是否有未保存的文档或仍在调试，处理后点「重新核对」"
        }
        "RecoveryUnavailable" => "暂无法核对或恢复本轮工作区",
        "RunNotFound" => "运行记录不存在",
        "RequestConflict" => "此请求编号已用于不同的启动参数",
        "WorkspaceBusy" => "本轮测试需要的工作区正在被占用",
        "ResourceBusy" => "本轮测试需要的组件已被占用",
        "WorkspaceScopeUnverified" => "无法核对本轮测试的工作区路径",
        "MissingDependency" => "使用本轮 API 时必须同时选择 WebApiHost",
        "Cancelled" => "本轮已请求停止",
        "ConnectorUnavailable" => "连接器未返回符合协议的只读结果",
        "DatabaseQueryFailed" => "数据库只读查询失败",
        "ConnectorRateLimited" => "数据库连接器限流",
        "ConnectorTimeout" => "数据库连接超时",
        "ConnectorProtocolError" => "数据库返回格式异常",
        "LicenseMetadataUnverified" => "无法核验许可对象",
        "UnsupportedDatabaseType" => {
            "测试预检仅支持 SQL Server 和 Oracle，请核对 MCP 项目与本机数据库驱动"
        }
        "ApiProbeFailed" => "API 宿主未返回预期的响应",
        "DebugPaused" => "Visual Studio 已暂停，请继续调试后重试",
        "HostRedirectRejected" => "宿主重定向超出允许范围，已停止测试",
        "HostProbeFailed" => "宿主未返回符合预期的只读探测结果",
        "LocalApiVsUnverified" => {
            "已有本机 API 必须通过 Visual Studio 调试启动，并保持在同一调试会话中"
        }
        "HostExited" => "本轮宿主已退出或目标发生变化",
        "BuildFailed" => "Visual Studio 构建未成功或构建输出证据不一致",
        "LicenseChanged" => "本轮观察到未授权记录增加",
        "IdentityUnverified" => "服务端账号或组织证据不足",
        "HomeIdentityMismatch" => {
            "首页显示的账号与本轮选择不一致，已停止测试。请核对测试账号和登录缓存"
        }
        "HomeIdentityMissing" => "无法读取首页右上角账号，请确认首页已加载后继续验证",
        "SolutionOpenTimeout" => "Visual Studio 打开解决方案超时，程序将自动核对并恢复临时文件",
        "HelperTimeout" => "等待 Visual Studio 或本机辅助程序响应超时",
        "IdentityMismatch" => "服务端登录编码与所选账号不一致",
        "OrganizationMismatch" => "服务端当前库存组织与预期不一致",
        "BusinessProbeFailed" => "同一会话的只读业务验证未通过",
        "AuthenticationFailed" => "服务端拒绝了登录请求",
        "LoginTransportFailed" => "登录请求或浏览器通信失败",
        "LoginButtonUnavailable" => "登录按钮尚未就绪、被遮挡或无法唯一定位，请检查页面后重试",
        "LoginFillFailed" => "登录表单未接受输入，请检查页面状态",
        "LoginRequestMissing" => "未观察到登录请求，可在原窗口手动登录后继续验证",
        "LoginResponseMissing" => "未取得登录响应，无法核实账号和组织",
        "LoginChanged" => "检测到多次登录提交，请确认后在原窗口继续验证",
        "LoginNavigationTimeout" => "账号和组织已通过校验，但浏览器仍停留在登录页",
        "WebMenuTimeout" => "登录后未取得有效的 GetNavMenus 响应，请检查首页加载或菜单接口",
        "LoginTimeout" => "等待登录响应超时",
        "SessionExpired" => "已核验的浏览器会话失效",
        "BackendRequestUnverified" => "未核实本次请求抵达目标后台",
        "BrowserUnavailable" => "无法准备自动登录环境，请检查本机 BrowserAct 和 Chrome 是否可用",
        "MissingExecutable" => "Node 或配套 npm 不可用",
        "PortOccupied" => "本轮预订的端口已被占用",
        "MissingCredential" | "CredentialUnavailable" => "请重新保存选中账号的凭据",
        "InvalidAccount" => "请选择唯一的测试账号",
        "DatabaseIdentityUnverified" => "测试数据库身份未核实",
        "UnsupportedScriptEncoding" => "开发脚本须使用可逆的 UTF-8 编码",
        "PdaScriptAmbiguous" => "无法唯一核实 PDA 入口、登录调用或开发代理",
        _ => "测试运行执行失败",
    };
    TestEnvError::new(code, message)
}

fn summary_row(row: &Row<'_>) -> rusqlite::Result<RunSummary> {
    let raw: String = row.get(4)?;
    let snapshot: SnapshotSummary = serde_json::from_str(&raw).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(4, rusqlite::types::Type::Text, Box::new(error))
    })?;
    let status: String = row.get(2)?;
    let recorded_error = row.get::<_, Option<String>>(5)?.as_deref().map(error);
    let attention_code: Option<String> = row.get(10)?;
    let attention = attention_code
        .as_deref()
        .map(error)
        .or_else(|| (status == "NeedsAttention").then(|| error("RestoreConflict")));
    let mut checks: Vec<RunCheck> = json_column(row, 8)?;
    let updated_utc: String = row.get(7)?;
    if let Some(previous) = recorded_error
        .as_ref()
        .filter(|e| checks.is_empty() && e.code == "ComponentDriverUnavailable")
    {
        checks.push(RunCheck {
            code: previous.code.clone(),
            component: None,
            status: CheckStatus::Failed,
            checked_utc: updated_utc.clone(),
            source: "worker".into(),
            message: previous.message.clone(),
            field: None,
        });
    }
    let error = if status == "NeedsAttention" && attention_code.is_none() {
        attention.clone()
    } else {
        recorded_error
    };
    Ok(RunSummary {
        run_id: row.get(0)?,
        profile_id: row.get(1)?,
        status,
        stage: row.get(3)?,
        components: snapshot.components,
        checks,
        error,
        attention,
        readiness: row.get(9)?,
        clients: json_column(row, 12)?,
        resources: json_column(row, 11)?,
        cleanup: row.get(6)?,
        updated_utc,
    })
}

fn json_column<T: serde::de::DeserializeOwned>(
    row: &Row<'_>,
    column: usize,
) -> rusqlite::Result<T> {
    serde_json::from_str(row.get_ref(column)?.as_str()?).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(
            column,
            rusqlite::types::Type::Text,
            Box::new(error),
        )
    })
}

pub(super) fn status(db: &Connection, run_id: &str) -> Result<RunSummary, TestEnvError> {
    let run_id = identifier(run_id)?;
    db.query_row(&format!("{SUMMARY} WHERE id=?1"), [run_id], summary_row)
        .optional()?
        .ok_or_else(|| error("RunNotFound"))
}

pub(super) fn without_sessions(mut summary: RunSummary) -> RunSummary {
    for client in &mut summary.clients {
        client["sessionRef"] = serde_json::Value::Null;
    }
    summary
}

pub(super) fn list(
    db: &Connection,
    profile_id: Option<&str>,
) -> Result<Vec<RunSummary>, TestEnvError> {
    let profile_id = profile_id.map(identifier).transpose()?;
    let mut stmt = db.prepare(&format!(
        "{SUMMARY} WHERE (?1 IS NULL OR profile_id=?1) ORDER BY created_utc DESC,id DESC"
    ))?;
    let rows = stmt.query_map([profile_id], summary_row)?;
    rows.map(|row| row.map(without_sessions))
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(Into::into)
}

#[cfg(test)]
fn accept(db: &mut Connection, request: StartRequest) -> Result<(RunSummary, bool), TestEnvError> {
    accept_gated(db, request, true)
}

pub(super) fn accept_gated(
    db: &mut Connection,

    mut request: StartRequest,
    allowed: bool,
) -> Result<(RunSummary, bool), TestEnvError> {
    let hash = request.normalize()?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let existing: Option<(String, String)> = tx
        .query_row(
            "SELECT id,request_hash FROM t_test_env_run WHERE request_id=?1",
            [&request.request_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    if let Some((id, previous_hash)) = existing {
        if previous_hash != hash {
            return Err(error("RequestConflict"));
        }
        let summary = status(&tx, &id)?;
        tx.commit()?;
        return Ok((without_sessions(summary), false));
    }

    if !allowed {
        return Err(super::closing("ShuttingDown".into()));
    }
    if request.web_client_mode.is_some() && !request.components.contains(&Component::WebClient) {
        return Err(invalid_input());
    }
    let snapshot = config_profile::snapshot(&tx, &request)?;
    let raw = serde_json::to_string(&snapshot).map_err(|_| TestEnvError::unavailable())?;
    let id = Uuid::new_v4().to_string();
    tx.execute(
        "INSERT INTO t_test_env_run(id,request_id,request_hash,profile_id,revision,snapshot_json,status,stage,cleanup,created_utc,updated_utc)
         VALUES(?1,?2,?3,?4,?5,?6,'Accepted','Accepted','Pending',?7,?7)",
        params![id, request.request_id, hash, request.profile_id, snapshot.revision, raw, now()],
    )?;
    append(&tx, &id, "Accepted", "Accepted", "已受理启动请求")?;
    let summary = status(&tx, &id)?;
    tx.commit()?;
    Ok((summary, true))
}

pub(super) fn append(
    db: &Connection,
    id: &str,
    stage: &str,
    code: &str,
    message: &str,
) -> rusqlite::Result<()> {
    db.execute(
        "INSERT INTO t_test_env_log(run_id,stage,code,message,created_utc) VALUES(?1,?2,?3,?4,?5)",
        params![id, stage, code, message, now()],
    )?;
    Ok(())
}

pub(super) fn logs(db: &mut Connection, request: LogsRequest) -> Result<LogPage, TestEnvError> {
    let id = identifier(&request.run_id)?;
    let cursor = request.cursor.unwrap_or(0);
    let limit = request.limit.unwrap_or(100);
    if cursor < 0 || !(1..=500).contains(&limit) {
        return Err(invalid_input());
    }
    let tx = db.transaction()?;
    status(&tx, &id)?;
    let items = {
        let mut stmt = tx.prepare(
            "SELECT seq,stage,code,message,created_utc FROM t_test_env_log
             WHERE run_id=?1 AND seq>?2 ORDER BY seq LIMIT ?3",
        )?;
        let rows = stmt.query_map(params![id, cursor, limit], |r| {
            Ok(LogItem {
                seq: r.get(0)?,
                stage: r.get(1)?,
                code: r.get(2)?,
                message: r.get(3)?,
                created_utc: r.get(4)?,
            })
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    tx.commit()?;
    let next_cursor = items.last().map_or(cursor, |item| item.seq);
    Ok(LogPage { items, next_cursor })
}

pub(super) fn progress(db: &Connection, id: &str, stage: &str) -> Result<(), TestEnvError> {
    if db.execute(
        "UPDATE t_test_env_run SET stage=?2, updated_utc=?3 WHERE id=?1
         AND cancel_requested=0 AND status IN ('Starting','Verifying')",
        params![id, stage, now()],
    )? != 1
    {
        return Err(error("Cancelled"));
    }
    Ok(())
}

pub(super) fn retry_login(
    db: &mut Connection,
    id: &str,
    checked_utc: &str,
    continue_web: bool,
) -> Result<RunSummary, TestEnvError> {
    let id = identifier(id)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    // The failing check identifies this pause, so a delayed double click cannot retry a later failure.
    if tx.execute(
        "UPDATE t_test_env_run SET stage=CASE WHEN ?4 THEN 'ContinueWeb' ELSE 'RetryRequested' END,updated_utc=?3
        WHERE id=?1 AND status='Verifying' AND stage='AwaitingRetry' AND cancel_requested=0
        AND json_extract(checks_json,'$[#-1].checkedUtc')=?2
        AND (NOT ?4 OR (json_extract(checks_json,'$[#-1].source')='WebLogin' AND EXISTS(
          SELECT 1 FROM t_test_env_resource WHERE run_id=?1 AND component='WebBrowser' AND phase='Running')))",
        params![id, checked_utc, now(), continue_web],
    )? != 1
    {
        return Err(TestEnvError::new(
            "RetryUnavailable",
            "运行状态已变化，请刷新后重试",
        ));
    }
    append(
        &tx,
        &id,
        "RetryRequested",
        "RetryRequested",
        if continue_web {
            "已请求在原窗口继续验证，不再点击登录"
        } else {
            "已请求在原调试环境重试，未重新构建"
        },
    )?;
    let summary = status(&tx, &id)?;
    tx.commit()?;
    Ok(without_sessions(summary))
}

pub(super) fn take_retry(db: &Connection, id: &str) -> Result<Option<bool>, TestEnvError> {
    authorize_mutation(db, id)?;
    let stage: String = db.query_row(
        "SELECT stage FROM t_test_env_run WHERE id=?1",
        [id],
        |row| row.get(0),
    )?;
    if !matches!(stage.as_str(), "RetryRequested" | "ContinueWeb") {
        return Ok(None);
    }
    let taken = db.execute(
        "UPDATE t_test_env_run SET stage='Verify',updated_utc=?2
        WHERE id=?1 AND status='Verifying' AND stage=?3 AND cancel_requested=0",
        params![id, now(), stage],
    )? == 1;
    Ok(taken.then_some(stage == "ContinueWeb"))
}

pub(super) fn stop(db: &mut Connection, id: &str) -> Result<RunSummary, TestEnvError> {
    let id = identifier(id)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if tx.execute(
        "UPDATE t_test_env_run SET cancel_requested=1,readiness=NULL,updated_utc=?2
         WHERE id=?1 AND cancel_requested=0 AND status IN ('Accepted','Preflighting','Starting','Verifying','Ready')",
        params![id, now()],
    )? == 1 {
        let run = status(&tx, &id)?;
        append(&tx, &id, &run.stage, "StopRequested", "已记录停止请求")?;
    }
    let run = status(&tx, &id)?;
    tx.commit()?;
    Ok(without_sessions(run))
}

pub(super) fn enter(
    db: &mut Connection,
    id: &str,
    from: &str,
    state: &str,
    stage: &str,
) -> Result<bool, TestEnvError> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let entered = tx.execute(
        "UPDATE t_test_env_run SET status=?3,stage=?4,readiness=NULL,updated_utc=?5
         WHERE id=?1 AND status=?2 AND cancel_requested=0",
        params![id, from, state, stage, now()],
    )? == 1;
    if entered {
        append(&tx, id, stage, state, "运行阶段已更新")?;
    } else {
        status(&tx, id)?;
    }
    tx.commit()?;
    Ok(entered)
}

pub(super) trait ComponentDriver {
    fn preflight(
        &mut self,
        _db: &mut Connection,
        _id: &str,
        _snapshot: &serde_json::Value,
    ) -> Result<(), TestEnvError> {
        Ok(())
    }
    fn scopes(
        &self,
        snapshot: &serde_json::Value,
    ) -> Result<Vec<crate::workspace::Scope>, TestEnvError>;
    fn resources(&self) -> &[ResourceIntent] {
        &[]
    }
    fn start(&mut self, db: &mut Connection, id: &str) -> Result<(), TestEnvError>;
    fn verify(&mut self, db: &mut Connection, id: &str) -> Result<(), TestEnvError>;
    fn readiness(&self) -> Option<&'static str> {
        None
    }
    fn observe(
        &mut self,
        _db: &mut Connection,
        _id: &str,
        token: &CancellationToken,
    ) -> Result<(), TestEnvError> {
        tauri::async_runtime::block_on(token.cancelled());
        Ok(())
    }
}

pub(super) fn write_checks(
    db: &Connection,
    id: &str,
    checks: &[RunCheck],
) -> Result<(), TestEnvError> {
    let raw = serde_json::to_string(checks).map_err(|_| TestEnvError::unavailable())?;
    db.execute(
        "UPDATE t_test_env_run SET checks_json=?2,updated_utc=?3 WHERE id=?1",
        params![id, raw, now()],
    )?;
    Ok(())
}

pub(super) fn record_check(
    db: &mut Connection,
    id: &str,
    check: RunCheck,
) -> Result<(), TestEnvError> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut checks = tx.query_row(
        "SELECT checks_json FROM t_test_env_run WHERE id=?1",
        [id],
        |row| json_column::<Vec<RunCheck>>(row, 0),
    )?;
    if checks.len() >= 80 {
        if let Some(index) = checks.iter().position(|c| c.source == check.source) {
            checks.remove(index);
        } else {
            checks.remove(0);
        }
    }
    append(&tx, id, &check.source, &check.code, &check.message)?;
    checks.push(check);
    write_checks(&tx, id, &checks)?;
    tx.commit()?;
    Ok(())
}

pub(super) fn ready(
    db: &mut Connection,
    id: &str,
    readiness: Option<&str>,
) -> Result<bool, TestEnvError> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let summary = status(&tx, id)?;
    let entered = tx.execute(
        "UPDATE t_test_env_run SET status='Ready',stage='Verified',readiness=?2,checks_json=?3,updated_utc=?4
         WHERE id=?1 AND status='Verifying' AND cancel_requested=0 AND stage NOT IN ('AwaitingRetry','RetryRequested','ContinueWeb')",
        params![id, readiness, serde_json::to_string(&summary.checks).map_err(|_| TestEnvError::unavailable())?, now()],
    )? == 1;
    if entered {
        append(&tx, id, "Verified", "Ready", "已完成本轮就绪检查")?;
    }
    tx.commit()?;
    Ok(entered)
}

fn begin_start(
    db: &mut Connection,
    instance: &str,
    id: &str,
    scopes: &[crate::workspace::Scope],
    resources: &[ResourceIntent],
) -> Result<bool, TestEnvError> {
    let prepared =
        crate::workspace::prepare(scopes).map_err(|_| error("WorkspaceScopeUnverified"))?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let allowed = tx.execute(
        "UPDATE t_test_env_run SET status='Starting',stage='Start',updated_utc=?2
         WHERE id=?1 AND status='Preflighting' AND cancel_requested=0",
        params![id, now()],
    )? == 1;
    if allowed {
        crate::workspace::acquire_prepared_test(&tx, instance, id, prepared).map_err(
            |message| {
                let code = message
                    .split(':')
                    .next()
                    .unwrap_or("WorkspaceScopeUnverified");
                TestEnvError::new(code, &message)
            },
        )?;
        reserve_resources(&tx, id, resources)?;
        append(
            &tx,
            id,
            "Start",
            "Starting",
            "工作区已认领，开始启动所选组件",
        )?;
    } else {
        status(&tx, id)?;
    }
    tx.commit()?;
    Ok(allowed)
}

pub(super) fn browser_reserved(db: &Connection, browser: &str) -> Result<bool, TestEnvError> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM t_test_env_resource WHERE resource_key='browser'
         AND phase NOT IN ('Released','Detached') AND json_extract(intent_json,'$.browserId')=?1)",
        [browser],
        |row| row.get(0),
    )?)
}

pub(super) fn reserve_resources(
    tx: &rusqlite::Transaction<'_>,
    id: &str,
    resources: &[ResourceIntent],
) -> Result<(), TestEnvError> {
    for resource in resources {
        if matches!(resource.component.as_str(), "WebBrowser" | "PdaBrowser") {
            let browser = &resource.endpoint;
            let taken = browser_reserved(tx, browser)?;
            if taken || browser.is_empty() {
                return Err(error("ResourceBusy"));
            }
            let client = if resource.component == "PdaBrowser" {
                "pda"
            } else {
                "web"
            };
            let meta = serde_json::json!({"browserId":browser,"sessionName":format!("smom-{id}-{client}")});
            tx.execute("INSERT INTO t_test_env_resource(id,run_id,component,resource_key,phase,vs_owner,host_owner,intent_json,updated_utc) VALUES(?1,?2,?3,'browser','Intent','none','none',?4,?5)",params![Uuid::new_v4().to_string(),id,resource.component,meta.to_string(),now()])?;
            continue;
        }
        let mut ports = resource.ports.clone();
        ports.sort_unstable();
        ports.dedup();
        let main_port = resource.ports.first().copied();
        let children = ports.into_iter().filter(|port| Some(*port) != main_port);
        let intent = serde_json::to_string(resource).map_err(|_| TestEnvError::unavailable())?;
        let (phase, host_owner, vs_owner) = if resource.external {
            ("External", "external", "none")
        } else {
            (
                "Intent",
                "planned",
                if resource.component == "PDA" {
                    "none"
                } else {
                    "planned"
                },
            )
        };
        for (key, port) in std::iter::once(("host".to_owned(), main_port))
            .chain(children.map(|port| (format!("listen/{port}"), Some(port))))
        {
            if let Some(port) = port {
                let conflict: bool = tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM t_test_env_resource
                      WHERE local_port=?1 AND phase NOT IN ('Released','Detached')
                        AND (host_owner IN ('planned','created') OR
                             (?2=0 AND host_owner='external' AND run_id<>?3)))",
                    params![port, resource.external, id],
                    |row| row.get(0),
                )?;
                if conflict {
                    return Err(error("ResourceBusy"));
                }
            }
            tx.execute(
                "INSERT INTO t_test_env_resource
                 (id,run_id,component,resource_key,phase,vs_owner,host_owner,solution_path,
                  project_path,endpoint,local_port,intent_json,updated_utc)
                 VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?)",
                params![
                    Uuid::new_v4().to_string(),
                    id,
                    resource.component,
                    key,
                    phase,
                    vs_owner,
                    host_owner,
                    resource.solution_path,
                    resource.project_path,
                    resource.endpoint,
                    port,
                    intent,
                    now()
                ],
            )
            .map_err(|failure| {
                if failure.sqlite_error_code() == Some(rusqlite::ErrorCode::ConstraintViolation) {
                    error("ResourceBusy")
                } else {
                    failure.into()
                }
            })?;
        }
    }
    Ok(())
}

pub(super) fn authorize_mutation(db: &Connection, id: &str) -> Result<(), TestEnvError> {
    let allowed: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM t_test_env_run WHERE id=?1 AND cancel_requested=0
         AND status IN ('Starting','Verifying','Ready'))",
        [id],
        |row| row.get(0),
    )?;
    allowed
        .then_some(())
        .ok_or_else(|| TestEnvError::new("RunClosed", "本轮已停止接纳新的文件操作"))
}

pub(super) fn execute(
    db: &mut Connection,
    instance: &str,
    id: &str,
    token: &CancellationToken,
    driver: Option<&mut dyn ComponentDriver>,
) -> Result<bool, TestEnvError> {
    let outcome = (|| {
        if !enter(db, id, "Accepted", "Preflighting", "Preflight")? {
            return Ok(());
        }
        let driver = driver.ok_or_else(|| error("ComponentDriverUnavailable"))?;
        let snapshot: String = db.query_row(
            "SELECT snapshot_json FROM t_test_env_run WHERE id=?1",
            [id],
            |row| row.get(0),
        )?;
        let snapshot = serde_json::from_str(&snapshot).map_err(|_| TestEnvError::unavailable())?;
        driver.preflight(db, id, &snapshot)?;
        let scopes = driver.scopes(&snapshot)?;
        if !begin_start(db, instance, id, &scopes, driver.resources())? {
            return Ok(());
        }
        driver.start(db, id)?;
        if !enter(db, id, "Starting", "Verifying", "Verify")? {
            return Ok(());
        }
        driver.verify(db, id)?;
        if ready(db, id, driver.readiness())? {
            driver.observe(db, id, token)?;
        }
        Ok::<(), TestEnvError>(())
    })();
    claim_cleanup(
        db,
        id,
        outcome.as_ref().err().map(|error| error.code.as_str()),
        false,
    )
}

pub(super) fn claim_cleanup(
    db: &mut Connection,
    id: &str,
    failure: Option<&str>,
    interrupted: bool,
) -> Result<bool, TestEnvError> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let changed = tx.execute(
        "UPDATE t_test_env_run SET status='Stopping',stage='Cleanup',cleanup='InProgress',
            readiness=NULL,error_code=coalesce(error_code,CASE WHEN ?3 THEN 'Interrupted'
                WHEN cancel_requested=0 THEN ?2 END),updated_utc=?4
         WHERE id=?1 AND (status IN ('Accepted','Preflighting','Starting','Verifying','Ready')
            OR (?3 AND status IN ('Stopping','Stopped','Failed')))",
        params![id, failure, interrupted, now()],
    )? == 1;
    let run = status(&tx, id)?;
    if let Some(code) = failure.filter(|_| changed) {
        append(&tx, id, "Cleanup", code, &error(code).message)?;
    }
    if changed && interrupted {
        append(
            &tx,
            id,
            "Cleanup",
            "Interrupted",
            "应用异常退出，开始核对本轮工作区",
        )?;
    }
    if changed && !interrupted && run.error.is_none() {
        append(&tx, id, "Cleanup", "Stopping", "开始清理本轮工作区")?;
    }
    tx.commit()?;
    Ok(changed)
}

pub(super) fn unfinished(db: &Connection) -> Result<Vec<String>, TestEnvError> {
    let leases = if crate::workspace::verify(db).is_ok() {
        "OR EXISTS (SELECT 1 FROM t_workspace_lease w WHERE w.owner_kind='test' AND w.owner_ref=r.id AND w.operation_id=r.id)"
    } else {
        ""
    };
    let mut stmt = db.prepare(&format!(
        "SELECT r.id FROM t_test_env_run r WHERE r.cleanup!='Complete'
         OR EXISTS (SELECT 1 FROM t_test_env_mutation m WHERE m.run_id=r.id AND m.phase NOT IN ('Restored','KeptCurrent'))
         OR EXISTS (SELECT 1 FROM t_test_env_resource s WHERE s.run_id=r.id AND s.phase NOT IN ('Released','Detached'))
         {leases} ORDER BY r.created_utc,r.id"
    ))?;
    let rows = stmt.query_map([], |row| row.get(0))?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

pub(super) fn pending_resources(db: &Connection, id: &str) -> Result<bool, TestEnvError> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM t_test_env_resource
           WHERE run_id=?1 AND phase NOT IN ('Released','Detached'))",
        [id],
        |row| row.get(0),
    )?)
}

pub(super) fn finish_cleanup(db: &mut Connection, id: &str) -> Result<(), TestEnvError> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let unresolved: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM t_test_env_mutation WHERE run_id=?1 AND phase NOT IN ('Restored','KeptCurrent'))",
        [id], |row| row.get(0),
    )?;
    let was_protected: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM t_test_env_log WHERE run_id=?1 AND stage='Start' AND code='Starting')",
        [id], |row| row.get(0),
    )?;
    let valid_workspace = crate::workspace::verify(&tx).is_ok();
    let protected = valid_workspace
        && tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM t_workspace_lease WHERE operation_id=?1)",
            [id],
            |r| r.get::<_, bool>(0),
        )?;
    let active_resources = pending_resources(&tx, id)?;
    let remaining = unresolved || active_resources || (was_protected && !protected);
    let (code, message) = if active_resources {
        (
            "OwnershipUnknown",
            "存在需要核对的宿主或 Visual Studio 实例，继续保留本轮占用",
        )
    } else if remaining {
        ("RestoreConflict", "存在需要核对的文件，继续保留本轮占用")
    } else {
        ("CleanupCompleted", "已完成本轮清理")
    };
    let changed = tx.execute(
        "UPDATE t_test_env_run SET
           status=CASE WHEN ?2 THEN 'NeedsAttention' WHEN error_code IS NULL THEN 'Stopped' ELSE 'Failed' END,
           stage=CASE WHEN ?2 THEN 'Recovery' ELSE 'Finished' END,
           cleanup=CASE WHEN ?2 THEN 'NeedsAttention' ELSE 'Complete' END,updated_utc=?3,
           readiness=NULL,attention_code=CASE WHEN ?2 THEN ?4 END
         WHERE id=?1 AND status IN ('Stopping','NeedsAttention')",
        params![id, remaining, now(), code],
    )?;
    if changed == 1 {
        if !remaining && protected {
            crate::workspace::release_test(&tx, id).map_err(|_| error("RecoveryUnavailable"))?;
        }
        append(&tx, id, "Cleanup", code, message)?;
    }
    tx.commit()?;
    Ok(())
}

pub(super) fn api_request(profile_id: String, revision: i64) -> StartRequest {
    StartRequest {
        profile_id,
        request_id: Uuid::new_v4().to_string(),
        components: vec![Component::WebApiHost],
        expected_revision: Some(revision),
        web_client_mode: None,
        web_account_alias: None,
        pda_account_alias: None,
        web_auto_login: None,
        web_backend_source: None,
        pda_backend_source: None,
    }
}

pub(super) enum ApiRun {
    Idle,
    Starting(String),
    Ready(String, u32, String, String, String),
}

pub(super) fn api_run(db: &Connection, id: &str, revision: i64) -> Result<ApiRun, TestEnvError> {
    let conflict = super::apihost::host_conflict;
    let mut query = db.prepare(
        "SELECT id,revision,status,cancel_requested FROM t_test_env_run
        WHERE profile_id=?1 AND cleanup!='Complete' AND EXISTS(
        SELECT 1 FROM json_each(snapshot_json,'$.components') WHERE value='WebApiHost')",
    )?;
    let mut rows = query.query([id])?;
    let Some(row) = rows.next()? else {
        return Ok(ApiRun::Idle);
    };
    let run_id: String = row.get(0)?;
    let state: String = row.get(2)?;
    if row.get::<_, i64>(1)? != revision || row.get::<_, bool>(3)? || rows.next()?.is_some() {
        return Err(conflict());
    }
    match state.as_str() {
        "Accepted" | "Preflighting" | "Starting" | "Verifying" => Ok(ApiRun::Starting(run_id)),
        "Ready" => {
            let summary = status(db, &run_id)?;
            let res = summary
                .resources
                .into_iter()
                .find(|s| {
                    s.component == "WebApiHost" && s.resource_key == "host" && s.phase == "Running"
                })
                .ok_or_else(conflict)?;
            Ok(ApiRun::Ready(
                run_id,
                res.host_pid.ok_or_else(conflict)?,
                res.host_created.ok_or_else(conflict)?,
                res.project_path.ok_or_else(conflict)?,
                res.endpoint.ok_or_else(conflict)?,
            ))
        }
        _ => Err(conflict()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROFILE: &str = "00000000-0000-4000-8000-000000000001";
    const REQUEST: &str = "00000000-0000-4000-8000-000000000002";

    fn prepare(db: &mut Connection) {
        crate::workspace::initialize(db).unwrap();
        super::super::store::migrate(db).unwrap();
        db.execute_batch("CREATE TABLE t_project(id INTEGER PRIMARY KEY,name TEXT); INSERT INTO t_project VALUES(1,'快照项目');").unwrap();
        db.execute(
            "INSERT INTO t_test_env_profile VALUES(?1,1,1,'配置',7,?2,0)",
            params![PROFILE, r#"{"components":["WebApiHost","WebClient"],"web":{"projectFile":"web.csproj","launchProfile":"http","mode":"Local","autoLogin":true,"account":{"alias":"old","username":"demo","expectedOrg":"Org","credentialRef":"old-target"}}}"#],
        ).unwrap();
    }

    fn request(components: &[&str], alias: Option<&str>) -> StartRequest {
        serde_json::from_value(serde_json::json!({
            "profileId": PROFILE, "requestId": REQUEST, "components": components, "webAccountAlias": alias,
        })).unwrap()
    }

    #[test]
    fn apihost_accounts() {
        let mut db = Connection::open_in_memory().unwrap();
        prepare(&mut db);
        let mut cfg = serde_json::json!({
            "components":["WebClient","WebApiHost"],
            "web":{"projectFile":"Web.csproj","launchProfile":"Web","mode":"Local","autoLogin":false},
            "api":{"projectFile":"Api.csproj","launchProfile":"Api"},
            "accounts":[{"alias":"demo","username":"001","expectedOrg":"9","allowedTargets":["webLocal"]}]
        });
        let check = |cfg: &serde_json::Value, name: &str| {
            db.execute(
                "UPDATE t_test_env_profile SET config_json=?1",
                [cfg.to_string()],
            )
            .unwrap();
            config_profile::api_login(&db, PROFILE, 7, None, name)
                .err()
                .unwrap()
                .code
        };
        assert_eq!(check(&cfg, "001"), "InvalidAccount");
        cfg["accounts"][0]["allowedTargets"] = serde_json::json!(["webRun"]);
        assert_eq!(check(&cfg, "demo"), "InvalidAccount");
        assert_eq!(check(&cfg, "1"), "InvalidAccount");
        assert_eq!(check(&cfg, "001"), "CredentialUnavailable");
        let second = cfg["accounts"][0].clone();
        cfg["accounts"].as_array_mut().unwrap().push(second);
        assert_eq!(check(&cfg, "001"), "InvalidAccount");
    }

    #[test]
    fn apihost_runs() {
        for components in [
            vec!["WebApiHost"],
            vec!["WebApiHost", "WebClient"],
            vec!["WebClient"],
        ] {
            let mut db = Connection::open_in_memory().unwrap();
            prepare(&mut db);
            let req = if components == ["WebApiHost"] {
                api_request(PROFILE.into(), 7)
            } else {
                request(&components, None)
            };
            let summary = accept(&mut db, req).unwrap().0;
            assert_eq!(summary.components.len(), components.len());
            if components == ["WebClient"] {
                assert!(matches!(api_run(&db, PROFILE, 7).unwrap(), ApiRun::Idle));
                continue;
            }
            assert!(matches!(
                api_run(&db, PROFILE, 7).unwrap(),
                ApiRun::Starting(_)
            ));
            assert!(api_run(&db, PROFILE, 8).is_err());
            db.execute_batch("UPDATE t_test_env_run SET status='Ready'")
                .unwrap();
            assert!(api_run(&db, PROFILE, 7).is_err());
            db.execute("INSERT INTO t_test_env_resource(id,run_id,component,resource_key,phase,vs_owner,host_owner,project_path,endpoint,host_pid,host_created,intent_json,updated_utc)
            VALUES('test',?1,'WebApiHost','host','Running','created','created','p','http://localhost/',42,123,'{}','now')",[&summary.run_id]).unwrap();
            assert!(matches!(
                api_run(&db, PROFILE, 7).unwrap(),
                ApiRun::Ready(_, 42, _, _, _)
            ));
            db.execute_batch("UPDATE t_test_env_run SET cancel_requested=1")
                .unwrap();
            assert!(api_run(&db, PROFILE, 7).is_err());
        }
    }

    #[test]
    fn retry_login_requires_current_failure_and_yields_to_stop() {
        let mut db = Connection::open_in_memory().unwrap();
        prepare(&mut db);
        let id = accept(&mut db, request(&["WebApiHost"], None))
            .unwrap()
            .0
            .run_id;
        assert!(retry_login(&mut db, &id, "first", false).is_err());
        assert!(enter(&mut db, &id, "Accepted", "Verifying", "Verify").unwrap());
        let fail = |db: &mut Connection, stamp: &str| {
            record_check(
                db,
                &id,
                RunCheck {
                    code: "HostProbeFailed".into(),
                    component: Some(Component::WebClient),
                    status: CheckStatus::Failed,
                    checked_utc: stamp.into(),
                    source: "LoginPage".into(),
                    message: "timeout".into(),
                    field: None,
                },
            )
            .unwrap();
            progress(db, &id, "AwaitingRetry").unwrap();
        };
        fail(&mut db, "first");
        assert!(!ready(&mut db, &id, Some("LoggedInTestable")).unwrap());
        assert!(retry_login(&mut db, &id, "old", false).is_err());
        assert!(retry_login(&mut db, &id, "first", true).is_err());
        let pending = retry_login(&mut db, &id, "first", false).unwrap();
        assert_eq!(pending.stage, "RetryRequested");
        assert!(pending.readiness.is_none());
        assert!(retry_login(&mut db, &id, "first", false).is_err());
        assert_eq!(take_retry(&db, &id).unwrap(), Some(false));
        assert_eq!(take_retry(&db, &id).unwrap(), None);
        fail(&mut db, "second");
        assert!(retry_login(&mut db, &id, "first", false).is_err());
        stop(&mut db, &id).unwrap();
        assert!(retry_login(&mut db, &id, "second", false).is_err());
        assert!(take_retry(&db, &id).is_err());
        assert!(!ready(&mut db, &id, Some("LoggedInTestable")).unwrap());
    }

    #[test]
    fn web_continue_only_rechecks_the_current_running_window() {
        let mut db = Connection::open_in_memory().unwrap();
        prepare(&mut db);
        let id = accept(&mut db, request(&["WebApiHost"], None))
            .unwrap()
            .0
            .run_id;
        assert!(enter(&mut db, &id, "Accepted", "Verifying", "AwaitingRetry").unwrap());
        record_check(
            &mut db,
            &id,
            RunCheck {
                code: "WebMenuTimeout".into(),
                component: Some(Component::WebClient),
                status: CheckStatus::Failed,
                checked_utc: "stamp".into(),
                source: "WebLogin".into(),
                message: "fixture".into(),
                field: None,
            },
        )
        .unwrap();
        assert!(retry_login(&mut db, &id, "stamp", true).is_err());
        db.execute("INSERT INTO t_test_env_resource(id,run_id,component,resource_key,phase,vs_owner,host_owner,intent_json,updated_utc)
            VALUES(?1,?1,'WebBrowser','browser','Running','none','none','{}','now')",[&id]).unwrap();
        let pending = retry_login(&mut db, &id, "stamp", true).unwrap();
        assert_eq!(pending.stage, "ContinueWeb");
        assert!(!ready(&mut db, &id, Some("LoggedInTestable")).unwrap());
        assert_eq!(take_retry(&db, &id).unwrap(), Some(true));
        assert_eq!(take_retry(&db, &id).unwrap(), None);
    }

    #[test]
    fn phase2_run_optional_selection_changes_hash() {
        let mut old = request(&["WebClient"], None);
        let mut raw = serde_json::to_value(&old).unwrap();
        let hash = old.normalize().unwrap();
        let bytes = format!(
            r#"{{"profileId":"{PROFILE}","requestId":"{REQUEST}","components":["WebClient"],"webClientMode":null,"webAccountAlias":null,"pdaAccountAlias":null}}"#
        );
        assert_eq!(serde_json::to_string(&old).unwrap(), bytes);
        for key in [
            "webAutoLogin",
            "webBackendSource",
            "pdaBackendSource",
            "expectedRevision",
        ] {
            raw[key] = serde_json::Value::Null;
        }
        let mut nullable: StartRequest = serde_json::from_value(raw.clone()).unwrap();
        assert_eq!(hash, nullable.normalize().unwrap());
        raw["webAutoLogin"] = serde_json::json!(false);
        let mut changed: StartRequest = serde_json::from_value(raw).unwrap();
        assert_ne!(hash, changed.normalize().unwrap());
    }
    #[test]
    fn phase2_run_revision_applies_only_to_new_requests() {
        let mut db = Connection::open_in_memory().unwrap();
        prepare(&mut db);
        let make = |rev| {
            let mut req = request(&["WebClient"], Some("old"));
            req.expected_revision = Some(rev);
            req
        };
        assert_eq!(
            accept(&mut db, make(6)).err().unwrap().code,
            "RevisionConflict"
        );
        assert!(list(&db, None).unwrap().is_empty());
        let (first, fresh) = accept(&mut db, make(7)).unwrap();
        assert!(fresh);
        db.execute(
            "UPDATE t_test_env_profile SET revision=8 WHERE id=?1",
            [PROFILE],
        )
        .unwrap();
        let (again, fresh) = accept(&mut db, make(7)).unwrap();
        assert!(!fresh);
        assert_eq!(first.run_id, again.run_id);
        let mut different = make(7);
        different.web_auto_login = Some(false);
        assert_eq!(
            accept(&mut db, different).err().unwrap().code,
            "RequestConflict"
        );
        let mut different = make(7);
        different.web_backend_source = Some(BackendSource::ExistingApi);
        assert_eq!(
            accept(&mut db, different).err().unwrap().code,
            "RequestConflict"
        );
        assert_eq!(
            accept(&mut db, make(8)).err().unwrap().code,
            "RequestConflict"
        );
    }
    #[test]
    #[ignore = "Requires an explicitly authorized private BrowserAct fixture"]
    fn phase4_browser_live_fixture() {
        let mut db = Connection::open_in_memory().unwrap();
        prepare(&mut db);
        let id = accept(&mut db, request(&["WebApiHost"], None))
            .unwrap()
            .0
            .run_id;
        let tx = db.transaction().unwrap();
        let browser = super::super::browser::resolve(
            &std::env::var("SMOM_BROWSER_FIXTURE")
                .expect("set an explicitly authorized test browser"),
        )
        .unwrap();
        let intent = ResourceIntent {
            component: "PdaBrowser".into(),
            endpoint: browser.clone(),
            solution_path: None,
            project_path: None,
            ports: vec![],
            external: false,
        };
        reserve_resources(&tx, &id, &[intent]).unwrap();
        tx.execute_batch("UPDATE t_test_env_run SET status='Verifying'")
            .unwrap();
        tx.commit().unwrap();
        let account = super::super::config_profile::Login {
            alias: "A".into(),
            browser,
            username: "001".into(),
            expected_org: "9999".into(),
            credential_ref: String::new(),
        };
        let token = CancellationToken::new();
        let server = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let base = &format!("http://{}/", server.local_addr().unwrap());
        server.set_nonblocking(true).unwrap();
        let shutdown = token.clone();
        let worker = std::thread::spawn(move || {
            use std::io::{Read, Write};
            while !shutdown.is_cancelled() {
                let Ok((mut socket, _)) = server.accept() else {
                    std::thread::sleep(std::time::Duration::from_millis(20));
                    continue;
                };
                std::thread::spawn(move || {
                    socket
                        .set_read_timeout(Some(std::time::Duration::from_secs(3)))
                        .unwrap();
                    let mut bytes = [0u8; 8192];
                    let mut n = 0;
                    while let Ok(m) = socket.read(&mut bytes[n..]) {
                        if m == 0 {
                            return;
                        }
                        n += m;
                        let request = String::from_utf8_lossy(&bytes[..n]);
                        if !request.contains("\r\n\r\n")
                            || request.starts_with("POST") && !request.ends_with('}')
                        {
                            continue;
                        }
                        let (mime, body) = if request.starts_with("GET /Account/Login ") {
                            ("text/html",r#"<html><form id="login-form">
<input id="UserName" type="text"><input id="Password" type="password">
<button id="btn-login" type="button" onclick="onLogin()">login</button></form>
<script>
let trusted=false, filled=false;
document.querySelector('#btn-login').addEventListener('click',e=>trusted=e.isTrusted,true);
document.querySelector('#Password').addEventListener('input',()=>filled=true);
function Ajax(url,o){const x=new XMLHttpRequest();x.open('POST',url);x.onload=()=>o.onSuccess(x);x.send(JSON.stringify(o.data))}
function onLogin(){
 if(!trusted || !filled)return;
 Ajax('/api/AccountApi/Login',{method:'post',data:{UserName:document.querySelector('#UserName').value,Password:document.querySelector('#Password').value},
 onSuccess:r=>{if(JSON.parse(r.responseText).Success)location.replace('/home')},onError:()=>{}})
}</script></html>"#.into())
                        } else if request.starts_with("POST /api/AccountApi/Login ") {
                            let valid = request.contains("synthetic-web-marker-81")
                                && request.contains("001");
                            ("application/json",serde_json::json!({"Success":valid,"Result":{"Code":"001","CurInvOrg":9999}}).to_string())
                        } else if request.starts_with("GET /home ") {
                            ("text/html",r#"<html><label name="LoginUser">Hello,Demo[001]</label><script>
fetch('/api/DataPortal/Query',{method:'POST',body:JSON.stringify({type:'SIE.Web.Rbac.Menus.DataQueryer.MenuDataQueryer',filter:JSON.stringify({Method:'GetNavMenus',Parameters:[]})})}).then(r=>r.json())
</script></html>"#.into())
                        } else if request.starts_with("POST /api/DataPortal/Query ") {
                            (
                                "application/json",
                                serde_json::json!({"Success":true,"Result":[{"Name":"Menu"}]})
                                    .to_string(),
                            )
                        } else if request.starts_with("POST") {
                            let result = if request.contains("AuthenticationController") {
                                serde_json::json!({"UserCode":"001","EmployeeId":17})
                            } else {
                                serde_json::json!([])
                            };
                            ("application/json",serde_json::json!({"Success":true,"Context":{"InvOrgId":9999,"Ticket":"smom4-no-store-fixture-7216"},"Result":result,"extra":"x".repeat(30000)}).to_string())
                        } else {
                            ("text/html",r#"<html><div id="app"></div><script>
 document.getElementById('app').__vue__={$store:{getters:{getTicket:'fixture',getUserCode:'001',getOrgId:9999,getEmployeeId:17}},$axiosApi:{getEmpResourceInf:v=>post('MesReportController','GetEmpResourceInf',v,{InvOrgId:9999,Ticket:'smom4-no-store-fixture-7216'})}}
 function post(ApiType,Method,Value,Context={}){return fetch('/api/dataportal/invoke',{method:'POST',body:JSON.stringify({ApiType,Method,Parameters:[{Value}],Context})}).then(r=>r.json())}
 post('AuthenticationController','Login','001').then(()=>{window.onhashchange=()=>post('MesReportController','GetEmpResourceInf',17,{InvOrgId:9999,Ticket:'smom4-no-store-fixture-7216'})})
 </script></html>"#.into())
                        };
                        let _=write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: {mime}; charset=utf-8\r\nCache-Control: no-store\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",body.len());
                        return;
                    }
                });
            }
        });

        let login =
            super::super::browser::login(&mut db, &id, &account, base, "/#/home/homepage", &token);
        let observation = super::super::browser::observe(&db, &id, base, &token);
        let recheck=observation.as_ref().ok().map(|_|{
            db.execute("UPDATE t_test_env_resource SET intent_json=json_set(intent_json,'$.probeId','evicted')",[]).unwrap();
            super::super::browser::observe(&db,&id,base,&token)
        });
        let close = super::super::browser::stop(&db, &id);
        let web_id = uuid::Uuid::new_v4().to_string();
        let tx = db.transaction().unwrap();
        tx.execute("INSERT INTO t_test_env_run(id,request_id,request_hash,profile_id,revision,snapshot_json,status,stage,cleanup,created_utc,updated_utc)
          SELECT ?1,?1,request_hash,profile_id,revision,snapshot_json,status,stage,cleanup,created_utc,updated_utc FROM t_test_env_run WHERE id=?2",params![web_id,id]).unwrap();
        let web = ResourceIntent {
            component: "WebBrowser".into(),
            endpoint: account.browser.clone(),
            solution_path: None,
            project_path: None,
            ports: vec![],
            external: false,
        };
        reserve_resources(&tx, &web_id, &[web]).unwrap();
        tx.commit().unwrap();
        let web_login =
            super::super::browser::web_login(&mut db, &web_id, &account, base, &token, || {
                Ok(b"synthetic-web-marker-81".to_vec())
            });
        if let Err(e) = &web_login {
            eprintln!("Web fixture failure {}", e.code);
        }
        let web_continue = web_login.as_ref().ok().map(|_| {
            super::super::browser::verify_web_login(&mut db, &web_id, &account, base, &token, true)
        });
        let web_observation = web_login
            .as_ref()
            .ok()
            .map(|_| super::super::browser::observe_web(&db, &web_id, base, &token));
        let mismatch = web_observation.as_ref().filter(|r| r.is_ok()).map(|_| {
            super::super::browser::tests::change_fixture_home_label(&web_id, &token)?;
            super::super::browser::observe_web(&db, &web_id, base, &token)
        });
        let web_close = super::super::browser::stop(&db, &web_id);
        token.cancel();
        worker.join().unwrap();
        web_login.unwrap();
        web_continue.unwrap().unwrap();
        web_observation.unwrap().unwrap();
        assert_eq!(mismatch.unwrap().unwrap_err().code, "HomeIdentityMismatch");
        let clicks: i64 = db
            .query_row(
                "SELECT count(*) FROM t_test_env_log WHERE run_id=?1 AND code='WebClickRequested'",
                [&web_id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(clicks, 1);
        web_close.unwrap();
        assert!(!pending_resources(&db, &web_id).unwrap());
        login.unwrap();
        observation.unwrap();
        recheck.unwrap().unwrap();
        close.unwrap();
        assert!(!pending_resources(&db, &id).unwrap())
    }
    #[test]
    fn phase4_browser_phase4_cleanup_revoke() {
        let mut db = Connection::open_in_memory().unwrap();
        prepare(&mut db);
        let id = accept(&mut db, request(&["WebApiHost"], None))
            .unwrap()
            .0
            .run_id;
        let tx = db.transaction().unwrap();
        let intent = ResourceIntent {
            component: "PdaBrowser".into(),
            endpoint: "private".into(),
            solution_path: None,
            project_path: None,
            ports: vec![],
            external: false,
        };
        reserve_resources(&tx, &id, std::slice::from_ref(&intent)).unwrap();
        assert_eq!(
            reserve_resources(&tx, &id, &[intent]).unwrap_err().code,
            "ResourceBusy"
        );
        tx.execute_batch("UPDATE t_test_env_resource SET phase='Running',intent_json=json_set(intent_json,'$.verified',1,'$.secret','forbidden');UPDATE t_test_env_run SET status='Ready',readiness='LoggedInTestable'").unwrap();
        tx.commit().unwrap();
        let summary = status(&db, &id).unwrap();
        assert_eq!(summary.clients[0]["sessionRef"], format!("smom-{id}-pda"));
        assert!(!serde_json::to_string(&summary)
            .unwrap()
            .contains("forbidden"));
        assert!(list(&db, None).unwrap()[0].clients[0]["sessionRef"].is_null());
        assert!(stop(&mut db, &id).unwrap().clients[0]["sessionRef"].is_null());
        assert!(status(&db, &id).unwrap().clients[0]["sessionRef"].is_null());
    }
    #[test]
    fn phase3_shared_visual_studio_summary_keeps_the_primary_binding_exclusive() {
        let mut db = Connection::open_in_memory().unwrap();
        prepare(&mut db);
        let run = accept(&mut db, request(&["WebApiHost", "WebClient"], None))
            .unwrap()
            .0
            .run_id;
        db.execute(
            "INSERT INTO t_test_env_resource
             (id,run_id,component,phase,vs_owner,host_owner,vs_pid,vs_created,intent_json,updated_utc)
             VALUES ('api',?1,'WebApiHost','Bound','created','planned',42,134414529470907592,'{}','now'),
                    ('web',?1,'WebClient','Bound','shared','planned',NULL,NULL,?2,'now')",
            params![run, r#"{"sharedVsResource":"api"}"#],
        )
        .unwrap();
        let snapshot = status(&db, &run).unwrap();
        assert_eq!(snapshot.resources.len(), 2);
        assert!(snapshot
            .resources
            .iter()
            .all(|resource| resource.vs_pid == Some(42)
                && resource.vs_created.as_deref() == Some("134414529470907592")));
        assert!(db.execute(
            "INSERT INTO t_test_env_resource
             (id,run_id,component,phase,vs_owner,host_owner,vs_pid,vs_created,intent_json,updated_utc)
             VALUES ('other','another-run','WebApiHost','Bound','borrowed','planned',42,134414529470907592,'{}','now')",
            [],
        ).is_err());
    }

    #[test]
    fn phase5_recovery_crash_after_accept_or_dispatch() {
        const KEY: &str = "SMOM_PHASE5_CRASH_DB";
        if let Some(path) = std::env::var_os(KEY) {
            let mut db = Connection::open(path).unwrap();
            db.execute_batch("PRAGMA journal_mode=WAL").unwrap();
            prepare(&mut db);
            let id = accept(&mut db, request(&["WebApiHost"], None))
                .unwrap()
                .0
                .run_id;
            let window = std::env::var("SMOM_PHASE5_DISPATCH").unwrap();
            if window != "Accepted" {
                db.execute("UPDATE t_test_env_run SET status='Starting'", [])
                    .unwrap();
                let tx = db.transaction().unwrap();
                crate::workspace::acquire_test(
                    &tx,
                    "fixture",
                    &id,
                    &[crate::workspace::Scope {
                        path: std::env::temp_dir().to_string_lossy().into(),
                        access: "write".into(),
                    }],
                )
                .unwrap();
                // Recreate the durable marker before any external receipt can be recorded.
                if window == "Opening" {
                    tx.execute("INSERT INTO t_test_env_resource(id,run_id,component,resource_key,phase,vs_owner,host_owner,intent_json,updated_utc)
                      VALUES(?1,?1,'WebBrowser','browser','Opening','none','none',?2,'now')",params![id,serde_json::json!({"sessionName":format!("smom-{id}-web"),"browserId":"fixture","dispatchId":Uuid::new_v4().to_string()}).to_string()]).unwrap();
                } else {
                    tx.execute("INSERT INTO t_test_env_resource(id,run_id,component,resource_key,phase,vs_owner,host_owner,intent_json,updated_utc)
                      VALUES(?1,?1,'WebApiHost','host','Bound','borrowed','planned','{}','now')",[&id]).unwrap();
                }
                tx.commit().unwrap();
                if window == "VS" {
                    super::super::csharp::record_test_dispatch(&mut db, &id);
                }
            }
            std::process::exit(73);
        }
        for window in ["Accepted", "Opening", "VS"] {
            let root = std::env::temp_dir().join(format!("phase5-{}", Uuid::new_v4()));
            std::fs::create_dir(&root).unwrap();
            let path = root.join("store.db");
            let result = std::process::Command::new(std::env::current_exe().unwrap())
                .arg("phase5_recovery_crash_after_accept_or_dispatch")
                .env(KEY, &path)
                .env("SMOM_PHASE5_DISPATCH", window)
                .status()
                .unwrap();
            assert_eq!(result.code(), Some(73));
            let mut db = Connection::open(&path).unwrap();
            let id = unfinished(&db).unwrap().pop().unwrap();
            assert_eq!(
                accept_gated(&mut db, request(&["WebApiHost"], None), false)
                    .unwrap()
                    .0
                    .run_id,
                id
            );
            claim_cleanup(&mut db, &id, None, true).unwrap();
            finish_cleanup(&mut db, &id).unwrap();
            let clear = window == "Accepted";
            assert_eq!(unfinished(&db).unwrap().is_empty(), clear);
            assert_eq!(
                status(&db, &id).unwrap().cleanup,
                if clear { "Complete" } else { "NeedsAttention" }
            );
            assert_eq!(
                db.query_row(
                    "SELECT EXISTS(SELECT 1 FROM t_workspace_lease WHERE operation_id=?1)",
                    [id],
                    |r| r.get::<_, bool>(0)
                )
                .unwrap(),
                !clear
            );
            drop(db);
            std::fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn phase5_recovery_duplicate_and_workerless_pair() {
        let mut db = Connection::open_in_memory().unwrap();
        prepare(&mut db);
        let make = || request(&["WebApiHost"], None);
        assert_eq!(
            accept_gated(&mut db, make(), false).unwrap_err().code,
            "ShuttingDown"
        );
        let a = accept(&mut db, make()).unwrap().0.run_id;
        assert_eq!(accept_gated(&mut db, make(), false).unwrap().0.run_id, a);
        let mut b = make();
        b.request_id = Uuid::new_v4().to_string();
        let b = accept(&mut db, b).unwrap().0.run_id;
        stop(&mut db, &a).unwrap();
        assert!(enter(&mut db, &b, "Accepted", "Preflighting", "Check").unwrap());
        assert_eq!(unfinished(&db).unwrap().len(), 2);
        for id in [a, b] {
            stop(&mut db, &id).unwrap();
            assert!(claim_cleanup(&mut db, &id, None, true).unwrap());
            finish_cleanup(&mut db, &id).unwrap();
            assert_eq!(status(&db, &id).unwrap().cleanup, "Complete");
        }
        assert!(unfinished(&db).unwrap().is_empty());
    }

    #[test]
    fn phase3_schema_atomic_ports_and_cleanup_preserve_original_failure() {
        let mut db = Connection::open_in_memory().unwrap();
        prepare(&mut db);
        let first = accept(&mut db, request(&["WebApiHost"], None))
            .unwrap()
            .0
            .run_id;
        let mut second_request = request(&["WebApiHost"], None);
        second_request.request_id = Uuid::new_v4().to_string();
        let second = accept(&mut db, second_request).unwrap().0.run_id;
        let intent = |ports, external| ResourceIntent {
            component: "WebApiHost".into(),
            solution_path: None,
            project_path: None,
            endpoint: "http://localhost:1102/".into(),
            ports,
            external,
        };
        let directory = std::env::temp_dir();
        let scope = crate::workspace::Scope {
            path: directory.to_string_lossy().into(),
            access: "write".into(),
        };
        assert!(enter(&mut db, &first, "Accepted", "Preflighting", "Preflight").unwrap());
        assert!(begin_start(
            &mut db,
            "test",
            &first,
            &[scope],
            &[intent(vec![1102, 1103, 1103], false)]
        )
        .unwrap());
        assert_eq!(status(&db, &first).unwrap().resources.len(), 2);
        let tx = db.transaction().unwrap();
        assert_eq!(
            reserve_resources(&tx, &second, &[intent(vec![1101, 1102], false)])
                .unwrap_err()
                .code,
            "ResourceBusy"
        );
        tx.rollback().unwrap();
        assert!(status(&db, &second).unwrap().resources.is_empty());
        let tx = db.transaction().unwrap();
        assert_eq!(
            reserve_resources(&tx, &second, &[intent(vec![1102], true)])
                .unwrap_err()
                .code,
            "ResourceBusy"
        );
        tx.rollback().unwrap();
        claim_cleanup(&mut db, &first, Some("BuildFailed"), false).unwrap();
        finish_cleanup(&mut db, &first).unwrap();
        let summary = status(&db, &first).unwrap();
        assert_eq!(summary.status, "NeedsAttention");
        assert_eq!(summary.error.unwrap().code, "BuildFailed");
        assert_eq!(summary.attention.unwrap().code, "OwnershipUnknown");
        assert!(unfinished(&db).unwrap().contains(&first));
        db.execute(
            "UPDATE t_test_env_resource SET phase='Released' WHERE run_id=?1",
            [&first],
        )
        .unwrap();
        finish_cleanup(&mut db, &first).unwrap();
        assert_eq!(status(&db, &first).unwrap().status, "Failed");
    }

    #[test]
    fn phase3_schema_external_ports_share_with_each_other_and_block_later_reservation() {
        let mut db = Connection::open_in_memory().unwrap();
        prepare(&mut db);
        let resource = |external| ResourceIntent {
            component: "WebClientBackend".into(),
            solution_path: None,
            project_path: None,
            endpoint: "http://localhost:1102/".into(),
            ports: vec![1102],
            external,
        };
        let tx = db.transaction().unwrap();
        reserve_resources(&tx, "client-a", &[resource(true)]).unwrap();
        reserve_resources(&tx, "client-b", &[resource(true)]).unwrap();
        assert_eq!(
            reserve_resources(&tx, "host", &[resource(false)])
                .unwrap_err()
                .code,
            "ResourceBusy"
        );
        tx.commit().unwrap();
    }

    #[test]
    fn phase2_run_accepts_once_across_independent_connections_and_keeps_snapshot() {
        let path = std::env::temp_dir().join(format!("smom-phase2-{}.sqlite", Uuid::new_v4()));
        let open = || {
            let db = Connection::open(&path).unwrap();
            db.execute_batch("PRAGMA busy_timeout=5000; PRAGMA journal_mode=WAL;")
                .unwrap();
            db
        };
        let mut main = open();
        prepare(&mut main);
        let other = open();
        let barrier = std::sync::Barrier::new(2);
        let (first, second) = std::thread::scope(|scope| {
            let wait = &barrier;
            let worker = scope.spawn(move || {
                let mut other = other;
                wait.wait();
                accept(
                    &mut other,
                    request(&["WebClient", "WebApiHost"], Some("old")),
                )
                .unwrap()
            });
            barrier.wait();
            let first = accept(
                &mut main,
                request(&["WebApiHost", "WebClient"], Some(" old ")),
            )
            .unwrap();
            (first, worker.join().unwrap())
        });
        assert_ne!(first.1, second.1);
        assert_eq!(first.0.run_id, second.0.run_id);
        let id = &first.0.run_id;
        main.execute("UPDATE t_project SET name='rename'", [])
            .unwrap();
        main.execute(
            "UPDATE t_test_env_profile SET config_json=?1,archived=1,revision=8",
            [r#"{"components":[]}"#],
        )
        .unwrap();
        let retry = accept(
            &mut main,
            request(&["WebApiHost", "WebClient"], Some("old")),
        )
        .unwrap();
        assert_eq!(retry.0.run_id, *id);
        assert!(!retry.1);
        assert_eq!(
            accept(
                &mut main,
                request(&["WebApiHost", "WebClient"], Some("other"))
            )
            .unwrap_err()
            .code,
            "RequestConflict"
        );
        let (count, revision): (i64, i64) = main
            .query_row(
                "SELECT count(*),max(revision) FROM t_test_env_run",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!((count, revision), (1, 7));
        assert!(config_profile::committed_references(&main)
            .unwrap()
            .contains("old-target"));
        assert!(claim_cleanup(&mut main, id, None, true).unwrap());
        finish_cleanup(&mut main, id).unwrap();
        assert!(!config_profile::committed_references(&main)
            .unwrap()
            .contains("old-target"));
        let after = status(&main, id).unwrap();
        assert_eq!(after.status, "Failed");
        assert_eq!(after.error.unwrap().code, "Interrupted");
        drop(main);
        std::fs::remove_file(path).unwrap();
    }

    struct FixtureDriver<F> {
        path: std::path::PathBuf,
        after_write: F,
        before_ready: bool,
    }

    impl<F: Fn()> ComponentDriver for FixtureDriver<F> {
        fn scopes(
            &self,
            _: &serde_json::Value,
        ) -> Result<Vec<crate::workspace::Scope>, TestEnvError> {
            Ok(vec![crate::workspace::Scope {
                path: self.path.parent().unwrap().to_string_lossy().into_owned(),
                access: "write".to_string(),
            }])
        }

        fn start(&mut self, db: &mut Connection, id: &str) -> Result<(), TestEnvError> {
            let original = format!("{:x}", Sha256::digest(b"phase2-original-config"));
            super::super::mutation::apply_file(
                db,
                id,
                &self.path,
                Some(&original),
                b"phase2-temporary-config",
            )?;
            if !self.before_ready {
                (self.after_write)();
            }
            Ok(())
        }

        fn verify(&mut self, _: &mut Connection, _: &str) -> Result<(), TestEnvError> {
            if self.before_ready {
                (self.after_write)();
            }
            Ok(())
        }
    }

    #[test]
    fn phase6_interrupted_fixture_restores_file_and_lease() {
        use std::{
            fs,
            process::Command,
            time::{Duration, Instant},
        };
        let root = std::env::temp_dir().join(format!("smom-phase2-desktop-{}", Uuid::new_v4()));
        let app_id = format!("com.smompublish.phase5.fixture.{}", Uuid::new_v4().simple());
        let app_dir = root.join(&app_id);
        fs::create_dir_all(&app_dir).unwrap();
        fs::create_dir(root.join("workspace")).unwrap();
        let path = root.join("workspace/sample.txt");
        fs::write(&path, b"phase2-original-config").unwrap();
        let file = app_dir.join("smom.db");
        prepare(&mut Connection::open(&file).unwrap());
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["phase2_desktop_fixture", "--ignored"])
            .env("APPDATA", &root)
            .env("SMOM_PHASE5_APP_ID", app_id)
            .env("SMOM_PHASE2_FIXTURE_DIR", &root)
            .env("SMOM_PHASE2_FIXTURE_PROFILE", PROFILE)
            .spawn()
            .unwrap();
        let start = Instant::now();
        while !root.join("written").exists() && start.elapsed() < Duration::from_secs(60) {
            if child.try_wait().unwrap().is_some() {
                panic!("fixture exited before write")
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        child.kill().unwrap();
        child.wait().unwrap();
        let id = fs::read_to_string(root.join("written")).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"phase2-temporary-config");
        let mut db = Connection::open(&file).unwrap();
        let leases = |db: &Connection| {
            db.query_row("SELECT COUNT(*) FROM t_workspace_lease", [], |r| {
                r.get::<_, i64>(0)
            })
            .unwrap()
        };
        assert!(leases(&db) > 0);
        assert_eq!(unfinished(&db).unwrap(), std::slice::from_ref(&id));
        claim_cleanup(&mut db, &id, None, true).unwrap();
        super::super::mutation::restore_run(&mut db, &id).unwrap();
        finish_cleanup(&mut db, &id).unwrap();
        assert_eq!(leases(&db), 0);
        assert!(unfinished(&db).unwrap().is_empty());
        assert_eq!(fs::read(&path).unwrap(), b"phase2-original-config");
        drop(db);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn phase2_run_worker_serializes_stop_with_a_real_inflight_write_and_ready() {
        for before_ready in [false, true] {
            let root = std::env::temp_dir().join(format!("smom-worker-{}", Uuid::new_v4()));
            std::fs::create_dir(&root).unwrap();
            let mut control = Connection::open(root.join("test.db")).unwrap();
            control
                .execute_batch("PRAGMA journal_mode=WAL; PRAGMA busy_timeout=5000;")
                .unwrap();
            prepare(&mut control);
            let path = root.join("测试配置.txt");
            std::fs::write(&path, b"phase2-original-config").unwrap();
            let (accepted, _) = accept(&mut control, request(&["WebApiHost"], None)).unwrap();
            let id = &accepted.run_id;
            let token = CancellationToken::new();
            let barrier = std::sync::Barrier::new(2);
            std::thread::scope(|scope| {
                let worker = scope.spawn(|| {
                    let mut db = Connection::open(root.join("test.db")).unwrap();
                    db.execute_batch("PRAGMA busy_timeout=5000;").unwrap();
                    let driver = FixtureDriver {
                        path: path.clone(),
                        before_ready,
                        after_write: || {
                            barrier.wait();
                            barrier.wait();
                        },
                    };
                    let mut driver = driver;
                    assert!(execute(&mut db, "test", id, &token, Some(&mut driver)).unwrap());
                    super::super::mutation::restore_run(&mut db, id).unwrap();
                    finish_cleanup(&mut db, id).unwrap();
                });
                barrier.wait();
                let temporary = std::fs::read(&path);
                let stop1 = stop(&mut control, id);
                let stop2 = stop(&mut control, id);
                token.cancel();
                barrier.wait();
                worker.join().unwrap();
                assert_eq!(temporary.unwrap(), b"phase2-temporary-config");
                let expected = if before_ready {
                    "Verifying"
                } else {
                    "Starting"
                };
                assert_eq!(stop1.unwrap().status, expected);
                assert_eq!(stop2.unwrap().status, expected);
            });
            assert_eq!(std::fs::read(&path).unwrap(), b"phase2-original-config");
            assert_eq!(status(&control, id).unwrap().status, "Stopped");
            let page = logs(
                &mut control,
                LogsRequest {
                    run_id: id.clone(),
                    cursor: None,
                    limit: None,
                },
            )
            .unwrap();
            assert!(!page.items.iter().any(|item| item.code == "Ready"));
            assert_eq!(
                page.items
                    .iter()
                    .filter(|item| item.code == "CleanupCompleted")
                    .count(),
                1
            );
            drop(control);
            std::fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    #[ignore = "requires the isolated Phase 2 desktop app to be running"]
    fn phase2_desktop_fixture() {
        let root = std::path::PathBuf::from(std::env::var_os("SMOM_PHASE2_FIXTURE_DIR").unwrap());
        let root = std::fs::canonicalize(root).unwrap();
        let temp = std::fs::canonicalize(std::env::temp_dir()).unwrap();
        assert_eq!(root.parent(), Some(temp.as_path()));
        assert!(root
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("smom-phase2-desktop-"));
        let app_id = std::env::var("SMOM_PHASE5_APP_ID")
            .unwrap_or_else(|_| "com.smompublish.phase2validation".into());
        assert!(
            app_id == "com.smompublish.phase2validation"
                || (app_id.starts_with("com.smompublish.phase5.fixture.")
                    && app_id
                        .bytes()
                        .all(|v| v.is_ascii_alphanumeric() || v == b'.'))
        );
        let app_data = std::path::PathBuf::from(std::env::var_os("APPDATA").unwrap())
            .join(app_id)
            .join("smom.db");
        let path = root.join("workspace").join("sample.txt");
        let mut db =
            Connection::open_with_flags(app_data, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)
                .unwrap();
        db.execute_batch("PRAGMA busy_timeout=5000;").unwrap();
        let profile = std::env::var("SMOM_PHASE2_FIXTURE_PROFILE").unwrap();
        let mut request = request(&["WebApiHost"], None);
        request.profile_id = profile;
        request.request_id = Uuid::new_v4().to_string();
        let (accepted, true) = accept(&mut db, request).unwrap() else {
            panic!("fixture request reused")
        };
        let mut driver = FixtureDriver {
            path,
            before_ready: false,
            after_write: || {
                std::fs::write(root.join("written"), &accepted.run_id).unwrap();
                for _ in 0..120 {
                    std::thread::sleep(std::time::Duration::from_secs(1));
                }
                panic!("fixture was not terminated");
            },
        };
        execute(
            &mut db,
            "isolated-desktop-fixture",
            &accepted.run_id,
            &CancellationToken::new(),
            Some(&mut driver),
        )
        .unwrap();
    }

    #[test]
    fn phase2_run_stop_wins_against_ready_and_late_failure() {
        for from in ["Starting", "Verifying"] {
            let mut db = Connection::open_in_memory().unwrap();
            prepare(&mut db);
            let (accepted, _) = accept(&mut db, request(&["WebApiHost"], None)).unwrap();
            let id = &accepted.run_id;
            assert!(enter(&mut db, id, "Accepted", "Preflighting", "Preflight").unwrap());
            assert!(enter(&mut db, id, "Preflighting", from, "BeforeStop").unwrap());
            stop(&mut db, id).unwrap();
            stop(&mut db, id).unwrap();
            assert!(!enter(&mut db, id, from, "Ready", "Verified").unwrap());
            assert!(claim_cleanup(&mut db, id, Some("ComponentDriverUnavailable"), false).unwrap());
            assert!(!claim_cleanup(&mut db, id, None, false).unwrap());
            finish_cleanup(&mut db, id).unwrap();
            assert_eq!(stop(&mut db, id).unwrap().status, "Stopped");
            let page = logs(
                &mut db,
                LogsRequest {
                    run_id: id.clone(),
                    cursor: None,
                    limit: None,
                },
            )
            .unwrap();
            assert_eq!(
                page.items
                    .iter()
                    .filter(|item| item.code == "CleanupCompleted")
                    .count(),
                1
            );
            assert_eq!(
                page.items
                    .iter()
                    .filter(|item| item.code == "StopRequested")
                    .count(),
                1
            );
        }
    }
}
