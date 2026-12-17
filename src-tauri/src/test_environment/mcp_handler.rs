use super::{
    commands::background, config_profile::identifier, preflight, run, ProfileFilter, TestEnvError,
    TestEnvironmentManager,
};
use super::{
    config_profile::{invalid_input, Component, WebMode},
    scan,
};
use crate::mcp::{bridge, queue};
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{CallToolResult, ContentBlock, ServerCapabilities, ServerInfo};
use rmcp::{schemars, tool, tool_handler, tool_router, ErrorData, ServerHandler};
use serde::Deserialize;
use serde::Serialize;
use serde_json::json;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::time::Duration;
use std::{collections::HashMap, path::Path, sync::Mutex};
use tauri::{AppHandle, Manager};
use tokio::sync::watch;
use tokio::time::{timeout_at, Instant};

#[derive(Clone)]
pub(crate) struct TestEnvHandler {
    app: AppHandle,
}

impl TestEnvHandler {
    pub(crate) fn new(app: AppHandle) -> Self {
        Self { app }
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct OpenConfiguration {
    profile_id: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct InspectProfile {
    profile_id: String,
}

fn tool_error(error: TestEnvError) -> ErrorData {
    let data = Some(json!({ "code": error.code }));
    match error.code.as_str() {
        "InvalidProfile" | "InvalidInput" | "InvalidAccount" | "RunNotFound"
        | "RequestConflict" | "MissingDependency" => ErrorData::invalid_params(error.message, data),
        _ => ErrorData::internal_error(error.message, data),
    }
}

fn window_unavailable() -> ErrorData {
    tool_error(TestEnvError::new(
        "WindowUnavailable",
        "测试配置页面未能打开",
    ))
}

fn structured(
    result: Result<impl serde::Serialize, TestEnvError>,
) -> Result<CallToolResult, ErrorData> {
    let data = serde_json::to_value(result.map_err(tool_error)?)
        .map_err(|_| tool_error(TestEnvError::unavailable()))?;
    Ok(CallToolResult::structured(data))
}

#[tool_router]
impl TestEnvHandler {
    #[tool(
        description = "按项目配置复用或启动 WebApiHost，调用带 ApiService 特性的业务方法。AllowAnonymous 可省略账号，其他方法必须提供 accountName。可能修改数据，勿自动重发。parameters 按顺序传 Value 对象"
    )]
    async fn call_apihost_api(
        &self,
        Parameters(request): Parameters<super::apihost::Call>,
    ) -> Result<CallToolResult, ErrorData> {
        structured(super::apihost::invoke(self.app.clone(), request).await)
    }

    #[tool(description = "只读检查已保存配置、所选组件、端口和测试数据库，返回是否可启动")]
    async fn check_environment(
        &self,
        Parameters(request): Parameters<preflight::CheckRequest>,
    ) -> Result<CallToolResult, ErrorData> {
        let app = self.app.clone();
        structured(
            background(move || {
                app.state::<TestEnvironmentManager>()
                    .check_environment(&app, request)
            })
            .await,
        )
    }

    #[tool(description = "受理测试环境启动，使用同一 requestId 和参数可查询原运行")]
    async fn start_environment(
        &self,
        Parameters(request): Parameters<run::StartRequest>,
    ) -> Result<CallToolResult, ErrorData> {
        let app = self.app.clone();
        structured(
            background(move || app.state::<TestEnvironmentManager>().start(&app, request)).await,
        )
    }

    #[tool(description = "按运行编号查询当前状态、阶段和清理结果")]
    async fn get_status(
        &self,
        Parameters(request): Parameters<run::RunRequest>,
    ) -> Result<CallToolResult, ErrorData> {
        let app = self.app.clone();
        structured(
            background(move || {
                run::status(
                    &app.state::<TestEnvironmentManager>().open(&app)?,
                    &request.run_id,
                )
            })
            .await,
        )
    }

    #[tool(description = "按游标读取指定运行的日志，默认 100 条，每页最多 500 条")]
    async fn get_logs(
        &self,
        Parameters(request): Parameters<run::LogsRequest>,
    ) -> Result<CallToolResult, ErrorData> {
        let app = self.app.clone();
        structured(
            background(move || {
                run::logs(
                    &mut app.state::<TestEnvironmentManager>().open(&app)?,
                    request,
                )
            })
            .await,
        )
    }

    #[tool(description = "记录指定测试运行的停止请求，可重复调用并查询进度")]
    async fn stop_environment(
        &self,
        Parameters(request): Parameters<run::RunRequest>,
    ) -> Result<CallToolResult, ErrorData> {
        let app = self.app.clone();
        structured(
            background(move || {
                app.state::<TestEnvironmentManager>()
                    .stop(&app, &request.run_id)
            })
            .await,
        )
    }
    #[tool(description = "列出未归档的测试环境配置，可按项目和应用环境筛选")]
    async fn list_profiles(
        &self,
        Parameters(filter): Parameters<ProfileFilter>,
    ) -> Result<CallToolResult, ErrorData> {
        let app = self.app.clone();
        let profiles = tauri::async_runtime::spawn_blocking(move || {
            app.state::<TestEnvironmentManager>()
                .list_profiles(&app, filter)
        })
        .await
        .map_err(|_| tool_error(TestEnvError::unavailable()))?
        .map_err(tool_error)?;
        let text = serde_json::to_string(&profiles)
            .map_err(|_| tool_error(TestEnvError::unavailable()))?;
        Ok(CallToolResult::success(vec![ContentBlock::text(text)]))
    }

    #[tool(
        description = "只读检查指定测试配置的组件、Web/PDA 模式、数据库目标及可用账号别名，不返回密码、用户名、组织或凭据引用"
    )]
    async fn inspect_profile(
        &self,
        Parameters(request): Parameters<InspectProfile>,
    ) -> Result<CallToolResult, ErrorData> {
        let app = self.app.clone();
        structured(
            background(move || {
                app.state::<TestEnvironmentManager>()
                    .inspect_profile(&app, &request.profile_id)
            })
            .await,
        )
    }

    #[tool(description = "打开测试配置页面，也可定位到指定的测试配置")]
    async fn open_configuration(
        &self,
        Parameters(request): Parameters<OpenConfiguration>,
    ) -> Result<CallToolResult, ErrorData> {
        self.app
            .state::<TestEnvironmentManager>()
            .check_available()
            .map_err(tool_error)?;
        let deadline = Instant::now() + Duration::from_secs(5);
        let profile_id = if let Some(id) = request.profile_id {
            let id = identifier(&id).map_err(|_| tool_error(TestEnvError::invalid_profile()))?;
            let (app, lookup_id) = (self.app.clone(), id.clone());
            timeout_at(
                deadline,
                tauri::async_runtime::spawn_blocking(move || {
                    app.state::<TestEnvironmentManager>()
                        .get_profile(&app, &lookup_id)
                }),
            )
            .await
            .map_err(|_| window_unavailable())?
            .map_err(|_| tool_error(TestEnvError::unavailable()))?
            .map_err(tool_error)?;
            Some(id)
        } else {
            None
        };
        let payload = profile_id.as_ref().map(|id| json!({"profileId":id}));
        self.dispatch_configuration(deadline, "openTestConfiguration", payload)
            .await?;
        Ok(CallToolResult::structured(
            json!({"opened": true, "profileId": profile_id}),
        ))
    }
    #[tool(
        description = "仅将项目配置候选交给本机用户复核，不保存、不预检、不启动。项目 ID 或唯一名称二选一，已有配置须提供 profileId 和 expectedRevision。仅提供授权的本机根目录及相对文件名，禁传敏感信息。"
    )]
    async fn prepare_project_configuration(
        &self,
        Parameters(SafeInput(mut request)): Parameters<SafeInput>,
    ) -> Result<CallToolResult, ErrorData> {
        let deadline = Instant::now() + Duration::from_secs(5);
        let manager = self.app.state::<TestEnvironmentManager>();
        manager.check_available().map_err(tool_error)?;
        let digest = request.normalize()?;
        let receipt = match reserve(
            &manager.drafts,
            request.request_id.clone(),
            digest,
            deadline,
        )? {
            Reservation::Replay(receiver) => replay(receiver, deadline).await,
            Reservation::Deliver(guard) => {
                let (app, key, id) = (self.app.clone(), guard.key.clone(), guard.id.clone());
                tokio::spawn(async move {
                    tokio::time::sleep_until(deadline + CACHE_TTL).await;
                    let manager = app.state::<TestEnvironmentManager>();
                    if let Ok(mut map) = manager.drafts.lock() {
                        if map.get(&key).is_some_and(|e| e.draft_id == id) {
                            map.remove(&key);
                        }
                    };
                });
                let result = timeout_at(deadline, self.deliver_draft(request, &guard, deadline))
                    .await
                    .unwrap_or_else(|_| Err(window_unavailable()));
                guard.finish(result.clone());
                result
            }
        };
        receipt.map(CallToolResult::structured)
    }
}

