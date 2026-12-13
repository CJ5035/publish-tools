#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn phase5_gate_registration_fences_old_scan() {
        let c = Coordinator::default();
        let permit = c.enter(false, None).unwrap();
        let (r, new) = c.lock().begin(Intent::Exit(0)).unwrap();
        assert!(new);
        assert!(c.enter(false, None).is_err());
        assert!(!c.lock().stable(&r));
        drop(permit);
        assert!(!c.lock().stable(&r));
        let now = c.snapshot();
        assert!(c.lock().stable(&now));
        let cleanup = c.enter(true, Some(&r.epoch)).unwrap();
        drop(cleanup);
        assert!(!c.lock().stable(&now));
    }

    #[test]
    fn phase5_exit_epoch_and_finalization() {
        let c = Coordinator::default();
        let tasks: Vec<_> = (0..12)
            .map(|_| {
                let c = c.clone();
                std::thread::spawn(move || c.lock().begin(Intent::Exit(0)).unwrap().1)
            })
            .collect();
        assert_eq!(
            tasks
                .into_iter()
                .map(|h| h.join().unwrap() as usize)
                .sum::<usize>(),
            1
        );
        let old = c.snapshot();
        assert!(c.lock().begin(Intent::Exit(1)).is_err());
        assert!(c.lock().begin(Intent::Update("1".into())).is_err());
        c.lock().cancel(&old.epoch).unwrap();
        let (new, _) = c.lock().begin(Intent::Exit(0)).unwrap();
        assert!(new.revision > old.revision);
        assert!(!c.lock().stable(&old));
        assert!(c.lock().cancel(&old.epoch).is_err());
        assert!(c.enter(true, Some(&old.epoch)).is_err());
        c.lock().transition(Phase::Finalizing);
        assert!(c.enter(true, None).is_err());
        assert!(c.lock().cancel(&new.epoch).is_err());
        assert!(!c.allows_exit(Some(0)));
        c.lock().transition(Phase::Exiting);
        assert!(!c.allows_exit(Some(1)));
        assert!(c.allows_exit(Some(0)));
    }
}
use crate::{
    mcp::{manager, queue},
    test_environment::TestEnvironmentManager,
    workspace::WorkspaceManager,
};
use serde::Serialize;
use std::{
    sync::{Arc, Mutex, MutexGuard, OnceLock},
    time::Duration,
};
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_updater::Update;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub enum Phase {
    #[default]
    Running,
    ShuttingDown,
    Blocked,
    Finalizing,
    Exiting,
}

#[derive(Clone, PartialEq)]
enum Intent {
    Exit(i32),
    Update(String),
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Dispatch {
    pub kind: String,
    pub id: String,
    pub state: String,
    pub cancel_requested: bool,
}
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Run {
    pub run_id: String,
    pub status: String,
    pub stage: String,
    pub cleanup: String,
    pub attention_code: Option<String>,
}
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Operation {
    pub operation_id: String,
    pub owner_kind: String,
    pub owner_ref: String,
    pub steps: usize,
    pub state: String,
    pub paths: Vec<String>,
}
#[derive(Clone, Serialize)]
struct Blocker {
    code: String,
    reference: String,
    message: String,
}
#[derive(Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ShutdownReport {
    pub(crate) epoch: String,
    revision: u64,
    phase: Phase,
    intent: Option<&'static str>,
    pub runs: Vec<Run>,
    dispatches: Vec<Dispatch>,
    pub operations: Vec<Operation>,
    blockers: Vec<Blocker>,
    queued_jobs: usize,
    can_cancel: bool,
}
impl ShutdownReport {
    pub fn block(&mut self, code: &str, reference: &str, message: &str) {
        self.blockers.push(Blocker {
            code: code.into(),
            reference: reference.into(),
            message: message.into(),
        });
    }
    fn clear(&self) -> bool {
        self.runs.is_empty()
            && self.dispatches.is_empty()
            && self.operations.is_empty()
            && self.blockers.is_empty()
    }
}
// The verified bytes and Arc<Update> move together into this one-shot handoff.
struct Package {
    version: String,
    install: Box<dyn FnOnce() -> Result<(), String> + Send>,
}

