use super::config_profile::{conflict, identifier, invalid_input, public_endpoint};
use super::{credentials, TestEnvError};
use axum::http::{HeaderName, HeaderValue};
use hmac::{Hmac, Mac};
use rmcp::{
    model::{
        CallToolRequestParams, CallToolResult, ClientJsonRpcMessage, JsonObject,
        ServerJsonRpcMessage, Tool,
    },
    service::{RoleClient, RunningService},
    transport::{
        streamable_http_client::StreamableHttpClientTransportConfig, StreamableHttpClientTransport,
        Transport,
    },
    ServiceExt,
};
use rusqlite::{params, Connection, OptionalExtension, Row, TransactionBehavior};
use serde::{Deserialize, Deserializer, Serialize};
use sha2::Sha256;
use std::{
    collections::BTreeMap,
    fs::File,
    io::Read,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, OnceLock,
    },
    time::Duration,
};
use subtle::ConstantTimeEq;
use uuid::Uuid;

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
enum ConnectorKind {
    DatabaseMcp,
}

impl ConnectorKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::DatabaseMcp => "database-mcp",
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

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectorItem {
    pub(super) id: String,
    pub(super) version: i64,
    kind: String,
    transport: String,
    endpoint: String,
    has_credential: bool,
}

const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
#[cfg(test)]
static TEST_REQUEST_TIMEOUT_MS: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(0);
#[cfg(test)]
static TEST_TIMEOUT_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
pub(super) struct TimeoutGuard {
    _lock: std::sync::MutexGuard<'static, ()>,
}

#[cfg(test)]
impl TimeoutGuard {
    pub(super) fn set_ms(ms: u64) -> Self {
        let lock = TEST_TIMEOUT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        TEST_REQUEST_TIMEOUT_MS.store(ms, Ordering::Release);
        Self { _lock: lock }
    }
}

#[cfg(test)]
impl Drop for TimeoutGuard {
    fn drop(&mut self) {
        TEST_REQUEST_TIMEOUT_MS.store(0, Ordering::Release);
    }
}

fn request_timeout() -> Duration {
    #[cfg(test)]
    {
        let ms = TEST_REQUEST_TIMEOUT_MS.load(Ordering::Acquire);
        if ms > 0 {
            return Duration::from_millis(ms);
        }
    }
    REQUEST_TIMEOUT
}
const IDENTITY_SQL: &str = "SELECT SERVERPROPERTY('ServerName') AS instance_name, DB_NAME() AS database_name,
 CONNECTIONPROPERTY('local_net_address') AS local_net_address, CONNECTIONPROPERTY('local_tcp_port') AS local_tcp_port";
// OBJECT_ID 对不可见对象也会返回 NULL。只有 dbo 能据此确认对象不存在。
const SQL_SERVER_PRESENCE: &str = r#", CASE
 WHEN OBJECT_ID(N'SYS_APP_LNS') IS NOT NULL OR OBJECT_ID(N'dbo.SYS_APP_LNS') IS NOT NULL THEN 'PRESENT'
 WHEN USER_ID() = 1 THEN 'ABSENT'
 ELSE 'UNKNOWN' END AS license_state"#;
const COUNT_SUFFIX: &str =
    ", COUNT(*) AS unlicensed_count FROM SYS_APP_LNS WHERE ID LIKE 'Unlicensed%'";
const ORACLE_IDENTITY: &str = r#"SELECT SYS_CONTEXT('USERENV','SERVER_HOST') || '/' || SYS_CONTEXT('USERENV','INSTANCE_NAME') || '/' || SYS_CONTEXT('USERENV','DB_UNIQUE_NAME') || '/' || SYS_CONTEXT('USERENV','SERVICE_NAME') AS "instance_name",
 SYS_CONTEXT('USERENV','CURRENT_SCHEMA') AS "database_name", NULL AS "local_net_address", NULL AS "local_tcp_port""#;
const ORACLE_PRESENCE: &str = r#", CASE
 WHEN SYS_CONTEXT('USERENV','SESSION_USER') = SYS_CONTEXT('USERENV','CURRENT_SCHEMA')
 THEN CASE WHEN EXISTS (SELECT 1 FROM SYS.USER_OBJECTS WHERE OBJECT_NAME = 'SYS_APP_LNS')
             OR EXISTS (SELECT 1 FROM SYS.ALL_SYNONYMS
                        WHERE OWNER = 'PUBLIC' AND SYNONYM_NAME = 'SYS_APP_LNS')
           THEN 'PRESENT' ELSE 'ABSENT' END
 ELSE 'UNKNOWN' END AS "license_state" FROM DUAL"#;

