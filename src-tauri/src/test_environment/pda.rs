use super::{
    credentials,
    csharp::HeldFiles,
    helper, mutation,
    preflight::Plan,
    run::{self, error},
    TestEnvError,
};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    fs,
    io::Write,
    os::windows::{
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::Mutex,
    thread,
    time::{Duration, Instant},
};
use tauri::{path::BaseDirectory, AppHandle, Manager};
use tokio_util::sync::CancellationToken;
use windows_sys::Win32::{
    Foundation::*,
    NetworkManagement::IpHelper::*,
    Networking::WinSock::{AF_INET, AF_INET6},
    System::{JobObjects::*, SystemServices::JOB_OBJECT_QUERY, Threading::*},
};
type Result<T> = std::result::Result<T, TestEnvError>;
pub(super) struct ManagedJob {
    handle: OwnedHandle,
    // Only the launcher owns the write end. Closing this side requests webpack's --stdin shutdown.
    shutdown: Option<std::process::ChildStdout>,
}
pub(super) type Jobs = Mutex<HashMap<String, ManagedJob>>;
const INPUTS: [&str; 7] = [
    "build/webpack.dev.conf.js",
    "src/assets/js/devLogin.js",
    "package.json",
    "src/views/home.vue",
    "src/views/FirstPage.vue",
    "config/index.js",
    "build/webpack.base.conf.js",
];