#[derive(Default)]
struct State {
    report: ShutdownReport,
    intent: Option<Intent>,
    registering: usize,
    download: Option<Download>,
    package: Option<Package>,
    startup_error: Option<String>,
    stopping: bool,
}
impl State {
    fn transition(&mut self, phase: Phase) {
        self.report.phase = phase;
        self.report.can_cancel =
            matches!(phase, Phase::ShuttingDown | Phase::Blocked) && !self.stopping;
        self.report.revision += 1;
    }
    fn begin(&mut self, intent: Intent) -> Result<(ShutdownReport, bool), String> {
        if let Some(old) = &self.intent {
            if old == &intent {
                return Ok((self.report.clone(), false));
            }
            return Err(format!(
                "ShutdownInProgress: {}",
                self.report.intent.unwrap_or_default()
            ));
        }
        if let Some(d) = self.download.take() {
            d.cancel.cancel();
        }
        self.report.epoch = Uuid::new_v4().to_string();
        self.report.intent = Some(match intent {
            Intent::Exit(_) => "exit",
            Intent::Update(_) => "update",
        });
        self.intent = Some(intent);
        self.transition(Phase::ShuttingDown);
        Ok((self.report.clone(), true))
    }
    fn commit_scan(&mut self, mut scan: ShutdownReport) -> Option<ShutdownReport> {
        // A failed stop/recovery itself changes revision. Its failure can
        // block this epoch, but only a stable scan can authorize exit.
        if self.report.epoch != scan.epoch || self.report.phase != Phase::ShuttingDown {
            return None;
        }
        if scan.blockers.is_empty() && !self.stable(&scan) {
            return None;
        }
        scan.revision = self.report.revision;
        let next = if scan.clear() {
            Phase::Finalizing
        } else if !scan.blockers.is_empty() {
            Phase::Blocked
        } else {
            Phase::ShuttingDown
        };
        self.report = scan;
        self.transition(next);
        Some(self.report.clone())
    }
    fn verified(&mut self, id: &str, package: Package) -> Option<ShutdownReport> {
        let d = self.take_download(id)?;
        if d.version != package.version || self.report.phase != Phase::Running {
            return None;
        }
        self.package = Some(package);
        self.begin(Intent::Update(d.version)).ok().map(|v| v.0)
    }
    fn handoff(&mut self) -> Option<(Intent, Option<Package>, ShutdownReport)> {
        if self.report.phase != Phase::Finalizing {
            return None;
        }
        let intent = self.intent.clone()?;
        self.transition(Phase::Exiting);
        Some((intent, self.package.take(), self.report.clone()))
    }
    fn stable(&self, scan: &ShutdownReport) -> bool {
        self.report.epoch == scan.epoch
            && self.report.revision == scan.revision
            && self.report.phase == Phase::ShuttingDown
            && self.registering == 0
    }
    fn cancel(&mut self, epoch: &str) -> Result<ShutdownReport, String> {
        if self.report.epoch != epoch || !self.report.can_cancel {
            return Err("ShutdownStale".into());
        }
        self.intent = None;
        self.package = None;
        self.report = ShutdownReport {
            revision: self.report.revision,
            ..Default::default()
        };
        self.transition(Phase::Running);
        if let Some(code) = &self.startup_error {
            self.report
                .block(code, "", "启动恢复失败，新任务已暂停，请检查数据库");
        }
        Ok(self.report.clone())
    }
}

