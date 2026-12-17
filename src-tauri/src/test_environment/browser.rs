use super::{
    config_profile::{Component, Login},
    helper, pda,
    run::{self, error, CheckStatus, RunCheck},
    TestEnvError,
};
use rusqlite::{params, Connection, TransactionBehavior};
use serde_json::{json, Value};
use std::{
    process::Command,
    time::{Duration, Instant},
};
use tokio_util::sync::CancellationToken;
type Result<T> = std::result::Result<T, TestEnvError>;
fn missing() -> TestEnvError {
    error("BrowserUnavailable")
}
fn unknown() -> TestEnvError {
    error("OwnershipUnknown")
}
fn identity() -> TestEnvError {
    error("IdentityUnverified")
}

struct Cli<'a> {
    session: &'a str,
    cancel: &'a CancellationToken,
    deadline: Instant,
}
impl<'a> Cli<'a> {
    fn new(session: &'a str, cancel: &'a CancellationToken) -> Self {
        Self {
            session,
            cancel,
            deadline: Instant::now() + Duration::from_secs(30),
        }
    }
    fn call(&self, args: &[&str], input: &str) -> Result<Value> {
        let mut cmd = Command::new(pda::executable("browser-act.exe").map_err(|_| missing())?);
        cmd.env("PYTHONUTF8", "1")
            .env("PYTHONIOENCODING", "utf-8")
            .args(["--format", "json"]);
        if !self.session.is_empty() && args[0] != "session" {
            cmd.args(["--session", self.session]);
        }
        cmd.args(args);
        let result = helper::client_json(
            cmd,
            input.as_bytes().to_vec(),
            self.deadline,
            self.cancel,
            "LoginTransportFailed",
        )?;
        if result["ok"] != true {
            return Err(missing());
        }
        Ok(result)
    }
    fn sessions(&self) -> Result<Vec<Value>> {
        let mut result = self.call(&["session", "list"], "")?;
        let rows = result["sessions"].as_array_mut().ok_or_else(unknown)?;
        if rows
            .iter()
            .any(|r| !r["browser_id"].is_string() || !r["session_name"].is_string())
        {
            return Err(unknown());
        }
        Ok(std::mem::take(rows))
    }
    fn bound(&self, id: &str) -> Result<bool> {
        let rows = self.sessions()?;
        let mut matches = rows.iter().filter(|r| r["session_name"] == self.session);
        let Some(row) = matches.next() else {
            return Ok(false);
        };
        if matches.next().is_some() || row["browser_id"] != id {
            return Err(unknown());
        }
        Ok(true)
    }
    fn eval(&self, js: &str) -> Result<Value> {
        Ok(self.call(&["eval", "--stdin"], js)?["result"].take())
    }
    fn verified_refresh(
        &self,
        base: &str,
        login_id: &str,
        org: u64,
        issued: &str,
    ) -> Result<String> {
        let list = self.call(&["network", "requests", "--type", "xhr,fetch"], "")?;
        let rows = list["requests"].as_array().ok_or_else(identity)?;
        let position = rows
            .iter()
            .position(|r| r["request_id"] == login_id)
            .ok_or_else(identity)?;
        let url = format!("{base}api/dataportal/invoke");
        if rows[position]["url"] != url {
            return Err(identity());
        }
        let mut current = issued.to_owned();
        for row in &rows[position + 1..] {
            if row["url"] != url || row["method"] != "POST" {
                continue;
            }
            let id = row["request_id"].as_str().ok_or_else(identity)?;
            let item = self.call(&["network", "request", id], "")?;
            if item["request_id"] != id
                || item["url"] != url
                || item["method"] != "POST"
                || item["status"] != 200
                || item["response_body_base64_encoded"] != false
            {
                return Err(identity());
            }
            let request: Value =
                serde_json::from_str(item["post_data"].as_str().ok_or_else(identity)?)
                    .map_err(|_| identity())?;
            let reply: Value =
                serde_json::from_str(item["response_body"].as_str().ok_or_else(identity)?)
                    .map_err(|_| identity())?;
            current = verified_successor(&request, &reply, org, &current)?.to_owned();
        }
        Ok(current)
    }

    fn capture(&self, base: &str, login: bool, prior: &[Value]) -> Result<(Value, Value, String)> {
        let url = format!("{base}api/dataportal/invoke");
        let (api, method) = if login {
            ("AuthenticationController", "Login")
        } else {
            ("MesReportController", "GetEmpResourceInf")
        };
        loop {
            let list = self.call(&["network", "requests", "--type", "xhr,fetch"], "")?;
            let mut hit = None;
            for row in list["requests"]
                .as_array()
                .ok_or_else(identity)?
                .iter()
                .filter(|r| r["url"] == url && r["method"] == "POST")
            {
                let id = row["request_id"].as_str().ok_or_else(identity)?;
                if prior.iter().any(|r| r["request_id"] == id) {
                    continue;
                }
                let item = self.call(&["network", "request", id], "")?;
                if item["request_id"] != id || item["url"] != url || item["method"] != "POST" {
                    return Err(identity());
                }
                let request: Value =
                    serde_json::from_str(item["post_data"].as_str().ok_or_else(identity)?)
                        .map_err(|_| identity())?;
                if request["Method"] != method || request["ApiType"] != api {
                    continue;
                }
                if item["status"].is_null() {
                    continue;
                }

                if item["status"] != 200 {
                    return Err(error("LoginTransportFailed"));
                }
                let Some(body) = item["response_body"].as_str() else {
                    continue;
                };
                if item["response_body_base64_encoded"] != false {
                    return Err(identity());
                }
                let response: Value = serde_json::from_str(body).map_err(|_| identity())?;
                if hit.is_some() {
                    return Err(identity());
                }
                hit = Some((request, response, id.to_owned()));
            }
            if let Some(hit) = hit {
                return Ok(hit);
            }
            std::thread::sleep(Duration::from_millis(120))
        }
    }
}
const MANAGED_PREFIX: &str = "smom-test-";
const MANAGED_DESC: &str = "SmomPublish managed test browser";

struct Browser {
    id: String,
    name: String,
    managed: bool,
    busy: bool,
}

fn private_browsers(result: &Value) -> Result<Vec<Browser>> {
    result["browsers"]
        .as_array()
        .ok_or_else(missing)?
        .iter()
        .filter(|b| {
            b["mode"] == "private"
                && b["type"] == "chrome"
                && b["source"] == "local"
                && b["confirm_before_use"] == false
                && b["proxy_type"].is_null()
                && b["profile"].is_null()
        })
        .map(|b| {
            let name = b["name"].as_str().ok_or_else(missing)?;
            let managed = b["desc"] == MANAGED_DESC
                && name
                    .strip_prefix(MANAGED_PREFIX)
                    .is_some_and(|suffix| uuid::Uuid::parse_str(suffix).is_ok());
            Ok(Browser {
                id: b["id"]
                    .as_str()
                    .filter(|id| !id.is_empty())
                    .ok_or_else(missing)?
                    .into(),
                name: name.into(),
                managed,
                busy: b["active_session_count"] != 0 || b["state"] != "idle",
            })
        })
        .collect()
}

fn list(cancel: &CancellationToken) -> Result<Vec<Browser>> {
    let result = Cli::new("", cancel)
        .call(&["browser", "list"], "")
        .map_err(|_| missing())?;
    private_browsers(&result)
}

pub(super) fn check_available() -> Result<()> {
    list(&CancellationToken::new()).map(|_| ())
}

