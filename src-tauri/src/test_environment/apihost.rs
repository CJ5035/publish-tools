use super::{
    commands::background,
    config_profile::{self, Login},
    credentials,
    preflight::{self, ApiOwner, ApiSite},
    run::{self, ApiRun},
    TestEnvironmentManager,
};
use std::{
    collections::HashMap,
    net::IpAddr,
    sync::{Arc, Mutex, Weak},
    time::Duration,
};
use tauri::{AppHandle, Manager};
use tokio::sync::Mutex as AsyncMutex;
type Outcome<T> = Result<T, TestEnvError>;

use super::browser;
use super::TestEnvError;
use rmcp::schemars;
use serde_json::{json, Value};
#[derive(serde::Deserialize, rmcp::schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Call {
    profile_id: String,
    account_name: Option<String>,
    api_type: String,
    method: String,
    parameters: Vec<Argument>,
}
#[derive(serde::Deserialize, serde::Serialize, rmcp::schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct Argument {
    #[serde(rename = "Value")]
    value: Value,
}
impl Call {
    fn validate(&self) -> Result<(), TestEnvError> {
        if [&self.profile_id, &self.api_type, &self.method]
            .iter()
            .any(|s| s.trim().is_empty() || s.chars().any(char::is_control))
            || self
                .account_name
                .as_deref()
                .is_some_and(|s| s.trim().is_empty() || s.chars().any(char::is_control))
        {
            return Err(TestEnvError::new("InvalidInput", "不支持的业务方法或参数"));
        }
        Ok(())
    }
    fn business(&self, auth: Option<(&str, u64)>) -> Result<Value, TestEnvError> {
        self.validate()?;
        let context = match auth {
            None => json!({}),
            Some(_) if self.account_name.is_none() => {
                return Err(TestEnvError::new("InvalidAccount", "此接口需要登录账号"))
            }
            Some((ticket, org)) => json!({"Ticket":ticket,"InvOrgId":org}),
        };
        Ok(json!({"ApiType":self.api_type,"Method":self.method,
            "Parameters":self.parameters,"Context":context}))
    }
}
#[derive(Debug, PartialEq, Eq)]
enum Route {
    Reuse,
    Wait,
    Start,
    Conflict,
}
fn route(verified: bool, starting: bool, occupied: bool) -> Route {
    if verified {
        Route::Reuse
    } else if starting {
        Route::Wait
    } else if occupied {
        Route::Conflict
    } else {
        Route::Start
    }
}
fn needs_login(sample: &Value) -> Result<bool, TestEnvError> {
    let invalid = || TestEnvError::new("ApiMetadataUnavailable", "接口鉴权信息不可用");
    let ctx = sample["Context"].as_object().ok_or_else(invalid)?;
    if sample["Context"]["InvOrgId"] != 1 {
        return Err(invalid());
    }
    match ctx.get("Ticket") {
        Some(Value::String(s)) if s.is_empty() && ctx.len() == 2 => Ok(true),
        None if ctx.contains_key("InvOrgId") && ctx.len() == 1 => Ok(false),
        _ => Err(invalid()),
    }
}
struct Session {
    org: u64,
    ticket: String,
}
impl Session {
    fn start(body: &Value, user: &str, expected: &str) -> Result<Self, TestEnvError> {
        let (org, _) = browser::verify(body, user, expected)?;
        Ok(Self {
            org,
            ticket: browser::ticket(body)?.to_owned(),
        })
    }
    fn advance(&mut self, sent: &Value, reply: &Value) -> Result<(), TestEnvError> {
        self.ticket = browser::verified_successor(sent, reply, self.org, &self.ticket)?.to_owned();
        Ok(())
    }
}
fn login_body(user: &str, password: &str) -> Value {
    json!({"ApiType":"AuthenticationController","Method":"Login",
        "Parameters":[{"Value":user},{"Value":password}],"Context":{}})
}
fn unsafe_reply() -> TestEnvError {
    TestEnvError::new("InvalidApiResponse", "无法安全返回业务结果")
}
fn project(v: &Value, secrets: &[&str]) -> Result<Value, TestEnvError> {
    if v["Success"] == false {
        return Ok(json!({"status":200,"success":false,"message":"业务调用失败","result":null}));
    }
    let result = &v["Result"];
    if v["Success"] != true || v.get("Result").is_none() {
        return Err(unsafe_reply());
    }
    let raw = result.to_string();
    fn sensitive(v: &Value) -> bool {
        match v {
            Value::Object(map) => map.iter().any(|(k, value)| {
                let key = k.to_ascii_lowercase().replace(['_', '-'], "");
                matches!(
                    key.as_str(),
                    "password"
                        | "pwd"
                        | "ticket"
                        | "authorization"
                        | "cookie"
                        | "setcookie"
                        | "apikey"
                        | "token"
                        | "accesstoken"
                        | "refreshtoken"
                        | "credential"
                        | "credentialref"
                ) || sensitive(value)
            }),
            Value::Array(items) => items.iter().any(sensitive),
            _ => false,
        }
    }
    if sensitive(result)
        || secrets
            .iter()
            .copied()
            .chain(v["Context"]["Ticket"].as_str())
            .filter(|s| !s.is_empty())
            .any(|s| {
                let encoded = json!(s).to_string();
                raw.contains(&encoded[1..encoded.len() - 1])
            })
    {
        return Err(unsafe_reply());
    }
    Ok(json!({"status":200,"success":true,"message":null,"result":result}))
}

