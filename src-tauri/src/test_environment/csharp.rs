use super::{browser, pda};
use super::{
    config_profile::Component,
    helper, mutation,
    preflight::{self, Host, Plan},
    run::{self, CheckStatus, ComponentDriver, ResourceIntent, RunCheck, Snapshot},
    TestEnvError,
};
use crate::workspace::{self, Scope};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, HashMap},
    fs::{self, File},
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, Instant},
};
use tauri::{AppHandle, Manager};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

type Result<T> = std::result::Result<T, TestEnvError>;
pub(super) type HeldFiles = Mutex<HashMap<String, Vec<File>>>;
const LOAD: Duration = Duration::from_secs(120);
const BUILD: Duration = Duration::from_secs(240);
const QUERY: Duration = Duration::from_secs(10);
const HTTP: Duration = Duration::from_secs(60);
const LOGIN_PAGE: Duration = Duration::from_secs(180);
const VS_CLOSE: Duration = Duration::from_secs(30);

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Process {
    pid: u32,
    created: String,
    path: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    dll_path: Option<PathBuf>,
}

impl Process {
    fn identity(&self) -> Result<(u32, i64)> {
        let ticks = preflight::filetime(&self.created)
            .filter(|_| self.pid > 0)
            .ok_or_else(unknown)?;
        Ok((self.pid, ticks))
    }
}

#[derive(Clone, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Fields {
    configuration: Option<String>,
    platform: Option<String>,
    startup_projects: Vec<String>,
    suppress_ui: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Context<'a> {
    configuration: &'a str,
    platform: &'a str,
    project_configuration: &'a str,
    project_platform: &'a str,
    unique_name: &'a str,
    startup_project: &'a str,
    debug_profile: &'a str,
    require_debug_profile: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct VsState {
    vs_pid: u32,
    vs_created: String,
    solution_path: PathBuf,
    #[serde(default)]
    empty_window: bool,
    project_path: Option<PathBuf>,
    unique_name: Option<String>,
    debug_mode: u8,
    dirty_documents: Vec<String>,
    debug_profile: Option<String>,
    build_state: u8,
    build_errors: u32,
    project_configuration: Option<String>,
    project_platform: Option<String>,
    #[serde(flatten)]
    fields: Fields,
    debug_target_count: usize,
    targets: Vec<Process>,
}

impl VsState {
    fn has_target(&self, identity: (u32, i64)) -> bool {
        self.targets
            .iter()
            .any(|target| target.identity().ok() == Some(identity))
    }

    fn idle(&self) -> bool {
        self.debug_mode == 1
            && self.debug_target_count == 0
            && self.targets.is_empty()
            && self.dirty_documents.is_empty()
            && self.build_state != 2
    }

    fn project_matches(&self, host: &Host) -> bool {
        path_matches(&self.solution_path, &host.solution)
            && self
                .project_path
                .as_ref()
                .is_some_and(|path| path_matches(path, &host.project))
            && self
                .unique_name
                .as_deref()
                .is_some_and(|name| name.eq_ignore_ascii_case(&host.unique_name))
    }

    fn context_matches(&self, host: &Host, startup_project: &str) -> bool {
        self.project_matches(host)
            && self.fields.configuration.as_deref() == Some(&host.mapping.solution_config)
            && self
                .fields
                .platform
                .as_deref()
                .is_some_and(|name| name.eq_ignore_ascii_case(&host.mapping.solution_platform))
            && self.project_configuration.as_deref() == Some(&host.mapping.project_config)
            && self.project_platform.as_deref().is_some_and(|name| {
                name.replace(' ', "")
                    .eq_ignore_ascii_case(&host.mapping.project_platform.replace(' ', ""))
            })
            && matches!(self.fields.startup_projects.as_slice(), [name] if name.eq_ignore_ascii_case(startup_project))
            && self
                .debug_profile
                .as_deref()
                .is_none_or(|name| name == host.launch_profile)
    }

