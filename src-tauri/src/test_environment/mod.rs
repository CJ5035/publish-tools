mod browser;
mod config_profile;
mod connector;
mod credentials;
mod csharp;
mod helper;
pub(crate) mod mcp_handler;
mod mutation;
mod pda;
mod preflight;
mod run;
mod scan;
pub(crate) mod store;

use serde::Serialize;
use std::collections::HashMap;
use std::sync::Mutex;
use tauri::{AppHandle, Manager};
use tokio_util::sync::CancellationToken;

pub use config_profile::{ProfileDetail, ProfileFilter, ProfileItem};

#[derive(Clone, Debug, Serialize)]
pub struct TestEnvError {
    pub code: String,
    pub message: String,
}

impl TestEnvError {
    pub(crate) fn new(code: &str, message: &str) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }

    fn unavailable() -> Self {
        Self::new("ModuleUnavailable", "测试环境配置库不可用")
    }

    fn invalid_profile() -> Self {
        Self::new("InvalidProfile", "测试配置不存在或已归档")
    }
}

fn token_unavailable() -> TestEnvError {
    TestEnvError::new("CredentialUnavailable", "无法读取本机测试 MCP 令牌")
}

pub(crate) fn read_mcp_token() -> Result<String, TestEnvError> {
    credentials::read(&credentials::target("mcp-token"))?
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .filter(|token| token.len() == 64 && token.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .ok_or_else(token_unavailable)
}

pub(crate) fn ensure_mcp_token(allow_create: bool) -> Result<(), TestEnvError> {
    let target = credentials::target("mcp-token");
    match credentials::read(&target)? {
        Some(bytes) if bytes.len() == 64 && bytes.iter().all(u8::is_ascii_hexdigit) => Ok(()),
        Some(_) => Err(token_unavailable()),
        None if !allow_create => Err(token_unavailable()),
        None => {
            let token = format!(
                "{}{}",
                uuid::Uuid::new_v4().simple(),
                uuid::Uuid::new_v4().simple()
            );
            credentials::write(&target, token.as_bytes())
        }
    }
}

pub struct TestEnvironmentManager {
    initialization: Result<(), TestEnvError>,
    config_write: Mutex<()>,
    workers: Mutex<HashMap<String, CancellationToken>>,
    held_files: csharp::HeldFiles,
    jobs: pda::Jobs,
}

impl TestEnvironmentManager {
    fn check_environment(
        &self,
        app: &AppHandle,
        request: preflight::CheckRequest,
    ) -> Result<preflight::CheckSummary, TestEnvError> {
        let db = self.open(app)?;
        let mut request = request;
        request.profile_id = config_profile::identifier(&request.profile_id)?;
        match config_profile::check_snapshot(&db, &request)? {
            config_profile::CheckedSnapshot::Failed(summary) => Ok(summary),
            config_profile::CheckedSnapshot::Ready(snapshot) => {
                preflight::inspect(app, &db, &request.profile_id, &snapshot, None)
                    .map(|(summary, _)| summary)
            }
        }
    }
    pub fn new(app: &AppHandle) -> Self {
        credentials::initialize_namespace(&app.config().identifier);
        let initialization = crate::mcp::db::open_db(app)
            .map_err(|_| TestEnvError::unavailable())
            .and_then(|mut db| {
                store::migrate(&mut db)?;
                config_profile::collect_unused_credentials(&db);
                Ok(())
            });
        Self {
            initialization,
            config_write: Mutex::new(()),
            workers: Mutex::new(HashMap::new()),
            jobs: Default::default(),
            held_files: Mutex::new(HashMap::new()),
        }
    }

    pub fn check_available(&self) -> Result<(), TestEnvError> {
        self.initialization.clone()
    }

    pub fn list_profiles(
        &self,
        app: &AppHandle,
        filter: ProfileFilter,
    ) -> Result<Vec<ProfileItem>, TestEnvError> {
        config_profile::list(&self.open(app)?, filter)
    }

    pub fn get_profile(&self, app: &AppHandle, id: &str) -> Result<ProfileDetail, TestEnvError> {
        let mut profile = config_profile::get(&self.open(app)?, id)?;
        profile.reflect_credential_availability(&credentials::active_business_targets());
        Ok(profile)
    }

    fn start(
        &self,
        app: &AppHandle,
        request: run::StartRequest,
    ) -> Result<run::RunSummary, TestEnvError> {
        let (accepted, newly_accepted) = {
            let _guard = self
                .config_write
                .lock()
                .map_err(|_| TestEnvError::unavailable())?;
            run::accept(&mut self.open(app)?, request)?
        };
        if newly_accepted {
            let id = accepted.run_id.clone();
            let token = CancellationToken::new();
            self.workers
                .lock()
                .map_err(|_| TestEnvError::unavailable())?
                .insert(id.clone(), token.clone());
            let app = app.clone();
            tauri::async_runtime::spawn_blocking(move || {
                let manager = app.state::<Self>();
                if let Err(error) = manager.execute(&app, &id, token) {
                    eprintln!("测试运行 {} 清理未完成，错误码 {}", id, error.code);
                }
                if let Ok(mut workers) = manager.workers.lock() {
                    workers.remove(&id);
                };
            });
        }
        Ok(accepted)
    }

    fn stop(&self, app: &AppHandle, id: &str) -> Result<run::RunSummary, TestEnvError> {
        let stopped = run::stop(&mut self.open(app)?, id)?;
        if let Some(token) = self
            .workers
            .lock()
            .map_err(|_| TestEnvError::unavailable())?
            .get(&stopped.run_id)
        {
            token.cancel();
        }
        Ok(stopped)
    }

    fn execute(
        &self,
        app: &AppHandle,
        id: &str,
        token: CancellationToken,
    ) -> Result<(), TestEnvError> {
        let mut db = self.open(app)?;
        let workspace = app.state::<crate::workspace::WorkspaceManager>();
        let mut driver = csharp::CsharpDriver::new(
            app,
            &workspace.instance,
            &token,
            &self.held_files,
            &self.jobs,
        );
        if run::execute(&mut db, &workspace.instance, id, &token, Some(&mut driver))? {
            self.complete_cleanup(app, &mut db, id, None)?;
        }
        Ok(())
    }

    // Runs before MCP and the publishing queue are started. An unreachable file keeps its hold.
    pub fn recover_startup(&self, app: &AppHandle) -> Result<(), TestEnvError> {
        let mut db = self.open(app)?;
        for id in run::unfinished(&db)? {
            let result = run::claim_cleanup(&mut db, &id, None, true)
                .and_then(|_| self.complete_cleanup(app, &mut db, &id, None));
            if let Err(error) = result {
                eprintln!("测试运行 {} 恢复未完成，错误码 {}", id, error.code);
            }
        }
        Ok(())
    }

    fn complete_cleanup(
        &self,
        app: &AppHandle,
        db: &mut rusqlite::Connection,
        id: &str,
        confirmation: Option<&csharp::RecoveryRequest>,
    ) -> Result<(), TestEnvError> {
        let confirmation = if csharp::client_confirmation(db, id, confirmation)? {
            None
        } else {
            confirmation
        };
        let browser_result = browser::stop(db, id);
        let pda_result = pda::stop(db, id, &self.jobs);
        let host_result = csharp::stop_resources(app, db, id, confirmation);
        let stale = host_result
            .as_ref()
            .err()
            .filter(|e| e.code == "RecoveryEvidenceChanged")
            .cloned();
        for e in [browser_result, pda_result, host_result]
            .into_iter()
            .filter_map(Result::err)
        {
            run::append(db, id, "Cleanup", &e.code, "资源退出状态待核实")?;
        }
        if let Some(e) = stale {
            return Err(e);
        }
        if run::pending_resources(db, id)? {
            return self.settle_cleanup(app, db, id);
        }
        self.held_files
            .lock()
            .map_err(|_| TestEnvError::unavailable())?
            .remove(id);
        let restored = mutation::restore_run(db, id);
        self.settle_cleanup(app, db, id)?;
        match restored {
            Err(error) if error.code != "RestoreConflict" => Err(error),
            _ => Ok(()),
        }
    }

    fn settle_cleanup(
        &self,
        app: &AppHandle,
        db: &mut rusqlite::Connection,
        id: &str,
    ) -> Result<(), TestEnvError> {
        run::finish_cleanup(db, id)?;
        if let Err(error) = csharp::retire_probes(app, db, id) {
            run::append(db, id, "Cleanup", &error.code, "启动验证文件有待清理")?;
        }
        let _guard = self
            .config_write
            .lock()
            .map_err(|_| TestEnvError::unavailable())?;
        config_profile::collect_unused_credentials(db);
        Ok(())
    }

    fn with_recovery<T>(
        &self,
        id: &str,
        action: impl FnOnce() -> Result<T, TestEnvError>,
    ) -> Result<T, TestEnvError> {
        {
            let mut workers = self
                .workers
                .lock()
                .map_err(|_| TestEnvError::unavailable())?;
            if workers.contains_key(id) {
                return Err(TestEnvError::new(
                    "RunBusy",
                    "本轮正在处理工作区，请稍后刷新",
                ));
            }
            workers.insert(id.to_owned(), CancellationToken::new());
        }
        let result = action();
        self.workers
            .lock()
            .map_err(|_| TestEnvError::unavailable())?
            .remove(id);
        result
    }

    fn open(&self, app: &AppHandle) -> Result<rusqlite::Connection, TestEnvError> {
        self.check_available()?;
        crate::mcp::db::open_db(app).map_err(|_| TestEnvError::unavailable())
    }

    fn write<T>(
        &self,
        app: &AppHandle,
        save: impl FnOnce(&mut rusqlite::Connection, &mut Vec<String>) -> Result<T, TestEnvError>,
    ) -> Result<T, TestEnvError> {
        let _guard = self
            .config_write
            .lock()
            .map_err(|_| TestEnvError::unavailable())?;
        let mut db = self.open(app)?;
        let mut created = Vec::new();
        let result = save(&mut db, &mut created);
        if result.is_ok() {
            config_profile::collect_unused_credentials(&db);
        } else {
            for target in created {
                let _ = credentials::delete(&target);
            }
        }
        result
    }
}

pub mod commands;