pub(super) fn host_conflict() -> TestEnvError {
    TestEnvError::new("HostConflict", "无法核实本机宿主归属或宿主已变化")
}
fn metadata() -> TestEnvError {
    TestEnvError::new("ApiMetadataUnavailable", "无法核实接口发布或鉴权信息")
}
fn denied() -> TestEnvError {
    TestEnvError::new("ApiNotPublished", "仅允许已发布的业务方法")
}

impl Call {
    fn authorize(&mut self, html: &str) -> Outcome<bool> {
        let html = html.trim_start_matches('\u{feff}').trim();
        if !html.starts_with("<!DOCTYPE html PUBLIC \"-//W3C//DTD XHTML 1.0 Transitional//EN\"")
            || !html.contains("SMOM API 开放平台")
            || !html.ends_with("</html>")
        {
            return Err(metadata());
        }
        if !html
            .trim_end_matches("</html>")
            .trim_end()
            .ends_with("</body>")
        {
            return Err(metadata());
        }
        let mut baseline = 0;
        let mut selected = None;
        let mut exact = false;
        let mut ambiguous = false;
        // Only the request example describes authentication. Responses also show a Ticket.

        for block in html.split("<div class=\"method\">").skip(1) {
            let (_, request) = block
                .split_once("<ul>ApiRequest</ul>")
                .ok_or_else(metadata)?;
            let (request, response) = request
                .split_once("<ul>ApiResponse</ul>")
                .ok_or_else(metadata)?;
            if !response.contains("</div>") || response.contains("<ul>ApiRequest</ul>") {
                return Err(metadata());
            }
            let data = request.replace("<br/>", "\n").replace("&nbsp;", " ");
            let mut stream = serde_json::Deserializer::from_str(&data).into_iter::<Value>();
            let sample = stream.next().and_then(Result::ok).ok_or_else(metadata)?;
            if data[stream.byte_offset()..]
                .split_whitespace()
                .collect::<String>()
                != "</div><divclass=\"p\">"
            {
                return Err(metadata());
            }
            let ty = sample["ApiType"].as_str().ok_or_else(metadata)?;
            let method = sample["Method"].as_str().ok_or_else(metadata)?;
            if ty == "MesReportController" && method == "GetEmpResourceInf" {
                if !needs_login(&sample)?
                    || sample["Parameters"].as_array().is_none_or(|p| p.len() != 1)
                {
                    return Err(metadata());
                }
                baseline += 1;
            }
            if !ty.eq_ignore_ascii_case(&self.api_type)
                || !method.eq_ignore_ascii_case(&self.method)
            {
                continue;
            }
            let current = ty == self.api_type && method == self.method;
            if exact && !current {
                continue;
            }
            ambiguous = selected.is_some() && current == exact;
            exact = current;
            selected = Some(sample);
        }
        if baseline != 1 || ambiguous {
            return Err(metadata());
        }
        let sample = selected.ok_or_else(denied)?;
        self.api_type = sample["ApiType"].as_str().ok_or_else(metadata)?.into();
        self.method = sample["Method"].as_str().ok_or_else(metadata)?.into();
        if self
            .api_type
            .to_ascii_lowercase()
            .contains("authentication")
            || ["login", "logout", "refreshticket", "renewticket"]
                .iter()
                .any(|m| self.method.eq_ignore_ascii_case(m))
        {
            return Err(denied());
        }
        if sample["Parameters"].as_array().ok_or_else(metadata)?.len() != self.parameters.len() {
            return Err(TestEnvError::new(
                "InvalidInput",
                "参数数量与接口目录不一致",
            ));
        }
        needs_login(&sample)
    }
}