    fn reusable(&self, host: &Host) -> bool {
        self.idle()
            && self.context_matches(host, &host.unique_name)
            && (host.single_launch_profile
                || self.debug_profile.as_deref() == Some(host.launch_profile.as_str()))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct VsReply {
    state: Option<VsState>,
    process: Option<Process>,
    instances: Vec<VsState>,
    #[serde(default)]
    dispatch: Option<DebugDispatch>,
}

impl VsReply {
    fn confirm_debug_start(&self, vs: (u32, i64), dispatch: &str) -> Result<Option<i64>> {
        let process = self.process.as_ref().ok_or_else(unknown)?;
        if process.identity()? != vs
            || !process
                .path
                .as_deref()
                .and_then(Path::file_name)
                .is_some_and(|name| name.eq_ignore_ascii_case("devenv.exe"))
        {
            return Err(unknown());
        }
        let started = self
            .dispatch
            .as_ref()
            .ok_or_else(unknown)?
            .confirm(dispatch)?;
        if started.is_some_and(|time| time < vs.1) {
            return Err(unknown());
        }
        Ok(started)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DebugDispatch {
    id: String,
    accepted: bool,
    started: Option<String>,
}

impl DebugDispatch {
    fn confirm(&self, expected: &str) -> Result<Option<i64>> {
        if self.id != expected {
            return Err(unknown());
        }
        match (self.accepted, self.started.as_deref()) {
            (false, None) => Ok(None),
            (true, Some(ticks)) => preflight::filetime(ticks).map(Some).ok_or_else(unknown),
            _ => Err(unknown()),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProcessReply {
    process: Option<Process>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Activity {
    visual_studios: Vec<Process>,
    builders: Vec<Process>,
    helpers: Vec<Process>,
}

fn activity(app: &AppHandle, resource: &Resource) -> Result<Activity> {
    helper::call(
        app,
        "inspectActivity",
        &json!({"solutionPath":resource.solution, "projectPath":resource.project,
               "vsPid":resource.vs.map(|(pid, _)| pid)}),
        QUERY,
    )
}

#[derive(Clone, Deserialize, Serialize)]
struct SavedFields {
    original: Fields,
    written: Fields,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Dispatch {
    id: String,
    op: String,
    target: Value,
}

struct Resource {
    id: String,
    run: String,
    component: String,
    solution: Option<PathBuf>,
    project: Option<PathBuf>,
    vs: Option<(u32, i64)>,
    host: Option<(u32, i64)>,
    vs_owner: String,
    external: bool,
    phase: String,
    intent: Value,
    fields: Option<SavedFields>,
}

impl Resource {
    fn external_peer(&self) -> Result<Option<(u32, i64)>> {
        self.intent
            .get("externalVsPeer")
            .cloned()
            .map(serde_json::from_value)
            .transpose()
            .map_err(|_| unknown())
    }

    fn dispatch(&self) -> Result<Option<Dispatch>> {
        self.intent
            .get("dispatch")
            .cloned()
            .map(serde_json::from_value)
            .transpose()
            .map_err(|_| unknown())
    }

    fn request(&self, details: Value) -> Result<Value> {
        let mut request = details.as_object().cloned().ok_or_else(unknown)?;
        request.extend([
            ("runId".into(), self.run.clone().into()),
            ("component".into(), self.component.clone().into()),
            (
                "solutionPath".into(),
                serde_json::to_value(&self.solution).map_err(|_| unknown())?,
            ),
            (
                "projectPath".into(),
                serde_json::to_value(&self.project).map_err(|_| unknown())?,
            ),
        ]);
        if let Some((pid, created)) = self.vs {
            request.insert("vsPid".into(), pid.into());
            request.insert("vsCreated".into(), created.to_string().into());
        }
        Ok(Value::Object(request))
    }
}

pub(super) struct CsharpDriver<'a> {
    app: &'a AppHandle,
    instance: &'a str,
    cancel: &'a CancellationToken,
    held_files: &'a HeldFiles,
    jobs: &'a pda::Jobs,
    plan: Option<Plan>,
    snapshot: Option<Snapshot>,
    frozen: BTreeMap<PathBuf, (String, String)>,
}

impl<'a> CsharpDriver<'a> {
    pub fn new(
        app: &'a AppHandle,
        instance: &'a str,
        cancel: &'a CancellationToken,
        held_files: &'a HeldFiles,
        jobs: &'a pda::Jobs,
    ) -> Self {
        Self {
            app,
            instance,
            cancel,
            held_files,
            jobs,
            plan: None,
            snapshot: None,
            frozen: BTreeMap::new(),
        }
    }
}

impl ComponentDriver for CsharpDriver<'_> {
    fn preflight(&mut self, db: &mut Connection, id: &str, raw: &Value) -> Result<()> {
        let snapshot: Snapshot =
            serde_json::from_value(raw.clone()).map_err(|_| TestEnvError::unavailable())?;
        let profile_id: String = db.query_row(
            "SELECT profile_id FROM t_test_env_run WHERE id=?1",
            [id],
            |row| row.get(0),
        )?;
        let (summary, plan) = preflight::inspect(self.app, db, &profile_id, &snapshot, Some(id))?;
        run::write_checks(db, id, &summary.checks)?;
        self.plan = plan;
        self.snapshot = Some(snapshot);
        if let Some(check) = summary
            .checks
            .iter()
            .find(|item| item.status != CheckStatus::Verified)
        {
            return Err(TestEnvError::new(&check.code, &check.message));
        }
        Ok(())
    }

    fn scopes(&self, _: &Value) -> Result<Vec<Scope>> {
        let plan = self.plan.as_ref().ok_or_else(unknown)?;
        Ok(plan
            .runtime_scopes
            .iter()
            .chain(&plan.build_scopes)
            .cloned()
            .collect())
    }

    fn resources(&self) -> &[ResourceIntent] {
        self.plan.as_ref().map_or(&[], |plan| &plan.resources)
    }

    fn start(&mut self, db: &mut Connection, id: &str) -> Result<()> {
        let previous = self.plan.take().ok_or_else(unknown)?;
        if self.cancel.is_cancelled() {
            return Err(run::error("Cancelled"));
        }
        let snapshot = self.snapshot.as_ref().ok_or_else(unknown)?;
        let profile_id: String = db.query_row(
            "SELECT profile_id FROM t_test_env_run WHERE id=?1",
            [id],
            |r| r.get(0),
        )?;
        let (summary, next) = preflight::inspect(self.app, db, &profile_id, snapshot, Some(id))?;
        run::write_checks(db, id, &summary.checks)?;
        let mut next = next.ok_or_else(|| {
            summary
                .checks
                .iter()
                .find(|check| check.status != CheckStatus::Verified)
                .map_or_else(unknown, |check| {
                    TestEnvError::new(&check.code, &check.message)
                })
        })?;
        if plan_signature(&previous)? != plan_signature(&next)? {
            return Err(run::error("WorkspaceScopeUnverified"));
        }
        browser::assign(
            db,
            id,
            &mut next.web_login,
            &mut next.pda_login,
            self.cancel,
        )?;
        self.start_hosts(db, id, &next)?;
        next.verify_external(self.app)?;
        let outcome = pda::launch(db, id, &next, self.jobs, self.held_files, self.cancel);
        self.plan = Some(next);
        outcome
    }

    fn verify(&mut self, db: &mut Connection, id: &str) -> Result<()> {
        let mut web_done = false;
        let mut pda_done = false;
        let mut page_deadline = None;
        'verify: loop {
            run::authorize_mutation(db, id)?;
            if let Err(e) = self.check_processes(db, id) {
                if e.code != "DebugPaused" {
                    return Err(e);
                }
                self.await_retry(db, id, Component::WebClient, "Debugger", e)?;
                page_deadline = None;
                continue;
            }
            self.sample(db, id)?;
            let plan = self.plan.as_ref().ok_or_else(unknown)?;
            if let Some(api) = plan
                .hosts
                .iter()
                .find(|h| h.component == Component::WebApiHost)
            {
                if let Err(e) = probe_host(api, Instant::now() + QUERY, self.cancel) {
                    self.await_retry(db, id, Component::WebApiHost, "HostProbe", e)?;
                    continue;
                }
            }
            if !web_done {
                if let Some(host) = plan
                    .hosts
                    .iter()
                    .find(|h| h.component == Component::WebClient)
                {
                    run::progress(db, id, "WaitingForLoginPage")?;
                    let deadline =
                        *page_deadline.get_or_insert_with(|| Instant::now() + LOGIN_PAGE);
                    if let Err(e) = probe_host(
                        host,
                        deadline.min(Instant::now() + Duration::from_secs(45)),
                        self.cancel,
                    ) {
                        if e.code == "HostProbeFailed" && Instant::now() < deadline {
                            continue;
                        }
                        let error = if e.code == "HostProbeFailed" {
                            TestEnvError::new(
                                "HostProbeFailed",
                                &format!("等待 Web 登录页 180 秒仍未就绪。{}", e.message),
                            )
                        } else {
                            e
                        };
                        self.await_retry(db, id, Component::WebClient, "LoginPage", error)?;
                        page_deadline = None;
                        continue;
                    }
                    page_deadline = None;
                    // Recheck ownership and database identity after a potentially slow cold start.
                    if let Err(e) = self.check_processes(db, id) {
                        if e.code != "DebugPaused" {
                            return Err(e);
                        }
                        self.await_retry(db, id, Component::WebClient, "Debugger", e)?;
                        continue;
                    }
                    self.sample(db, id)?;
                }
                let plan = self.plan.as_ref().ok_or_else(unknown)?;
                if let Some(account) = &plan.web_login {
                    run::progress(db, id, "WebLogin")?;
                    let base = web_base(plan)?;
                    let mut result = browser::web_login(db, id, account, base, self.cancel, || {
                        plan.verify_external(self.app)?;
                        super::credentials::read(&account.credential_ref)?
                            .ok_or_else(|| run::error("MissingCredential"))
                    });
                    while let Err(e) = result {
                        let continue_web =
                            self.await_retry(db, id, Component::WebClient, "WebLogin", e)?;
                        if !continue_web {
                            browser::reset_login(db, id, Component::WebClient)?;
                            continue 'verify;
                        }
                        let plan = self.plan.as_ref().ok_or_else(unknown)?;
                        let account = plan.web_login.as_ref().ok_or_else(unknown)?;
                        plan.verify_external(self.app)?;
                        result = browser::verify_web_login(
                            db,
                            id,
                            account,
                            web_base(plan)?,
                            self.cancel,
                            true,
                        );
                    }
                }
                web_done = true;
            }
            let plan = self.plan.as_ref().ok_or_else(unknown)?;
            if !pda_done {
                if let Some(p) = &plan.pda {
                    run::progress(db, id, "PdaLogin")?;
                    let base = pda::endpoint(db, id, self.jobs)?;
                    plan.verify_external(self.app)?;
                    let account = plan.pda_login.as_ref().ok_or_else(unknown)?;
                    if let Err(e) = browser::login(db, id, account, &base, &p.route, self.cancel) {
                        self.await_retry(db, id, Component::PDA, "PdaLogin", e)?;
                        browser::reset_login(db, id, Component::PDA)?;
                        continue;
                    }
                }
                pda_done = true;
            }
            run::progress(db, id, "Observation")?;
            match self.observe_window(db, id) {
                Err(e)
                    if matches!(
                        e.code.as_str(),
                        "HostProbeFailed" | "ApiProbeFailed" | "DebugPaused"
                    ) =>
                {
                    let component = if e.code == "ApiProbeFailed" {
                        Component::WebApiHost
                    } else {
                        Component::WebClient
                    };
                    self.await_retry(db, id, component, "HostProbe", e)?;
                }
                result => return result,
            }
        }
    }

    fn readiness(&self) -> Option<&'static str> {
        let plan = self.plan.as_ref()?;
        if plan.pda_login.is_some() || plan.web_login.is_some() {
            return Some("LoggedInTestable");
        }
        let web = self
            .plan
            .as_ref()?
            .hosts
            .iter()
            .any(|host| host.component == Component::WebClient);
        Some(if web {
            "LoginPageAvailable"
        } else {
            "HostAvailable"
        })
    }

    fn observe(&mut self, db: &mut Connection, id: &str, token: &CancellationToken) -> Result<()> {
        let mut ready = true;
        while wait(token, Duration::from_secs(15)) {
            let check = self
                .check_processes(db, id)
                .and_then(|_| self.check_clients(db, id))
                .and_then(|_| self.probe_hosts())
                .and_then(|_| {
                    if ready {
                        self.sample(db, id)
                    } else {
                        self.observe_window(db, id)
                    }
                });
            match check {
                Ok(()) if !ready => {
                    ready = run::ready(db, id, self.readiness())?;
                    if !ready {
                        return Ok(());
                    }
                }
                Ok(()) => {}
                Err(e)
                    if matches!(
                        e.code.as_str(),
                        "HostExited"
                            | "HostRedirectRejected"
                            | "LicenseChanged"
                            | "DatabaseIdentityUnverified"
                            | "HomeIdentityMismatch"
                            | "IdentityMismatch"
                            | "OrganizationMismatch"
                            | "SessionExpired"
                            | "IdentityUnverified"
                    ) =>
                {
                    run::record_check(db, id, check_error(&e))?;
                    return Err(e);
                }
                Err(e) => {
                    if ready {
                        run::enter(db, id, "Ready", "Verifying", "Observation")?;
                        ready = false;
                    }
                    run::record_check(db, id, check_error(&e))?;
                }
            }
        }
        Ok(())
    }
}

impl CsharpDriver<'_> {
    fn start_hosts(&mut self, db: &mut Connection, id: &str, plan: &Plan) -> Result<()> {
        let shared = plan.hosts.len() == 2;
        let external = plan
            .external
            .as_ref()
            .and_then(preflight::ExternalApi::debug_target);
        let external_web = if let Some(peer) = external {
            let [web] = plan.hosts.as_slice() else {
                return Err(run::error("LocalApiVsUnverified"));
            };
            Some(self.bind_external_web(db, id, web, peer)?)
        } else {
            None
        };
        let mut first_resource: Option<(String, String)> = None;
        let mut unchanged_profiles = Vec::new();
        for host in &plan.hosts {
            run::authorize_mutation(db, id)?;
            unchanged_profiles.push(self.prepare_files(db, id, host)?);
        }
        for (host, unchanged_profile) in plan.hosts.iter().zip(unchanged_profiles) {
            if let Some(web) = &external_web {
                self.build_external_web(db, web, host, plan)?;
                continue;
            }
            let resource = if let Some((first, startup_project)) = &first_resource {
                self.bind_shared(db, id, host, first, startup_project)?
            } else {
                let resource = self.bind(db, id, host, unchanged_profile)?;
                if shared {
                    first_resource = Some((resource.id.clone(), host.unique_name.clone()));
                }
                resource
            };
            let observed = vs_call(self.app, &resource, "inspectVs", json!({}), QUERY)?
                .state
                .filter(VsState::idle)
                .ok_or_else(unknown)?;
            if resource.vs_owner == "borrowed" && !observed.reusable(host) {
                return Err(unknown());
            }
            let context = context(host, &resource);
            if resource.vs_owner != "shared" {
                let fields = SavedFields {
                    original: observed.fields,
                    written: Fields {
                        configuration: Some(host.mapping.solution_config.clone()),
                        platform: Some(host.mapping.solution_platform.clone()),
                        startup_projects: vec![host.unique_name.clone()],
                        suppress_ui: true,
                    },
                };
                let raw = serde_json::to_string(&fields).map_err(|_| unknown())?;
                db.execute(
                    "UPDATE t_test_env_resource SET vs_fields_json=?2 WHERE id=?1",
                    params![resource.id, raw],
                )?;
                let updated = self.dispatch(
                    db,
                    &resource,
                    "setBuildContext",
                    json!({"context":context,"fields":fields.written,"original":fields.original}),
                    QUERY,
                )?;
                if !updated
                    .1
                    .state
                    .is_some_and(|state| state.context_matches(host, context.startup_project))
                {
                    return Err(unknown());
                }
                complete_dispatch(db, &resource.id, &updated.0)?;
            } else if !observed.context_matches(host, context.startup_project) {
                return Err(unknown());
            }
            let deadline = Instant::now() + BUILD;
            run::progress(db, id, "Building")?;
            let built = self.dispatch(db, &resource, "build", json!({"context":context}), BUILD)?;
            let built_state = loop {
                let observed = vs_call(self.app, &resource, "inspectVs", json!({}), QUERY);
                if let Some(state) = observed.ok().and_then(|reply| reply.state) {
                    if state.build_state == 3
                        && state.context_matches(host, context.startup_project)
                    {
                        break state;
                    }
                }
                if Instant::now() >= deadline {
                    return Err(unknown());
                }
                std::thread::sleep(Duration::from_millis(300));
            };
            complete_dispatch(db, &resource.id, &built.0)?;
            if built_state.build_errors != 0 || !host.target.is_file() {
                return Err(run::error("BuildFailed"));
            }
        }
        for host in &plan.hosts {
            self.protect_files(db, id, host)?;
        }
        for host in &plan.hosts {
            run::progress(db, id, "StartingDebugger")?;
            self.start_debug(db, id, host)?;
        }
        workspace::narrow_test(db, self.instance, id, &plan.runtime_scopes)
            .map_err(|_| run::error("WorkspaceScopeUnverified"))
    }

    fn bind_external_web(
        &self,
        db: &mut Connection,
        id: &str,
        host: &Host,
        peer: preflight::ExternalDebugTarget,
    ) -> Result<Resource> {
        let resource = load_host(db, id, host.component)?;
        let startup = external_startup_project(self.app, host, peer)?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        run::authorize_mutation(&tx, id)?;
        let changed = tx
            .execute(
                "UPDATE t_test_env_resource SET vs_pid=?2,vs_created=?3,vs_owner='borrowed',
              phase='Bound',updated_utc=?4,
              intent_json=json_set(intent_json,'$.externalVsPeer',json(?5),'$.startupProject',?6)
             WHERE id=?1 AND vs_pid IS NULL AND phase='Intent'",
                params![
                    resource.id,
                    peer.vs.0,
                    peer.vs.1,
                    run::now(),
                    json!(peer.host).to_string(),
                    startup
                ],
            )
            .map_err(|error| {
                if error.sqlite_error_code() == Some(rusqlite::ErrorCode::ConstraintViolation) {
                    run::error("ResourceBusy")
                } else {
                    error.into()
                }
            })?;
        if changed != 1 {
            return Err(unknown());
        }
        tx.commit()?;
        load_resource(db, &resource.id)
    }

    fn build_external_web(
        &self,
        db: &mut Connection,
        resource: &Resource,
        host: &Host,
        plan: &Plan,
    ) -> Result<()> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct BuildReply {
            successful: bool,
        }
        plan.verify_external(self.app)?;
        let dispatch = begin_dispatch(db, resource, "build", json!({}), true)?;
        let built: BuildReply = helper::call(
            self.app,
            "buildProject",
            &json!({
                "msbuild":plan.msbuild.as_ref().ok_or_else(unknown)?, "projectPath":host.project, "solutionPath":host.solution,
                "configuration":host.mapping.project_config, "platform":host.mapping.project_platform
            }),
            BUILD,
        )?;
        complete_dispatch(db, &resource.id, &dispatch)?;
        if !built.successful || !host.target.is_file() {
            return Err(run::error("BuildFailed"));
        }
        plan.verify_external(self.app)
    }

    fn prepare_files(&mut self, db: &mut Connection, id: &str, host: &Host) -> Result<bool> {
        let resource = load_host(db, id, host.component)?;
        let probe = StartupProbe::for_resource(self.app, &resource)?;
        probe.compile(self.app)?;
        let (settings, _) =
            mutation::snapshot_file(&host.settings)?.ok_or_else(runtime_unverified)?;
        let original_hash = mutation::hash(&settings);
        if !host
            .input_hashes
            .iter()
            .any(|(path, hash)| path == &host.settings && hash == &original_hash)
        {
            return Err(runtime_unverified());
        }
        let armed = preflight::edit_launch_probe(
            &settings,
            &host.launch_profile,
            probe.assembly.to_str().ok_or_else(runtime_unverified)?,
            host.target.to_str().ok_or_else(runtime_unverified)?,
            probe.spec.to_str().ok_or_else(runtime_unverified)?,
            resource.external_peer()?.is_some(),
        )?;
        let user_file = preflight::user_file(&host.project)?;
        let original = mutation::snapshot_file(&user_file)?;
        let next = profile_xml(
            original.as_ref().map(|(bytes, _)| bytes.as_slice()),
            &host.launch_profile,
        )?;
        let unchanged_profile = next.is_none();
        let armed = if !unchanged_profile
            && !host.single_launch_profile
            && resource.external_peer()?.is_none()
        {
            preflight::isolate_launch_profile(armed, &host.launch_profile)?
        } else {
            armed
        };
        db.execute(
            "UPDATE t_test_env_resource SET intent_json=json_set(intent_json,
              '$.startupProbeMode','launchProfile','$.startupLaunchSettings',?2) WHERE id=?1",
            params![
                resource.id,
                host.settings.to_str().ok_or_else(runtime_unverified)?
            ],
        )?;
        preflight::prepare_file_edit(db, id, &host.settings, Some(host))?;
        let applied = mutation::apply_file(db, id, &host.settings, Some(&original_hash), &armed)?;
        self.frozen
            .insert(host.settings.clone(), (mutation::hash(&armed), applied));

        if let Some(bytes) = next {
            preflight::prepare_file_edit(db, id, &user_file, Some(host))?;
            mutation::apply_file(
                db,
                id,
                &user_file,
                original
                    .as_ref()
                    .map(|(old, _)| mutation::hash(old))
                    .as_deref(),
                &bytes,
            )?;
        }

        for file in &host.files {
            let (mut bytes, mut time) =
                mutation::snapshot_file(&file.source)?.ok_or_else(|| run::error("BuildFailed"))?;
            if mutation::hash(&bytes) != file.hash {
                return Err(run::error("BuildFailed"));
            }
            if file.output == host.selected {
                if let Some(next) = &host.changed_source {
                    preflight::prepare_file_edit(db, id, &file.source, Some(host))?;
                    mutation::apply_file(db, id, &file.source, Some(&file.hash), next)?;
                    (bytes, time) = mutation::snapshot_file(&file.source)?
                        .ok_or_else(|| run::error("BuildFailed"))?;
                    if &bytes != next {
                        return Err(run::error("BuildFailed"));
                    }
                }
            }
            let parent = file.output.parent().ok_or_else(unknown)?;
            if !parent.is_dir() {
                let key = workspace::physical_key(parent, true).map_err(|_| unknown())?;
                let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
                run::authorize_mutation(&tx, id)?;
                workspace::require_test_write(&tx, id, &key).map_err(|_| unknown())?;
                fs::create_dir_all(parent).map_err(|_| run::error("BuildFailed"))?;
                tx.commit()?;
            }
            preflight::prepare_file_edit(db, id, &file.output, Some(host))?;
            let previous =
                mutation::snapshot_file(&file.output)?.map(|(old, _)| mutation::hash(&old));
            let write = mutation::apply_with_mtime(
                db,
                id,
                &file.output,
                previous.as_deref(),
                &bytes,
                Some(time),
            )?;
            self.frozen
                .insert(file.output.clone(), (mutation::hash(&bytes), write));
        }
        Ok(unchanged_profile)
    }

    fn protect_files(&self, db: &mut Connection, id: &str, host: &Host) -> Result<()> {
        let mut protected = Vec::new();
        let (runtime, _) =
            mutation::snapshot_file(&host.runtime_config)?.ok_or_else(runtime_unverified)?;
        checked_runtime_config(&runtime)?;
        let development = mutation::snapshot_file(&host.runtime_dev_config)?;
        if let Some((bytes, _)) = &development {
            checked_runtime_config(bytes)?;
        }
        protected.push(mutation::protect_file(
            db,
            &host.runtime_config,
            &mutation::hash(&runtime),
            None,
        )?);
        let (dev_hash, dev_id) = match development {
            Some((bytes, _)) => (mutation::hash(&bytes), None),
            None => {
                let bytes = br#"{"runtimeOptions":{}}"#;
                preflight::prepare_file_edit(db, id, &host.runtime_dev_config, Some(host))?;
                let applied = mutation::apply_file(db, id, &host.runtime_dev_config, None, bytes)?;
                (mutation::hash(bytes), Some(applied))
            }
        };
        protected.push(mutation::protect_file(
            db,
            &host.runtime_dev_config,
            &dev_hash,
            dev_id.as_deref(),
        )?);
        for (path, hash) in &host.input_hashes {
            let (hash, identity) = match self.frozen.get(path) {
                Some((expected, identity)) => (expected, Some(identity.as_str())),
                None => (hash, None),
            };
            protected.push(mutation::protect_file(db, path, hash, identity)?);
        }
        for file in &host.files {
            let (hash, write) = self.frozen.get(&file.output).ok_or_else(unknown)?;
            let output = mutation::protect_file(db, &file.output, hash, Some(write))?;
            let source = mutation::protect_file(db, &file.source, hash, None)?;
            protected.extend([output, source]);
        }
        if !host.files.iter().any(|file| {
            path_matches(&file.source, &host.working_config)
                || path_matches(&file.output, &host.working_config)
        }) {
            let hash = host.working_hash.as_deref().ok_or_else(unknown)?;
            protected.push(mutation::protect_file(
                db,
                &host.working_config,
                hash,
                None,
            )?);
        }
        self.held_files
            .lock()
            .map_err(|_| unknown())?
            .entry(id.into())
            .or_default()
            .extend(protected);
        Ok(())
    }

    fn bind(
        &self,
        db: &mut Connection,
        id: &str,
        host: &Host,
        unchanged_profile: bool,
    ) -> Result<Resource> {
        let mut resource = load_host(db, id, host.component)?;
        run::authorize_mutation(db, id)?;
        let probe = StartupProbe::for_resource(self.app, &resource)?;
        if unchanged_profile
            && !host.solution.with_extension("slnLaunch").exists()
            && !host.solution.with_extension("slnLaunch.user").exists()
        {
            let observed = vs_call(self.app, &resource, "inspectVs", json!({}), QUERY)?;
            let mut candidates = observed
                .instances
                .iter()
                .filter(|state| state.reusable(host));
            if let Some(state) = candidates.next().filter(|_| candidates.next().is_none()) {
                let identity = (
                    state.vs_pid,
                    preflight::filetime(&state.vs_created).ok_or_else(unknown)?,
                );
                match bind_process(db, &resource, identity, "borrowed", None) {
                    Ok(()) => return load_host(db, id, host.component),
                    Err(error) if error.code == "ResourceBusy" => {}
                    Err(error) => return Err(error),
                }
            }
        }
        let before = activity(self.app, &resource)?.visual_studios;
        let dispatch = begin_dispatch(db, &resource, "createVs", json!({"existing":before}), true)?;
        let created = vs_call(
            self.app,
            &resource,
            "openSolution",
            json!({"create":true,"dispatchId":dispatch,"probeSpec":probe.spec}),
            QUERY,
        )?
        .process
        .ok_or_else(unknown)?;
        bind_process(
            db,
            &resource,
            created.identity()?,
            "created",
            Some(&dispatch),
        )?;
        resource = load_host(db, id, host.component)?;
        let deadline = Instant::now() + LOAD;
        loop {
            run::authorize_mutation(db, id)?;
            let result = vs_call(self.app, &resource, "inspectVs", json!({}), QUERY);
            if result.is_ok_and(|reply| {
                reply
                    .state
                    .is_some_and(|state| state.idle() && state.solution_path.as_os_str().is_empty())
            }) {
                break;
            }
            if Instant::now() >= deadline || !wait(self.cancel, Duration::from_secs(1)) {
                return Err(unknown());
            }
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(unknown());
        }
        run::progress(db, id, "OpeningSolution")?;
        let dispatch = begin_dispatch(db, &resource, "openSolution", json!({}), true)?;
        let mut observed = vs_call(
            self.app,
            &resource,
            "openSolution",
            json!({"dispatchId":dispatch}),
            remaining,
        );
        // A timed-out DTE call can still finish inside VS. Reinspect, never re-dispatch Open.
        let mut last_error = None;
        let deadline = deadline + Duration::from_secs(20);
        loop {
            match observed {
                Ok(reply)
                    if reply
                        .state
                        .as_ref()
                        .is_some_and(|state| state.project_matches(host) && state.idle()) =>
                {
                    complete_dispatch(db, &resource.id, &dispatch)?;
                    return Ok(resource);
                }
                Ok(reply) if reply.process.is_none() => return Err(unknown()),
                Ok(_) => {}
                Err(error) => last_error = Some(error),
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(match last_error {
                    Some(e) if e.code != "HelperTimeout" => e,
                    _ => run::error("SolutionOpenTimeout"),
                });
            }
            if !wait(self.cancel, remaining.min(Duration::from_millis(300))) {
                return Err(run::error("Cancelled"));
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(match last_error {
                    Some(e) if e.code != "HelperTimeout" => e,
                    _ => run::error("SolutionOpenTimeout"),
                });
            }
            observed = vs_call(
                self.app,
                &resource,
                "inspectVs",
                json!({}),
                remaining.min(QUERY),
            );
        }
    }

    fn bind_shared(
        &self,
        db: &mut Connection,
        id: &str,
        host: &Host,
        primary: &str,
        startup_project: &str,
    ) -> Result<Resource> {
        let resource = load_host(db, id, host.component)?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        run::authorize_mutation(&tx, id)?;
        if tx.execute(
            "UPDATE t_test_env_resource SET vs_owner='shared',phase='Bound',updated_utc=?4,
               intent_json=json_set(intent_json,'$.sharedVsResource',?2,'$.startupProject',?3)
             WHERE id=?1 AND phase='Intent' AND EXISTS (
               SELECT 1 FROM t_test_env_resource p
                WHERE p.id=?2 AND p.run_id=t_test_env_resource.run_id
                  AND p.component='WebApiHost' AND p.resource_key='host' AND p.phase='Bound'
                  AND p.solution_path=t_test_env_resource.solution_path AND p.vs_pid IS NOT NULL
             )",
            params![resource.id, primary, startup_project, run::now()],
        )? != 1
        {
            return Err(unknown());
        }
        tx.commit()?;
        load_resource(db, &resource.id)
    }

    fn dispatch(
        &self,
        db: &mut Connection,
        resource: &Resource,
        op: &'static str,
        mut fields: Value,
        timeout: Duration,
    ) -> Result<(String, VsReply)> {
        if timeout.is_zero() || self.cancel.is_cancelled() {
            return Err(run::error("Cancelled"));
        }
        let dispatch = begin_dispatch(db, resource, op, fields.clone(), true)?;
        fields["dispatchId"] = dispatch.clone().into();
        let reply = vs_call(self.app, resource, op, fields, timeout)?;
        Ok((dispatch, reply))
    }

    fn start_debug(&self, db: &mut Connection, id: &str, host: &Host) -> Result<()> {
        let resource = load_host(db, id, host.component)?;
        let vs = resource.vs.ok_or_else(unknown)?;
        let user = mutation::snapshot_file(&preflight::user_file(&host.project)?)?;
        if profile_xml(
            user.as_ref().map(|(bytes, _)| bytes.as_slice()),
            &host.launch_profile,
        )?
        .is_some()
        {
            return Err(TestEnvError::new(
                "LaunchProfileUnverified",
                "F5 前项目用户文件中的启动项已变化",
            ));
        }
        let ports = host
            .endpoints
            .iter()
            .filter_map(reqwest::Url::port_or_known_default)
            .collect::<Vec<_>>();
        if !preflight::listeners(self.app, &ports)?.is_empty() {
            return Err(TestEnvError::new(
                "PortOccupied",
                "启动前端口已被其他进程占用",
            ));
        }
        let log = FreshLog::before(host)?;
        let probe = StartupProbe::for_resource(self.app, &resource)?;
        let output_hash = &self.frozen.get(&host.selected).ok_or_else(unknown)?.0;
        let working_hash = host
            .files
            .iter()
            .find(|file| {
                path_matches(&file.source, &host.working_config)
                    || path_matches(&file.output, &host.working_config)
            })
            .and_then(|file| self.frozen.get(&file.output).map(|entry| entry.0.as_str()))
            .or(host.working_hash.as_deref())
            .unwrap_or(output_hash);
        let context = context(host, &resource);
        let primary_host = if let Some(peer) = resource.external_peer()? {
            Some(peer)
        } else if resource.vs_owner == "shared" {
            let api = load_resource(
                db,
                resource.intent["sharedVsResource"]
                    .as_str()
                    .ok_or_else(unknown)?,
            )?;
            if api.phase != "Running" || api.vs != resource.vs {
                return Err(unknown());
            }
            Some(api.host.ok_or_else(unknown)?)
        } else {
            None
        };
        let target = json!({"context": context, "target": host.target, "ports": ports});
        let dispatch = begin_dispatch(db, &resource, "startDebug", target, true)?;
        probe.arm(host, &dispatch, output_hash, working_hash)?;
        if let Err(error) = run::authorize_mutation(db, id) {
            complete_dispatch(db, &resource.id, &dispatch)?;
            return Err(error);
        }
        let Some(acknowledged) = vs_call(
            self.app,
            &resource,
            "startDebug",
            json!({
                "context": context, "dispatchId": dispatch,
                "existingTarget": primary_host.map(|(pid, created)| json!({"pid":pid,"created":created.to_string()}))
            }),
            BUILD,
        )?
        .confirm_debug_start(vs, &dispatch)?
        else {
            complete_dispatch(db, &resource.id, &dispatch)?;
            return Err(TestEnvError::new(
                "DebugDispatchRejected",
                "Visual Studio 在执行 F5 前检测到状态变化",
            ));
        };
        let deadline = Instant::now() + HTTP;
        loop {
            let observed = vs_call(self.app, &resource, "inspectDebug", json!({}), QUERY);
            let Some(state) = observed.ok().and_then(|reply| reply.state) else {
                if Instant::now() >= deadline {
                    return Err(unknown());
                }
                std::thread::sleep(Duration::from_millis(500));
                continue;
            };
            if !state.context_matches(host, context.startup_project) {
                return Err(unknown());
            }
            if state.build_state == 3 && state.build_errors != 0 {
                if state.idle() {
                    complete_dispatch(db, &resource.id, &dispatch)?;
                }
                return Err(run::error("BuildFailed"));
            }
            let active = preflight::listeners(self.app, &ports)?;
            if primary_host.is_some_and(|identity| !state.has_target(identity)) {
                return Err(unknown());
            }
            if let Some(process) = attributable(
                host,
                &state,
                &active,
                &ports,
                1 + usize::from(primary_host.is_some()),
            )? {
                let (pid, created) = process.identity()?;
                let evidence = probe.read_receipt()?.ok_or_else(runtime_unverified)?;
                evidence.verify(host, &dispatch, (pid, created), acknowledged, output_hash)?;
                let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
                if tx.execute("UPDATE t_test_env_resource SET host_pid=?2,host_created=?3,host_owner='created',
                       phase='Running',updated_utc=?4 WHERE id=?1 AND json_extract(intent_json,'$.dispatch.id')=?5",
                    params![resource.id,pid,created,run::now(),dispatch])? != 1 {
                    return Err(unknown());
                }
                tx.execute("UPDATE t_test_env_resource SET host_owner='created',phase='Running',updated_utc=?3
                       WHERE run_id=?1 AND component=?2 AND resource_key<>'host' AND phase='Intent'",
                    params![id, resource.component, run::now()])?;
                complete_dispatch(&tx, &resource.id, &dispatch)?;
                run::append(
                    &tx,
                    id,
                    "VisualStudio",
                    "DebugHostVerified",
                    &format!(
                        "Visual Studio PID {} · {} · 宿主 PID {pid}",
                        vs.0,
                        if primary_host.is_some() {
                            "启动新实例"
                        } else {
                            "Debug.Start"
                        },
                    ),
                )?;
                tx.commit()?;
                if self.cancel.is_cancelled() {
                    return Err(run::error("Cancelled"));
                }
                if host.component != Component::WebClient {
                    probe_host(host, Instant::now() + HTTP, self.cancel)?;
                }
                log.verify(host)?;
                run::record_check(
                    db,
                    id,
                    RunCheck {
                        code: "DebugHostVerified".into(),
                        component: Some(host.component),
                        status: CheckStatus::Verified,
                        checked_utc: run::now(),
                        source: "VisualStudio".into(),
                        message: format!(
                            "{} · {} · {} · PID {} · {}",
                            host.endpoints[0],
                            host.launch_profile,
                            evidence.working.display(),
                            pid,
                            evidence.config.display()
                        ),
                        field: None,
                    },
                )?;
                return Ok(());
            }
            if state.idle() {
                if let Some(receipt) = probe.read_receipt()? {
                    if !receipt.verified
                        && receipt.dispatch == dispatch
                        && receipt.identity.1 >= acknowledged
                        && !process_alive(self.app, receipt.identity)?
                    {
                        complete_dispatch(db, &resource.id, &dispatch)?;
                        return Err(runtime_unverified());
                    }
                }
            }
            if Instant::now() >= deadline {
                return Err(unknown());
            }
            std::thread::sleep(Duration::from_millis(500));
        }
    }

    fn check_clients(&self, db: &Connection, id: &str) -> Result<()> {
        let plan = self.plan.as_ref().ok_or_else(unknown)?;
        if plan.web_login.is_some() {
            browser::observe_web(db, id, web_base(plan)?, self.cancel)?;
        }
        if plan.pda.is_some() {
            browser::observe(db, id, &pda::endpoint(db, id, self.jobs)?, self.cancel)?;
        }
        Ok(())
    }
    fn await_retry(
        &mut self,
        db: &mut Connection,
        id: &str,
        component: Component,
        source: &str,
        e: TestEnvError,
    ) -> Result<bool> {
        let mut check = check_error(&e);
        check.component = Some(component);
        check.source = source.to_owned();
        run::record_check(db, id, check)?;
        if !retryable(&e.code) && e.code != "DebugPaused" {
            return Err(e);
        }
        run::progress(db, id, "AwaitingRetry")?;
        let mut next_check = Instant::now();
        while wait(self.cancel, Duration::from_millis(500)) {
            let retry = run::take_retry(db, id)?;
            if retry.is_some() || Instant::now() >= next_check {
                // Keep the last failure visible while continuing all safety checks.
                for sample in self.plan.as_mut().ok_or_else(unknown)?.observations() {
                    sample?;
                }
                match self.check_processes(db, id) {
                    Err(e) if e.code == "DebugPaused" => {
                        if retry.is_some() {
                            run::record_check(db, id, check_error(&e))?;
                            run::progress(db, id, "AwaitingRetry")?;
                        }
                    }
                    Err(e) => return Err(e),
                    Ok(()) if retry.is_some() => return Ok(retry == Some(true)),
                    Ok(()) => {}
                }
                next_check = Instant::now() + Duration::from_secs(15);
            }
        }
        Err(run::error("Cancelled"))
    }

    fn check_processes(&self, db: &Connection, id: &str) -> Result<()> {
        let plan = self.plan.as_ref().ok_or_else(unknown)?;
        plan.verify_external(self.app)?;
        for host in &plan.hosts {
            let resource = load_host(db, id, host.component)?;
            let state = vs_call(self.app, &resource, "inspectDebug", json!({}), QUERY)?
                .state
                .ok_or_else(|| run::error("HostExited"))?;
            if state.debug_mode == 2 {
                return Err(TestEnvError::new("DebugPaused", "Visual Studio 调试已暂停"));
            }
            if state.debug_mode != 3
                || !state.context_matches(host, context(host, &resource).startup_project)
            {
                return Err(run::error("HostExited"));
            }
            let ports = host
                .endpoints
                .iter()
                .filter_map(reqwest::Url::port_or_known_default)
                .collect::<Vec<_>>();
            let active = preflight::listeners(self.app, &ports)?;
            let peer = resource.external_peer()?;
            if peer.is_some_and(|identity| !state.has_target(identity)) {
                return Err(run::error("HostExited"));
            }
            if attributable(
                host,
                &state,
                &active,
                &ports,
                plan.hosts.len() + usize::from(peer.is_some()),
            )?
            .and_then(|p| p.identity().ok())
                != resource.host
            {
                return Err(run::error("HostExited"));
            }
        }
        Ok(())
    }

    fn check_hosts(&self, db: &Connection, id: &str) -> Result<()> {
        self.check_processes(db, id)?;
        self.probe_hosts()
    }

    fn probe_hosts(&self) -> Result<()> {
        for host in &self.plan.as_ref().ok_or_else(unknown)?.hosts {
            probe_host(host, Instant::now() + QUERY, self.cancel).map_err(|e| {
                if host.component == Component::WebApiHost && e.code == "HostProbeFailed" {
                    TestEnvError::new("ApiProbeFailed", &e.message)
                } else {
                    e
                }
            })?;
        }
        Ok(())
    }

    fn sample(&mut self, db: &mut Connection, id: &str) -> Result<()> {
        let plan = self.plan.as_mut().ok_or_else(unknown)?;
        for check in plan.observations() {
            run::record_check(db, id, check?)?;
        }
        Ok(())
    }

    fn observe_window(&mut self, db: &mut Connection, id: &str) -> Result<()> {
        let deadline = Instant::now() + Duration::from_secs(100);
        let start = Instant::now();
        let mut samples = Vec::new();
        for interval in [0, 5, 10, 15] {
            if !wait(self.cancel, Duration::from_secs(interval)) {
                return Err(run::error("Cancelled"));
            }
            if let Err(error) = self.sample(db, id) {
                run::record_check(db, id, check_error(&error))?;
                return Err(error);
            }
            samples.push(start.elapsed());
            if Instant::now() > deadline {
                return Err(TestEnvError::new(
                    "ObservationTimeout",
                    "授权观察超过本轮时间预算",
                ));
            }
        }
        if !observation_complete(&samples) {
            return Err(TestEnvError::new(
                "ObservationIncomplete",
                "授权结果未覆盖本轮观察窗口",
            ));
        }
        self.check_hosts(db, id)?;
        self.check_clients(db, id)
    }
}

fn wait(token: &CancellationToken, duration: Duration) -> bool {
    if token.is_cancelled() {
        return false;
    }
    tauri::async_runtime::block_on(async {
        tokio::select! {
            biased;
            _ = token.cancelled() => false,
            _ = tokio::time::sleep(duration) => true,
        }
    })
}

fn observation_complete(samples: &[Duration]) -> bool {
    samples.len() == 4
        && samples.windows(2).zip([5, 10, 15]).all(|(pair, gap)| {
            pair[1]
                .checked_sub(pair[0])
                .is_some_and(|elapsed| elapsed >= Duration::from_secs(gap))
        })
}

fn unknown() -> TestEnvError {
    run::error("OwnershipUnknown")
}

fn check_error(e: &TestEnvError) -> RunCheck {
    RunCheck {
        component: None,
        code: e.code.clone(),
        message: e.message.clone(),
        status: if e.code.ends_with("Unverified") {
            CheckStatus::Unverified
        } else {
            CheckStatus::Failed
        },
        checked_utc: run::now(),
        source: "Observation".into(),
        field: None,
    }
}

fn path_matches(left: &Path, right: &Path) -> bool {
    workspace::physical_key(left, true)
        .ok()
        .zip(workspace::physical_key(right, true).ok())
        .is_some_and(|(left, right)| left == right)
}

fn web_base(plan: &Plan) -> Result<&str> {
    plan.hosts
        .iter()
        .find(|h| h.component == Component::WebClient)
        .and_then(|h| h.endpoints.first())
        .map(|url| url.as_str())
        .ok_or_else(unknown)
}

fn plan_signature(plan: &Plan) -> Result<Value> {
    let hosts = plan.hosts.iter().map(|host| json!({
        "project":host.project, "working":host.working, "settings":host.settings,
        "launch":host.launch_profile, "environment":host.environment,
        "source":host.source_hash, "target":host.target, "urls":host.endpoints,
        "files":host.files.iter().map(|file| (&file.source,&file.output,&file.hash)).collect::<Vec<_>>(),
        "inputHashes":host.input_hashes,"workingHash":host.working_hash,
        "changed":host.changed_source.as_deref().map(mutation::hash),
    })).collect::<Vec<_>>();
    Ok(
        json!({"resources":plan.resources,"buildScopes":plan.build_scopes,"runtimeScopes":plan.runtime_scopes,
        "hosts":hosts,"msbuild":plan.msbuild,"clients":plan.client_signature(),
        "externalDebugger":plan.external.as_ref().and_then(preflight::ExternalApi::debug_target)}),
    )
}

pub(super) fn external_startup_project(
    app: &AppHandle,
    host: &Host,
    peer: preflight::ExternalDebugTarget,
) -> Result<String> {
    let invalid = || run::error("LocalApiVsUnverified");
    let reply: VsReply = helper::call(
        app,
        "inspectDebug",
        &json!({
            "runId":Uuid::nil(), "component":host.component, "solutionPath":host.solution,
            "projectPath":host.project, "vsPid":peer.vs.0,"vsCreated":peer.vs.1.to_string()
        }),
        QUERY,
    )
    .map_err(|_| invalid())?;
    let state = reply.state.ok_or_else(invalid)?;
    let [startup] = state.fields.startup_projects.as_slice() else {
        return Err(invalid());
    };
    if Some((state.vs_pid, peer.vs.1)) != reply.process.as_ref().and_then(|p| p.identity().ok())
        || (
            state.vs_pid,
            preflight::filetime(&state.vs_created).ok_or_else(invalid)?,
        ) != peer.vs
        || state.debug_mode != 3
        || state.build_state == 2
        || !state.dirty_documents.is_empty()
        || state.debug_target_count != 1
        || state.targets.len() != 1
        || !state.has_target(peer.host)
        || !state.context_matches(host, startup)
    {
        return Err(invalid());
    }
    Ok(startup.clone())
}

fn context<'a>(host: &'a Host, resource: &'a Resource) -> Context<'a> {
    Context {
        configuration: &host.mapping.solution_config,
        platform: &host.mapping.solution_platform,
        project_configuration: &host.mapping.project_config,
        project_platform: &host.mapping.project_platform,
        unique_name: &host.unique_name,
        startup_project: resource.intent["startupProject"]
            .as_str()
            .unwrap_or(&host.unique_name),
        debug_profile: &host.launch_profile,
        require_debug_profile: matches!(resource.vs_owner.as_str(), "borrowed" | "shared")
            && !host.single_launch_profile,
    }
}

fn vs_call(
    app: &AppHandle,
    resource: &Resource,
    op: &'static str,
    details: Value,
    timeout: Duration,
) -> Result<VsReply> {
    let reply: VsReply = helper::call(app, op, &resource.request(details)?, timeout)?;
    if let (Some(expected), Some(process)) = (resource.vs, reply.process.as_ref()) {
        if process.identity()? != expected {
            return Err(unknown());
        }
    }
    if let (Some(expected), Some(state)) = (resource.vs, reply.state.as_ref()) {
        if (
            state.vs_pid,
            preflight::filetime(&state.vs_created).ok_or_else(unknown)?,
        ) != expected
        {
            return Err(unknown());
        }
    }
    Ok(reply)
}

fn load_host(db: &Connection, run: &str, component: Component) -> Result<Resource> {
    let id: String = db.query_row(
        "SELECT id FROM t_test_env_resource WHERE run_id=?1 AND component=?2 AND resource_key='host'",
        params![run,format!("{component:?}")], |row| row.get(0),
    )?;
    load_resource(db, &id)
}

fn load_resource(db: &Connection, id: &str) -> Result<Resource> {
    let row = db.query_row(
        "SELECT r.run_id,r.component,r.solution_path,r.project_path,coalesce(r.vs_pid,p.vs_pid),
                coalesce(r.vs_created,p.vs_created),r.host_pid,r.host_created,
                r.vs_owner,r.host_owner,r.phase,r.intent_json,r.vs_fields_json
         FROM t_test_env_resource r LEFT JOIN t_test_env_resource p
           ON r.vs_owner='shared' AND p.id=json_extract(r.intent_json,'$.sharedVsResource')
           AND p.run_id=r.run_id AND p.component='WebApiHost' AND p.resource_key='host'
         WHERE r.id=?1",
        [id], |r| Ok((r.get(0)?,r.get(1)?,r.get::<_, Option<String>>(2)?,r.get::<_, Option<String>>(3)?,
            r.get::<_, Option<u32>>(4)?,r.get::<_, Option<i64>>(5)?,r.get::<_, Option<u32>>(6)?,
            r.get::<_, Option<i64>>(7)?,r.get(8)?,r.get::<_, String>(9)?,r.get(10)?,
            r.get::<_, String>(11)?,r.get::<_, String>(12)?)),
    ).optional()?.ok_or_else(unknown)?;
    Ok(Resource {
        id: id.into(),
        run: row.0,
        component: row.1,
        solution: row.2.map(PathBuf::from),
        project: row.3.map(PathBuf::from),
        vs: row.4.zip(row.5),
        host: row.6.zip(row.7),
        vs_owner: row.8,
        external: row.9 == "external",
        phase: row.10,
        intent: serde_json::from_str(&row.11).map_err(|_| unknown())?,
        fields: if row.12 == "{}" {
            None
        } else {
            Some(serde_json::from_str(&row.12).map_err(|_| unknown())?)
        },
    })
}

fn begin_dispatch(
    db: &mut Connection,
    resource: &Resource,
    op: &str,
    target: Value,
    starting: bool,
) -> Result<String> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if starting {
        run::authorize_mutation(&tx, &resource.run)?;
    }
    let id = Uuid::new_v4().to_string();
    let value = serde_json::to_string(&Dispatch {
        id: id.clone(),
        op: op.into(),
        target,
    })
    .map_err(|_| unknown())?;
    let changed = tx.execute(
        "UPDATE t_test_env_resource SET intent_json=json_set(intent_json,'$.dispatch',json(?2)),updated_utc=?3,
            phase=CASE WHEN ?4 THEN phase ELSE 'Stopping' END
         WHERE id=?1 AND json_extract(intent_json,'$.dispatch') IS NULL AND phase NOT IN ('Released','Detached')",
        params![resource.id,value,run::now(),starting],
    )?;
    if changed != 1 {
        return Err(unknown());
    }
    run::append(
        &tx,
        &resource.run,
        "VisualStudio",
        op,
        "已登记 Visual Studio 操作意图",
    )?;
    tx.commit()?;
    Ok(id)
}

#[cfg(test)]
pub(super) fn record_test_dispatch(db: &mut Connection, id: &str) {
    let resource = load_resource(db, id).unwrap();
    begin_dispatch(db, &resource, "debugStart", serde_json::json!({}), true).unwrap();
}

fn complete_dispatch(db: &Connection, resource: &str, dispatch: &str) -> Result<()> {
    let changed = db.execute(
        "UPDATE t_test_env_resource SET intent_json=json_remove(intent_json,'$.dispatch'),updated_utc=?3
         WHERE id=?1 AND json_extract(intent_json,'$.dispatch.id')=?2",
        params![resource,dispatch,run::now()],
    )?;
    if changed != 1 {
        return Err(unknown());
    }
    Ok(())
}

fn bind_process(
    db: &mut Connection,
    resource: &Resource,
    vs: (u32, i64),
    owner: &str,
    dispatch: Option<&str>,
) -> Result<()> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if owner == "borrowed" {
        run::authorize_mutation(&tx, &resource.run)?;
    }
    let result = tx.execute(
        "UPDATE t_test_env_resource SET vs_pid=?2,vs_created=?3,vs_owner=?4,phase='Bound',updated_utc=?5
         WHERE id=?1 AND vs_pid IS NULL AND phase='Intent'",
        params![resource.id,vs.0,vs.1,owner,run::now()],
    ).map_err(|e| {
        if e.sqlite_error_code() == Some(rusqlite::ErrorCode::ConstraintViolation) {
            run::error("ResourceBusy")
        } else { e.into() }
    })?;
    if result != 1 {
        return Err(unknown());
    }
    if let Some(dispatch) = dispatch {
        complete_dispatch(&tx, &resource.id, dispatch)?;
    }
    tx.commit()?;
    Ok(())
}

