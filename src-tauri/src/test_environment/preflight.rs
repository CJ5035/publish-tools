use super::{
    config_profile::{
        self, Backend, BackendSource, Component, Database, DatabaseEnvironment, EvidenceSource,
        HostChoice, HostProbe, Login, ProfileConfig, WebMode,
    },
    connector::{session_catalog, DatabaseIdentity, Session, SharedSession},
    helper, mutation,
    run::{self, CheckStatus, ResourceIntent, RunCheck, Snapshot, SnapshotConnector},
    scan, TestEnvError,
};
use crate::cmd_module::tfs_module;
use crate::workspace::{self, Scope};
use reqwest::Url;
use rmcp::schemars;
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    net::IpAddr,
    path::{Path, PathBuf},
    time::Duration,
};
use tauri::AppHandle;

const FILE_LIMIT: u64 = 16 * 1024 * 1024;
const SHORT: Duration = Duration::from_secs(10);
const EXECUTE_PATH: &str = "/api/dataportal/Execute";
type Result<T> = std::result::Result<T, TestEnvError>;

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CheckRequest {
    pub(super) profile_id: String,
    pub(super) components: Option<Vec<Component>>,
    pub(super) web_client_mode: Option<WebMode>,
    pub(super) web_account_alias: Option<String>,
    pub(super) pda_account_alias: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) web_auto_login: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) web_backend_source: Option<BackendSource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) pda_backend_source: Option<BackendSource>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckSummary {
    profile_id: String,
    pub(super) revision: i64,
    components: Vec<Component>,
    pub(super) checks: Vec<RunCheck>,
    pub(super) can_start: bool,
}

impl CheckSummary {
    pub(super) fn rejected(
        profile_id: &str,
        revision: i64,
        components: Vec<Component>,
        field: &str,
        error: TestEnvError,
    ) -> Self {
        let component = match field.split('.').next() {
            Some("pda") => Some(Component::PDA),
            Some("web") => Some(Component::WebClient),
            _ => None,
        };
        Self {
            profile_id: profile_id.into(),
            revision,
            components,
            can_start: false,
            checks: vec![result_check(component, "Profile", Some(field), Err(error))],
        }
    }
}

pub(super) struct Plan {
    pub hosts: Vec<Host>,
    pub msbuild: Option<String>,
    pub pda: Option<super::pda::PdaPlan>,
    pub pda_external: Option<ExternalApi>,
    pub web_login: Option<Login>,
    pub pda_login: Option<Login>,
    pub resources: Vec<ResourceIntent>,
    pub runtime_scopes: Vec<Scope>,
    pub build_scopes: Vec<Scope>,
    pub(super) databases: Vec<VerifiedDatabase>,
    pub external: Option<ExternalApi>,
}

pub(super) struct Host {
    pub component: Component,
    pub solution: PathBuf,
    pub project: PathBuf,
    pub unique_name: String,
    pub mapping: scan::PlatformMapping,
    pub launch_profile: String,
    pub single_launch_profile: bool,
    pub environment: String,
    pub working: PathBuf,
    pub selected: PathBuf,
    pub working_config: PathBuf,
    pub target: PathBuf,
    pub runtime_config: PathBuf,
    pub runtime_dev_config: PathBuf,
    pub files: Vec<BuildFile>,
    pub endpoints: Vec<Url>,
    pub probe: HostProbe,
    pub settings: PathBuf,
    pub input_hashes: Vec<(PathBuf, String)>,
    pub working_hash: Option<String>,
    pub source_hash: String,
    pub changed_source: Option<Vec<u8>>,
}

pub(super) struct BuildFile {
    pub source: PathBuf,
    pub output: PathBuf,
    pub hash: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct EvaluatedBuild {
    target_dir: PathBuf,
    target_path: PathBuf,
    target_framework: String,
    items: Vec<CopyItem>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CopyItem {
    identity: PathBuf,
    target_path: PathBuf,
    copy_to_output_directory: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Listener {
    pub port: u16,
    pub address: IpAddr,
    pub pid: u32,
    pub created: String,
    pub path: Option<PathBuf>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ListenerReply {
    listeners: Vec<Listener>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SqlBinding {
    data_source: String,
    database: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SqlReply {
    bindings: Vec<Option<SqlBinding>>,
}

pub(super) struct ExternalApi {
    endpoint: Url,
    evidence: Option<EvidenceSource>,
    listener: Option<Listener>,
    config_hash: Option<String>,
    debugger: Option<(u32, i64)>,
}

#[derive(Clone, Copy, Serialize)]
pub(super) struct ExternalDebugTarget {
    pub vs: (u32, i64),
    pub host: (u32, i64),
}

pub(super) struct VerifiedDatabase {
    target: Database,
    connector: SnapshotConnector,
    session: SharedSession,
    identity: DatabaseIdentity,
    aliases: BTreeSet<String>,
    oracle_job_candidate: bool,
}

fn failure(code: &str, message: &str) -> TestEnvError {
    TestEnvError::new(code, message)
}

fn unverified() -> TestEnvError {
    failure(
        "DatabaseIdentityUnverified",
        "无法确认所选服务和全部已启用连接指向已授权测试数据库",
    )
}

fn database_context(
    mut e: TestEnvError,
    project: &str,
    aliases: &BTreeSet<String>,
    stage: &str,
) -> TestEnvError {
    let names = aliases
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join("、");
    e.message = format!("{stage} · {project} · {names} · {}", e.message);
    e
}

fn bad_config() -> TestEnvError {
    failure(
        "InvalidHostConfig",
        "宿主 JSON/JSONC 配置不符合已核验的加载规则",
    )
}

fn bad_build() -> TestEnvError {
    failure(
        "UnsupportedBuildPolicy",
        "无法确认 MSBuild 将原样复制配置到唯一的运行输出",
    )
}

fn result_check(
    component: Option<Component>,
    source: &str,
    field: Option<&str>,
    result: Result<String>,
) -> RunCheck {
    let (code, status, message) = match result {
        Ok(message) => (source.to_owned(), CheckStatus::Verified, message),
        Err(e) => {
            let status = if e.code.ends_with("Unverified") {
                CheckStatus::Unverified
            } else {
                CheckStatus::Failed
            };
            (e.code, status, e.message)
        }
    };
    RunCheck {
        code,
        status,
        component,
        checked_utc: run::now(),
        source: source.into(),
        message,
        field: field.map(str::to_owned),
    }
}

pub(super) fn inspect(
    app: &AppHandle,
    db: &Connection,
    profile_id: &str,
    snapshot: &Snapshot,
    own_run: Option<&str>,
) -> Result<(CheckSummary, Option<Plan>)> {
    let config: ProfileConfig =
        serde_json::from_value(snapshot.config.clone()).map_err(|_| TestEnvError::unavailable())?;
    let mut summary = CheckSummary {
        profile_id: profile_id.into(),
        revision: snapshot.revision,
        components: snapshot.components.clone(),
        checks: Vec::new(),
        can_start: false,
    };
    let plan = prepare(app, db, snapshot, &config, own_run, &mut summary.checks);
    match plan {
        Ok(plan) => {
            summary.can_start = true;
            Ok((summary, Some(plan)))
        }
        Err(e) if e.code == "ModuleUnavailable" => Err(e),
        Err(e) => {
            if !summary
                .checks
                .iter()
                .any(|check| check.code == e.code && check.status != CheckStatus::Verified)
            {
                let field = match e.code.as_str() {
                    "DatabaseIdentityUnverified"
                    | "UnsupportedDatabaseType"
                    | "ConnectorUnavailable"
                    | "LicenseBaselineNotClean"
                    | "LicenseMetadataUnverified"
                    | "DatabaseQueryFailed"
                    | "ConnectorRateLimited"
                    | "ConnectorTimeout"
                    | "ConnectorProtocolError" => Some("database"),
                    "MissingDependency" | "LocalApiVsUnverified" => Some("web.backend"),
                    _ => None,
                };
                summary
                    .checks
                    .push(result_check(None, "Preflight", field, Err(e)));
            }
            Ok((summary, None))
        }
    }
}

fn prepare(
    app: &AppHandle,
    db: &Connection,
    snapshot: &Snapshot,
    config: &ProfileConfig,
    own_run: Option<&str>,
    checks: &mut Vec<RunCheck>,
) -> Result<Plan> {
    let mut resources = Vec::new();
    let mut ports = BTreeSet::new();
    let mut runtime_scopes = Vec::new();
    let mut hosts = Vec::new();
    let mut msbuild_path = None;
    if snapshot.components.iter().any(|c| *c != Component::PDA) {
        let csharp = config
            .csharp
            .as_ref()
            .ok_or_else(|| failure("MissingHostConfig", "请选择 C# 根目录和解决方案"))?;
        let root = Path::new(&csharp.root);
        if !root.is_absolute() || !root.is_dir() {
            return Err(failure("InvalidScanPath", "C# 根目录不可读取"));
        }
        let choices = [
            (
                Component::WebApiHost,
                config.api.as_ref(),
                "api.projectFile",
            ),
            (
                Component::WebClient,
                config.web.as_ref().map(|web| &web.host),
                "web.projectFile",
            ),
        ];
        // The shared solution is also write-protected. Report a duplicate host first.
        for (component, choice, _) in choices {
            if let Some(host) = choice.filter(|_| snapshot.components.contains(&component)) {
                if let Some(rel) =
                    scan::normalized_relative(Path::new(""), Path::new(&host.project_file))
                {
                    check_host_component(db, component, &root.join(rel), own_run)?;
                }
            }
        }
        check_read(db, &root.join(&csharp.solution), own_run)?;
        let msbuild =
            tauri::async_runtime::block_on(crate::cmd_module::file_module::find_msbuild_path())
                .map_err(|_| failure("BuildToolUnavailable", "找不到 Visual Studio MSBuild"))?;
        let mut first_failure = None;
        for (component, choice, field) in choices {
            if !snapshot.components.contains(&component) {
                continue;
            }
            let host = choice
                .ok_or_else(|| failure("MissingHostConfig", "请保存项目路径和启动项"))
                .and_then(|choice| {
                    resolve_host(app, db, csharp, choice, component, &msbuild, own_run)
                });
            match host {
                Ok(host) => {
                    checks.push(result_check(
                        Some(component),
                        "HostConfig",
                        Some(field),
                        Ok(format!(
                            "{} · {} · {} · {}",
                            host.project.display(),
                            host.launch_profile,
                            host.environment,
                            host.selected.display()
                        )),
                    ));
                    hosts.push(host);
                }
                Err(e) => {
                    checks.push(result_check(
                        Some(component),
                        "HostConfig",
                        Some(field),
                        Err(e.clone()),
                    ));
                    first_failure.get_or_insert(e);
                }
            }
        }
        if let Some(e) = first_failure {
            return Err(e);
        }
        msbuild_path = Some(msbuild);
    }
    let mut external = None;
    let backend_url = if let Some(web) = config
        .web
        .as_ref()
        .filter(|web| web.mode == WebMode::Remote)
    {
        let backend = web.backend.as_ref().ok_or_else(unverified)?;
        let endpoint = match backend.source {
            BackendSource::RunApi => {
                let api = hosts
                    .iter()
                    .find(|host| host.component == Component::WebApiHost)
                    .ok_or_else(|| run::error("MissingDependency"))?;
                api.endpoints[0]
                    .join(EXECUTE_PATH)
                    .map_err(|_| unverified())?
            }
            BackendSource::ExistingApi => {
                let api = external_api(app, backend).inspect_err(|e| {
                    checks.push(result_check(
                        Some(Component::WebClient),
                        "BackendIdentity",
                        Some("web.backend"),
                        Err(e.clone()),
                    ))
                })?;
                if let Some(peer) = api.debug_target() {
                    let web = hosts
                        .iter()
                        .find(|host| host.component == Component::WebClient)
                        .ok_or_else(unverified)?;
                    super::csharp::external_startup_project(app, web, peer)?;
                }
                let endpoint = api.endpoint.clone();
                external = Some(api);
                endpoint
            }
        };
        Some(endpoint)
    } else {
        None
    };

    let mut pda_external = None;
    let pda = if let Some(client) = &config.pda {
        let root = Path::new(&client.root);
        check_pda_scope(db, root, own_run)?;
        let backend = client.backend.as_ref().ok_or_else(unverified)?;
        let endpoint = match backend.source {
            BackendSource::RunApi => hosts
                .iter()
                .find(|h| h.component == Component::WebApiHost)
                .and_then(|h| h.endpoints.first())
                .cloned()
                .ok_or_else(|| run::error("MissingDependency"))?,
            BackendSource::ExistingApi => {
                let api = external_api(app, backend).inspect_err(|e| {
                    checks.push(result_check(
                        Some(Component::PDA),
                        "BackendIdentity",
                        Some("pda.backend"),
                        Err(e.clone()),
                    ))
                })?;
                let endpoint = api.endpoint.clone();
                pda_external = Some(api);
                endpoint
            }
        };
        let base = endpoint.join("/").map_err(|_| unverified())?;
        let mut plan = super::pda::prepare(
            app,
            root,
            &client.script,
            &client.login_file,
            &client.home_route,
            &base,
        )
        .inspect_err(|e| {
            checks.push(result_check(
                Some(Component::PDA),
                "PdaProject",
                Some("pda.root"),
                Err(e.clone()),
            ))
        })?;
        let canonical =
            dunce::canonicalize(root).map_err(|_| run::error("WorkspaceScopeUnverified"))?;
        let path = file_label(&canonical)?;
        runtime_scopes.push(Scope {
            path: format!("component:PDA|{path}"),
            access: "write".into(),
        });
        pda_workspace(&canonical, &plan.files())?;
        let host_ports = hosts
            .iter()
            .flat_map(|h| h.endpoints.iter())
            .filter_map(Url::port_or_known_default)
            .collect::<BTreeSet<_>>();
        plan.port = pda_port(db, own_run, plan.port, host_ports, |candidate| {
            Ok(listeners(app, candidate)?
                .into_iter()
                .map(|l| l.port)
                .collect())
        })?;
        ports.insert(plan.port);
        resources.push(ResourceIntent {
            component: "PDA".into(),
            solution_path: None,
            project_path: Some(path),
            endpoint: format!("http://127.0.0.1:{}/", plan.port),
            ports: vec![plan.port],
            external: false,
        });
        Some(plan)
    } else {
        None
    };
    let mut login_for = |component, field: &str| -> Result<Option<Login>> {
        let Some(login) = config.login(component)? else {
            return Ok(None);
        };
        if !snapshot.credential_refs.contains(&login.credential_ref)
            || !super::credentials::active_business_targets().contains(&login.credential_ref)
        {
            let e = failure(
                "CredentialUnavailable",
                "选中账号的凭据不可用，请重新保存密码",
            );
            checks.push(result_check(
                Some(component),
                "Credential",
                Some(field),
                Err(e.clone()),
            ));
            return Err(e);
        }
        Ok(Some(login))
    };
    let web_login = login_for(Component::WebClient, "web.account")?;
    let pda_login = login_for(Component::PDA, "pda.accounts")?;
    if web_login.is_some()
        && backend_url
            .as_ref()
            .is_some_and(|url| !remote_login_allowed(url, external.as_ref()))
    {
        let e = failure(
            "BackendRequestUnverified",
            "Remote 自动登录需要本轮 API 或已核验的本机 API，未提交登录信息",
        );
        checks.push(result_check(
            Some(Component::WebClient),
            "Identity",
            Some("web.backend"),
            Err(e.clone()),
        ));
        return Err(e);
    }
    let mut sql = Vec::new();
    for host in &mut hosts {
        let source = host
            .files
            .iter()
            .find(|f| f.output == host.selected)
            .ok_or_else(bad_build)?;
        let bytes = read_file(&source.source)?;
        if mutation::hash(&bytes) != host.source_hash {
            return Err(bad_config());
        }
        let parsed = parse_config(&bytes)?;
        collect_sql(&parsed, &format!("{:?}", host.component), &mut sql)?;
        if let Some(web) = config
            .web
            .as_ref()
            .filter(|_| host.component == Component::WebClient)
        {
            host.changed_source = edit_web_config(&bytes, web.mode, backend_url.as_ref())?;
        }
        let host_ports = host
            .endpoints
            .iter()
            .filter_map(Url::port_or_known_default)
            .collect::<BTreeSet<_>>();
        if host_ports.iter().any(|port| !ports.insert(*port)) {
            return Err(run::error("ResourceBusy"));
        }
        resources.push(ResourceIntent {
            component: format!("{:?}", host.component),
            solution_path: Some(file_label(&host.solution)?),
            project_path: Some(file_label(&host.project)?),
            endpoint: host.endpoints[0].to_string(),
            ports: host_ports.into_iter().collect(),
            external: false,
        });
        runtime_scopes.push(Scope {
            path: format!(
                "component:{:?}|{}",
                host.component,
                file_label(&host.project)?
            ),
            access: "write".into(),
        });
        for path in host
            .files
            .iter()
            .flat_map(|f| [&f.source, &f.output])
            .chain(host.input_hashes.iter().map(|(path, _)| path))
            .chain([
                &host.working_config,
                &host.runtime_config,
                &host.runtime_dev_config,
                &user_file(&host.project)?,
            ])
        {
            runtime_scopes.push(Scope {
                path: file_label(path)?,
                access: "write".into(),
            });
        }
    }
    let consumers = [
        (
            Component::WebClient,
            "WebClientBackend",
            "web.backend",
            external.as_ref(),
        ),
        (
            Component::PDA,
            "PdaBackend",
            "pda.backend",
            pda_external.as_ref(),
        ),
    ];

    for (component, name, _, api) in consumers {
        let Some(api) = api else { continue };
        let shared = component == Component::PDA && api.shares_endpoint(external.as_ref())?;
        if !shared {
            resources.push(ResourceIntent {
                component: name.into(),
                solution_path: None,
                project_path: None,
                endpoint: api.endpoint.to_string(),
                ports: api.listener.iter().map(|l| l.port).collect(),
                external: true,
            });
        }
        if let Some(EvidenceSource::LocalConfig { path }) = &api.evidence {
            check_read(db, Path::new(path), own_run)?;
            let bytes = read_file(Path::new(path))?;
            if Some(mutation::hash(&bytes)) != api.config_hash {
                return Err(unverified());
            }
            collect_sql(&parse_config(&bytes)?, name, &mut sql)?;
        }
    }
    for resource in &resources {
        for port in &resource.ports {
            let busy: bool = db.query_row(
                "SELECT EXISTS(SELECT 1 FROM t_test_env_resource
                   WHERE local_port=?1 AND phase NOT IN ('Released','Detached')
                   AND (?2 IS NULL OR run_id<>?2)
                   AND (host_owner IN ('planned','created') OR (?3=0 AND host_owner='external')))",
                rusqlite::params![port, own_run, resource.external],
                |r| r.get(0),
            )?;
            if busy {
                return Err(run::error("ResourceBusy"));
            }
        }
    }
    let listener_ports = ports.into_iter().collect::<Vec<_>>();
    if !listeners(app, &listener_ports)?.is_empty() {
        return Err(failure("PortOccupied", "已选监听端口正由其他进程占用"));
    }
    checks.push(result_check(
        None,
        "LocalPorts",
        None,
        Ok(format!("可预订端口 {listener_ports:?}")),
    ));
    let projects = hosts
        .iter()
        .map(|host| file_label(&host.project))
        .collect::<Result<Vec<_>>>()?;
    let build_scopes = if projects.is_empty() {
        vec![]
    } else {
        crate::cmd_module::msbuild_scope::scopes(&projects)
    };
    for scope in &build_scopes {
        let path = if scope.path == "*" {
            Path::new(&config.csharp.as_ref().ok_or_else(bad_build)?.root)
        } else {
            Path::new(&scope.path)
        };
        check_read(db, path, own_run)?;
    }
    let remote_only = hosts.is_empty()
        && pda_external
            .as_ref()
            .is_some_and(|api| api.evidence.is_none());
    let mut databases = if remote_only {
        Vec::new()
    } else {
        verify_databases(app, &snapshot.connectors, config.database.as_ref(), &sql)?
    };
    for (component, name, field, api) in consumers {
        let Some(api) = api else { continue };
        if api.evidence.is_none() {
            api.verify(app)?;
            checks.push(result_check(
                Some(component),
                "SharedTestApi",
                Some(field),
                Ok(format!(
                    "{} · 共享测试 API 可达，未核验远程数据库",
                    api.endpoint
                )),
            ));
            continue;
        }
        let database = backend_database(&databases, name)?;
        api.verify(app).inspect_err(|e| {
            checks.push(result_check(
                Some(component),
                "BackendIdentity",
                Some(field),
                Err(e.clone()),
            ))
        })?;
        if component == Component::PDA
            && external
                .as_ref()
                .is_some_and(|web| web.endpoint == api.endpoint)
            && !std::ptr::eq(database, backend_database(&databases, "WebClientBackend")?)
        {
            return Err(unverified());
        }
        let debugger = api
            .debugger
            .map(|(pid, _)| format!(" · Visual Studio PID {pid}"))
            .unwrap_or_default();
        checks.push(result_check(
            Some(component),
            "BackendIdentity",
            Some(field),
            Ok(format!(
                "{} · {} / {}{debugger}",
                api.endpoint, database.identity.instance, database.identity.database,
            )),
        ));
    }
    for database in &mut databases {
        checks.push(database.sample(true)?);
    }
    if web_login.is_some() || pda_login.is_some() {
        super::browser::check_available().inspect_err(|e| {
            checks.push(result_check(None, "Browser", None, Err(e.clone())));
        })?;
    }
    Ok(Plan {
        hosts,
        msbuild: msbuild_path,
        pda,
        pda_external,
        web_login,
        pda_login,
        resources,
        runtime_scopes,
        build_scopes,
        databases,
        external,
    })
}

// The first worker inspection also has a run ID. Only an existing host row pins a port.
fn pda_port(
    db: &Connection,
    own_run: Option<&str>,
    base: u16,
    mut excluded: BTreeSet<u16>,
    occupied: impl Fn(&[u16]) -> Result<BTreeSet<u16>>,
) -> Result<u16> {
    if let Some(id) = own_run {
        if let Some(port)=db.query_row("SELECT local_port FROM t_test_env_resource WHERE run_id=?1 AND component='PDA' AND resource_key='host' AND phase NOT IN ('Released','Detached')",
            [id],|row|row.get::<_,u16>(0)).optional()?{
            if port==0||excluded.contains(&port){return Err(run::error("WorkspaceScopeUnverified"));}
            // The common listener check below rejects a takeover of this reservation.
            return Ok(port);
        }
    }
    let mut query=db.prepare("SELECT local_port FROM t_test_env_resource WHERE local_port IS NOT NULL AND phase NOT IN ('Released','Detached')")?;
    for port in query.query_map([], |row| row.get::<_, u16>(0))? {
        excluded.insert(port?);
    }
    let candidates = (base.max(1)..=u16::MAX)
        .filter(|port| !excluded.contains(port))
        .take(128)
        .collect::<Vec<_>>();
    let taken = occupied(&candidates)?;
    candidates
        .into_iter()
        .find(|port| !taken.contains(port))
        .ok_or_else(|| failure("PortOccupied", "未找到可用的 PDA 开发服务端口"))
}

fn check_host_component(
    db: &Connection,
    component: Component,
    project: &Path,
    own_run: Option<&str>,
) -> Result<()> {
    let key = workspace::physical_key(project, true)
        .map_err(|_| run::error("WorkspaceScopeUnverified"))?;
    let busy: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM t_workspace_lease
         WHERE path_key=?1 AND owner_state<>'ReleasedConfirmed'
           AND (?2 IS NULL OR operation_id<>?2))",
        rusqlite::params![format!("component:{component:?}|{key}"), own_run],
        |row| row.get(0),
    )?;
    if busy {
        return Err(run::error("ResourceBusy"));
    }
    Ok(())
}

fn check_pda_scope(db: &Connection, root: &Path, own_run: Option<&str>) -> Result<()> {
    if !root.is_dir()
        || root.ancestors().any(|p| {
            fs::symlink_metadata(p).map_or(true, |m| {
                #[cfg(windows)]
                {
                    use std::os::windows::fs::MetadataExt;
                    m.file_attributes() & 0x400 != 0
                }
                #[cfg(not(windows))]
                {
                    m.is_symlink()
                }
            })
        })
    {
        return Err(run::error("WorkspaceScopeUnverified"));
    }
    let key =
        workspace::physical_key(root, true).map_err(|_| run::error("WorkspaceScopeUnverified"))?;
    let mut query=db.prepare("SELECT path_key FROM t_workspace_lease WHERE owner_state<>'ReleasedConfirmed' AND (?1 IS NULL OR operation_id<>?1) ORDER BY path_key")?;
    let mut rows = query.query([own_run])?;
    let component = format!("component:PDA|{key}");
    let mut busy = false;
    while let Some(row) = rows.next()? {
        let existing: String = row.get(0)?;
        if existing == component {
            return Err(run::error("ResourceBusy"));
        }
        busy |= existing == "*"
            || existing.strip_prefix("file:").is_some_and(|other| {
                Path::new(other).starts_with(&key) || Path::new(&key).starts_with(other)
            });
    }
    if busy {
        return Err(run::error("WorkspaceBusy"));
    }
    Ok(())
}

fn pda_workspace(root: &Path, files: &[PathBuf]) -> Result<()> {
    for file in files {
        let file = dunce::canonicalize(file).map_err(|_| run::error("WorkspaceScopeUnverified"))?;
        if !file.starts_with(root) || workspace::physical_key(&file, true).is_err() {
            return Err(run::error("WorkspaceScopeUnverified"));
        }
    }
    Ok(())
}

fn tfs_unverified() -> TestEnvError {
    failure(
        "TfsOwnershipUnverified",
        "无法确认待修改文件的本机 TFVC 映射或签出状态，请核对 TFS 管理中的 TF.exe 路径和工作区",
    )
}

#[derive(PartialEq, Debug)]
enum FileState {
    Untracked,
    Edited,
    Clean,
}

// Do not guess from the read-only bit. Only accept an explicit result for this exact file.
fn tf_file_state(output: &str, file: &Path, server: &str) -> Result<FileState> {
    let path = file_label(file)?;
    let text = output.trim();
    if [
        format!("没有任何项与 {path} 匹配"),
        format!("No items match {path}"),
    ]
    .iter()
    .any(|s| text.trim_end_matches(['.', '。']).eq_ignore_ascii_case(s))
    {
        return Ok(FileState::Untracked);
    }
    let mut local = None;
    let mut change = None;
    let mut mapped = false;
    for line in text.lines() {
        let Some((name, value)) = line.split_once([':', '：']) else {
            continue;
        };
        let value = value.trim();
        match name.trim() {
            "本地路径" | "Local path" => {
                if local.replace(value).is_some() {
                    return Err(tfs_unverified());
                }
            }
            "服务器路径" | "Server path" => {
                if !value.eq_ignore_ascii_case(server) {
                    return Err(tfs_unverified());
                }
                mapped = true;
            }
            "更改" | "Change" if change.replace(value).is_some() => {
                return Err(tfs_unverified());
            }
            "更改" | "Change" => {}
            _ => {}
        }
    }
    if !mapped
        || local.is_none_or(|p| tfs_module::path_cmp_key(p) != tfs_module::path_cmp_key(&path))
    {
        return Err(tfs_unverified());
    }
    match change.map(str::to_ascii_lowercase).as_deref() {
        Some("编辑" | "edit") => Ok(FileState::Edited),
        Some("无" | "none") => Ok(FileState::Clean),
        _ => Err(tfs_unverified()),
    }
}

fn tf_command(tool: &Path, verb: &str, target: &Path) -> Result<String> {
    use std::{
        io::Read,
        os::windows::process::CommandExt,
        process::{Command, Stdio},
        thread,
        time::Instant,
    };
    let mut child = Command::new(tool)
        .arg(verb)
        .arg(target)
        .arg("/noprompt")
        .creation_flags(0x08000000)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| tfs_unverified())?;
    let stdout = child.stdout.take().ok_or_else(tfs_unverified)?;
    let reader = thread::spawn(move || {
        let mut bytes = Vec::new();
        stdout.take(65537).read_to_end(&mut bytes).map(|_| bytes)
    });
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => break,
            Ok(Some(_)) => return Err(tfs_unverified()),
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(30)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(tfs_unverified());
            }
        }
    }
    let bytes = reader
        .join()
        .map_err(|_| tfs_unverified())?
        .map_err(|_| tfs_unverified())?;
    if bytes.len() > 65536 {
        return Err(tfs_unverified());
    }
    Ok(tfs_module::decode_tf_output(&bytes))
}

