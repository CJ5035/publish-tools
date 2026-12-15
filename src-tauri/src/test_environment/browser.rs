use super::{
    config_profile::{Component, Login},
    helper, pda,
    run::{self, error, CheckStatus, RunCheck},
    TestEnvError,
};
use rusqlite::{params, Connection, TransactionBehavior};
use serde::Serialize;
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
#[derive(Serialize)]
pub struct Browser {
    id: String,
    name: String,
    #[serde(rename = "type")]
    kind: String,
    busy: bool,
}
pub(super) fn list() -> Result<Vec<Browser>> {
    let result = Cli::new("", &CancellationToken::new())
        .call(&["browser", "list"], "")
        .map_err(|_| missing())?;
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
            Ok(Browser {
                id: b["id"].as_str().ok_or_else(missing)?.into(),
                name: b["name"].as_str().ok_or_else(missing)?.into(),
                kind: "chrome".into(),
                busy: b["active_session_count"] != 0 || b["state"] != "idle",
            })
        })
        .collect()
}
pub(super) fn resolve(id: &str) -> Result<String> {
    let rows = list()?;
    let mut found = rows.iter().filter(|b| b.id == id || b.name == id);
    let item = found.next().ok_or_else(missing)?;
    if found.next().is_some() {
        return Err(missing());
    }
    if item.busy {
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
fn ticket(body: &Value) -> Result<&str> {
    body["Context"]["Ticket"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(identity)
}
fn verify(response: &Value, user: &str, org: &str) -> Result<(u64, u64)> {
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
fn verified_successor<'a>(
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
    if resolve(browser)? != *browser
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
    let open = opener.call(&["browser", "open", browser, "about:blank"], "")?;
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
    fn web_response(&self, base: &str, login_id: Option<&str>) -> Result<(Value, String)> {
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
            let anchor = auth.next();
            if auth.next().is_some() {
                return Err(identity());
            }
            let start = if let Some(id) = login_id {
                let (idx, row) = anchor.ok_or_else(identity)?;
                if row["request_id"] != id {
                    return Err(identity());
                }
                idx + 1
            } else {
                0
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
                        return Ok((Value::Null, id.to_owned()));
                    }
                    continue;
                };
                if item["response_body_base64_encoded"] != false {
                    return Err(identity());
                }
                let body = serde_json::from_str(raw).map_err(|_| identity())?;
                return Ok((body, id.to_string()));
            }
            std::thread::sleep(Duration::from_millis(125));
        }
    }
}

fn web_submit_script(base: &str, username: &str, password: &str) -> Result<String> {
    let args = serde_json::to_string(&(base, username, password)).map_err(|_| identity())?;
    Ok(format!(
        r#"(([base,user,pwd])=>{{
      const unique=s=>document.querySelectorAll(s).length===1 && document.querySelector(s);
      const form=unique('form#login-form'), u=unique('#UserName'), p=unique('#Password'), b=unique('#btn-login');
      if (window!==top || location.href!==base+'Account/Login' || document.baseURI!==location.href ||
          !form || form.action!==location.href || !u || !p || !b || u.form!==form || p.form!==form || b.form!==form ||
          p.type!=='password' || u.type!=='text' || b.type!=='button' || b.disabled || b.hasAttribute('formaction') ||
          b.getAttribute('onclick')!=='onLogin()' || typeof onLogin!=='function' ||
          !Function.prototype.toString.call(onLogin).includes('/api/AccountApi/Login')) return false;
      const remember=document.getElementById('RememberMe');
      if(remember)remember.checked=false;
      if (typeof window.Ajax!=='function') return false;
      return new Promise(resolve=>{{
        const original=window.Ajax;
        let dispatched=false;
        window.Ajax=function(url,options){{
          if(dispatched || url!=='/api/AccountApi/Login' || options.method.toLowerCase()!=='post') {{
            resolve(false);return;
          }}
          dispatched=true;
          const success=options.onSuccess, failure=options.onError;
          options.onSuccess=function(reply){{
            try {{
              const data=JSON.parse(reply.responseText);
              resolve({{Success:data.Success, Result:{{Code:data.Result?.Code,CurInvOrg:data.Result?.CurInvOrg}}}});
            }}catch{{resolve(false)}}
            return success.call(this,reply);
          }};
          options.onError=function(reply){{resolve({{transportFailed:true}});return failure.call(this,reply)}};
          return original.call(this,url,options);
        }};
        try{{u.value=user;p.value=pwd;b.click()}}
        finally{{window.Ajax=original;if(!dispatched)resolve(false)}}
      }});
    }})({args})"#
    ))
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
    let cli = Cli::new(&name, cancel);
    let page = format!("{base}Account/Login");
    cli.call(&["navigate", &page], "")?;
    if cli.eval("location.href")? != page {
        return Err(identity());
    }
    cli.call(&["network", "requests", "--clear"], "")?;
    run::authorize_mutation(db, id)?;
    let password = read_password()?;
    if password.is_empty() {
        return Err(error("MissingCredential"));
    }
    let script = web_submit_script(
        base,
        &account.username,
        std::str::from_utf8(&password).map_err(|_| identity())?,
    )?;
    drop(password);
    run::authorize_mutation(db, id)?;
    let cli = Cli::new(&name, cancel);
    let submitted = cli.eval(&script);
    drop(script);
    let body = submitted?;
    if body["transportFailed"] == true {
        return Err(error("LoginTransportFailed"));
    }
    let org = web_identity(&body, &account.username, &account.expected_org)?;
    let (copy, login_id) = cli.web_response(base, None)?;
    if !copy.is_null() && web_identity(&copy, &account.username, &account.expected_org)? != org {
        return Err(identity());
    }
    record(
        db,
        id,
        Component::WebClient,
        "IdentityVerified",
        "已核实 Web 服务端账号与当前库存组织",
    )?;
    let cli = Cli::new(&name, cancel);
    let (menu, probe_id) = cli.web_response(base, Some(&login_id)).map_err(|e| {
        if e.code == "Cancelled" {
            e
        } else {
            error("BusinessProbeFailed")
        }
    })?;
    if !menu_result(&menu) || cli.eval("location.origin+'/'")? != base {
        return Err(error("BusinessProbeFailed"));
    }
    let now = run::now();
    let proof = json!({"userCode":body["Result"]["Code"],"invOrgId":org.to_string(),"probe":"GetNavMenus","checkedUtc":now,"verified":true,"probeId":probe_id});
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
    let mut stmt=db.prepare("SELECT id,phase,intent_json FROM t_test_env_resource WHERE run_id=?1 AND resource_key='browser' AND phase!='Released'")?;
    let rows = stmt
        .query_map([id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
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
        if close().is_ok() {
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
mod tests {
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