async fn request(
    url: reqwest::Url,
    ip: IpAddr,
    body: Option<&Value>,
    timeout: Duration,
) -> Outcome<(u16, Vec<u8>)> {
    let failed = || TestEnvError::new("ApiTransport", "ApiHost 请求失败");
    if !ip.is_loopback() || !preflight::local(&url) {
        return Err(failed());
    }
    let mut builder = reqwest::Client::builder()
        .no_proxy()
        .http1_only()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(timeout)
        .connect_timeout(Duration::from_secs(3));
    if url.host_str() == Some("localhost") {
        builder = builder.resolve(
            "localhost",
            (ip, url.port_or_known_default().ok_or_else(failed)?).into(),
        );
    }
    let client = builder.build().map_err(|_| failed())?;
    let (req, limit) = match body {
        Some(body) => (
            client
                .post(url)
                .header("Content-Type", "application/json")
                .body(body.to_string()),
            1_048_576,
        ),
        None => (client.get(url), 16 * 1_048_576),
    };
    let mut response = req.send().await.map_err(|_| failed())?;
    let status = response.status().as_u16();
    let mut bytes = Vec::new();
    if status == 200 {
        while let Some(chunk) = response.chunk().await.map_err(|_| failed())? {
            if bytes.len() + chunk.len() > limit {
                return Err(unsafe_reply());
            }
            bytes.extend_from_slice(&chunk);
        }
    }
    Ok((status, bytes))
}

#[derive(Clone, Hash, PartialEq, Eq)]
struct Identity {
    profile: String,
    revision: i64,
    owner: ApiOwner,
    base: reqwest::Url,
}
#[derive(Hash, PartialEq, Eq)]
struct Key {
    target: Identity,
    user: String,
    org: String,
    credential: String,
}
type Slot = Arc<AsyncMutex<Option<Session>>>;
#[derive(Default)]
pub(super) struct State {
    starts: Mutex<HashMap<String, Weak<AsyncMutex<()>>>>,
    sessions: Mutex<HashMap<Key, Slot>>,
}
impl State {
    pub fn clear(&self, id: Option<&str>) {
        if let Ok(mut sessions) = self.sessions.lock() {
            sessions.retain(|key, _| id.is_some() && key.target.owner.run_id.as_deref() != id);
        }
    }
    fn slot(&self, target: &Identity, login: &Login) -> Outcome<Slot> {
        let mut sessions = self
            .sessions
            .lock()
            .map_err(|_| TestEnvError::unavailable())?;
        let key = Key {
            target: target.clone(),
            user: login.username.clone(),
            org: login.expected_org.clone(),
            credential: login.credential_ref.clone(),
        };
        sessions.retain(|k, _| {
            k.target.profile != target.profile
                || (k.target == *target && (k.user != key.user || k == &key))
        });
        Ok(sessions.entry(key).or_default().clone())
    }
    fn coordinator(&self, key: String) -> Outcome<Arc<AsyncMutex<()>>> {
        let mut starts = self
            .starts
            .lock()
            .map_err(|_| TestEnvError::unavailable())?;
        starts.retain(|_, v| v.strong_count() > 0);
        let slot = starts.entry(key).or_default();
        if let Some(lock) = slot.upgrade() {
            return Ok(lock);
        }
        let lock = Arc::new(AsyncMutex::new(()));
        *slot = Arc::downgrade(&lock);
        Ok(lock)
    }
}