fn local_tf_tool(db: &Connection, file: &Path, host: Option<&Host>) -> Result<Option<PathBuf>> {
    let mut tfvc = false;
    for dir in file.ancestors().skip(1) {
        if dir.join("$tf").is_dir() || dir.join(".tf").is_dir() {
            tfvc = true;
            break;
        }
        if dir.join(".git").exists() || dir.join(".svn").is_dir() {
            return Ok(None);
        }
    }
    let mut matched = None;
    if db.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='t_team_foundation_server')", [], |row| row.get::<_, bool>(0))? {
        let mut query = db.prepare("SELECT tfs_local_path,tfvc_path FROM t_team_foundation_server WHERE tfs_local_path IS NOT NULL")?;
        let rows = query.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
        })?;
        for row in rows {
            let (root, tool) = row?;
            let key = tfs_module::path_cmp_key(&root);
            if !key.is_empty()
                && file.ancestors().skip(1).any(|dir| {
                    dir.to_str()
                        .is_some_and(|p| tfs_module::path_cmp_key(p) == key)
                })
                && matched
                    .as_ref()
                    .is_none_or(|(length, _)| key.len() > *length)
            {
                matched = Some((key.len(), tool));
            }
        }
    }
    if matched.is_none() && !tfvc {
        let Some(host) = host else { return Ok(None) };
        if !host.project.with_extension("csproj.vspscc").is_file()
            && !String::from_utf8_lossy(&read_file(&host.solution)?)
                .contains("GlobalSection(TeamFoundationVersionControl)")
        {
            return Ok(None);
        }
    }
    let tool = matched
        .and_then(|(_, p)| p)
        .map(PathBuf::from)
        .filter(|p| {
            p.is_absolute()
                && p.is_file()
                && p.file_name()
                    .is_some_and(|n| n.eq_ignore_ascii_case("tf.exe"))
        })
        .or_else(|| tfs_module::find_tf_exe().map(PathBuf::from))
        .ok_or_else(tfs_unverified)?;
    Ok(Some(tool))
}

fn local_tf_state(tool: &Path, file: &Path) -> Result<FileState> {
    let dir = file.parent().ok_or_else(tfs_unverified)?;
    let mapping = tfs_module::parse_workfold_output(&tf_command(tool, "workfold", dir)?)
        .ok_or_else(tfs_unverified)?;
    let root = dir
        .ancestors()
        .find(|p| {
            p.to_str().is_some_and(|path| {
                tfs_module::path_cmp_key(path) == tfs_module::path_cmp_key(&mapping.mapping_local)
            })
        })
        .ok_or_else(tfs_unverified)?;
    let relative = file.strip_prefix(root).map_err(|_| tfs_unverified())?;
    let server = format!(
        "{}/{}",
        mapping.mapping_server.trim_end_matches('/'),
        file_label(relative)?.replace('\\', "/")
    );
    tf_file_state(&tf_command(tool, "info", file)?, file, &server)
}

// Called only at a concrete mutation site. No TFS process or session during preflight.
pub(super) fn prepare_file_edit(
    db: &mut Connection,
    id: &str,
    file: &Path,
    host: Option<&Host>,
) -> Result<()> {
    let file = dunce::simplified(file);
    let Some(tool) = local_tf_tool(db, file, host)? else {
        return Ok(());
    };
    run::authorize_mutation(db, id)?;
    let key = workspace::physical_key(file, true).map_err(|_| tfs_unverified())?;
    {
        let tx = db.transaction()?;
        workspace::require_test_write(&tx, id, &key).map_err(|_| tfs_unverified())?;
        tx.commit()?;
    }
    let state = || local_tf_state(&tool, file);
    match state()? {
        FileState::Untracked => return Ok(()),
        FileState::Edited => {
            run::append(
                db,
                id,
                "Checkout",
                "ExistingPendingEdit",
                &file_label(file)?,
            )?;
            return Ok(());
        }
        FileState::Clean => {}
    }
    let before = mutation::snapshot_file(file)?.ok_or_else(tfs_unverified)?;
    {
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        run::authorize_mutation(&tx, id)?;
        workspace::require_test_write(&tx, id, &key).map_err(|_| tfs_unverified())?;
        run::append(
            &tx,
            id,
            "Checkout",
            "CheckoutDispatched",
            &file_label(file)?,
        )?;
        tx.commit()?;
    }
    tf_command(&tool, "checkout", file)?;
    if state()? != FileState::Edited
        || mutation::snapshot_file(file)?.is_none_or(|(bytes, _)| bytes != before.0)
    {
        return Err(tfs_unverified());
    }
    run::append(db, id, "Checkout", "PendingEditCreated", &file_label(file)?)?;
    Ok(())
}

fn check_read(db: &Connection, path: &Path, own_run: Option<&str>) -> Result<()> {
    workspace::check_test_read(db, path, own_run).map_err(|message| {
        let code = message
            .split(':')
            .next()
            .unwrap_or("WorkspaceScopeUnverified");
        failure(code, &message)
    })
}

fn file_label(path: &Path) -> Result<String> {
    path.to_str().map(str::to_owned).ok_or_else(bad_config)
}

pub(super) fn user_file(project: &Path) -> Result<PathBuf> {
    Ok(PathBuf::from(format!("{}.user", file_label(project)?)))
}

