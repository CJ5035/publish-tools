use super::config_profile::{conflict, identifier, invalid_input, public_endpoint};
use super::{credentials, TestEnvError};
use axum::http::{HeaderName, HeaderValue};
use hmac::{Hmac, Mac};
use rusqlite::{params, Connection, OptionalExtension, Row, TransactionBehavior};
use serde::{Deserialize, Deserializer, Serialize};
use sha2::Sha256;
use std::{collections::BTreeMap, fs::File, io::Read, sync::OnceLock};
use subtle::ConstantTimeEq;
use uuid::Uuid;

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
enum ConnectorKind {
    DatabaseMcp,
    TfsMcp,
}

impl ConnectorKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::DatabaseMcp => "database-mcp",
            Self::TfsMcp => "tfs-mcp",
        }
    }
}

#[derive(Deserialize, Serialize)]
struct Authentication {
    headers: BTreeMap<String, String>,
}

#[derive(Default)]
enum AuthChange {
    #[default]
    Unchanged,
    Clear,
    Replace(Authentication),
}

fn auth_change<'de, D: Deserializer<'de>>(deserializer: D) -> Result<AuthChange, D::Error> {
    Ok(match Option::<Authentication>::deserialize(deserializer)? {
        Some(auth) if !auth.headers.is_empty() => AuthChange::Replace(auth),
        _ => AuthChange::Clear,
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SaveConnector {
    id: Option<String>,
    expected_version: Option<i64>,
    kind: ConnectorKind,
    transport: String,
    endpoint: String,
    #[serde(default, deserialize_with = "auth_change")]
    auth: AuthChange,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectorItem {
    id: String,
    version: i64,
    kind: String,
    transport: String,
    endpoint: String,
    has_credential: bool,
}

fn connector_row(row: &Row<'_>) -> rusqlite::Result<(ConnectorItem, Option<String>)> {
    let credential: Option<String> = row.get(5)?;
    Ok((
        ConnectorItem {
            id: row.get(0)?,
            version: row.get(1)?,
            kind: row.get(2)?,
            transport: row.get(3)?,
            endpoint: row.get(4)?,
            has_credential: credential.is_some(),
        },
        credential,
    ))
}

pub(super) fn list(db: &Connection) -> Result<Vec<ConnectorItem>, TestEnvError> {
    let mut query = db.prepare("SELECT id,version,kind,transport,endpoint,credential_ref FROM t_test_env_connector ORDER BY kind,endpoint,id")?;
    let rows = query.query_map([], connector_row)?;
    let targets = credentials::active_business_targets();
    rows.map(|row| {
        let (mut item, target) = row?;
        item.has_credential = target.is_some_and(|target| targets.contains(&target));
        Ok(item)
    })
    .collect()
}

pub(super) fn get(
    db: &Connection,
    id: &str,
) -> Result<(ConnectorItem, Option<String>), TestEnvError> {
    db.query_row("SELECT id,version,kind,transport,endpoint,credential_ref FROM t_test_env_connector WHERE id=?1",
        [id], connector_row).optional()?.ok_or_else(conflict)
}

pub(super) fn save(
    db: &mut Connection,
    created: &mut Vec<String>,
    request: SaveConnector,
) -> Result<ConnectorItem, TestEnvError> {
    let endpoint = public_endpoint(&request.endpoint)?;
    if request.transport != "http" {
        return Err(unsupported_transport());
    }
    let kind = request.kind.as_str();
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let (id, previous) = match request.id.as_deref() {
        Some(id) => {
            let id = identifier(id)?;
            let previous = get(&tx, &id)?;
            if request.expected_version != Some(previous.0.version) {
                return Err(conflict());
            }
            if previous.0.kind != kind {
                return Err(TestEnvError::new(
                    "InvalidConnector",
                    "已保存连接器的类型不可更改，可新建所需类型的连接器",
                ));
            }
            (id, Some(previous))
        }
        None if request.expected_version.is_none() => (Uuid::new_v4().to_string(), None),
        None => return Err(invalid_input()),
    };
    let credential = match request.auth {
        AuthChange::Unchanged => previous
            .as_ref()
            .filter(|(item, _)| {
                item.kind == kind && item.transport == "http" && item.endpoint == endpoint
            })
            .and_then(|(_, credential)| credential.clone()),
        AuthChange::Clear => None,
        AuthChange::Replace(auth) => {
            if !valid_authentication(&auth) {
                return Err(invalid_authentication());
            }
            let blob = serde_json::to_vec(&auth).map_err(|_| invalid_authentication())?;
            let target = credentials::target(&format!("connectors/{id}/{}", Uuid::new_v4()));
            credentials::write(&target, &blob)?;
            created.push(target.clone());
            Some(target)
        }
    };
    if let Some((previous, _)) = previous {
        let changed = tx.execute(
            "UPDATE t_test_env_connector SET kind=?1,transport='http',endpoint=?2,credential_ref=?3,version=version+1
             WHERE id=?4 AND version=?5",
            params![kind, endpoint, credential, id, previous.version],
        )?;
        if changed == 0 {
            return Err(conflict());
        }
    } else {
        tx.execute("INSERT INTO t_test_env_connector(id,kind,version,transport,endpoint,credential_ref) VALUES(?1,?2,1,'http',?3,?4)",
            params![id, kind, endpoint, credential])?;
    }
    let (mut saved, target) = get(&tx, &id)?;
    tx.commit()?;
    saved.has_credential =
        target.is_some_and(|target| credentials::active_business_targets().contains(&target));
    Ok(saved)
}

fn valid_authentication(auth: &Authentication) -> bool {
    let mut names = std::collections::HashSet::new();
    auth.headers.iter().all(|(key, value)| {
        HeaderName::from_bytes(key.as_bytes()).is_ok_and(|name| names.insert(name))
            && !value.trim().is_empty()
            && HeaderValue::from_str(value).is_ok()
            && !has_placeholder(value)
    })
}

fn has_placeholder(value: &str) -> bool {
    value.contains(['$', '{', '}'])
        || value
            .split('%')
            .skip(1)
            .zip(value.split('%').skip(2))
            .any(|(name, _)| {
                !name.is_empty()
                    && name
                        .chars()
                        .all(|character| character.is_ascii_alphanumeric() || character == '_')
            })
}

fn invalid_authentication() -> TestEnvError {
    TestEnvError::new("InvalidCredential", "鉴权头格式无效或包含变量，请手动录入")
}

fn unsupported_transport() -> TestEnvError {
    TestEnvError::new("UnsupportedTransport", "当前仅支持 HTTP 连接器")
}

fn invalid_import() -> TestEnvError {
    TestEnvError::new(
        "InvalidImport",
        "无法读取 MCP 服务配置，请选择有效的本机 JSON 配置文件",
    )
}

#[derive(Deserialize)]
pub(super) struct PreviewRequest {
    path: String,
}

#[derive(Deserialize)]
pub(super) struct ImportRequest {
    path: String,
    name: String,
    kind: ConnectorKind,
    #[serde(rename = "previewToken")]
    preview_token: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectorCandidate {
    name: String,
    endpoint: Option<String>,
    needs_auth: bool,
    preview_token: String,
}

#[derive(Deserialize)]
struct LocalConfig {
    #[serde(rename = "mcpServers", alias = "servers")]
    servers: BTreeMap<String, serde_json::Value>,
}

#[derive(Deserialize)]
struct LocalService {
    #[serde(rename = "type", alias = "transport")]
    transport: Option<String>,
    url: String,
    #[serde(default)]
    headers: serde_json::Value,
}

fn preview_token(bytes: &[u8]) -> String {
    static KEY: OnceLock<[u8; 32]> = OnceLock::new();
    let key = KEY.get_or_init(|| {
        let mut key = [0; 32];
        key[..16].copy_from_slice(Uuid::new_v4().as_bytes());
        key[16..].copy_from_slice(Uuid::new_v4().as_bytes());
        key
    });
    let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("HMAC accepts a 32-byte key");
    mac.update(bytes);
    format!("{:x}", mac.finalize().into_bytes())
}

fn read_config(path: &str) -> Result<(LocalConfig, String), TestEnvError> {
    const LIMIT: u64 = 1024 * 1024;
    let file = File::open(path).map_err(|_| invalid_import())?;
    if !file.metadata().map_err(|_| invalid_import())?.is_file() {
        return Err(invalid_import());
    }
    let mut bytes = Vec::new();
    file.take(LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| invalid_import())?;
    if bytes.len() as u64 > LIMIT {
        return Err(invalid_import());
    }
    let bytes = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&bytes);
    let config = serde_json::from_slice(bytes).map_err(|_| invalid_import())?;
    Ok((config, preview_token(bytes)))
}

impl LocalService {
    fn endpoint(&self) -> Result<String, TestEnvError> {
        if !matches!(
            self.transport.as_deref(),
            None | Some("http" | "streamable-http" | "streamableHttp")
        ) {
            return Err(unsupported_transport());
        }
        public_endpoint(&self.url)
    }

    fn authentication(self) -> Result<AuthChange, TestEnvError> {
        if self.headers.is_null() {
            return Ok(AuthChange::Clear);
        }
        let headers = serde_json::from_value(self.headers).map_err(|_| invalid_authentication())?;
        let auth = Authentication { headers };
        if !valid_authentication(&auth) {
            return Err(invalid_authentication());
        }
        Ok(if auth.headers.is_empty() {
            AuthChange::Clear
        } else {
            AuthChange::Replace(auth)
        })
    }
}

pub(super) fn preview(request: PreviewRequest) -> Result<Vec<ConnectorCandidate>, TestEnvError> {
    let (config, preview_token) = read_config(&request.path)?;
    Ok(config
        .servers
        .into_iter()
        .map(|(name, value)| {
            let service = serde_json::from_value::<LocalService>(value).ok();
            let endpoint = service.as_ref().and_then(|service| service.endpoint().ok());
            let needs_auth = service.is_some_and(|service| service.authentication().is_err());
            ConnectorCandidate {
                name,
                endpoint,
                needs_auth,
                preview_token: preview_token.clone(),
            }
        })
        .collect())
}

pub(super) fn import(request: ImportRequest) -> Result<SaveConnector, TestEnvError> {
    let (mut config, current_token) = read_config(&request.path)?;
    if !bool::from(
        request
            .preview_token
            .as_bytes()
            .ct_eq(current_token.as_bytes()),
    ) {
        return Err(TestEnvError::new(
            "ImportChanged",
            "服务配置文件已修改，请重新选择并预览",
        ));
    }
    let service = config
        .servers
        .remove(&request.name)
        .ok_or_else(invalid_import)?;
    let service: LocalService =
        serde_json::from_value(service).map_err(|_| unsupported_transport())?;
    let endpoint = service.endpoint()?;
    let auth = service.authentication()?;
    Ok(SaveConnector {
        id: None,
        expected_version: None,
        kind: request.kind,
        transport: "http".into(),
        endpoint,
        auth,
    })
}