fn probe_sql(database_type: &str, count: bool) -> Result<String, TestEnvError> {
    if database_type.eq_ignore_ascii_case("Oracle") {
        let sample = if count {
            r#", (SELECT COUNT(*) FROM SYS_APP_LNS WHERE ID LIKE 'Unlicensed%') AS "unlicensed_count""#
        } else {
            ""
        };
        return Ok(format!("{ORACLE_IDENTITY}{sample} FROM DUAL"));
    }
    if !database_type
        .replace(' ', "")
        .eq_ignore_ascii_case("SqlServer")
    {
        return Err(super::run::error("UnsupportedDatabaseType"));
    }
    Ok(format!(
        "{IDENTITY_SQL}{}",
        if count { COUNT_SUFFIX } else { "" }
    ))
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DatabaseProject {
    pub name: String,
    pub environment: String,
    pub database_type: String,
}

pub(super) async fn list_projects(
    snapshot: &super::run::SnapshotConnector,
) -> Result<Vec<DatabaseProject>, TestEnvError> {
    if snapshot.item.kind != "database-mcp" {
        return Err(invalid_input());
    }
    Session::open(snapshot).await?.projects().await
}

pub(super) type SharedSession = std::sync::Arc<tokio::sync::Mutex<Option<Session>>>;
pub(super) async fn session_catalog<'a>(
    cache: &'a mut std::collections::BTreeMap<String, (SharedSession, Vec<DatabaseProject>)>,
    snapshot: &super::run::SnapshotConnector,
) -> Result<(SharedSession, &'a [DatabaseProject]), TestEnvError> {
    use std::collections::btree_map::Entry;
    let value = match cache.entry(snapshot.item.id.clone()) {
        Entry::Occupied(e) => e.into_mut(),
        Entry::Vacant(e) => {
            let session = Session::open(snapshot).await?;
            let rows = session.projects().await?;
            e.insert((std::sync::Arc::new(tokio::sync::Mutex::new(Some(session))), rows))
        }
    };
    Ok((value.0.clone(), value.1.as_slice()))
}

const IDENTITY_COLUMNS: &[&str] = &[
    "instance_name",
    "database_name",
    "local_net_address",
    "local_tcp_port",
];

struct RateAware<T>(T, Arc<AtomicBool>);
impl<T: Transport<RoleClient>> Transport<RoleClient> for RateAware<T> {
    type Error = T::Error;
    fn send(
        &mut self,
        m: ClientJsonRpcMessage,
    ) -> impl std::future::Future<Output = Result<(), Self::Error>> + Send + 'static {
        self.0.send(m)
    }
    async fn receive(&mut self) -> Option<ServerJsonRpcMessage> {
        let m = self.0.receive().await?;
        if matches!(&m, ServerJsonRpcMessage::Error(e) if e.error.code.0 == 429) {
            self.1.store(true, Ordering::Release);
            return None;
        }
        Some(m)
    }
    async fn close(&mut self) -> Result<(), Self::Error> {
        self.0.close().await
    }
}

pub(super) struct Session {
    client: RunningService<RoleClient, ()>,
    tools: Vec<Tool>,
    limited: Arc<AtomicBool>,
}

impl Session {
    pub async fn open(snapshot: &super::run::SnapshotConnector) -> Result<Self, TestEnvError> {
        if snapshot.item.transport != "http" {
            return Err(unavailable());
        }
        let endpoint = public_endpoint(&snapshot.item.endpoint).map_err(|_| unavailable())?;
        let mut config = StreamableHttpClientTransportConfig::with_uri(endpoint);
        if let Some(target) = &snapshot.credential_ref {
            let raw = credentials::read(target)
                .map_err(|_| unavailable())?
                .ok_or_else(unavailable)?;
            let auth: Authentication = serde_json::from_slice(&raw).map_err(|_| unavailable())?;
            if !valid_authentication(&auth) {
                return Err(unavailable());
            }
            for (name, value) in auth.headers {
                let name = HeaderName::from_bytes(name.as_bytes()).map_err(|_| unavailable())?;
                if matches!(
                    name.as_str(),
                    "host"
                        | "content-length"
                        | "connection"
                        | "transfer-encoding"
                        | "proxy-authorization"
                        | "mcp-session-id"
                        | "mcp-protocol-version"
                ) {
                    return Err(unavailable());
                }
                let mut value = HeaderValue::from_str(&value).map_err(|_| unavailable())?;
                value.set_sensitive(true);
                config.custom_headers.insert(name, value);
            }
        }
        let limited = Arc::new(AtomicBool::new(false));
        let result = tokio::time::timeout(request_timeout(), async {
            let transport = StreamableHttpClientTransport::from_config(config);
            let client = ()
                .serve(RateAware(transport, limited.clone()))
                .await
                .map_err(|_| unavailable())?;
            let tools = client.list_all_tools().await.map_err(|_| unavailable())?;
            Ok(Self {
                client,
                tools,
                limited: limited.clone(),
            })
        })
        .await;
        if limited.load(Ordering::Acquire) {
            return Err(safe_database_error(429, ""));
        }
        match result {
            Ok(inner) => inner,
            Err(_) => Err(super::run::error("ConnectorTimeout")),
        }
    }

    pub fn tool(&self, name: &str) -> Result<&Tool, TestEnvError> {
        self.tools
            .iter()
            .find(|tool| tool.name == name)
            .ok_or_else(unavailable)
    }