#[derive(Clone, Default)]
pub struct Coordinator(Arc<Mutex<State>>);
static GLOBAL: OnceLock<Coordinator> = OnceLock::new();
pub fn coordinator() -> Coordinator {
    GLOBAL.get_or_init(Coordinator::default).clone()
}
pub struct Permit(Coordinator);
impl Drop for Permit {
    fn drop(&mut self) {
        let mut state = self.0.lock();
        state.registering -= 1;
        state.report.revision += 1;
    }
}
pub fn running() -> bool {
    coordinator().lock().report.phase == Phase::Running
}
pub fn admit() -> Result<Permit, String> {
    coordinator().enter(false, None)
}
pub fn finishing() -> Result<Permit, String> {
    coordinator().enter(true, None)
}
pub(crate) fn stopping(epoch: &str) -> Result<Permit, String> {
    coordinator().enter(true, Some(epoch))
}
impl Coordinator {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }
    pub fn initialization_failed(&self, code: &str) {
        let mut s = self.lock();
        s.startup_error = Some(code.to_owned());
        s.report
            .block(code, "", "启动恢复失败，新任务已暂停，请检查数据库");
        s.report.revision += 1;
    }
    fn snapshot(&self) -> ShutdownReport {
        self.lock().report.clone()
    }
    fn enter(&self, finish: bool, epoch: Option<&str>) -> Result<Permit, String> {
        let mut state = self.lock();
        if !finish {
            if let Some(code) = &state.startup_error {
                return Err(code.clone());
            }
        }
        let r = &state.report;
        if epoch.is_some_and(|v| v != r.epoch || r.phase != Phase::ShuttingDown)
            || !(r.phase == Phase::Running
                || (finish && matches!(r.phase, Phase::ShuttingDown | Phase::Blocked)))
        {
            return Err("ShuttingDown".into());
        }
        state.registering += 1;
        state.report.revision += 1;
        Ok(Permit(self.clone()))
    }
    pub fn allows_exit(&self, code: Option<i32>) -> bool {
        let s = self.lock();
        s.report.phase == Phase::Exiting
            && matches!(s.intent,Some(Intent::Exit(c)) if Some(c)==code)
    }
}
fn emit(app: &AppHandle, r: &ShutdownReport) {
    let _ = app.emit("shutdown-progress", r);
}
fn show(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
    }
}
pub fn request_exit(app: &AppHandle, code: i32) -> Result<ShutdownReport, String> {
    if code == tauri::RESTART_EXIT_CODE {
        return Err("ReservedExitCode".into());
    }
    let result = coordinator().lock().begin(Intent::Exit(code));
    let (r, new) = result.inspect_err(|_| show(app))?;
    if new {
        launch(app, &r);
    }
    Ok(r)
}
#[tauri::command]
pub fn get_shutdown_status() -> ShutdownReport {
    coordinator().snapshot()
}
#[tauri::command]
pub fn cancel_shutdown(app: AppHandle, epoch: String) -> Result<ShutdownReport, String> {
    let r = coordinator().lock().cancel(&epoch)?;
    queue::resume();
    emit(&app, &r);
    Ok(r)
}
#[tauri::command]
pub fn retry_shutdown(app: AppHandle, epoch: String) -> Result<ShutdownReport, String> {
    let c = coordinator();
    let r = {
        let mut s = c.lock();
        if s.report.epoch != epoch || s.report.phase != Phase::Blocked || s.stopping {
            return Err("ShutdownStale".into());
        }
        if matches!(s.intent, Some(Intent::Update(_))) && s.package.is_none() {
            return Err("UpdateCheckRequired".into());
        }
        s.report.blockers.clear();
        s.transition(Phase::ShuttingDown);
        s.report.clone()
    };
    launch(&app, &r);
    Ok(r)
}

fn launch(app: &AppHandle, r: &ShutdownReport) {
    emit(app, r);
    let app = app.clone();
    let epoch = r.epoch.clone();
    tauri::async_runtime::spawn(async move {
        let c = coordinator();
        let mut shown = false;
        loop {
            let scan = {
                let s = c.lock();
                if s.report.epoch != epoch || s.report.phase != Phase::ShuttingDown {
                    return;
                }
                (s.registering == 0).then(|| s.report.clone())
            };
            if let Some(mut scan) = scan {
                scan.runs.clear();
                scan.operations.clear();
                scan.dispatches.clear();
                scan.blockers.clear();
                let handle = app.clone();
                let before = scan.clone();
                let scan = tauri::async_runtime::spawn_blocking(move || {
                    handle
                        .state::<TestEnvironmentManager>()
                        .prepare_shutdown(&handle, &mut scan);
                    match queue::snapshot(&handle) {
                        Ok((items, count)) => {
                            for item in &items {
                                if item.state == "unknown" {
                                    scan.block(
                                        "DispatchUnknown",
                                        &item.id,
                                        "等待原执行回执或终态提交",
                                    )
                                }
                            }
                            scan.dispatches = items;
                            scan.queued_jobs = count;
                        }
                        Err(_) => scan.block("PublishUnavailable", "", "无法核对发布状态"),
                    }
                    if handle
                        .state::<WorkspaceManager>()
                        .inspect_shutdown(&mut scan)
                        .is_err()
                    {
                        scan.block("WorkspaceUnavailable", "", "无法核对工作区租约");
                    }
                    scan
                })
                .await
                .unwrap_or_else(|_| {
                    let mut r = before;
                    r.block("ScanFailed", "", "请重新核对");
                    r
                });
                let report = c.lock().commit_scan(scan);
                if let Some(r) = report {
                    emit(&app, &r);
                    if r.phase == Phase::Finalizing {
                        finalize(&app, &c).await;
                        return;
                    }
                    if !shown {
                        show(&app);
                        shown = true;
                    }
                    if r.phase == Phase::Blocked {
                        return;
                    }
                }
            } else if !shown {
                show(&app);
                shown = true;
            }
            tokio::time::sleep(Duration::from_millis(300)).await;
        }
    });
}