// Bind both clients in one transaction. No CLI calls while holding a database lock.
fn assign_with(
    db: &mut Connection,
    run_id: &str,
    web: &mut Option<Login>,
    pda: &mut Option<Login>,
    mut inventory: impl FnMut() -> Result<Vec<Browser>>,
    mut create: impl FnMut(&str) -> Result<()>,
) -> Result<()> {
    let required = usize::from(web.is_some()) + usize::from(pda.is_some());
    if required == 0 {
        return Ok(());
    }
    let mut created: Option<String> = None;
    for attempt in 0..=required + 1 {
        run::authorize_mutation(db, run_id)?;
        let rows = inventory()?;
        if let Some(name) = created.take() {
            if rows
                .iter()
                .filter(|row| row.name == name && row.managed)
                .count()
                != 1
            {
                return Err(missing());
            }
        }
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        run::authorize_mutation(&tx, run_id)?;
        let mut ids = Vec::new();
        for row in rows.iter().filter(|b| b.managed && !b.busy) {
            if !ids.contains(&row.id) && !run::browser_reserved(&tx, &row.id)? {
                ids.push(row.id.clone());
                if ids.len() == required {
                    break;
                }
            }
        }
        if ids.len() == required {
            let intents = [("WebBrowser", web.is_some()), ("PdaBrowser", pda.is_some())]
                .into_iter()
                .filter(|(_, enabled)| *enabled)
                .zip(&ids)
                .map(|((component, _), browser)| run::ResourceIntent {
                    component: component.into(),
                    endpoint: browser.clone(),
                    solution_path: None,
                    project_path: None,
                    ports: vec![],
                    external: false,
                })
                .collect::<Vec<_>>();
            run::reserve_resources(&tx, run_id, &intents)?;
            tx.commit()?;
            for (account, browser) in web.iter_mut().chain(pda.iter_mut()).zip(ids) {
                account.browser = browser;
            }
            return Ok(());
        }
        drop(tx);
        if attempt == required + 1 {
            break;
        }
        let name = format!("{MANAGED_PREFIX}{}", uuid::Uuid::new_v4());
        create(&name)?;
        created = Some(name);
    }
    Err(error("ResourceBusy"))
}

pub(super) fn assign(
    db: &mut Connection,
    run_id: &str,
    web: &mut Option<Login>,
    pda: &mut Option<Login>,
    cancel: &CancellationToken,
) -> Result<()> {
    assign_with(
        db,
        run_id,
        web,
        pda,
        || list(cancel),
        |name| {
            Cli::new("", cancel)
                .call(
                    &[
                        "browser",
                        "create",
                        "--type",
                        "chrome",
                        "--mode",
                        "private",
                        "--name",
                        name,
                        "--desc",
                        MANAGED_DESC,
                    ],
                    "",
                )
                .map_err(|_| missing())?;
            Ok(())
        },
    )
}

#[cfg(test)]
pub(super) fn resolve(id: &str) -> Result<String> {
    let rows = list(&CancellationToken::new())?;
    let mut found = rows.iter().filter(|b| b.id == id || b.name == id);
    let item = found.next().ok_or_else(missing)?;
    if found.next().is_some() || item.busy {
        return Err(error("ResourceBusy"));
    }
    Ok(item.id.clone())
}
fn number(value: &Value) -> Result<u64> {
    value
        .as_u64()
        .or_else(|| {
            // SMOM can serialize integral IDs as JSON decimals. Only accept
            // whole values inside the browser's safe integer range.
            let n = value.as_f64()?;
            (value.is_f64() && n.fract() == 0.0 && n > 0.0 && n < 9_007_199_254_740_992.0)
                .then_some(n as u64)
        })
        .or_else(|| {
            value
                .as_str()
                .filter(|s| s.bytes().all(|b| b.is_ascii_digit()))
                .and_then(|s| s.parse().ok())
        })
        .filter(|n| *n > 0)
        .ok_or_else(identity)
}
pub(super) fn ticket(body: &Value) -> Result<&str> {
    body["Context"]["Ticket"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(identity)
}
pub(super) fn verify(response: &Value, user: &str, org: &str) -> Result<(u64, u64)> {
    if response["Success"] == false {
        return Err(error("AuthenticationFailed"));
    }
    if response["Success"] != true {
        return Err(identity());
    }
    let code = response["Result"]["UserCode"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(identity)?;
    if code != user {
        return Err(error("IdentityMismatch"));
    }
    let actual = number(&response["Context"]["InvOrgId"])?;
    if actual != number(&json!(org))? {
        return Err(error("OrganizationMismatch"));
    }
    ticket(response)?;
    Ok((actual, number(&response["Result"]["EmployeeId"])?))
}
pub(super) fn verified_successor<'a>(
    req: &Value,
    resp: &'a Value,
    org: u64,
    previous: &str,
) -> Result<&'a str> {
    let method = req["Method"].as_str().ok_or_else(identity)?;
    if method.is_empty()
        || method.eq_ignore_ascii_case("Login")
        || method.eq_ignore_ascii_case("Logout")
        || ticket(req)? != previous
        || number(&req["Context"]["InvOrgId"])? != org
        || resp["Success"] != true
        || number(&resp["Context"]["InvOrgId"])? != org
    {
        return Err(identity());
    }
    ticket(resp)
}

fn business(req: &Value, resp: &Value, emp: u64, org: u64, issued: &str) -> Result<()> {
    if number(&req["Parameters"][0]["Value"]).ok() != Some(emp)
        || number(&req["Context"]["InvOrgId"]).ok() != Some(org)
        || ticket(req).ok() != Some(issued)
        || resp["Success"] != true
        || !resp["Result"].is_array()
        || number(&resp["Context"]["InvOrgId"]).ok() != Some(org)
        || ticket(resp).is_err()
    {
        return Err(error("BusinessProbeFailed"));
    }
    Ok(())
}
fn record(
    db: &mut Connection,
    id: &str,
    component: Component,
    code: &str,
    message: &str,
) -> Result<()> {
    run::record_check(
        db,
        id,
        RunCheck {
            code: code.into(),
            component: Some(component),
            status: CheckStatus::Verified,
            checked_utc: run::now(),
            source: "BrowserAct".into(),
            field: None,
            message: message.into(),
        },
    )
}

