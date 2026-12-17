use super::{credentials, TestEnvError};
use reqwest::Url;
use rmcp::schemars;
use rusqlite::{params, Connection, OptionalExtension, Row, TransactionBehavior};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use uuid::Uuid;

#[derive(
    Clone,
    Copy,
    Debug,
    Deserialize,
    Eq,
    Hash,
    Ord,
    PartialEq,
    PartialOrd,
    Serialize,
    schemars::JsonSchema,
)]
pub(super) enum Component {
    WebClient,
    WebApiHost,
    #[allow(
        clippy::upper_case_acronyms,
        reason = "Stable wire and resource identity"
    )]
    PDA,
}

#[derive(Clone, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Csharp {
    pub root: String,
    pub solution: String,
    pub build_config: String,
    pub platform: Option<String>,
}

#[derive(Clone, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct HostChoice {
    pub project_file: String,
    pub launch_profile: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_environment: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub working_directory: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probe: Option<HostProbe>,
}

#[derive(Clone, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct HostProbe {
    pub path: String,
    pub status: u16,
    pub marker: Option<String>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Account {
    alias: String,
    username: String,
    expected_org: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    credential_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    allowed_targets: Option<Vec<LoginTarget>>,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
enum LoginTarget {
    WebLocal,
    WebRun,
    WebExisting,
    PdaRun,
    PdaExisting,
    PdaShared,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ExistingLocalApi {
    url: String,
    evidence_source: EvidenceSource,
}

#[derive(Clone, Copy, Deserialize, PartialEq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) enum BackendSource {
    RunApi,
    ExistingApi,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Backend {
    pub source: BackendSource,
    pub url: Option<String>,
    identity_evidence: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence_source: Option<EvidenceSource>,
}

#[derive(Clone, Deserialize, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub(super) enum EvidenceSource {
    LocalConfig { path: String },
    IdentityEndpoint { url: String },
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize, schemars::JsonSchema)]
pub(super) enum WebMode {
    Local,
    Remote,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Web {
    #[serde(flatten)]
    pub host: HostChoice,
    pub mode: WebMode,
    pub auto_login: bool,
    account: Option<Account>,
    pub backend: Option<Backend>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Pda {
    pub root: String,
    pub script: String,
    pub login_file: String,
    pub home_route: String,
    pub backend: Option<Backend>,
    #[serde(default)]
    accounts: Vec<Account>,
}

#[derive(Clone, Copy, Deserialize, PartialEq, Serialize)]
pub(super) enum DatabaseEnvironment {
    #[serde(rename = "测试")]
    Test,
    #[serde(rename = "正式")]
    Production,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Database {
    pub connector_id: String,
    pub project: String,
    pub environment: DatabaseEnvironment,
    pub database_type: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub alias_targets: Vec<DatabaseAlias>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct DatabaseAlias {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub database_type: Option<String>,
    pub alias: String,
    pub project: String,
    pub connector_id: Option<String>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ProfileConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    accounts: Option<Vec<Account>>,
    components: Vec<Component>,
    pub csharp: Option<Csharp>,
    pub web: Option<Web>,
    pub api: Option<HostChoice>,
    pub pda: Option<Pda>,
    pub database: Option<Database>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    existing_local_api: Option<ExistingLocalApi>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProfileFilter {
    pub project_id: Option<i64>,
    pub environment: Option<u8>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProfileDraft {
    profile_id: Option<String>,
    expected_revision: Option<i64>,
    project_id: i64,
    environment: u8,
    name: String,
    config: ProfileConfig,
}

#[derive(Clone, Copy, Deserialize, Eq, Hash, PartialEq)]
#[serde(rename_all = "camelCase")]
enum Scope {
    Project,
    Web,
    Pda,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Consolidate {
    records: Vec<RecordVersion>,
    archive_ids: Vec<String>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RecordVersion {
    profile_id: String,
    revision: i64,
}

#[derive(Deserialize)]
struct SecretChange {
    scope: Scope,
    alias: String,
    password: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SaveRequest {
    rebind_from_project_id: Option<i64>,
    consolidate: Option<Consolidate>,
    draft: ProfileDraft,
    secrets: Vec<SecretChange>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ArchiveRequest {
    profile_id: String,
    expected_revision: i64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileItem {
    pub profile_id: String,
    project_id: i64,
    environment: u8,
    name: String,
    revision: i64,
    missing_fields: Vec<String>,
    last_status: Option<String>,
}

#[derive(Serialize)]
pub struct ProfileDetail {
    #[serde(flatten)]
    item: ProfileItem,
    config: ProfileConfig,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileInspection {
    #[serde(flatten)]
    item: ProfileItem,
    components: Vec<Component>,
    web_mode: Option<WebMode>,
    web_backend_source: Option<BackendSource>,
    web_auto_login: Option<bool>,
    pda_backend_source: Option<BackendSource>,
    database: Option<DatabaseInspection>,
    accounts: Vec<AccountInspection>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DatabaseInspection {
    connector_id: String,
    project: String,
    environment: DatabaseEnvironment,
    database_type: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountInspection {
    alias: String,
    identity_ready: bool,
    credential_available: bool,
    targets: Vec<LoginTarget>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct TemplateAccount {
    alias: String,
    expected_org: String,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct TemplateHost {
    project_file: String,
    launch_profile: String,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct TemplateCsharp {
    solution: String,
    build_config: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    platform: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct TemplateWeb {
    project_file: String,
    launch_profile: String,
    mode: WebMode,
    auto_login: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    backend_source: Option<BackendSource>,
    #[serde(skip_serializing_if = "Option::is_none")]
    account: Option<TemplateAccount>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct TemplatePda {
    script: String,
    login_file: String,
    home_route: String,
    backend_source: BackendSource,
    accounts: Vec<TemplateAccount>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProfileTemplate {
    format: String,
    version: u8,
    name: String,
    environment: u8,
    components: Vec<Component>,
    #[serde(skip_serializing_if = "Option::is_none")]
    csharp: Option<TemplateCsharp>,
    #[serde(skip_serializing_if = "Option::is_none")]
    api: Option<TemplateHost>,
    #[serde(skip_serializing_if = "Option::is_none")]
    web: Option<TemplateWeb>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pda: Option<TemplatePda>,
    database_aliases: Vec<String>,
}
pub(super) const TEMPLATE_LIMIT: u64 = 1024 * 1024;

impl TemplateAccount {
    fn project(a: &Account) -> Self {
        Self {
            alias: a.alias.clone(),
            expected_org: a.expected_org.clone(),
        }
    }
    fn valid(&self) -> bool {
        filled(&self.alias) && filled(&self.expected_org)
    }
}

impl ProfileTemplate {
    fn validate(&self) -> Result<(), TestEnvError> {
        use std::path::Path;
        let relative = |s: &str, ext: &str| {
            !s.contains([':', '\0'])
                && s.split(['/', '\\'])
                    .all(|part| filled(part) && !part.ends_with([' ', '.']))
                && super::scan::normalized_relative(Path::new(""), Path::new(s))
                    .is_some_and(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case(ext)))
        };
        let host = |p: &str, l: &str| relative(p, "csproj") && filled(l);
        let has_api = self.components.contains(&Component::WebApiHost);
        let has_web = self.components.contains(&Component::WebClient);
        let backend = |source: BackendSource| source != BackendSource::RunApi || has_api;
        let mut aliases = HashSet::new();
        let mut db = HashSet::new();
        validate_environment(self.environment)?;
        if self.format != "smom-test-environment"
            || self.version != 1
            || !filled(&self.name)
            || self.components.is_empty()
            || self.components.iter().collect::<HashSet<_>>().len() != self.components.len()
            || self.api.is_some() != has_api
            || self.web.is_some() != has_web
            || self.csharp.is_some() != (has_api || has_web)
            || self.pda.is_some() != self.components.contains(&Component::PDA)
            || self
                .csharp
                .as_ref()
                .is_some_and(|c| !relative(&c.solution, "sln") || !filled(&c.build_config))
            || self
                .api
                .as_ref()
                .is_some_and(|a| !host(&a.project_file, &a.launch_profile))
            || self.web.as_ref().is_some_and(|w| {
                !host(&w.project_file, &w.launch_profile)
                    || (w.mode == WebMode::Remote) != w.backend_source.is_some()
                    || w.backend_source.is_some_and(|s| !backend(s))
                    || w.auto_login != w.account.is_some()
                    || w.account.as_ref().is_some_and(|a| !a.valid())
            })
            || self.pda.as_ref().is_some_and(|p| {
                p.script != "dev"
                    || !relative(&p.login_file, "js")
                    || !p.home_route.starts_with('/')
                    || p.home_route.starts_with("//")
                    || p.home_route.contains([':', '?', '\\'])
                    || !backend(p.backend_source)
                    || p.accounts.is_empty()
                    || p.accounts
                        .iter()
                        .any(|a| !a.valid() || !aliases.insert(a.alias.trim()))
            })
            || self.database_aliases.len() > 32
            || self
                .database_aliases
                .iter()
                .any(|a| !filled(a) || !db.insert(a.trim().to_ascii_lowercase()))
        {
            return Err(invalid_input());
        }
        Ok(())
    }
    pub(super) fn bytes(&self) -> Result<Vec<u8>, TestEnvError> {
        self.validate()?;
        serde_json::to_vec_pretty(self)
            .ok()
            .filter(|v| v.len() as u64 <= TEMPLATE_LIMIT)
            .ok_or_else(invalid_input)
    }
    pub(super) fn parse(bytes: &[u8]) -> Result<Self, TestEnvError> {
        if bytes.len() as u64 > TEMPLATE_LIMIT {
            return Err(invalid_input());
        }
        let template: Self =
            serde_json::from_slice(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes))
                .map_err(|_| invalid_input())?;
        template.bytes()?;
        Ok(template)
    }
}
impl ProfileDetail {
    pub(super) fn template(
        &self,
        expected: Option<i64>,
    ) -> Result<(ProfileTemplate, i64), TestEnvError> {
        if expected.is_some_and(|r| r != self.item.revision) {
            return Err(conflict());
        }
        let c = &self.config;
        let api = c.components.contains(&Component::WebApiHost);
        let web = c.components.contains(&Component::WebClient);
        let template = ProfileTemplate {
            format: "smom-test-environment".into(),
            version: 1,
            name: self.item.name.clone(),
            environment: self.item.environment,
            components: c.components.clone(),
            csharp: c
                .csharp
                .as_ref()
                .filter(|_| api || web)
                .map(|v| TemplateCsharp {
                    solution: v.solution.clone(),
                    build_config: v.build_config.clone(),
                    platform: v.platform.clone(),
                }),
            api: c.api.as_ref().filter(|_| api).map(|v| TemplateHost {
                project_file: v.project_file.clone(),
                launch_profile: v.launch_profile.clone(),
            }),
            web: c.web.as_ref().filter(|_| web).map(|v| TemplateWeb {
                project_file: v.host.project_file.clone(),
                launch_profile: v.host.launch_profile.clone(),
                mode: v.mode,
                auto_login: v.auto_login,
                backend_source: v
                    .backend
                    .as_ref()
                    .filter(|_| v.mode == WebMode::Remote)
                    .map(|b| b.source),
                account: c
                    .accounts
                    .as_deref()
                    .unwrap_or(v.account.as_slice())
                    .iter()
                    .find(|a| {
                        v.auto_login
                            && a.allowed_targets.as_ref().is_none_or(|ts| {
                                ts.iter().any(|t| t.component() == Component::WebClient)
                            })
                    })
                    .map(TemplateAccount::project),
            }),
            pda: match c
                .pda
                .as_ref()
                .filter(|_| c.components.contains(&Component::PDA))
            {
                Some(v) => Some(TemplatePda {
                    script: v.script.clone(),
                    login_file: v.login_file.clone(),
                    home_route: v.home_route.clone(),
                    backend_source: v.backend.as_ref().ok_or_else(invalid_input)?.source,
                    accounts: c
                        .accounts
                        .as_deref()
                        .unwrap_or(&v.accounts)
                        .iter()
                        .filter(|a| {
                            a.allowed_targets
                                .as_ref()
                                .is_none_or(|ts| ts.iter().any(|t| t.component() == Component::PDA))
                        })
                        .map(TemplateAccount::project)
                        .collect(),
                }),
                None => None,
            },
            database_aliases: c
                .database
                .iter()
                .flat_map(|d| d.alias_targets.iter().map(|a| a.alias.clone()))
                .collect(),
        };
        template.bytes()?;
        Ok((template, self.item.revision))
    }
}

impl From<rusqlite::Error> for TestEnvError {
    fn from(_: rusqlite::Error) -> Self {
        Self::unavailable()
    }
}

pub(super) fn invalid_input() -> TestEnvError {
    TestEnvError::new("InvalidInput", "请核对名称、环境和配置字段")
}

pub(super) fn conflict() -> TestEnvError {
    TestEnvError::new("RevisionConflict", "配置已被更新，请重新打开后再保存")
}

pub(super) fn identifier(id: &str) -> Result<String, TestEnvError> {
    Uuid::parse_str(id)
        .map(|value| value.to_string())
        .map_err(|_| invalid_input())
}

pub(super) fn public_endpoint(value: &str) -> Result<String, TestEnvError> {
    let invalid_url = || {
        TestEnvError::new(
            "InvalidEndpoint",
            "请输入不含凭据、查询参数或片段的 HTTP(S) 地址，鉴权请另行填写",
        )
    };
    let value = value.trim();
    let authority = value
        .split_once("://")
        .map(|(_, tail)| tail.split('/').next().unwrap_or_default());
    if authority.is_none_or(|host| host.contains('@'))
        || value.contains(['\\', '{', '}', '$', '<', '>'])
        || value.chars().any(char::is_control)
    {
        return Err(invalid_url());
    }
    let url = Url::parse(value).map_err(|_| invalid_url())?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(invalid_url());
    }
    Ok(url.to_string())
}

fn validate_environment(environment: u8) -> Result<(), TestEnvError> {
    (1..=4)
        .contains(&environment)
        .then_some(())
        .ok_or_else(invalid_input)
}

fn validate_project(db: &Connection, project_id: i64) -> Result<(), TestEnvError> {
    let ready = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='t_project')",
        [],
        |row| row.get::<_, bool>(0),
    )?;
    if !ready {
        return Err(TestEnvError::new(
            "CoreDataNotReady",
            "项目库尚未初始化，请先打开项目页面",
        ));
    }
    let exists = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM t_project WHERE id=?1)",
        [project_id],
        |row| row.get::<_, bool>(0),
    )?;
    exists
        .then_some(())
        .ok_or_else(|| TestEnvError::new("MissingProject", "项目不存在，请重新绑定"))
}

impl ProfileConfig {
    // Legacy aliases were unique only within each client. Keep distinct bindings
    // separate, even when both clients happened to use the same visible name.
    fn project_accounts(&self) -> Vec<Account> {
        if let Some(accounts) = &self.accounts {
            return accounts.clone();
        }
        let mut result: Vec<Account> = Vec::new();
        let reserved: HashSet<_> = self
            .pda
            .iter()
            .flat_map(|p| &p.accounts)
            .map(|a| a.alias.trim())
            .collect();
        let web = self
            .web
            .iter()
            .filter_map(|w| w.account.as_ref())
            .map(|a| (Component::WebClient, a));
        let pda = self
            .pda
            .iter()
            .flat_map(|p| &p.accounts)
            .map(|a| (Component::PDA, a));
        for (component, original) in web.chain(pda) {
            let mut account = original.clone();
            let grants = if account.credential_ref.is_some() {
                account.grants(self, component)
            } else {
                Vec::new()
            };
            account.allowed_targets = Some(grants);
            let alias = original.alias.trim();
            account.alias = alias.to_owned();
            let mut suffix = 1;
            while result.iter().any(|a| a.alias == account.alias)
                || (suffix > 1 && reserved.contains(account.alias.as_str()))
            {
                account.alias = format!("{alias} (PDA {suffix})");
                suffix += 1;
            }
            result.push(account);
        }
        result
    }

    fn use_project_accounts(&mut self) {
        self.accounts = Some(self.project_accounts());
        if let Some(web) = &mut self.web {
            web.account = None;
        }
        if let Some(pda) = &mut self.pda {
            pda.accounts.clear();
        }
    }

    fn effective_backend(
        &self,
        component: Component,
        source: Option<BackendSource>,
    ) -> Result<Backend, TestEnvError> {
        let saved = match component {
            Component::WebClient => self.web.as_ref().and_then(|w| w.backend.as_ref()),
            Component::PDA => self.pda.as_ref().and_then(|p| p.backend.as_ref()),
            Component::WebApiHost => return Err(invalid_input()),
        };
        let endpoint = |raw: &str| {
            super::preflight::execute_endpoint(raw)
                .map_err(|_| TestEnvError::new("InvalidEndpoint", "请核对 API 地址"))
        };
        let missing = || TestEnvError::new("MissingDependency", "请补充后台目标");
        let selected = source
            .or_else(|| saved.map(|b| b.source))
            .ok_or_else(missing)?;
        if selected == BackendSource::RunApi {
            return Ok(Backend {
                source: selected,
                url: None,
                identity_evidence: None,
                evidence_source: None,
            });
        }
        if let Some(original) = saved.filter(|b| b.source == BackendSource::ExistingApi) {
            if let Some(raw) = original.url.as_deref().filter(|s| !s.trim().is_empty()) {
                let endpoint = endpoint(raw)?;
                if source.is_none() || super::preflight::local(&endpoint) {
                    let mut result = original.clone();
                    result.url = Some(endpoint.to_string());
                    result.identity_evidence = None;
                    return Ok(result);
                }
            }
        }
        let local = self.existing_local_api.as_ref().ok_or_else(missing)?;
        let url = endpoint(&local.url)?;
        if !super::preflight::local(&url)
            || !matches!(&local.evidence_source, EvidenceSource::LocalConfig { path } if local_path(path))
        {
            return Err(missing());
        }
        Ok(Backend {
            source: selected,
            url: Some(url.to_string()),
            evidence_source: Some(local.evidence_source.clone()),
            identity_evidence: None,
        })
    }

    fn sanitize(&mut self) -> Result<(), TestEnvError> {
        if let Some(api) = &mut self.existing_local_api {
            let url = super::preflight::execute_endpoint(&api.url)
                .map_err(|_| TestEnvError::new("InvalidEndpoint", "请核对 API 地址"))?;
            if !super::preflight::local(&url)
                || !matches!(&api.evidence_source,EvidenceSource::LocalConfig{path} if local_path(path))
            {
                return Err(invalid_input());
            }
            api.url = url.to_string();
        }
        if let Some(accounts) = &mut self.accounts {
            if self.web.as_ref().is_some_and(|w| w.account.is_some())
                || self.pda.as_ref().is_some_and(|p| !p.accounts.is_empty())
            {
                return Err(invalid_input());
            }
            let mut aliases = HashSet::new();
            for account in accounts {
                account.credential_ref = None;
                account.alias = if account.alias.trim().is_empty() {
                    account.username.trim().to_owned()
                } else {
                    account.alias.trim().to_owned()
                };
                if !filled(&account.alias)
                    || account.alias.chars().any(char::is_control)
                    || !aliases.insert(account.alias.clone())
                {
                    return Err(TestEnvError::new(
                        "InvalidInput",
                        "项目账号别名不能为空或重复",
                    ));
                }
            }
        }
        if self.components.iter().collect::<HashSet<_>>().len() != self.components.len() {
            return Err(invalid_input());
        }
        if let Some(web) = &mut self.web {
            sanitize_backend(&mut web.backend)?;
            if let Some(account) = &mut web.account {
                account.credential_ref = None;
            }
        }
        if let Some(pda) = &mut self.pda {
            sanitize_backend(&mut pda.backend)?;
            let mut aliases = HashSet::new();
            for account in &mut pda.accounts {
                account.credential_ref = None;
                let alias = account.alias.trim();
                if !alias.is_empty() && !aliases.insert(alias) {
                    return Err(TestEnvError::new("InvalidInput", "PDA 账户别名必须唯一"));
                }
            }
        }
        for id in self.database.iter_mut().map(|db| &mut db.connector_id) {
            if !id.trim().is_empty() {
                *id = identifier(id)?;
            }
        }
        Ok(())
    }

    fn missing_fields(&self) -> Vec<String> {
        let mut missing = Vec::new();
        let mut require = |present: bool, path: &str| {
            if !present {
                missing.push(path.to_string());
            }
        };
        let selected = |component| self.components.contains(&component);
        require(!self.components.is_empty(), "components");
        if selected(Component::WebApiHost) || selected(Component::WebClient) {
            require(
                self.csharp.as_ref().is_some_and(|item| filled(&item.root)),
                "csharp.root",
            );
            require(
                self.csharp
                    .as_ref()
                    .is_some_and(|item| filled(&item.solution)),
                "csharp.solution",
            );
            require(
                self.csharp
                    .as_ref()
                    .is_some_and(|item| filled(&item.build_config)),
                "csharp.buildConfig",
            );
        }
        if selected(Component::WebApiHost) {
            require(
                self.api
                    .as_ref()
                    .is_some_and(|host| filled(&host.project_file)),
                "api.projectFile",
            );
            require(
                self.api
                    .as_ref()
                    .is_some_and(|host| filled(&host.launch_profile)),
                "api.launchProfile",
            );
        }
        if selected(Component::WebClient) {
            require(self.web.is_some(), "web");
            if let Some(web) = &self.web {
                require(filled(&web.host.project_file), "web.projectFile");
                require(filled(&web.host.launch_profile), "web.launchProfile");
                if web.mode == WebMode::Remote {
                    require(self.backend_ready(Component::WebClient), "web.backend");
                }
                if web.auto_login {
                    require(
                        self.accounts
                            .as_deref()
                            .unwrap_or(web.account.as_slice())
                            .iter()
                            .any(|a| a.ready(self, Component::WebClient)),
                        "web.account",
                    );
                }
            }
        }
        if selected(Component::PDA) {
            require(self.pda.is_some(), "pda");
            if let Some(pda) = &self.pda {
                require(filled(&pda.root), "pda.root");
                require(filled(&pda.script), "pda.script");
                require(filled(&pda.login_file), "pda.loginFile");
                require(filled(&pda.home_route), "pda.homeRoute");
                require(self.backend_ready(Component::PDA), "pda.backend");
                require(
                    self.accounts
                        .as_deref()
                        .unwrap_or(&pda.accounts)
                        .iter()
                        .any(|a| a.ready(self, Component::PDA)),
                    "pda.accounts",
                );
            }
        }
        let shared_only = selected(Component::PDA)
            && !selected(Component::WebClient)
            && !selected(Component::WebApiHost)
            && self.default_target(Component::PDA) == Some(LoginTarget::PdaShared);
        if !self.components.is_empty() && !shared_only {
            require(self.database.is_some(), "database");
            if let Some(db) = &self.database {
                require(
                    db.environment == DatabaseEnvironment::Test,
                    "database.environment",
                );
                require(filled(&db.connector_id), "database.connectorId");
                require(filled(&db.project), "database.project");
                require(filled(&db.database_type), "database.databaseType");
            }
        }
        missing
    }
}

#[derive(Clone, Serialize)]
pub(super) struct Login {
    pub alias: String,
    pub username: String,
    pub expected_org: String,
    pub credential_ref: String,
    pub browser: String,
}

impl ProfileConfig {
    pub fn login(&self, component: Component) -> Result<Option<Login>, TestEnvError> {
        let account = match component {
            Component::WebClient => {
                let Some(web) = self.web.as_ref().filter(|web| web.auto_login) else {
                    return Ok(None);
                };
                web.account.as_ref()
            }
            Component::PDA => {
                let Some(pda) = self.pda.as_ref() else {
                    return Ok(None);
                };
                match pda.accounts.as_slice() {
                    [single] => Some(single),
                    _ => None,
                }
            }
            _ => return Ok(None),
        };
        let account = account
            .filter(|a| filled(&a.alias) && filled(&a.username) && filled(&a.expected_org))
            .ok_or_else(|| {
                TestEnvError::new("InvalidAccount", "请选择唯一的账号并填写账号编码和期望组织")
            })?;
        Ok(Some(Login {
            alias: account.alias.trim().to_string(),
            username: account.username.trim().to_string(),
            expected_org: account.expected_org.trim().to_string(),
            credential_ref: account
                .credential_ref
                .clone()
                .filter(|r| filled(r))
                .ok_or_else(|| {
                    TestEnvError::new("CredentialUnavailable", "请重新保存此账号的密码")
                })?,
            browser: String::new(),
        }))
    }
}

fn local_path(path: &str) -> bool {
    let bytes = path.as_bytes();
    bytes.len() > 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'/' | b'\\')
        && !path.chars().any(char::is_control)
}

fn filled(value: &str) -> bool {
    !value.trim().is_empty()
}

impl Account {
    fn ready(&self, cfg: &ProfileConfig, component: Component) -> bool {
        self.identity_ready()
            && self.credential_ref.as_deref().is_some_and(filled)
            && cfg
                .default_target(component)
                .is_some_and(|target| self.grants(cfg, component).contains(&target))
    }
}

impl ProfileConfig {
    fn backend_ready(&self, component: Component) -> bool {
        self.default_target(component)
            .is_some_and(|t| self.valid_target(t))
    }
}

fn sanitize_backend(backend: &mut Option<Backend>) -> Result<(), TestEnvError> {
    if let Some(backend) = backend {
        backend.identity_evidence = None;
        backend.url = backend
            .url
            .as_deref()
            .filter(|value| filled(value))
            .map(public_endpoint)
            .transpose()?;
        if let Some(EvidenceSource::IdentityEndpoint { url }) = &mut backend.evidence_source {
            *url = public_endpoint(url)?;
        }
    }
    Ok(())
}

fn profile_row(row: &Row<'_>) -> rusqlite::Result<(ProfileItem, String)> {
    Ok((
        ProfileItem {
            profile_id: row.get(0)?,
            project_id: row.get(1)?,
            environment: row.get(2)?,
            name: row.get(3)?,
            revision: row.get(4)?,
            missing_fields: Vec::new(),
            last_status: None,
        },
        row.get(5)?,
    ))
}

fn decode_profile(row: (ProfileItem, String)) -> Result<ProfileDetail, TestEnvError> {
    let (mut item, raw) = row;
    let config: ProfileConfig =
        serde_json::from_str(&raw).map_err(|_| TestEnvError::unavailable())?;
    item.missing_fields = config.missing_fields();
    Ok(ProfileDetail { item, config })
}

impl ProfileDetail {
    pub(super) fn reflect_credential_availability(&mut self, targets: &HashSet<String>) {
        self.config.use_project_accounts();
        for account in self.config.accounts.iter_mut().flatten() {
            if account
                .credential_ref
                .as_ref()
                .is_some_and(|target| !targets.contains(target))
            {
                account.credential_ref = None;
            }
        }
        self.item.missing_fields = self.config.missing_fields();
    }

    pub(super) fn inspect(self) -> ProfileInspection {
        let ProfileDetail { item, config } = self;
        let accounts = config
            .accounts
            .iter()
            .flatten()
            .map(|account| AccountInspection {
                alias: account.alias.trim().to_owned(),
                identity_ready: account.identity_ready(),
                credential_available: account.credential_ref.as_deref().is_some_and(filled),
                targets: config
                    .project_login_targets(true)
                    .into_iter()
                    .filter(|target| account.grants(&config, target.component()).contains(target))
                    .collect(),
            })
            .collect();
        ProfileInspection {
            item,
            components: config.components,
            web_mode: config.web.as_ref().map(|web| web.mode),
            web_backend_source: config
                .web
                .as_ref()
                .and_then(|web| web.backend.as_ref())
                .map(|backend| backend.source),
            web_auto_login: config.web.as_ref().map(|web| web.auto_login),
            pda_backend_source: config
                .pda
                .as_ref()
                .and_then(|pda| pda.backend.as_ref())
                .map(|backend| backend.source),
            database: config.database.map(|database| DatabaseInspection {
                connector_id: database.connector_id,
                project: database.project,
                environment: database.environment,
                database_type: database.database_type,
            }),
            accounts,
        }
    }
}

pub(super) fn list(
    db: &Connection,
    filter: ProfileFilter,
) -> Result<Vec<ProfileItem>, TestEnvError> {
    if let Some(environment) = filter.environment {
        validate_environment(environment)?;
    }
    let mut query = db.prepare(
        "SELECT p.id,p.project_id,p.environment,p.name,p.revision,p.config_json,
           (SELECT r.status FROM t_test_env_run r WHERE r.profile_id=p.id ORDER BY r.created_utc DESC,r.id DESC LIMIT 1)
         FROM t_test_env_profile p
         WHERE p.archived=0 AND (?1 IS NULL OR p.project_id=?1) AND (?2 IS NULL OR p.environment=?2)
         ORDER BY p.name COLLATE NOCASE, p.id",
    )?;
    let rows = query.query_map(params![filter.project_id, filter.environment], |row| {
        let (mut item, raw) = profile_row(row)?;
        item.last_status = row.get(6)?;
        Ok((item, raw))
    })?;
    let targets = credentials::active_business_targets();
    rows.map(|row| {
        let mut profile = decode_profile(row?)?;
        profile.reflect_credential_availability(&targets);
        Ok(profile.item)
    })
    .collect()
}

pub(super) fn get(db: &Connection, id: &str) -> Result<ProfileDetail, TestEnvError> {
    let id = identifier(id).map_err(|_| TestEnvError::invalid_profile())?;
    let row = db.query_row(
        "SELECT id,project_id,environment,name,revision,config_json FROM t_test_env_profile WHERE id=?1 AND archived=0",
        [id], profile_row,
    ).optional()?.ok_or_else(TestEnvError::invalid_profile)?;
    decode_profile(row)
}

pub(super) fn snapshot(
    db: &Connection,
    request: &super::run::StartRequest,
) -> Result<super::run::Snapshot, TestEnvError> {
    let detail = get(db, &request.profile_id)?;
    if request
        .expected_revision
        .is_some_and(|v| v != detail.item.revision)
    {
        return Err(conflict());
    }
    resolve_snapshot(
        db,
        detail,
        &request.components,
        request.web_client_mode,
        request.web_account_alias.as_deref(),
        request.pda_account_alias.as_deref(),
        request.web_auto_login,
        request.web_backend_source,
        request.pda_backend_source,
        &mut "",
    )
}

pub(super) enum CheckedSnapshot {
    Ready(super::run::Snapshot),
    Failed(super::preflight::CheckSummary),
}

pub(super) fn check_snapshot(
    db: &Connection,
    request: &super::preflight::CheckRequest,
) -> Result<CheckedSnapshot, TestEnvError> {
    let detail = get(db, &request.profile_id)?;
    let selected = request
        .components
        .clone()
        .unwrap_or_else(|| detail.config.components.clone());
    let revision = detail.item.revision;
    let mut field = "";
    match resolve_snapshot(
        db,
        detail,
        &selected,
        request.web_client_mode,
        request.web_account_alias.as_deref(),
        request.pda_account_alias.as_deref(),
        request.web_auto_login,
        request.web_backend_source,
        request.pda_backend_source,
        &mut field,
    ) {
        Ok(snapshot) => Ok(CheckedSnapshot::Ready(snapshot)),
        Err(e)
            if !field.is_empty()
                && matches!(
                    e.code.as_str(),
                    "InvalidAccount"
                        | "MissingDependency"
                        | "CredentialUnavailable"
                        | "InvalidEndpoint"
                        | "ProductionApi"
                        | "UnknownApiEnvironment"
                        | "InvalidConnector"
                        | "ConnectorUnavailable"
                ) =>
        {
            Ok(CheckedSnapshot::Failed(
                super::preflight::CheckSummary::rejected(
                    &request.profile_id,
                    revision,
                    selected,
                    field,
                    e,
                ),
            ))
        }
        Err(e) => Err(e),
    }
}

#[allow(clippy::too_many_arguments)]
fn resolve_snapshot(
    db: &Connection,
    ProfileDetail { item, mut config }: ProfileDetail,
    components: &[Component],
    mode: Option<WebMode>,
    web_alias: Option<&str>,
    pda_alias: Option<&str>,
    web_auto_login: Option<bool>,
    web_backend_source: Option<BackendSource>,
    pda_backend_source: Option<BackendSource>,
    field: &mut &'static str,
) -> Result<super::run::Snapshot, TestEnvError> {
    if components.is_empty()
        || components.iter().collect::<HashSet<_>>().len() != components.len()
        || (mode.is_some() && !components.contains(&Component::WebClient))
    {
        return Err(invalid_input());
    }
    let web_alias = web_alias.map(str::trim);
    let pda_alias = pda_alias.map(str::trim);
    if web_alias == Some("") || pda_alias == Some("") {
        return Err(invalid_input());
    }
    validate_project(db, item.project_id)?;
    let project_name: String = db.query_row(
        "SELECT coalesce(name,'') FROM t_project WHERE id=?1",
        [item.project_id],
        |row| row.get(0),
    )?;
    let has = |component| components.contains(&component);

    if components
        .iter()
        .any(|part| !config.components.contains(part))
        || (!has(Component::WebClient)
            && (web_auto_login.is_some() || web_backend_source.is_some()))
        || (!has(Component::PDA) && pda_backend_source.is_some())
    {
        return Err(invalid_input());
    }
    // Accept both the legacy PDA name and the disambiguated alias shown by get_profile.
    if config.accounts.is_none() && has(Component::PDA) && pda_alias.is_some() {
        let names = config.project_accounts();
        if let Some(pda) = &mut config.pda {
            let offset = names.len() - pda.accounts.len();
            for (a, projected) in pda.accounts.iter_mut().zip(&names[offset..]) {
                if pda_alias == Some(projected.alias.as_str()) {
                    a.alias.clone_from(&projected.alias);
                }
            }
        }
    }
    let pool = config.accounts.take();
    if has(Component::PDA) {
        *field = "pda.accounts";
        let pda = config
            .pda
            .as_mut()
            .ok_or_else(|| TestEnvError::new("InvalidAccount", "请先保存 PDA 配置和账号"))?;
        if pool.is_none() {
            if let Some(alias) = pda_alias {
                pda.accounts.retain(|a| a.alias.trim() == alias);
            }
            if pda.accounts.len() != 1 {
                return Err(TestEnvError::new("InvalidAccount", "请选择唯一的 PDA 账号"));
            }
        }
    } else {
        config.pda = None;
    }
    if !has(Component::WebClient) {
        config.web = None;
    }
    // Freeze legacy grants before this run changes mode or backend.
    let web_grants = config
        .web
        .as_ref()
        .and_then(|w| w.account.as_ref())
        .map(|a| a.grants(&config, Component::WebClient));
    let pda_grants = config
        .pda
        .as_ref()
        .and_then(|p| p.accounts.first())
        .map(|a| a.grants(&config, Component::PDA));
    let use_web = components.contains(&Component::WebClient);
    let remote =
        use_web && mode.or_else(|| config.web.as_ref().map(|w| w.mode)) == Some(WebMode::Remote);
    *field = "web.backend";
    if !remote && web_backend_source.is_some() {
        return Err(invalid_input());
    }
    let web_target = remote
        .then(|| config.effective_backend(Component::WebClient, web_backend_source))
        .transpose()?;
    *field = "pda.backend";
    let pda_target = components
        .contains(&Component::PDA)
        .then(|| config.effective_backend(Component::PDA, pda_backend_source))
        .transpose()?;

    for (name, backend) in [("web.backend", &web_target), ("pda.backend", &pda_target)] {
        *field = name;
        if backend
            .as_ref()
            .is_some_and(|b| b.source == BackendSource::RunApi)
            && !has(Component::WebApiHost)
        {
            return Err(TestEnvError::new(
                "MissingDependency",
                "使用本轮 API 时必须同时选择 WebApiHost",
            ));
        }
    }
    for (name, backend) in [("web.backend", &web_target), ("pda.backend", &pda_target)] {
        *field = name;
        if let Some(raw) = backend.as_ref().and_then(|backend| backend.url.as_deref()) {
            let endpoint = super::preflight::execute_endpoint(raw)?;
            super::preflight::shared_test_api(&endpoint)?;
        }
    }
    if let Some(web) = &mut config.web {
        web.mode = mode.unwrap_or(web.mode);
        // Project accounts imply login. Historical explicit MCP overrides remain replayable.
        web.auto_login = web_auto_login.unwrap_or(pool.is_some() || web.auto_login);
        web.backend = web_target;
        if !web.auto_login {
            web.account = None;
        } else if pool.is_none()
            && web_alias
                .is_some_and(|alias| web.account.as_ref().is_none_or(|a| a.alias.trim() != alias))
        {
            *field = "web.account";
            return Err(TestEnvError::new(
                "InvalidAccount",
                "配置中没有此 Web 账户别名",
            ));
        }
    }
    if let Some(pda) = &mut config.pda {
        pda.backend = pda_target;
    }
    if let Some(accounts) = pool {
        // Project accounts never enter the run snapshot as a list.
        let select = |component, alias: Option<&str>| -> Result<Account, TestEnvError> {
            let mut usable = accounts.iter().filter(|a| {
                a.ready(&config, component) && alias.is_none_or(|name| name == a.alias)
            });
            usable
                .next()
                .filter(|_| usable.next().is_none())
                .cloned()
                .ok_or_else(|| {
                    TestEnvError::new(
                        "InvalidAccount",
                        "请选择可用的项目账号。若账号不可用，请在项目设置中重新输入密码并保存",
                    )
                })
        };
        *field = "web.account";
        let web = config
            .web
            .as_ref()
            .is_some_and(|w| w.auto_login)
            .then(|| select(Component::WebClient, web_alias))
            .transpose()?;
        *field = "pda.accounts";
        let pda = has(Component::PDA)
            .then(|| select(Component::PDA, pda_alias))
            .transpose()?;
        if let Some(w) = &mut config.web {
            w.account = web;
        }
        if let Some(p) = &mut config.pda {
            p.accounts = pda.into_iter().collect();
        }
    } else {
        if let Some(a) = config.web.as_mut().and_then(|w| w.account.as_mut()) {
            a.allowed_targets = web_grants;
        }
        if let Some(a) = config.pda.as_mut().and_then(|p| p.accounts.first_mut()) {
            a.allowed_targets = pda_grants;
        }
    }
    config.existing_local_api = None;
    if !has(Component::WebApiHost) {
        config.api = None;
    }
    config.components = components.to_vec();
    for (component, name, account) in [
        (
            Component::WebClient,
            "web.account",
            config.web.as_ref().and_then(|w| w.account.as_ref()),
        ),
        (
            Component::PDA,
            "pda.accounts",
            config.pda.as_ref().and_then(|p| p.accounts.first()),
        ),
    ] {
        let grants = account
            .and_then(|a| a.allowed_targets.as_deref())
            .unwrap_or_default();
        *field = name;
        if config.login(component)?.is_some()
            && !config
                .default_target(component)
                .is_some_and(|t| grants.contains(&t))
        {
            return Err(TestEnvError::new(
                "InvalidAccount",
                "该账号不适用于当前测试环境，请重新输入密码并保存",
            ));
        }
    }
    if let Some(a) = config.web.as_mut().and_then(|w| w.account.as_mut()) {
        a.allowed_targets = None;
    }
    if let Some(p) = &mut config.pda {
        p.accounts[0].allowed_targets = None;
    }
    if !has(Component::WebClient) && !has(Component::WebApiHost) {
        config.csharp = None;
        if let Some(api) = config
            .pda
            .as_ref()
            .and_then(|p| p.backend.as_ref())
            .filter(|b| b.source == BackendSource::ExistingApi)
            .and_then(|b| b.url.as_deref())
            .and_then(|url| Url::parse(url).ok())
        {
            if super::preflight::shared_test_api(&api)? {
                config.database = None;
            }
        }
    }
    *field = "database";
    let mut credential_refs: Vec<_> = config
        .web
        .iter()
        .filter_map(|web| web.account.as_ref())
        .chain(config.pda.iter().flat_map(|pda| &pda.accounts))
        .filter_map(|account| account.credential_ref.clone())
        .collect();
    credential_refs.dedup();
    let connectors = profile_connectors(db, &config)?;
    credential_refs.extend(connectors.iter().filter_map(|c| c.credential_ref.clone()));
    credential_refs.sort_unstable();
    credential_refs.dedup();
    Ok(super::run::Snapshot {
        revision: item.revision,
        project_id: item.project_id,
        project_name,
        environment: item.environment,
        profile_name: item.name,
        components: components.to_vec(),
        config: serde_json::to_value(config).map_err(|_| TestEnvError::unavailable())?,
        connectors,
        credential_refs,
    })
}

pub(super) fn save(
    db: &mut Connection,
    created: &mut Vec<String>,
    request: SaveRequest,
) -> Result<ProfileDetail, TestEnvError> {
    let SaveRequest {
        mut draft,
        secrets,
        rebind_from_project_id,
        consolidate,
    } = request;
    let name = draft.name.trim();
    if name.is_empty() {
        return Err(invalid_input());
    }
    validate_environment(draft.environment)?;

    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    validate_project(&tx, draft.project_id)?;
    let (id, previous) = match draft.profile_id.as_deref() {
        Some(id) => {
            let id = identifier(id)?;
            let previous = get(&tx, &id).map_err(|error| {
                if error.code == "InvalidProfile" {
                    conflict()
                } else {
                    error
                }
            })?;
            if draft.expected_revision != Some(previous.item.revision) {
                return Err(conflict());
            }
            (id, Some(previous))
        }
        None if draft.expected_revision.is_none() => (Uuid::new_v4().to_string(), None),
        None => return Err(invalid_input()),
    };

    let occupied: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM t_test_env_profile WHERE project_id=?1 AND archived=0)",
        [draft.project_id],
        |r| r.get(0),
    )?;
    if previous.is_none() && occupied {
        return Err(conflict());
    }
    let inactive = |profile: &str| -> Result<(), TestEnvError> {
        let busy: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM t_test_env_run
              WHERE profile_id=?1 AND cleanup <> 'Complete')",
            [profile],
            |r| r.get(0),
        )?;
        if busy {
            return Err(conflict());
        }
        Ok(())
    };
    if let Some(source) = rebind_from_project_id {
        let prior = previous.as_ref().ok_or_else(invalid_input)?;
        if source != prior.item.project_id || consolidate.is_some() || !secrets.is_empty() {
            return Err(invalid_input());
        }
        if occupied
            || tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM t_project WHERE id=?1)",
                [source],
                |r| r.get::<_, bool>(0),
            )?
        {
            return Err(conflict());
        }
        inactive(&id)?;
        draft.environment = prior.item.environment;
        draft.config = prior.config.clone();
        draft.config.accounts = Some(vec![]);
        draft.config.database = None;
        draft.config.existing_local_api = None;
        if let Some(web) = &mut draft.config.web {
            web.account = None;
            web.backend = None;
        }
        if let Some(pda) = &mut draft.config.pda {
            pda.accounts.clear();
            pda.backend = None;
        }
    } else if previous
        .as_ref()
        .is_some_and(|p| p.item.project_id != draft.project_id)
    {
        return Err(conflict());
    }
    if let Some(batch) = consolidate {
        let prior = previous.as_ref().ok_or_else(invalid_input)?;
        if draft.environment != prior.item.environment || batch.archive_ids.is_empty() {
            return Err(conflict());
        }
        inactive(&id)?;
        let mut statement = tx.prepare(
            "SELECT id,revision,environment FROM t_test_env_profile
             WHERE project_id=?1 AND archived=0",
        )?;
        let mut known = statement
            .query_map([draft.project_id], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    (r.get::<_, i64>(1)?, r.get::<_, u8>(2)?),
                ))
            })?
            .collect::<rusqlite::Result<std::collections::HashMap<_, _>>>()?;
        let mut seen = HashSet::new();
        if known.len() != batch.records.len()
            || batch.records.iter().any(|record| {
                !seen.insert(&record.profile_id)
                    || known.get(&record.profile_id).map(|entry| entry.0) != Some(record.revision)
            })
        {
            return Err(conflict());
        }
        known.remove(&id);
        for id in batch.archive_ids {
            let (revision, env) = known.remove(&id).ok_or_else(conflict)?;
            if env != draft.environment {
                return Err(conflict());
            }
            inactive(&id)?;
            let changed = tx.execute(
                "UPDATE t_test_env_profile SET archived=1, revision=revision+1
                 WHERE id=?1 AND project_id=?2 AND environment=?3 AND revision=?4 AND archived=0",
                params![id, draft.project_id, draft.environment, revision],
            )?;
            if changed != 1 {
                return Err(conflict());
            }
        }
    }
    if previous
        .as_ref()
        .is_some_and(|p| p.config.accounts.is_some())
        && draft.config.accounts.is_none()
    {
        return Err(conflict());
    }
    draft.config.sanitize()?;
    validate_connector(
        &tx,
        draft
            .config
            .database
            .as_ref()
            .map(|database| database.connector_id.as_str()),
        "database-mcp",
    )?;
    if let Some(database) = &draft.config.database {
        let mut aliases = HashSet::new();
        if database.alias_targets.len() > 32 {
            return Err(invalid_input());
        }
        for target in &database.alias_targets {
            if !filled(&target.alias)
                || !filled(&target.project)
                || target.alias.chars().any(char::is_control)
                || !aliases.insert(target.alias.trim().to_ascii_lowercase())
            {
                return Err(invalid_input());
            }
            validate_connector(&tx, target.connector_id.as_deref(), "database-mcp")?;
        }
    }
    let old_config = previous
        .as_ref()
        .filter(|old| {
            old.item.project_id == draft.project_id && old.item.environment == draft.environment
        })
        .map(|old| &old.config);
    bind_credentials(&id, &mut draft.config, old_config, secrets, created)?;
    let config_json =
        serde_json::to_string(&draft.config).map_err(|_| TestEnvError::unavailable())?;
    if let Some(previous) = previous {
        let changed = tx.execute(
            "UPDATE t_test_env_profile SET project_id=?1,environment=?2,name=?3,config_json=?4,revision=revision+1
             WHERE id=?5 AND revision=?6 AND archived=0",
            params![draft.project_id, draft.environment, name, config_json, id, previous.item.revision],
        )?;
        if changed == 0 {
            return Err(conflict());
        }
    } else {
        tx.execute("INSERT INTO t_test_env_profile(id,project_id,environment,name,revision,config_json) VALUES(?1,?2,?3,?4,1,?5)",
            params![id, draft.project_id, draft.environment, name, config_json])?;
    }
    let mut saved = get(&tx, &id)?;
    tx.commit()?;
    saved.reflect_credential_availability(&credentials::active_business_targets());
    Ok(saved)
}

fn validate_connector(db: &Connection, id: Option<&str>, kind: &str) -> Result<(), TestEnvError> {
    let Some(id) = id.filter(|id| filled(id)) else {
        return Ok(());
    };
    let matches: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM t_test_env_connector WHERE id=?1 AND kind=?2)",
        params![id, kind],
        |row| row.get(0),
    )?;
    if matches {
        Ok(())
    } else {
        Err(TestEnvError::new(
            "InvalidConnector",
            "连接器不存在或类型不符，请重新选择",
        ))
    }
}

pub(super) fn archive(db: &mut Connection, request: ArchiveRequest) -> Result<(), TestEnvError> {
    let changed = db.execute("UPDATE t_test_env_profile SET archived=1,revision=revision+1 WHERE id=?1 AND revision=?2 AND archived=0",
        params![identifier(&request.profile_id)?, request.expected_revision])?;
    if changed == 0 {
        return Err(conflict());
    }
    Ok(())
}

fn same_backend(current: &Option<Backend>, previous: &Option<Backend>, same_api: bool) -> bool {
    match (current, previous) {
        (None, None) => true,
        (Some(current), Some(previous)) if current.source == previous.source => {
            match current.source {
                BackendSource::RunApi => same_api,
                BackendSource::ExistingApi => {
                    current.url == previous.url
                        && current.evidence_source == previous.evidence_source
                }
            }
        }
        _ => false,
    }
}

fn bind_credentials(
    id: &str,
    config: &mut ProfileConfig,
    old: Option<&ProfileConfig>,
    secrets: Vec<SecretChange>,
    created: &mut Vec<String>,
) -> Result<(), TestEnvError> {
    let mut changes = std::collections::HashMap::new();
    for secret in secrets {
        if secret.password.is_empty()
            || changes
                .insert((secret.scope, secret.alias), secret.password)
                .is_some()
        {
            return Err(invalid_input());
        }
    }

    let current = config.clone();
    let previous_pool = old.map(ProfileConfig::project_accounts).unwrap_or_default();
    let web = config
        .web
        .iter_mut()
        .filter_map(|w| w.account.as_mut())
        .map(|a| (Scope::Web, a));
    let pda = config
        .pda
        .iter_mut()
        .flat_map(|p| &mut p.accounts)
        .map(|a| (Scope::Pda, a));
    let project = config
        .accounts
        .iter_mut()
        .flatten()
        .map(|a| (Scope::Project, a));
    for (scope, account) in project.chain(web).chain(pda) {
        let component = match scope {
            Scope::Web => Some(Component::WebClient),
            Scope::Pda => Some(Component::PDA),
            Scope::Project => None,
        };
        let previous = old.and_then(|cfg| match scope {
            Scope::Web => cfg.web.as_ref()?.account.as_ref(),
            Scope::Pda => cfg
                .pda
                .as_ref()?
                .accounts
                .iter()
                .find(|a| a.alias == account.alias),
            Scope::Project => previous_pool.iter().find(|a| a.alias == account.alias),
        });
        let password = changes.remove(&(scope, account.alias.clone()));
        let original = previous
            .zip(old)
            .filter(|(a, _)| a.credential_ref.is_some())
            .map(|(a, cfg)| {
                component.map_or_else(
                    || a.allowed_targets.clone().unwrap_or_default(),
                    |c| a.grants(cfg, c),
                )
            })
            .unwrap_or_default();
        let mut requested = account.allowed_targets.take();
        if scope == Scope::Project && password.is_some() && requested.is_none() {
            let keep_shared = original.contains(&LoginTarget::PdaShared)
                && previous.is_some_and(|a| {
                    a.username == account.username && a.expected_org == account.expected_org
                })
                && old.is_some_and(|o| current.same_target(o, LoginTarget::PdaShared));
            requested = Some(current.project_login_targets(keep_shared));
        }
        let mut targets = requested.clone().unwrap_or_else(|| original.clone());
        if targets.iter().collect::<HashSet<_>>().len() != targets.len()
            || targets.iter().any(|t| {
                component.is_some_and(|c| t.component() != c)
                    || ((!original.contains(t))
                        && (password.is_none() || *t == LoginTarget::PdaShared))
            })
        {
            return Err(invalid_input());
        }
        if password.is_some() {
            if requested.is_none()
                || targets.is_empty()
                || !account.identity_ready()
                || targets.iter().any(|t| {
                    !current.valid_target(*t)
                        || (*t == LoginTarget::PdaShared
                            && !old.is_some_and(|o| current.same_target(o, *t)))
                })
            {
                return Err(invalid_input());
            }
        } else {
            targets.retain(|t| {
                previous.is_some_and(|a| {
                    a.alias == account.alias
                        && a.username == account.username
                        && a.expected_org == account.expected_org
                }) && old.is_some_and(|o| current.same_target(o, *t))
            });
        }
        account.credential_ref = None;
        if !targets.is_empty() {
            bind_account(id, account, previous, password, created)?;
        }
        account.allowed_targets = Some(targets);
    }
    if changes.is_empty() {
        Ok(())
    } else {
        Err(invalid_input())
    }
}

fn bind_account(
    id: &str,
    account: &mut Account,
    old: Option<&Account>,
    password: Option<String>,
    created: &mut Vec<String>,
) -> Result<(), TestEnvError> {
    if let Some(password) = password {
        let target = credentials::target(&format!("{id}/{}", Uuid::new_v4()));
        credentials::write(&target, password.as_bytes())?;
        account.credential_ref = Some(target.clone());
        created.push(target);
    } else {
        account.credential_ref = old.and_then(|a| a.credential_ref.clone());
    }
    Ok(())
}

impl LoginTarget {
    fn component(self) -> Component {
        match self {
            Self::WebLocal | Self::WebRun | Self::WebExisting => Component::WebClient,
            _ => Component::PDA,
        }
    }
}

impl Account {
    fn identity_ready(&self) -> bool {
        filled(&self.alias) && filled(&self.username) && filled(&self.expected_org)
    }
    fn grants(&self, cfg: &ProfileConfig, component: Component) -> Vec<LoginTarget> {
        self.allowed_targets
            .clone()
            .unwrap_or_else(|| cfg.default_target(component).into_iter().collect())
    }
}

impl ProfileConfig {
    fn default_target(&self, component: Component) -> Option<LoginTarget> {
        use LoginTarget::*;
        let web = component == Component::WebClient;
        if web && self.web.as_ref()?.mode == WebMode::Local {
            return Some(WebLocal);
        }
        let backend = self.effective_backend(component, None).ok()?;
        if backend.source == BackendSource::RunApi {
            return Some(if web { WebRun } else { PdaRun });
        }
        let url = Url::parse(backend.url.as_deref()?).ok()?;
        if super::preflight::local(&url) {
            Some(if web { WebExisting } else { PdaExisting })
        } else if !web && super::preflight::shared_test_api(&url).ok()? {
            Some(PdaShared)
        } else {
            None
        }
    }