fn attributable<'a>(
    host: &Host,
    state: &'a VsState,
    listeners: &[preflight::Listener],
    ports: &[u16],
    expected_count: usize,
) -> Result<Option<&'a Process>> {
    if state.debug_target_count != expected_count
        || state.targets.len() != expected_count
        || !matches!(state.debug_mode, 2 | 3)
    {
        return Ok(None);
    }
    let Some(target) = state.targets.iter().find(|target| {
        listeners
            .iter()
            .any(|listener| listener.pid == target.pid && listener.created == target.created)
    }) else {
        return Ok(None);
    };
    let Some(path) = &target.path else {
        return Ok(None);
    };
    let executable = host.target.with_extension("exe");
    let target_matches = path_matches(path, &executable)
        || (path
            .file_name()
            .is_some_and(|name| name.eq_ignore_ascii_case("dotnet.exe"))
            && target
                .dll_path
                .as_deref()
                .is_some_and(|dll| path_matches(dll, &host.target)));
    if !target_matches {
        return Ok(None);
    }
    let (pid, created) = target.identity()?;
    if listeners
        .iter()
        .any(|port| port.pid != pid || preflight::filetime(&port.created) != Some(created))
        || ports
            .iter()
            .any(|port| !listeners.iter().any(|l| l.port == *port))
    {
        return Ok(None);
    }
    Ok(Some(target))
}