fn open_session(
    db: &mut Connection,
    id: &str,
    account: &Login,
    component: &str,
    cancel: &CancellationToken,
) -> Result<String> {
    let name = match component {
        "PdaBrowser" => format!("smom-{id}-pda"),
        "WebBrowser" => format!("smom-{id}-web"),
        _ => return Err(unknown()),
    };
    let cli = Cli::new(&name, cancel);
    let browser = &account.browser;
    let rows = list(cancel)?;
    let eligible = rows
        .iter()
        .filter(|row| &row.id == browser && !row.busy && row.managed)
        .count()
        == 1;
    #[cfg(test)]
    let eligible = eligible
        || std::env::var("SMOM_BROWSER_FIXTURE").is_ok_and(|fixture| {
            rows.iter().any(|row| {
                &row.id == browser && !row.busy && (row.name == fixture || row.id == fixture)
            })
        });
    if !eligible
        || cli
            .sessions()?
            .iter()
            .any(|r| r["session_name"] == name || r["browser_id"] == *browser)
    {
        return Err(error("ResourceBusy"));
    }
    let dispatch = uuid::Uuid::new_v4().to_string();
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    run::authorize_mutation(&tx, id)?;
    if tx.execute("UPDATE t_test_env_resource SET phase='Opening',intent_json=json_set(intent_json,'$.dispatchId',?2,'$.absent',json('true')),updated_utc=?3 WHERE run_id=?1 AND component=?6 AND phase='Intent' AND json_extract(intent_json,'$.browserId')=?4 AND json_extract(intent_json,'$.sessionName')=?5",params![id,dispatch,run::now(),browser,name,component])?!=1{return Err(unknown())}
    tx.commit()?;
    // Finish acknowledging ownership even when stop races the open command.
    let handshake = CancellationToken::new();
    let opener = Cli::new(&name, &handshake);
    let open = opener.call(&["browser", "open", browser, "about:blank", "--headed"], "")?;
    if open["reused"] != false
        || open["session_name"] != name
        || open["url"] != "about:blank"
        || !opener.bound(browser)?
    {
        return Err(unknown());
    }
    if opener.eval(&format!("window.name='{}'", dispatch))? != dispatch {
        return Err(unknown());
    }
    db.execute("UPDATE t_test_env_resource SET phase='Running',updated_utc=?2 WHERE run_id=?1 AND component=?3 AND phase='Opening'",params![id,run::now(),component])?;
    run::authorize_mutation(db, id)?;
    Cli::new(&name, cancel).call(&["network", "requests", "--clear"], "")?;
    run::authorize_mutation(db, id)?;
    Ok(name)
}
pub(super) fn login(
    db: &mut Connection,
    id: &str,
    account: &Login,
    base: &str,
    route: &str,
    cancel: &CancellationToken,
) -> Result<()> {
    let name = open_session(db, id, account, "PdaBrowser", cancel)?;
    let cli = Cli::new(&name, cancel);
    let home = format!("{}{}", base.trim_end_matches('/'), route);
    cli.call(&["navigate", &home], "")?;
    if cli.eval("location.origin+'/'")? != base {
        return Err(identity());
    }
    let cli = Cli::new(&name, cancel);
    let (req, res, login_id) = cli.capture(base, true, &[])?;
    let (org, emp) = verify(&res, &account.username, &account.expected_org)?;
    if req["Parameters"][0]["Value"] != account.username {
        return Err(identity());
    }
    record(
        db,
        id,
        Component::PDA,
        "IdentityVerified",
        "已核实登录编码与库存组织",
    )?;
    run::authorize_mutation(db, id)?;
    let cli = Cli::new(&name, cancel);
    let issued = cli.verified_refresh(base, &login_id, org, ticket(&res)?)?;
    cli.call(&["network", "requests", "--clear"], "")?;
    cli.call(
        &["navigate", &format!("{base}#/yunqiAssemblyCollection")],
        "",
    )?;
    let (request, response, probe_id) =
        Cli::new(&name, cancel)
            .capture(base, false, &[])
            .map_err(|e| {
                if e.code == "Cancelled" {
                    e
                } else {
                    error("BusinessProbeFailed")
                }
            })?;
    if login_id == probe_id {
        return Err(identity());
    }
    business(&request, &response, emp, org, &issued)?;
    let now = run::now();
    let proof = json!({"userCode":res["Result"]["UserCode"],"invOrgId":org.to_string(),"probe":"GetEmpResourceInf","checkedUtc":now,"verified":true,"probeId":probe_id,"employeeId":emp.to_string()});
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    run::authorize_mutation(&tx, id)?;
    if tx.execute("UPDATE t_test_env_resource SET intent_json=json_patch(intent_json,?2),updated_utc=?3 WHERE run_id=?1 AND component='PdaBrowser' AND phase='Running'",params![id,proof.to_string(),now])?!=1{return Err(unknown())}
    tx.commit()?;
    record(
        db,
        id,
        Component::PDA,
        "BusinessProbeVerified",
        "已核实员工资源只读查询",
    )
}
pub(super) fn observe(
    db: &Connection,
    id: &str,
    base: &str,
    cancel: &CancellationToken,
) -> Result<()> {
    let intent:String=db.query_row("SELECT intent_json FROM t_test_env_resource WHERE run_id=?1 AND component='PdaBrowser' AND phase='Running'",[id],|r|r.get(0))?;
    let proof: Value = serde_json::from_str(&intent).map_err(|_| identity())?;
    let name = format!("smom-{id}-pda");
    let cli = Cli::new(&name, cancel);
    if !cli.bound(proof["browserId"].as_str().ok_or_else(identity)?)?
        || cli.eval("location.origin+'/'")? != base
        || cli.eval("window.name")? != proof["dispatchId"]
    {
        return Err(error("SessionExpired"));
    }
    let list = cli.call(&["network", "requests", "--type", "xhr,fetch"], "")?;
    let rows = list["requests"].as_array().ok_or_else(identity)?;
    // Vue state is only a revocation signal. Initial identity is always established
    // by the captured server response, never by page state.
    let current=cli.eval("(()=>{const g=document.querySelector('#app')?.__vue__?.$store?.getters;return g&&g.getTicket?[g.getUserCode,String(g.getOrgId)]:null})()")?;
    if current.is_null() {
        return Err(error("SessionExpired"));
    }
    if current[0] != proof["userCode"] {
        return Err(error("IdentityMismatch"));
    }
    if number(&current[1])? != number(&proof["invOrgId"])? {
        return Err(error("OrganizationMismatch"));
    }
    let pos = rows
        .iter()
        .position(|r| r["request_id"] == proof["probeId"]);
    let checked =
        chrono::DateTime::parse_from_rfc3339(proof["checkedUtc"].as_str().ok_or_else(identity)?)
            .map_err(|_| identity())?;
    // Bound the lifetime of an idle session without treating ordinary business refusals as logout.
    let elapsed = chrono::Utc::now().signed_duration_since(checked);
    let mut refresh = pos.is_none() || elapsed.num_seconds() >= 60 || elapsed.num_seconds() < 0;
    let mut last = None;
    for row in &rows[pos.map_or(rows.len(), |i| i + 1)..] {
        if row["url"] != format!("{base}api/dataportal/invoke") {
            continue;
        }
        let r = cli.call(
            &[
                "network",
                "request",
                row["request_id"].as_str().ok_or_else(identity)?,
            ],
            "",
        )?;
        let req: Value = serde_json::from_str(r["post_data"].as_str().ok_or_else(identity)?)
            .map_err(|_| identity())?;
        if req["Method"] == "Login"
            || req["Method"] == "Logout"
            || r["status"] == 401
            || r["status"] == 403
        {
            return Err(error("SessionExpired"));
        }
        if r["status"] != 200 {
            return Err(error("LoginTransportFailed"));
        }
        if let Some(body) = r["response_body"].as_str() {
            let response: Value = serde_json::from_str(body).map_err(|_| identity())?;
            if response["Success"] == false {
                refresh = true;
                continue;
            }
            if response["Success"] != true {
                return Err(identity());
            }
            last = Some(row["request_id"].as_str().ok_or_else(identity)?);
            if response["Context"].get("InvOrgId").is_some()
                && number(&response["Context"]["InvOrgId"])? != number(&proof["invOrgId"])?
            {
                return Err(error("OrganizationMismatch"));
            }
        } else {
            return Err(error("LoginTransportFailed"));
        }
    }
    if refresh {
        run::authorize_mutation(db, id)?;
        let emp = number(&proof["employeeId"])?;
        let org = number(&proof["invOrgId"])?;
        let origin = serde_json::to_string(base).map_err(|_| identity())?;
        let js = format!(
            r#"(()=>{{const vm=document.querySelector('#app')?.__vue__;if(location.origin+'/'!=={origin}||String(vm?.$store?.getters.getEmployeeId)!=='{emp}')return false;vm.$axiosApi.getEmpResourceInf(vm.$store.getters.getEmployeeId);return true}})()"#
        );
        if cli.eval(&js)? != true {
            return Err(error("IdentityMismatch"));
        }
        let (request, response, next) = cli.capture(base, false, rows)?;
        if response["Success"] == false {
            return Err(error("SessionExpired"));
        }
        business(&request, &response, emp, org, ticket(&request)?)?;
        db.execute("UPDATE t_test_env_resource SET intent_json=json_set(intent_json,'$.probeId',?2,'$.checkedUtc',?3) WHERE run_id=?1 AND component='PdaBrowser' AND phase='Running'",params![id,next,run::now()])?;
        return Ok(());
    }
    if let Some(last) = last {
        db.execute("UPDATE t_test_env_resource SET intent_json=json_set(intent_json,'$.probeId',?2) WHERE run_id=?1 AND component='PdaBrowser' AND phase='Running'",params![id,last])?;
    }
    Ok(())
}