async fn finalize(app: &AppHandle, c: &Coordinator) {
    // A timeout changes the report only. Keep ownership of both stop receipts.
    let stop = async {
        queue::stop().await?;
        manager::stop().await
    };
    tokio::pin!(stop);
    let error = match tokio::time::timeout(Duration::from_secs(10), &mut stop).await {
        Ok(Ok(())) => None,
        Ok(Err(_)) => Some("ServiceStopFailed"),
        Err(_) => {
            let r = {
                let mut s = c.lock();
                s.stopping = true;
                s.report
                    .block("ServiceStopTimeout", "", "等待后台服务停止回执");
                s.transition(Phase::Blocked);
                s.report.clone()
            };
            emit(app, &r);
            show(app);
            let _ = stop.await;
            Some("ServiceStopTimeout")
        }
    };
    let reason = if let Some(code) = error {
        code
    } else {
        let Some((intent, package, r)) = c.lock().handoff() else {
            return;
        };
        emit(app, &r);
        match (intent, package) {
            (Intent::Exit(code), None) => {
                app.exit(code);
                return;
            }
            (Intent::Update(version), Some(package)) if package.version == version => {
                if (package.install)().is_ok() {
                    return;
                }
            }
            _ => {}
        }
        "UpdateCheckRequired"
    };
    manager::init(app);
    queue::start(app.clone());
    let r = {
        let mut s = c.lock();
        s.stopping = false;
        s.report.blockers.clear();
        s.report.block(
            reason,
            "",
            if reason == "UpdateCheckRequired" {
                "安装未移交，请取消退出后重新检查更新"
            } else {
                "后台服务停止未确认，请重新核对"
            },
        );
        s.transition(Phase::Blocked);
        s.report.clone()
    };
    emit(app, &r);
    show(app);
}
struct Download {
    id: String,
    rid: u32,
    webview: String,
    version: String,
    cancel: CancellationToken,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadId {
    download_id: String,
}

impl State {
    fn reserve(
        &mut self,
        rid: u32,
        webview: &str,
        version: &str,
    ) -> Result<(DownloadId, Option<CancellationToken>), String> {
        if self.report.phase != Phase::Running {
            return Err("ShuttingDown".into());
        }
        if let Some(d) = &self.download {
            if d.rid == rid && d.webview == webview && d.version == version {
                return Ok((
                    DownloadId {
                        download_id: d.id.clone(),
                    },
                    None,
                ));
            }
            return Err(format!("UpdateInProgress: {}", d.version));
        }
        let id = Uuid::new_v4().to_string();
        let cancel = CancellationToken::new();
        self.download = Some(Download {
            id: id.clone(),
            rid,
            webview: webview.into(),
            version: version.into(),
            cancel: cancel.clone(),
        });
        Ok((DownloadId { download_id: id }, Some(cancel)))
    }
    fn take_download(&mut self, id: &str) -> Option<Download> {
        self.download.take_if(|d| d.id == id)
    }
}
#[tauri::command]
pub fn prepare_update(
    webview: tauri::Webview,
    rid: u32,
    version: String,
) -> Result<DownloadId, String> {
    let update = webview
        .resources_table()
        .get::<Update>(rid)
        .map_err(|_| "UpdateUnavailable")?;
    if version != update.version {
        return Err("UpdateVersionMismatch".into());
    }
    let c = coordinator();
    let permit = admit()?;
    let (result, token) = c.lock().reserve(rid, webview.label(), &version)?;
    let Some(cancel) = token else {
        return Ok(result);
    };
    let id = result.download_id.clone();
    let app = webview.app_handle().clone();
    tauri::async_runtime::spawn(async move {
        let _permit = permit;
        let sent = std::sync::atomic::AtomicU64::new(0);
        let progress = |stage: &str, total: Option<u64>| {
            let _=app.emit("update-progress",serde_json::json!({"downloadId":id,"stage":stage,"bytes":sent.load(std::sync::atomic::Ordering::Relaxed),"total":total}));
        };
        let result = tokio::select! {
            _=cancel.cancelled()=>None,
            result=update.download(|n,total|{sent.fetch_add(n as u64,std::sync::atomic::Ordering::Relaxed);progress("Downloading",total)},||progress("Verifying",None))=>Some(result)
        };
        let report = {
            let mut s = c.lock();
            match result {
                Some(Ok(bytes)) => s.verified(
                    &id,
                    Package {
                        version: update.version.clone(),
                        install: Box::new(move || {
                            update
                                .install(bytes)
                                .map_err(|_| "UpdateCheckRequired".to_owned())
                        }),
                    },
                ),
                _ => {
                    s.take_download(&id);
                    None
                }
            }
        };
        if let Some(r) = report {
            progress("Verified", None);
            launch(&app, &r)
        } else {
            progress(
                if cancel.is_cancelled() {
                    "Canceled"
                } else {
                    "Failed"
                },
                None,
            )
        }
    });
    Ok(result)
}

#[test]
fn phase5_update_duplicate_cancel_and_late_signature() {
    let mut s = State::default();
    let (first, token) = s.reserve(1, "main", "2").unwrap();
    let (same, second) = s.reserve(1, "main", "2").unwrap();
    assert_eq!(first.download_id, same.download_id);
    assert!(second.is_none() && s.reserve(2, "main", "2").is_err());
    let (r, _) = s.begin(Intent::Exit(0)).unwrap();
    assert!(token.unwrap().is_cancelled());
    s.cancel(&r.epoch).unwrap();
    let (new, _) = s.reserve(2, "main", "2").unwrap();
    assert!(s.take_download(&first.download_id).is_none());
    assert!(s.take_download(&new.download_id).is_some());
    assert!(s.take_download(&new.download_id).is_none());
    assert_eq!(s.report.phase, Phase::Running);
}

#[test]
fn phase5_update_only_current_verified_package_can_be_handed_off() {
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let package = || {
        let calls = calls.clone();
        Package {
            version: "2".into(),
            install: Box::new(move || {
                calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                Err("UpdateCheckRequired".into())
            }),
        }
    };
    let mut s = State::default();
    let id = s.reserve(7, "main", "2").unwrap().0.download_id;
    let r = s.verified(&id, package()).unwrap();
    assert!(s.begin(Intent::Exit(0)).is_err());
    assert!(s.handoff().is_none());
    s.cancel(&r.epoch).unwrap();
    assert!(s.package.is_none());
    assert!(s.verified(&id, package()).is_none());

    let id = s.reserve(8, "main", "2").unwrap().0.download_id;
    let mut scan = s.verified(&id, package()).unwrap();
    scan.dispatches.push(Dispatch {
        kind: "job".into(),
        id: "7".into(),
        state: "running".into(),
        cancel_requested: true,
    });
    let mut scan = s.commit_scan(scan).unwrap();
    assert!(s.handoff().is_none());
    scan.dispatches.clear();
    scan.block("RestoreConflict", "run", "保留现场");
    s.report.revision += 2;
    let blocked = s.commit_scan(scan).unwrap();
    assert_eq!(blocked.phase, Phase::Blocked);
    assert!(s.handoff().is_none());
    s.transition(Phase::ShuttingDown);
    let mut scan = s.report.clone();
    scan.blockers.clear();
    assert_eq!(s.commit_scan(scan).unwrap().phase, Phase::Finalizing);
    let (intent, package, _) = s.handoff().unwrap();
    assert!(matches!(intent,Intent::Update(v) if v=="2"));
    assert!((package.unwrap().install)().is_err());
    assert!(s.handoff().is_none());
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
}

#[test]
fn phase5_gate_stale_evidence_cannot_commit_or_overwrite_cancel() {
    let c = Coordinator::default();
    let (mut scan, _) = c.lock().begin(Intent::Exit(0)).unwrap();
    let permit = c.enter(true, None).unwrap();
    assert!(c.lock().commit_scan(scan.clone()).is_none());
    drop(permit);
    assert!(c.lock().commit_scan(scan.clone()).is_none());
    c.lock().cancel(&scan.epoch).unwrap();
    scan.block("StopFailed", "a", "停止失败");
    assert!(c.lock().commit_scan(scan).is_none());
    assert_eq!(c.snapshot().phase, Phase::Running);
    c.initialization_failed("WorkspaceUnavailable");
    assert!(c.enter(false, None).is_err());
    assert!(c.enter(true, None).is_ok());
}