fn retryable(code: &str) -> bool {
    matches!(
        code,
        "HostProbeFailed"
            | "ApiProbeFailed"
            | "AuthenticationFailed"
            | "LoginButtonUnavailable"
            | "LoginFillFailed"
            | "LoginRequestMissing"
            | "LoginResponseMissing"
            | "LoginChanged"
            | "LoginNavigationTimeout"
            | "HomeIdentityMissing"
            | "WebMenuTimeout"
            | "LoginTimeout"
            | "LoginTransportFailed"
            | "BusinessProbeFailed"
    )
}

fn probe_redirects(web: bool) -> reqwest::redirect::Policy {
    if !web {
        return reqwest::redirect::Policy::none();
    }
    reqwest::redirect::Policy::custom(|attempt| {
        let target = attempt.url();
        if attempt.previous().len() <= 5
            && target.username().is_empty()
            && target.password().is_none()
            && attempt
                .previous()
                .first()
                .is_some_and(|start| start.origin() == target.origin())
        {
            attempt.follow()
        } else {
            attempt.error("unsafe or excessive host redirect")
        }
    })
}

fn probe_host(host: &Host, deadline: Instant, token: &CancellationToken) -> Result<()> {
    let url = host.endpoints[0]
        .join(&host.probe.path)
        .map_err(|_| run::error("HostProbeFailed"))?;
    if url.origin() != host.endpoints[0].origin() {
        return Err(run::error("HostProbeFailed"));
    }
    let mut last = run::error("HostProbeFailed");
    loop {
        let budget = deadline.saturating_duration_since(Instant::now());
        if budget.is_zero() {
            return Err(last);
        }
        let result = tauri::async_runtime::block_on(async {
            let client = reqwest::Client::builder()
                .no_proxy()
                .redirect(probe_redirects(host.component == Component::WebClient))
                .timeout(if host.component == Component::WebClient {
                    budget
                } else {
                    budget.min(QUERY)
                })
                .build()
                .map_err(|_| run::error("HostProbeFailed"))?;
            let reply = tokio::select! {
                biased;
                _ = token.cancelled() => return Err(run::error("Cancelled")),
                reply = preflight::http_get(&client, url.as_str(), host.probe.status, host.probe.marker.is_some()) => reply?,
            };
            if let Some(marker) = &host.probe.marker {
                if !String::from_utf8_lossy(&reply).contains(marker) {
                    return Err(TestEnvError::new(
                        "HostProbeFailed",
                        "页面已响应，但没有找到预期的登录表单标记",
                    ));
                }
            }
            Ok::<_, TestEnvError>(())
        });
        match result {
            Err(e) if e.code == "HostProbeFailed" => {
                last = TestEnvError::new(
                    "HostProbeFailed",
                    &format!("{} · {}", url.path(), e.message),
                );
                if !wait(
                    token,
                    Duration::from_secs(1).min(deadline.saturating_duration_since(Instant::now())),
                ) {
                    return Err(run::error("Cancelled"));
                }
            }
            other => return other,
        }
    }
}