const WEB_LOGIN: &str = "api/AccountApi/Login";
const WEB_QUERY: &str = "api/DataPortal/Query";
const MENU_TYPE: &str = "SIE.Web.Rbac.Menus.DataQueryer.MenuDataQueryer";

fn web_identity(body: &Value, user: &str, org: &str) -> Result<u64> {
    if body["Success"] == false {
        return Err(error("AuthenticationFailed"));
    }
    if body["Success"] != true {
        return Err(identity());
    }
    let code = body["Result"]["Code"]
        .as_str()
        .filter(|v| !v.trim().is_empty())
        .ok_or_else(identity)?;
    if code != user {
        return Err(error("IdentityMismatch"));
    }
    let actual = number(&body["Result"]["CurInvOrg"])?;
    if actual != number(&json!(org))? {
        return Err(error("OrganizationMismatch"));
    }
    Ok(actual)
}

fn menu_query(payload: &str) -> bool {
    let request = if let Ok(value) = serde_json::from_str::<Value>(payload) {
        value
    } else {
        let Ok(url) = reqwest::Url::parse(&format!("http://localhost/?{payload}")) else {
            return false;
        };
        let mut fields = serde_json::Map::new();
        for (key, value) in url.query_pairs() {
            if fields
                .insert(key.into_owned(), Value::String(value.into_owned()))
                .is_some()
            {
                return false;
            }
        }
        Value::Object(fields)
    };
    if request["type"] != MENU_TYPE
        || !matches!(
            request.get("action").and_then(Value::as_str),
            None | Some("queryer" | "query" | "Query")
        )
    {
        return false;
    }
    let Some(filter) = request["filter"]
        .as_str()
        .and_then(|s| serde_json::from_str::<Value>(s).ok())
    else {
        return false;
    };
    filter["Method"] == "GetNavMenus"
        && filter
            .get("Parameters")
            .is_none_or(|p| p.is_null() || p.as_array().is_some_and(Vec::is_empty))
}

fn menu_result(body: &Value) -> bool {
    body["Success"] == true && body["Result"].is_array()
}

impl Cli<'_> {
    fn web_response(
        &self,
        base: &str,
        login_id: Option<&str>,
        manual: bool,
    ) -> Result<(Value, String, usize)> {
        let login_url = format!("{base}{WEB_LOGIN}");
        let query_url = format!("{base}{WEB_QUERY}");
        let login = login_id.is_none();
        let target = if login { &login_url } else { &query_url };
        let mut skipped = std::collections::HashSet::new();
        loop {
            let list = self.call(&["network", "requests", "--type", "xhr,fetch"], "")?;
            let rows = list["requests"].as_array().ok_or_else(identity)?;
            let mut auth = rows
                .iter()
                .enumerate()
                .filter(|(_, r)| r["url"] == login_url && r["method"] == "POST");
            let count = auth.clone().count();
            let anchor = if manual {
                auth.next_back()
            } else {
                let anchor = auth.next();
                if auth.next().is_some() {
                    return Err(error("LoginChanged"));
                }
                anchor
            };
            if Instant::now() + Duration::from_secs(2) >= self.deadline {
                return Err(error(if !login {
                    "WebMenuTimeout"
                } else if anchor.is_none() {
                    "LoginRequestMissing"
                } else {
                    "LoginTimeout"
                }));
            }
            let start = if let Some(id) = login_id {
                let (idx, row) = anchor.ok_or_else(identity)?;
                if row["request_id"] != id {
                    return Err(identity());
                }
                idx + 1
            } else {
                anchor.map_or(0, |(i, _)| i)
            };
            for row in &rows[start..] {
                if row["url"] != target.as_str()
                    || row["method"] != "POST"
                    || row["status"].is_null()
                {
                    continue;
                }
                let id = row["request_id"].as_str().ok_or_else(identity)?;
                if skipped.contains(id) {
                    continue;
                }
                let item = self.call(&["network", "request", id], "")?;
                if item["url"] != target.as_str()
                    || item["method"] != "POST"
                    || item["request_id"] != id
                {
                    return Err(identity());
                }
                if !login && !menu_query(item["post_data"].as_str().unwrap_or_default()) {
                    skipped.insert(id.to_string());
                    continue;
                }
                if item["status"] != 200 {
                    return Err(error(if login {
                        "LoginTransportFailed"
                    } else {
                        "BusinessProbeFailed"
                    }));
                }
                let Some(raw) = item["response_body"].as_str() else {
                    if login {
                        return Ok((Value::Null, id.to_owned(), count));
                    }
                    continue;
                };
                if item["response_body_base64_encoded"] != false {
                    return Err(identity());
                }
                let body = serde_json::from_str(raw).map_err(|_| identity())?;
                return Ok((body, id.to_string(), count));
            }
            std::thread::sleep(Duration::from_millis(125));
        }
    }
}

// The CLI's "input" command exposes its text as a process argument. Keep form
// values on stdin and use the browser's indexed click for the submit action.
const WEB_FORM: &str = r#"
const unique = s => document.querySelectorAll(s).length === 1 && document.querySelector(s);
const form=unique('form#login-form'), u=unique('#UserName'), p=unique('#Password'), b=unique('#btn-login');
if (window!==top || location.href!==base+'Account/Login' || document.baseURI!==location.href) return 'unsafe';
if (document.readyState!=='complete' || !form || !u || !p || !b || typeof onLogin!=='function' ||
    typeof window.Ajax!=='function') return 'waiting';
if (form.action!==location.href || u.form!==form || p.form!==form || b.form!==form ||
    p.type!=='password' || u.type!=='text' || b.type!=='button' || b.hasAttribute('formaction') ||
    b.getAttribute('onclick')?.replace(/[\s;]+/g,'')!=='onLogin()' ||
    !Function.prototype.toString.call(onLogin).includes('/api/AccountApi/Login')) return 'unsafe';
if ([u,p,b].some(el=>el.disabled || el.readOnly || !el.getClientRects().length ||
    getComputedStyle(el).visibility!=='visible') || b.getAttribute('aria-disabled')==='true') return 'waiting';
b.scrollIntoView({block:'nearest'});
const rect=b.getBoundingClientRect();
if (!b.contains(document.elementFromPoint(rect.x+rect.width/2,rect.y+rect.height/2))) return 'waiting';
"#;

fn login_button(state: &Value, page: &str) -> Result<String> {
    if state["url"] != page {
        return Err(identity());
    }
    let mut indices = state["text"]
        .as_str()
        .ok_or_else(identity)?
        .lines()
        .filter_map(|line| {
            let (index, tag) = line.trim().strip_prefix('[')?.split_once(']')?;
            let tag = tag.trim_start().split_once('>')?.0;
            if !tag.starts_with("<button ")
                || !tag
                    .split_whitespace()
                    .any(|s| matches!(s, "id=btn-login" | "id=\"btn-login\"" | "id='btn-login'"))
            {
                return None;
            }
            index.parse::<u32>().ok().map(|i| i.to_string())
        });
    indices
        .next()
        .filter(|_| indices.next().is_none())
        .ok_or_else(|| error("LoginButtonUnavailable"))
}