impl TestEnvHandler {
    async fn dispatch_configuration(
        &self,
        deadline: Instant,
        action: &str,
        payload: Option<Value>,
    ) -> Result<(), ErrorData> {
        let window = self
            .app
            .get_webview_window("main")
            .ok_or_else(window_unavailable)?;
        window.unminimize().map_err(|_| window_unavailable())?;
        window.show().map_err(|_| window_unavailable())?;
        let _ = window.set_focus();
        timeout_at(deadline, queue::wait_frontend_ready())
            .await
            .map_err(|_| window_unavailable())?;
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(window_unavailable());
        }
        let result = bridge::dispatch_for(&self.app, action, payload, None, remaining).await;
        if !result.success {
            return Err(window_unavailable());
        }
        Ok(())
    }
}

#[tool_handler]
impl ServerHandler for TestEnvHandler {
    fn get_info(&self) -> ServerInfo {
        ServerInfo::new(ServerCapabilities::builder().enable_tools().build())
    }
}

// rmcp includes serde errors in its response. Never echo raw enum or type mismatches.
#[derive(schemars::JsonSchema)]
#[schemars(transparent)]
struct SafeInput(PrepareProjectConfiguration);
impl<'de> Deserialize<'de> for SafeInput {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        PrepareProjectConfiguration::deserialize(deserializer)
            .map(Self)
            .map_err(|_| serde::de::Error::custom("InvalidInput: project draft"))
    }
}

