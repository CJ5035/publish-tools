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
}

#[derive(Clone, Copy, Deserialize, PartialEq, Serialize)]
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
    browser: Option<String>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Pda {
    pub root: String,
    pub script: String,
    pub login_file: String,
    pub home_route: String,
    pub backend: Option<Backend>,
    accounts: Vec<Account>,
    browser: Option<String>,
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
    pub alias: String,
    pub project: String,
    pub connector_id: Option<String>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ProfileConfig {
    components: Vec<Component>,
    pub csharp: Option<Csharp>,
    pub web: Option<Web>,
    pub api: Option<HostChoice>,
    pub pda: Option<Pda>,
    pub database: Option<Database>,
    pub tfs_connector_id: Option<String>,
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
    Web,
    Pda,
}

#[derive(Deserialize)]
struct SecretChange {
    scope: Scope,
    alias: String,
    password: String,
}

#[derive(Deserialize)]
pub(super) struct SaveRequest {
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
                account: v
                    .account
                    .as_ref()
                    .filter(|_| v.auto_login)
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
                    accounts: v.accounts.iter().map(TemplateAccount::project).collect(),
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
    fn sanitize(&mut self) -> Result<(), TestEnvError> {
        if self.components.iter().collect::<HashSet<_>>().len() != self.components.len() {
            return Err(invalid_input());
        }
        if let Some(web) = &mut self.web {
            if web.mode == WebMode::Remote {
                sanitize_backend(&mut web.backend)?;
            } else {
                web.backend = None;
            }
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
        for id in self
            .database
            .iter_mut()
            .map(|db| &mut db.connector_id)
            .chain(self.tfs_connector_id.iter_mut())
        {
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
                    require(
                        backend_ready(&web.backend, selected(Component::WebApiHost)),
                        "web.backend",
                    );
                }
                if web.auto_login {
                    require(web.browser.as_deref().is_some_and(filled), "web.browser");
                    require(
                        web.account.as_ref().is_some_and(account_ready),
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
                require(pda.browser.as_deref().is_some_and(filled), "pda.browser");
                require(
                    backend_ready(&pda.backend, selected(Component::WebApiHost)),
                    "pda.backend",
                );
                require(!pda.accounts.is_empty(), "pda.accounts");
                for (index, account) in pda.accounts.iter().enumerate() {
                    require(account_ready(account), &format!("pda.accounts.{index}"));
                }
            }
        }
        if let Some(db) = &self.database {
            require(filled(&db.connector_id), "database.connectorId");
            require(filled(&db.project), "database.project");
            require(filled(&db.database_type), "database.databaseType");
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
        let (account, browser) = match component {
            Component::WebClient => {
                let Some(web) = self.web.as_ref().filter(|web| web.auto_login) else {
                    return Ok(None);
                };
                (web.account.as_ref(), web.browser.as_deref())
            }
            Component::PDA => {
                let Some(pda) = self.pda.as_ref() else {
                    return Ok(None);
                };
                (
                    match pda.accounts.as_slice() {
                        [single] => Some(single),
                        _ => None,
                    },
                    pda.browser.as_deref(),
                )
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
            browser: browser.unwrap_or_default().trim().to_owned(),
        }))
    }
}

fn filled(value: &str) -> bool {
    !value.trim().is_empty()
}

fn account_ready(account: &Account) -> bool {
    filled(&account.alias)
        && filled(&account.username)
        && filled(&account.expected_org)
        && account.credential_ref.is_some()
}

fn backend_ready(backend: &Option<Backend>, runs_api: bool) -> bool {
    backend
        .as_ref()
        .is_some_and(|backend| match backend.source {
            BackendSource::RunApi => runs_api,
            BackendSource::ExistingApi => backend.url.as_deref().is_some_and(filled),
        })
}

fn sanitize_backend(backend: &mut Option<Backend>) -> Result<(), TestEnvError> {
    if let Some(backend) = backend {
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
        let web_account = self
            .config
            .web
            .iter_mut()
            .filter_map(|web| web.account.as_mut());
        let pda_accounts = self.config.pda.iter_mut().flat_map(|pda| &mut pda.accounts);
        for account in web_account.chain(pda_accounts) {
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
    resolve_snapshot(
        db,
        get(db, &request.profile_id)?,
        &request.components,
        request.web_client_mode,
        request.web_account_alias.as_deref(),
        request.pda_account_alias.as_deref(),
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

fn resolve_snapshot(
    db: &Connection,
    ProfileDetail { item, mut config }: ProfileDetail,
    components: &[Component],
    mode: Option<WebMode>,
    web_alias: Option<&str>,
    pda_alias: Option<&str>,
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
    if !has(Component::WebClient) {
        config.web = None;
    }
    if !has(Component::PDA) {
        config.pda = None;
    }
    if !has(Component::WebApiHost) {
        config.api = None;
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
        if config.pda.as_ref().is_some_and(|p| {
            std::path::Path::new(&p.root)
                .ancestors()
                .any(|dir| dir.join(".svn").is_dir())
        }) {
            config.tfs_connector_id = None;
        }
    }
    config.components = components.to_vec();

    if let Some(web) = &mut config.web {
        *field = "web.account";
        if !web.auto_login {
            web.account = None;
        } else if mode.is_some_and(|mode| mode != web.mode) {
            return Err(TestEnvError::new(
                "InvalidAccount",
                "切换 Web 后台后请重新确认账号并保存密码",
            ));
        } else if web_alias.is_some_and(|alias| {
            web.account
                .as_ref()
                .is_none_or(|account| account.alias.trim() != alias)
        }) {
            return Err(TestEnvError::new(
                "InvalidAccount",
                "配置中没有此 Web 账户别名",
            ));
        }
        web.mode = mode.unwrap_or(web.mode);
        if web.mode == WebMode::Local {
            web.backend = None;
        }
        config.login(Component::WebClient)?;
    }
    if has(Component::PDA) {
        *field = "pda.accounts";
        if let Some(pda) = &mut config.pda {
            if let Some(alias) = pda_alias {
                pda.accounts.retain(|a| a.alias.trim() == alias);
            }
            config.login(Component::PDA)?;
        } else {
            return Err(TestEnvError::new(
                "InvalidAccount",
                "请先保存 PDA 配置和账号",
            ));
        }
    }

    for (name, backend) in config
        .web
        .iter_mut()
        .filter(|w| w.mode == WebMode::Remote)
        .map(|w| ("web.backend", w.backend.as_mut()))
        .chain(
            config
                .pda
                .iter_mut()
                .map(|p| ("pda.backend", p.backend.as_mut())),
        )
    {
        *field = name;
        let backend =
            backend.ok_or_else(|| TestEnvError::new("MissingDependency", "请指定后台服务"))?;
        if backend.source == BackendSource::RunApi && !has(Component::WebApiHost) {
            return Err(TestEnvError::new(
                "MissingDependency",
                "使用本轮 API 时必须同时选择 WebApiHost",
            ));
        }
        backend.identity_evidence = None;
        if backend.source == BackendSource::RunApi {
            backend.url = None;
            backend.evidence_source = None;
        } else if let Some(url) = &mut backend.url {
            *url = public_endpoint(url)?;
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
    let mut connectors = Vec::new();
    for id in config
        .database
        .iter()
        .map(|db| &db.connector_id)
        .chain(
            config
                .database
                .iter()
                .flat_map(|db| &db.alias_targets)
                .filter_map(|alias| alias.connector_id.as_ref()),
        )
        .chain(config.tfs_connector_id.iter())
    {
        if !id.is_empty()
            && !connectors
                .iter()
                .any(|entry: &super::run::SnapshotConnector| &entry.item.id == id)
        {
            *field = if config.tfs_connector_id.as_ref() == Some(id) {
                "tfsConnectorId"
            } else {
                "database"
            };
            let (connector, credential) = super::connector::get(db, id)?;
            credential_refs.extend(credential.iter().cloned());
            connectors.push(super::run::SnapshotConnector {
                item: connector,
                credential_ref: credential,
            });
        }
    }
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
    let SaveRequest { mut draft, secrets } = request;
    let name = draft.name.trim();
    if name.is_empty() {
        return Err(invalid_input());
    }
    validate_environment(draft.environment)?;
    draft.config.sanitize()?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    validate_project(&tx, draft.project_id)?;
    validate_connector(
        &tx,
        draft
            .config
            .database
            .as_ref()
            .map(|database| database.connector_id.as_str()),
        "database-mcp",
    )?;
    validate_connector(&tx, draft.config.tfs_connector_id.as_deref(), "tfs-mcp")?;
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
    let same_csharp = old.is_some_and(|old| old.csharp == config.csharp);
    let same_api = same_csharp
        && old.is_some_and(|old| {
            old.api == config.api
                && old.components.contains(&Component::WebApiHost)
                    == config.components.contains(&Component::WebApiHost)
        });
    if config.components.contains(&Component::WebClient) {
        if let Some(web) = &mut config.web {
            let previous = old
                .filter(|old| old.components.contains(&Component::WebClient))
                .and_then(|old| old.web.as_ref())
                .filter(|old| {
                    old.mode == web.mode
                        && same_csharp
                        && old.host == web.host
                        && same_backend(&web.backend, &old.backend, same_api)
                });
            if let Some(account) = &mut web.account {
                let password = changes.remove(&(Scope::Web, account.alias.clone()));
                bind_account(
                    id,
                    account,
                    previous.and_then(|old| old.account.as_ref()),
                    password,
                    created,
                )?;
            }
        }
    }
    if config.components.contains(&Component::PDA) {
        if let Some(pda) = &mut config.pda {
            let previous = old
                .filter(|old| old.components.contains(&Component::PDA))
                .and_then(|old| old.pda.as_ref())
                .filter(|old| {
                    old.root == pda.root
                        && old.script == pda.script
                        && old.login_file == pda.login_file
                        && same_backend(&pda.backend, &old.backend, same_api)
                });
            for account in &mut pda.accounts {
                let old = previous
                    .and_then(|pda| pda.accounts.iter().find(|old| old.alias == account.alias));
                let password = changes.remove(&(Scope::Pda, account.alias.clone()));
                bind_account(id, account, old, password, created)?;
            }
        }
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
        if !filled(&account.alias) || !filled(&account.username) {
            return Err(invalid_input());
        }
        let target = credentials::target(&format!("{id}/{}", Uuid::new_v4()));
        credentials::write(&target, password.as_bytes())?;
        account.credential_ref = Some(target.clone());
        created.push(target);
    } else if let Some(old) = old.filter(|old| {
        old.alias == account.alias
            && old.username == account.username
            && old.expected_org == account.expected_org
    }) {
        account.credential_ref.clone_from(&old.credential_ref);
    }
    Ok(())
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
        assert!(config.missing_fields().is_empty());
        value["web"]["mode"] = json!("Remote");
        value["web"]["projectFile"] = json!("");
        let config: ProfileConfig = serde_json::from_value(value).unwrap();
        assert_eq!(config.missing_fields(), ["web.projectFile", "web.backend"]);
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
}