struct Target {
    app: AppHandle,
    site: Arc<ApiSite>,
    identity: Identity,
    started: bool,
}
impl Target {
    async fn acquire(app: AppHandle, profile: String) -> Outcome<Self> {
        let handle = app.clone();
        let id = profile.clone();
        let (revision, key) = background(move || {
            let db = handle.state::<TestEnvironmentManager>().open(&handle)?;
            let (revision, location) = config_profile::api_location(&db, &id)?;
            Ok((revision, preflight::api_key(&location)?))
        })
        .await?;
        let lock = app.state::<TestEnvironmentManager>().api.coordinator(key)?;
        let _guard = lock.lock().await;
        let mut started = false;
        let mut waiting: Option<String> = None;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(120);
        enum Probe {
            Ready(Arc<ApiSite>, ApiOwner),
            Pending(String, bool),
        }
        loop {
            let handle = app.clone();
            let id = profile.clone();
            let previous = waiting.clone();
            let result = background(move || {
                let manager = handle.state::<TestEnvironmentManager>();
                let db = manager.open(&handle)?;
                let (rev, location) = config_profile::api_location(&db, &id)?;
                if rev != revision {
                    return Err(host_conflict());
                }
                let active = run::api_run(&db, &id, revision)?;
                if let ApiRun::Starting(run) = active {
                    if previous.is_some_and(|old| old != run) {
                        return Err(host_conflict());
                    }
                    return Ok(Probe::Pending(run, false));
                }
                let site = preflight::api_site(&handle, &db, location, &active)?;
                let owner = site.owner(&handle, &active)?;
                match route(
                    owner.is_some(),
                    false,
                    previous.is_some() || site.existing.is_some(),
                ) {
                    Route::Reuse => {
                        let owner = owner.ok_or_else(host_conflict)?;
                        if previous.is_some() && owner.run_id.is_some() && previous != owner.run_id
                        {
                            return Err(host_conflict());
                        }
                        if owner.run_id.is_none() {
                            let (database, connectors) = config_profile::api_database(&db, &id)?;
                            drop(db);
                            site.verify_database(&handle, &owner, &database, &connectors)
                                .map_err(|_| host_conflict())?;
                        }
                        Ok(Probe::Ready(Arc::new(site), owner))
                    }
                    Route::Start => {
                        drop(db);
                        let run = manager.start(&handle, run::api_request(id, revision))?;
                        Ok(Probe::Pending(run.run_id, true))
                    }
                    _ => Err(host_conflict()),
                }
            })
            .await
            .map_err(|mut e| {
                if let Some(id) = &waiting {
                    e.message = format!("宿主未就绪，runId={id}");
                }
                e
            })?;
            match result {
                Probe::Ready(site, owner) => {
                    let started = started && owner.run_id == waiting;
                    let identity = Identity {
                        profile,
                        revision,
                        owner,
                        base: site.base.clone(),
                    };
                    return Ok(Self {
                        app,
                        site,
                        identity,
                        started,
                    });
                }
                Probe::Pending(run, new) => {
                    if tokio::time::Instant::now() >= deadline {
                        return Err(TestEnvError::new(
                            "HostTimeout",
                            &format!("等待宿主超时，runId={run}"),
                        ));
                    }
                    started |= new;
                    waiting = Some(run);
                    tokio::time::sleep(Duration::from_millis(500)).await;
                }
            }
        }
    }

    async fn check(&self, account: Option<&str>) -> Outcome<Option<Login>> {
        let app = self.app.clone();
        let site = self.site.clone();
        let target = self.identity.clone();
        let account = account.map(str::to_owned);
        background(move || {
            let db = app.state::<TestEnvironmentManager>().open(&app)?;
            if config_profile::api_location(&db, &target.profile)?.0 != target.revision {
                return Err(host_conflict());
            }
            let active = run::api_run(&db, &target.profile, target.revision)?;
            let login = account
                .map(|name| {
                    config_profile::api_login(
                        &db,
                        &target.profile,
                        target.revision,
                        site.existing.as_ref(),
                        &name,
                    )
                })
                .transpose()?;
            if site.owner(&app, &active)?.as_ref() != Some(&target.owner) {
                return Err(host_conflict());
            }
            Ok(login)
        })
        .await
    }
    async fn verify(&self, login: Option<&Login>) -> Outcome<()> {
        let current = self.check(login.map(|v| v.username.as_str())).await?;
        if let Some((a, b)) = current.as_ref().zip(login) {
            if a.expected_org != b.expected_org || a.credential_ref != b.credential_ref {
                return Err(host_conflict());
            }
        }
        Ok(())
    }
}

trait Endpoint {
    fn base(&self) -> &reqwest::Url;
    fn ip(&self) -> IpAddr;
    fn timeout(&self) -> Duration {
        Duration::from_secs(20)
    }
    async fn verify(&self, login: Option<&Login>) -> Outcome<()>;
    async fn account(&self, name: &str) -> Outcome<(Login, Slot)>;
    async fn password(&self, login: &Login) -> Outcome<String>;

    async fn post(
        &self,
        login: Option<&Login>,
        body: &Value,
        business: bool,
    ) -> Outcome<(u16, Value)> {
        let url = self
            .base()
            .join("/api/dataportal/invoke")
            .map_err(|_| host_conflict())?;
        self.verify(login).await?;
        let response = async {
            let (status, bytes) = request(url, self.ip(), Some(body), self.timeout()).await?;
            if status != 200 {
                return Ok((status, Value::Null));
            }
            Ok((
                status,
                serde_json::from_slice(&bytes).map_err(|_| unsafe_reply())?,
            ))
        }
        .await;
        if business {
            response.map_err(uncertain)
        } else {
            response
        }
    }
}