    fn target_backend(&self, t: LoginTarget) -> Option<Backend> {
        use LoginTarget::*;
        let source = match t {
            WebLocal => return None,
            WebRun | PdaRun => Some(BackendSource::RunApi),
            WebExisting | PdaExisting => Some(BackendSource::ExistingApi),
            PdaShared => None,
        };
        self.effective_backend(t.component(), source).ok()
    }

    fn project_login_targets(&self, keep_shared: bool) -> Vec<LoginTarget> {
        use LoginTarget::*;
        let mut targets: Vec<_> = [WebLocal, WebRun, WebExisting, PdaRun, PdaExisting]
            .into_iter()
            .filter(|target| self.valid_target(*target))
            .collect();
        if keep_shared && self.valid_target(PdaShared) {
            targets.push(PdaShared);
        }
        targets
    }

    fn valid_target(&self, t: LoginTarget) -> bool {
        use LoginTarget::*;
        if !self.components.contains(&t.component())
            || (t.component() == Component::WebClient && self.web.is_none())
            || (t.component() == Component::PDA && self.pda.is_none())
        {
            return false;
        }
        match t {
            WebLocal => true,
            WebRun | PdaRun => {
                self.components.contains(&Component::WebApiHost) && self.api.is_some()
            }
            WebExisting | PdaExisting => {
                matches!(self.target_backend(t).and_then(|b|b.evidence_source),Some(EvidenceSource::LocalConfig{path}) if local_path(&path))
            }
            PdaShared => self.default_target(Component::PDA) == Some(PdaShared),
        }
    }