    async fn call_result(
        &self,
        name: &'static str,
        arguments: JsonObject,
    ) -> Result<Option<CallToolResult>, TestEnvError> {
        let tool = self.tool(name)?;
        validate_arguments(&tool.input_schema, &arguments)?;
        let request = CallToolRequestParams::new(name).with_arguments(arguments);
        let timed = tokio::time::timeout(request_timeout(), self.client.call_tool(request)).await;
        if self.limited.load(Ordering::Acquire) {
            return Err(safe_database_error(429, ""));
        }
        let reply = match timed {
            Ok(Err(rmcp::service::ServiceError::McpError(e)))
                if name == "query_sql" || e.code.0 == 429 =>
            {
                return Err(safe_database_error(e.code.0, e.message.as_ref()))
            }
            Ok(Err(
                rmcp::service::ServiceError::TransportClosed
                | rmcp::service::ServiceError::TransportSend(_),
            )) => return Ok(None),
            Ok(reply) => reply.map_err(|_| unavailable())?,
            Err(_) => return Err(super::run::error("ConnectorTimeout")),
        };
        if reply.is_error == Some(true) {
            if let ("query_sql", [block]) = (name, reply.content.as_slice()) {
                if let Some(t) = block.as_text() {
                    return Err(safe_database_error(0, &t.text));
                }
            }
            return Err(unavailable());
        }
        Ok(Some(reply))
    }

    fn payload(reply: CallToolResult) -> Result<serde_json::Value, TestEnvError> {
        if let Some(value) = reply.structured_content {
            return Ok(value);
        }
        let protocol = || super::run::error("ConnectorProtocolError");
        let [block] = reply.content.as_slice() else {
            return Err(protocol());
        };
        let text = block.as_text().ok_or_else(protocol)?;
        serde_json::from_str(&text.text).map_err(|_| protocol())
    }

    pub(super) async fn projects(&self) -> Result<Vec<DatabaseProject>, TestEnvError> {
        if self.tool("list_projects").is_err() {
            return Err(TestEnvError::new(
                "CatalogUnavailable",
                "请升级数据库 MCP 服务以读取测试项目列表",
            ));
        }
        let reply = self
            .call_result("list_projects", JsonObject::new())
            .await?
            .ok_or_else(unavailable)?;
        let mut payload = Self::payload(reply)?;
        let mut rows: Vec<DatabaseProject> = serde_json::from_value(payload["projects"].take())
            .map_err(|_| super::run::error("ConnectorProtocolError"))?;
        rows.retain(|p| p.environment == "测试");
        let mut names = std::collections::HashSet::new();
        for row in &mut rows {
            row.name = row.name.trim().to_owned();
            if row.name.is_empty()
                || row.name.chars().any(char::is_control)
                || !names.insert(row.name.to_lowercase())
            {
                return Err(TestEnvError::new(
                    "AmbiguousProject",
                    "数据库 MCP 返回空白或重名测试项目，请先核对项目名称",
                ));
            }
        }
        Ok(rows)
    }

    async fn query_payload(
        &self,
        project: &str,
        environment: &str,
        database_type: &str,
        sql: String,
    ) -> Result<Option<serde_json::Value>, TestEnvError> {
        let tool = self.tool("query_sql")?;
        let fields = tool
            .input_schema
            .get("properties")
            .and_then(serde_json::Value::as_object)
            .ok_or_else(unavailable)?;
        let mut args = JsonObject::from_iter([
            ("project".into(), project.into()),
            ("environment".into(), environment.into()),
            ("sql".into(), sql.into()),
        ]);
        for field in ["database_type", "databaseType"] {
            if fields.contains_key(field) {
                args.insert(field.into(), database_type.into());
            }
        }
        self.call_result("query_sql", args)
            .await?
            .map(Self::payload)
            .transpose()
    }

    async fn query_once(
        &self,
        project: &str,
        environment: &str,
        database_type: &str,
        count: bool,
    ) -> Result<Option<DatabaseReading>, TestEnvError> {
        let sql = probe_sql(database_type, count)?;
        self.query_payload(project, environment, database_type, sql)
            .await?
            .map(|v| DatabaseReading::parse_for(v, count, database_type))
            .transpose()
    }

    // Only the fixed identity/count reads may be replayed. A protocol or business
    // error propagates directly. A missing transport reply gets one fresh session.
    pub async fn query(
        &mut self,
        retry: &mut Option<&super::run::SnapshotConnector>,
        project: &str,
        environment: &str,
        database_type: &str,
        count: bool,
        expected: Option<&DatabaseIdentity>,
    ) -> Result<DatabaseReading, TestEnvError> {
        let first = self
            .query_once(project, environment, database_type, count)
            .await;
        match first {
            Ok(Some(reading)) => return Ok(reading),
            Ok(None) => {}
            Err(e) if e.code == "ConnectorTimeout" && retry.is_some() => {}
            Err(e) => return Err(e),
        }
        let next = Self::open(retry.take().ok_or_else(unavailable)?).await?;
        let identity = next
            .query_once(project, environment, database_type, false)
            .await?
            .ok_or_else(unavailable)?;
        if expected.is_some_and(|old| *old != identity.identity) {
            return Err(super::run::error("DatabaseIdentityUnverified"));
        }
        *self = next;
        if !count {
            return Ok(identity);
        }
        let reading = self
            .query_once(project, environment, database_type, true)
            .await?
            .ok_or_else(unavailable)?;
        if reading.identity != identity.identity {
            return Err(super::run::error("DatabaseIdentityUnverified"));
        }
        Ok(reading)
    }

