use super::{
    config_profile, connector, csharp, mutation, preflight, run, scan, ProfileDetail,
    ProfileFilter, ProfileItem, TestEnvError, TestEnvironmentManager,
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

pub(super) async fn background<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, TestEnvError> + Send + 'static,
) -> Result<T, TestEnvError> {
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|_| TestEnvError::unavailable())?
}

#[tauri::command]
pub async fn test_env_check_environment(
    app: AppHandle,
    request: Value,
) -> Result<preflight::CheckSummary, TestEnvError> {
    let request = decode(request)?;
    background(move || {
        app.state::<TestEnvironmentManager>()
            .check_environment(&app, request)
    })
    .await
}

#[tauri::command]
pub async fn test_env_start(
    app: AppHandle,
    request: Value,
) -> Result<run::RunSummary, TestEnvError> {
    let request = decode(request)?;
    background(move || app.state::<TestEnvironmentManager>().start(&app, request)).await
}

#[tauri::command]
pub async fn test_env_status(
    app: AppHandle,
    request: Value,
) -> Result<run::RunSummary, TestEnvError> {
    let request: run::RunRequest = decode(request)?;
    background(move || {
        run::status(
            &app.state::<TestEnvironmentManager>().open(&app)?,
            &request.run_id,
        )
    })
    .await
}