struct FreshLog {
    path: PathBuf,
    offset: u64,
    prefix_hash: Option<String>,
}

impl FreshLog {
    fn before(host: &Host) -> Result<Self> {
        let path = host
            .target
            .parent()
            .ok_or_else(unknown)?
            .join("logs/Host.log");
        let (offset, prefix_hash) = match File::open(&path) {
            Ok(file) => {
                let offset = file.metadata().map_err(|_| unknown())?.len();
                let prefix = log_bytes(file, offset.saturating_sub(4096), offset.min(4096))?;
                (offset, Some(mutation::hash(&prefix)))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (0, None),
            Err(_) => return Err(unknown()),
        };
        Ok(Self {
            path,
            offset,
            prefix_hash,
        })
    }

    fn verify(&self, host: &Host) -> Result<()> {
        let failure = || {
            TestEnvError::new(
                "RuntimeConfigUnverified",
                "本轮宿主日志未能证明实际环境和程序基目录",
            )
        };
        let file = File::open(&self.path).map_err(|_| failure())?;
        if let Some(hash) = &self.prefix_hash {
            let prefix = log_bytes(
                file.try_clone().map_err(|_| failure())?,
                self.offset.saturating_sub(4096),
                self.offset.min(4096),
            )?;
            if mutation::hash(&prefix) != *hash {
                return Err(failure());
            }
        }
        let current = log_bytes(file, self.offset, 1024 * 1024)?;
        let log = String::from_utf8_lossy(&current);
        let environment = format!("宿主环境:{} urls:", host.environment);
        let base_ok = log
            .lines()
            .filter_map(|line| line.split_once("SetCurrentDirectory:"))
            .any(|(_, path)| {
                host.target
                    .parent()
                    .is_some_and(|dir| path_matches(Path::new(path.trim()), dir))
            });
        if !log.contains(&environment) || !base_ok {
            return Err(failure());
        }
        Ok(())
    }
}

fn log_bytes(mut file: File, start: u64, length: u64) -> Result<Vec<u8>> {
    file.seek(SeekFrom::Start(start)).map_err(|_| unknown())?;
    let mut bytes = Vec::new();
    file.take(length)
        .read_to_end(&mut bytes)
        .map_err(|_| unknown())?;
    Ok(bytes)
}

struct StartupProbe {
    directory: PathBuf,
    assembly: PathBuf,
    spec: PathBuf,
    receipt: PathBuf,
}

#[derive(Debug)]
struct StartupReceipt {
    dispatch: String,
    verified: bool,
    identity: (u32, i64),
    environment: String,
    working: PathBuf,
    config: PathBuf,
    hash: String,
}

fn runtime_unverified() -> TestEnvError {
    TestEnvError::new(
        "RuntimeConfigUnverified",
        "宿主进入 Main 前的实际启动目录或配置未通过核验",
    )
}

const STARTUP_HOOKS: &str = "STARTUP_HOOKS";
const STARTUP_SPEC: &str = "SmomPublish.StartupSpec";
const STARTUP_TARGET: &str = "SmomPublish.StartupTarget";
const STARTUP_HOOK_SUPPORT: &str = "System.StartupHookProvider.IsSupported";

fn checked_runtime_config(runtime: &[u8]) -> Result<Value> {
    let settings: Value = serde_json::from_slice(runtime).map_err(|_| runtime_unverified())?;
    let options = settings
        .get("runtimeOptions")
        .and_then(Value::as_object)
        .ok_or_else(runtime_unverified)?;
    if let Some(properties) = options.get("configProperties") {
        let properties = properties.as_object().ok_or_else(runtime_unverified)?;
        for (key, value) in properties {
            if [STARTUP_HOOKS, STARTUP_SPEC, STARTUP_TARGET]
                .iter()
                .any(|reserved| key.eq_ignore_ascii_case(reserved))
                || (key.eq_ignore_ascii_case(STARTUP_HOOK_SUPPORT)
                    && value.as_bool() != Some(true)
                    && !value
                        .as_str()
                        .is_some_and(|value| value.eq_ignore_ascii_case("true")))
            {
                return Err(runtime_unverified());
            }
        }
    }
    Ok(settings)
}

#[cfg(test)]
fn guarded_runtime_config(
    mut settings: Value,
    probe: &StartupProbe,
    target: &Path,
) -> Result<Vec<u8>> {
    let runtime = settings
        .get_mut("runtimeOptions")
        .and_then(Value::as_object_mut)
        .ok_or_else(runtime_unverified)?;
    let properties = runtime
        .entry("configProperties")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or_else(runtime_unverified)?;
    let assembly = probe
        .assembly
        .to_str()
        .filter(|path| !path.contains(';'))
        .ok_or_else(runtime_unverified)?;
    let spec = probe.spec.to_str().ok_or_else(runtime_unverified)?;
    let target = target.to_str().ok_or_else(runtime_unverified)?;
    properties.insert(STARTUP_HOOKS.into(), assembly.into());
    properties.insert(STARTUP_SPEC.into(), spec.into());
    properties.insert(STARTUP_TARGET.into(), target.into());
    properties.insert(STARTUP_HOOK_SUPPORT.into(), true.into());
    serde_json::to_vec(&settings).map_err(|_| runtime_unverified())
}

impl StartupProbe {
    fn for_resource(app: &AppHandle, resource: &Resource) -> Result<Self> {
        let run = super::config_profile::identifier(&resource.run)?;
        let id = super::config_profile::identifier(&resource.id)?;
        let directory = app
            .path()
            .app_local_data_dir()
            .map_err(|_| runtime_unverified())?
            .join("test_environment")
            .join(run)
            .join(id);
        Ok(Self {
            assembly: directory.join("StartupProbe.dll"),
            spec: directory.join("start.txt"),
            receipt: directory.join("receipt.txt"),
            directory,
        })
    }

    fn compile(&self, app: &AppHandle) -> Result<()> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Reply {
            compiled: bool,
        }
        let parent = self.directory.parent().ok_or_else(runtime_unverified)?;
        fs::create_dir_all(parent).map_err(|_| runtime_unverified())?;
        fs::create_dir(&self.directory).map_err(|_| runtime_unverified())?;
        let reply: Reply = helper::call(
            app,
            "compileStartupProbe",
            &json!({"path":self.assembly}),
            LOAD,
        )?;
        if !reply.compiled {
            return Err(runtime_unverified());
        }
        Ok(())
    }

    fn arm(
        &self,
        host: &Host,
        dispatch: &str,
        output_hash: &str,
        working_hash: &str,
    ) -> Result<()> {
        let component = format!("{:?}", host.component);
        let lines = [
            dispatch,
            host.target.to_str().ok_or_else(runtime_unverified)?,
            &component,
            &host.environment,
            host.working.to_str().ok_or_else(runtime_unverified)?,
            host.selected.to_str().ok_or_else(runtime_unverified)?,
            output_hash,
            working_hash,
        ];
        if lines.iter().any(|line| line.contains(['\r', '\n'])) {
            return Err(runtime_unverified());
        }
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&self.spec)
            .map_err(|_| runtime_unverified())?;
        file.write_all(lines.join("\n").as_bytes())
            .map_err(|_| runtime_unverified())?;
        file.sync_all().map_err(|_| runtime_unverified())
    }

    fn read_receipt(&self) -> Result<Option<StartupReceipt>> {
        let file = match File::open(&self.receipt) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(runtime_unverified()),
        };
        let mut text = String::new();
        file.take(16 * 1024 + 1)
            .read_to_string(&mut text)
            .map_err(|_| runtime_unverified())?;
        if text.len() > 16 * 1024 {
            return Err(runtime_unverified());
        }
        StartupReceipt::parse(&text).map(Some)
    }

    fn retire(&self, keep_assembly: bool) -> Result<()> {
        if keep_assembly && self.assembly.is_file() {
            File::create(self.directory.join("retired")).map_err(|_| runtime_unverified())?;
        }
        for path in [&self.spec, &self.receipt] {
            if let Err(error) = fs::remove_file(path) {
                if error.kind() != std::io::ErrorKind::NotFound {
                    return Err(runtime_unverified());
                }
            }
        }
        if !keep_assembly {
            for file in ["StartupProbe.dll", "vs-activity.xml", "retired"] {
                if let Err(error) = fs::remove_file(self.directory.join(file)) {
                    if error.kind() != std::io::ErrorKind::NotFound {
                        return Err(runtime_unverified());
                    }
                }
            }
            let _ = fs::remove_dir(&self.directory);
        }
        Ok(())
    }

    fn may_be_referenced(&self, path: &Path) -> bool {
        let bytes = match fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) => return error.kind() != std::io::ErrorKind::NotFound,
        };
        let Ok(settings) = serde_json::from_slice::<Value>(&bytes) else {
            return true;
        };
        let Some(hooks) = settings.pointer("/runtimeOptions/configProperties/STARTUP_HOOKS") else {
            return false;
        };
        let Some(assembly) = self.assembly.to_str() else {
            return true;
        };
        hooks.as_str().is_none_or(|hooks| {
            hooks
                .split(';')
                .any(|hook| hook.eq_ignore_ascii_case(assembly))
        })
    }

    fn launch_profile_references(&self, path: &Path) -> bool {
        let bytes = match fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) => return error.kind() != std::io::ErrorKind::NotFound,
        };
        self.assembly.to_str().is_none_or(|assembly| {
            preflight::launch_probe_referenced(&bytes, assembly).unwrap_or(true)
        })
    }
}

impl StartupReceipt {
    fn parse(text: &str) -> Result<Self> {
        let lines = text.lines().collect::<Vec<_>>();
        let [dispatch, state, pid, created, environment, working, config, hash] = lines.as_slice()
        else {
            return Err(runtime_unverified());
        };
        let verified = match *state {
            "verified" => true,
            "rejected" => false,
            _ => return Err(runtime_unverified()),
        };
        let pid = pid
            .parse::<u32>()
            .ok()
            .filter(|pid| *pid > 0)
            .ok_or_else(runtime_unverified)?;
        let created = preflight::filetime(created).ok_or_else(runtime_unverified)?;
        Ok(Self {
            dispatch: (*dispatch).into(),
            verified,
            identity: (pid, created),
            environment: (*environment).into(),
            working: PathBuf::from(working),
            config: PathBuf::from(config),
            hash: (*hash).into(),
        })
    }

    fn verify(
        &self,
        host: &Host,
        dispatch: &str,
        process: (u32, i64),
        acknowledged: i64,
        hash: &str,
    ) -> Result<()> {
        if self.dispatch != dispatch
            || !self.verified
            || self.identity != process
            || self.identity.1 < acknowledged
            || self.environment != host.environment
            || !path_matches(&self.working, &host.working)
            || !path_matches(&self.config, &host.selected)
            || self.hash != hash
        {
            return Err(runtime_unverified());
        }
        Ok(())
    }
}