fn resolve_host(
    app: &AppHandle,
    db: &Connection,
    common: &config_profile::Csharp,
    host: &HostChoice,
    component: Component,
    msbuild: &str,
    own_run: Option<&str>,
) -> Result<Host> {
    let root = Path::new(&common.root);
    let base = Path::new("");
    let rel =
        scan::normalized_relative(base, Path::new(&host.project_file)).ok_or_else(bad_config)?;
    let solution = root
        .join(scan::normalized_relative(base, Path::new(&common.solution)).ok_or_else(bad_config)?);
    let project = root.join(&rel);
    let project_dir = project.parent().ok_or_else(bad_config)?;
    check_read(db, project_dir, own_run)?;
    let (unique_name, mapping) = scan::selected_project(
        root,
        Path::new(&common.solution),
        &rel,
        &common.build_config,
        common.platform.as_deref(),
    )?;
    let settings = project_dir.join("Properties/launchSettings.json");
    let settings_docs = read_file(&settings)?;
    let launch_settings = parse_config(&settings_docs)?;
    let profiles = launch_settings
        .get("profiles")
        .and_then(Value::as_object)
        .ok_or_else(bad_config)?;
    let launch = profiles
        .get(&host.launch_profile)
        .filter(|profile| profile.get("commandName").and_then(Value::as_str) == Some("Project"))
        .ok_or_else(|| {
            failure(
                "UnsupportedLaunchProfile",
                "请选择启动命令为 Project 的启动项",
            )
        })?;
    let vars = launch
        .get("environmentVariables")
        .and_then(Value::as_object)
        .ok_or_else(bad_config)?;
    for (name, value) in vars {
        let name = name.to_ascii_uppercase();
        if name.starts_with("SMOM_TEST_STARTUP_") && own_run.is_some() && db.query_row(
            "SELECT EXISTS(SELECT 1 FROM t_test_env_mutation WHERE run_id=?1 AND display_path=?2 AND expected_sha256=?3 AND phase='Applied'
              AND EXISTS(SELECT 1 FROM t_test_env_run WHERE id=?1 AND status='Ready' AND cancel_requested=0))",
            rusqlite::params![own_run,file_label(&settings)?,mutation::hash(&settings_docs)],|row|row.get::<_,bool>(0))? {
            continue;
        }
        if name.starts_with("SMOM_TEST_STARTUP_")
            || name == "DOTNET_SYSTEM_STARTUPHOOKPROVIDER_ISSUPPORTED"
            || (name == "DOTNET_STARTUP_HOOKS" && !value.is_string())
        {
            return Err(failure(
                "LaunchProfileUnverified",
                "启动项覆盖了本轮启动核验所需的环境变量",
            ));
        }
    }
    let environment = vars
        .get("ASPNETCORE_ENVIRONMENT")
        .and_then(Value::as_str)
        .and_then(scan::single_path_segment)
        .ok_or_else(|| {
            failure(
                "MissingEnvironmentConfig",
                "启动项缺少有效的 ASPNETCORE_ENVIRONMENT",
            )
        })?;
    if environment
        != host
            .expected_environment
            .as_deref()
            .unwrap_or("Development")
    {
        return Err(failure(
            "EnvironmentMismatch",
            "启动项环境与已保存的目标环境不一致",
        ));
    }
    let name = if environment == "Production" {
        "appsettings.json".to_owned()
    } else {
        format!("appsettings.{environment}.json")
    };
    let working = match launch.get("workingDirectory").and_then(Value::as_str) {
        Some(path) if Path::new(path).is_absolute() => PathBuf::from(path),
        Some(path) => project_dir.join(path),
        None => project_dir.to_owned(),
    };
    let working = fs::canonicalize(working).map_err(|_| bad_config())?;
    let working = dunce::simplified(&working).to_owned();
    if let Some(expected) = &host.working_directory {
        let expected = root.join(expected);
        if workspace::physical_key(&expected, false).ok()
            != workspace::physical_key(&working, false).ok()
        {
            return Err(failure(
                "WorkingDirectoryUnverified",
                "实际启动工作目录与保存值不一致",
            ));
        }
    }
    let config_in_working = working.join(&name);
    let web = component == Component::WebClient;
    if web {
        check_read(db, &config_in_working, own_run)?;
        if !config_in_working.is_file() {
            return Err(failure(
                "MissingEnvironmentConfig",
                "Web 启动工作目录缺选定配置，阻止回退到默认文件",
            ));
        }
    }
    let evaluated: EvaluatedBuild = helper::call(
        app,
        "evaluateBuild",
        &json!({
            "msbuild": msbuild, "projectPath": project, "solutionPath": solution,
            "configuration": mapping.project_config, "platform": mapping.project_platform,
        }),
        Duration::from_secs(40),
    )
    .map_err(|_| bad_build())?;
    if evaluated.target_framework.is_empty()
        || !evaluated.target_dir.is_absolute()
        || !evaluated.target_path.starts_with(&evaluated.target_dir)
        || evaluated.target_path.extension().is_none()
    {
        return Err(bad_build());
    }
    let framework = evaluated.target_framework.as_str();
    let modern = framework
        .strip_prefix("net")
        .and_then(|name| name.split_once('.'))
        .and_then(|(major, _)| major.parse::<u32>().ok())
        .is_some_and(|major| major >= 5);
    if framework != "netcoreapp3.1" && !modern {
        return Err(failure(
            "RuntimeConfigUnverified",
            "目标运行时不支持已核验的启动钩子",
        ));
    }
    let runtime_config = evaluated.target_path.with_extension("runtimeconfig.json");
    let runtime_dev_config = evaluated
        .target_path
        .with_extension("runtimeconfig.dev.json");
    check_read(db, &evaluated.target_dir, own_run)?;
    let selected = evaluated.target_dir.join(&name);
    let mut files = Vec::new();
    let mut outputs = BTreeSet::new();
    for item in evaluated.items {
        if matches!(item.copy_to_output_directory.as_str(), "" | "Never") {
            continue;
        }
        if item.copy_to_output_directory != "PreserveNewest" {
            return Err(bad_build());
        }
        let target = if item.target_path.as_os_str().is_empty() {
            &item.identity
        } else {
            &item.target_path
        };
        let target = scan::normalized_relative(base, target)
            .filter(|p| p.components().count() == 1)
            .ok_or_else(bad_build)?;
        let output = evaluated.target_dir.join(target);
        let source = project_dir.join(item.identity);
        if !outputs.insert(workspace::physical_key(&output, true).map_err(|_| bad_build())?) {
            return Err(bad_build());
        }
        check_read(db, &source, own_run)?;
        let bytes = read_file(&source)
            .map_err(|_| failure("MissingEnvironmentConfig", "缺少 MSBuild 选定的源配置文件"))?;
        files.push(BuildFile {
            source,
            output,
            hash: mutation::hash(&bytes),
        });
    }
    let chosen = files
        .iter()
        .find(|file| file.output == selected)
        .ok_or_else(|| {
            failure(
                "MissingEnvironmentConfig",
                "程序基目录没有已核验的选定配置复制规则",
            )
        })?;
    let working_config = if web {
        config_in_working
    } else {
        selected.clone()
    };
    let working_hash = web
        .then(|| read_file(&working_config).map(|bytes| mutation::hash(&bytes)))
        .transpose()?;
    let input_hashes = vec![
        (solution.clone(), mutation::hash(&read_file(&solution)?)),
        (project.clone(), mutation::hash(&read_file(&project)?)),
        (settings.clone(), mutation::hash(&settings_docs)),
    ];
    let parsed = parse_config(&read_file(&chosen.source)?)?;
    let urls = parsed
        .as_object()
        .and_then(|object| {
            object
                .iter()
                .find(|(key, _)| key.eq_ignore_ascii_case("urls"))
                .and_then(|(_, value)| value.as_str())
        })
        .filter(|value| !value.trim().is_empty())
        .or_else(|| vars.get("ASPNETCORE_URLS").and_then(Value::as_str))
        .or_else(|| launch.get("applicationUrl").and_then(Value::as_str))
        .unwrap_or("http://localhost:5000");
    let endpoints = local_endpoints(urls)?;
    let probe = host.probe.clone().unwrap_or(HostProbe {
        path: if web { "/Account/Login" } else { "/" }.into(),
        status: 200,
        marker: web.then(|| "type=\"password\"".into()),
    });
    if !probe.path.starts_with('/')
        || probe.path.starts_with("//")
        || probe.path.contains(['?', '#', '\\'])
        || !(200..500).contains(&probe.status)
        || (web && probe.marker.as_deref().is_none_or(str::is_empty))
    {
        return Err(failure(
            "HostProbeUnverified",
            "请配置同源只读路径和预期响应",
        ));
    }
    let source_hash = chosen.hash.clone();
    Ok(Host {
        component,
        solution,
        project,
        unique_name,
        mapping,
        launch_profile: host.launch_profile.clone(),
        single_launch_profile: profiles.len() == 1,
        environment: environment.into(),
        working,
        selected,
        working_config,
        target: evaluated.target_path,
        runtime_config,
        runtime_dev_config,
        files,
        endpoints,
        probe,
        settings,
        input_hashes,
        working_hash,
        source_hash,
        changed_source: None,
    })
}

fn local_endpoints(value: &str) -> Result<Vec<Url>> {
    let mut endpoints = Vec::new();
    for address in value.split(';').map(str::trim).filter(|s| !s.is_empty()) {
        let mut candidate = address.to_owned();
        for wildcard in ["://*", "://+", "://0.0.0.0", "://[::]"] {
            if candidate.contains(wildcard) {
                candidate = candidate.replacen(wildcard, "://localhost", 1);
            }
        }
        let url =
            Url::parse(&config_profile::public_endpoint(&candidate)?).map_err(|_| bad_config())?;
        if !local(&url) || url.path() != "/" || url.port_or_known_default() == Some(0) {
            return Err(failure(
                "EndpointUnverified",
                "只支持可验证的本机宿主监听地址",
            ));
        }
        if !endpoints.contains(&url) {
            endpoints.push(url);
        }
    }
    if endpoints.is_empty() {
        return Err(bad_config());
    }
    Ok(endpoints)
}

pub(super) fn local(url: &Url) -> bool {
    url.host_str() == Some("localhost")
        || url.host_str().is_some_and(|host| {
            host.trim_matches(['[', ']'])
                .parse::<IpAddr>()
                .is_ok_and(|ip| ip.is_loopback())
        })
}

pub(super) fn listeners(app: &AppHandle, ports: &[u16]) -> Result<Vec<Listener>> {
    if ports.is_empty() {
        return Ok(Vec::new());
    }
    let reply: ListenerReply = helper::call(app, "inspectPorts", &json!({"ports": ports}), SHORT)?;
    for listener in &reply.listeners {
        if !ports.contains(&listener.port)
            || listener.pid == 0
            || filetime(&listener.created).is_none()
        {
            return Err(run::error("OwnershipUnknown"));
        }
    }
    Ok(reply.listeners)
}

pub(super) fn filetime(value: &str) -> Option<i64> {
    if value.is_empty() || value.starts_with('0') || !value.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    value.parse::<i64>().ok().filter(|ticks| *ticks > 0)
}

fn read_file(path: &Path) -> Result<Vec<u8>> {
    use std::io::Read;
    let metadata = fs::symlink_metadata(path).map_err(|_| bad_config())?;
    if !metadata.is_file() || metadata.file_type().is_symlink() || metadata.len() > FILE_LIMIT {
        return Err(bad_config());
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .map_err(|_| bad_config())?
        .take(FILE_LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| bad_config())?;
    if bytes.len() as u64 > FILE_LIMIT {
        return Err(bad_config());
    }
    Ok(bytes)
}

fn jsonc(bytes: &[u8]) -> Result<Vec<u8>> {
    std::str::from_utf8(bytes).map_err(|_| bad_config())?;
    let mut out = bytes.to_vec();
    let mut i = 0;
    if bytes.starts_with(&[0xef, 0xbb, 0xbf]) {
        out[..3].fill(b' ');
        i = 3;
    }
    let mut commas = Vec::new();
    let mut previous = None;
    while i < bytes.len() {
        match bytes[i] {
            b'"' => {
                i = after_string(bytes, i)?;
                previous = Some(b'"');
                continue;
            }
            b'/' if bytes.get(i + 1) == Some(&b'/') => {
                let end = bytes[i..]
                    .iter()
                    .position(|b| *b == b'\r' || *b == b'\n')
                    .map_or(bytes.len(), |offset| i + offset);
                out[i..end].fill(b' ');
                i = end;
                continue;
            }
            b'/' if bytes.get(i + 1) == Some(&b'*') => {
                let end = bytes[i + 2..]
                    .windows(2)
                    .position(|p| p == b"*/")
                    .map(|offset| i + offset + 4)
                    .ok_or_else(bad_config)?;
                for byte in &mut out[i..end] {
                    if *byte != b'\r' && *byte != b'\n' {
                        *byte = b' ';
                    }
                }
                i = end;
                continue;
            }
            b'}' | b']' if previous == Some(b',') => {
                if let Some(comma) = commas.last() {
                    out[*comma] = b' ';
                }
            }
            b',' => commas.push(i),
            _ => {}
        }
        if !bytes[i].is_ascii_whitespace() {
            previous = Some(bytes[i]);
        }
        i += 1;
    }
    Ok(out)
}

fn after_string(bytes: &[u8], first_quote: usize) -> Result<usize> {
    let mut i = first_quote + 1;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 2,
            b'"' => return Ok(i + 1),
            _ => i += 1,
        }
    }
    Err(bad_config())
}

pub(super) fn parse_config(bytes: &[u8]) -> Result<Value> {
    let clean = jsonc(bytes)?;
    let value = serde_json::from_slice(&clean).map_err(|_| bad_config())?;
    let mut objects = Vec::new();
    let mut index = 0;
    while index < clean.len() {
        match clean[index] {
            b'{' => objects.push(Some(BTreeSet::new())),
            b'[' => objects.push(None),
            b'}' | b']' => {
                objects.pop();
            }
            b'"' => {
                let end = after_string(&clean, index)?;
                if clean[end..].iter().find(|byte| !byte.is_ascii_whitespace()) == Some(&b':') {
                    let key: String =
                        serde_json::from_slice(&clean[index..end]).map_err(|_| bad_config())?;
                    let keys = objects
                        .last_mut()
                        .and_then(Option::as_mut)
                        .ok_or_else(bad_config)?;
                    if !keys.insert(key.to_ascii_lowercase()) {
                        return Err(bad_config());
                    }
                }
                index = end;
                continue;
            }
            _ => {}
        }
        index += 1;
    }
    Ok(value)
}

// The cleaned JSON has the same byte positions as the original JSONC.
fn object_member(json: &[u8], object: usize, key: &str) -> Result<Option<std::ops::Range<usize>>> {
    if json.get(object) != Some(&b'{') {
        return Err(bad_config());
    }
    let mut index = object + 1;
    while let Some(byte) = json.get(index) {
        if byte.is_ascii_whitespace() || *byte == b',' {
            index += 1;
            continue;
        }
        if *byte == b'}' {
            return Ok(None);
        }
        let end = after_string(json, index)?;
        let name: String = serde_json::from_slice(&json[index..end]).map_err(|_| bad_config())?;
        let colon = end
            + json[end..]
                .iter()
                .position(|byte| !byte.is_ascii_whitespace())
                .ok_or_else(bad_config)?;
        if json[colon] != b':' {
            return Err(bad_config());
        }
        let start = colon
            + 1
            + json[colon + 1..]
                .iter()
                .position(|byte| !byte.is_ascii_whitespace())
                .ok_or_else(bad_config)?;
        index = start;
        let mut depth = 0;
        while let Some(byte) = json.get(index) {
            match byte {
                b'"' => {
                    index = after_string(json, index)?;
                    continue;
                }
                b',' | b'}' if depth == 0 => break,
                b'{' | b'[' => depth += 1,
                b'}' | b']' => depth -= 1,
                _ => {}
            }
            index += 1;
        }
        if name == key {
            let end = start
                + json[start..index]
                    .iter()
                    .rposition(|byte| !byte.is_ascii_whitespace())
                    .ok_or_else(bad_config)?
                + 1;
            return Ok(Some(start..end));
        }
    }
    Err(bad_config())
}

// A new VS instance may prefer a cached target over ActiveDebugProfile.
// Only the leased, reversible launchSettings copy is narrowed.
pub(super) fn isolate_launch_profile(mut armed: Vec<u8>, name: &str) -> Result<Vec<u8>> {
    let clean = jsonc(&armed)?;
    let object = clean
        .iter()
        .position(|b| !b.is_ascii_whitespace())
        .ok_or_else(bad_config)?;
    let profiles = object_member(&clean, object, "profiles")?.ok_or_else(bad_config)?;
    let selected = object_member(&clean, profiles.start, name)?.ok_or_else(bad_config)?;
    let mut expected = parse_config(&armed)?;
    let entries = expected["profiles"]
        .as_object_mut()
        .ok_or_else(bad_config)?;
    if entries
        .keys()
        .filter(|key| key.eq_ignore_ascii_case(name))
        .count()
        != 1
        || entries
            .get(name)
            .and_then(|v| v.get("commandName"))
            .and_then(Value::as_str)
            != Some("Project")
    {
        return Err(bad_config());
    }
    entries.retain(|key, _| key == name);
    let mut only = vec![b'{'];
    serde_json::to_writer(&mut only, name).map_err(|_| bad_config())?;
    only.push(b':');
    only.extend_from_slice(&armed[selected]);
    only.push(b'}');
    armed.splice(profiles, only);
    if parse_config(&armed)? != expected {
        return Err(bad_config());
    }
    Ok(armed)
}