#[tauri::command]
pub async fn test_env_logs(app: AppHandle, request: Value) -> Result<run::LogPage, TestEnvError> {
    let request = decode(request)?;
    background(move || {
        run::logs(
            &mut app.state::<TestEnvironmentManager>().open(&app)?,
            request,
        )
    })
    .await
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RetryLoginRequest {
    run_id: String,
    checked_utc: String,
    #[serde(default)]
    continue_web: bool,
}

#[tauri::command]
pub async fn test_env_retry_login(app: AppHandle, request: Value) -> Result<run::RunSummary, TestEnvError> {
    let request: RetryLoginRequest = decode(request)?;
    background(move || {
        let _permit = crate::shutdown::admit().map_err(super::closing)?;
        run::retry_login(&mut app.state::<TestEnvironmentManager>().open(&app)?, &request.run_id, &request.checked_utc, request.continue_web)
    }).await
}

#[tauri::command]
pub async fn test_env_stop(
    app: AppHandle,
    request: Value,
) -> Result<run::RunSummary, TestEnvError> {
    let request: run::RunRequest = decode(request)?;
    background(move || {
        app.state::<TestEnvironmentManager>()
            .stop(&app, &request.run_id)
    })
    .await
}

#[tauri::command]
pub async fn test_env_list_runs(
    app: AppHandle,
    request: Value,
) -> Result<Vec<run::RunSummary>, TestEnvError> {
    let request: run::ListRequest = decode(request)?;
    background(move || {
        run::list(
            &app.state::<TestEnvironmentManager>().open(&app)?,
            request.profile_id.as_deref(),
        )
    })
    .await
}

#[tauri::command]
pub async fn test_env_get_recovery_details(
    app: AppHandle,
    request: Value,
) -> Result<Vec<mutation::RecoveryDetail>, TestEnvError> {
    let request: run::RunRequest = decode(request)?;
    background(move || {
        let manager = app.state::<TestEnvironmentManager>();
        let db = manager.open(&app)?;
        let run = run::status(&db, &request.run_id)?;
        manager.with_recovery(&run.run_id, |_| mutation::details(&db, &run.run_id))
    })
    .await
}

#[tauri::command]
pub async fn test_env_retry_recovery(
    app: AppHandle,
    request: Value,
) -> Result<run::RunSummary, TestEnvError> {
    let request: csharp::RecoveryRequest = decode(request)?;
    background(move || {
        let manager = app.state::<TestEnvironmentManager>();
        let mut db = manager.open(&app)?;
        let run = run::status(&db, &request.run_id)?;
        manager.with_recovery(&run.run_id, |_| {
            let run = run::status(&db, &run.run_id)?;
            if matches!(run.status.as_str(), "NeedsAttention" | "Stopping") {
                manager.complete_cleanup(&app, &mut db, &run.run_id, Some(&request))?;
            }
            run::status(&db, &run.run_id).map(run::without_sessions)
        })
    })
    .await
}

#[tauri::command]
pub async fn test_env_resource_recovery_details(
    app: AppHandle,
    request: Value,
) -> Result<Vec<csharp::ResourceRecoveryDetail>, TestEnvError> {
    let request: run::RunRequest = decode(request)?;
    background(move || {
        csharp::recovery_details(
            &app,
            &app.state::<TestEnvironmentManager>().open(&app)?,
            &request.run_id,
        )
    })
    .await
}

#[tauri::command]
pub async fn test_env_keep_current(
    app: AppHandle,
    request: Value,
) -> Result<run::RunSummary, TestEnvError> {
    let request: mutation::KeepRequest = decode(request)?;
    background(move || {
        let manager = app.state::<TestEnvironmentManager>();
        let mut db = manager.open(&app)?;
        let id = mutation::run_id(&db, &request.mutation_id)?;
        manager.with_recovery(&id, |_| {
            mutation::keep(&mut db, request)?;
            manager.settle_cleanup(&app, &mut db, &id)?;
            run::status(&db, &id).map(run::without_sessions)
        })
    })
    .await
}

#[tauri::command]
pub async fn test_env_save_recovery_copy(
    app: AppHandle,
    request: Value,
) -> Result<(), TestEnvError> {
    let request: mutation::SaveCopyRequest = decode(request)?;
    background(move || {
        let manager = app.state::<TestEnvironmentManager>();
        let db = manager.open(&app)?;
        let id = mutation::run_id(&db, &request.mutation_id)?;
        manager.with_recovery(&id, |permit| {
            mutation::save_copy(&app, &db, request, permit)
        })
    })
    .await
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

// A new UI must never send a shared list to an older binary that ignores it.
#[tauri::command]
pub async fn test_env_save_project_profile(
    app: AppHandle,
    request: Value,
) -> Result<ProfileDetail, TestEnvError> {
    test_env_save_profile(app, request).await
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

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct TakeDraftRequest {
    draft_id: String,
}

#[test]
fn project_draft_request_matches_tauri_envelope() {
    let args = serde_json::json!({"request":{"draftId":"draft-1"}});
    let request: TakeDraftRequest = decode(args["request"].clone()).unwrap();
    assert_eq!(request.draft_id, "draft-1");
    assert!(decode::<TakeDraftRequest>(args).is_err());
    assert!(decode::<TakeDraftRequest>(serde_json::json!({"draftId":"x","extra":1})).is_err());
}

#[tauri::command]
pub fn test_env_take_project_draft(
    window: tauri::WebviewWindow,
    request: Value,
) -> Result<Value, TestEnvError> {
    if window.label() != "main" {
        return Err(config_profile::invalid_input());
    }
    let TakeDraftRequest { draft_id } = decode(request)?;
    super::mcp_handler::take_draft(&window.state::<TestEnvironmentManager>().drafts, &draft_id)
}

#[tauri::command]
pub async fn test_env_publish_candidates(
    app: AppHandle,
    request: Value,
) -> Result<Vec<scan::PublishCandidate>, TestEnvError> {
    let filter: ProfileFilter = decode(request)?;
    let (Some(project), Some(environment)) = (filter.project_id, filter.environment) else {
        return Err(config_profile::invalid_input());
    };
    background(move || {
        let db = app.state::<TestEnvironmentManager>().open(&app)?;
        scan::publish_candidates(&db, project, environment)
    }).await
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

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DatabaseProjectsRequest {
    connector_id: String,
}

#[tauri::command]
pub async fn test_env_database_projects(app: AppHandle, request: Value) -> Result<Vec<connector::DatabaseProject>, TestEnvError> {
    let request: DatabaseProjectsRequest = decode(request)?;
    let snapshot = background(move || {
        let db = app.state::<TestEnvironmentManager>().open(&app)?;
        let (item, credential_ref) = connector::get(&db, &request.connector_id)?;
        Ok(run::SnapshotConnector { item, credential_ref })
    }).await?;
    connector::list_projects(&snapshot).await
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
        let _permit = crate::shutdown::admit().map_err(super::closing)?;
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

#[derive(serde::Deserialize)]
#[serde(
    tag = "source",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum TemplateSource {
    Profile { profile_id: String },
    File { path: String },
}
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ExportRequest {
    profile_id: String,
    expected_revision: i64,
    path: String,
}

pub(super) fn read_template(path: &str) -> Result<config_profile::ProfileTemplate, TestEnvError> {
    use config_profile::{ProfileTemplate, TEMPLATE_LIMIT};
    use std::{fs, io::Read, os::windows::fs::MetadataExt};
    let bad = || TestEnvError::new("InvalidInput", "请选择不超过 1 MiB 的普通模板文件");
    let meta = fs::symlink_metadata(path).map_err(|_| bad())?;
    if !meta.is_file() || meta.file_attributes() & 0x400 != 0 || meta.len() > TEMPLATE_LIMIT {
        return Err(bad());
    }
    let file = fs::File::open(path).map_err(|_| bad())?;
    if !file.metadata().is_ok_and(|m| m.is_file()) {
        return Err(bad());
    }
    let mut bytes = Vec::new();
    file.take(TEMPLATE_LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| bad())?;
    ProfileTemplate::parse(&bytes)
}

#[tauri::command]
pub async fn test_env_preview_template(
    app: AppHandle,
    request: Value,
) -> Result<Value, TestEnvError> {
    let source = decode(request)?;
    background(move || match source {
        TemplateSource::Profile { profile_id } => {
            let (template, revision) = app
                .state::<TestEnvironmentManager>()
                .get_profile(&app, &profile_id)?
                .template(None)?;
            Ok(serde_json::json!({"template":template,"revision":revision}))
        }
        TemplateSource::File { path } => Ok(serde_json::json!({"template":read_template(&path)?})),
    })
    .await
}

pub(super) fn write_template(path: &str, bytes: &[u8]) -> Result<(), String> {
    use std::{fs::OpenOptions, io::Write, os::windows::fs::OpenOptionsExt};
    use windows_sys::Win32::Storage::FileSystem::{DELETE, FILE_GENERIC_WRITE};
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .access_mode(FILE_GENERIC_WRITE | DELETE)
        .share_mode(0)
        .open(path)
        .map_err(|_| "CreateFailed")?;
    if file.write_all(bytes).and_then(|_| file.sync_all()).is_err() {
        mutation::delete(&file).map_err(|_| "IncompleteFile")?;
        return Err("WriteFailed".into());
    }
    Ok(())
}

#[tauri::command]
pub async fn test_env_export_template(app: AppHandle, request: Value) -> Result<(), TestEnvError> {
    use crate::cmd_module::workspace_commands::{run, write};
    let ExportRequest {
        profile_id,
        expected_revision,
        path,
    } = decode(request)?;
    let handle = app.clone();
    let bytes = background(move || {
        handle
            .state::<TestEnvironmentManager>()
            .get_profile(&handle, &profile_id)?
            .template(Some(expected_revision))?
            .0
            .bytes()
    })
    .await?;
    run(&app, None, vec![write(&path)], async move {
        write_template(&path, &bytes)
    })
    .await
    .map_err(|e| {
        if e.starts_with("ShuttingDown") {
            TestEnvError::new("ShuttingDown", "正在退出")
        } else if e.starts_with("WorkspaceBusy") {
            TestEnvError::new("WorkspaceBusy", "目标目录被占用")
        } else if e == "IncompleteFile" {
            TestEnvError::new("IncompleteFile", "写入失败，请检查并清理不完整文件")
        } else {
            TestEnvError::new("ExportFailed", "请检查目录权限并选择不存在的新文件")
        }
    })
}