// BrowserAct may lose the response body on a full navigation. Compare only the
// account and organization before the page's success callback redirects. Keep
// just an outcome flag in this tab, never the response, account or credentials.
fn arm_login_check(cli: &Cli<'_>, base: &str, account: &Login, dispatch: &str) -> Result<()> {
    let org = number(&json!(account.expected_org))?;
    let args =
        serde_json::to_string(&(base, &account.username, org, dispatch)).map_err(|_| identity())?;
    let script = format!(
        r#"(([base,user,org,dispatch])=>{{
        {WEB_FORM}
        if(window.name!==dispatch) return 'unsafe';
        const key='smom.login.'+dispatch;
        const original=window.Ajax;
        sessionStorage.removeItem(key);
        let sequence=0;
        window.Ajax=function(url,options){{
            if(url!=='/api/AccountApi/Login' || options?.method?.toLowerCase()!=='post')
                return original.apply(this,arguments);
            const attempt=++sequence;
            sessionStorage.removeItem(key);
            const success=options.onSuccess;
            options.onSuccess=function(reply){{
                let outcome='unknown';
                try {{
                    const body=JSON.parse(reply.responseText);
                    const actual=body?.Result?.CurInvOrg;
                    if(body.Success===false) outcome='denied';
                    else if(body.Success===true && typeof body.Result?.Code==='string' &&
                        (typeof actual==='number'||typeof actual==='string' && /^[0-9]+$/.test(actual)) &&
                        Number.isSafeInteger(Number(actual)) && Number(actual)>0) {{
                        outcome=body.Result.Code!==user ? 'userMismatch' : Number(actual)!==org ? 'orgMismatch' : 'matched';
                    }}
                }} catch {{}}
                if(sequence===attempt) sessionStorage.setItem(key,JSON.stringify([attempt,outcome]));
                return success.apply(this,arguments);
            }};
            return original.apply(this,arguments);
        }};
        return 'armed';
    }})({args})"#
    );
    if cli.eval(&script)? != "armed" {
        return Err(identity());
    }
    Ok(())
}

fn checked_login_outcome(value: &Value, count: usize, account: &Login) -> Result<u64> {
    if count == 0 || value[0].as_u64() != Some(count as u64) {
        return Err(error("LoginResponseMissing"));
    }
    match value[1].as_str() {
        Some("matched") => number(&json!(account.expected_org)),
        Some("denied") => Err(error("AuthenticationFailed")),
        Some("userMismatch") => Err(error("IdentityMismatch")),
        Some("orgMismatch") => Err(error("OrganizationMismatch")),
        _ => Err(error("LoginResponseMissing")),
    }
}

fn fill_web_form(cli: &Cli<'_>, base: &str, username: &str, password: &str) -> Result<()> {
    let args = serde_json::to_string(&(base, username, password)).map_err(|_| identity())?;
    let script = format!(
        r#"(([base,user,pwd])=>{{
        {WEB_FORM}
        const set=Object.getOwnPropertyDescriptor(HTMLInputElement.prototype,'value').set;
        for(const [el,value] of [[u,user],[p,pwd]]) {{
            el.focus();
            set.call(el,value);
            el.dispatchEvent(new Event('input',{{bubbles:true}}));
            el.dispatchEvent(new Event('change',{{bubbles:true}}));
            el.blur();
        }}
        const remember=document.getElementById('RememberMe');
        if(remember)remember.checked=false;
        return u.value===user && p.value===pwd ? 'filled' : 'failed';
    }})({args})"#
    );
    match cli.eval(&script)?.as_str() {
        Some("filled") => Ok(()),
        Some("unsafe") => Err(identity()),
        _ => Err(error("LoginFillFailed")),
    }
}

fn verify_web_window(
    db: &Connection,
    id: &str,
    cli: &Cli<'_>,
    account: &Login,
    base: &str,
) -> Result<String> {
    let dispatch:String=db.query_row("SELECT json_extract(intent_json,'$.dispatchId') FROM t_test_env_resource
        WHERE run_id=?1 AND component='WebBrowser' AND phase='Running'
        AND json_extract(intent_json,'$.browserId')=?2 AND json_extract(intent_json,'$.sessionName')=?3",
        params![id,account.browser,cli.session],|row|row.get(0))?;
    if !cli.bound(&account.browser)?
        || cli.eval("window.name")? != dispatch
        || cli.eval("location.origin+'/'")? != base
    {
        return Err(identity());
    }
    Ok(dispatch)
}

pub(super) fn web_login(
    db: &mut Connection,
    id: &str,
    account: &Login,
    base: &str,
    cancel: &CancellationToken,
    read_password: impl FnOnce() -> Result<Vec<u8>>,
) -> Result<()> {
    let url = reqwest::Url::parse(base).map_err(|_| identity())?;
    if !matches!(url.scheme(), "http" | "https")
        || !matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))
        || format!("{}/", url.origin().ascii_serialization()) != base
    {
        return Err(identity());
    }
    let name = open_session(db, id, account, "WebBrowser", cancel)?;
    let page = format!("{base}Account/Login");
    run::progress(db, id, "WebForm")?;
    let mut cli = Cli::new(&name, cancel);
    cli.deadline = Instant::now() + Duration::from_secs(90);
    cli.call(&["navigate", &page], "")?;
    let dispatch = verify_web_window(db, id, &cli, account, base)?;
    let base_json = serde_json::to_string(base).map_err(|_| identity())?;
    let ready = format!("(base=>{{{WEB_FORM} return 'ready';}})({base_json})");
    loop {
        run::authorize_mutation(db, id)?;
        match cli.eval(&ready)?.as_str() {
            Some("ready") => break,
            Some("waiting") if Instant::now() + Duration::from_secs(2) < cli.deadline => {
                std::thread::sleep(Duration::from_millis(250))
            }
            Some("unsafe") => return Err(identity()),
            _ => return Err(error("LoginButtonUnavailable")),
        }
    }
    let cli = Cli::new(&name, cancel);
    let index = login_button(&cli.call(&["state"], "")?, &page)?;
    record(
        db,
        id,
        Component::WebClient,
        "WebFormReady",
        "登录表单可见，登录按钮可操作",
    )?;
    cli.call(&["network", "requests", "--clear"], "")?;
    run::authorize_mutation(db, id)?;
    arm_login_check(&cli, base, account, &dispatch)?;
    let password = read_password()?;
    if password.is_empty() {
        return Err(error("MissingCredential"));
    }
    fill_web_form(
        &cli,
        base,
        &account.username,
        std::str::from_utf8(&password).map_err(|_| identity())?,
    )?;
    drop(password);
    record(
        db,
        id,
        Component::WebClient,
        "WebFormFilled",
        "已填写并核对登录表单",
    )?;
    run::progress(db, id, "WebClick")?;
    if cli.eval(&ready)? != "ready" {
        return Err(error("LoginButtonUnavailable"));
    }
    run::authorize_mutation(db, id)?;
    run::append(
        db,
        id,
        "WebClick",
        "WebClickRequested",
        "已请求浏览器点击登录按钮",
    )?;
    let clicked = cli.call(&["click", &index], "");
    if clicked.is_ok() {
        record(
            db,
            id,
            Component::WebClient,
            "WebClickCompleted",
            "浏览器已完成点击操作，等待登录响应",
        )?;
    } else if cancel.is_cancelled() {
        return Err(error("Cancelled"));
    } else {
        run::append(
            db,
            id,
            "WebClick",
            "WebClickUnconfirmed",
            "未收到点击回执，仅核对页面现有请求，不重复点击",
        )?;
    }
    verify_web_login(db, id, account, base, cancel, false)
}