#[derive(Clone, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DraftRoots {
    #[serde(skip_serializing_if = "Option::is_none")]
    csharp: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pda: Option<String>,
}
#[derive(Clone, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DraftHost {
    #[serde(skip_serializing_if = "Option::is_none")]
    project_file: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    launch_profile: Option<String>,
}
#[derive(Clone, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DraftWeb {
    #[serde(skip_serializing_if = "Option::is_none")]
    project_file: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    launch_profile: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    mode: Option<WebMode>,
}
#[derive(Clone, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DraftPda {
    #[serde(skip_serializing_if = "Option::is_none")]
    script: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    login_file: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    home_route: Option<String>,
}
#[derive(Clone, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DraftSuggestions {
    #[serde(skip_serializing_if = "Option::is_none")]
    components: Option<Vec<Component>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    solution: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    build_config: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    platform: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    api: Option<DraftHost>,
    #[serde(skip_serializing_if = "Option::is_none")]
    web: Option<DraftWeb>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pda: Option<DraftPda>,
}
#[derive(Clone, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PrepareProjectConfiguration {
    request_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    correlation_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    project_id: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    project_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    profile_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    expected_revision: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    roots: Option<DraftRoots>,
    suggestions: DraftSuggestions,
}
#[test]
fn project_draft_rejects_nested_secrets() {
    let mut value = json!({
        "requestId":"6c970012-b565-48b6-b963-4f1677ce252a","projectId":303,
        "roots":{"pda":"F:/Demo/PDA"},"suggestions":{"pda":{"script":"dev"}}
    });
    assert!(serde_json::from_value::<PrepareProjectConfiguration>(value.clone()).is_ok());
    value["suggestions"]["pda"]["password"] = json!("synthetic");
    assert!(serde_json::from_value::<PrepareProjectConfiguration>(value).is_err());
}