pub(super) fn edit_launch_probe(
    original: &[u8],
    profile_name: &str,
    assembly: &str,
    target: &str,
    spec: &str,
    disable_hot_reload: bool,
) -> Result<Vec<u8>> {
    if assembly.contains(';') {
        return Err(bad_config());
    }
    let clean = jsonc(original)?;
    let mut expected = parse_config(original)?;
    let env = expected
        .pointer_mut("/profiles")
        .and_then(|profiles| profiles.get_mut(profile_name))
        .and_then(|profile| profile.get_mut("environmentVariables"))
        .and_then(Value::as_object_mut)
        .filter(|vars| !vars.is_empty())
        .ok_or_else(bad_config)?;
    let object = clean
        .iter()
        .position(|byte| !byte.is_ascii_whitespace())
        .ok_or_else(bad_config)?;
    let profiles = object_member(&clean, object, "profiles")?.ok_or_else(bad_config)?;
    let profile = object_member(&clean, profiles.start, profile_name)?.ok_or_else(bad_config)?;
    let environment =
        object_member(&clean, profile.start, "environmentVariables")?.ok_or_else(bad_config)?;
    let mut additions = serde_json::Map::new();
    let mut edits = Vec::new();
    let hook_key = env
        .keys()
        .find(|key| key.eq_ignore_ascii_case("DOTNET_STARTUP_HOOKS"))
        .cloned();
    if let Some(key) = hook_key {
        let prior = env[&key].as_str().ok_or_else(bad_config)?;
        let hooks = if prior.trim().is_empty() {
            assembly.to_owned()
        } else {
            format!("{prior};{assembly}")
        };
        let old = object_member(&clean, environment.start, &key)?.ok_or_else(bad_config)?;
        edits.push((old, serde_json::to_vec(&hooks).map_err(|_| bad_config())?));
        env.insert(key, hooks.into());
    } else {
        additions.insert("DOTNET_STARTUP_HOOKS".into(), assembly.into());
    }
    for (key, value) in [
        ("SMOM_TEST_STARTUP_TARGET", target),
        ("SMOM_TEST_STARTUP_SPEC", spec),
    ] {
        if env.keys().any(|name| name.eq_ignore_ascii_case(key)) {
            return Err(bad_config());
        }
        additions.insert(key.into(), value.into());
    }
    let members = serde_json::to_vec(&additions).map_err(|_| bad_config())?;
    let first = environment.start + 1;
    edits.push((
        first..first,
        members[1..members.len() - 1]
            .iter()
            .copied()
            .chain(*b",")
            .collect::<Vec<_>>(),
    ));
    env.extend(additions);
    // Prevent VS from opening the default browser with an unrelated login.
    // This edit is covered by the same rollback as the startup hook.
    let settings = expected["profiles"][profile_name]
        .as_object_mut()
        .ok_or_else(bad_config)?;
    let mut insert = Vec::new();
    for key in ["launchBrowser", "hotReloadEnabled"] {
        if key == "hotReloadEnabled" && !disable_hot_reload {
            continue;
        }
        let mut names = settings
            .keys()
            .filter(|name| name.eq_ignore_ascii_case(key));
        let configured = names.next().cloned();
        if names.next().is_some() {
            return Err(bad_config());
        }
        if let Some(name) = configured {
            let value = object_member(&clean, profile.start, &name)?.ok_or_else(bad_config)?;
            edits.push((value, b"false".to_vec()));
            settings.insert(name, Value::Bool(false));
        } else {
            insert.extend_from_slice(format!(r#""{key}":false,"#).as_bytes());
            settings.insert(key.into(), Value::Bool(false));
        }
    }
    if !insert.is_empty() {
        let index = profile.start + 1;
        edits.push((index..index, insert));
    }
    let mut edited = original.to_vec();
    edits.sort_by_key(|(range, _)| std::cmp::Reverse(range.start));
    for (range, replacement) in edits {
        edited.splice(range, replacement);
    }
    if parse_config(&edited)? != expected {
        return Err(bad_config());
    }
    Ok(edited)
}

pub(super) fn launch_probe_referenced(bytes: &[u8], assembly: &str) -> Result<bool> {
    let config = parse_config(bytes)?;
    let profiles = config["profiles"].as_object().ok_or_else(bad_config)?;
    Ok(profiles
        .values()
        .filter_map(|profile| profile["environmentVariables"].as_object())
        .any(|environment| {
            environment.iter().any(|(key, value)| {
                key.eq_ignore_ascii_case("DOTNET_STARTUP_HOOKS")
                    && value.as_str().is_none_or(|hooks| {
                        hooks.split(';').any(|hook| {
                            hook.trim().trim_matches('"').eq_ignore_ascii_case(assembly)
                        })
                    })
            })
        }))
}

fn edit_web_config(bytes: &[u8], mode: WebMode, endpoint: Option<&Url>) -> Result<Option<Vec<u8>>> {
    let clean = jsonc(bytes)?;
    let original = parse_config(&clean)?;
    let mode = match mode {
        WebMode::Local => "Local",
        WebMode::Remote => "Remote",
    };
    let url = endpoint.map(Url::as_str);
    let mut required = BTreeMap::from([("DataPortal.Mode", (mode, None))]);
    if let Some(url) = url {
        required.insert("DataPortal.Url", (url, None));
    }
    let mut i = 0;
    let mut depth = 0;
    while i < clean.len() {
        match clean[i] {
            b'{' | b'[' => depth += 1,
            b'}' | b']' => depth -= 1,
            b'"' => {
                let end = after_string(&clean, i)?;
                if depth == 1 {
                    let name: String =
                        serde_json::from_slice(&clean[i..end]).map_err(|_| bad_config())?;
                    let mut next = end;
                    while clean.get(next).is_some_and(u8::is_ascii_whitespace) {
                        next += 1;
                    }
                    if clean.get(next) == Some(&b':') {
                        if let Some((_, (_, range))) = required
                            .iter_mut()
                            .find(|(key, _)| name.eq_ignore_ascii_case(key))
                        {
                            if range.is_some() {
                                return Err(bad_config());
                            }
                            next += 1;
                            while clean.get(next).is_some_and(u8::is_ascii_whitespace) {
                                next += 1;
                            }
                            if clean.get(next) != Some(&b'"') {
                                return Err(bad_config());
                            }
                            *range = Some((next..after_string(&clean, next)?, name));
                        }
                    }
                }
                i = end;
                continue;
            }
            _ => {}
        }
        i += 1;
    }
    let mut edits = Vec::new();
    let mut expected = original.clone();
    for (value, range) in required.into_values() {
        let (range, name) = range.ok_or_else(bad_config)?;
        if original.get(&name).and_then(Value::as_str) != Some(value) {
            expected[&name] = value.into();
            edits.push((range, serde_json::to_vec(value).map_err(|_| bad_config())?));
        }
    }
    if edits.is_empty() {
        return Ok(None);
    }
    edits.sort_by_key(|(range, _)| std::cmp::Reverse(range.start));
    let mut edited = bytes.to_vec();
    for (range, value) in edits {
        edited.splice(range, value);
    }
    if parse_config(&edited)? != expected {
        return Err(bad_config());
    }
    Ok(Some(edited))
}

fn collect_sql(
    document: &Value,
    component: &str,
    all: &mut Vec<(String, String, bool)>,
) -> Result<()> {
    let connections = document
        .get("ConnectionStrings@Section")
        .and_then(Value::as_object)
        .filter(|items| !items.is_empty())
        .ok_or_else(unverified)?;
    let mut aliases = BTreeSet::new();
    for (key, item) in connections {
        if item.get("Enabled").and_then(Value::as_bool) == Some(false) {
            continue;
        }
        let name = item
            .get("Name")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty() && s.len() <= 100 && !s.chars().any(char::is_control))
            .ok_or_else(unverified)?;
        if !name.eq_ignore_ascii_case(key) || !aliases.insert(name.to_ascii_lowercase()) {
            return Err(unverified());
        }
        let provider = item
            .get("ProviderName")
            .and_then(Value::as_str)
            .ok_or_else(unverified)?;
        let oracle = [
            "Oracle.ManagedDataAccess.Client",
            "Oracle.DataAccess.Client",
            "System.Data.OracleClient",
            "Oracle",
        ]
        .iter()
        .any(|known| provider.trim().eq_ignore_ascii_case(known));
        if !oracle
            && !["System.Data.SqlClient", "Microsoft.Data.SqlClient"]
                .iter()
                .any(|known| provider.trim().eq_ignore_ascii_case(known))
        {
            return Err(failure(
                "UnsupportedDatabaseType",
                &format!("连接别名 {component}/{name} 的数据库驱动未受支持"),
            ));
        }
        let connection = item
            .get("ConnectionString")
            .and_then(Value::as_str)
            .ok_or_else(unverified)?;
        all.push((format!("{component}/{name}"), connection.into(), oracle));
    }
    if aliases.is_empty() {
        return Err(unverified());
    }
    Ok(())
}

fn verify_databases(
    app: &AppHandle,
    connectors: &[run::SnapshotConnector],
    database: Option<&Database>,
    bindings: &[(String, String, bool)],
) -> Result<Vec<VerifiedDatabase>> {
    let target = database
        .filter(|db| db.environment == DatabaseEnvironment::Test)
        .ok_or_else(unverified)?;
    let oracle: Vec<_> = bindings.iter().map(|entry| entry.2).collect();
    let strings = bindings
        .iter()
        .map(|(_, connection, _)| connection)
        .collect::<Vec<_>>();
    let reply: SqlReply = if strings.is_empty() {
        SqlReply { bindings: vec![] }
    } else {
        helper::call(
            app,
            "parseSql",
            &json!({"connections":strings, "oracle":oracle}),
            SHORT,
        )?
    };
    if reply.bindings.len() != bindings.len() || bindings.is_empty() {
        return Err(unverified());
    }
    let mut groups = BTreeMap::<(&str, &str), Vec<(&str, SqlBinding, bool, Option<&str>)>>::new();
    for ((alias, _, oracle), binding) in bindings.iter().zip(reply.bindings) {
        let binding = binding.ok_or_else(|| {
            failure(
                "DatabaseIdentityUnverified",
                &format!("无法解析数据库连接别名 {alias}"),
            )
        })?;
        let mut matches = target
            .alias_targets
            .iter()
            .filter(|entry| entry.alias.trim().eq_ignore_ascii_case(alias));
        let mapping = matches.next();
        if matches.next().is_some() {
            return Err(unverified());
        }
        let connector = mapping
            .and_then(|entry| entry.connector_id.as_deref())
            .filter(|id| !id.is_empty())
            .unwrap_or(&target.connector_id);
        let project = mapping.map_or(target.project.as_str(), |entry| entry.project.trim());
        if connector.is_empty() || project.trim().is_empty() {
            return Err(unverified());
        }
        let saved_type = match mapping {
            Some(entry) => entry.database_type.as_deref(),
            None => Some(target.database_type.as_str()),
        };
        groups
            .entry((connector, project))
            .or_default()
            .push((alias, binding, *oracle, saved_type));
    }
    if groups.len() > 8 {
        return Err(unverified());
    }
    let mut databases = Vec::new();
    let mut unconfirmed = Vec::new();
    let mut cache = BTreeMap::new();
    for ((id, project), group) in groups {
        let connector = connectors
            .iter()
            .find(|c| c.item.id == id)
            .ok_or_else(|| run::error("ConnectorUnavailable"))?;
        let group_aliases: BTreeSet<String> = group
            .iter()
            .map(|(alias, ..)| (*alias).to_owned())
            .collect();
        let (session, identity, database_type) = tauri::async_runtime::block_on(async {
            let (shared, projects) = session_catalog(&mut cache, connector)
                .await
                .map_err(|e| database_context(e, project, &group_aliases, "身份核验"))?;
            let mut guard = shared.lock().await;
            let session = guard.as_mut().ok_or_else(|| {
                database_context(
                    run::error("ConnectorUnavailable"),
                    project,
                    &group_aliases,
                    "身份核验",
                )
            })?;
            let actual = projects
                .iter()
                .find(|p| p.name.eq_ignore_ascii_case(project))
                .ok_or_else(|| {
                    failure(
                        "DatabaseIdentityUnverified",
                        &format!("MCP 未列出测试项目 {project}，请重新选择数据库项目"),
                    )
                })?;
            for (alias, _, oracle, saved_type) in &group {
                verify_provider(alias, *oracle, *saved_type, &actual.database_type)?;
            }
            let identity = session
                .query(
                    &mut Some(connector),
                    project,
                    "测试",
                    &actual.database_type,
                    false,
                    None,
                )
                .await
                .map_err(|e| database_context(e, &actual.name, &group_aliases, "身份核验"))?
                .identity;
            drop(guard);
            Ok::<_, TestEnvError>((shared, identity, actual.database_type.clone()))
        })?;
        let mut aliases = BTreeSet::new();
        for (alias, binding, _, _) in group {
            if binding_matches(&binding, &identity) {
                aliases.insert(alias.into());
            } else {
                unconfirmed.push(format!(
                    "{alias}（连接器返回 {} / {}）",
                    identity.instance, identity.database
                ));
            }
        }
        databases.push(VerifiedDatabase {
            target: Database {
                connector_id: id.into(),
                project: project.into(),
                database_type,
                ..target.clone()
            },
            connector: connector.clone(),
            session,
            identity,
            aliases,
            oracle_job_candidate: false,
        });
    }
    if !unconfirmed.is_empty() {
        return Err(failure(
            "DatabaseIdentityUnverified",
            &format!("尚未核实数据库别名 {}", unconfirmed.join("、")),
        ));
    }
    mark_oracle_jobs(target, &mut databases);
    Ok(databases)
}

fn verify_provider(alias: &str, oracle: bool, saved: Option<&str>, actual: &str) -> Result<()> {
    let expected = if oracle { "Oracle" } else { "SqlServer" };
    if !actual.eq_ignore_ascii_case(expected)
        || saved
            .is_some_and(|ty| !ty.is_empty() && !ty.replace(' ', "").eq_ignore_ascii_case(actual))
    {
        return Err(failure(
            "UnsupportedDatabaseType",
            &format!(
                "{alias} 的本机驱动为 {expected}，请核对 MCP 数据库类型 {actual} 及已保存的映射"
            ),
        ));
    }
    Ok(())
}

fn binding_matches(binding: &SqlBinding, identity: &DatabaseIdentity) -> bool {
    if !binding
        .database
        .trim()
        .eq_ignore_ascii_case(&identity.database)
    {
        return false;
    }
    let data = binding.data_source.trim();
    if let Some(expected) = &identity.oracle_source_hash {
        use sha2::{Digest, Sha256};
        let data = data.strip_prefix("//").unwrap_or(data);
        if data.is_empty() || !data.is_ascii() || (!data.starts_with('(') && !data.contains('/')) {
            return false;
        }
        let normalized = if data.starts_with('(') {
            data.split_whitespace().collect::<String>()
        } else {
            data.to_owned()
        };
        return format!(
            "{:X}",
            Sha256::digest(normalized.to_ascii_uppercase().as_bytes())
        ) == *expected;
    }
    let data = if data
        .get(..4)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("tcp:"))
    {
        &data[4..]
    } else {
        data
    };
    let (server, explicit_port) = if let Some((host, port)) = data.rsplit_once(',') {
        let Ok(port) = port.trim().parse::<u16>() else {
            return false;
        };
        (host.trim(), Some(port))
    } else {
        (data, None)
    };
    let (host, instance) = server
        .split_once('\\')
        .map_or((server, None), |(host, instance)| (host, Some(instance)));
    let (reported_host, reported_instance) = identity
        .instance
        .split_once('\\')
        .map_or((identity.instance.as_str(), None), |(host, instance)| {
            (host, Some(instance))
        });
    let ip = host.trim_matches(['[', ']']).parse::<IpAddr>().ok();
    let matches_host = ip.map_or_else(
        || host.eq_ignore_ascii_case(reported_host),
        |ip| identity.address == Some(ip),
    );
    let matches_instance = match (instance, reported_instance) {
        (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
        (None, None) => true,
        (None, Some(_)) => explicit_port.is_some(),
        (Some(_), None) => false,
    };
    let port = explicit_port.or_else(|| instance.is_none().then_some(1433));
    matches_host && matches_instance && port.is_none_or(|port| identity.port == Some(port))
}

fn is_hangfire_store(database: &str, aliases: &BTreeSet<String>) -> bool {
    database.eq_ignore_ascii_case("MES_HANGFIRE")
        && !aliases.is_empty()
        && aliases.iter().all(|alias| {
            alias
                .rsplit_once('/')
                .is_some_and(|(_, name)| name.eq_ignore_ascii_case("hangfire"))
        })
}

fn job_aliases(aliases: &BTreeSet<String>) -> bool {
    !aliases.is_empty()
        && aliases.iter().all(|a| {
            a.split_once('/').is_some_and(|(component, name)| {
                !component.is_empty() && name.eq_ignore_ascii_case("hangfire")
            })
        })
}

fn mark_oracle_jobs(target: &Database, groups: &mut [VerifiedDatabase]) {
    let primary = |d: &VerifiedDatabase| {
        d.target.connector_id == target.connector_id
            && d.target
                .project
                .trim()
                .eq_ignore_ascii_case(target.project.trim())
    };
    let has_primary = groups.iter().any(primary);
    for i in 0..groups.len() {
        let d = &groups[i];
        let eligible = has_primary
            && d.identity.oracle_source_hash.is_some()
            && job_aliases(&d.aliases)
            && !groups.iter().any(|other| {
                (primary(other) || !job_aliases(&other.aliases))
                    && other
                        .identity
                        .database
                        .eq_ignore_ascii_case(&d.identity.database)
            });
        groups[i].oracle_job_candidate = eligible;
    }
}

impl VerifiedDatabase {
    fn hangfire_identity_check(&self) -> RunCheck {
        let reason = if self.oracle_job_candidate {
            "独立调度库身份已核验，未发现许可对象"
        } else {
            "调度库身份已核验 · 授权计数不适用"
        };
        result_check(
            None,
            "HangfireDatabaseIdentity",
            Some("database"),
            Ok(format!(
                "{} / {} · {} · 别名 {}",
                self.identity.instance,
                self.identity.database,
                reason,
                self.aliases
                    .iter()
                    .map(String::as_str)
                    .collect::<Vec<_>>()
                    .join("、"),
            )),
        )
    }

    pub fn sample(&mut self, baseline: bool) -> Result<RunCheck> {
        let count_license = self.identity.oracle_source_hash.is_some()
            || !is_hangfire_store(&self.identity.database, &self.aliases);
        if baseline && !count_license {
            return Ok(self.hangfire_identity_check());
        }
        let stage = if count_license {
            "许可检查"
        } else {
            "身份核验"
        };
        let checked = tauri::async_runtime::block_on(async {
            let mut retry = Some(&self.connector);
            let mut slot = self.session.lock().await;
            if slot.is_none() {
                let mut session = Session::open(&self.connector).await.map_err(|e| {
                    database_context(e, &self.target.project, &self.aliases, "身份核验")
                })?;
                let current = session
                    .query(
                        &mut retry,
                        &self.target.project,
                        "测试",
                        &self.target.database_type,
                        false,
                        Some(&self.identity),
                    )
                    .await
                    .map_err(|e| {
                        database_context(e, &self.target.project, &self.aliases, "身份核验")
                    })?;
                if current.identity != self.identity {
                    return Err(database_context(
                        unverified(),
                        &self.target.project,
                        &self.aliases,
                        "身份核验",
                    ));
                }
                *slot = Some(session);
            }
            let result: Result<Option<super::connector::DatabaseReading>> = async {
                let session = slot.as_mut().ok_or_else(|| {
                    database_context(unverified(), &self.target.project, &self.aliases, "身份核验")
                })?;
                if self.oracle_job_candidate {
                    let present = session
                        .license_present(&mut retry, &self.target.project, &self.identity)
                        .await
                        .map_err(|e| {
                            database_context(
                                e,
                                &self.target.project,
                                &self.aliases,
                                "许可对象探测",
                            )
                        })?;
                    if !present {
                        return Ok(None);
                    }
                }
                let reading = session
                    .query(
                        &mut retry,
                        &self.target.project,
                        "测试",
                        &self.target.database_type,
                        count_license,
                        Some(&self.identity),
                    )
                    .await
                    .map_err(|e| database_context(e, &self.target.project, &self.aliases, stage))?;
                if reading.identity != self.identity {
                    return Err(database_context(
                        unverified(),
                        &self.target.project,
                        &self.aliases,
                        stage,
                    ));
                }
                Ok(Some(reading))
            }
            .await;
            if result.is_err() {
                *slot = None;
            }
            result
        });
        let reading = match checked? {
            Some(reading) => reading,
            None => return Ok(self.hangfire_identity_check()),
        };
        if !count_license {
            return Ok(self.hangfire_identity_check());
        }
        if reading.count != Some(0) {
            let code = if baseline {
                "LicenseBaselineNotClean"
            } else {
                "LicenseChanged"
            };
            return Err(failure(
                code,
                &format!(
                    "{} / {}，未授权计数 {}",
                    self.identity.instance,
                    self.identity.database,
                    reading.count.unwrap_or_default()
                ),
            ));
        }
        let phase = if baseline {
            "LicenseBaseline"
        } else {
            "LicenseObservation"
        };
        Ok(result_check(
            None,
            phase,
            Some("database"),
            Ok(format!(
                "{} / {} · 计数 0 · 连接器版本 {} · 别名 {}",
                self.identity.instance,
                self.identity.database,
                self.connector.item.version,
                self.aliases
                    .iter()
                    .map(String::as_str)
                    .collect::<Vec<_>>()
                    .join("、"),
            )),
        ))
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct LocalDebugger {
    vs_pid: u32,
    vs_created: String,
    host_pid: u32,
    host_created: String,
}

fn matching_debugger(listener: &Listener, debuggers: &[LocalDebugger]) -> Result<(u32, i64)> {
    let unverified = || run::error("LocalApiVsUnverified");
    let [debugger] = debuggers else {
        return Err(unverified());
    };
    if debugger.host_pid != listener.pid
        || debugger.host_created != listener.created
        || debugger.vs_pid == 0
        || debugger.vs_pid == listener.pid
    {
        return Err(unverified());
    }
    let created = filetime(&debugger.vs_created).ok_or_else(unverified)?;
    Ok((debugger.vs_pid, created))
}

fn inspect_local_debugger(app: &AppHandle, listener: &Listener) -> Result<(u32, i64)> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Reply {
        debuggers: Vec<LocalDebugger>,
    }

    let reply: Reply = helper::call(
        app,
        "inspectLocalDebugger",
        &json!({ "pid": listener.pid, "created": listener.created }),
        SHORT,
    )
    .map_err(|_| run::error("LocalApiVsUnverified"))?;
    matching_debugger(listener, &reply.debuggers)
}

fn backend_database<'a>(
    databases: &'a [VerifiedDatabase],
    name: &str,
) -> Result<&'a VerifiedDatabase> {
    let alias = format!("{name}/master");
    databases
        .iter()
        .find(|db| {
            db.aliases
                .iter()
                .any(|value| value.eq_ignore_ascii_case(&alias))
        })
        .ok_or_else(unverified)
}