// Only read visible SMOM header labels, never search arbitrary page text for the account.
fn check_home_account(
    cli: &Cli<'_>,
    base: &str,
    expected: &str,
    wait_for_render: bool,
) -> Result<()> {
    let base = serde_json::to_string(base).map_err(|_| identity())?;
    let script = format!(
        r#"(() => {{
        if (window !== top || location.origin+'/' !== {base}) return null;
        return Array.from(document.querySelectorAll('label[name="LoginUser"]'))
            .filter(el => el.getClientRects().length && getComputedStyle(el).visibility==='visible')
            .map(el => el.innerText.trim().match(/\[([^\[\]]+)\]$/)?.[1]?.trim() || '');
    }})()"#
    );
    let until = Instant::now() + Duration::from_secs(20);
    loop {
        let reply = cli.eval(&script)?;
        let codes = reply.as_array().ok_or_else(identity)?;
        if home_identity(codes, expected)? {
            return Ok(());
        }
        if !wait_for_render || Instant::now() >= until {
            return Err(error("HomeIdentityMissing"));
        }
        std::thread::sleep(Duration::from_millis(300));
    }
}

fn home_identity(codes: &[Value], expected: &str) -> Result<bool> {
    for code in codes {
        let actual = code.as_str().ok_or_else(identity)?;
        if !actual.is_empty() && actual != expected {
            return Err(error("HomeIdentityMismatch"));
        }
    }
    Ok(!codes.is_empty() && codes.iter().all(|v| v.as_str() == Some(expected)))
}

pub(super) fn verify_web_login(
    db: &mut Connection,
    id: &str,
    account: &Login,
    base: &str,
    cancel: &CancellationToken,
    manual: bool,
) -> Result<()> {
    let name = format!("smom-{id}-web");
    let mut cli = Cli::new(&name, cancel);
    cli.deadline = Instant::now() + Duration::from_secs(60);
    run::progress(db, id, "WebResponse")?;
    let dispatch = verify_web_window(db, id, &cli, account, base)?;
    let (body, login_id, count) = cli.web_response(base, None, manual)?;
    let org = if body.is_null() {
        let key =
            serde_json::to_string(&format!("smom.login.{dispatch}")).map_err(|_| identity())?;
        let result = cli.eval(&format!(
            "JSON.parse(sessionStorage.getItem({key})||'null')"
        ))?;
        checked_login_outcome(&result, count, account)?
    } else {
        web_identity(&body, &account.username, &account.expected_org)?
    };
    record(
        db,
        id,
        Component::WebClient,
        "WebLoginResponse",
        "已收到登录接口响应",
    )?;
    record(
        db,
        id,
        Component::WebClient,
        "IdentityVerified",
        "已核实 Web 服务端账号与当前库存组织",
    )?;
    run::progress(db, id, "WebNavigation")?;
    let mut cli = Cli::new(&name, cancel);
    loop {
        let location = cli.eval("location.href")?;
        let href = location
            .as_str()
            .filter(|u| u.starts_with(base))
            .ok_or_else(identity)?;
        if !href.to_ascii_lowercase().contains("/account/") {
            break;
        }
        if Instant::now() + Duration::from_secs(2) >= cli.deadline {
            return Err(error("LoginNavigationTimeout"));
        }
        std::thread::sleep(Duration::from_millis(300));
    }
    record(
        db,
        id,
        Component::WebClient,
        "WebNavigationVerified",
        "已离开登录页，正在核对首页菜单",
    )?;
    run::progress(db, id, "WebMenu")?;
    cli.deadline = Instant::now() + Duration::from_secs(90);
    let (menu, probe_id, _) = cli.web_response(base, Some(&login_id), manual)?;
    if !menu_result(&menu) {
        return Err(error("BusinessProbeFailed"));
    }
    let cli = Cli::new(&name, cancel);
    verify_web_window(db, id, &cli, account, base)?;
    run::progress(db, id, "WebHomeIdentity")?;
    check_home_account(&cli, base, &account.username, true)?;
    record(
        db,
        id,
        Component::WebClient,
        "HomeIdentityVerified",
        "首页显示账号与本轮选择、服务端登录账号一致",
    )?;
    let now = run::now();
    let proof = json!({"userCode":account.username,"invOrgId":org.to_string(),"probe":"GetNavMenus","checkedUtc":now,"verified":true,"probeId":probe_id});
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    run::authorize_mutation(&tx, id)?;
    if tx.execute("UPDATE t_test_env_resource SET intent_json=json_patch(intent_json,?2),updated_utc=?3 WHERE run_id=?1 AND component='WebBrowser' AND phase='Running'",params![id,proof.to_string(),now])?!=1{return Err(unknown())}
    tx.commit()?;
    record(
        db,
        id,
        Component::WebClient,
        "BusinessProbeVerified",
        "同一会话的导航菜单查询已通过",
    )
}

pub(super) fn observe_web(
    db: &Connection,
    id: &str,
    base: &str,
    cancel: &CancellationToken,
) -> Result<()> {
    let raw:String=db.query_row("SELECT intent_json FROM t_test_env_resource WHERE run_id=?1 AND component='WebBrowser' AND phase='Running'",[id],|r|r.get(0))?;
    let proof: Value = serde_json::from_str(&raw).map_err(|_| identity())?;
    let name = format!("smom-{id}-web");
    let cli = Cli::new(&name, cancel);
    if !cli.bound(proof["browserId"].as_str().ok_or_else(identity)?)?
        || cli.eval("window.name")? != proof["dispatchId"]
    {
        return Err(error("SessionExpired"));
    }
    let current = cli.eval("location.href")?;
    if !current
        .as_str()
        .is_some_and(|u| u.starts_with(base) && !u.to_ascii_lowercase().contains("/account/"))
    {
        return Err(error("SessionExpired"));
    }
    check_home_account(
        &cli,
        base,
        proof["userCode"].as_str().ok_or_else(identity)?,
        false,
    )?;
    // The deployed [Authorize] HomeController.Privacy returns a view without mutating
    // the organization. Never follow its anonymous redirect back to the login page.
    let expected = serde_json::to_string(base).map_err(|_| identity())?;
    let probe = format!(
        r#"async()=>{{if(location.origin+'/'!=={expected})return 0;
        const r=await fetch('/Home/Privacy',{{credentials:'same-origin',cache:'no-store',redirect:'manual'}});
        return r.status}}"#
    );
    let status = cli.eval(&format!("({probe})()"))?;
    match status.as_u64() {
        Some(200) => (),
        Some(0 | 301 | 302 | 303 | 307 | 308 | 401 | 403) => return Err(error("SessionExpired")),
        _ => return Err(error("LoginTransportFailed")),
    }
    let list = cli.call(&["network", "requests", "--type", "xhr,fetch"], "")?;
    let rows = list["requests"].as_array().ok_or_else(identity)?;
    let index = rows
        .iter()
        .position(|r| r["request_id"] == proof["probeId"])
        .ok_or_else(identity)?;
    for row in &rows[index + 1..] {
        let Some(path) = row["url"].as_str().and_then(|s| s.strip_prefix(base)) else {
            continue;
        };
        if path.to_ascii_lowercase().starts_with("api/accountapi/")
            || row["status"] == 401
            || row["status"] == 403
        {
            return Err(error("SessionExpired"));
        }
        if path.eq_ignore_ascii_case("api/DataPortal/Command") {
            let item = cli.call(
                &[
                    "network",
                    "request",
                    row["request_id"].as_str().ok_or_else(identity)?,
                ],
                "",
            )?;
            if item["post_data"]
                .as_str()
                .is_none_or(|s| s.contains("SwitchInvOrgCommand"))
            {
                return Err(identity());
            }
        }
    }
    Ok(())
}

pub(super) fn gone(meta: &Value) -> Result<bool> {
    let token = CancellationToken::new();
    let cli = Cli::new(meta["sessionName"].as_str().ok_or_else(unknown)?, &token);
    Ok(!cli.bound(meta["browserId"].as_str().ok_or_else(unknown)?)?)
}
pub(super) fn stop(db: &Connection, id: &str) -> Result<()> {
    close_sessions(db, id, None)
}