fn invalid_field(field: &'static str) -> ErrorData {
    ErrorData::invalid_params(
        "项目草稿字段无效",
        Some(json!({"code":"InvalidInput","field":field})),
    )
}

// Lexical validation only. No project file access before local confirmation.
fn valid_label(s: &str) -> bool {
    !s.trim().is_empty()
        && s.len() <= 256
        && s.chars()
            .all(|c| c.is_alphanumeric() || " ._+-()（）[]".contains(c))
}
fn valid_segments(s: &str) -> bool {
    s.len() <= 4096
        && s.split(['/', '\\'])
            .all(|part| valid_label(part) && !part.ends_with([' ', '.']))
}
fn valid_root(root: &str) -> bool {
    let bytes = root.as_bytes();
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'/' | b'\\')
        && (bytes.len() == 3 || valid_segments(root[3..].trim_end_matches(['/', '\\'])))
}
fn valid_file(s: &str, suffix: &str) -> bool {
    valid_segments(s)
        && s.to_ascii_lowercase().ends_with(suffix)
        && scan::normalized_relative(Path::new(""), Path::new(s)).is_some()
}

impl PrepareProjectConfiguration {
    fn normalize(&mut self) -> Result<[u8; 32], ErrorData> {
        self.request_id = identifier(&self.request_id).map_err(|_| invalid_field("requestId"))?;
        if let Some(id) = &mut self.correlation_id {
            *id = identifier(id).map_err(|_| invalid_field("correlationId"))?;
        }
        if self.project_id.is_some() == self.project_name.is_some()
            || self.project_id.is_some_and(|i| i <= 0)
        {
            return Err(invalid_field("projectId"));
        }
        if let Some(name) = &mut self.project_name {
            *name = name.trim().to_string();
            if !valid_label(name) {
                return Err(invalid_field("projectName"));
            }
        }
        if self.profile_id.is_some() != self.expected_revision.is_some()
            || self.expected_revision.is_some_and(|r| r <= 0)
        {
            return Err(invalid_field("expectedRevision"));
        }
        if let Some(id) = &mut self.profile_id {
            *id = identifier(id).map_err(|_| invalid_field("profileId"))?;
        }
        if let Some(roots) = &self.roots {
            if roots
                .csharp
                .iter()
                .chain(&roots.pda)
                .any(|root| !valid_root(root))
            {
                return Err(invalid_field("roots"));
            }
        }
        let s = &self.suggestions;
        if s.solution
            .as_deref()
            .is_some_and(|v| !valid_file(v, ".sln"))
        {
            return Err(invalid_field("solution"));
        }
        for (field, file, launch) in [
            (
                "api",
                s.api.as_ref().and_then(|h| h.project_file.as_ref()),
                s.api.as_ref().and_then(|h| h.launch_profile.as_ref()),
            ),
            (
                "web",
                s.web.as_ref().and_then(|h| h.project_file.as_ref()),
                s.web.as_ref().and_then(|h| h.launch_profile.as_ref()),
            ),
        ] {
            if file.is_some_and(|v| !valid_file(v, ".csproj"))
                || launch.is_some_and(|v| !valid_label(v))
            {
                return Err(invalid_field(field));
            }
        }
        if s.build_config
            .iter()
            .chain(&s.platform)
            .any(|v| !valid_label(v))
        {
            return Err(invalid_field("buildConfig/platform"));
        }
        if let Some(pda) = &s.pda {
            if pda.script.as_deref().is_some_and(|v| v != "dev")
                || pda
                    .login_file
                    .as_deref()
                    .is_some_and(|v| !valid_file(v, ".js"))
                || pda.home_route.as_deref().is_some_and(|v| {
                    !v.starts_with('/')
                        || !valid_segments(v.strip_prefix("/#/").unwrap_or(&v[1..]))
                        || v.contains("//")
                        || v.contains('\\')
                })
            {
                return Err(invalid_field("pda"));
            }
        }
        let bytes = serde_json::to_vec(self).map_err(|_| invalid_field("suggestions"))?;
        Ok(Sha256::digest(bytes).into())
    }

