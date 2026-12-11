use super::{config_profile::identifier, ProfileFilter, TestEnvError, TestEnvironmentManager};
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
        "InvalidProfile" | "InvalidInput" => ErrorData::invalid_params(error.message, data),
        _ => ErrorData::internal_error(error.message, data),
    }
}

fn window_unavailable() -> ErrorData {
    tool_error(TestEnvError::new(
        "WindowUnavailable",
        "测试配置页面未能打开",
    ))
}

#[tool_router]
impl TestEnvHandler {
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