pub(super) struct PdaPlan {
    root: PathBuf,
    node: PathBuf,
    npm: PathBuf,
    helper: PathBuf,
    hashes: Vec<String>,
    api: String,
    pub route: String,
    pub port: u16,
}
fn invalid() -> TestEnvError {
    error("PdaScriptAmbiguous")
}
fn unknown() -> TestEnvError {
    error("OwnershipUnknown")
}
pub(super) fn executable(name: &str) -> Result<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .filter(|p| p.is_absolute())
        .map(|p| p.join(name))
        .find(|p| p.is_file())
        .ok_or_else(|| error("MissingExecutable"))
}
pub(super) fn prepare(
    app: &AppHandle,
    root: &Path,
    script: &str,
    login_file: &str,
    home_route: &str,
    api: &reqwest::Url,
) -> Result<PdaPlan> {
    let root = dunce::simplified(root);
    if script != "dev"
        || root.join(login_file) != root.join(INPUTS[1])
        || home_route != "/#/home/homepage"
        || !root
            .join("node_modules/.bin/webpack-dev-server.cmd")
            .is_file()
        || !root
            .join("node_modules/webpack-dev-server/bin/webpack-dev-server.js")
            .is_file()
    {
        return Err(invalid());
    }
    let node = executable("node.exe")?;
    let npm = node
        .with_file_name("node_modules")
        .join("npm/bin/npm-cli.js");
    let helper = app
        .path()
        .resolve("test_environment/pda.cjs", BaseDirectory::Resource)
        .map_err(|_| invalid())?;
    if !npm.is_file() || !helper.is_file() || !helper.with_file_name("babel-parser.cjs").is_file() {
        return Err(error("MissingExecutable"));
    }
    let mut plan = PdaPlan {
        root: root.into(),
        node,
        npm,
        helper,
        hashes: vec![],
        api: api.to_string(),
        route: home_route.into(),
        port: 9000,
    };
    let (hashes, input) = plan.read()?;
    plan.hashes = hashes;
    plan.transform(input, &CancellationToken::new())?;
    Ok(plan)
}
impl PdaPlan {
    pub fn signature(&self) -> Value {
        json!([
            self.root,
            self.node,
            self.npm,
            self.helper,
            self.hashes,
            self.api,
            self.route,
            self.port
        ])
    }
    pub fn files(&self) -> Vec<PathBuf> {
        INPUTS[..2].iter().map(|p| self.root.join(p)).collect()
    }
    fn read(&self) -> Result<(Vec<String>, Value)> {
        let mut hashes = vec![];
        let mut sources = vec![];
        for path in INPUTS.map(|p| self.root.join(p)) {
            crate::workspace::physical_key(&path, true).map_err(|_| invalid())?;
            if dunce::canonicalize(&path).map_err(|_| invalid())? != path {
                return Err(invalid());
            }
            let bytes = fs::read(&path).map_err(|_| invalid())?;
            hashes.push(mutation::hash(&bytes));
            sources.push(String::from_utf8(bytes).map_err(|_| error("UnsupportedScriptEncoding"))?);
        }
        let pkg: Value = serde_json::from_str(&sources[2]).map_err(|_| invalid())?;
        if pkg["scripts"].get("predev").is_some()
            || pkg["scripts"].get("postdev").is_some()
            || !["devDependencies", "dependencies"].iter().any(|group| {
                pkg[*group]["webpack-dev-server"].as_str().is_some_and(|v| !v.trim().is_empty())
            })
        {
            return Err(invalid());
        }
        Ok((
            hashes,
            json!({"proxy":sources[0],"login":sources[1],"script":pkg["scripts"]["dev"],"entries":&sources[3..5],"settings":sources[5],"base":sources[6]}),
        ))
    }
    fn command(&self) -> Command {
        let mut c = Command::new(&self.node);
        c.current_dir(self.helper.parent().unwrap())
            .arg(dunce::simplified(&self.helper))
            .env_remove("NODE_PATH")
            .env_remove("NODE_OPTIONS")
            .creation_flags(CREATE_NO_WINDOW);
        c
    }
    fn transform(&self, input: Value, cancel: &CancellationToken) -> Result<Value> {
        let mut cmd = self.command();
        cmd.arg(if input.get("values").is_some() {
            "patch"
        } else {
            "inspect"
        });
        helper::client_json(
            cmd,
            serde_json::to_vec(&input).map_err(|_| invalid())?,
            Instant::now() + Duration::from_secs(10),
            cancel,
            "PdaScriptAmbiguous",
        )
    }
    fn patch(
        &self,
        db: &mut Connection,
        id: &str,
        plan: &Plan,
        held: &HeldFiles,
        cancel: &CancellationToken,
    ) -> Result<Vec<String>> {
        let (hashes, mut input) = self.read()?;
        if hashes != self.hashes {
            return Err(error("WorkspaceScopeUnverified"));
        }
        // Freeze the entry points and webpack inputs before the first credential write.
        for (path, hash) in INPUTS[2..].iter().zip(&hashes[2..]) {
            let guard = mutation::protect_file(db, &self.root.join(path), hash, None)?;
            held.lock()
                .map_err(|_| unknown())?
                .entry(id.into())
                .or_default()
                .push(guard);
        }
        let login = plan.pda_login.as_ref().ok_or_else(invalid)?;
        let secret = credentials::read(&login.credential_ref)?
            .filter(|s| !s.is_empty())
            .ok_or_else(|| error("MissingCredential"))?;
        input["values"] = json!([
            login.username,
            std::str::from_utf8(&secret).map_err(|_| invalid())?,
            self.api
        ]);
        let out = self.transform(input, cancel)?;
        let files = self.files();
        let outputs = [
            out["proxy"].as_str().ok_or_else(invalid)?,
            out["login"].as_str().ok_or_else(invalid)?,
        ];
        let mut final_hashes = vec![];
        for (i, file) in files.iter().enumerate() {
            run::authorize_mutation(db, id)?;
            let bytes = outputs[i].as_bytes();
            let hash = mutation::hash(bytes);
            let change = if hash != hashes[i] {
                super::preflight::prepare_file_edit(db, id, file, None)?;
                run::authorize_mutation(db, id)?;
                Some(mutation::apply_file(db, id, file, Some(&hashes[i]), bytes)?)
            } else {
                None
            };
            let handle = mutation::protect_file(db, file, &hash, change.as_deref())?;
            held.lock()
                .map_err(|_| unknown())?
                .entry(id.into())
                .or_default()
                .push(handle);
            final_hashes.push(hash);
        }
        Ok(final_hashes)
    }
}