    fn locate(&self, db: &rusqlite::Connection) -> Result<i64, ErrorData> {
        let (count,id,profiles,matched):(i64,Option<i64>,i64,i64)=db.query_row(
            "SELECT count(DISTINCT p.id), min(p.id), count(f.id), count(CASE WHEN f.id=?3 AND f.revision=?4 THEN 1 END)
             FROM t_project p LEFT JOIN t_test_env_profile f ON p.id=f.project_id AND f.archived=0
             WHERE p.id=?1 OR p.name=?2 COLLATE BINARY",
            rusqlite::params![self.project_id,self.project_name,self.profile_id,self.expected_revision],
            |row|Ok((row.get(0)?,row.get(1)?,row.get(2)?,row.get(3)?)))
            .map_err(|_|tool_error(TestEnvError::unavailable()))?;
        let id = id
            .filter(|id| *id > 0 && count == 1)
            .ok_or_else(|| invalid_field("projectId/projectName"))?;
        if self.profile_id.is_some() && matched != 1 {
            return Err(ErrorData::invalid_params(
                "配置不匹配，请核对修订",
                Some(json!({"code":"RevisionConflict"})),
            ));
        }
        if profiles > 0 && self.profile_id.is_none() {
            return Err(ErrorData::invalid_params(
                "请使用 list_profiles 核对已有修订",
                Some(json!({"code":"RevisionConflict","projectId":id})),
            ));
        }
        if profiles == 0
            && !self
                .roots
                .as_ref()
                .is_some_and(|r| r.csharp.is_some() || r.pda.is_some())
        {
            return Err(invalid_field("roots"));
        }
        Ok(id)
    }

    fn preview(mut self, id: i64, draft_id: &str) -> Result<Value, ErrorData> {
        self.project_id = Some(id);
        self.project_name = None;
        let mut value = serde_json::to_value(self).map_err(|_| invalid_field("suggestions"))?;
        value["draftId"] = json!(draft_id);
        Ok(value)
    }
}

type Receipt = Result<Value, ErrorData>;
type Drafts = Mutex<HashMap<String, DraftDelivery>>;
const CACHE_TTL: Duration = Duration::from_secs(300);
pub(super) struct DraftDelivery {
    digest: [u8; 32],
    draft_id: String,
    deadline: Instant,
    expires: Instant,
    preview: Option<Value>,
    result: watch::Sender<Option<Receipt>>,
}

pub(super) fn take_draft(drafts: &Drafts, draft_id: &str) -> Result<Value, TestEnvError> {
    drafts
        .lock()
        .map_err(|_| TestEnvError::unavailable())?
        .values_mut()
        .find(|item| item.draft_id == draft_id && Instant::now() < item.deadline)
        .and_then(|item| item.preview.take())
        .ok_or_else(invalid_input)
}

enum Reservation<'a> {
    Deliver(DeliveryGuard<'a>),
    Replay(watch::Receiver<Option<Receipt>>),
}
struct DeliveryGuard<'a> {
    drafts: &'a Drafts,
    key: String,
    id: String,
}

