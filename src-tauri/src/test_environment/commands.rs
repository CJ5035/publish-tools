use super::{
    config_profile, connector, scan, ProfileDetail, ProfileFilter, ProfileItem, TestEnvError,
    TestEnvironmentManager,
};
use serde::de::DeserializeOwned;
use serde_json::Value;
use tauri::{AppHandle, Manager};

use crate::{
    config,
    mcp::manager::{endpoints, EndpointSettings},
};

fn decode<T: DeserializeOwned>(request: Value) -> Result<T, TestEnvError> {
    serde_json::from_value(request).map_err(|_| config_profile::invalid_input())
}

async fn background<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, TestEnvError> + Send + 'static,
) -> Result<T, TestEnvError> {
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|_| TestEnvError::unavailable())?
}

#[tauri::command]
pub async fn test_env_list_profiles(
    app: AppHandle,
    request: Value,
) -> Result<Vec<ProfileItem>, TestEnvError> {
    let filter: ProfileFilter = decode(request)?;
    background(move || {
        app.state::<TestEnvironmentManager>()
            .list_profiles(&app, filter)
    })
    .await
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct GetRequest {
    profile_id: String,
}

#[tauri::command]
pub async fn test_env_get_profile(
    app: AppHandle,
    request: Value,
) -> Result<ProfileDetail, TestEnvError> {
    let request: GetRequest = decode(request)?;
    background(move || {
        app.state::<TestEnvironmentManager>()
            .get_profile(&app, &request.profile_id)
    })
    .await
}

#[tauri::command]
pub async fn test_env_save_profile(
    app: AppHandle,
    request: Value,
) -> Result<ProfileDetail, TestEnvError> {
    let request = decode(request)?;
    background(move || {
        app.state::<TestEnvironmentManager>()
            .write(&app, |db, created| {
                config_profile::save(db, created, request)
            })
    })
    .await
}

#[tauri::command]
pub async fn test_env_archive_profile(app: AppHandle, request: Value) -> Result<(), TestEnvError> {
    let request = decode(request)?;
    background(move || {
        app.state::<TestEnvironmentManager>()
            .write(&app, |db, _| config_profile::archive(db, request))
    })
    .await
}

#[tauri::command]
pub async fn test_env_scan(
    app: AppHandle,
    request: Value,
) -> Result<scan::ScanResult, TestEnvError> {
    let request: scan::ScanRequest = decode(request)?;
    background(move || {
        app.state::<TestEnvironmentManager>().check_available()?;
        let probe = request
            .probe_powershell
            .then(|| request.csharp_root.clone())
            .flatten();
        let mut result = scan::scan(request)?;
        if let Some(path) = probe.filter(|path| !path.trim().is_empty()) {
            match super::helper::probe(&app, &path) {
                Ok(message) => result.diagnostics.insert(0, message),
                Err(error) => result
                    .diagnostics
                    .insert(0, format!("{} · {}", error.code, error.message)),
            }
        }
        Ok(result)
    })
    .await
}

#[tauri::command]
pub async fn test_env_list_connectors(
    app: AppHandle,
) -> Result<Vec<connector::ConnectorItem>, TestEnvError> {
    background(move || connector::list(&app.state::<TestEnvironmentManager>().open(&app)?)).await
}

#[tauri::command]
pub async fn test_env_save_connector(
    app: AppHandle,
    request: Value,
) -> Result<connector::ConnectorItem, TestEnvError> {
    let request = decode(request)?;
    background(move || {
        app.state::<TestEnvironmentManager>()
            .write(&app, |db, created| connector::save(db, created, request))
    })
    .await
}

#[tauri::command]
pub async fn test_env_preview_connector_file(
    app: AppHandle,
    request: Value,
) -> Result<Vec<connector::ConnectorCandidate>, TestEnvError> {
    let request = decode(request)?;
    background(move || {
        app.state::<TestEnvironmentManager>().check_available()?;
        connector::preview(request)
    })
    .await
}

#[tauri::command]
pub async fn test_env_import_connector(
    app: AppHandle,
    request: Value,
) -> Result<connector::ConnectorItem, TestEnvError> {
    let request = decode(request)?;
    background(move || {
        let manager = app.state::<TestEnvironmentManager>();
        manager.check_available()?;
        let request = connector::import(request)?;
        manager.write(&app, |db, created| connector::save(db, created, request))
    })
    .await
}

#[tauri::command]
pub fn test_env_get_endpoints(app: AppHandle) -> EndpointSettings {
    endpoints(&app)
}

#[derive(serde::Deserialize)]
pub struct SetTestMcpEnabled {
    enabled: bool,
}

#[tauri::command]
pub async fn test_env_set_mcp_enabled(
    app: AppHandle,
    request: SetTestMcpEnabled,
) -> Result<EndpointSettings, TestEnvError> {
    background(move || {
        config::update_test_mcp_enabled(&app, request.enabled)?;
        Ok(endpoints(&app))
    })
    .await
}

#[tauri::command]
pub async fn test_env_get_client_config(app: AppHandle) -> Result<Value, TestEnvError> {
    background(move || {
        let settings = endpoints(&app);
        if settings.test.status != "ok" {
            return Err(TestEnvError::new(
                "EndpointUnavailable",
                "测试 MCP 端点当前不可用",
            ));
        }
        let token = super::read_mcp_token()?;
        Ok(serde_json::json!({
            "mcpServers": { "smom-test-environment": {
                "type": "http",
                "url": format!("http://127.0.0.1:{}/test-mcp", settings.port),
                "headers": { "Authorization": format!("Bearer {token}") }
            } }
        }))
    })
    .await
}