// All raw handles below are borrowed for the call or adopted immediately on success.
fn job_name(dispatch: &str) -> Vec<u16> {
    format!("Local\\SmomTest-{dispatch}")
        .encode_utf16()
        .chain([0])
        .collect()
}
fn create_job(dispatch: &str) -> Result<OwnedHandle> {
    unsafe {
        let raw = CreateJobObjectW(std::ptr::null(), job_name(dispatch).as_ptr());
        let duplicate = GetLastError() == ERROR_ALREADY_EXISTS;
        if raw.is_null() {
            return Err(unknown());
        }
        let job = OwnedHandle::from_raw_handle(raw);
        if duplicate {
            return Err(unknown());
        }
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        if SetInformationJobObject(
            raw,
            JobObjectExtendedLimitInformation,
            (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            std::mem::size_of_val(&limits) as u32,
        ) == 0
        {
            return Err(unknown());
        }
        Ok(job)
    }
}
fn member(process: HANDLE, job: &OwnedHandle) -> Result<bool> {
    let mut result = 0;
    if unsafe { IsProcessInJob(process, job.as_raw_handle(), &mut result) } == 0 {
        return Err(unknown());
    }
    Ok(result != 0)
}
fn created(process: HANDLE) -> Result<i64> {
    let [mut time, mut exit, mut kernel, mut user] = [FILETIME::default(); 4];
    if unsafe { GetProcessTimes(process, &mut time, &mut exit, &mut kernel, &mut user) } == 0 {
        return Err(unknown());
    }
    Ok(((time.dwHighDateTime as i64) << 32) | time.dwLowDateTime as i64)
}
fn process(pid: u32) -> Result<Option<OwnedHandle>> {
    unsafe {
        let p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if !p.is_null() {
            Ok(Some(OwnedHandle::from_raw_handle(p)))
        } else if GetLastError() == ERROR_INVALID_PARAMETER {
            Ok(None)
        } else {
            Err(unknown())
        }
    }
}
fn active(job: &OwnedHandle) -> Result<u32> {
    let mut info = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
    if unsafe {
        QueryInformationJobObject(
            job.as_raw_handle(),
            JobObjectBasicAccountingInformation,
            (&mut info as *mut JOBOBJECT_BASIC_ACCOUNTING_INFORMATION).cast(),
            std::mem::size_of_val(&info) as u32,
            std::ptr::null_mut(),
        )
    } == 0
    {
        return Err(unknown());
    }
    Ok(info.ActiveProcesses)
}
fn listeners(job: &OwnedHandle) -> Result<Vec<(u16, u32, i64)>> {
    let mut found = vec![];
    for family in [AF_INET, AF_INET6] {
        let mut data = vec![0u32; 4096];
        loop {
            let mut size = (data.len() * 4) as u32;
            let code = unsafe {
                GetExtendedTcpTable(
                    data.as_mut_ptr().cast(),
                    &mut size,
                    0,
                    family as u32,
                    TCP_TABLE_OWNER_PID_LISTENER,
                    0,
                )
            };
            if code == ERROR_INSUFFICIENT_BUFFER {
                data.resize(size as usize / 4 + 16, 0);
                continue;
            }
            if code != 0 {
                return Err(unknown());
            }
            break;
        }
        // TCP_TABLE_OWNER_PID_LISTENER rows contain only 32-bit aligned fields.
        let width = if family == AF_INET {
            std::mem::size_of::<MIB_TCPROW_OWNER_PID>()
        } else {
            std::mem::size_of::<MIB_TCP6ROW_OWNER_PID>()
        } / 4;
        for fields in data[1..].chunks_exact(width).take(data[0] as usize) {
            let (pid, port, local) = if family == AF_INET {
                let row = unsafe { &*fields.as_ptr().cast::<MIB_TCPROW_OWNER_PID>() };
                (
                    row.dwOwningPid,
                    row.dwLocalPort,
                    row.dwLocalAddr.to_ne_bytes() == [127, 0, 0, 1],
                )
            } else {
                let row = unsafe { &*fields.as_ptr().cast::<MIB_TCP6ROW_OWNER_PID>() };
                (row.dwOwningPid, row.dwLocalPort, false)
            };
            let Ok(Some(handle)) = process(pid) else {
                continue;
            };
            if member(handle.as_raw_handle(), job)? {
                if !local {
                    return Err(error("HostProbeFailed"));
                }
                found.push((
                    u16::from_be(port as u16),
                    pid,
                    created(handle.as_raw_handle())?,
                ))
            }
        }
    }
    Ok(found)
}
fn terminate(job: &OwnedHandle) -> Result<()> {
    if active(job)? != 0 && unsafe { TerminateJobObject(job.as_raw_handle(), 1) } == 0 {
        return Err(unknown());
    }
    for _ in 0..100 {
        if active(job)? == 0 {
            return Ok(());
        }
        thread::sleep(Duration::from_millis(50))
    }
    Err(unknown())
}

fn transition(db: &mut Connection, id: &str, from: &str, to: &str, extra: Value) -> Result<()> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    run::authorize_mutation(&tx, id)?;
    let count=tx.execute("UPDATE t_test_env_resource SET phase=?3,intent_json=json_patch(intent_json,?4),updated_utc=?5 WHERE run_id=?1 AND component='PDA' AND phase=?2 AND resource_key='host'",params![id,from,to,extra.to_string(),run::now()])?;
    if count != 1 {
        return Err(unknown());
    }
    tx.commit()?;
    Ok(())
}
pub(super) fn launch(
    db: &mut Connection,
    id: &str,
    plan: &Plan,
    jobs: &Jobs,
    held: &HeldFiles,
    cancel: &CancellationToken,
) -> Result<()> {
    let Some(p) = &plan.pda else { return Ok(()) };
    let dispatch = uuid::Uuid::new_v4().to_string();
    let job = create_job(&dispatch)?;
    transition(db, id, "Intent", "Binding", json!({"dispatchId":dispatch}))?;
    let mut child = p
        .command()
        .arg("launch")
        .arg(&p.npm)
        .arg(&p.root)
        .env("HOST", "127.0.0.1")
        .env("PORT", p.port.to_string())
        .env("NODE_ENV", "development")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| error("BuildFailed"))?;
    if unsafe { AssignProcessToJobObject(job.as_raw_handle(), child.as_raw_handle()) } == 0
        || !member(child.as_raw_handle(), &job).unwrap_or(false)
    {
        let _ = child.kill();
        let _ = child.wait();
        return Err(unknown());
    }
    jobs.lock().map_err(|_| unknown())?.insert(
        id.into(),
        ManagedJob {
            handle: job.try_clone().map_err(|_| unknown())?,
            shutdown: child.stdout.take(),
        },
    );
    transition(
        db,
        id,
        "Binding",
        "JobBound",
        json!({"launcherPid":child.id(),"launcherCreated":created(child.as_raw_handle())?.to_string()}),
    )?;
    let hashes = p.patch(db, id, plan, held, cancel)?;
    let check =
        std::net::TcpListener::bind(("127.0.0.1", p.port)).map_err(|_| error("PortOccupied"))?;
    if cancel.is_cancelled() {
        return Err(error("Cancelled"));
    }
    transition(
        db,
        id,
        "JobBound",
        "LaunchDispatched",
        json!({"fileHashes":hashes}),
    )?;
    drop(check);
    child
        .stdin
        .take()
        .ok_or_else(unknown)?
        .write_all(b"GO\n")
        .map_err(|_| error("BuildFailed"))?;
    let deadline = Instant::now() + Duration::from_secs(120);
    while Instant::now() < deadline {
        run::authorize_mutation(db, id)?;
        if child.try_wait().map_err(|_| unknown())?.is_some() {
            return Err(error("BuildFailed"));
        }
        let rows = listeners(&job)?;
        if let [(port, pid, time)] = rows.as_slice() {
            let base = format!("http://127.0.0.1:{port}/");
            let probe = tauri::async_runtime::block_on(async {
                let client = reqwest::Client::builder()
                    .no_proxy()
                    .redirect(reqwest::redirect::Policy::none())
                    .timeout(Duration::from_secs(3))
                    .build()
                    .map_err(|_| unknown())?;
                tokio::select! {_=cancel.cancelled()=>Err(error("Cancelled")),r=async{
                let reply=client.get(&base).send().await.map_err(|_|error("HostProbeFailed"))?;
                if reply.status()!=200||reply.headers().get("cache-control").and_then(|h|h.to_str().ok())!=Some("no-store"){return Err(error("HostProbeFailed"))}
                let mut response=reply;
                let mut bytes=Vec::new();
                while let Some(chunk)=response.chunk().await.map_err(|_|error("HostProbeFailed"))?{
                if bytes.len()+chunk.len()>1024*1024{return Err(error("HostProbeFailed"))}
                bytes.extend_from_slice(&chunk);
                }
                Ok(bytes)
                }=>r}
            });
            if probe.is_ok_and(|bytes| {
                String::from_utf8_lossy(&bytes).contains("id=\"app-box\"")
                    || String::from_utf8_lossy(&bytes).contains("id='app-box'")
            }) && listeners(&job)? == rows
            {
                let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
                run::authorize_mutation(&tx, id)?;
                let count=tx.execute("UPDATE t_test_env_resource SET host_pid=?3,host_created=?4,host_owner='created',local_port=?2,endpoint=?5,phase='Running',updated_utc=?6
 WHERE run_id=?1 AND component='PDA' AND resource_key='host' AND phase='LaunchDispatched' AND local_port=?7
 AND NOT EXISTS(SELECT 1 FROM t_test_env_resource WHERE local_port=?2 AND phase NOT IN ('Released','Detached') AND NOT(run_id=?1 AND component='PDA'))",
 params![id,port,pid,time,base,run::now(),p.port])?;
                if count != 1 {
                    return Err(error("ResourceBusy"));
                }
                tx.commit()?;
                return Ok(());
            }
        } else if !rows.is_empty() {
            return Err(unknown());
        }
        thread::sleep(Duration::from_millis(300));
    }
    Err(error("BuildFailed"))
}
pub(super) fn endpoint(db: &Connection, id: &str, jobs: &Jobs) -> Result<String> {
    let (base,port,pid,time):(String,u16,u32,i64)=db.query_row("SELECT endpoint,local_port,host_pid,host_created FROM t_test_env_resource WHERE run_id=?1 AND component='PDA' AND phase='Running'",[id],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)))?;
    let job = jobs
        .lock()
        .map_err(|_| unknown())?
        .get(id)
        .ok_or_else(unknown)?
        .handle
        .try_clone()
        .map_err(|_| unknown())?;
    if listeners(&job)? != [(port, pid, time)] || base != format!("http://127.0.0.1:{port}/") {
        return Err(error("HostExited"));
    }
    Ok(base)
}
pub(super) fn gone(meta: &Value, host: Option<(u32, i64)>) -> Result<bool> {
    let dispatch = meta["dispatchId"].as_str().ok_or_else(unknown)?;
    uuid::Uuid::parse_str(dispatch).map_err(|_| unknown())?;
    // Query only. A recovered run never gains termination rights from persisted PIDs.
    unsafe {
        let raw = OpenJobObjectW(JOB_OBJECT_QUERY, 0, job_name(dispatch).as_ptr());
        if !raw.is_null() {
            let job = OwnedHandle::from_raw_handle(raw);
            if active(&job)? != 0 {
                return Ok(false);
            }
        } else if GetLastError() != ERROR_FILE_NOT_FOUND {
            return Err(unknown());
        }
    }
    let launcher =
        u32::try_from(meta["launcherPid"].as_u64().ok_or_else(unknown)?).map_err(|_| unknown())?;
    let time = meta["launcherCreated"]
        .as_str()
        .and_then(super::preflight::filetime)
        .ok_or_else(unknown)?;
    for (pid, ticks) in [Some((launcher, time)), host].into_iter().flatten() {
        if let Some(h) = process(pid)? {
            if created(h.as_raw_handle())? == ticks {
                return Ok(false);
            }
        }
    }
    Ok(true)
}
pub(super) fn stop(db: &Connection, id: &str, jobs: &Jobs) -> Result<()> {
    db.execute("UPDATE t_test_env_resource SET phase='Detached',updated_utc=?2 WHERE run_id=?1 AND component='PdaBackend' AND phase='External'",params![id,run::now()])?;
    let row=db.query_row("SELECT phase,host_pid,host_created,intent_json FROM t_test_env_resource WHERE run_id=?1 AND component='PDA' AND phase!='Released'",[id],|r|Ok((r.get::<_,String>(0)?,r.get::<_,Option<u32>>(1)?,r.get::<_,Option<i64>>(2)?,r.get::<_,String>(3)?))).optional()?;
    let Some((phase, pid, time, intent)) = row else {
        return Ok(());
    };
    let current = {
        let mut map = jobs.lock().map_err(|_| unknown())?;
        map.get_mut(id)
            .map(|entry| {
                drop(entry.shutdown.take());
                entry.handle.try_clone().map_err(|_| unknown())
            })
            .transpose()?
    };
    if let Some(job) = current {
        let deadline = Instant::now() + Duration::from_secs(2);
        while active(&job)? != 0 && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(50))
        }
        terminate(&job)?;
        if !listeners(&job)?.is_empty() {
            return Err(unknown());
        }
    } else if matches!(phase.as_str(), "LaunchDispatched" | "Running") {
        let meta = serde_json::from_str(&intent).map_err(|_| unknown())?;
        if !gone(&meta, pid.zip(time))? {
            return Err(unknown());
        }
    }
    jobs.lock().map_err(|_| unknown())?.remove(id);
    db.execute("UPDATE t_test_env_resource SET phase='Released',updated_utc=?2 WHERE run_id=?1 AND component='PDA'",params![id,run::now()])?;
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;

    fn test_helper() -> &'static Path {
        static HELPER: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
        HELPER
            .get_or_init(|| {
                let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
                let directory = std::env::temp_dir()
                    .join(format!("SmomPublish-pda-test-{}", std::process::id()));
                fs::create_dir_all(&directory).unwrap();
                let helper = directory.join("pda.cjs");
                fs::copy(manifest.join("resources/test_environment/pda.cjs"), &helper).unwrap();
                fs::copy(
                    manifest
                        .parent()
                        .unwrap()
                        .join("node_modules/@babel/parser/lib/index.js"),
                    directory.join("babel-parser.cjs"),
                )
                .unwrap();
                helper
            })
            .as_path()
    }

    #[test]
    fn phase4_job_mutations_port_drift_stop_and_restore() {
        use super::super::config_profile::Login;
        let id = uuid::Uuid::new_v4().to_string();
        let root = std::env::temp_dir().join(format!("SMOM-PDA-{id}"));
        fs::create_dir(&root).unwrap();
        let root = dunce::canonicalize(root).unwrap();
        let entry = r#"<script>import login from "@/assets/js/devLogin.js"; login()</script>"#;
        let originals=[
            "const merge=require('webpack-merge'),baseWebpackConfig=require('./webpack.base.conf');const devWebpackConfig=merge(baseWebpackConfig,{devServer:{host:process.env.HOST||'localhost',port:process.env.PORT||9000,open:config.dev.autoOpenBrowser,proxy:{'/api/*':{target:'http://localhost:1/',changeOrigin:true}}}});module.exports=new Promise(resolve=>resolve(devWebpackConfig))",
            "export default function login(){if(window.cordova){}else{Vue.prototype.$axiosApi.login('user','original')}}",
            r#"{"scripts":{"dev":"webpack-dev-server --inline --progress --config build/webpack.dev.conf.js"},"devDependencies":{"webpack-dev-server":"2"}}"#,
            entry,entry,"module.exports={dev:{autoOpenBrowser:false,port:9000}}",
            "let webpackConfig={resolve:{alias:{'@':resolve('src')}}};module.exports=vuxLoader.merge(webpackConfig,{})"
        ];
        for (path, text) in INPUTS.iter().zip(originals) {
            let file = root.join(path);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, text).unwrap();
        }
        let cli = root.join("fixture.cjs");
        fs::write(&cli,r#"const fs=require('fs');
if(!fs.readFileSync('build/webpack.dev.conf.js','utf8').includes('no-store') ||
   !fs.readFileSync('src/assets/js/devLogin.js','utf8').includes('synthetic-pda-value'))process.exit(2);
process.stdin.resume();process.stdin.on('end',()=>process.exit(0));
require('http').createServer((req,res)=>{res.setHeader('cache-control','no-store');res.end('<div id="app-box"></div>')}).listen(0,process.env.HOST)"#).unwrap();
        let reservation = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = reservation.local_addr().unwrap().port();
        let mut p = PdaPlan {
            root: root.clone(),
            node: executable("node.exe").unwrap(),
            npm: cli,
            helper: test_helper().to_path_buf(),
            hashes: vec![],
            api: "http://localhost:1102/".into(),
            route: "/#/home/homepage".into(),
            port,
        };
        let manifest = root.join("package.json");
        let runtime = originals[2].replace("devDependencies", "dependencies");
        fs::write(&manifest, &runtime).unwrap();
        assert!(p.read().is_ok());
        fs::write(&manifest, runtime.replace("webpack-dev-server\"","other\"")).unwrap();
        assert!(p.read().is_err());
        fs::write(&manifest, originals[2]).unwrap();
        let (hashes, input) = p.read().unwrap();
        p.hashes = hashes;
        let token = CancellationToken::new();
        p.transform(input, &token).unwrap();
        let files = p.files();
        let before = files
            .iter()
            .map(|f| mutation::snapshot_file(f).unwrap())
            .collect::<Vec<_>>();
        let key = format!("SmomPublish-fixture/{id}");
        let plan = Plan {
            hosts: vec![],
            msbuild: None,
            pda: Some(p),
            pda_external: None,
            web_login: None,
            pda_login: Some(Login {
                alias: "A".into(),
                username: "test".into(),
                expected_org: "9999".into(),
                credential_ref: key.clone(),
                browser: "fixture".into(),
            }),
            resources: vec![],
            runtime_scopes: vec![],
            build_scopes: vec![],
            databases: vec![],
            external: None,
        };
        let mut db = Connection::open_in_memory().unwrap();
        crate::workspace::initialize(&mut db).unwrap();
        super::super::store::migrate(&mut db).unwrap();
        let tx = db.transaction().unwrap();
        tx.execute("INSERT INTO t_test_env_run(id,request_id,request_hash,profile_id,revision,snapshot_json,status,stage,cleanup,created_utc,updated_utc)
            VALUES(?1,?1,'fixture','fixture',1,'{}','Starting','Start','Pending','fixture','fixture')",[&id]).unwrap();
        tx.execute("INSERT INTO t_test_env_resource(id,run_id,component,resource_key,phase,vs_owner,host_owner,intent_json,local_port,updated_utc)
            VALUES(?1,?1,'PDA','host','Intent','none','planned','{}',?2,'fixture')",params![id,port]).unwrap();
        crate::workspace::acquire_test(
            &tx,
            "fixture",
            &id,
            &[crate::workspace::Scope {
                path: format!("component:PDA|{}", root.display()),
                access: "write".into(),
            }],
        )
        .unwrap();
        tx.commit().unwrap();
        let jobs = Jobs::default();
        let held = HeldFiles::default();
        drop(reservation);
        credentials::write(&key, b"synthetic-pda-value").unwrap();
        let outcome = launch(&mut db, &id, &plan, &jobs, &held, &token);
        credentials::delete(&key).unwrap();
        let actual = endpoint(&db, &id, &jobs);
        stop(&db, &id, &jobs).unwrap();
        stop(&db, &id, &jobs).unwrap();
        assert!(!run::pending_resources(&db, &id).unwrap());
        held.lock().unwrap().remove(&id);
        mutation::restore_run(&mut db, &id).unwrap();
        let after = files
            .iter()
            .map(|f| mutation::snapshot_file(f).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(before, after);
        fs::remove_dir_all(&root).unwrap();
        outcome.unwrap();
        assert!(actual.unwrap().starts_with("http://127.0.0.1:"));
        assert_eq!(
            db.query_row(
                "SELECT count(*) FROM t_test_env_mutation WHERE phase='Restored'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
            2
        );
    }
    #[test]
    fn phase4_job_bound_before_grant() {
        let job = create_job(&uuid::Uuid::new_v4().to_string()).unwrap();
        let mut child = Command::new(executable("node.exe").unwrap())
            .args(["-e", "process.stdin.resume();setInterval(()=>{},1000)"])
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        assert_ne!(
            unsafe { AssignProcessToJobObject(job.as_raw_handle(), child.as_raw_handle()) },
            0
        );
        assert!(member(child.as_raw_handle(), &job).unwrap());
        assert_eq!(active(&job).unwrap(), 1);
        assert!(listeners(&job).unwrap().is_empty());
        terminate(&job).unwrap();
        terminate(&job).unwrap();
        assert!(!child.wait().unwrap().success());
    }
    #[test]
    fn phase5_recovery_launcher_crash_windows() {
        const KEY: &str = "SMOM_PHASE5_JOB";
        if let Some(dir) = std::env::var_os(KEY) {
            let root = std::path::PathBuf::from(dir);
            let stage = std::env::var("SMOM_PHASE5_STAGE").unwrap();
            let dispatch = uuid::Uuid::new_v4().to_string();
            let job = create_job(&dispatch).unwrap();
            let mut child = Command::new(executable("node.exe").unwrap())
                .arg(test_helper())
                .arg("launch")
                .arg(root.join("fixture.cjs"))
                .arg(&root)
                .stdout(Stdio::piped())
                .stdin(Stdio::piped())
                .spawn()
                .unwrap();
            let meta = json!({"launcherPid":child.id(),"launcherCreated":created(child.as_raw_handle()).unwrap().to_string(),"dispatchId":dispatch});
            fs::write(root.join("identity"), meta.to_string()).unwrap();
            if stage != "before" {
                assert_ne!(
                    unsafe { AssignProcessToJobObject(job.as_raw_handle(), child.as_raw_handle()) },
                    0
                );
                assert!(member(child.as_raw_handle(), &job).unwrap());
            }
            if stage == "go" {
                child.stdin.take().unwrap().write_all(b"GO\n").unwrap();
                for _ in 0..100 {
                    if !listeners(&job).unwrap().is_empty() {
                        break;
                    }
                    thread::sleep(Duration::from_millis(50));
                }
                let rows = listeners(&job).unwrap();
                assert_eq!(rows.len(), 1);
                fs::write(
                    root.join("host"),
                    serde_json::to_vec(&(rows[0].1, rows[0].2)).unwrap(),
                )
                .unwrap();
            }
            std::process::exit(73);
        }
        for stage in ["before", "bound", "go"] {
            let root = std::env::temp_dir().join(format!("phase5-job-{}", uuid::Uuid::new_v4()));
            fs::create_dir(&root).unwrap();
            fs::write(
                root.join("fixture.cjs"),
                "require('net').createServer().listen(0,'127.0.0.1')",
            )
            .unwrap();
            let status = Command::new(std::env::current_exe().unwrap())
                .arg("phase5_recovery_launcher_crash_windows")
                .env(KEY, &root)
                .env("SMOM_PHASE5_STAGE", stage)
                .status()
                .unwrap();
            assert_eq!(status.code(), Some(73));
            let meta = serde_json::from_slice(&fs::read(root.join("identity")).unwrap()).unwrap();
            let host = fs::read(root.join("host"))
                .ok()
                .map(|v| serde_json::from_slice(&v).unwrap());
            assert_eq!(host.is_some(), stage == "go");
            for _ in 0..100 {
                if gone(&meta, host).unwrap_or(false) {
                    break;
                }
                thread::sleep(Duration::from_millis(50));
            }
            assert!(gone(&meta, host).unwrap(), "{stage}");
            fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn phase4_job_child_listener_requires_go_and_dies_with_job() {
        let node = executable("node.exe").unwrap();
        let helper = test_helper();
        let root = std::env::temp_dir().join(format!("SMOM 合成 {}", uuid::Uuid::new_v4()));
        fs::create_dir(&root).unwrap();
        let script = root.join("fixture.cjs");
        fs::write(&script,"process.stdin.resume();process.stdin.on('end',()=>process.exit(0));require('net').createServer().listen(0,'127.0.0.1',()=>require('fs').writeFileSync('started',String(process.pid)))").unwrap();
        for (grant, graceful) in [("NO\n", false), ("GO\n", true), ("GO\n", false)] {
            let dispatch = uuid::Uuid::new_v4().to_string();
            let job = create_job(&dispatch).unwrap();
            let mut child = Command::new(&node)
                .arg(&helper)
                .arg("launch")
                .arg(&script)
                .arg(&root)
                .stdout(Stdio::piped())
                .stdin(Stdio::piped())
                .spawn()
                .unwrap();
            assert_ne!(
                unsafe { AssignProcessToJobObject(job.as_raw_handle(), child.as_raw_handle()) },
                0
            );
            assert!(!root.join("started").exists());
            child
                .stdin
                .take()
                .unwrap()
                .write_all(grant.as_bytes())
                .unwrap();
            if grant == "NO\n" {
                assert_eq!(child.wait().unwrap().code(), Some(2));
                assert!(!root.join("started").exists());
                continue;
            }
            for _ in 0..100 {
                if fs::metadata(root.join("started")).is_ok_and(|m| m.len() > 0) {
                    break;
                }
                thread::sleep(Duration::from_millis(50))
            }
            let pid = fs::read_to_string(root.join("started"))
                .unwrap()
                .parse::<u32>()
                .unwrap();
            let rows = listeners(&job).unwrap();
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].1, pid);
            let meta = json!({"launcherPid":child.id(),"launcherCreated":created(child.as_raw_handle()).unwrap().to_string(),"dispatchId":dispatch});
            assert!(!gone(&meta, None).unwrap());
            if graceful {
                drop(child.stdout.take());
                for _ in 0..70 {
                    if active(&job).unwrap() == 0 {
                        break;
                    }
                    thread::sleep(Duration::from_millis(50));
                }
                assert_eq!(active(&job).unwrap(), 0);
            }
            drop(job);
            child.wait().unwrap();
            drop(child);
            for _ in 0..100 {
                if gone(&meta, Some((pid, rows[0].2))).unwrap() {
                    break;
                }
                thread::sleep(Duration::from_millis(50))
            }
            assert!(gone(&meta, Some((pid, rows[0].2))).unwrap());
            fs::remove_file(root.join("started")).unwrap();
        }
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn phase4_pda_files_closed_routes() {
        assert_eq!(INPUTS[1], "src/assets/js/devLogin.js");
        let helper = test_helper();
        assert!(Command::new(executable("node.exe").unwrap())
            .arg(helper)
            .arg("--self-test")
            .status()
            .unwrap()
            .success())
    }
}