fn profile_xml(original: Option<&[u8]>, profile: &str) -> Result<Option<Vec<u8>>> {
    let invalid = || {
        TestEnvError::new(
            "LaunchProfileUnverified",
            "无法确认项目用户文件中的唯一启动项",
        )
    };
    if profile.is_empty()
        || !profile
            .chars()
            .all(|c| c.is_alphanumeric() || "-_. ".contains(c))
    {
        return Err(invalid());
    }
    let element = format!("<ActiveDebugProfile>{profile}</ActiveDebugProfile>");
    let Some(original) = original else {
        return Ok(Some(format!("<Project>\r\n  <PropertyGroup>\r\n    {element}\r\n  </PropertyGroup>\r\n</Project>\r\n").into_bytes()));
    };
    let xml = std::str::from_utf8(original).map_err(|_| invalid())?;
    let mut reader = quick_xml::Reader::from_str(xml.trim_start_matches('\u{feff}'));
    let mut buffer = Vec::new();
    loop {
        match reader.read_event(&mut buffer).map_err(|_| invalid())? {
            quick_xml::events::Event::Eof => break,
            quick_xml::events::Event::DocType(_) => return Err(invalid()),
            _ => {}
        }
        buffer.clear();
    }
    let matches = regex::Regex::new(r"(?s)<ActiveDebugProfile>([^<]*)</ActiveDebugProfile>")
        .map_err(|_| invalid())?;
    let selected = matches.captures_iter(xml).collect::<Vec<_>>();
    match selected.as_slice() {
        [existing] if &existing[1] == profile => Ok(None),
        [existing] => {
            let range = existing.get(0).ok_or_else(invalid)?.range();
            let mut updated = xml.to_owned();
            updated.replace_range(range, &element);
            Ok(Some(updated.into_bytes()))
        }
        [] if !xml.contains("ActiveDebugProfile") => {
            let position = xml.rfind("</Project>").ok_or_else(invalid)?;
            let ending = if xml.contains("\r\n") { "\r\n" } else { "\n" };
            let mut updated = xml.to_owned();
            updated.insert_str(
                position,
                &format!(
                    "  <PropertyGroup>{ending}    {element}{ending}  </PropertyGroup>{ending}"
                ),
            );
            Ok(Some(updated.into_bytes()))
        }
        _ => Err(invalid()),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RecoveryRequest {
    pub(super) run_id: String,
    confirmation: Option<Confirmation>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Confirmation {
    resource_id: String,
    dispatch_id: String,
    evidence_tag: String,
    decision: Decision,
}

#[derive(Deserialize, Serialize, Eq, PartialEq)]
#[serde(rename_all = "camelCase")]
enum Decision {
    RecheckStopped,
    KeepFields,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResourceRecoveryDetail {
    resource_id: String,
    dispatch_id: String,
    evidence_tag: String,
    component: String,
    phase: String,
    pending_action: Option<String>,
    current_fields: Option<Fields>,
    expected_fields: Option<Fields>,
    original_fields: Option<Fields>,
    debug_targets: Vec<(u32, String)>,
    actions: Vec<Decision>,
}

#[derive(Default, Serialize)]
struct RecoveryActivity {
    candidate_vs: Vec<(u32, i64)>,
    builders: Vec<(u32, i64)>,
    helpers: Vec<(u32, i64)>,
    occupied_ports: Vec<(u16, u32, String)>,
    vs_alive: bool,
    host_alive: bool,
    verified: bool,
}

impl RecoveryActivity {
    fn opened_vs_gone(&self) -> bool {
        self.verified
            && !self.vs_alive
            && !self.host_alive
            && self.occupied_ports.is_empty()
            && self.builders.is_empty()
            && self.helpers.is_empty()
    }

    fn can_recheck(&self, operation: Option<&str>, state: Option<&VsState>) -> bool {
        if !self.verified
            || self.host_alive
            || !self.helpers.is_empty()
            || !self.builders.is_empty()
        {
            return false;
        }
        match operation {
            Some("createVs") => !self.vs_alive && self.candidate_vs.is_empty(),
            Some("build") => !self.vs_alive || state.is_some_and(VsState::idle),
            Some("startDebug" | "stopDebug") => {
                self.occupied_ports.is_empty()
                    && (!self.vs_alive || state.is_some_and(VsState::idle))
            }
            _ => false,
        }
    }
}

fn sorted_identities(processes: &[Process]) -> Result<Vec<(u32, i64)>> {
    let mut ids = processes
        .iter()
        .map(Process::identity)
        .collect::<Result<Vec<_>>>()?;
    ids.sort_unstable();
    ids.dedup();
    Ok(ids)
}

fn recovery_activity(
    app: &AppHandle,
    db: &Connection,
    resource: &Resource,
    operation: Option<&Dispatch>,
) -> Result<RecoveryActivity> {
    let pending = operation.map(|op| op.op.as_str());
    let vs_alive = resource
        .vs
        .map(|vs| process_alive(app, vs))
        .transpose()?
        .unwrap_or(false);
    let mut host_identity = resource.host;
    if host_identity.is_none() && pending == Some("startDebug") {
        if let Some(probe) = StartupProbe::for_resource(app, resource)?.read_receipt()? {
            if operation.is_some_and(|op| op.id == probe.dispatch) {
                host_identity = Some(probe.identity);
            }
        }
    }
    let host_alive = host_identity
        .map(|host| process_alive(app, host))
        .transpose()?
        .unwrap_or(false);
    let processes = activity(app, resource)?;
    let mut candidate_vs = sorted_identities(&processes.visual_studios)?;
    if let Some(create) = operation.filter(|step| step.op == "createVs") {
        let before: Vec<Process> =
            serde_json::from_value(create.target.get("existing").cloned().ok_or_else(unknown)?)
                .map_err(|_| unknown())?;
        let known = sorted_identities(&before)?;
        candidate_vs.retain(|id| !known.contains(id));
    } else {
        candidate_vs.clear();
    }
    let mut occupied_ports = Vec::new();
    if host_identity.is_none()
        && (matches!(pending, Some("startDebug" | "stopDebug" | "openSolution"))
            || (resource.vs_owner == "created"
                && resource.fields.is_none()
                && resource.host.is_none()))
    {
        let mut query = db.prepare(
            "SELECT local_port FROM t_test_env_resource
            WHERE run_id=?1 AND component=?2 AND local_port IS NOT NULL",
        )?;
        let ports = query
            .query_map(params![resource.run, resource.component], |row| row.get(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        occupied_ports = preflight::listeners(app, &ports)?
            .into_iter()
            .map(|listener| (listener.port, listener.pid, listener.created))
            .collect();
        occupied_ports.sort_unstable();
        occupied_ports.dedup();
    }
    Ok(RecoveryActivity {
        candidate_vs,
        builders: sorted_identities(&processes.builders)?,
        helpers: sorted_identities(&processes.helpers)?,
        occupied_ports,
        vs_alive,
        host_alive,
        verified: true,
    })
}

fn pending_ids(db: &Connection, id: &str) -> Result<Vec<String>> {
    let mut stmt = db.prepare(
        "SELECT id FROM t_test_env_resource
        WHERE run_id=?1 AND component IN ('WebClient','WebApiHost','WebClientBackend') AND resource_key='host' AND phase NOT IN ('Released','Detached')
        ORDER BY CASE component WHEN 'WebClient' THEN 0 WHEN 'WebApiHost' THEN 1 ELSE 2 END",
    )?;
    let ids = stmt
        .query_map([id], |r| r.get(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(ids)
}

pub(super) fn recovery_details(
    app: &AppHandle,
    db: &Connection,
    id: &str,
) -> Result<Vec<ResourceRecoveryDetail>> {
    let id = super::config_profile::identifier(id)?;
    let mut details = Vec::new();
    for resource_id in pending_ids(db, &id)? {
        let resource = load_resource(db, &resource_id)?;
        if !resource.external {
            let state = resource
                .vs
                .and_then(|_| vs_call(app, &resource, "inspectDebug", json!({}), QUERY).ok())
                .and_then(|reply| reply.state);
            let pending = resource.dispatch()?;
            let facts = recovery_activity(app, db, &resource, pending.as_ref()).unwrap_or_default();
            details.push(recovery_evidence(&resource, state.as_ref(), &facts)?);
        }
    }
    let mut query=db.prepare("SELECT id FROM t_test_env_resource WHERE run_id=?1 AND phase NOT IN ('Released','Detached') AND (resource_key='browser' OR (component='PDA' AND resource_key='host'))")?;
    for rid in query.query_map([&id], |row| row.get::<_, String>(0))? {
        let resource = load_resource(db, &rid?)?;
        details.push(client_evidence(&resource)?)
    }
    Ok(details)
}

fn client_evidence(resource: &Resource) -> Result<ResourceRecoveryDetail> {
    let gone = match resource.component.as_str() {
        "PDA" => pda::gone(&resource.intent, resource.host),
        "PdaBrowser" | "WebBrowser" => browser::gone(&resource.intent),
        _ => return Err(stale_evidence()),
    }
    .ok();
    let dispatch = resource.intent["dispatchId"]
        .as_str()
        .unwrap_or(&resource.id);
    let tag = json!([
        resource.run,
        resource.id,
        resource.component,
        dispatch,
        resource.phase,
        resource.intent,
        resource.host,
        gone
    ]);
    Ok(ResourceRecoveryDetail {
        resource_id: resource.id.clone(),
        dispatch_id: dispatch.into(),
        evidence_tag: mutation::hash(&serde_json::to_vec(&tag).map_err(|_| unknown())?),
        component: resource.component.clone(),
        phase: resource.phase.clone(),
        pending_action: Some("recheckStopped".into()),
        current_fields: None,
        expected_fields: None,
        original_fields: None,
        debug_targets: vec![],
        actions: if gone == Some(true) {
            vec![Decision::RecheckStopped]
        } else {
            vec![]
        },
    })
}

// Confirmations can only recheck the recorded identity. Cleanup still proves absence again.
pub(super) fn client_confirmation(
    db: &Connection,
    id: &str,
    request: Option<&RecoveryRequest>,
) -> Result<bool> {
    let Some(c) = request.and_then(|r| r.confirmation.as_ref()) else {
        return Ok(false);
    };
    let resource = load_resource(db, &c.resource_id).map_err(|_| stale_evidence())?;
    if resource.run != id || matches!(resource.phase.as_str(), "Released" | "Detached") {
        return Err(stale_evidence());
    }
    if !matches!(
        resource.component.as_str(),
        "PDA" | "PdaBrowser" | "WebBrowser"
    ) {
        return Ok(false);
    }
    let evidence = client_evidence(&resource)?;
    if c.dispatch_id != evidence.dispatch_id
        || c.evidence_tag != evidence.evidence_tag
        || !evidence.actions.contains(&c.decision)
    {
        return Err(stale_evidence());
    }
    if resource.phase=="Opening" && db.execute("UPDATE t_test_env_resource SET phase='ReviewedAbsent',updated_utc=?2 WHERE id=?1 AND phase='Opening'",params![resource.id,run::now()])?!=1{
        return Err(stale_evidence())
    }
    Ok(true)
}

fn recovery_evidence(
    resource: &Resource,
    state: Option<&VsState>,
    facts: &RecoveryActivity,
) -> Result<ResourceRecoveryDetail> {
    let pending = resource.dispatch()?;
    let dispatch_id = pending
        .as_ref()
        .map_or_else(|| resource.id.clone(), |dispatch| dispatch.id.clone());
    let pending_action = pending.as_ref().map(|dispatch| dispatch.op.clone());
    let debug_targets = state
        .iter()
        .flat_map(|state| &state.targets)
        .map(|target| (target.pid, target.created.clone()))
        .collect::<Vec<_>>();
    let current_fields = state.map(|state| state.fields.clone());
    let expected_fields = resource
        .fields
        .as_ref()
        .map(|fields| fields.written.clone());
    let original_fields = resource
        .fields
        .as_ref()
        .map(|fields| fields.original.clone());
    let mut actions = Vec::new();
    let state = state.filter(|state| matching_solution(resource, state));
    if facts.can_recheck(pending_action.as_deref(), state) {
        actions.push(Decision::RecheckStopped);
    }
    if facts.verified
        && !facts.host_alive
        && facts.helpers.is_empty()
        && facts.builders.is_empty()
        && state.is_some_and(VsState::idle)
        && matches!(
            pending_action.as_deref(),
            None | Some("setBuildContext" | "restoreFields")
        )
        && current_fields != expected_fields
        && current_fields != original_fields
        && expected_fields.is_some()
    {
        actions.push(Decision::KeepFields);
    }
    let tag = json!({
        "id": resource.id,"phase":resource.phase,"dispatch":pending,
        "vs":resource.vs,"host":resource.host,"targets":debug_targets,"fields":current_fields,
        "mode":state.map(|state|state.debug_mode),"dirty":state.map(|state|&state.dirty_documents),
        "targetCount":state.map(|state|state.debug_target_count),
        "build":state.map(|state|state.build_state),"activity":facts,"actions":actions,
    });
    let evidence_tag = mutation::hash(&serde_json::to_vec(&tag).map_err(|_| unknown())?);
    Ok(ResourceRecoveryDetail {
        resource_id: resource.id.clone(),
        dispatch_id,
        evidence_tag,
        component: resource.component.clone(),
        phase: resource.phase.clone(),
        pending_action,
        current_fields,
        expected_fields,
        original_fields,
        debug_targets,
        actions,
    })
}

pub(super) fn stop_resources(
    app: &AppHandle,
    db: &mut Connection,
    id: &str,
    request: Option<&RecoveryRequest>,
) -> Result<()> {
    let confirmation = request.and_then(|request| request.confirmation.as_ref());
    if let Some(confirmation) = confirmation {
        let resource = load_resource(db, &confirmation.resource_id)?;
        if !matches!(
            resource.component.as_str(),
            "WebClient" | "WebApiHost" | "WebClientBackend"
        ) || resource.run != id
            || matches!(resource.phase.as_str(), "Released" | "Detached")
        {
            return Err(stale_evidence());
        }
        let state = if resource.vs.is_some() {
            vs_call(app, &resource, "inspectDebug", json!({}), QUERY)?.state
        } else {
            None
        };
        let dispatch = resource.dispatch()?;
        let facts = recovery_activity(app, db, &resource, dispatch.as_ref())?;
        let evidence = recovery_evidence(&resource, state.as_ref(), &facts)?;
        if evidence.evidence_tag != confirmation.evidence_tag
            || evidence.dispatch_id != confirmation.dispatch_id
            || !evidence.actions.contains(&confirmation.decision)
            || resource
                .host
                .is_some_and(|identity| !matches!(process_alive(app, identity), Ok(false)))
        {
            return Err(stale_evidence());
        }
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        match confirmation.decision {
            Decision::RecheckStopped => {
                complete_dispatch(&tx, &resource.id, &dispatch.ok_or_else(stale_evidence)?.id)?;
            }
            Decision::KeepFields => {
                if let Some(dispatch) = dispatch {
                    if !matches!(dispatch.op.as_str(), "setBuildContext" | "restoreFields") {
                        return Err(stale_evidence());
                    }
                    complete_dispatch(&tx, &resource.id, &dispatch.id)?;
                }
                tx.execute("UPDATE t_test_env_resource SET vs_fields_json='{}',vs_owner='retained',updated_utc=?2 WHERE id=?1",
                    params![resource.id,run::now()])?;
            }
        }
        run::append(
            &tx,
            id,
            "Recovery",
            "ResourceReviewed",
            "已重新核对人工处理的宿主或 Visual Studio 字段",
        )?;
        tx.commit()?;
    }
    if !run::pending_resources(db, id)? {
        return Ok(());
    }
    let mut unresolved = None;
    for resource_id in pending_ids(db, id)? {
        let resource = load_resource(db, &resource_id)?;
        if let Err(error) = stop_resource(app, db, &resource) {
            db.execute(
                "UPDATE t_test_env_resource SET phase='OwnershipUnknown',updated_utc=?2
                        WHERE id=?1 AND phase NOT IN ('Released','Detached')",
                params![resource.id, run::now()],
            )?;
            let mut check = check_error(&error);
            check.source = "Recovery".into();
            check.component = match resource.component.as_str() {
                "WebClient" => Some(Component::WebClient),
                "WebApiHost" => Some(Component::WebApiHost),
                _ => None,
            };
            if let Some((pid, _)) = resource.vs {
                check.message = format!("VS PID {pid} · {}", check.message);
            }
            run::record_check(db, id, check)?;
            unresolved.get_or_insert(error);
        }
    }
    unresolved.map_or(Ok(()), Err)
}

fn stale_evidence() -> TestEnvError {
    TestEnvError::new(
        "RecoveryEvidenceChanged",
        "宿主或 Visual Studio 的核对证据已变化，请刷新",
    )
}

fn process_alive(app: &AppHandle, process: (u32, i64)) -> Result<bool> {
    let reply: ProcessReply =
        helper::call(app, "inspectProcess", &json!({"pid":process.0}), QUERY)?;
    Ok(reply.process.as_ref().map(Process::identity).transpose()? == Some(process))
}

fn matching_solution(resource: &Resource, state: &VsState) -> bool {
    resource
        .solution
        .as_ref()
        .is_some_and(|s| path_matches(s, &state.solution_path))
        && resource
            .project
            .as_ref()
            .zip(state.project_path.as_ref())
            .is_some_and(|(p, s)| path_matches(p, s))
}

fn needs_field_restore(state: &VsState, fields: &SavedFields) -> Result<bool> {
    if !state.idle() {
        return Err(unknown());
    }
    if state.fields == fields.original {
        return Ok(false);
    }
    if state.fields == fields.written {
        return Ok(true);
    }
    Err(unknown())
}

fn stop_resource(app: &AppHandle, db: &mut Connection, resource: &Resource) -> Result<()> {
    if resource.external {
        return release(db, resource, "Detached");
    }
    let shared = resource.vs_owner == "shared";
    let external_peer = resource.external_peer()?;
    let keep_debugging = shared || external_peer.is_some();
    if db.query_row(
        "SELECT EXISTS(SELECT 1 FROM t_test_env_resource
         WHERE run_id=?1 AND vs_owner='shared' AND json_extract(intent_json,'$.sharedVsResource')=?2
           AND phase NOT IN ('Released','Detached'))",
        params![resource.run, resource.id],
        |row| row.get::<_, bool>(0),
    )? {
        return Err(unknown());
    }
    let pending = resource.dispatch()?;
    let live = resource
        .host
        .map(|host| process_alive(app, host))
        .transpose()?
        .unwrap_or(false);
    let Some(vs) = resource.vs else {
        if pending.is_some() || live {
            return Err(unknown());
        }
        return release(db, resource, "Released");
    };
    if !process_alive(app, vs)? {
        let settled = match pending.as_ref().map(|step| step.op.as_str()) {
            Some("closeOwnedVs")
                if pending
                    .as_ref()
                    .is_some_and(|d| d.target["emptyOnly"] == true) =>
            {
                recovery_activity(app, db, resource, pending.as_ref())?.opened_vs_gone()
            }
            None | Some("stopDebug" | "closeOwnedVs") => true,
            Some("build") => recovery_activity(app, db, resource, pending.as_ref())?
                .can_recheck(Some("build"), None),
            Some("openSolution")
                if resource.vs_owner == "created"
                    && resource.host.is_none()
                    && resource.fields.is_none() =>
            {
                recovery_activity(app, db, resource, pending.as_ref())?.opened_vs_gone()
            }
            _ => false,
        };
        if live || !settled {
            return Err(unknown());
        }
        return release(db, resource, "Released");
    }
    let mut state = vs_call(app, resource, "inspectDebug", json!({}), QUERY)?
        .state
        .ok_or_else(unknown)?;
    if !matching_solution(resource, &state) {
        if resource.vs_owner == "created" && state.solution_path.as_os_str().is_empty() {
            let mut facts = recovery_activity(app, db, resource, pending.as_ref())?;
            // Allow an outgoing helper to disappear before treating the check as unresolved.
            for _ in 0..2 {
                if facts.helpers.is_empty() && facts.builders.is_empty() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(500));
                facts = recovery_activity(app, db, resource, pending.as_ref())?;
            }
            if !safe_empty_vs(resource, &state, pending.as_ref(), &facts) {
                return Err(TestEnvError::new(
                    "OwnershipUnknown",
                    "VS 仍有文档、调试目标或未完成操作，请检查本轮 VS 后重新核对",
                ));
            }
            // Re-read the exact PID + creation time and DTE state after the helper/build scan.
            std::thread::sleep(Duration::from_millis(500));
            let fresh = vs_call(app, resource, "inspectDebug", json!({}), QUERY)?
                .state
                .ok_or_else(unknown)?;
            let facts = recovery_activity(app, db, resource, pending.as_ref())?;
            if !safe_empty_vs(resource, &fresh, pending.as_ref(), &facts) {
                return Err(unknown());
            }
            if let Some(dispatch) = pending.as_ref() {
                complete_dispatch(db, &resource.id, &dispatch.id)?;
            }
            run::append(
                db,
                &resource.run,
                "Recovery",
                "EmptyVsVerified",
                "已确认本轮创建的 VS 仍为空白，正在正常关闭",
            )?;
            close_owned_vs(app, db, resource, vs, true)?;
            if !recovery_activity(app, db, resource, None)?.opened_vs_gone() {
                return Err(unknown());
            }
            return release(db, resource, "Released");
        }
        return Err(unknown());
    }
    if let Some(pending) = pending {
        let settled = match pending.op.as_str() {
            "stopDebug" => {
                !live
                    && (state.idle()
                        || keep_debugging
                            && resource.host.is_some_and(|host| !state.has_target(host)))
            }
            "setBuildContext" => {
                state.idle()
                    && resource
                        .fields
                        .as_ref()
                        .is_some_and(|fields| state.fields == fields.written)
            }
            "restoreFields" => {
                state.idle()
                    && resource
                        .fields
                        .as_ref()
                        .is_some_and(|fields| state.fields == fields.original)
            }
            "openSolution" => state.idle(),
            "build" => {
                state.build_state == 3
                    && recovery_activity(app, db, resource, Some(&pending))?
                        .can_recheck(Some("build"), Some(&state))
            }
            _ => false,
        };
        if !settled {
            return Err(unknown());
        }
        complete_dispatch(db, &resource.id, &pending.id)?;
    }
    if live {
        let host = resource.host.ok_or_else(unknown)?;
        if !state.has_target(host)
            || (!keep_debugging && (state.debug_target_count != 1 || state.targets.len() != 1))
        {
            return Err(unknown());
        }
        let peer = if let Some(peer) = external_peer {
            Some(peer)
        } else if shared {
            let primary = load_resource(
                db,
                resource.intent["sharedVsResource"]
                    .as_str()
                    .ok_or_else(unknown)?,
            )?;
            if primary.run != resource.run || primary.vs != resource.vs {
                return Err(unknown());
            }
            primary.host
        } else {
            None
        };
        let details = json!({
            "hostPid":host.0, "hostCreated":host.1.to_string(),
            "allowedPeer":peer.map(|(pid, created)| json!({"pid":pid,"created":created.to_string()})),
            "preservePeer":external_peer.is_some(),
        });
        let dispatch = begin_dispatch(db, resource, "stopDebug", details.clone(), false)?;
        let mut details = details;
        details["dispatchId"] = dispatch.clone().into();
        let stopped = vs_call(app, resource, "stopDebug", details, QUERY);
        let deadline = Instant::now() + QUERY;
        loop {
            if !process_alive(app, host)? {
                if let Some(current) = vs_call(app, resource, "inspectDebug", json!({}), QUERY)
                    .ok()
                    .and_then(|reply| reply.state)
                    .filter(|current| current.idle() || keep_debugging && !current.has_target(host))
                {
                    state = current;
                    break;
                }
            }
            if Instant::now() >= deadline {
                return Err(stopped.err().unwrap_or_else(unknown));
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        complete_dispatch(db, &resource.id, &dispatch)?;
    }
    if keep_debugging {
        return release(db, resource, "Released");
    }
    if !state.idle() {
        return Err(unknown());
    }
    if let Some(fields) = &resource.fields {
        if needs_field_restore(&state, fields)? {
            for attempt in 0..2 {
                let details = json!({"fields":fields.written,"original":fields.original});
                let dispatch =
                    begin_dispatch(db, resource, "restoreFields", details.clone(), false)?;
                let mut request = details;
                request["dispatchId"] = dispatch.clone().into();
                let (observed, failed) =
                    match vs_call(app, resource, "restoreFields", request, QUERY) {
                        Ok(reply) => (reply.state.ok_or_else(unknown)?, false),
                        Err(e) if e.code == "HelperExecutionFailed" => {
                            // Only an exited helper qualifies. Never replay an ambiguous timeout.
                            std::thread::sleep(Duration::from_millis(500));
                            let fresh = vs_call(app, resource, "inspectDebug", json!({}), QUERY)?
                                .state
                                .ok_or_else(unknown)?;
                            (fresh, true)
                        }
                        Err(e) => return Err(e),
                    };
                if !matching_solution(resource, &observed) {
                    return Err(unknown());
                }
                let retry = needs_field_restore(&observed, fields)?;
                if retry && (!failed || attempt != 0) {
                    return Err(unknown());
                }
                complete_dispatch(db, &resource.id, &dispatch)?;
                if !retry {
                    break;
                }
            }
        }
    }
    if resource.vs_owner == "created" {
        close_owned_vs(app, db, resource, vs, false)?;
    }
    release(db, resource, "Released")
}

fn safe_empty_vs(
    resource: &Resource,
    state: &VsState,
    pending: Option<&Dispatch>,
    facts: &RecoveryActivity,
) -> bool {
    resource.vs_owner == "created"
        && !resource.external
        && resource.host.is_none()
        && resource.fields.is_none()
        && resource.vs == preflight::filetime(&state.vs_created).map(|time| (state.vs_pid, time))
        && resource.vs.is_some()
        && pending.is_none_or(|d| d.op == "openSolution")
        && state.empty_window
        && state.solution_path.as_os_str().is_empty()
        && state.project_path.is_none()
        && state.idle()
        && state.fields.startup_projects.is_empty()
        && facts.verified
        && facts.vs_alive
        && !facts.host_alive
        && facts.helpers.is_empty()
        && facts.builders.is_empty()
        && facts.occupied_ports.is_empty()
}

fn close_owned_vs(
    app: &AppHandle,
    db: &mut Connection,
    resource: &Resource,
    vs: (u32, i64),
    empty_only: bool,
) -> Result<()> {
    let dispatch = begin_dispatch(
        db,
        resource,
        "closeOwnedVs",
        json!({"emptyOnly":empty_only}),
        false,
    )?;
    let closed = vs_call(
        app,
        resource,
        "closeOwnedVs",
        json!({"dispatchId":dispatch,"emptyOnly":empty_only}),
        QUERY,
    );
    let deadline = Instant::now() + VS_CLOSE;
    while process_alive(app, vs)? {
        if Instant::now() >= deadline {
            return Err(closed.err().unwrap_or_else(unknown));
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    complete_dispatch(db, &resource.id, &dispatch)?;
    Ok(())
}

fn release(db: &mut Connection, resource: &Resource, end: &str) -> Result<()> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute(
        "UPDATE t_test_env_resource SET phase=?3,updated_utc=?4,
            intent_json=json_remove(intent_json,'$.dispatch')
        WHERE run_id=?1 AND component=?2 AND resource_key!='browser' AND phase NOT IN ('Released','Detached')",
        params![resource.run, resource.component, end, run::now()],
    )?;
    run::append(&tx, &resource.run, "Cleanup", end, "已核对本轮宿主资源")?;
    tx.commit()?;
    Ok(())
}

pub(super) fn retire_probes(app: &AppHandle, db: &Connection, id: &str) -> Result<()> {
    let mut query = db.prepare(
        "SELECT id FROM t_test_env_resource
        WHERE run_id=?1 AND component IN ('WebClient','WebApiHost') AND resource_key='host' AND phase='Released'
        AND EXISTS (SELECT 1 FROM t_test_env_run WHERE id=?1 AND cleanup='Complete')",
    )?;
    let ids = query
        .query_map([id], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for resource in ids {
        let resource = load_resource(db, &resource)?;
        let probe = StartupProbe::for_resource(app, &resource)?;
        if probe.directory.is_dir() {
            let keep = match resource.intent["startupProbeMode"].as_str() {
                Some("runtimeConfig") => resource
                    .intent
                    .get("startupRuntimeConfig")
                    .and_then(Value::as_str)
                    .map(Path::new)
                    .is_none_or(|path| {
                        probe.may_be_referenced(path)
                            || probe.may_be_referenced(&path.with_extension("dev.json"))
                    }),
                Some("launchProfile") => {
                    resource.intent["startupLaunchSettings"]
                        .as_str()
                        .map(Path::new)
                        .is_none_or(|path| probe.launch_profile_references(path))
                        || resource
                            .vs
                            .map(|vs| process_alive(app, vs))
                            .transpose()?
                            .unwrap_or(false)
                }
                _ => resource
                    .vs
                    .map(|vs| process_alive(app, vs))
                    .transpose()?
                    .unwrap_or(false),
            };
            probe.retire(keep)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retry_login_never_holds_unsafe_failures() {
        for code in [
            "IdentityMismatch",
            "IdentityUnverified",
            "OrganizationMismatch",
            "DatabaseIdentityUnverified",
            "LicenseChanged",
            "ProductionApi",
            "HostRedirectRejected",
            "HostExited",
            "Cancelled",
            "OwnershipUnknown",
        ] {
            assert!(!retryable(code));
        }
        for code in [
            "HostProbeFailed",
            "LoginTransportFailed",
            "AuthenticationFailed",
            "BusinessProbeFailed",
        ] {
            assert!(retryable(code));
        }
    }

    #[tokio::test]
    async fn retry_login_same_origin_redirect_and_http_errors() {
        use axum::{http::StatusCode, response::Redirect, routing::get, Router};
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let routes = Router::new()
            .route("/", get(|| async { Redirect::temporary("/Account/Login") }))
            .route(
                "/Account/Login",
                get(|| async { r#"<input type="password">"# }),
            )
            .route(
                "/bad",
                get(|| async { Redirect::temporary("http://127.0.0.1:1/other") }),
            )
            .route("/loop", get(|| async { Redirect::temporary("/loop") }))
            .route(
                "/slow",
                get(|| async {
                    tokio::time::sleep(Duration::from_secs(2)).await;
                    "slow"
                }),
            )
            .route("/fail", get(|| async { StatusCode::SERVICE_UNAVAILABLE }));
        let server = tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });
        let client = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(1))
            .redirect(probe_redirects(true))
            .build()
            .unwrap();
        let page = preflight::http_get(&client, &base, 200, true)
            .await
            .unwrap();
        assert!(String::from_utf8_lossy(&page).contains(r#"type="password""#));
        for path in ["/bad", "/loop"] {
            let e = preflight::http_get(&client, &format!("{base}{path}"), 200, true)
                .await
                .unwrap_err();
            assert_eq!(e.code, "HostRedirectRejected");
        }
        let e = preflight::http_get(&client, &format!("{base}/fail"), 200, true)
            .await
            .unwrap_err();
        assert!(e.message.contains("503"));
        let e = preflight::http_get(&client, &format!("{base}/slow"), 200, true)
            .await
            .unwrap_err();
        assert!(e.message.contains("超时"));
        server.abort();
    }

    #[test]
    fn phase3_vs_borrowed_runtime_config_preserves_other_settings_and_rejects_foreign_hooks() {
        let directory = PathBuf::from(r"C:\SMOM stage3");
        let probe = StartupProbe {
            assembly: directory.join("StartupProbe.dll"),
            spec: directory.join("start.txt"),
            receipt: directory.join("receipt.txt"),
            directory,
        };
        let original = checked_runtime_config(
            br#"{"runtimeOptions":{"tfm":"net9.0","configProperties":{"System.GC.Server":true}}}"#,
        )
        .unwrap();
        let actual =
            guarded_runtime_config(original, &probe, Path::new(r"C:\WebClient.dll")).unwrap();
        let parsed: Value = serde_json::from_slice(&actual).unwrap();
        assert_eq!(parsed["runtimeOptions"]["tfm"], "net9.0");
        assert_eq!(
            parsed["runtimeOptions"]["configProperties"]["System.GC.Server"],
            true
        );
        assert_eq!(
            parsed["runtimeOptions"]["configProperties"][STARTUP_HOOKS],
            probe.assembly.to_str().unwrap()
        );
        assert!(checked_runtime_config(
            br#"{"runtimeOptions":{"configProperties":{"STARTUP_HOOKS":"other.dll"}}}"#
        )
        .is_err());
        assert!(checked_runtime_config(br#"{"runtimeOptions":{"configProperties":{"System.StartupHookProvider.IsSupported":"false"}}}"#).is_err());
    }

    #[test]
    fn phase3_vs_filetime_remains_exact_in_json() {
        let result: Process = serde_json::from_value(json!({
            "pid": 200, "created":"134414529470907592", "path": null
        }))
        .unwrap();
        let newer: Process = serde_json::from_value(json!({
            "pid": 200, "created":"134414529470907593", "path": null
        }))
        .unwrap();
        assert_ne!(result.identity().unwrap(), newer.identity().unwrap());
        let response = serde_json::to_value(&newer).unwrap();
        assert_eq!(response["created"], "134414529470907593");
        assert!(serde_json::from_value::<Process>(
            json!({"pid":200,"created":134414529470907593_u64,"path":null})
        )
        .is_err());
    }

    #[test]
    fn phase3_vs_preserved_runtime_config_keeps_its_retired_probe() {
        let directory = std::env::temp_dir().join(format!("smom-retired-probe-{}", Uuid::new_v4()));
        fs::create_dir(&directory).unwrap();
        let probe = StartupProbe {
            assembly: directory.join("StartupProbe.dll"),
            spec: directory.join("start.txt"),
            receipt: directory.join("receipt.txt"),
            directory: directory.clone(),
        };
        fs::write(&probe.assembly, b"fixture probe").unwrap();
        fs::write(&probe.spec, b"this run").unwrap();
        let runtime = directory.join("WebClient.runtimeconfig.json");
        let settings = checked_runtime_config(br#"{"runtimeOptions":{}}"#).unwrap();
        let guarded =
            guarded_runtime_config(settings, &probe, Path::new(r"C:\WebClient.dll")).unwrap();
        fs::write(&runtime, guarded).unwrap();
        assert!(probe.may_be_referenced(&runtime));
        probe.retire(true).unwrap();
        assert!(probe.assembly.is_file());
        assert!(directory.join("retired").is_file());
        assert!(!probe.spec.exists());
        fs::remove_file(runtime).unwrap();
        probe.retire(false).unwrap();
        assert!(!directory.exists());
    }

    #[test]
    fn phase3_vs_launch_profile_change_preserves_user_xml_and_line_endings() {
        let old = b"\xef\xbb\xbf<Project>\r\n  <PropertyGroup>\r\n    <ActiveDebugProfile>Old</ActiveDebugProfile>\r\n    <OtherSetting>Leave</OtherSetting>\r\n  </PropertyGroup>\r\n</Project>";
        let updated = profile_xml(Some(old), "New").unwrap().unwrap();
        assert_eq!(
            String::from_utf8(updated).unwrap(),
            std::str::from_utf8(old).unwrap().replace(">Old<", ">New<")
        );
        assert!(profile_xml(Some(old), "Old").unwrap().is_none());
    }

    #[test]
    fn phase3_driver_observation_requires_the_full_window() {
        let samples = [0, 5, 15, 30].map(Duration::from_secs);
        assert!(observation_complete(&samples));
        assert!(!observation_complete(&samples[..3]));
        assert!(!observation_complete(
            &[30, 31, 32, 33].map(Duration::from_secs)
        ));
        assert!(!observation_complete(
            &[30, 35, 45, 50].map(Duration::from_secs)
        ));
    }

    #[test]
    fn phase3_driver_recovery_token_changes_when_observed_fields_change() {
        let resource = Resource {
            id: "fixture-id".into(),
            run: "fixture".into(),
            phase: "OwnershipUnknown".into(),
            component: "WebApiHost".into(),
            solution: None,
            project: None,
            vs: Some((7, 1000)),
            host: None,
            vs_owner: "borrowed".into(),
            external: false,
            intent: json!({"dispatch":{"id":"same","op":"restoreFields","target":{}}}),
            fields: None,
        };
        let mut state: VsState = serde_json::from_value(json!({
            "vsPid":7,"vsCreated":"1000","solutionPath":"C:\\stage3\\fixture.sln","projectPath":null,
            "uniqueName":null,"debugMode":1,"dirtyDocuments":[],"debugProfile":null,"buildState":1,"buildErrors":0,
            "projectConfiguration":null,"projectPlatform":null,"debugTargetCount":0,"targets":[],
            "configuration":"Debug","platform":"Any CPU","startupProjects":[],"suppressUi":false
        })).unwrap();
        let shown =
            recovery_evidence(&resource, Some(&state), &RecoveryActivity::default()).unwrap();
        state.fields.configuration = Some("Release".into());
        let current =
            recovery_evidence(&resource, Some(&state), &RecoveryActivity::default()).unwrap();
        assert_eq!(shown.dispatch_id, current.dispatch_id);
        assert_ne!(shown.evidence_tag, current.evidence_tag);
    }

    #[test]
    fn phase4_cleanup_restore_only_known_fields() {
        let mut state:VsState=serde_json::from_value(json!({
            "vsPid":7,"vsCreated":"1000","solutionPath":"test.sln","projectPath":null,
            "uniqueName":null,"debugMode":1,"dirtyDocuments":[],"debugProfile":null,"buildState":1,"buildErrors":0,
            "projectConfiguration":null,"projectPlatform":null,"debugTargetCount":0,"targets":[],
            "configuration":"Debug","platform":"Any CPU","startupProjects":["api"],"suppressUi":true
        })).unwrap();
        let original = state.fields.clone();
        state.fields.startup_projects = vec!["web".into()];
        let fields = SavedFields {
            original,
            written: state.fields.clone(),
        };
        assert!(needs_field_restore(&state, &fields).unwrap());
        state.dirty_documents.push("unsaved".into());
        assert!(needs_field_restore(&state, &fields).is_err());
        state.dirty_documents.clear();
        state.fields.configuration = Some("Release".into());
        assert!(needs_field_restore(&state, &fields).is_err());
        state.fields = fields.original.clone();
        assert!(!needs_field_restore(&state, &fields).unwrap());
        state.debug_mode = 3;
        assert!(needs_field_restore(&state, &fields).is_err());
    }

    #[test]
    fn phase3_driver_f5_requires_its_own_positive_acknowledgement() {
        let rejected = DebugDispatch {
            id: "first".into(),
            accepted: false,
            started: None,
        };
        assert_eq!(rejected.confirm("first").unwrap(), None);
        assert!(rejected.confirm("other").is_err());
        let incomplete = DebugDispatch {
            accepted: true,
            ..rejected
        };
        assert!(incomplete.confirm("first").is_err());
        let accepted = DebugDispatch {
            started: Some("134414529470907592".into()),
            ..incomplete
        };
        assert_eq!(accepted.confirm("first").unwrap(), Some(134414529470907592));

        let vs = (42, 134414529470907590);
        let mut reply = VsReply {
            state: None,
            process: None,
            instances: Vec::new(),
            dispatch: Some(accepted),
        };
        assert!(reply.confirm_debug_start(vs, "first").is_err());
        reply.process = Some(Process {
            pid: vs.0,
            created: vs.1.to_string(),
            path: Some(PathBuf::from(r"C:\Fixture\devenv.exe")),
            dll_path: None,
        });
        assert_eq!(
            reply.confirm_debug_start(vs, "first").unwrap(),
            Some(134414529470907592)
        );
        assert!(reply
            .confirm_debug_start((vs.0, vs.1 + 1), "first")
            .is_err());
        reply.process.as_mut().unwrap().path = Some(PathBuf::from(r"C:\Fixture\dotnet.exe"));
        assert!(reply.confirm_debug_start(vs, "first").is_err());
    }

    #[test]
    fn empty_vs_cleanup_requires_owned_quiet_instance_and_matching_creation() {
        let mut resource = Resource {
            id: "r".into(),
            run: "fixture".into(),
            phase: "Bound".into(),
            component: "WebClient".into(),
            solution: None,
            project: None,
            vs: Some((7, 1000)),
            host: None,
            vs_owner: "created".into(),
            external: false,
            intent: json!({}),
            fields: None,
        };
        let mut state:VsState=serde_json::from_value(json!({
            "vsPid":7,"vsCreated":"1000","solutionPath":"","projectPath":null,"emptyWindow":true,
            "uniqueName":null,"debugMode":1,"dirtyDocuments":[],"debugProfile":null,"buildState":1,"buildErrors":0,
            "projectConfiguration":null,"projectPlatform":null,"debugTargetCount":0,"targets":[],
            "configuration":null,"platform":null,"startupProjects":[],"suppressUi":false
        })).unwrap();
        let mut facts = RecoveryActivity {
            verified: true,
            vs_alive: true,
            ..Default::default()
        };
        let mut dispatch = Dispatch {
            id: "d".into(),
            op: "openSolution".into(),
            target: json!({}),
        };
        assert!(safe_empty_vs(&resource, &state, Some(&dispatch), &facts));
        assert!(safe_empty_vs(&resource, &state, None, &facts));
        dispatch.op = "build".into();
        assert!(!safe_empty_vs(&resource, &state, Some(&dispatch), &facts));
        state.empty_window = false;
        assert!(!safe_empty_vs(&resource, &state, None, &facts));
        state.empty_window = true;
        state.dirty_documents.push("unsaved".into());
        assert!(!safe_empty_vs(&resource, &state, None, &facts));
        state.dirty_documents.clear();
        state.solution_path = "other.sln".into();
        assert!(!safe_empty_vs(&resource, &state, None, &facts));
        state.solution_path = PathBuf::new();
        facts.helpers.push((8, 1));
        assert!(!safe_empty_vs(&resource, &state, None, &facts));
        facts.helpers.clear();
        facts.builders.push((9, 1));
        assert!(!safe_empty_vs(&resource, &state, None, &facts));
        facts.builders.clear();
        facts.occupied_ports.push((1106, 7, "1000".into()));
        assert!(!safe_empty_vs(&resource, &state, None, &facts));
        facts.occupied_ports.clear();
        resource.vs = Some((7, 1001));
        assert!(!safe_empty_vs(&resource, &state, None, &facts));
        resource.vs = Some((7, 1000));
        resource.vs_owner = "borrowed".into();
        assert!(!safe_empty_vs(&resource, &state, None, &facts));
    }

    #[test]
    fn phase6_open_solution_recovery_requires_verified_quiet_exit() {
        let mut facts = RecoveryActivity::default();
        assert!(!facts.opened_vs_gone());
        facts.verified = true;
        assert!(facts.opened_vs_gone());
        facts.vs_alive = true;
        assert!(!facts.opened_vs_gone());
        facts.vs_alive = false;
        facts.host_alive = true;
        assert!(!facts.opened_vs_gone());
        facts.host_alive = false;
        facts.helpers.push((7, 42));
        assert!(!facts.opened_vs_gone());
        facts.helpers.clear();
        facts.builders.push((8, 43));
        assert!(!facts.opened_vs_gone());
    }

    #[test]
    fn phase3_driver_created_or_building_vs_recovery_requires_quiet_fresh_activity() {
        let mut observed = RecoveryActivity {
            verified: true,
            ..Default::default()
        };
        assert!(observed.can_recheck(Some("createVs"), None));
        assert!(observed.can_recheck(Some("build"), None));
        observed.candidate_vs.push((177, 900));
        assert!(!observed.can_recheck(Some("createVs"), None));
        observed.builders.push((773, 902));
        assert!(!observed.can_recheck(Some("build"), None));
        observed.builders.clear();
        observed.helpers.push((700, 903));
        assert!(!observed.can_recheck(Some("build"), None));
    }

    #[test]
    fn phase3_driver_startup_receipt_has_exact_process_identity_and_explicit_result() {
        let receipt =
            StartupReceipt::parse("first\nrejected\n177\n134414529470907592\n\n\n\n\n").unwrap();
        assert!(!receipt.verified);
        assert_eq!(receipt.identity, (177, 134414529470907592));
        assert!(StartupReceipt::parse("first\nverified\n177\n134414529470907592\n").is_err());
    }
}