pub(super) fn execute_endpoint(raw: &str) -> Result<Url> {
    let mut url = Url::parse(&config_profile::public_endpoint(raw)?).map_err(|_| unverified())?;
    if url.path() != "/" && !url.path().eq_ignore_ascii_case(EXECUTE_PATH) {
        return Err(unverified());
    }
    url.set_path(EXECUTE_PATH);
    Ok(url)
}

pub(super) fn shared_test_api(endpoint: &Url) -> Result<bool> {
    if local(endpoint) {
        return Ok(false);
    }
    match endpoint.origin().ascii_serialization().as_str() {
        "http://10.2.200.50:8030" => Ok(true),
        "http://10.2.200.46:8035" => Err(failure(
            "ProductionApi",
            "该地址是中恒正式环境，不能启动测试",
        )),
        _ => Err(failure(
            "UnknownApiEnvironment",
            "远程 API 未确认环境，请选择共享测试地址",
        )),
    }
}

fn remote_login_allowed(target: &Url, external: Option<&ExternalApi>) -> bool {
    if !local(target) || target.path() != EXECUTE_PATH {
        return false;
    }
    // Only runApi derives its target from the selected host before it starts.
    let Some(api) = external else {
        return true;
    };
    api.endpoint == *target
        && matches!(api.evidence, Some(EvidenceSource::LocalConfig { .. }))
        && api.config_hash.is_some()
        && api.debug_target().is_some()
        && api
            .listener
            .as_ref()
            .is_some_and(|l| Some(l.port) == target.port_or_known_default())
}

fn api_config_hash(first: &Listener, path: &str) -> Result<String> {
    let install = first
        .path
        .as_deref()
        .and_then(Path::parent)
        .ok_or_else(unverified)?;
    let directory = Path::new(path).parent().ok_or_else(unverified)?;
    if workspace::physical_key(install, false).map_err(|_| unverified())?
        != workspace::physical_key(directory, false).map_err(|_| unverified())?
    {
        return Err(unverified());
    }
    let path = Path::new(path);
    let (_, log_time) = mutation::snapshot_file(&install.join("logs/Host.log"))
        .map_err(|_| unverified())?
        .ok_or_else(unverified)?;
    let (config, config_time) = mutation::snapshot_file(path)
        .map_err(|_| unverified())?
        .ok_or_else(unverified)?;
    let created = filetime(&first.created).ok_or_else(unverified)?;
    if log_time < created || config_time > created {
        return Err(unverified());
    }
    let log = read_file(&install.join("logs/Host.log")).map_err(|_| unverified())?;
    let environment = String::from_utf8_lossy(&log)
        .lines()
        .rev()
        .find_map(|line| {
            let (_, declaration) = line.split_once("宿主环境:")?;
            declaration
                .split_once(" urls:")
                .map(|(environment, _)| environment.to_owned())
        })
        .ok_or_else(unverified)?;
    let chosen = if environment == "Production" {
        "appsettings.json".into()
    } else {
        format!(
            "appsettings.{}.json",
            scan::single_path_segment(&environment).ok_or_else(unverified)?
        )
    };
    if !path
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case(&chosen))
    {
        return Err(unverified());
    }
    Ok(mutation::hash(&config))
}

fn external_api(app: &AppHandle, backend: &Backend) -> Result<ExternalApi> {
    let endpoint = execute_endpoint(backend.url.as_deref().ok_or_else(unverified)?)?;
    if shared_test_api(&endpoint)? {
        return Ok(ExternalApi {
            endpoint,
            evidence: None,
            listener: None,
            config_hash: None,
            debugger: None,
        });
    }
    let evidence = backend.evidence_source.clone().ok_or_else(unverified)?;
    let (listener, config_hash, debugger) = match &evidence {
        EvidenceSource::LocalConfig { path } if local(&endpoint) => {
            let port = endpoint.port_or_known_default().ok_or_else(unverified)?;
            let found = listeners(app, &[port])?;
            let first = found.first().ok_or_else(unverified)?;
            if found
                .iter()
                .any(|l| l.pid != first.pid || l.created != first.created)
            {
                return Err(unverified());
            }
            let debugger = inspect_local_debugger(app, first)?;
            let hash = api_config_hash(first, path)?;
            (Some(first.clone()), Some(hash), Some(debugger))
        }
        _ => return Err(unverified()),
    };
    Ok(ExternalApi {
        endpoint,
        evidence: Some(evidence),
        listener,
        config_hash,
        debugger,
    })
}

impl ExternalApi {
    fn shares_endpoint(&self, peer: Option<&Self>) -> Result<bool> {
        let Some(peer) = peer.filter(|peer| peer.endpoint == self.endpoint) else {
            return Ok(false);
        };
        if peer.evidence != self.evidence
            || peer.listener != self.listener
            || peer.debugger != self.debugger
            || peer.config_hash != self.config_hash
        {
            return Err(unverified());
        }
        Ok(true)
    }

    pub(super) fn debug_target(&self) -> Option<ExternalDebugTarget> {
        let listener = self.listener.as_ref()?;
        Some(ExternalDebugTarget {
            vs: self.debugger?,
            host: (listener.pid, filetime(&listener.created)?),
        })
    }

    fn verify(&self, app: &AppHandle) -> Result<()> {
        if let Some(previous) = &self.listener {
            let current = listeners(app, &[previous.port])?;
            if current.is_empty()
                || current
                    .iter()
                    .any(|l| l.pid != previous.pid || l.created != previous.created)
            {
                return Err(unverified());
            }
            if Some(inspect_local_debugger(app, previous)?) != self.debugger {
                return Err(run::error("LocalApiVsUnverified"));
            }
        }
        if let Some(EvidenceSource::LocalConfig { path }) = &self.evidence {
            let expected = self.config_hash.as_deref().ok_or_else(unverified)?;
            if mutation::hash(&read_file(Path::new(path)).map_err(|_| unverified())?) != expected {
                return Err(unverified());
            }
        }
        tauri::async_runtime::block_on(async {
            let http = reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(SHORT)
                .no_proxy()
                .build()
                .map_err(|_| unverified())?;
            let status = http
                .get(self.endpoint.clone())
                .send()
                .await
                .map_err(|_| unverified())?
                .status();
            if !(status.is_success() || status.as_u16() == 405) {
                return Err(unverified());
            }
            Ok(())
        })
    }
}

impl Plan {
    pub(super) fn client_signature(&self) -> Value {
        let external = |api: &ExternalApi| {
            json!([
                api.endpoint,
                api.evidence,
                api.listener,
                api.config_hash,
                api.debugger
            ])
        };
        let databases = self
            .databases
            .iter()
            .map(|db| {
                json!([
                    db.connector.item.id,
                    db.connector.item.version,
                    db.target.project,
                    db.target.environment,
                    db.identity.instance,
                    db.identity.oracle_source_hash,
                    db.target.database_type,
                    db.identity.database,
                    db.identity.address,
                    db.identity.port,
                    db.aliases
                ])
            })
            .collect::<Vec<_>>();
        json!({"pda":self.pda.as_ref().map(|p|p.signature()),"pdaLogin":self.pda_login,"webLogin":self.web_login,
            "webBackend":self.external.as_ref().map(external),"pdaBackend":self.pda_external.as_ref().map(external),"databases":databases})
    }

    pub(super) fn verify_external(&self, app: &AppHandle) -> Result<()> {
        for (name, api) in [
            ("WebClientBackend", self.external.as_ref()),
            ("PdaBackend", self.pda_external.as_ref()),
        ] {
            if let Some(api) = api {
                if api.evidence.is_some() {
                    backend_database(&self.databases, name)?;
                }
                api.verify(app)?;
            }
        }
        Ok(())
    }

    pub(super) fn observations(&mut self) -> impl Iterator<Item = Result<RunCheck>> + '_ {
        self.databases
            .iter_mut()
            .map(|database| database.sample(false))
    }
}