    pub(super) async fn license_present(
        &mut self,
        retry: &mut Option<&super::run::SnapshotConnector>,
        project: &str,
        expected: &DatabaseIdentity,
    ) -> Result<bool, TestEnvError> {
        let (database_type, sql) = if expected.oracle_source_hash.is_some() {
            ("Oracle", format!("{ORACLE_IDENTITY}{ORACLE_PRESENCE}"))
        } else {
            ("SqlServer", format!("{IDENTITY_SQL}{SQL_SERVER_PRESENCE}"))
        };
        match self
            .query_payload(project, "测试", database_type, sql.clone())
            .await
        {
            Ok(Some(payload)) => return parse_presence(payload, expected),
            Ok(None) => {}
            Err(e) if e.code == "ConnectorTimeout" && retry.is_some() => {}
            Err(e) => return Err(e),
        }
        let next = Self::open(retry.take().ok_or_else(unavailable)?).await?;
        let payload = next
            .query_payload(project, "测试", database_type, sql)
            .await?
            .ok_or_else(unavailable)?;
        let present = parse_presence(payload, expected)?;
        *self = next;
        Ok(present)
    }
}

fn validate_arguments(schema: &JsonObject, args: &JsonObject) -> Result<(), TestEnvError> {
    let properties = schema
        .get("properties")
        .and_then(serde_json::Value::as_object)
        .ok_or_else(unavailable)?;
    if schema.get("required").is_some_and(|required| {
        required.as_array().is_none_or(|names| {
            names
                .iter()
                .any(|name| name.as_str().is_none_or(|name| !args.contains_key(name)))
        })
    }) {
        return Err(unavailable());
    }
    for (name, value) in args {
        let spec = properties.get(name).ok_or_else(unavailable)?;
        let matches_type = |kind: &str| match kind {
            "string" => value.is_string(),
            "integer" => value.is_i64() || value.is_u64(),
            "null" => value.is_null(),
            _ => false,
        };
        let matches = match spec.get("type") {
            Some(serde_json::Value::String(kind)) => matches_type(kind),
            Some(serde_json::Value::Array(kinds)) => {
                kinds.iter().all(serde_json::Value::is_string)
                    && kinds
                        .iter()
                        .filter_map(serde_json::Value::as_str)
                        .any(matches_type)
            }
            _ => false,
        };
        if !matches
            || spec
                .get("enum")
                .is_some_and(|enums| enums.as_array().is_none_or(|v| !v.contains(value)))
        {
            return Err(unavailable());
        }
    }
    Ok(())
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct DatabaseIdentity {
    pub oracle_source_hash: Option<String>,
    pub instance: String,
    pub database: String,
    pub address: Option<std::net::IpAddr>,
    pub port: Option<u16>,
}

pub(super) struct DatabaseReading {
    pub identity: DatabaseIdentity,
    pub count: Option<u64>,
}

impl DatabaseReading {
    #[cfg(test)]
    fn parse(value: serde_json::Value, count: bool) -> Result<Self, TestEnvError> {
        Self::parse_for(value, count, "SqlServer")
    }
    fn parse_for(
        value: serde_json::Value,
        count: bool,
        database_type: &str,
    ) -> Result<Self, TestEnvError> {
        let protocol = || super::run::error("ConnectorProtocolError");
        let oracle = database_type.eq_ignore_ascii_case("Oracle");
        let oracle_source_hash = if oracle {
            Some(
                value["oracleSourceHash"]
                    .as_str()
                    .filter(|v| v.len() == 64 && v.bytes().all(|b| b.is_ascii_hexdigit()))
                    .ok_or_else(protocol)?
                    .to_ascii_uppercase(),
            )
        } else {
            if !value["oracleSourceHash"].is_null() {
                return Err(protocol());
            }
            None
        };
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Reply {
            columns: Vec<String>,
            rows: Vec<Vec<serde_json::Value>>,
            row_count: u64,
            truncated: bool,
        }
        let reply: Reply = serde_json::from_value(value).map_err(|_| protocol())?;
        let mut expected = IDENTITY_COLUMNS.to_vec();
        if count {
            expected.push("unlicensed_count");
        }
        let [row] = reply.rows.as_slice() else {
            return Err(protocol());
        };
        if reply.truncated
            || reply.row_count != 1
            || row.len() != expected.len()
            || reply.columns.iter().map(String::as_str).ne(expected)
        {
            return Err(protocol());
        }
        let text = |col: usize| {
            row[col]
                .as_str()
                .filter(|s| !s.is_empty() && s.len() <= 256 && !s.chars().any(char::is_control))
                .map(str::to_owned)
                .ok_or_else(protocol)
        };
        let instance = text(0)?;
        let database = text(1)?;
        let address = if row[2].is_null() {
            None
        } else {
            Some(text(2)?.parse().map_err(|_| protocol())?)
        };
        let port = if row[3].is_null() {
            None
        } else {
            Some(
                row[3]
                    .as_u64()
                    .and_then(|n| u16::try_from(n).ok())
                    .filter(|port| *port != 0)
                    .ok_or_else(protocol)?,
            )
        };
        let count = if count {
            Some(
                row[4]
                    .as_u64()
                    .or_else(|| {
                        if !oracle {
                            return None;
                        }
                        row[4].as_str()?.parse::<u64>().ok()
                    })
                    .ok_or_else(protocol)?,
            )
        } else {
            None
        };
        Ok(Self {
            identity: DatabaseIdentity {
                oracle_source_hash,
                instance,
                database,
                address,
                port,
            },
            count,
        })
    }
}

fn parse_presence(
    mut v: serde_json::Value,
    expected: &DatabaseIdentity,
) -> Result<bool, TestEnvError> {
    let unknown = || TestEnvError::new("LicenseMetadataUnverified", "无法确认许可对象是否存在");
    let cols = v
        .get_mut("columns")
        .and_then(serde_json::Value::as_array_mut)
        .ok_or_else(unknown)?;
    if cols.len() != 5 || cols[4] != "license_state" {
        return Err(unknown());
    }
    cols.pop();
    let row = v
        .get_mut("rows")
        .and_then(|r| r.get_mut(0))
        .and_then(serde_json::Value::as_array_mut)
        .ok_or_else(unknown)?;
    if row.len() != 5 {
        return Err(unknown());
    }
    let state = row.pop().ok_or_else(unknown)?;
    let database_type = if expected.oracle_source_hash.is_some() {
        "Oracle"
    } else {
        "SqlServer"
    };
    let reading = DatabaseReading::parse_for(v, false, database_type)?;
    if &reading.identity != expected {
        return Err(super::run::error("DatabaseIdentityUnverified"));
    }
    match state.as_str() {
        Some("PRESENT") => Ok(true),
        Some("ABSENT") => Ok(false),
        _ => Err(unknown()),
    }
}

fn unavailable() -> TestEnvError {
    TestEnvError::new("ConnectorUnavailable", "连接器未返回符合协议的只读结果")
}

fn safe_database_error(code: i32, msg: &str) -> TestEnvError {
    static ORA_CODE: OnceLock<regex::Regex> = OnceLock::new();
    if code == 429 {
        return TestEnvError::new("ConnectorRateLimited", "数据库连接器限流，请稍后重试");
    }
    if msg.starts_with("SQL 执行失败") {
        let re = ORA_CODE.get_or_init(|| regex::Regex::new(r"ORA-[0-9]{5}\b").unwrap());
        let detail = re
            .find(msg)
            .map(|m| m.as_str())
            .unwrap_or("未提供安全错误码");
        return TestEnvError::new("DatabaseQueryFailed", &format!("只读查询失败 · {detail}"));
    }
    unavailable()
}

#[cfg(test)]
mod phase3_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn oracle_probe_checks_identity_and_numeric_count() {
        let sql = probe_sql("Oracle", true).unwrap();
        assert!(
            sql.contains("SYS_CONTEXT") && sql.contains("FROM DUAL") && sql.contains("SYS_APP_LNS")
        );
        assert!(!probe_sql("Oracle", false).unwrap().contains("SYS_APP_LNS"));
        assert!(probe_sql("MySql", true).is_err());
        let mut response = json!({"columns":["instance_name","database_name","local_net_address","local_tcp_port","unlicensed_count"],
            "rows":[["db/inst/db1/demo","MES",null,null,"0"]],"rowCount":1,"truncated":false,
            "oracleSourceHash":"21A4103411C650AE19E1E57DBAECA81369A25BC5A0D3EC9F6FDD9D2C5A930CFF"});
        let read = |v: &serde_json::Value| DatabaseReading::parse_for(v.clone(), true, "Oracle");
        assert_eq!(read(&response).unwrap().count, Some(0));
        assert!(DatabaseReading::parse(response.clone(), true).is_err());
        response["rows"][0][4] = json!(2);
        assert_eq!(read(&response).unwrap().count, Some(2));
        response["oracleSourceHash"] = json!(null);
        assert!(read(&response).is_err());
    }

    #[test]
    fn sql_server_license_presence() {
        let id = DatabaseIdentity {
            instance: "server".into(),
            database: "ERP".into(),
            address: Some("127.0.0.1".parse().unwrap()),
            port: Some(1433),
            oracle_source_hash: None,
        };
        let mut v = json!({"columns":["instance_name","database_name","local_net_address",
            "local_tcp_port","license_state"], "rows":[["server","ERP","127.0.0.1",1433,"ABSENT"]],
            "rowCount":1,"truncated":false});
        assert!(!parse_presence(v.clone(), &id).unwrap());
        v["rows"][0][4] = json!("PRESENT");
        assert!(parse_presence(v.clone(), &id).unwrap());
        v["rows"][0][4] = json!("UNKNOWN");
        assert_eq!(
            parse_presence(v.clone(), &id).unwrap_err().code,
            "LicenseMetadataUnverified"
        );
        v["rows"][0][4] = json!("ABSENT");
        v["rows"][0][1] = json!("MAIN");
        assert_eq!(
            parse_presence(v, &id).unwrap_err().code,
            "DatabaseIdentityUnverified"
        );
    }

    #[test]
    fn oracle_license_presence() {
        let mut v = json!({"columns":["instance_name","database_name","local_net_address",
            "local_tcp_port","license_state"], "rows":[["db/i/d/s","JOBS",null,null,"ABSENT"]],
            "rowCount":1,"truncated":false,"oracleSourceHash":"A".repeat(64)});
        let mut id = DatabaseIdentity {
            instance: "db/i/d/s".into(),
            database: "JOBS".into(),
            address: None,
            port: None,
            oracle_source_hash: Some("A".repeat(64)),
        };
        assert!(!parse_presence(v.clone(), &id).unwrap());
        v["rows"][0][4] = json!("PRESENT");
        assert!(parse_presence(v.clone(), &id).unwrap());
        id.database = "OTHER".into();
        assert!(parse_presence(v.clone(), &id).is_err());
        id.database = "JOBS".into();
        for state in [json!("UNKNOWN"), json!(null), json!(0)] {
            v["rows"][0][4] = state;
            assert!(parse_presence(v.clone(), &id).is_err());
        }
        v["rows"][0][4] = json!("ABSENT");
        for field in ["columns", "rows", "oracleSourceHash", "rowCount"] {
            let mut damaged = v.clone();
            damaged.as_object_mut().unwrap().remove(field);
            assert!(parse_presence(damaged, &id).is_err());
        }
        let mut changed = v.clone();
        changed["oracleSourceHash"] = json!("B".repeat(64));
        assert!(parse_presence(changed, &id).is_err());
        v["truncated"] = json!(true);
        assert!(parse_presence(v, &id).is_err());
    }

    #[tokio::test]
    #[ignore = "requires an authorized local test connector; lists metadata only"]
    async fn oracle_catalog_local_readonly() {
        let db = Connection::open_with_flags(
            std::env::var_os("SMOM_CATALOG_FIXTURE").unwrap(),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .unwrap();
        let items = list(&db).unwrap();
        let item = items
            .iter()
            .find(|item| item.endpoint.starts_with("http://127.0.0.1:15035/"))
            .unwrap();
        let (item, credential_ref) = get(&db, &item.id).unwrap();
        let projects = list_projects(&super::super::run::SnapshotConnector {
            item,
            credential_ref,
        })
        .await
        .unwrap();
        assert!(projects.iter().all(|p| p.environment == "测试"));
        println!(
            "Test catalog: {} entries; SQL Server {}, Oracle {}, primary {}, alias {}",
            projects.len(),
            projects
                .iter()
                .filter(|p| p.database_type == "SqlServer")
                .count(),
            projects
                .iter()
                .filter(|p| p.database_type == "Oracle")
                .count(),
            projects.iter().any(|p| p.name == "中恒"),
            projects.iter().any(|p| p.name == "中恒HF")
        );
    }

    #[tokio::test]
    async fn oracle_catalog_reads_only_test_projects() {
        use axum::{http::StatusCode, response::IntoResponse, routing::post, Json, Router};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}/mcp", listener.local_addr().unwrap());
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let capture = seen.clone();
        let router = Router::new().route("/mcp", post(move |Json(body): Json<serde_json::Value>| {
            let capture = capture.clone();
            async move {
                let key = body["params"]["name"].as_str().or(body["method"].as_str()).unwrap();
                capture.lock().unwrap().push(key.to_owned());
                let result = match body["method"].as_str() {
                    Some("initialize")=>json!({"protocolVersion":body["params"]["protocolVersion"],"serverInfo":{"name":"fixture","version":"1"},"capabilities":{"tools":{}}}),
                    Some("tools/list")=>json!({"tools":[{"name":"list_projects","inputSchema":{"type":"object","properties":{},"additionalProperties":false}}]}),
                    Some("tools/call")=>{
                        assert_eq!(body["params"]["name"], "list_projects");
                        let data = json!({"projects":[{"name":"Demo","environment":"测试","databaseType":"Oracle"},{"name":"Prod","environment":"正式","databaseType":"SqlServer"}]});
                        json!({"content":[{"type":"text","text":data.to_string()}],"isError":false})
                    }
                    _=>return StatusCode::ACCEPTED.into_response()
                };
                Json(json!({"jsonrpc":"2.0","id":body["id"],"result":result})).into_response()
            }
        }));
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let snap = super::super::run::SnapshotConnector {
            item: ConnectorItem {
                id: Uuid::new_v4().to_string(),
                version: 1,
                kind: "database-mcp".into(),
                transport: "http".into(),
                endpoint,
                has_credential: false,
            },
            credential_ref: None,
        };
        let rows = list_projects(&snap).await.unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].name, "Demo");
        assert_eq!(rows[0].database_type, "Oracle");
        seen.lock().unwrap().clear();
        let mut cache = std::collections::BTreeMap::new();
        for _ in 0..3 {
            let (_, rows) = session_catalog(&mut cache, &snap).await.unwrap();
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].name, "Demo");
        }
        for key in ["initialize", "tools/list", "list_projects"] {
            assert_eq!(seen.lock().unwrap().iter().filter(|v| v.as_str() == key).count(), 1);
        }
        let mut second = snap.clone();
        second.item.id = Uuid::new_v4().to_string();
        session_catalog(&mut cache, &second).await.unwrap();
        cache.clear();
        session_catalog(&mut cache, &snap).await.unwrap();
        assert_eq!(seen.lock().unwrap().iter().filter(|v| v.as_str() == "initialize").count(), 3);
        server.abort();
    }

    #[tokio::test]
    async fn phase4_connector_http_and_rpc_failures_are_not_readings() {
        use axum::{http::StatusCode, response::IntoResponse, routing::post, Json, Router};
        use std::sync::{
            atomic::{AtomicUsize, Ordering},
            Arc,
        };
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let calls = Arc::new(AtomicUsize::new(0));
        let counter = calls.clone();
        let router = Router::new()
            .route("/denied", post(|| async { StatusCode::UNAUTHORIZED }))
            .route(
                "/mcp/{stage}/{mode}",
                post(
                    move |axum::extract::Path((stage, mode)): axum::extract::Path<(String, String)>,
                          Json(body): Json<serde_json::Value>| {
                        let counter = counter.clone();
                        async move {
                            let id = &body["id"];
                            let limited_method = match stage.as_str() {
                                "init" => "initialize",
                                "list" => "tools/list",
                                "call" => "tools/call",
                                _ => "",
                            };
                            if !limited_method.is_empty()
                                && body["method"].as_str() == Some(limited_method)
                            {
                                let response_id =
                                    if mode == "null" { json!(null) } else { id.clone() };
                                return (
                                    StatusCode::TOO_MANY_REQUESTS,
                                    Json(json!({
                                        "jsonrpc": "2.0",
                                        "id": response_id,
                                        "error": { "code": 429, "message": "limit" }
                                    })),
                                )
                                    .into_response();
                            }
                            let result = match body["method"].as_str() {
                                Some("initialize") => json!({"protocolVersion":body["params"]["protocolVersion"],"serverInfo":{"name":"fixture","version":"1"},"capabilities":{"tools":{}}}),
                                Some("tools/list") => json!({"tools":(["query_sql"].map(|name|json!({"name":name,"inputSchema":{"type":"object","properties":{"project":{"type":"string"},"environment":{"type":"string"},"sql":{"type":"string"}}}})))}),
                                Some("tools/call") => {
                                    if body["params"]["arguments"]["project"] == "ERP" {
                                        let sql = body["params"]["arguments"]["sql"].as_str().unwrap();
                                        assert!(sql.contains("OBJECT_ID") && sql.contains("USER_ID()"));
                                        assert!(!sql.contains("SYS_CONTEXT"));
                                        let data = json!({
                                            "columns":["instance_name","database_name","local_net_address",
                                                "local_tcp_port","license_state"],
                                            "rows":[["server","ERP",null,null,"ABSENT"]],
                                            "rowCount":1,"truncated":false
                                        });
                                        return Json(json!({"jsonrpc":"2.0","id":id,
                                            "result":{"content":[], "structuredContent":data}})).into_response();
                                    }
                                    if body["params"]["arguments"]["sql"] == "fixture-error" {
                                        return Json(json!({
                                            "jsonrpc": "2.0",
                                            "id": id,
                                            "result": {
                                                "isError": true,
                                                "content": [{ "type": "text", "text": "SQL 执行失败：ORA-00942 secret=abc" }]
                                            }
                                        }))
                                        .into_response();
                                    }
                                    let n = counter.fetch_add(1, Ordering::SeqCst);
                                    if n == 0 {
                                        return Json(json!({"jsonrpc":"2.0","id":id,"error":{"code":503,"message":"fixture"}})).into_response();
                                    }
                                    if matches!(n, 1 | 2 | 4 | 7) {
                                        return StatusCode::SERVICE_UNAVAILABLE.into_response();
                                    }
                                    if n >= 5 {
                                        let mut cols = IDENTITY_COLUMNS.to_vec();
                                        let mut row = vec![
                                            json!("testhost"),
                                            json!(if n == 8 { "changed" } else { "fixture" }),
                                            json!("127.0.0.1"),
                                            json!(1433),
                                        ];
                                        if body["params"]["arguments"]["sql"]
                                            .as_str()
                                            .unwrap()
                                            .contains("unlicensed_count")
                                        {
                                            cols.push("unlicensed_count");
                                            row.push(json!(0));
                                        }
                                        return Json(json!({"jsonrpc":"2.0","id":id,"result":{"content":[],"structuredContent":{"columns":cols,"rows":[row],"truncated":false,"rowCount":1}}})).into_response();
                                    }
                                    json!({"content":[{"type":"text","text":"verified"}]})
                                }
                                _ => return StatusCode::ACCEPTED.into_response(),
                            };
                            Json(json!({"jsonrpc":"2.0","id":id,"result":result})).into_response()
                        }
                    },
                ),
            );
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let mut snap = super::super::run::SnapshotConnector {
            item: ConnectorItem {
                id: Uuid::new_v4().to_string(),
                version: 1,
                kind: "database-mcp".into(),
                transport: "http".into(),
                endpoint: format!("{endpoint}/denied"),
                has_credential: false,
            },
            credential_ref: None,
        };
        assert!(Session::open(&snap).await.is_err());
        for stage in ["init", "list", "call"] {
            for mode in ["id", "null"] {
                snap.item.endpoint = format!("{endpoint}/mcp/{stage}/{mode}");
                let err = if stage == "call" {
                    let session = Session::open(&snap).await.unwrap();
                    session
                        .call_result("query_sql", JsonObject::new())
                        .await
                        .err()
                        .unwrap()
                } else {
                    Session::open(&snap).await.err().unwrap()
                };
                assert_eq!(err.code, "ConnectorRateLimited", "{stage} {mode}");
            }
        }
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        snap.item.endpoint = format!("{endpoint}/mcp/normal/id");
        let mut probe = Session::open(&snap).await.unwrap();
        let erp = DatabaseIdentity {
            instance: "server".into(),
            database: "ERP".into(),
            address: None,
            port: None,
            oracle_source_hash: None,
        };
        assert!(!probe
            .license_present(&mut Some(&snap), "ERP", &erp)
            .await
            .unwrap());
        let args = JsonObject::from_iter([("sql".to_owned(), json!("fixture-error"))]);
        let err = probe.call_result("query_sql", args).await.err().unwrap();
        assert_eq!(err.code, "DatabaseQueryFailed");
        assert!(err.message.contains("ORA-00942") && !err.message.contains("abc"));
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        let session = Session::open(&snap).await.unwrap();
        assert!(session
            .call_result("query_sql", JsonObject::new())
            .await
            .is_err());
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        for _ in 0..2 {
            let reader = Session::open(&snap).await.unwrap();
            assert!(reader
                .call_result("query_sql", JsonObject::new())
                .await
                .unwrap()
                .is_none());
        }
        let mut reader = Session::open(&snap).await.unwrap();
        assert!(reader
            .call_result("query_sql", JsonObject::new())
            .await
            .unwrap()
            .is_some());
        assert_eq!(calls.load(Ordering::SeqCst), 4);
        let expected = DatabaseIdentity {
            oracle_source_hash: None,
            instance: "testhost".into(),
            database: "fixture".into(),
            address: Some("127.0.0.1".parse().unwrap()),
            port: Some(1433),
        };
        let result = reader
            .query(&mut Some(&snap), "fixture", "测试", "SqlServer", true, Some(&expected))
            .await
            .unwrap();
        assert_eq!(result.count, Some(0));
        assert_eq!(calls.load(Ordering::SeqCst), 7);
        let result = reader
            .query(&mut Some(&snap), "fixture", "测试", "SqlServer", true, Some(&expected))
            .await;
        assert_eq!(result.err().unwrap().code, "DatabaseIdentityUnverified");
        assert_eq!(calls.load(Ordering::SeqCst), 9);
        server.abort();
    }

    #[test]
    fn phase4_connector_rejects_error_payloads() {
        for result in [
            serde_json::json!({"error":{"code":503,"message":"Unavailable"}}),
            serde_json::json!({"status":401}),
            serde_json::json!({"columns":[],"rows":[],"rowCount":0,"truncated":true}),
        ] {
            assert_eq!(
                DatabaseReading::parse(result, true).err().unwrap().code,
                "ConnectorProtocolError"
            );
        }
    }
    #[test]
    fn phase3_connector_accepts_a_string_with_a_nullable_path_schema() {
        let schema = json!({
            "properties": {
                "workingDirectory": { "type": "string" },
                "filePath": { "type": ["string", "null"] },
                "maxCount": { "type": "integer" }
            },
            "required": ["workingDirectory"]
        });
        let mut arguments = json!({
            "workingDirectory": r"C:\Fixture",
            "filePath": r"bin\appsettings.json",
            "maxCount": 1,
        });
        assert!(
            validate_arguments(schema.as_object().unwrap(), arguments.as_object().unwrap()).is_ok()
        );
        arguments["filePath"] = json!(42);
        assert!(
            validate_arguments(schema.as_object().unwrap(), arguments.as_object().unwrap())
                .is_err()
        );
    }

    #[test]
    fn phase3_preflight_database_payload_matches_the_live_connector_contract() {
        let fixture = json!({
            "columns": ["instance_name","database_name","local_net_address","local_tcp_port","unlicensed_count"],
            "rows": [["FIXTURE", "MES_TEST", "192.0.2.1", 1433, 0]],
            "rowCount": 1, "truncated": false,
        });
        let reading = DatabaseReading::parse(fixture.clone(), true).unwrap();
        assert_eq!(reading.count, Some(0));
        assert_eq!(reading.identity.database, "MES_TEST");
        for invalid in [json!(-1), json!(null), json!("0"), json!(1.5)] {
            let mut value = fixture.clone();
            value["rows"][0][4] = invalid;
            assert!(DatabaseReading::parse(value, true).is_err());
        }
        let mut empty = fixture;
        empty["rows"] = json!([]);
        assert!(DatabaseReading::parse(empty, true).is_err());
    }

    #[test]
    fn safe_database_error_cases() {
        let e = safe_database_error(500, "SQL 执行失败：ORA-00942 secret=abc");
        assert_eq!(e.code, "DatabaseQueryFailed");
        assert!(e.message.contains("ORA-00942"));
        assert!(!e.message.contains("abc"));
        assert_eq!(safe_database_error(429, "").code, "ConnectorRateLimited");
        assert_eq!(
            safe_database_error(503, "private").code,
            "ConnectorUnavailable"
        );
    }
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
    let mut query = db.prepare("SELECT id,version,kind,transport,endpoint,credential_ref FROM t_test_env_connector WHERE kind='database-mcp' ORDER BY kind,endpoint,id")?;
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