fn reserve(
    drafts: &Drafts,
    key: String,
    digest: [u8; 32],
    deadline: Instant,
) -> Result<Reservation<'_>, ErrorData> {
    let mut map = drafts
        .lock()
        .map_err(|_| tool_error(TestEnvError::unavailable()))?;
    map.retain(|_, entry| entry.expires > Instant::now());
    if let Some(item) = map.get(&key) {
        if item.digest != digest {
            return Err(tool_error(TestEnvError::new(
                "RequestConflict",
                "请求编号已用于其他草稿",
            )));
        }
        return Ok(Reservation::Replay(item.result.subscribe()));
    }
    if map.len() >= 32 {
        return Err(tool_error(TestEnvError::new(
            "Busy",
            "项目草稿投递繁忙，请稍后重试",
        )));
    }
    let id = uuid::Uuid::new_v4().to_string();
    map.insert(
        key.clone(),
        DraftDelivery {
            digest,
            draft_id: id.clone(),
            deadline,
            expires: deadline + CACHE_TTL,
            preview: None,
            result: watch::channel(None).0,
        },
    );
    Ok(Reservation::Deliver(DeliveryGuard { drafts, key, id }))
}

impl DeliveryGuard<'_> {
    fn offer(&self, value: Value) -> Result<(), ErrorData> {
        let mut map = self.drafts.lock().map_err(|_| window_unavailable())?;
        let entry = map
            .get_mut(&self.key)
            .filter(|e| e.draft_id == self.id && Instant::now() < e.deadline)
            .ok_or_else(window_unavailable)?;
        entry.preview = Some(value);
        Ok(())
    }
    fn finish(&self, result: Receipt) {
        if let Ok(mut map) = self.drafts.lock() {
            if let Some(entry) = map
                .get_mut(&self.key)
                .filter(|e| e.draft_id == self.id && e.result.borrow().is_none())
            {
                entry.preview = None;
                entry.expires = Instant::now() + CACHE_TTL;
                entry.result.send_replace(Some(result));
            }
        }
    }
}
impl Drop for DeliveryGuard<'_> {
    fn drop(&mut self) {
        self.finish(Err(window_unavailable()))
    }
}

async fn replay(mut receiver: watch::Receiver<Option<Receipt>>, deadline: Instant) -> Receipt {
    let result = timeout_at(deadline, receiver.wait_for(Option::is_some))
        .await
        .map_err(|_| window_unavailable())?
        .map_err(|_| window_unavailable())?;
    result.clone().ok_or_else(window_unavailable)?
}

