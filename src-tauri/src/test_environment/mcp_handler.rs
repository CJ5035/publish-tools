use super::{
    commands::background, config_profile::identifier, preflight, run, ProfileFilter, TestEnvError,
    TestEnvironmentManager,
};
use crate::mcp::{bridge, queue};
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{CallToolResult, ContentBlock, ServerCapabilities, ServerInfo};
use rmcp::{schemars, tool, tool_handler, tool_router, ErrorData, ServerHandler};
use serde::Deserialize;
use serde_json::json;
use std::time::Duration;
use tauri::{AppHandle, Manager};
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
        let payload = profile_id.as_ref().map(|id| json!({"profileId": id}));
        let result =
            bridge::dispatch_for(&self.app, "openTestConfiguration", payload, None, remaining)
                .await;
        if !result.success {
            return Err(window_unavailable());
        }
        Ok(CallToolResult::structured(
            json!({"opened": true, "profileId": profile_id}),
        ))
    }
}

#[tool_handler]
impl ServerHandler for TestEnvHandler {
    fn get_info(&self) -> ServerInfo {
        ServerInfo::new(ServerCapabilities::builder().enable_tools().build())
    }
}