impl Endpoint for Target {
    fn base(&self) -> &reqwest::Url {
        &self.site.base
    }
    fn ip(&self) -> IpAddr {
        self.identity.owner.ip
    }
    async fn verify(&self, login: Option<&Login>) -> Outcome<()> {
        Target::verify(self, login).await
    }
    async fn account(&self, name: &str) -> Outcome<(Login, Slot)> {
        let login = self.check(Some(name)).await?.ok_or_else(host_conflict)?;
        let slot = self
            .app
            .state::<TestEnvironmentManager>()
            .api
            .slot(&self.identity, &login)?;
        Ok((login, slot))
    }
    async fn password(&self, login: &Login) -> Outcome<String> {
        let reference = login.credential_ref.clone();
        background(move || {
            credentials::read(&reference)
                .ok()
                .flatten()
                .and_then(|b| String::from_utf8(b).ok())
                .filter(|s| !s.is_empty())
                .ok_or_else(|| TestEnvError::new("CredentialUnavailable", "测试账号凭据不可用"))
        })
        .await
    }
}

fn uncertain(mut e: TestEnvError) -> TestEnvError {
    e.message = "业务结果不确定，请先核实执行状态，勿自动重发".into();
    e
}
fn business_status(status: u16, reply: &Value, auth: bool) -> Outcome<Option<Value>> {
    if status == 401 && auth {
        return Err(TestEnvError::new(
            "SessionExpired",
            "登录失效，本次操作未重发",
        ));
    }
    if status != 200 {
        return Ok(Some(
            json!({"status":status,"success":false,"message":"业务请求失败","result":null}),
        ));
    }
    if reply["Success"] == false {
        return project(reply, &[]).map(Some);
    }
    Ok(None)
}

pub(super) async fn invoke(app: AppHandle, mut call: Call) -> Outcome<Value> {
    call.validate()?;
    call.profile_id = config_profile::identifier(&call.profile_id)?;
    let target = Target::acquire(app, call.profile_id.clone()).await?;
    let mut output = execute(&target, &mut call).await.map_err(|mut error| {
        if let Some(id) = &target.identity.owner.run_id {
            error.message.push_str(&format!("，runId={id}"));
        }
        error
    })?;
    output["hostSource"] = json!(if target.started { "started" } else { "reused" });
    if let Some(id) = target.identity.owner.run_id {
        output["runId"] = json!(id);
    }
    Ok(output)
}