impl TestEnvHandler {
    async fn deliver_draft(
        &self,
        request: PrepareProjectConfiguration,
        guard: &DeliveryGuard<'_>,
        deadline: Instant,
    ) -> Receipt {
        let app = self.app.clone();
        let (project_id, request) = tauri::async_runtime::spawn_blocking(move || {
            let db = app
                .state::<TestEnvironmentManager>()
                .open(&app)
                .map_err(tool_error)?;
            request.locate(&db).map(|id| (id, request))
        })
        .await
        .map_err(|_| tool_error(TestEnvError::unavailable()))??;
        guard.offer(request.preview(project_id, &guard.id)?)?;
        self.dispatch_configuration(deadline, "openTestDraft", Some(json!({"draftId":guard.id})))
            .await?;
        Ok(
            json!({"status":"pendingReview","draftId":guard.id,"projectId":project_id,"saved":false,"started":false}),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn example() -> Value {
        json!({
            "requestId":"6c970012-b565-48b6-b963-4f1677ce252a","projectName":" 海创 ",
            "roots":{"csharp":"F:/示例/海创/SMOM","pda":"F:/示例/海创/PDA"},
            "suggestions":{
                "components":["WebApiHost","WebClient","PDA"],
                "solution":"Demo.sln","buildConfig":"Debug",
                "api":{"projectFile":"Api/SIE.WebApiHost.csproj","launchProfile":"WebAPIHost"},
                "web":{"projectFile":"Web/WebClient.csproj","launchProfile":"WebClient","mode":"Remote"},
                "pda":{"script":"dev","loginFile":"src/assets/js/devLogin.js","homeRoute":"/#/home/homepage"}
            }
        })
    }
    #[test]
    fn project_draft_rejects_paths_commands_and_unknown_fields() {
        for (field, value) in [
            ("/suggestions/pda/script", "build"),
            ("/suggestions/pda/homeRoute", "//external"),
            ("/suggestions/pda/homeRoute", "/#/../../admin"),
            ("/suggestions/api/projectFile", "C:/Api.csproj"),
            ("/suggestions/web/projectFile", "../Api.csproj"),
            ("/suggestions/solution", "../Other.sln"),
            ("/suggestions/buildConfig", "Debug && whoami"),
            ("/suggestions/api/launchProfile", "https://external"),
            ("/roots/csharp", "//machine/docs"),
            ("/roots/pda", "C:/../Other"),
            ("/requestId", "invalid"),
        ] {
            let mut data = example();
            *data.pointer_mut(field).unwrap() = json!(value);
            let mut request: PrepareProjectConfiguration = serde_json::from_value(data).unwrap();
            let err = request.normalize().unwrap_err();
            assert!(!format!("{err:?}").contains(value));
        }
        let mut data = example();
        data["suggestions"]["web"]["mode"] = json!("synthetic-sensitive-value");
        let err = serde_json::from_value::<SafeInput>(data).err().unwrap();
        assert!(!err.to_string().contains("synthetic-sensitive-value"));
        let mut data = example();
        data["suggestions"]["api"]["mode"] = json!("Local");
        assert!(serde_json::from_value::<PrepareProjectConfiguration>(data).is_err());
    }
    #[test]
    fn project_draft_project_and_revision_are_verified_without_writes() {
        let mut db = rusqlite::Connection::open_in_memory().unwrap();
        super::super::store::migrate(&mut db).unwrap();
        db.execute_batch(
            "CREATE TABLE t_project(id INTEGER PRIMARY KEY,name TEXT);
            INSERT INTO t_project VALUES(303,'海创'),(304,'海创');",
        )
        .unwrap();
        let mut req: PrepareProjectConfiguration = serde_json::from_value(example()).unwrap();
        req.normalize().unwrap();
        assert!(req.locate(&db).is_err());
        db.execute_batch("UPDATE t_project SET name='Other' WHERE id=304")
            .unwrap();
        let id = req.locate(&db).unwrap();
        assert_eq!(id, 303);
        let preview = req.clone().preview(id, "test").unwrap();
        assert_eq!(preview["projectId"], 303);
        assert!(preview.get("projectName").is_none() && preview.get("profileId").is_none());
        req.roots = None;
        assert!(req.locate(&db).is_err());
        let profile = uuid::Uuid::new_v4().to_string();
        db.execute(
            "INSERT INTO t_test_env_profile VALUES(?1,303,1,'A',2,'{}',0)",
            [&profile],
        )
        .unwrap();
        assert_eq!(
            req.locate(&db).unwrap_err().data,
            Some(json!({"projectId":303,"code":"RevisionConflict"}))
        );
        req.profile_id = Some(profile);
        assert!(req.normalize().is_err());
        req.expected_revision = Some(1);
        assert!(req.locate(&db).is_err());
        req.expected_revision = Some(2);
        assert_eq!(req.locate(&db).unwrap(), 303);
        req.project_name = Some("Other".to_owned());
        assert!(req.locate(&db).is_err());
        assert_eq!(
            db.query_row("SELECT count(*) FROM t_test_env_profile", [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            1
        );
        assert_eq!(
            db.query_row("SELECT count(*) FROM t_test_env_run", [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            0
        );
    }
    #[tokio::test]
    async fn project_draft_single_claim_and_receipt_replay() {
        let drafts = Drafts::default();
        let deadline = Instant::now() + Duration::from_secs(5);
        let request = || reserve(&drafts, "key".into(), [1; 32], deadline).unwrap();
        let Reservation::Deliver(guard) = request() else {
            panic!()
        };
        let Reservation::Replay(receiver) = request() else {
            panic!()
        };
        assert!(reserve(&drafts, "key".into(), [2; 32], deadline).is_err());
        guard.offer(json!(true)).unwrap();
        assert_eq!(take_draft(&drafts, &guard.id).unwrap(), json!(true));
        assert!(take_draft(&drafts, &guard.id).is_err());
        let success = json!({"status":"pendingReview"});
        guard.finish(Ok(success.clone()));
        drop(guard);
        assert_eq!(replay(receiver, deadline).await.unwrap(), success);
        let Reservation::Replay(receiver) = request() else {
            panic!()
        };
        assert_eq!(replay(receiver, deadline).await.unwrap(), success);
    }
    #[tokio::test]
    async fn project_draft_cancel_expiry_and_capacity() {
        let drafts = Drafts::default();
        let deadline = Instant::now() + Duration::from_secs(5);
        let Reservation::Deliver(guard) =
            reserve(&drafts, "key".into(), [1; 32], deadline).unwrap()
        else {
            panic!()
        };
        guard.offer(json!(true)).unwrap();
        drafts.lock().unwrap().get_mut("key").unwrap().deadline = Instant::now();
        assert!(take_draft(&drafts, &guard.id).is_err());
        drop(guard);
        assert!(drafts.lock().unwrap()["key"].preview.is_none());
        let Reservation::Replay(receiver) =
            reserve(&drafts, "key".into(), [1; 32], deadline).unwrap()
        else {
            panic!()
        };
        assert!(replay(receiver, deadline).await.is_err());
        for i in 0..31 {
            reserve(&drafts, i.to_string(), [1; 32], deadline).unwrap();
        }
        assert!(reserve(&drafts, "overflow".into(), [1; 32], deadline).is_err());
    }
}
#[test]
fn project_draft_tool_contract() {
    let tools = TestEnvHandler::tool_router().list_all();
    assert_eq!(tools.len(), 10);
    let tool = tools
        .iter()
        .find(|tool| tool.name == "prepare_project_configuration")
        .unwrap();
    let fields = tool.input_schema["properties"].as_object().unwrap();
    assert!(fields.contains_key("expectedRevision") && fields.contains_key("suggestions"));
    assert_eq!(tool.input_schema["additionalProperties"], false);
}

#[test]
fn test_environment_tool_contract() {
    let tools = TestEnvHandler::tool_router().list_all();
    let mut names: Vec<_> = tools.iter().map(|tool| tool.name.as_ref()).collect();
    names.sort_unstable();
    assert_eq!(
        names,
        [
            "call_apihost_api",
            "check_environment",
            "get_logs",
            "get_status",
            "inspect_profile",
            "list_profiles",
            "open_configuration",
            "prepare_project_configuration",
            "start_environment",
            "stop_environment",
        ]
    );
    for tool in tools {
        let fields = tool.input_schema["properties"].as_object().unwrap();
        if tool.name == "call_apihost_api" {
            assert_eq!(fields.len(), 5);
            for name in [
                "profileId",
                "accountName",
                "apiType",
                "method",
                "parameters",
            ] {
                assert!(fields.contains_key(name));
            }
            assert_eq!(tool.input_schema["additionalProperties"], false);
            assert!(!tool.input_schema["required"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v == "accountName"));
        }

        let start = tool.name == "start_environment";
        assert_eq!(
            fields.contains_key("expectedRevision"),
            start || tool.name == "prepare_project_configuration"
        );
        if start || tool.name == "check_environment" {
            for field in ["webAutoLogin", "webBackendSource", "pdaBackendSource"] {
                assert!(fields.contains_key(field));
            }
        }
    }
}