pub(super) async fn http_get(
    client: &reqwest::Client,
    url: &str,
    status: u16,
    read_body: bool,
) -> Result<Vec<u8>> {
    let mut response = client.get(url).send().await.map_err(|err| {
        if err.is_redirect() {
            failure(
                "HostRedirectRejected",
                "探测遇到跨源、无效或过多的重定向，已拒绝继续",
            )
        } else if err.is_timeout() {
            failure(
                "HostProbeFailed",
                "等待宿主响应超时，请检查 WebClient 的 Error.log 和数据库响应时间",
            )
        } else {
            failure(
                "HostProbeFailed",
                "无法连接到本机宿主，请检查监听端口和调试输出",
            )
        }
    })?;
    if response.status().as_u16() != status {
        return Err(failure(
            "HostProbeFailed",
            &format!(
                "宿主返回 HTTP {}，预期 HTTP {status}",
                response.status().as_u16()
            ),
        ));
    }
    if !read_body {
        return Ok(Vec::new());
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| run::error("HostProbeFailed"))?
    {
        if bytes.len() + chunk.len() > 1024 * 1024 {
            return Err(failure(
                "HostProbeFailed",
                "探测页超过 1 MiB，无法确认登录表单",
            ));
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

pub(super) struct ApiSite {
    pub base: Url,
    pub existing: Option<Backend>,
    host: Option<Host>,
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) struct ApiOwner {
    pub ip: IpAddr,
    pub run_id: Option<String>,
    pid: u32,
    created: String,
    hash: String,
}

// One project launch profile has one ordered set of listening endpoints.
// Serialize before reading launchSettings, which is temporarily armed during startup.
pub(super) fn api_key(location: &config_profile::ApiLocation) -> Result<String> {
    use config_profile::ApiLocation;
    match location {
        ApiLocation::Project(common, choice) => {
            let rel = scan::normalized_relative(Path::new(""), Path::new(&choice.project_file))
                .ok_or_else(bad_config)?;
            let project = workspace::physical_key(&Path::new(&common.root).join(rel), false)
                .map_err(|_| unverified())?;
            Ok(format!("{project}|{}", choice.launch_profile))
        }
        ApiLocation::Existing(backend) => backend.url.clone().ok_or_else(unverified),
    }
}

pub(super) fn api_site(
    app: &AppHandle,
    db: &Connection,
    location: config_profile::ApiLocation,
    active: &run::ApiRun,
) -> Result<ApiSite> {
    use config_profile::ApiLocation;
    match location {
        ApiLocation::Project(common, choice) => {
            let own = match active {
                run::ApiRun::Ready(id, ..) | run::ApiRun::Starting(id) => Some(id.as_str()),
                _ => None,
            };
            let msbuild =
                tauri::async_runtime::block_on(crate::cmd_module::file_module::find_msbuild_path())
                    .map_err(|_| bad_build())?;
            let host = resolve_host(
                app,
                db,
                &common,
                &choice,
                Component::WebApiHost,
                &msbuild,
                own,
            )?;
            let base = host.endpoints[0].clone();
            Ok(ApiSite {
                base,
                existing: None,
                host: Some(host),
            })
        }
        ApiLocation::Existing(backend) => {
            let mut base = execute_endpoint(backend.url.as_deref().ok_or_else(unverified)?)?;
            if !local(&base) {
                return Err(unverified());
            }
            base.set_path("/");
            Ok(ApiSite {
                base,
                existing: Some(backend),
                host: None,
            })
        }
    }
}

impl ApiSite {
    // Unmanaged processes have no Ready run proving the test database identity.
    pub fn verify_database(
        &self,
        app: &AppHandle,
        owner: &ApiOwner,
        database: &Database,
        connectors: &[run::SnapshotConnector],
    ) -> Result<()> {
        let path = match (
            &self.host,
            self.existing
                .as_ref()
                .and_then(|b| b.evidence_source.as_ref()),
        ) {
            (Some(host), _) => host.selected.as_path(),
            (None, Some(EvidenceSource::LocalConfig { path })) => Path::new(path),
            _ => return Err(unverified()),
        };
        let bytes = read_file(path)?;
        if mutation::hash(&bytes) != owner.hash {
            return Err(unverified());
        }
        let mut bindings = Vec::new();
        collect_sql(&parse_config(&bytes)?, "WebApiHost", &mut bindings)?;
        verify_databases(app, connectors, Some(database), &bindings)?;
        Ok(())
    }

    pub fn owner(&self, app: &AppHandle, active: &run::ApiRun) -> Result<Option<ApiOwner>> {
        let conflict = super::apihost::host_conflict;
        let port = self.base.port_or_known_default().ok_or_else(conflict)?;
        let ports = self
            .host
            .as_ref()
            .map(|h| {
                h.endpoints
                    .iter()
                    .filter_map(Url::port_or_known_default)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_else(|| vec![port]);
        let found = listeners(app, &ports)?;
        if found.is_empty() && self.host.is_some() && matches!(active, run::ApiRun::Idle) {
            return Ok(None);
        }
        let (first, ip) = found
            .iter()
            .filter(|l| l.port == port)
            .find_map(|l| {
                let ip = match l.address {
                    IpAddr::V4(v) if v.is_unspecified() => {
                        IpAddr::V4(std::net::Ipv4Addr::LOCALHOST)
                    }
                    IpAddr::V6(v) if v.is_unspecified() => {
                        IpAddr::V6(std::net::Ipv6Addr::LOCALHOST)
                    }
                    ip => ip,
                };
                let name = self.base.host_str()?.trim_matches(['[', ']']);
                (ip.is_loopback() && (name == "localhost" || name.parse::<IpAddr>() == Ok(ip)))
                    .then_some((l, ip))
            })
            .ok_or_else(conflict)?;
        if found
            .iter()
            .any(|l| l.pid != first.pid || l.created != first.created)
        {
            return Err(conflict());
        }
        let (run_id, hash) = match (&self.host, active) {
            (Some(host), state) => {
                for (path, hash) in &host.input_hashes {
                    if mutation::hash(&read_file(path)?) != *hash {
                        return Err(conflict());
                    }
                }
                let hash = mutation::hash(&read_file(&host.selected)?);
                if hash != host.source_hash {
                    return Err(conflict());
                }
                let id = match state {
                    run::ApiRun::Ready(id, pid, created, project, endpoint)
                        if *pid == first.pid
                            && *created == first.created
                            && endpoint == self.base.as_str()
                            && workspace::physical_key(Path::new(project), false)
                                .map_err(|_| conflict())?
                                == workspace::physical_key(&host.project, false)
                                    .map_err(|_| conflict())? =>
                    {
                        Some(id.clone())
                    }
                    run::ApiRun::Idle => {
                        let exe = first.path.as_deref().ok_or_else(conflict)?;
                        if workspace::physical_key(exe, false).map_err(|_| conflict())?
                            != workspace::physical_key(&host.target.with_extension("exe"), false)
                                .map_err(|_| conflict())?
                            || api_config_hash(first, &file_label(&host.selected)?)
                                .map_err(|_| conflict())?
                                != hash
                        {
                            return Err(conflict());
                        }
                        None
                    }
                    _ => return Err(conflict()),
                };
                (id, hash)
            }
            (None, run::ApiRun::Idle) => {
                let api = external_api(app, self.existing.as_ref().ok_or_else(conflict)?)
                    .map_err(|_| conflict())?;
                if !api
                    .listener
                    .is_some_and(|l| l.pid == first.pid && l.created == first.created)
                {
                    return Err(conflict());
                }
                (None, api.config_hash.ok_or_else(conflict)?)
            }
            _ => return Err(conflict()),
        };
        Ok(Some(ApiOwner {
            ip,
            run_id,
            pid: first.pid,
            created: first.created.clone(),
            hash,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phase6_remote_run_api_before_listening() {
        let target = execute_endpoint("http://localhost:1102").unwrap();
        assert!(remote_login_allowed(&target, None));
    }

    #[test]
    fn phase6_remote_existing_api_requires_matching_proof() {
        let target = execute_endpoint("http://127.0.0.1:1102").unwrap();
        let mut api = ExternalApi {
            endpoint: target.clone(),
            evidence: Some(EvidenceSource::LocalConfig {
                path: "appsettings.json".into(),
            }),
            listener: Some(Listener {
                port: 1102,
                address: "127.0.0.1".parse().unwrap(),
                pid: 7,
                created: "1234".into(),
                path: None,
            }),
            debugger: Some((8, 123)),
            config_hash: Some("verified".into()),
        };
        assert!(remote_login_allowed(&target, Some(&api)));
        let other = execute_endpoint("http://127.0.0.1:1103").unwrap();
        assert!(!remote_login_allowed(&other, Some(&api)));
        api.debugger = None;
        assert!(!remote_login_allowed(&target, Some(&api)));
        api.debugger = Some((8, 123));
        api.evidence = None;
        assert!(!remote_login_allowed(&target, Some(&api)));
    }

    #[test]
    fn phase6_remote_rejects_nonlocal_and_wrong_path() {
        for url in ["http://10.2.200.50:8030", "https://example.invalid"] {
            assert!(!remote_login_allowed(&execute_endpoint(url).unwrap(), None));
        }
        assert!(!remote_login_allowed(
            &Url::parse("http://localhost:1102/other").unwrap(),
            None
        ));
    }

    #[test]
    fn phase6_shared_api_environment() {
        let classify = |url: &str| shared_test_api(&execute_endpoint(url)?);
        assert!(classify("http://10.2.200.50:8030").unwrap());
        assert!(classify("http://10.2.200.50:8030/api/dataportal/Execute").unwrap());
        assert!(!classify("http://localhost:1102/").unwrap());
        assert_eq!(
            classify("http://10.2.200.46:8035/").unwrap_err().code,
            "ProductionApi"
        );
        for invalid in [
            "http://10.2.200.50:8035",
            "http://10.2.200.50.example.org:8030",
            "https://10.2.200.50:8030",
            "http://10.2.200.50:8030/other",
        ] {
            assert!(classify(invalid).is_err());
        }
    }

    fn fixture_database(name: &str, alias: &str) -> VerifiedDatabase {
        VerifiedDatabase {
            target: serde_json::from_value(json!({"connectorId":name,"project":name,"environment":"测试","databaseType":"SqlServer"})).unwrap(),
            connector: serde_json::from_value(json!({"id":name,"version":1,"kind":"database","transport":"http","endpoint":"https://example.invalid","hasCredential":false})).unwrap(),
            session: std::sync::Arc::new(tokio::sync::Mutex::new(None)),
            identity: DatabaseIdentity { oracle_source_hash: None, instance: "fixture".into(), database: name.into(), address: None, port: None },
            aliases: BTreeSet::from([alias.to_string()]),
            oracle_job_candidate: false,
        }
    }

    #[test]
    fn dedicated_oracle_job_uses_verified_groups() {
        let db = |name: &str, alias: &str| {
            let mut d = fixture_database(name, alias);
            d.target.database_type = "Oracle".into();
            d.identity.oracle_source_hash = Some("A".repeat(64));
            d
        };
        let mut groups = vec![db("MAIN", "WebClient/MES"), db("HF", "WebClient/hangfire")];
        let target = groups[0].target.clone();
        let check = |rows: &mut [VerifiedDatabase]| {
            mark_oracle_jobs(&target, rows);
            rows.last().unwrap().oracle_job_candidate
        };
        assert!(check(&mut groups));
        assert!(!groups[0].oracle_job_candidate);
        assert!(!check(&mut groups[1..]));
        groups[1].identity.database = "main".into();
        assert!(!check(&mut groups));
        groups[1].identity.database = "HF".into();
        groups[1].aliases.insert("WebApiHost/Hangfire".into());
        assert!(check(&mut groups));
        groups[1].aliases.insert("WebApiHost/MES".into());
        assert!(!check(&mut groups));
        groups[1].aliases = BTreeSet::from(["WebClient/MES/hangfire".into()]);
        assert!(!check(&mut groups));
        groups[1].aliases.clear();
        assert!(!check(&mut groups));
        groups[1].aliases.insert("WebClient/hangfire".into());
        let mut with_aux = vec![db("MAIN", "WebClient/MES"), db("HF", "WebClient/MGREBS"), db("HF", "WebClient/hangfire")];
        assert!(!check(&mut with_aux));
        let mut primary_job = vec![db("MAIN", "WebClient/hangfire")];
        let primary_target = primary_job[0].target.clone();
        mark_oracle_jobs(&primary_target, &mut primary_job);
        assert!(!primary_job[0].oracle_job_candidate);
        groups[1].identity.oracle_source_hash = None;
        assert!(!check(&mut groups));
    }

    #[derive(Clone)]
    enum OracleMockReply {
        Identity,
        State(&'static str),
        Count(u64),
        Disconnect,
        StateMismatch(&'static str),
        SqlError,
        MalformedPayload,
        RateLimit(bool),
        SleepTimeout(u64),
    }

    struct OracleMockState {
        inits: usize,
        requests: Vec<&'static str>,
        fail_open: bool,
        open_rate_limit: Option<bool>,
        list_rate_limit: Option<bool>,
        state: &'static str,
        count: u64,
        schema: &'static str,
        oracle_hash: String,
        identity_queue: std::collections::VecDeque<OracleMockReply>,
        metadata_queue: std::collections::VecDeque<OracleMockReply>,
        count_queue: std::collections::VecDeque<OracleMockReply>,
    }

    impl OracleMockState {
        fn new() -> Self {
            Self {
                inits: 0,
                requests: Vec::new(),
                fail_open: false,
                open_rate_limit: None,
                list_rate_limit: None,
                state: "ABSENT",
                count: 0,
                schema: "HF",
                oracle_hash: "A".repeat(64),
                identity_queue: std::collections::VecDeque::new(),
                metadata_queue: std::collections::VecDeque::new(),
                count_queue: std::collections::VecDeque::new(),
            }
        }
    }

    fn spawn_oracle_mock(
        state: std::sync::Arc<std::sync::Mutex<OracleMockState>>,
    ) -> (String, tauri::async_runtime::JoinHandle<()>) {
        use axum::{http::StatusCode, response::IntoResponse, routing::post, Json, Router};
        let listener = tauri::async_runtime::block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
            .unwrap();
        let endpoint = format!("http://{}/mcp", listener.local_addr().unwrap());
        let router = Router::new().route(
            "/mcp",
            post(move |Json(body): Json<Value>| {
                let state = state.clone();
                async move {
                    let id = body["id"].clone();
                    let result = match body["method"].as_str() {
                        Some("initialize") => {
                            let (fail, rate_limit) = {
                                let mut s = state.lock().unwrap();
                                s.inits += 1;
                                (s.fail_open, s.open_rate_limit)
                            };
                            if let Some(null_id) = rate_limit {
                                let response_id = if null_id { json!(null) } else { id };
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
                            if fail {
                                return StatusCode::SERVICE_UNAVAILABLE.into_response();
                            }
                            json!({
                                "protocolVersion": body["params"]["protocolVersion"],
                                "serverInfo": { "name": "fixture", "version": "1" },
                                "capabilities": { "tools": {} }
                            })
                        }
                        Some("tools/list") => {
                            let rate_limit = state.lock().unwrap().list_rate_limit;
                            if let Some(null_id) = rate_limit {
                                let response_id = if null_id { json!(null) } else { id };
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
                            json!({
                                "tools": [{
                                    "name": "query_sql",
                                    "inputSchema": {
                                        "type": "object",
                                        "properties": {
                                            "project": { "type": "string" },
                                            "environment": { "type": "string" },
                                            "sql": { "type": "string" }
                                        }
                                    }
                                }]
                            })
                        }
                        Some("tools/call") => {
                            let args = &body["params"]["arguments"];
                            assert_eq!(args["project"], "HF");
                            assert_eq!(args["environment"], "测试");
                            let sql = args["sql"].as_str().unwrap();
                            let (reply, schema, oracle_hash) = {
                                let mut s = state.lock().unwrap();
                                let (kind, queued, default_reply) = if sql.contains("license_state")
                                {
                                    (
                                        "metadata",
                                        s.metadata_queue.pop_front(),
                                        OracleMockReply::State(s.state),
                                    )
                                } else if sql.contains("unlicensed_count") {
                                    (
                                        "count",
                                        s.count_queue.pop_front(),
                                        OracleMockReply::Count(s.count),
                                    )
                                } else {
                                    (
                                        "identity",
                                        s.identity_queue.pop_front(),
                                        OracleMockReply::Identity,
                                    )
                                };
                                s.requests.push(kind);
                                (queued.unwrap_or(default_reply), s.schema, s.oracle_hash.clone())
                            };
                            let make_result = |extra_col: Option<(&str, Value)>,
                                               row_schema: &str,
                                               row_hash: &str| {
                                let mut columns = vec![
                                    "instance_name",
                                    "database_name",
                                    "local_net_address",
                                    "local_tcp_port",
                                ];
                                let mut row = vec![
                                    json!("db/inst/db1/demo"),
                                    json!(row_schema),
                                    json!(null),
                                    json!(null),
                                ];
                                if let Some((col, val)) = extra_col {
                                    columns.push(col);
                                    row.push(val);
                                }
                                json!({
                                    "content": [],
                                    "structuredContent": {
                                        "columns": columns,
                                        "rows": [row],
                                        "rowCount": 1,
                                        "truncated": false,
                                        "oracleSourceHash": row_hash
                                    }
                                })
                            };
                            match reply {
                                OracleMockReply::Identity => make_result(None, schema, &oracle_hash),
                                OracleMockReply::State(st) => {
                                    make_result(Some(("license_state", json!(st))), schema, &oracle_hash)
                                }
                                OracleMockReply::StateMismatch(st) => {
                                    make_result(Some(("license_state", json!(st))), "DRIFT", &oracle_hash)
                                }
                                OracleMockReply::Count(n) => {
                                    make_result(Some(("unlicensed_count", json!(n))), schema, &oracle_hash)
                                }
                                OracleMockReply::Disconnect => {
                                    return StatusCode::SERVICE_UNAVAILABLE.into_response();
                                }
                                OracleMockReply::SqlError => json!({
                                    "content": [{ "type": "text", "text": "SQL 执行失败：ORA-00942 secret=abc" }],
                                    "isError": true
                                }),
                                OracleMockReply::MalformedPayload => json!({ "content": [] }),
                                OracleMockReply::RateLimit(null_id) => {
                                    let response_id = if null_id { json!(null) } else { id };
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
                                OracleMockReply::SleepTimeout(ms) => {
                                    tokio::time::sleep(Duration::from_millis(ms)).await;
                                    return StatusCode::SERVICE_UNAVAILABLE.into_response();
                                }
                            }
                        }
                        _ => return StatusCode::ACCEPTED.into_response(),
                    };
                    Json(json!({ "jsonrpc": "2.0", "id": id, "result": result })).into_response()
                }
            }),
        );
        let server = tauri::async_runtime::spawn(async move {
            axum::serve(listener, router).await.unwrap();
        });
        (endpoint, server)
    }

    fn oracle_job_fixture(endpoint: &str) -> VerifiedDatabase {
        let hash = "A".repeat(64);
        let instance = "db/inst/db1/demo";
        let make_db = |project: &str, alias: &str| {
            let mut d = fixture_database(project, alias);
            d.target.connector_id = "mock-oracle".into();
            d.target.database_type = "Oracle".into();
            d.connector = serde_json::from_value(json!({
                "id":"mock-oracle", "version":1, "kind":"database-mcp",
                "transport":"http", "endpoint":endpoint, "hasCredential":false
            }))
            .unwrap();
            d.identity = DatabaseIdentity {
                oracle_source_hash: Some(hash.clone()),
                instance: instance.into(),
                database: project.into(),
                address: None,
                port: None,
            };
            d
        };
        let mut groups = [
            make_db("MAIN", "WebClient/MES"),
            make_db("HF", "WebClient/hangfire"),
        ];
        let target = groups[0].target.clone();
        mark_oracle_jobs(&target, &mut groups);
        assert!(!groups[0].oracle_job_candidate);
        assert!(groups[1].oracle_job_candidate);
        groups.into_iter().nth(1).unwrap()
    }

    #[test]
    fn dedicated_oracle_job_sample() {
        let mock = std::sync::Arc::new(std::sync::Mutex::new(OracleMockState::new()));
        let (endpoint, server) = spawn_oracle_mock(mock.clone());
        let mut hf = oracle_job_fixture(&endpoint);

        let take_log = || {
            let mut s = mock.lock().unwrap();
            (s.inits, std::mem::take(&mut s.requests))
        };

        assert_eq!(hf.sample(true).unwrap().code, "HangfireDatabaseIdentity");
        assert_eq!(take_log(), (1, vec!["identity", "metadata"]));

        {
            let mut s = mock.lock().unwrap();
            s.state = "PRESENT";
            s.count = 0;
        }
        assert_eq!(hf.sample(true).unwrap().code, "LicenseBaseline");
        assert_eq!(take_log(), (1, vec!["metadata", "count"]));
        assert_eq!(hf.sample(false).unwrap().code, "LicenseObservation");
        assert_eq!(take_log(), (1, vec!["metadata", "count"]));

        mock.lock().unwrap().count = 1;
        assert_eq!(hf.sample(true).unwrap_err().code, "LicenseBaselineNotClean");
        assert_eq!(take_log(), (1, vec!["metadata", "count"]));
        assert_eq!(hf.sample(false).unwrap_err().code, "LicenseChanged");
        assert_eq!(take_log(), (1, vec!["metadata", "count"]));

        {
            let mut s = mock.lock().unwrap();
            s.state = "ABSENT";
            s.count = 0;
        }
        assert_eq!(hf.sample(true).unwrap().code, "HangfireDatabaseIdentity");
        assert_eq!(take_log(), (1, vec!["metadata"]));

        mock.lock().unwrap().state = "UNKNOWN";
        assert_eq!(
            hf.sample(false).unwrap_err().code,
            "LicenseMetadataUnverified"
        );
        assert_eq!(take_log(), (1, vec!["metadata"]));

        {
            let mut s = mock.lock().unwrap();
            s.state = "ABSENT";
            s.schema = "OTHER";
        }
        assert_eq!(
            hf.sample(false).unwrap_err().code,
            "DatabaseIdentityUnverified"
        );
        assert_eq!(take_log(), (2, vec!["identity"]));

        mock.lock().unwrap().schema = "HF";
        assert_eq!(hf.sample(true).unwrap().code, "HangfireDatabaseIdentity");
        let _ = take_log();
        mock.lock().unwrap().oracle_hash = "B".repeat(64);
        assert_eq!(
            hf.sample(false).unwrap_err().code,
            "DatabaseIdentityUnverified"
        );
        assert_eq!(take_log(), (3, vec!["metadata"]));

        server.abort();
    }

    #[test]
    fn dedicated_oracle_job_retry() {
        // HTTP 503 without JSON mapping to Ok(None) is also asserted directly in
        // connector::phase3_tests::phase4_connector_http_and_rpc_failures_are_not_readings.
        let run_case_full = |setup: &dyn Fn(&mut OracleMockState)| {
            let mock = std::sync::Arc::new(std::sync::Mutex::new(OracleMockState::new()));
            setup(&mut mock.lock().unwrap());
            let (endpoint, server) = spawn_oracle_mock(mock.clone());
            let mut hf = oracle_job_fixture(&endpoint);
            let result = hf.sample(true).map(|c| c.code);
            let s = mock.lock().unwrap();
            let snapshot = (result, s.inits, s.requests.clone());
            drop(s);
            server.abort();
            snapshot
        };
        let run_case = |setup: &dyn Fn(&mut OracleMockState)| {
            let (result, inits, reqs) = run_case_full(setup);
            (result.map_err(|e| e.code), inits, reqs)
        };

        // 1. Identity first disconnect, rebuild succeeds, metadata disconnects again
        let (res, inits, reqs) = run_case(&|s| {
            s.identity_queue.push_back(OracleMockReply::Disconnect);
            s.identity_queue.push_back(OracleMockReply::Identity);
            s.metadata_queue.push_back(OracleMockReply::Disconnect);
        });
        assert_eq!(res, Err("ConnectorUnavailable".into()));
        assert_eq!(inits, 2);
        assert_eq!(reqs, vec!["identity", "identity", "metadata"]);

        // 2. Metadata first disconnect, replay returns PRESENT, count disconnects
        let (res, inits, reqs) = run_case(&|s| {
            s.metadata_queue.push_back(OracleMockReply::Disconnect);
            s.metadata_queue.push_back(OracleMockReply::State("PRESENT"));
            s.count_queue.push_back(OracleMockReply::Disconnect);
        });
        assert_eq!(res, Err("ConnectorUnavailable".into()));
        assert_eq!(inits, 2);
        assert_eq!(reqs, vec!["identity", "metadata", "metadata", "count"]);

        // 4. Metadata first disconnect, replay returns ABSENT (verified identity)
        let (res, inits, reqs) = run_case(&|s| {
            s.metadata_queue.push_back(OracleMockReply::Disconnect);
            s.metadata_queue.push_back(OracleMockReply::State("ABSENT"));
        });
        assert_eq!(res, Ok("HangfireDatabaseIdentity".into()));
        assert_eq!(inits, 2);
        assert_eq!(reqs, vec!["identity", "metadata", "metadata"]);

        // 5. Metadata first disconnect, replay returns changed identity
        let (res, inits, reqs) = run_case(&|s| {
            s.metadata_queue.push_back(OracleMockReply::Disconnect);
            s.metadata_queue
                .push_back(OracleMockReply::StateMismatch("ABSENT"));
        });
        assert_eq!(res, Err("DatabaseIdentityUnverified".into()));
        assert_eq!(inits, 2);
        assert_eq!(reqs, vec!["identity", "metadata", "metadata"]);

        // 6. Metadata returns PRESENT, only count first disconnects -> rebuild checks identity then replays count once
        let (res, inits, reqs) = run_case(&|s| {
            s.metadata_queue.push_back(OracleMockReply::State("PRESENT"));
            s.count_queue.push_back(OracleMockReply::Disconnect);
            s.count_queue.push_back(OracleMockReply::Count(0));
        });
        assert_eq!(res, Ok("LicenseBaseline".into()));
        assert_eq!(inits, 2);
        assert_eq!(
            reqs,
            vec!["identity", "metadata", "count", "identity", "count"]
        );

        // 7. Metadata disconnects twice consecutively -> no 3rd probe
        let (res, inits, reqs) = run_case(&|s| {
            s.metadata_queue.push_back(OracleMockReply::Disconnect);
            s.metadata_queue.push_back(OracleMockReply::Disconnect);
        });
        assert_eq!(res, Err("ConnectorUnavailable".into()));
        assert_eq!(inits, 2);
        assert_eq!(reqs, vec!["identity", "metadata", "metadata"]);

        // 8a. First open failure -> 1 initialize, no reconnect
        let (res, inits, reqs) = run_case(&|s| {
            s.fail_open = true;
        });
        assert_eq!(res, Err("ConnectorUnavailable".into()));
        assert_eq!(inits, 1);
        assert!(reqs.is_empty());

        // 8b. SQL error (isError: true) -> 1 initialize, no reconnect, safe message with context
        let (res, inits, reqs) = run_case_full(&|s| {
            s.metadata_queue.push_back(OracleMockReply::SqlError);
        });
        let err = res.unwrap_err();
        assert_eq!(err.code, "DatabaseQueryFailed");
        assert!(err.message.contains("许可对象探测"));
        assert!(err.message.contains("HF"));
        assert!(err.message.contains("WebClient/hangfire"));
        assert!(err.message.contains("ORA-00942"));
        assert!(!err.message.contains("abc"));
        assert_eq!(inits, 1);
        assert_eq!(reqs, vec!["identity", "metadata"]);

        // 8c. Malformed payload -> 1 initialize, no reconnect, ConnectorProtocolError with context
        let (res, inits, reqs) = run_case_full(&|s| {
            s.metadata_queue
                .push_back(OracleMockReply::MalformedPayload);
        });
        let err = res.unwrap_err();
        assert_eq!(err.code, "ConnectorProtocolError");
        assert!(err.message.contains("许可对象探测"));
        assert!(err.message.contains("HF"));
        assert!(err.message.contains("WebClient/hangfire"));
        assert_eq!(inits, 1);
        assert_eq!(reqs, vec!["identity", "metadata"]);

        // 8d. UNKNOWN state -> 1 initialize, no reconnect
        let (res, inits, reqs) = run_case(&|s| {
            s.metadata_queue.push_back(OracleMockReply::State("UNKNOWN"));
        });
        assert_eq!(res, Err("LicenseMetadataUnverified".into()));
        assert_eq!(inits, 1);
        assert_eq!(reqs, vec!["identity", "metadata"]);

        // 8e. 429 rate-limit at open / tools/list / tools/call (id and null) -> 1 initialize, no reconnect
        for null_id in [false, true] {
            let (res, inits, reqs) = run_case_full(&|s| {
                s.open_rate_limit = Some(null_id);
            });
            let err = res.unwrap_err();
            assert_eq!(err.code, "ConnectorRateLimited", "open null_id={null_id}");
            assert!(err.message.contains("身份核验"));
            assert!(err.message.contains("HF"));
            assert!(err.message.contains("WebClient/hangfire"));
            assert_eq!(inits, 1);
            assert!(reqs.is_empty());

            let (res, inits, reqs) = run_case_full(&|s| {
                s.list_rate_limit = Some(null_id);
            });
            let err = res.unwrap_err();
            assert_eq!(err.code, "ConnectorRateLimited", "list null_id={null_id}");
            assert!(err.message.contains("身份核验"));
            assert!(err.message.contains("HF"));
            assert!(err.message.contains("WebClient/hangfire"));
            assert_eq!(inits, 1);
            assert!(reqs.is_empty());

            let (res, inits, reqs) = run_case_full(&|s| {
                s.metadata_queue
                    .push_back(OracleMockReply::RateLimit(null_id));
            });
            let err = res.unwrap_err();
            assert_eq!(err.code, "ConnectorRateLimited", "call null_id={null_id}");
            assert!(err.message.contains("许可对象探测"));
            assert!(err.message.contains("HF"));
            assert!(err.message.contains("WebClient/hangfire"));
            assert_eq!(inits, 1);
            assert_eq!(reqs, vec!["identity", "metadata"]);
        }

        // 3. Controllable timeout: metadata times out once, replay returns PRESENT, count times out -> no 3rd reconnect
        {
            let _guard = super::super::connector::TimeoutGuard::set_ms(250);
            let (res, inits, reqs) = run_case_full(&|s| {
                s.metadata_queue
                    .push_back(OracleMockReply::SleepTimeout(600));
                s.metadata_queue.push_back(OracleMockReply::State("PRESENT"));
                s.count_queue.push_back(OracleMockReply::SleepTimeout(600));
            });
            let err = res.unwrap_err();
            assert_eq!(err.code, "ConnectorTimeout");
            assert!(err.message.contains("许可检查"));
            assert!(err.message.contains("HF"));
            assert!(err.message.contains("WebClient/hangfire"));
            assert_eq!(inits, 2);
            assert_eq!(reqs, vec!["identity", "metadata", "metadata", "count"]);

            let (res, inits, reqs) = run_case(&|s| {
                s.metadata_queue
                    .push_back(OracleMockReply::SleepTimeout(600));
                s.metadata_queue.push_back(OracleMockReply::State("ABSENT"));
            });
            assert_eq!(res, Ok("HangfireDatabaseIdentity".into()));
            assert_eq!(inits, 2);
            assert_eq!(reqs, vec!["identity", "metadata", "metadata"]);
        }

        // Budget resets per sample(): two consecutive successful samples with first metadata disconnect each
        let mock = std::sync::Arc::new(std::sync::Mutex::new(OracleMockState::new()));
        {
            let mut s = mock.lock().unwrap();
            s.metadata_queue.push_back(OracleMockReply::Disconnect);
            s.metadata_queue.push_back(OracleMockReply::State("ABSENT"));
            s.metadata_queue.push_back(OracleMockReply::Disconnect);
            s.metadata_queue.push_back(OracleMockReply::State("ABSENT"));
        }
        let (endpoint, server) = spawn_oracle_mock(mock.clone());
        let mut hf = oracle_job_fixture(&endpoint);
        assert_eq!(hf.sample(true).unwrap().code, "HangfireDatabaseIdentity");
        {
            let s = mock.lock().unwrap();
            assert_eq!(s.inits, 2);
            assert_eq!(s.requests, vec!["identity", "metadata", "metadata"]);
        }
        assert_eq!(hf.sample(false).unwrap().code, "HangfireDatabaseIdentity");
        {
            let s = mock.lock().unwrap();
            assert_eq!(s.inits, 3);
            assert_eq!(
                s.requests,
                vec!["identity", "metadata", "metadata", "metadata", "metadata"]
            );
        }
        server.abort();

        // Shared session across two VerifiedDatabase groups: reuse healthy session,
        // keep independent per-sample retry budget, and reopen cleanly after failure clears slot.
        let mock = std::sync::Arc::new(std::sync::Mutex::new(OracleMockState::new()));
        {
            let mut s = mock.lock().unwrap();
            s.metadata_queue.push_back(OracleMockReply::Disconnect);
            s.metadata_queue.push_back(OracleMockReply::State("ABSENT"));
            s.metadata_queue.push_back(OracleMockReply::Disconnect);
            s.metadata_queue.push_back(OracleMockReply::State("ABSENT"));
            s.metadata_queue.push_back(OracleMockReply::Disconnect);
            s.metadata_queue.push_back(OracleMockReply::Disconnect);
        }
        let (endpoint, server) = spawn_oracle_mock(mock.clone());
        let mut hf1 = oracle_job_fixture(&endpoint);
        let mut hf2 = oracle_job_fixture(&endpoint);
        hf2.aliases = BTreeSet::from(["WebApiHost/hangfire".into()]);
        hf2.session = std::sync::Arc::clone(&hf1.session);
        assert_eq!(hf1.sample(true).unwrap().code, "HangfireDatabaseIdentity");
        assert_eq!(hf2.sample(true).unwrap().code, "HangfireDatabaseIdentity");
        {
            let s = mock.lock().unwrap();
            assert_eq!(s.inits, 3);
            assert_eq!(
                s.requests,
                vec!["identity", "metadata", "metadata", "metadata", "metadata"]
            );
        }
        let err = hf1.sample(false).unwrap_err();
        assert_eq!(err.code, "ConnectorUnavailable");
        assert!(err.message.contains("WebClient/hangfire"));
        assert!(hf1.session.try_lock().unwrap().is_none());
        assert_eq!(hf2.sample(false).unwrap().code, "HangfireDatabaseIdentity");
        {
            let s = mock.lock().unwrap();
            assert_eq!(s.inits, 5);
            assert_eq!(
                s.requests,
                vec![
                    "identity", "metadata", "metadata", "metadata", "metadata", "metadata",
                    "metadata", "identity", "metadata"
                ]
            );
        }
        server.abort();
    }

    #[test]
    fn phase4_preflight_shared_api_requires_equal_evidence_and_selects_each_database() {
        let api = |host: &str, proof: &str| ExternalApi {
            endpoint: execute_endpoint(&format!("https://{host}/")).unwrap(),
            evidence: Some(EvidenceSource::LocalConfig {
                path: proof.to_owned(),
            }),
            listener: None,
            debugger: None,
            config_hash: None,
        };
        let web = api("a.invalid", "id");
        assert!(api("a.invalid", "id").shares_endpoint(Some(&web)).unwrap());
        assert!(!api("b.invalid", "id").shares_endpoint(Some(&web)).unwrap());
        assert_eq!(
            api("a.invalid", "other")
                .shares_endpoint(Some(&web))
                .unwrap_err()
                .code,
            "DatabaseIdentityUnverified"
        );
        let dbs = [
            fixture_database("web", "WebClientBackend/master"),
            fixture_database("pda", "PdaBackend/Master"),
        ];
        assert_eq!(
            backend_database(&dbs, "PdaBackend")
                .unwrap()
                .identity
                .database,
            "pda"
        );
        assert_eq!(
            backend_database(&dbs, "WebClientBackend")
                .unwrap()
                .identity
                .database,
            "web"
        );
        assert!(backend_database(&dbs[..1], "PdaBackend").is_err());
        assert_eq!(
            backend_database(&dbs[1..], "PdaBackend")
                .unwrap()
                .identity
                .database,
            "pda"
        );
    }

    #[test]
    fn phase4_preflight_port_selection_skips_hosts_and_pins_the_reservation() {
        let mut db = Connection::open_in_memory().unwrap();
        super::super::store::migrate(&mut db).unwrap();
        let reserve = |id: &str, port: u16| {
            db.execute("INSERT INTO t_test_env_resource(id,run_id,component,phase,vs_owner,host_owner,local_port,intent_json,updated_utc)
                VALUES(?1,?1,'PDA','Intent','none','planned',?2,'{}','now')",rusqlite::params![id,port]).unwrap();
        };
        reserve("other", 9001);
        let port = pda_port(&db, Some("own"), 9000, BTreeSet::from([9000]), |_| {
            Ok(BTreeSet::from([9002]))
        })
        .unwrap();
        assert_eq!(port, 9003);
        reserve("own", port);
        assert_eq!(
            pda_port(&db, Some("own"), 9000, BTreeSet::new(), |_| panic!(
                "must not choose a new port"
            ))
            .unwrap(),
            port
        );
    }

    #[test]
    fn phase6_duplicate_host_precedes_shared_solution_conflict() {
        let mut db = Connection::open_in_memory().unwrap();
        workspace::initialize(&mut db).unwrap();
        let root = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        fs::create_dir(&root).unwrap();
        let project = root.join("Api.csproj");
        let solution = root.join("Demo.sln");
        fs::write(&project, b"fixture").unwrap();
        fs::write(&solution, b"fixture").unwrap();
        let tx = db.transaction().unwrap();
        workspace::acquire_test(
            &tx,
            "fixture",
            "owner",
            &[
                Scope {
                    path: format!("component:WebApiHost|{}", project.display()),
                    access: "write".into(),
                },
                Scope {
                    path: file_label(&solution).unwrap(),
                    access: "write".into(),
                },
            ],
        )
        .unwrap();
        let check = |component, own| {
            check_host_component(&tx, component, &project, own)?;
            check_read(&tx, &solution, own)
        };
        assert_eq!(
            check(Component::WebApiHost, None).unwrap_err().code,
            "ResourceBusy"
        );
        assert_eq!(
            check(Component::WebApiHost, Some("other"))
                .unwrap_err()
                .code,
            "ResourceBusy"
        );
        assert_eq!(
            check(Component::WebClient, None).unwrap_err().code,
            "WorkspaceBusy"
        );
        check(Component::WebApiHost, Some("owner")).unwrap();
        tx.execute_batch("UPDATE t_workspace_lease SET owner_state='ReleasedConfirmed'")
            .unwrap();
        check(Component::WebApiHost, None).unwrap();
        tx.rollback().unwrap();
        fs::remove_file(project).unwrap();
        fs::remove_file(solution).unwrap();
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn phase4_preflight_pda_scope_blocks_readers_and_excludes_own_lease() {
        let mut db = Connection::open_in_memory().unwrap();
        workspace::initialize(&mut db).unwrap();
        let root = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        fs::create_dir(&root).unwrap();
        let file = root.join("login.js");
        fs::write(&file, b"fixture").unwrap();
        let hash = mutation::hash(&fs::read(&file).unwrap());
        check_pda_scope(&db, &root, None).unwrap();
        let tx = db.transaction().unwrap();
        workspace::acquire_test(
            &tx,
            "fixture",
            "own",
            &[Scope {
                path: format!("component:PDA|{}", root.display()),
                access: "write".into(),
            }],
        )
        .unwrap();
        assert_eq!(
            check_pda_scope(&tx, &root, None).unwrap_err().code,
            "ResourceBusy"
        );
        check_pda_scope(&tx, &root, Some("own")).unwrap();
        tx.rollback().unwrap();
        let tx = db.transaction().unwrap();
        workspace::acquire_test(
            &tx,
            "fixture",
            "reader",
            &[Scope {
                path: file.to_string_lossy().into_owned(),
                access: "read".into(),
            }],
        )
        .unwrap();
        assert_eq!(
            check_pda_scope(&tx, &root, None).unwrap_err().code,
            "WorkspaceBusy"
        );
        tx.rollback().unwrap();
        assert_eq!(mutation::hash(&fs::read(&file).unwrap()), hash);
        fs::remove_file(file).unwrap();
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn phase4_preflight_api_origin_is_distinct_from_execute() {
        let endpoint = execute_endpoint("http://localhost:1102/").unwrap();
        assert_eq!(
            endpoint.as_str(),
            "http://localhost:1102/api/dataportal/Execute"
        );
        assert_eq!(execute_endpoint(endpoint.as_str()).unwrap(), endpoint);
        assert_eq!(
            endpoint.join("/").unwrap().as_str(),
            "http://localhost:1102/"
        );
        for invalid in [
            "http://example.invalid/path",
            "http://example.invalid/?a",
            "http://example.invalid/#x",
            "http://u@example.invalid/",
            "http://example.invalid/api/dataportal/invoke",
        ] {
            assert!(execute_endpoint(invalid).is_err());
        }
    }

    #[test]
    fn phase6_isolate_selected_profile_without_changing_other_settings() {
        let source = br#"{"other":1,"profiles":{"First":{"commandName":"Project"},"Next":{"commandName":"Project","environmentVariables":{"slot":"b"}}}}"#;
        let armed =
            edit_launch_probe(source, "Next", "hook.dll", "host.dll", "spec", false).unwrap();
        assert!(isolate_launch_profile(armed.clone(), "Missing").is_err());
        let single = isolate_launch_profile(armed.clone(), "Next").unwrap();
        let result = parse_config(&single).unwrap();
        assert_eq!(result["profiles"].as_object().unwrap().len(), 1);
        assert_eq!(
            result["profiles"]["Next"],
            parse_config(&armed).unwrap()["profiles"]["Next"]
        );
        assert_eq!(result["other"], 1);
        assert_eq!(result["profiles"]["Next"]["launchBrowser"], false);
        assert!(isolate_launch_profile(
            br#"{"profiles":{"A":{"commandName":"Project"},"a":{}}}"#.to_vec(),
            "A"
        )
        .is_err());
    }

    #[test]
    fn visible_browser_suppresses_only_selected_launch_and_keeps_jsonc() {
        let original=br#"{"profiles":{"Web":{"commandName":"Project",
            // preserve this
            "LaunchBrowser":true,"environmentVariables":{"A":"b"}},"Other":{"launchBrowser":true}}}"#;
        let armed = edit_launch_probe(original, "Web", "hook", "target", "spec", false).unwrap();
        let result = parse_config(&armed).unwrap();
        assert_eq!(result["profiles"]["Web"]["LaunchBrowser"], false);
        assert_eq!(result["profiles"]["Other"]["launchBrowser"], true);
        assert!(String::from_utf8(armed)
            .unwrap()
            .contains("// preserve this"));
    }

    #[test]
    fn phase3_launch_probe_appends_one_hook_and_preserves_jsonc_and_other_profiles() {
        let original = br#"{
  "profiles": {
    "API": {
      "commandName": "Project",
      "environmentVariables": {
        // keep this comment and the original casing
        "dotnet_startup_hooks": "C:\\Dev\\Existing.dll",
        "ASPNETCORE_ENVIRONMENT": "Development",
      },
    },
    "Web": { "environmentVariables": { "DOTNET_STARTUP_HOOKS": "Unchanged.dll" } }
  },
}"#;
        let assembly = r"C:\SMOM\StartupProbe.dll";
        let next = edit_launch_probe(
            original,
            "API",
            assembly,
            r"C:\Build\Api.dll",
            r"C:\SMOM\start.txt",
            true,
        )
        .unwrap();
        let previous = parse_config(original).unwrap();
        let actual = parse_config(&next).unwrap();
        assert_eq!(actual["profiles"]["Web"], previous["profiles"]["Web"]);
        assert_eq!(actual["profiles"]["API"]["hotReloadEnabled"], false);
        let env = &actual["profiles"]["API"]["environmentVariables"];
        assert_eq!(
            env["dotnet_startup_hooks"],
            format!(r"C:\Dev\Existing.dll;{assembly}")
        );
        assert_eq!(env["SMOM_TEST_STARTUP_TARGET"], r"C:\Build\Api.dll");
        assert_eq!(env["SMOM_TEST_STARTUP_SPEC"], r"C:\SMOM\start.txt");
        assert_eq!(env["ASPNETCORE_ENVIRONMENT"], "Development");
        assert!(String::from_utf8(next.clone())
            .unwrap()
            .contains("// keep this comment"));
        assert!(launch_probe_referenced(&next, assembly).unwrap());
        assert!(!launch_probe_referenced(original, assembly).unwrap());
        assert!(edit_launch_probe(&next, "API", assembly, "target", "spec", false).is_err());
    }

    #[test]
    fn phase3_existing_local_api_requires_one_matching_visual_studio_debugger() {
        let listener = Listener {
            port: 1102,
            address: "127.0.0.1".parse().unwrap(),
            pid: 23,
            created: "134414529470907592".into(),
            path: None,
        };
        let debugger = |vs_pid, host_created: &str| LocalDebugger {
            vs_pid,
            vs_created: "134414529470907590".into(),
            host_pid: listener.pid,
            host_created: host_created.into(),
        };
        assert_eq!(
            matching_debugger(&listener, &[debugger(42, &listener.created)]).unwrap(),
            (42, 134414529470907590)
        );
        for replies in [
            Vec::new(),
            vec![debugger(42, "134414529470907593")],
            vec![
                debugger(42, &listener.created),
                debugger(43, &listener.created),
            ],
        ] {
            assert_eq!(
                matching_debugger(&listener, &replies).unwrap_err().code,
                "LocalApiVsUnverified"
            );
        }
    }

    #[tokio::test]
    async fn phase3_status_probe_does_not_require_a_small_response_body() {
        use axum::{http::StatusCode, routing::get, Router};

        let listener = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
            .await
            .unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let routes = Router::new()
            .route("/", get(|| async { vec![b'a'; 1024 * 1024 + 1] }))
            .route(
                "/unavailable",
                get(|| async { StatusCode::SERVICE_UNAVAILABLE }),
            );
        let server = tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });
        let client = reqwest::Client::builder()
            .no_proxy()
            .timeout(std::time::Duration::from_secs(5))
            .build()
            .unwrap();

        assert!(http_get(&client, &base, 200, false)
            .await
            .unwrap()
            .is_empty());
        assert!(http_get(&client, &base, 200, true).await.is_err());
        assert!(
            http_get(&client, &format!("{base}/unavailable"), 200, false)
                .await
                .is_err()
        );
        server.abort();
    }

    #[test]
    fn local_tf_requires_exact_file_and_known_change() {
        let path = Path::new(r"C:\Fixture\settings.json");
        let server = "$/Demo/settings.json";
        let state = |msg: &str| tf_file_state(msg, path, server);
        let text = format!(
            "本地路径 : {}\n服务器路径: {server}\n更改 : 编辑",
            path.display()
        );
        assert_eq!(state(&text).unwrap(), FileState::Edited);
        assert_eq!(
            state(&text.replace("编辑", "无")).unwrap(),
            FileState::Clean
        );
        assert!(state(&text.replace("编辑", "删除")).is_err());
        assert!(state(&text.replace("Fixture", "Other")).is_err());
        assert!(state(&text.replace("Demo", "Other")).is_err());
        assert!(state("Access denied").is_err());
        assert!(state("No items match settings.json").is_err());
        assert_eq!(
            state(&format!("没有任何项与 {} 匹配", path.display())).unwrap(),
            FileState::Untracked
        );
        assert_eq!(
            state(&format!(
                "Local path: {}\nServer path: {server}\nChange: edit",
                path.display()
            ))
            .unwrap(),
            FileState::Edited
        );
    }

    #[test]
    #[ignore = "requires a local TFVC mapping and explicitly supplied fixture paths"]
    fn local_tf_read_only_fixture() {
        let tf = PathBuf::from(std::env::var_os("SMOM_FIXTURE_TF").unwrap());
        for (var, state) in [
            ("SMOM_FIXTURE_EDIT", FileState::Edited),
            ("SMOM_FIXTURE_CLEAN", FileState::Clean),
            ("SMOM_FIXTURE_UNTRACKED", FileState::Untracked),
        ] {
            let file = PathBuf::from(std::env::var_os(var).unwrap());
            assert_eq!(local_tf_state(&tf, &file).unwrap(), state);
        }
    }

    #[test]
    fn local_tf_skips_unmapped_and_git_workspaces() {
        let db = Connection::open_in_memory().unwrap();
        let root = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        let file = root.join("example.json");
        assert!(local_tf_tool(&db, &file, None).unwrap().is_none());
        fs::create_dir_all(root.join(".git")).unwrap();
        db.execute_batch(
            "CREATE TABLE t_team_foundation_server(tfs_local_path TEXT,tfvc_path TEXT)",
        )
        .unwrap();
        db.execute(
            "INSERT INTO t_team_foundation_server VALUES(?1, NULL)",
            [root.to_str().unwrap()],
        )
        .unwrap();
        assert!(local_tf_tool(&db, &file, None).unwrap().is_none());
        fs::remove_dir(root.join(".git")).unwrap();
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn oracle_mixed_provider_mapping_and_source_checks() {
        let value = json!({"ConnectionStrings@Section": {
            "master":{"Name":"master","ProviderName":"System.Data.SqlClient","ConnectionString":"test"},
            "job":{"Name":"job","ProviderName":"Oracle.ManagedDataAccess.Client","ConnectionString":"test"}
        }});
        let mut bindings = vec![];
        collect_sql(&value, "WebClient", &mut bindings).unwrap();
        assert!(bindings.iter().any(|x| x.0 == "WebClient/job" && x.2));
        assert!(bindings.iter().any(|x| x.0 == "WebClient/master" && !x.2));
        verify_provider("master", false, Some("SQL Server"), "SqlServer").unwrap();
        verify_provider("job", true, None, "Oracle").unwrap();
        assert!(verify_provider("job", true, Some("SqlServer"), "Oracle").is_err());
        assert!(verify_provider("job", false, None, "Oracle").is_err());
        let identity = DatabaseIdentity {
            oracle_source_hash: Some(
                "21A4103411C650AE19E1E57DBAECA81369A25BC5A0D3EC9F6FDD9D2C5A930CFF".into(),
            ),
            instance: "db/inst/db1/demo".into(),
            database: "MES".into(),
            address: None,
            port: None,
        };
        let matches = |source: &str, schema: &str| {
            binding_matches(
                &SqlBinding {
                    data_source: source.into(),
                    database: schema.into(),
                },
                &identity,
            )
        };
        assert!(matches("//db:1521/demo", "mes"));
        assert!(!matches("db:1522/demo", "mes"));
        assert!(!matches("db:1521/other", "mes"));
        assert!(!matches("db:1521/demo", "other"));
        assert!(!matches("demo", "mes"));
    }

    #[test]
    fn phase3_preflight_license_excludes_only_a_verified_dedicated_hangfire_store() {
        let hangfire = BTreeSet::from([
            "WebClient/hangfire".into(),
            "WebClientBackend/Hangfire".into(),
        ]);
        assert!(is_hangfire_store("MES_HANGFIRE", &hangfire));
        assert!(!is_hangfire_store("MES_TEST", &hangfire));
        assert!(!is_hangfire_store("MES_HANGFIRE", &BTreeSet::new()));

        let mut shared = hangfire;
        shared.insert("WebClient/MES".into());
        assert!(!is_hangfire_store("MES_HANGFIRE", &shared));
    }

    #[test]
    fn phase3_preflight_jsonc_preserves_comments_bom_and_unrelated_settings() {
        let input = b"\xef\xbb\xbf{\r\n  \"DataPortal.Mode\": \"Local\", // example: \"Remote\"\r\n  \"DataPortal.Url\": \"http://localhost:1102/api/dataportal/Execute\",\r\n  \"other\": true,\r\n}\r\n";
        let api = Url::parse("http://localhost:4102/api/dataportal/Execute").unwrap();
        let edited = edit_web_config(input, WebMode::Remote, Some(&api))
            .unwrap()
            .unwrap();
        let expected = std::str::from_utf8(input)
            .unwrap()
            .replace("\"Local\"", "\"Remote\"")
            .replace("localhost:1102", "localhost:4102");
        assert_eq!(edited, expected.as_bytes());
        assert!(edit_web_config(
            br#"{"DataPortal.Mode":"Local","DataPortal.Mode":"Remote"}"#,
            WebMode::Local,
            None
        )
        .is_err());
    }

    #[test]
    fn phase3_preflight_distinguishes_addresses_instances_and_database_aliases() {
        let identity = DatabaseIdentity {
            oracle_source_hash: None,
            instance: "SQL-SERVER".into(),
            database: "MES_TEST".into(),
            address: Some("192.0.2.1".parse().unwrap()),
            port: Some(1433),
        };
        for (source, database, expected) in [
            ("192.0.2.1", "MES_TEST", true),
            ("TCP:192.0.2.1,1433", "MES_TEST", true),
            ("192.0.2.2", "MES_TEST", false),
            ("SQL-SERVER", "HANGFIRE", false),
            ("192.0.2.1,1434", "MES_TEST", false),
            ("SQL-SERVER\\Named", "MES_TEST", false),
        ] {
            assert_eq!(
                binding_matches(
                    &SqlBinding {
                        data_source: source.into(),
                        database: database.into()
                    },
                    &identity
                ),
                expected
            );
        }
        let value = json!({"ConnectionStrings@Section": {
            "MES":{"Name":"MES","ProviderName":"System.Data.SqlClient","ConnectionString":"test"},
            "hangfire":{"Name":"hangfire","ProviderName":"Microsoft.Data.SqlClient","ConnectionString":"test"}
        }, "RedisConnectionStrings":{"Name":"Redis"}});
        let mut bindings = Vec::new();
        collect_sql(&value, "WebClient", &mut bindings).unwrap();
        assert_eq!(
            bindings
                .into_iter()
                .map(|(alias, _, _)| alias)
                .collect::<BTreeSet<_>>(),
            BTreeSet::from(["WebClient/MES".into(), "WebClient/hangfire".into()])
        );
    }

    #[test]
    fn phase3_preflight_endpoints_use_local_probe_addresses_and_default_ports() {
        let urls = local_endpoints("http://*:1102;http://localhost:1102/;https://[::];").unwrap();
        assert_eq!(
            urls.iter()
                .map(Url::port_or_known_default)
                .collect::<Vec<_>>(),
            [Some(1102), Some(443)]
        );
        assert!(local_endpoints("http://example.invalid:1102").is_err());
    }
}