async fn execute(target: &impl Endpoint, call: &mut Call) -> Outcome<Value> {
    target.verify(None).await?;
    let (_, bytes) = request(
        target.base().clone(),
        target.ip(),
        None,
        Duration::from_secs(20),
    )
    .await
    .map_err(|_| metadata())?;
    let auth = call.authorize(std::str::from_utf8(&bytes).map_err(|_| metadata())?)?;
    let output = if auth {
        let name = call
            .account_name
            .as_deref()
            .ok_or_else(|| TestEnvError::new("InvalidAccount", "此接口需要登录账号"))?;
        let (login, slot) = target.account(name).await?;
        // Taking the session before any I/O invalidates it on cancellation or failure.
        let mut guard = slot.lock().await;
        let cached = guard.take();
        let pwd = target.password(&login).await?;
        let mut session = match cached {
            Some(s) => s,
            None => {
                let (status, reply) = target
                    .post(Some(&login), &login_body(&login.username, &pwd), false)
                    .await?;
                if status != 200 {
                    return Err(TestEnvError::new(
                        "AuthenticationFailed",
                        "测试账号登录失败",
                    ));
                }
                Session::start(&reply, &login.username, &login.expected_org)?
            }
        };
        let body = call.business(Some((&session.ticket, session.org)))?;
        let (status, reply) = target.post(Some(&login), &body, true).await?;
        if let Some(failed) = business_status(status, &reply, true)? {
            failed
        } else {
            let previous = session.ticket.clone();
            session.advance(&body, &reply).map_err(uncertain)?;
            let output = project(&reply, &[&pwd, &previous, &session.ticket]).map_err(uncertain)?;
            target.verify(Some(&login)).await.map_err(uncertain)?;
            *guard = Some(session);
            output
        }
    } else {
        let (status, reply) = target.post(None, &call.business(None)?, true).await?;
        match business_status(status, &reply, false)? {
            Some(failed) => failed,
            None => project(&reply, &[]).map_err(uncertain)?,
        }
    };
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn apihost_coordinator() {
        let state = State::default();
        let first = state.coordinator("project|launch".into()).unwrap();
        let same = state.coordinator("project|launch".into()).unwrap();
        let other = state.coordinator("other|launch".into()).unwrap();
        let held = first.try_lock().unwrap();
        assert!(same.try_lock().is_err());
        assert!(other.try_lock().is_ok());
        drop(held);
        assert!(same.try_lock().is_ok());
    }
    #[test]
    fn apihost_catalog() {
        let mut c = example("alias", "fetch");
        let page = catalog();
        assert!(!c.authorize(&page).unwrap());
        assert_eq!((&c.api_type, &c.method), (&"Alias".into(), &"Fetch".into()));
        for bad in [
            page.replace("MesReportController", "Unknown"),
            page.replace("</html>", ""),
            page.replace("<ul>ApiResponse</ul>", ""),
            page.replace("Other", "Alias"),
            page.replace("Alias", "Hidden"),
        ] {
            assert!(c.authorize(&bad).is_err());
        }
        c.parameters = serde_json::from_value(json!([{"Value":1}])).unwrap();
        assert!(c.authorize(&page).is_err());
        assert!(example("AuthenticationController", "Login")
            .authorize(&page)
            .is_err());
    }

    fn example(ty: &str, method: &str) -> Call {
        serde_json::from_value(
            json!({"profileId":"p","apiType":ty,"method":method,"parameters":[]}),
        )
        .unwrap()
    }

    fn catalog() -> String {
        let mut page=r#"<!DOCTYPE html PUBLIC "-//W3C//DTD XHTML 1.0 Transitional//EN" "http://www.w3.org/TR/xhtml1/DTD/xhtml1-transitional.dtd"><html><head><title>SMOM API 开放平台</title></head><body><div class="controller"><div class="methods">"#.to_owned();
        for (ty, method, auth) in [
            ("MesReportController", "GetEmpResourceInf", true),
            ("Alias", "Fetch", false),
            ("Other", "Fetch", true),
            ("AuthenticationController", "Login", true),
        ] {
            let mut sample =
                json!({"ApiType":ty,"Method":method,"Parameters":[],"Context":{"InvOrgId":1}});
            if auth {
                sample["Context"]["Ticket"] = json!("");
            }
            if ty == "MesReportController" {
                sample["Parameters"] = json!([{"Value":0}]);
            }
            let request = serde_json::to_string_pretty(&sample)
                .unwrap()
                .replace(' ', "&nbsp;")
                .replace('\n', "<br/>");
            page.push_str(&format!(r#"<div class="method"><p>{method}</p><div class="detail"><div class="p"><ul>ApiRequest</ul>{request}</div><div class="p"><ul>ApiResponse</ul>{{"Context":{{"Ticket":""}}}}</div></div></div>"#));
        }
        page + "</div></div></body></html>"
    }

    struct Mock {
        base: reqwest::Url,
        slots: [Slot; 2],
        reads: std::sync::atomic::AtomicUsize,
    }
    impl Endpoint for Mock {
        fn base(&self) -> &reqwest::Url {
            &self.base
        }
        fn ip(&self) -> IpAddr {
            "127.0.0.1".parse().unwrap()
        }
        fn timeout(&self) -> Duration {
            Duration::from_millis(500)
        }
        async fn verify(&self, _: Option<&Login>) -> Outcome<()> {
            Ok(())
        }
        async fn account(&self, name: &str) -> Outcome<(Login, Slot)> {
            let index = match name {
                "001" => 0,
                "002" => 1,
                _ => return Err(TestEnvError::new("InvalidAccount", "拒绝")),
            };
            Ok((
                Login {
                    alias: String::new(),
                    username: name.into(),
                    credential_ref: String::new(),
                    expected_org: (9 + index).to_string(),
                    browser: String::new(),
                },
                self.slots[index].clone(),
            ))
        }
        async fn password(&self, _: &Login) -> Outcome<String> {
            self.reads
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            Ok("fixture-secret".into())
        }
    }

    #[tokio::test]
    async fn apihost_once() {
        use std::io::{BufRead, BufReader, Read, Write};
        use std::sync::atomic::Ordering;
        for mode in [
            "ok",
            "401",
            "403",
            "500",
            "302",
            "disconnect",
            "timeout",
            "failure",
            "echo",
            "malformed",
            "oversize",
        ] {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            listener.set_nonblocking(true).unwrap();
            let base = reqwest::Url::parse(&format!(
                "http://localhost:{}/",
                listener.local_addr().unwrap().port()
            ))
            .unwrap();
            let mock = Mock {
                base,
                slots: Default::default(),
                reads: Default::default(),
            };
            let (stop, done) = std::sync::mpsc::channel();
            let server = std::thread::spawn(move || {
                let (mut logins, mut business, mut anonymous) = (0, 0, 0);
                let mut tickets = HashMap::new();
                loop {
                    let Ok((mut socket, _)) = listener.accept() else {
                        if !matches!(done.try_recv(), Err(std::sync::mpsc::TryRecvError::Empty)) {
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(2));
                        continue;
                    };
                    socket.set_nonblocking(false).unwrap();
                    socket
                        .set_read_timeout(Some(Duration::from_secs(2)))
                        .unwrap();
                    let mut reader = BufReader::new(&socket);
                    let mut line = String::new();
                    reader.read_line(&mut line).unwrap();
                    let mut len = 0;
                    for header in reader.by_ref().lines() {
                        let h = header.unwrap().to_ascii_lowercase();
                        if h.is_empty() {
                            break;
                        }
                        if let Some(v) = h.strip_prefix("content-length: ") {
                            len = v.parse().unwrap();
                        }
                    }
                    let mut status = 200;
                    let body = if line.starts_with("GET / HTTP") {
                        catalog()
                    } else {
                        assert!(line.starts_with("POST /api/dataportal/invoke HTTP/1.1"));
                        let mut buf = vec![0; len];
                        reader.read_exact(&mut buf).unwrap();
                        let v: Value = serde_json::from_slice(&buf).unwrap();
                        if v["Method"] == "Login" {
                            logins += 1;
                            assert_eq!(v["Context"], json!({}));
                            let user = v["Parameters"][0]["Value"].as_str().unwrap();
                            let org = if user == "001" { 9 } else { 10 };
                            let token = format!("fixture-ticket-{org}");
                            tickets.insert(org, token.clone());
                            json!({"Success":true,"Result":{"EmployeeId":17,"UserCode":user},"Context":{"InvOrgId":org,"Ticket":token}}).to_string()
                        } else {
                            business += 1;
                            let mut reply = json!({"Success":mode!="failure","Message":"fixture-secret","Result":[]});
                            if v["ApiType"] == "Alias" {
                                anonymous += 1;
                                assert_eq!(v["Context"], json!({}));
                            } else {
                                let org = v["Context"]["InvOrgId"].as_u64().unwrap();
                                assert_eq!(v["Context"]["Ticket"], tickets[&org]);
                                let token = format!("fixture-next-{business}");
                                tickets.insert(org, token.clone());
                                reply["Context"] = json!({"InvOrgId":org,"Ticket":token});
                            }
                            match mode {
                                "disconnect" => continue,
                                "timeout" => {
                                    std::thread::sleep(Duration::from_millis(650));
                                    continue;
                                }
                                "echo" => reply["Result"] = json!({"nested":"fixture-secret"}),
                                _ => status = mode.parse().unwrap_or(200),
                            }
                            if mode == "oversize" {
                                " ".repeat(1_048_577)
                            } else if mode == "malformed" {
                                "{".into()
                            } else {
                                reply.to_string()
                            }
                        }
                    };
                    let _=write!(socket,"HTTP/1.1 {status} Response\r\nLocation: /redirect\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len());
                }
                (logins, business, anonymous)
            });
            let mut c = example("Other", "Fetch");
            assert_eq!(
                execute(&mock, &mut c).await.unwrap_err().code,
                "InvalidAccount"
            );
            for method in ["Unpublished", "OnlyAllowAnonymous"] {
                let mut denied = example("Other", method);
                denied.account_name = Some("001".into());
                assert_eq!(
                    execute(&mock, &mut denied).await.unwrap_err().code,
                    "ApiNotPublished"
                );
            }
            assert_eq!(mock.reads.load(Ordering::Relaxed), 0);
            c.account_name = Some("001".into());
            let mut anon = example("Alias", "Fetch");
            let expected = if mode == "ok" {
                let mut second = example("Other", "Fetch");
                second.account_name = Some("001".into());
                let (a, b) = tokio::join!(execute(&mock, &mut c), execute(&mock, &mut second));
                for result in [a, b] {
                    assert!(!result.unwrap().to_string().contains("fixture"));
                }
                let previous = mock.reads.load(Ordering::Relaxed);
                execute(&mock, &mut anon).await.unwrap();
                anon.account_name = Some("001".into());
                execute(&mock, &mut anon).await.unwrap();
                assert_eq!(mock.reads.load(Ordering::Relaxed), previous);
                c.account_name = Some("002".into());
                execute(&mock, &mut c).await.unwrap();
                c.account_name = Some("001".into());
                execute(&mock, &mut c).await.unwrap();
                (2, 6, 2)
            } else {
                let result = execute(&mock, &mut c).await;
                assert!(!format!("{result:?}").contains("fixture"));
                match mode {
                    "401" => assert_eq!(result.unwrap_err().code, "SessionExpired"),
                    "timeout" | "disconnect" => {
                        assert_eq!(result.unwrap_err().code, "ApiTransport")
                    }
                    "echo" | "malformed" | "oversize" => {
                        assert_eq!(result.unwrap_err().code, "InvalidApiResponse")
                    }
                    _ => assert_eq!(result.unwrap()["success"], false),
                }
                assert!(mock.slots[0].lock().await.is_none());
                if mode == "401" {
                    assert_eq!(
                        execute(&mock, &mut c).await.unwrap_err().code,
                        "SessionExpired"
                    );
                }
                if matches!(mode, "401" | "403") {
                    assert_eq!(
                        execute(&mock, &mut anon).await.unwrap()["status"],
                        mode.parse::<u16>().unwrap()
                    );
                    if mode == "401" {
                        (2, 3, 1)
                    } else {
                        (1, 2, 1)
                    }
                } else {
                    (1, 1, 0)
                }
            };
            stop.send(()).unwrap();
            assert_eq!(server.join().unwrap(), expected, "{mode}");
        }
    }

    #[test]
    fn apihost_contract() {
        let mut v = json!({"profileId":"p","accountName":"001","apiType":"MesReportController",
        "method":"GetEmpResourceInf","parameters":[{"Value":17}]});
        let mut c: Call = serde_json::from_value(v.clone()).unwrap();
        assert_eq!(
            c.business(Some(("fixture", 9))).unwrap(),
            json!({
                "ApiType":"MesReportController","Method":"GetEmpResourceInf",
                "Parameters":[{"Value":17}],"Context":{"Ticket":"fixture","InvOrgId":9}
            })
        );
        c.api_type = "ExampleController".into();
        c.method = "Submit".into();
        for args in [
            json!([]),
            json!([{"Value":{"ids":[1,2]}},{"Value":false},{"Value":null}]),
        ] {
            c.parameters = serde_json::from_value(args.clone()).unwrap();
            assert_eq!(
                c.business(Some(("fixture", 9))).unwrap()["Parameters"],
                args
            );
        }
        c.account_name = None;
        assert_eq!(c.business(None).unwrap()["Context"], json!({}));
        assert!(c.business(Some(("fixture", 9))).is_err());
        c.account_name = Some(" ".into());
        assert!(c.business(Some(("fixture", 9))).is_err());
        for key in [
            "runId",
            "context",
            "url",
            "accountAlias",
            "headers",
            "ticket",
            "password",
        ] {
            v[key] = json!("blocked");
            assert!(serde_json::from_value::<Call>(v.clone()).is_err());
            v.as_object_mut().unwrap().remove(key);
        }
    }
    #[test]
    fn apihost_route() {
        assert_eq!(route(true, false, true), Route::Reuse);
        assert_eq!(route(false, true, false), Route::Wait);
        assert_eq!(route(false, false, false), Route::Start);
        assert_eq!(route(false, false, true), Route::Conflict);
    }
    #[test]
    fn apihost_metadata() {
        assert!(needs_login(&json!({"Context":{"InvOrgId":1,"Ticket":""}})).unwrap());
        assert!(!needs_login(&json!({"Context":{"InvOrgId":1}})).unwrap());
        assert!(needs_login(&json!({"Context":{}})).is_err());
        assert!(needs_login(&json!({"Context":{"ticket":""}})).is_err());
    }
    #[test]
    fn apihost_ticket_chain() {
        let login = json!({"Success":true,"Result":{"UserCode":"001","EmployeeId":17},
        "Context":{"InvOrgId":9,"Ticket":"first"}});
        assert!(Session::start(&login, "1", "9").is_err());
        let mut s = Session::start(&login, "001", "9").unwrap();
        let req = json!({"Method":"GetEmpResourceInf","Context":login["Context"]});
        let mut reply = json!({"Success":true,"Result":[],
        "Context":{"InvOrgId":9,"Ticket":"second"}});
        s.advance(&req, &reply).unwrap();
        assert_eq!(s.ticket, "second");
        assert!(s.advance(&req, &reply).is_err());
        reply["Context"]["InvOrgId"] = json!(10);
        let mut fresh = Session::start(&login, "001", "9").unwrap();
        assert!(fresh.advance(&req, &reply).is_err());
    }
    #[test]
    fn apihost_projection() {
        let mut v = json!({"Success":true,"Result":[],"Context":{"Ticket":"marker"}});
        assert_eq!(
            project(&v, &["marker"]).unwrap(),
            json!({"status":200,"success":true,"result":[],"message":null})
        );
        for value in [
            json!(null),
            json!(true),
            json!(42),
            json!("ok"),
            json!({"id":2}),
        ] {
            v["Result"] = value.clone();
            assert_eq!(project(&v, &["marker"]).unwrap()["result"], value);
        }
        v["Result"] = json!({"ticketCount":3,"label":"ticket"});
        assert!(project(&v, &[]).is_ok());
        v["Result"] = json!([{"name":"prefix marker"}]);
        assert!(project(&v, &[]).is_err());
        assert!(project(&v, &["marker"]).is_err());
        v["Result"] = json!([{"nested":{"Password":"other"}}]);
        assert!(project(&v, &["marker"]).is_err());
        v["Success"] = json!(false);
        assert_eq!(project(&v, &["marker"]).unwrap()["result"], Value::Null);
    }
}
