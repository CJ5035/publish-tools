mod config_profile;
mod connector;
mod credentials;
mod helper;
pub(crate) mod mcp_handler;
mod scan;
mod store;

use serde::Serialize;
use std::sync::Mutex;
use tauri::AppHandle;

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

const MCP_TOKEN_TARGET: &str = "SmomPublish/testenv/mcp-token";

fn token_unavailable() -> TestEnvError {
    TestEnvError::new("CredentialUnavailable", "无法读取本机测试 MCP 令牌")
}

pub(crate) fn read_mcp_token() -> Result<String, TestEnvError> {
    credentials::read(MCP_TOKEN_TARGET)?
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .filter(|token| token.len() == 64 && token.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .ok_or_else(token_unavailable)
}

pub(crate) fn ensure_mcp_token(allow_create: bool) -> Result<(), TestEnvError> {
    match credentials::read(MCP_TOKEN_TARGET)? {
        Some(bytes) if bytes.len() == 64 && bytes.iter().all(u8::is_ascii_hexdigit) => Ok(()),
        Some(_) => Err(token_unavailable()),
        None if !allow_create => Err(token_unavailable()),
        None => {
            let token = format!(
                "{}{}",
                uuid::Uuid::new_v4().simple(),
                uuid::Uuid::new_v4().simple()
            );
            credentials::write(MCP_TOKEN_TARGET, token.as_bytes())
        }
    }
}

pub struct TestEnvironmentManager {
    initialization: Result<(), TestEnvError>,
    config_write: Mutex<()>,
}

impl TestEnvironmentManager {
    pub fn new(app: &AppHandle) -> Self {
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