pub(super) fn reset_login(db: &Connection, id: &str, component: Component) -> Result<()> {
    run::authorize_mutation(db, id)?;
    let browser = match component {
        Component::WebClient => "WebBrowser",
        Component::PDA => "PdaBrowser",
        _ => return Err(unknown()),
    };
    close_sessions(db, id, Some(browser))
}

fn close_sessions(db: &Connection, id: &str, retry: Option<&str>) -> Result<()> {
    let mut stmt=db.prepare("SELECT id,phase,intent_json FROM t_test_env_resource WHERE run_id=?1 AND resource_key='browser' AND phase!='Released' AND (?2 IS NULL OR component=?2)")?;
    let rows = stmt
        .query_map(params![id, retry], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if retry.is_some() && rows.len() != 1 {
        return Err(unknown());
    }
    let mut pending = false;
    for (rid, phase, intent) in rows {
        let close = || -> Result<()> {
            if phase == "Intent" {
                return Ok(());
            }
            let meta: Value = serde_json::from_str(&intent).map_err(|_| unknown())?;
            let name = meta["sessionName"].as_str().ok_or_else(unknown)?;
            let browser = meta["browserId"].as_str().ok_or_else(unknown)?;
            let token = CancellationToken::new();
            let cli = Cli::new(name, &token);
            if !cli.bound(browser)? {
                // An interrupted open may still complete in the BrowserAct daemon.
                if phase == "Opening" {
                    return Err(unknown());
                }
                return Ok(());
            }
            if !meta["dispatchId"].is_string() || cli.eval("window.name")? != meta["dispatchId"] {
                return Err(unknown());
            }
            let _ = cli.call(&["session", "close", name], "");
            if Cli::new(name, &token).bound(browser)? {
                return Err(unknown());
            }
            Ok(())
        };
        if retry.is_some() {
            close()?;
            run::authorize_mutation(db, id)?;
            if db.execute(
                "UPDATE t_test_env_resource SET phase='Intent',updated_utc=?2,
                intent_json=json_object('browserId',json_extract(intent_json,'$.browserId'),
                'sessionName',json_extract(intent_json,'$.sessionName'))
                WHERE id=?1 AND phase=?3 AND intent_json=?4",
                params![rid, run::now(), phase, intent],
            )? != 1
            {
                return Err(unknown());
            }
        } else if close().is_ok() {
            db.execute(
                "UPDATE t_test_env_resource SET phase='Released',updated_utc=?2 WHERE id=?1",
                params![rid, run::now()],
            )?;
        } else {
            pending = true
        }
    }
    if pending {
        Err(unknown())
    } else {
        Ok(())
    }
}
#[cfg(test)]
pub(super) mod tests {
    fn fixture_db() -> Connection {
        let mut db = Connection::open_in_memory().unwrap();
        super::super::store::migrate(&mut db).unwrap();
        for id in ["one", "two"] {
            db.execute("INSERT INTO t_test_env_run(id,request_id,request_hash,profile_id,revision,snapshot_json,status,stage,cleanup,created_utc,updated_utc)
                VALUES(?1,?1,'hash','demo',1,'{}','Starting','Start','Pending','now','now')",[id]).unwrap();
        }
        db
    }

    fn fixture_login() -> Option<Login> {
        Some(Login {
            alias: "fixture".into(),
            username: "synthetic".into(),
            expected_org: "1".into(),
            credential_ref: String::new(),
            browser: String::new(),
        })
    }

    #[test]
    fn auto_browser_filters_personal_profiles_and_allocates_only_on_demand() {
        let mut db = fixture_db();
        assign_with(
            &mut db,
            "one",
            &mut None,
            &mut None,
            || panic!(),
            |_| panic!(),
        )
        .unwrap();
        let row = json!({"id":"user","name":"user","desc":"personal","mode":"private","source":"local",
            "type":"chrome","state":"idle","active_session_count":0,"confirm_before_use":false});
        let mut busy = row.clone();
        busy["name"] = json!(format!("{MANAGED_PREFIX}{}", uuid::Uuid::new_v4()));
        busy["id"] = json!("busy");
        busy["desc"] = json!(MANAGED_DESC);
        busy["active_session_count"] = json!(1);
        let mut normal = busy.clone();
        normal["mode"] = json!("normal");
        normal["active_session_count"] = json!(0);
        let inventory = std::cell::RefCell::new(json!({"browsers":[row.clone(),busy,normal]}));
        let list = || private_browsers(&inventory.borrow());
        let mut web = fixture_login();
        let mut pda = fixture_login();
        assign_with(&mut db, "one", &mut web, &mut pda, list, |name| {
            let mut new = row.clone();
            new["id"] = json!(name);
            new["name"] = json!(name);
            new["desc"] = json!(MANAGED_DESC);
            inventory.borrow_mut()["browsers"]
                .as_array_mut()
                .unwrap()
                .push(new);
            Ok(())
        })
        .unwrap();
        let web_id = &web.as_ref().unwrap().browser;
        let pda_id = &pda.as_ref().unwrap().browser;
        assert_ne!(web_id, pda_id);
        assert!(web_id.starts_with(MANAGED_PREFIX) && pda_id.starts_with(MANAGED_PREFIX));
        assert_eq!(inventory.borrow()["browsers"].as_array().unwrap().len(), 5);
        let mut single = fixture_login();
        assert_eq!(
            assign_with(&mut db, "two", &mut None, &mut single, list, |_| Err(
                missing()
            ))
            .unwrap_err()
            .code,
            "BrowserUnavailable"
        );
        assert!(single.as_ref().unwrap().browser.is_empty());
        stop(&db, "one").unwrap();
        assert!(!run::browser_reserved(&db, web_id).unwrap());
        assign_with(&mut db, "two", &mut None, &mut single, list, |_| panic!()).unwrap();
        assert_eq!(&single.unwrap().browser, web_id);
        assert_eq!(db.query_row("SELECT count(*) FROM t_test_env_resource WHERE run_id='two' AND component='PdaBrowser'",[],|row|row.get::<_,i64>(0)).unwrap(),1);
    }

    #[test]
    fn auto_browser_cancellation_prevents_creation() {
        let mut db = fixture_db();
        db.execute("UPDATE t_test_env_run SET cancel_requested=1", [])
            .unwrap();
        assert!(assign_with(
            &mut db,
            "one",
            &mut fixture_login(),
            &mut None,
            || panic!(),
            |_| panic!()
        )
        .is_err());
    }

    #[test]
    #[ignore = "requires local BrowserAct and Chrome; opens only isolated blank pages"]
    fn auto_browser_local_blank_pages() {
        let mut db = fixture_db();
        let mut web = fixture_login();
        let mut pda = fixture_login();
        let cancel = CancellationToken::new();
        assign(&mut db, "one", &mut web, &mut pda, &cancel).unwrap();
        let ids = [
            web.as_ref().unwrap().browser.clone(),
            pda.as_ref().unwrap().browser.clone(),
        ];
        assert_ne!(ids[0], ids[1]);
        let opened = open_session(&mut db, "one", web.as_ref().unwrap(), "WebBrowser", &cancel)
            .and_then(|_| {
                open_session(&mut db, "one", pda.as_ref().unwrap(), "PdaBrowser", &cancel)
            })
            .and_then(|pda_name| {
                reset_login(&db, "one", Component::WebClient)?;
                if !Cli::new(&pda_name, &cancel).bound(&ids[1])? {
                    return Err(unknown());
                }
                open_session(&mut db, "one", web.as_ref().unwrap(), "WebBrowser", &cancel)
            });
        let cleanup = stop(&db, "one");
        cleanup.unwrap();
        opened.unwrap();
        for id in ids {
            assert!(!run::browser_reserved(&db, &id).unwrap());
            assert!(list(&cancel)
                .unwrap()
                .iter()
                .any(|row| row.id == id && row.managed && !row.busy));
        }
    }

    #[cfg(test)]
    pub(in crate::test_environment) fn change_fixture_home_label(
        id: &str,
        cancel: &CancellationToken,
    ) -> Result<()> {
        let name = format!("smom-{id}-web");
        let cli = Cli::new(&name, cancel);
        let result = cli.eval(
            r#"(() => {
            if(location.hostname!=='127.0.0.1' || location.pathname!=='/home')return false;
            const label=document.querySelector('label[name="LoginUser"]');
            if(label?.innerText!=='Hello,Demo[001]')return false;
            label.innerText='Hello,Demo[002]'; return true;
        })()"#,
        )?;
        if result != true {
            return Err(identity());
        }
        Ok(())
    }

    #[test]
    fn visible_browser_requires_matching_home_identity() {
        assert!(!home_identity(&[], "2341").unwrap());
        assert!(!home_identity(&[json!("")], "2341").unwrap());
        assert!(home_identity(&[json!("2341")], "2341").unwrap());
        for codes in [
            vec![json!("SIE_9999")],
            vec![json!("2341"), json!("SIE_9999")],
            vec![json!("02341")],
        ] {
            assert_eq!(
                home_identity(&codes, "2341").unwrap_err().code,
                "HomeIdentityMismatch"
            );
        }
    }

    #[test]
    fn web_login_outcome_must_match_last_submission() {
        let account = fixture_login().unwrap();
        assert!(checked_login_outcome(&json!([1, "matched"]), 2, &account).is_err());
        assert_eq!(
            checked_login_outcome(&json!([2, "matched"]), 2, &account).unwrap(),
            1
        );
        assert_eq!(
            checked_login_outcome(&json!([1, "orgMismatch"]), 1, &account)
                .unwrap_err()
                .code,
            "OrganizationMismatch"
        );
        assert_eq!(
            checked_login_outcome(&json!([1, "denied"]), 1, &account)
                .unwrap_err()
                .code,
            "AuthenticationFailed"
        );
    }

    #[test]
    fn web_login_requires_unique_current_button() {
        let url = "http://localhost:1106/Account/Login";
        let state = |text: &str| json!({"url":url,"text":text});
        let button = "[3]<button type=button id=btn-login invalid=false />";
        assert_eq!(login_button(&state(button), url).unwrap(), "3");
        assert!(login_button(&state(button), "http://localhost:1107/Account/Login").is_err());
        assert!(login_button(&state(&format!("{button}\n{button}")), url).is_err());
        assert!(login_button(&state("[2]<button id=btn-login-other />"), url).is_err());
    }

    #[test]
    fn phase6_identity_requires_current_org_and_exact_user() {
        let mut body = json!({"Success":true,"Result":{"Code":"001","InvOrgs":[1012]}});
        assert_eq!(
            web_identity(&body, "001", "1012").unwrap_err().code,
            "IdentityUnverified"
        );
        body["Result"]["CurInvOrg"] = json!(1012);
        assert_eq!(
            web_identity(&body, "1", "1012").unwrap_err().code,
            "IdentityMismatch"
        );
        assert_eq!(web_identity(&body, "001", "1012").unwrap(), 1012);
    }

    use super::*;
    #[test]
    fn phase4_identity_web_login_and_menu_are_distinct() {
        let mut body =
            json!({"Success":true,"Result":{"Code":"2341","CurInvOrg":1012,"Id":100001}});
        assert_eq!(web_identity(&body, "2341", "1012").unwrap(), 1012);
        assert_eq!(
            web_identity(&body, "SIE_9999", "1012").unwrap_err().code,
            "IdentityMismatch"
        );
        assert_eq!(
            web_identity(&body, "2341", "9999").unwrap_err().code,
            "OrganizationMismatch"
        );
        body["Result"] = json!({"Code":"SIE_9999","CurInvOrg":9999});
        assert_eq!(web_identity(&body, "SIE_9999", "9999").unwrap(), 9999);
        body["Result"] = json!({"Id":100001,"CurInvOrg":1012});
        assert_eq!(
            web_identity(&body, "100001", "1012").unwrap_err().code,
            "IdentityUnverified"
        );
        assert_eq!(
            web_identity(&json!({"Success":false}), "2341", "1012")
                .unwrap_err()
                .code,
            "AuthenticationFailed"
        );
        let query = json!({"type":MENU_TYPE,"action":"queryer","filter":r#"{"Method":"GetNavMenus","Parameters":[]}"#});
        assert!(menu_query(&query.to_string()));
        assert!(menu_query(&format!(
            "type={MENU_TYPE}&filter=%7B%22Method%22%3A%22GetNavMenus%22%7D"
        )));
        assert!(!menu_query(
            &query.to_string().replace("GetNavMenus", "GetAllMenus")
        ));
        assert!(!menu_query(
            &query.to_string().replace("MenuDataQueryer", "Other")
        ));
        assert!(!menu_query("type=x&type=y"));
        assert!(!menu_result(&json!({"Success":false,"Result":[]})));
        assert!(!menu_result(&json!({"Success":true,"Result":{}})));
        assert!(menu_result(&json!({"Success":true,"Result":[{}]})));
    }
    #[test]
    fn phase6_refresh_requires_continuity() {
        let mut req = json!({"Method":"Read","Context":{"InvOrgId":9,"Ticket":"a"}});
        let mut resp = json!({"Success":true,"Context":{"InvOrgId":9.0,"Ticket":"b"}});
        assert_eq!(verified_successor(&req, &resp, 9, "a").unwrap(), "b");
        assert!(verified_successor(&req, &resp, 9, "other").is_err());
        resp["Context"]["InvOrgId"] = json!(10);
        assert!(verified_successor(&req, &resp, 9, "a").is_err());
        resp["Context"]["InvOrgId"] = json!(9);
        req["Method"] = json!("Login");
        assert!(verified_successor(&req, &resp, 9, "a").is_err());
    }

    #[test]
    fn phase4_identity_server_values() {
        let mut res = json!({"Success":true,"Result":{"UserCode":"001","EmployeeId":17},"Context":{"InvOrgId":"009","Ticket":"fixture"}});
        assert_eq!(verify(&res, "001", "9").unwrap(), (9, 17));
        assert_eq!(verify(&res, "1", "9").unwrap_err().code, "IdentityMismatch");
        assert_eq!(
            verify(&res, "001", "1").unwrap_err().code,
            "OrganizationMismatch"
        );
        res["Result"]["EmployeeId"] = json!(17.0);
        res["Context"]["InvOrgId"] = json!(9.0);
        assert_eq!(verify(&res, "001", "9").unwrap(), (9, 17));
        for v in [
            json!(0),
            json!(-1),
            json!(1.5),
            json!("+9"),
            json!(null),
            json!(9007199254740992.0),
        ] {
            res["Context"]["InvOrgId"] = v;
            assert_eq!(
                verify(&res, "001", "9").unwrap_err().code,
                "IdentityUnverified"
            )
        }
        res["Success"] = json!(false);
        assert_eq!(
            verify(&res, "001", "9").unwrap_err().code,
            "AuthenticationFailed"
        );
        let req = json!({"Parameters":[{"Value":17}],"Context":{"InvOrgId":9,"Ticket":"fixture"}});
        let reply = json!({"Success":true,"Result":[],"Context":{"InvOrgId":9,"Ticket":"new"}});
        business(&req, &reply, 17, 9, "fixture").unwrap();
        assert!(business(&req, &reply, 18, 9, "fixture").is_err());
    }
}