    fn same_target(&self, old: &Self, t: LoginTarget) -> bool {
        let same_csharp = self.csharp == old.csharp;
        let same_client = match t.component() {
            Component::WebClient => {
                same_csharp
                    && self
                        .web
                        .as_ref()
                        .zip(old.web.as_ref())
                        .is_some_and(|(a, b)| a.host == b.host)
            }
            Component::PDA => self
                .pda
                .as_ref()
                .zip(old.pda.as_ref())
                .is_some_and(|(a, b)| {
                    a.root == b.root && a.script == b.script && a.login_file == b.login_file
                }),
            _ => false,
        };
        same_client
            && self.valid_target(t)
            && old.valid_target(t)
            && same_backend(
                &self.target_backend(t),
                &old.target_backend(t),
                same_csharp && self.api == old.api,
            )
    }
}

pub(super) fn collect_unused_credentials(db: &Connection) {
    let Ok(references) = committed_references(db) else {
        return;
    };
    let Ok(targets) = credentials::list_business_targets() else {
        return;
    };
    for target in targets {
        if !references.contains(&target) {
            let _ = credentials::delete(&target);
        }
    }
}

pub(super) fn committed_references(db: &Connection) -> Result<HashSet<String>, TestEnvError> {
    super::store::validate_current(db)?;
    let mut references = HashSet::new();
    let mut profiles = db.prepare("SELECT config_json FROM t_test_env_profile")?;
    for raw in profiles.query_map([], |row| row.get::<_, String>(0))? {
        let config: ProfileConfig =
            serde_json::from_str(&raw?).map_err(|_| TestEnvError::unavailable())?;
        references.extend(
            config
                .accounts
                .into_iter()
                .flatten()
                .filter_map(|a| a.credential_ref),
        );
        references.extend(
            config
                .web
                .and_then(|web| web.account)
                .and_then(|account| account.credential_ref),
        );
        references.extend(
            config
                .pda
                .into_iter()
                .flat_map(|pda| pda.accounts)
                .filter_map(|account| account.credential_ref),
        );
    }
    let mut connectors = db.prepare(
        "SELECT credential_ref FROM t_test_env_connector WHERE credential_ref IS NOT NULL",
    )?;
    for target in connectors.query_map([], |row| row.get::<_, String>(0))? {
        references.insert(target?);
    }
    let mut runs = db.prepare(
        "SELECT snapshot_json FROM t_test_env_run r WHERE cleanup != 'Complete'
         OR EXISTS (SELECT 1 FROM t_test_env_resource s WHERE s.run_id=r.id
                    AND s.phase NOT IN ('Released','Detached'))",
    )?;
    for raw in runs.query_map([], |row| row.get::<_, String>(0))? {
        let snapshot: super::run::SnapshotReferences =
            serde_json::from_str(&raw?).map_err(|_| TestEnvError::unavailable())?;
        references.extend(snapshot.credential_refs);
    }
    Ok(references)
}

fn profile_connectors(
    db: &Connection,
    config: &ProfileConfig,
) -> Result<Vec<super::run::SnapshotConnector>, TestEnvError> {
    let mut connectors = Vec::new();
    for id in config.database.iter().map(|db| &db.connector_id).chain(
        config
            .database
            .iter()
            .flat_map(|db| &db.alias_targets)
            .filter_map(|alias| alias.connector_id.as_ref()),
    ) {
        if !id.is_empty()
            && !connectors
                .iter()
                .any(|entry: &super::run::SnapshotConnector| &entry.item.id == id)
        {
            let (connector, credential) = super::connector::get(db, id)?;
            connectors.push(super::run::SnapshotConnector {
                item: connector,
                credential_ref: credential,
            });
        }
    }
    Ok(connectors)
}

pub(super) fn api_database(
    db: &Connection,
    id: &str,
) -> Result<(Database, Vec<super::run::SnapshotConnector>), TestEnvError> {
    let config = get(db, id)?.config;
    let connectors = profile_connectors(db, &config)?;
    Ok((config.database.ok_or_else(invalid_input)?, connectors))
}

pub(super) enum ApiLocation {
    Project(Csharp, HostChoice),
    Existing(Backend),
}

pub(super) fn api_location(db: &Connection, id: &str) -> Result<(i64, ApiLocation), TestEnvError> {
    use LoginTarget::*;
    let ProfileDetail { item, config } = get(db, id)?;
    let location = if config.components.contains(&Component::WebApiHost) {
        ApiLocation::Project(
            config.csharp.ok_or_else(invalid_input)?,
            config.api.ok_or_else(invalid_input)?,
        )
    } else {
        let mut candidates = [WebExisting, PdaExisting]
            .into_iter()
            .filter(|&t| config.valid_target(t))
            .filter_map(|t| config.target_backend(t));
        let first = candidates.next().ok_or_else(invalid_input)?;
        if candidates.any(|b| b.url != first.url || b.evidence_source != first.evidence_source) {
            return Err(invalid_input());
        }
        ApiLocation::Existing(first)
    };
    Ok((item.revision, location))
}

pub(super) fn api_login(
    db: &Connection,
    id: &str,
    revision: i64,
    existing: Option<&Backend>,
    name: &str,
) -> Result<Login, TestEnvError> {
    use LoginTarget::*;
    let invalid = || TestEnvError::new("InvalidAccount", "请指定唯一且获目标授权的项目登录名");
    let ProfileDetail { item, config } = get(db, id)?;
    if item.revision != revision {
        return Err(conflict());
    }
    let accounts = config.project_accounts();
    let mut hits = accounts.iter().filter(|a| a.username.trim() == name.trim());
    let a = hits
        .next()
        .filter(|a| hits.next().is_none() && a.identity_ready())
        .ok_or_else(invalid)?;
    let targets = if existing.is_some() {
        [WebExisting, PdaExisting]
    } else {
        [WebRun, PdaRun]
    };
    if !targets.into_iter().any(|t| {
        config.valid_target(t)
            && a.grants(&config, t.component()).contains(&t)
            && existing.is_none_or(|b| {
                config
                    .target_backend(t)
                    .is_some_and(|v| v.url == b.url && v.evidence_source == b.evidence_source)
            })
    }) {
        return Err(invalid());
    }
    let credential_ref = a
        .credential_ref
        .clone()
        .filter(|r| credentials::active_business_targets().contains(r))
        .ok_or_else(|| TestEnvError::new("CredentialUnavailable", "请重新保存测试凭据"))?;
    Ok(Login {
        alias: a.alias.clone(),
        username: a.username.trim().into(),
        expected_org: a.expected_org.trim().into(),
        credential_ref,
        browser: String::new(),
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn phase6_transfer_roundtrip_and_rejections() {
        let setup = |project: i64| {
            let mut db = Connection::open_in_memory().unwrap();
            super::super::store::migrate(&mut db).unwrap();
            db.execute_batch("CREATE TABLE t_project(id INTEGER PRIMARY KEY)")
                .unwrap();
            db.execute("INSERT INTO t_project VALUES(?)", [project])
                .unwrap();
            db
        };
        let mut source = setup(7);
        let mut target = setup(8);
        let expected = json!({"format":"smom-test-environment","version":1,"name":"Demo","environment":2,
        "components":["WebApiHost"],"csharp":{"solution":"Demo.sln","buildConfig":"Debug"},
        "api":{"projectFile":"Api/Host.csproj","launchProfile":"http"},"databaseAliases":[]});
        let draft = |project: i64, root: &str, template: &serde_json::Value| {
            let mut config = json!({"components":template["components"],"csharp":template["csharp"],"api":template["api"]});
            config["csharp"]["root"] = json!(root);
            serde_json::from_value(json!({"draft":{"projectId":project,"name":template["name"],"environment":template["environment"],"config":config},"secrets":[]})).unwrap()
        };
        let first = save(&mut source, &mut vec![], draft(7, "C:/source", &expected)).unwrap();
        assert_eq!(
            first.template(Some(2)).err().unwrap().code,
            "RevisionConflict"
        );
        let bytes = first.template(Some(1)).unwrap().0.bytes().unwrap();
        let parsed = ProfileTemplate::parse(&bytes).unwrap();
        let portable = serde_json::to_value(parsed).unwrap();
        assert_eq!(portable, expected);
        let second = save(&mut target, &mut vec![], draft(8, "D:/target", &portable)).unwrap();
        assert_ne!(first.item.profile_id, second.item.profile_id);
        for (db, p) in [(&source, first), (&target, second)] {
            let read = get(db, &p.item.profile_id).unwrap();
            assert_eq!(read.template(Some(1)).unwrap().0.bytes().unwrap(), bytes);
        }
        let rejects = |v: &serde_json::Value| {
            assert!(ProfileTemplate::parse(&serde_json::to_vec(v).unwrap()).is_err())
        };
        rejects(&json!({
            "version": 1, "exportedAt": "2026-12-14T00:00:00Z",
            "items": [{"project":{"code":"fixture"},"appconfig":{"environment":2},"servers":[]}]
        }));
        for (ptr, v) in [
            ("/version", json!(2)),
            ("/environment", json!(0)),
            ("/api", json!(null)),
            ("/components", json!(["WebApiHost", "WebApiHost"])),
            ("/csharp/solution", json!("../Demo.sln")),
            ("/api/projectFile", json!("C:/Api.csproj")),
            ("/api/projectFile", json!("//host/share/a.csproj")),
        ] {
            let mut bad = expected.clone();
            *bad.pointer_mut(ptr).unwrap() = v;
            rejects(&bad);
        }
        let mut bad = expected.clone();
        bad["api"]["probe"] = json!({"token":"synthetic"});
        rejects(&bad);
        let account = json!({"alias":"a","expectedOrg":"1012"});
        let mut pda = json!({"format":"smom-test-environment","version":1,"name":"PDA","environment":2,
        "components":["PDA"],"databaseAliases":[],"pda":{"script":"dev","loginFile":"login.js","homeRoute":"/home","backendSource":"existingApi","accounts":[account]}});
        assert!(ProfileTemplate::parse(&serde_json::to_vec(&pda).unwrap()).is_ok());
        pda["pda"]["backendSource"] = json!("runApi");
        rejects(&pda);
        pda["pda"]["backendSource"] = json!("existingApi");
        pda["pda"]["accounts"] = json!([account, account]);
        rejects(&pda);
        let path = std::env::temp_dir().join(format!("{}.json", Uuid::new_v4()));
        let name = path.to_str().unwrap();
        super::super::commands::write_template(name, &bytes).unwrap();
        assert!(super::super::commands::write_template(name, b"bad").is_err());
        assert_eq!(
            super::super::commands::read_template(name)
                .unwrap()
                .bytes()
                .unwrap(),
            bytes
        );
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn phase6_transfer_account_is_portable() {
        let value = json!({"alias":"web-a","expectedOrg":"1012"});
        let account: TemplateAccount = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(serde_json::to_value(account).unwrap(), value);
        for key in ["username", "credentialRef", "password", "token"] {
            let mut input = value.clone();
            input[key] = json!("synthetic");
            assert!(serde_json::from_value::<TemplateAccount>(input).is_err());
        }
    }

    use super::*;
    use serde_json::json;

    #[test]
    fn phase1_profiles_web_local_and_remote_host_requirements() {
        let mut value = json!({"components":["WebClient"],
            "csharp":{"root":"src","solution":"App.sln","buildConfig":"Debug"},
            "web":{"mode":"Local","autoLogin":false,"projectFile":"WebClient.csproj","launchProfile":"http"}});
        let config: ProfileConfig = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(config.missing_fields(), ["database"]);
        value["web"]["mode"] = json!("Remote");
        value["web"]["projectFile"] = json!("");
        let config: ProfileConfig = serde_json::from_value(value).unwrap();
        assert_eq!(
            config.missing_fields(),
            ["web.projectFile", "web.backend", "database"]
        );
    }

    #[test]
    fn phase1_profiles_save_with_revision_and_project_validation() {
        let mut db = Connection::open_in_memory().unwrap();
        super::super::store::migrate(&mut db).unwrap();
        let mut created = Vec::new();
        let mut draft = json!({"draft":{"projectId":7,"environment":2,"name":"Synthetic",
            "config":{"components":["WebApiHost"],"api":{"projectFile":"Host.csproj","launchProfile":"http"}}},"secrets":[]});
        let from_json = |value| serde_json::from_value::<SaveRequest>(value).unwrap();
        assert_eq!(
            save(&mut db, &mut created, from_json(draft.clone()))
                .err()
                .unwrap()
                .code,
            "CoreDataNotReady"
        );
        db.execute_batch(
            "CREATE TABLE t_project(id INTEGER PRIMARY KEY); INSERT INTO t_project VALUES(7),(8);",
        )
        .unwrap();
        let profile = save(&mut db, &mut created, from_json(draft.clone())).unwrap();
        assert_eq!(profile.item.revision, 1);
        assert!(!profile
            .item
            .missing_fields
            .iter()
            .any(|path| path.contains("account")));
        let duplicate = save(&mut db, &mut created, from_json(draft.clone()));
        assert_eq!(duplicate.err().unwrap().code, "RevisionConflict");
        let mut moved = draft.clone();
        moved["draft"]["profileId"] = json!(profile.item.profile_id);
        moved["draft"]["expectedRevision"] = json!(1);
        moved["draft"]["projectId"] = json!(8);
        moved["rebindFromProjectId"] = json!(7);
        assert!(save(&mut db, &mut created, from_json(moved)).is_err());
        db.execute("DELETE FROM t_project WHERE id=7", []).unwrap();
        draft["draft"]["profileId"] = json!(profile.item.profile_id);
        draft["draft"]["expectedRevision"] = json!(1);
        assert_eq!(
            save(&mut db, &mut created, from_json(draft.clone()))
                .err()
                .unwrap()
                .code,
            "MissingProject"
        );
        draft["draft"]["projectId"] = json!(8);
        assert!(save(&mut db, &mut created, from_json(draft.clone())).is_err());
        draft["rebindFromProjectId"] = json!(7);
        let modified = save(&mut db, &mut created, from_json(draft.clone())).unwrap();
        assert_eq!(modified.item.revision, 2);
        assert_eq!(
            save(&mut db, &mut created, from_json(draft))
                .err()
                .unwrap()
                .code,
            "RevisionConflict"
        );
        archive(
            &mut db,
            ArchiveRequest {
                profile_id: profile.item.profile_id,
                expected_revision: 2,
            },
        )
        .unwrap();
        assert!(list(
            &db,
            ProfileFilter {
                project_id: None,
                environment: None
            }
        )
        .unwrap()
        .is_empty());
    }

    #[test]
    fn phase1_profiles_drops_untrusted_references_and_urls() {
        let mut cfg: ProfileConfig = serde_json::from_value(json!({
            "components":["WebClient"],
            "web":{"projectFile":"WebClient.csproj","launchProfile":"WebClient",
                   "mode":"Local","autoLogin":false,"backend":{"source":"runApi"}},
            "existingLocalApi":{"url":"https://example.invalid/",
                "evidenceSource":{"kind":"localConfig","path":"config.json"}}
        }))
        .unwrap();
        assert!(cfg.sanitize().is_err());

        let mut config: ProfileConfig = serde_json::from_value(json!({"components":["PDA"],
            "pda":{"root":"pda","script":"dev","loginFile":"login.js","homeRoute":"/home",
                "backend":{"source":"existingApi","url":"https://example.invalid/mcp"},
                "accounts":[{"alias":"tester","username":"synthetic","expectedOrg":"test","credentialRef":"untrusted"}]}})).unwrap();
        config.sanitize().unwrap();
        assert!(config.pda.unwrap().accounts[0].credential_ref.is_none());
        for url in [
            "https://user:synthetic@example.invalid",
            "http://example.invalid?opaque=synthetic",
            "https://example.invalid/#synthetic",
        ] {
            let error = public_endpoint(url).unwrap_err();
            assert_eq!(error.code, "InvalidEndpoint");
            assert!(!error.message.contains("synthetic"));
        }
    }
    #[test]
    fn phase4_preflight_account_selection_matches_start_and_has_no_side_effects() {
        let mut db = Connection::open_in_memory().unwrap();
        crate::workspace::initialize(&mut db).unwrap();
        super::super::store::migrate(&mut db).unwrap();
        db.execute_batch(
            "CREATE TABLE t_project(id INTEGER,name TEXT); INSERT INTO t_project VALUES(7,'test');",
        )
        .unwrap();
        let id = Uuid::nil().to_string();
        let mut config = json!({"components":["PDA"],"pda":{
            "root":"pda","script":"dev","loginFile":"login.js","homeRoute":"/","browser":"test",
            "backend":{"source":"existingApi","url":"http://10.2.200.50:8030/"},
            "accounts":[{"alias":"A","username":"a","expectedOrg":"org"},{"alias":"B","username":"b","expectedOrg":"org","credentialRef":"saved"}]}});
        db.execute(
            "INSERT INTO t_test_env_profile VALUES(?1,7,1,'test',1,?2,0)",
            params![id, config.to_string()],
        )
        .unwrap();
        let input = |alias: Option<&str>| json!({"profileId":id,"components":["PDA"],"pdaAccountAlias":alias});
        let check = |alias| check_snapshot(&db, &serde_json::from_value(input(alias)).unwrap());
        let start = |alias| {
            let mut data = input(alias);
            data["requestId"] = json!(Uuid::nil().to_string());
            snapshot(&db, &serde_json::from_value(data).unwrap())
        };
        let rejected = |alias, code: &str, field: &str| {
            let CheckedSnapshot::Failed(summary) = check(alias).unwrap() else {
                panic!("expected invalid selection")
            };
            assert!(!summary.can_start);
            assert_eq!(summary.checks[0].code, code);
            assert_eq!(summary.checks[0].field.as_deref(), Some(field));
            assert_eq!(start(alias).err().unwrap().code, code);
        };
        let counts = || {
            db.query_row("SELECT (SELECT count(*) FROM t_test_env_run),(SELECT count(*) FROM t_test_env_resource),(SELECT count(*) FROM t_test_env_mutation)",
            [],|r|Ok([r.get::<_,i64>(0)?,r.get(1)?,r.get(2)?])).unwrap()
        };
        let before = counts();
        for alias in [None, Some("unknown")] {
            rejected(alias, "InvalidAccount", "pda.accounts");
        }
        rejected(Some("A"), "CredentialUnavailable", "pda.accounts");
        assert_eq!(check(Some(" ")).err().unwrap().code, "InvalidInput");
        let CheckedSnapshot::Ready(selected) = check(Some(" B ")).unwrap() else {
            panic!("expected account B")
        };
        assert_eq!(selected.config, start(Some("B")).unwrap().config);
        assert_eq!(selected.credential_refs, ["saved"]);
        assert!(selected.config["csharp"].is_null());
        assert!(selected.config["database"].is_null());
        config["pda"]["backend"]["source"] = json!("runApi");
        let update = |cfg: &serde_json::Value| {
            db.execute(
                "UPDATE t_test_env_profile SET revision=revision+1,config_json=?1",
                [cfg.to_string()],
            )
            .unwrap()
        };
        update(&config);
        rejected(Some("B"), "MissingDependency", "pda.backend");
        config["pda"]["accounts"][0]["alias"] = json!("B");
        update(&config);
        rejected(Some("B"), "InvalidAccount", "pda.accounts");
        assert_eq!(before, counts());
    }

    #[test]
    fn phase4_preflight_api_only_and_web_override_discard_inactive_credentials() {
        let mut db = Connection::open_in_memory().unwrap();
        super::super::store::migrate(&mut db).unwrap();
        db.execute_batch(
            "CREATE TABLE t_project(id INTEGER,name TEXT); INSERT INTO t_project VALUES(7,'test');",
        )
        .unwrap();
        let id = Uuid::nil().to_string();
        let mut config = json!({"components":["WebClient","WebApiHost"],"web":{
            "mode":"Remote","autoLogin":true,"projectFile":"WebClient.csproj","launchProfile":"http",
            "backend":{"source":"runApi"},"account":{"alias":"a","username":"a","expectedOrg":"org","credentialRef":"secret-ref"}}});
        db.execute(
            "INSERT INTO t_test_env_profile VALUES(?1,7,1,'test',1,?2,0)",
            params![id, config.to_string()],
        )
        .unwrap();
        let result = |component: &str, mode: Option<WebMode>| {
            resolve_snapshot(
                &db,
                get(&db, &id).unwrap(),
                &[if component == "api" {
                    Component::WebApiHost
                } else {
                    Component::WebClient
                }],
                mode,
                Some("a"),
                Some("x"),
                None,
                None,
                None,
                &mut "",
            )
        };
        let request = serde_json::from_value(json!({
            "profileId":id,"components":["WebClient"]
        }))
        .unwrap();
        let CheckedSnapshot::Failed(summary) = check_snapshot(&db, &request).unwrap() else {
            panic!("Remote runApi requires WebApiHost")
        };
        assert!(!summary.can_start);
        assert_eq!(summary.checks[0].code, "MissingDependency");
        assert_eq!(summary.checks[0].field.as_deref(), Some("web.backend"));
        let runs: i64 = db
            .query_row("SELECT count(*) FROM t_test_env_run", [], |row| row.get(0))
            .unwrap();
        assert_eq!(runs, 0);
        let api = result("api", None).unwrap();
        assert!(
            api.credential_refs.is_empty()
                && api.config["pda"].is_null()
                && api.config["web"].is_null()
        );
        assert_eq!(
            result("web", Some(WebMode::Local)).err().unwrap().code,
            "InvalidAccount"
        );
        config["web"]["autoLogin"] = json!(false);
        db.execute(
            "UPDATE t_test_env_profile SET config_json=?1",
            [config.to_string()],
        )
        .unwrap();
        let web = result("web", Some(WebMode::Local)).unwrap();
        assert!(
            web.credential_refs.is_empty()
                && web.config["web"]["account"].is_null()
                && web.config["web"]["backend"].is_null()
        );
    }
    #[test]
    fn phase1_profiles_permissions_are_scoped_to_original_identity_and_target() {
        let original:ProfileConfig=serde_json::from_value(json!({
          "components":["WebClient","WebApiHost"],
          "api":{"projectFile":"Api.csproj","launchProfile":"Api"},
          "existingLocalApi":{"url":"http://localhost:5050/", "evidenceSource":{"kind":"localConfig","path":"C:/Demo/a.json"}},
          "web":{"projectFile":"Web.csproj","launchProfile":"Web","mode":"Local","autoLogin":false,
          "backend":{"source":"runApi"},"account":{"alias":"A","username":"a","expectedOrg":"1","credentialRef":"saved","allowedTargets":["webLocal","webRun","webExisting"]}}
        })).unwrap();
        let bind = |cfg: &mut ProfileConfig, old: &ProfileConfig| {
            cfg.sanitize().unwrap();
            bind_credentials("id", cfg, Some(old), vec![], &mut vec![])
        };
        let mut changed = original.clone();
        changed.existing_local_api.as_mut().unwrap().evidence_source =
            EvidenceSource::LocalConfig {
                path: "C:/Demo/b.json".into(),
            };
        bind(&mut changed, &original).unwrap();
        let account = changed.web.as_ref().unwrap().account.as_ref().unwrap();
        assert_eq!(account.credential_ref.as_deref(), Some("saved"));
        assert_eq!(
            serde_json::to_value(&account.allowed_targets).unwrap(),
            json!(["webLocal", "webRun"])
        );
        let mut expanded = original.clone();
        assert!(bind(&mut expanded, &changed).is_err());
        for identity in [true, false] {
            let mut cfg = original.clone();
            let a = cfg.web.as_mut().unwrap().account.as_mut().unwrap();
            if identity {
                a.username = "other".into();
            } else {
                a.allowed_targets = Some(vec![]);
            }
            bind(&mut cfg, &original).unwrap();
            let a = cfg.web.unwrap().account.unwrap();
            assert!(a.credential_ref.is_none() && a.allowed_targets.unwrap().is_empty());
        }
        let mut legacy = original.clone();
        legacy
            .web
            .as_mut()
            .unwrap()
            .account
            .as_mut()
            .unwrap()
            .allowed_targets = None;
        let mut remote = legacy.clone();
        remote.web.as_mut().unwrap().mode = WebMode::Remote;
        bind(&mut remote, &legacy).unwrap();
        assert_eq!(
            serde_json::to_value(remote.web.unwrap().account.unwrap().allowed_targets).unwrap(),
            json!(["webLocal"])
        );
    }

    #[test]
    fn phase1_profiles_concurrent_create_keeps_one() {
        let path = std::env::temp_dir().join(format!("profile-{}.sqlite", Uuid::new_v4()));
        let mut a = Connection::open(&path).unwrap();
        super::super::store::migrate(&mut a).unwrap();
        a.execute_batch(
            "CREATE TABLE t_project(id INTEGER PRIMARY KEY, name TEXT);
                     INSERT INTO t_project VALUES(7,'Demo');",
        )
        .unwrap();
        let mut b = Connection::open(&path).unwrap();
        let gate = std::sync::Barrier::new(2);
        let create = |db: &mut Connection| {
            db.busy_timeout(std::time::Duration::from_secs(5)).unwrap();
            let req: SaveRequest = serde_json::from_value(json!({
                "draft":{"projectId":7,"name":"Demo","environment":1,
                    "config":{"components":["WebApiHost"]}},"secrets":[]
            }))
            .unwrap();
            gate.wait();
            save(db, &mut Vec::new(), req).err().map(|e| e.code)
        };
        let mut results = std::thread::scope(|s| {
            let other = s.spawn(|| create(&mut b));
            [create(&mut a), other.join().unwrap()]
        });
        results.sort();
        assert_eq!(results, [None, Some("RevisionConflict".to_owned())]);
        let n: i64 = a
            .query_row(
                "SELECT count(*) FROM t_test_env_profile
        WHERE project_id=7 AND archived=0",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 1);
        drop((a, b));
        std::fs::remove_file(path).unwrap();
    }
    #[test]
    fn phase4_preflight_two_sources_same_profile() {
        let mut db = Connection::open_in_memory().unwrap();
        crate::workspace::initialize(&mut db).unwrap();
        super::super::store::migrate(&mut db).unwrap();
        db.execute_batch(
            "CREATE TABLE t_project(id INTEGER,name TEXT);
        INSERT INTO t_project VALUES(7,'Demo');",
        )
        .unwrap();
        let id = Uuid::new_v4().to_string();
        let cfg = json!({
          "components":["WebClient","WebApiHost","PDA"],
          "api":{"projectFile":"Api.csproj","launchProfile":"Api"},
          "existingLocalApi":{"url":"http://localhost:5050/",
             "evidenceSource":{"kind":"localConfig","path":"C:/Demo/appsettings.Development.json"}},
          "web":{"projectFile":"Web.csproj","launchProfile":"Web","mode":"Remote","autoLogin":true,
             "backend":{"source":"runApi"},"browser":"web",
             "account":{"alias":"A","username":"a","expectedOrg":"1","credentialRef":"ref-web",
             "allowedTargets":["webRun","webExisting"]}},
          "pda":{"root":"C:/Demo/PDA","script":"dev","loginFile":"src/assets/js/devLogin.js",
             "homeRoute":"/#/home/homepage","backend":{"source":"runApi"},"browser":"pda",
             "accounts":[{"alias":"pda-a","username":"b","expectedOrg":"1","credentialRef":"ref-pda",
             "allowedTargets":["pdaRun","pdaExisting"]}]}
        });
        db.execute(
            "INSERT INTO t_test_env_profile VALUES(?1,7,1,'Demo',1,?2,0)",
            params![id, cfg.to_string()],
        )
        .unwrap();
        for (source, with_api) in [("runApi", true), ("existingApi", false)] {
            let mut parts = vec!["WebClient", "PDA"];
            if with_api {
                parts.push("WebApiHost");
            }
            let mut input = json!({"profileId":id, "components":parts,
            "webClientMode":"Remote", "webAutoLogin":true, "pdaAccountAlias":"pda-a",
            "webBackendSource":source, "pdaBackendSource":source});
            let check = serde_json::from_value(input.clone()).unwrap();
            let CheckedSnapshot::Ready(checked) = check_snapshot(&db, &check).unwrap() else {
                panic!("selection rejected: {source}");
            };
            input["requestId"] = json!(Uuid::new_v4().to_string());
            input["expectedRevision"] = json!(checked.revision);
            let started = snapshot(&db, &serde_json::from_value(input).unwrap()).unwrap();
            assert_eq!(checked.config, started.config);
            assert_eq!(started.config["api"].is_object(), with_api);
            assert_eq!(started.config["web"]["backend"]["source"], source);
            assert_eq!(started.config["pda"]["backend"]["source"], source);
            assert!(started.config.get("existingLocalApi").is_none());
        }
        assert_eq!(get(&db, &id).unwrap().item.revision, 1);
    }

    #[test]
    fn project_accounts_infer_only_configured_local_targets() {
        use LoginTarget::*;
        let mut cfg: ProfileConfig = serde_json::from_value(json!({
            "components":["WebClient","WebApiHost","PDA"],
            "accounts":[{"alias":"", "username":"demo","expectedOrg":"1"}],
            "web":{"projectFile":"Web.csproj","launchProfile":"Web","mode":"Local","autoLogin":true},
            "api":{"projectFile":"Api.csproj","launchProfile":"Api"},
            "pda":{"root":"demo","script":"dev","loginFile":"login","homeRoute":"/","backend":{"source":"existingApi","url":"http://10.2.200.50:8030/"}}
        })).unwrap();
        cfg.sanitize().unwrap();
        assert_eq!(cfg.accounts.as_ref().unwrap()[0].alias, "demo");
        let targets = cfg.project_login_targets(false);
        assert!(targets == [WebLocal, WebRun, PdaRun]);
        cfg.existing_local_api = Some(serde_json::from_value(json!({
            "url":"http://localhost:5050/", "evidenceSource":{"kind":"localConfig","path":"C:/Demo/config.json"}
        })).unwrap());
        assert!(
            cfg.project_login_targets(false)
                == [WebLocal, WebRun, WebExisting, PdaRun, PdaExisting]
        );
        cfg.existing_local_api.as_mut().unwrap().url = "http://10.2.200.46:8035/".into();
        assert!(cfg.project_login_targets(false) == [WebLocal, WebRun, PdaRun]);
        cfg.components = vec![Component::WebApiHost];
        assert!(cfg.project_login_targets(false).is_empty());
    }

    #[test]
    fn project_accounts_preserve_legacy_grants_and_reject_expansion() {
        let legacy: ProfileConfig = serde_json::from_value(json!({
            "components":["WebClient","WebApiHost","PDA"],
            "api":{"projectFile":"Api.csproj","launchProfile":"Api"},
            "web":{"projectFile":"Web.csproj","launchProfile":"Web","mode":"Local","autoLogin":true,
                "account":{"alias":"A","username":"a","expectedOrg":"1","credentialRef":"web-ref"}},
            "pda":{"root":"demo","script":"dev","loginFile":"login","homeRoute":"/","backend":{"source":"runApi"},
                "accounts":[{"alias":"A","username":"b","expectedOrg":"2","credentialRef":"pda-ref"}]}
        })).unwrap();
        let mut cfg = legacy.clone();
        cfg.use_project_accounts();
        cfg.sanitize().unwrap();
        bind_credentials("test", &mut cfg, Some(&legacy), vec![], &mut vec![]).unwrap();
        let accounts = cfg.accounts.as_ref().unwrap();
        assert_ne!(accounts[0].alias, accounts[1].alias);
        assert_eq!(accounts[0].credential_ref.as_deref(), Some("web-ref"));
        assert_eq!(accounts[1].credential_ref.as_deref(), Some("pda-ref"));
        assert!(accounts[0].ready(&cfg, Component::WebClient));
        assert!(!accounts[0].ready(&cfg, Component::PDA));
        assert!(accounts[1].ready(&cfg, Component::PDA));
        let mut edited = cfg.clone();
        edited.accounts.as_mut().unwrap()[0]
            .allowed_targets
            .as_mut()
            .unwrap()
            .push(LoginTarget::PdaRun);
        edited.sanitize().unwrap();
        assert!(bind_credentials("test", &mut edited, Some(&cfg), vec![], &mut vec![]).is_err());
        edited.accounts.as_mut().unwrap()[1].alias = " A ".into();
        assert!(edited.sanitize().is_err());
    }

    #[test]
    fn project_accounts_select_independently_and_prune_snapshot() {
        let mut db = Connection::open_in_memory().unwrap();
        crate::workspace::initialize(&mut db).unwrap();
        super::super::store::migrate(&mut db).unwrap();
        db.execute_batch(
            "CREATE TABLE t_project(id INTEGER,name TEXT); INSERT INTO t_project VALUES(7,'Demo');",
        )
        .unwrap();
        let id = Uuid::new_v4().to_string();
        let config = json!({
            "tfsConnectorId":"obsolete-reference",
            "components":["WebClient","WebApiHost","PDA"],
            "api":{"projectFile":"Api.csproj","launchProfile":"Api"},
            "web":{"projectFile":"Web.csproj","launchProfile":"Web","mode":"Local","autoLogin":false,"browser":"web"},
            "pda":{"root":"Demo","script":"dev","loginFile":"login","homeRoute":"/","backend":{"source":"runApi"},"browser":"pda"},
            "accounts":[
                {"alias":"A","username":"one","expectedOrg":"1","credentialRef":"ref-a","allowedTargets":["webLocal","pdaRun"]},
                {"alias":"B","username":"two","expectedOrg":"1","credentialRef":"ref-b","allowedTargets":["webLocal"]}
            ]
        });
        db.execute(
            "INSERT INTO t_test_env_profile VALUES(?1,7,1,'Demo',1,?2,0)",
            params![id, config.to_string()],
        )
        .unwrap();
        assert!(committed_references(&db).unwrap().contains("ref-b"));
        let mut input = json!({"profileId":id, "components":["WebClient","WebApiHost","PDA"],
            "requestId":Uuid::new_v4().to_string()});
        let resolve = |value: &serde_json::Value| {
            snapshot(&db, &serde_json::from_value(value.clone()).unwrap())
        };
        assert_eq!(resolve(&input).err().unwrap().code, "InvalidAccount");
        input["webAccountAlias"] = json!("A");
        let same = resolve(&input).unwrap();
        assert_eq!(same.credential_refs, ["ref-a"]);
        assert_eq!(same.config["web"]["autoLogin"], true);
        assert!(same.config["web"].get("browser").is_none());
        assert!(same.config["pda"].get("browser").is_none());
        assert!(!get(&db, &id)
            .unwrap()
            .item
            .missing_fields
            .iter()
            .any(|f| f.ends_with(".browser")));
        assert!(same.config.get("tfsConnectorId").is_none());
        assert!(same.connectors.is_empty());
        assert!(same.config.get("accounts").is_none());
        assert!(!same.config.to_string().contains("ref-b"));
        assert_eq!(same.config["pda"]["accounts"][0]["alias"], "A");
        input["webAccountAlias"] = json!("B");
        let different = resolve(&input).unwrap();
        assert_eq!(different.config["web"]["account"]["alias"], "B");
        assert_eq!(different.credential_refs.len(), 2);
        input["pdaAccountAlias"] = json!("B");
        assert_eq!(resolve(&input).err().unwrap().code, "InvalidAccount");
        assert_eq!(get(&db, &id).unwrap().item.revision, 1);
    }

    #[test]
    fn inspect_profile_returns_safe_account_targets() {
        let mut db = Connection::open_in_memory().unwrap();
        crate::workspace::initialize(&mut db).unwrap();
        super::super::store::migrate(&mut db).unwrap();
        db.execute_batch(
            "CREATE TABLE t_project(id INTEGER,name TEXT);
             INSERT INTO t_project VALUES(7,'Demo');",
        )
        .unwrap();
        let id = Uuid::new_v4().to_string();
        let config = json!({
            "components":["WebClient","WebApiHost","PDA"],
            "api":{"projectFile":"Api.csproj","launchProfile":"Api"},
            "web":{"projectFile":"Web.csproj","launchProfile":"Web","mode":"Local","autoLogin":true},
            "pda":{"root":"Demo","script":"dev","loginFile":"login","homeRoute":"/","backend":{"source":"runApi"}},
            "database":{"connectorId":"database","project":"Demo","environment":"测试","databaseType":"Oracle"},
            "accounts":[
                {"alias":"Web only","username":"private-web","expectedOrg":"private-org",
                 "credentialRef":"secret-web","allowedTargets":["webLocal"]},
                {"alias":"All clients","username":"private-all","expectedOrg":"private-org",
                 "credentialRef":"secret-all","allowedTargets":["webLocal","pdaRun"]},
                {"alias":"No password","username":"private-empty","expectedOrg":"private-org",
                 "allowedTargets":["webLocal"]}
            ]
        });
        db.execute(
            "INSERT INTO t_test_env_profile VALUES(?1,7,2,'Demo',3,?2,0)",
            params![id, config.to_string()],
        )
        .unwrap();
        let inspection = get(&db, &id).unwrap().inspect();
        let value = serde_json::to_value(inspection).unwrap();
        assert_eq!(value["profileId"], id);
        assert_eq!(value["webMode"], "Local");
        assert_eq!(value["webAutoLogin"], true);
        assert_eq!(value["pdaBackendSource"], "runApi");
        assert_eq!(value["database"]["databaseType"], "Oracle");
        assert_eq!(value["accounts"].as_array().unwrap().len(), 3);
        assert_eq!(value["accounts"][0]["alias"], "Web only");
        assert_eq!(value["accounts"][0]["targets"], json!(["webLocal"]));
        assert_eq!(
            value["accounts"][1]["targets"],
            json!(["webLocal", "pdaRun"])
        );
        assert_eq!(value["accounts"][2]["credentialAvailable"], false);
        let serialized = value.to_string();
        for secret in [
            "private-web",
            "private-all",
            "private-empty",
            "private-org",
            "secret-web",
            "secret-all",
            "credentialRef",
            "username",
            "expectedOrg",
        ] {
            assert!(!serialized.contains(secret), "leaked {secret}");
        }
    }

    #[test]
    fn inspect_profile_preserves_saved_aliases_for_single_client_legacy_config() {
        let mut db = Connection::open_in_memory().unwrap();
        super::super::store::migrate(&mut db).unwrap();
        db.execute_batch(
            "CREATE TABLE t_project(id INTEGER,name TEXT);
             INSERT INTO t_project VALUES(7,'Demo');",
        )
        .unwrap();
        let id = Uuid::new_v4().to_string();
        let config = json!({
            "components":["PDA"],
            "pda":{
                "root":"Demo","script":"dev","loginFile":"login","homeRoute":"/",
                "backend":{"source":"existingApi","url":"http://10.2.200.50:8030/"},
                "accounts":[{"alias":"PDA saved","username":"private","expectedOrg":"private",
                             "credentialRef":"secret","allowedTargets":["pdaShared"]}]
            }
        });
        db.execute(
            "INSERT INTO t_test_env_profile VALUES(?1,7,2,'Demo',1,?2,0)",
            params![id, config.to_string()],
        )
        .unwrap();
        let mut detail = get(&db, &id).unwrap();
        detail.reflect_credential_availability(&HashSet::from(["secret".to_owned()]));
        let value = serde_json::to_value(detail.inspect()).unwrap();
        assert_eq!(value["accounts"][0]["alias"], "PDA saved");
        assert_eq!(value["accounts"][0]["targets"], json!(["pdaShared"]));
        assert!(!value.to_string().contains("private"));
        assert!(!value.to_string().contains("secret"));
    }

    #[test]
    fn phase1_profiles_consolidation_checks_all_revisions_and_rolls_back() {
        let path = std::env::temp_dir().join(format!("consolidate-{}.sqlite", Uuid::new_v4()));
        let mut a = Connection::open(&path).unwrap();
        super::super::store::migrate(&mut a).unwrap();
        a.execute_batch(
            "CREATE TABLE t_project(id INTEGER PRIMARY KEY);INSERT INTO t_project VALUES(7);",
        )
        .unwrap();
        let b = Connection::open(&path).unwrap();
        let ids: Vec<_> = (0..4).map(|_| Uuid::new_v4().to_string()).collect();
        let mut records = vec![];
        let config = json!({"components":["WebApiHost"]});
        for (index, id) in ids.iter().enumerate() {
            a.execute(
                "INSERT INTO t_test_env_profile VALUES(?1,7,?2,'Demo',1,?3,0)",
                params![id, if index == 3 { 2 } else { 1 }, config.to_string()],
            )
            .unwrap();
            records.push(json!({"profileId":id,"revision":1}));
        }
        let mut request = json!({"draft":{"profileId":ids[0],"expectedRevision":1,"projectId":7,"name":"After","environment":1,"config":config},"secrets":[],"consolidate":{"records":records,"archiveIds":[ids[1],ids[2]]}});
        let submit = |db: &mut Connection, v: &serde_json::Value| {
            save(db, &mut vec![], serde_json::from_value(v.clone()).unwrap())
        };
        b.execute(
            "UPDATE t_test_env_profile SET revision=2 WHERE id=?1",
            [&ids[3]],
        )
        .unwrap();
        assert_eq!(
            submit(&mut a, &request).err().unwrap().code,
            "RevisionConflict"
        );
        request["consolidate"]["records"][3]["revision"] = json!(2);
        let mut mixed = request.clone();
        mixed["consolidate"]["archiveIds"][1] = json!(ids[3]);
        assert_eq!(
            submit(&mut a, &mixed).err().unwrap().code,
            "RevisionConflict"
        );
        a.execute_batch(&format!("CREATE TEMP TRIGGER reject_archive BEFORE UPDATE ON t_test_env_profile WHEN NEW.id='{}' BEGIN SELECT RAISE(ABORT,'fixture'); END;",ids[2])).unwrap();
        assert!(submit(&mut a, &request).is_err());
        for id in &ids[..3] {
            assert_eq!(get(&b, id).unwrap().item.revision, 1);
        }
        a.execute_batch("DROP TRIGGER reject_archive;").unwrap();
        b.execute("INSERT INTO t_test_env_run(id,request_id,request_hash,profile_id,revision,snapshot_json,status,stage,cleanup,created_utc,updated_utc) VALUES('r','req','hash',?1,1,'{}','Stopped','Stopped','Pending','now','now')",[&ids[1]]).unwrap();
        assert_eq!(
            submit(&mut a, &request).err().unwrap().code,
            "RevisionConflict"
        );
        b.execute("UPDATE t_test_env_run SET cleanup='Complete'", [])
            .unwrap();
        assert_eq!(submit(&mut a, &request).unwrap().item.revision, 2);
        assert_eq!(get(&b, &ids[3]).unwrap().item.revision, 2);
        assert_eq!(
            b.query_row(
                "SELECT count(*) FROM t_test_env_profile WHERE revision=2 AND archived=1",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
            2
        );
        assert_eq!(
            b.query_row(
                "SELECT profile_id FROM t_test_env_run WHERE id='r'",
                [],
                |r| r.get::<_, String>(0)
            )
            .unwrap(),
            ids[1]
        );
        drop((a, b));
        std::fs::remove_file(path).unwrap();
    }
}
