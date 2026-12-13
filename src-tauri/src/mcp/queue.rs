use crate::mcp::{bridge, db};
use serde_json::Value;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use tauri::{Emitter, Manager};
use tokio::sync::Notify;

const DEFAULT_ACTION_TIMEOUT_SECS: u64 = 3600;
const BUSY_RETRY_DELAY_SECS: u64 = 30;

#[derive(Default)]
struct QueueState {
    initialized: bool,
    frontend_session: Option<String>,
    unknown: bool,
    schedules: HashMap<i64, Schedule>,
    receipts: HashMap<(String, i64), bool>,
    queue: VecDeque<i64>,
    running_job_id: Option<i64>,
    cancel_requested: HashSet<i64>,
}

pub struct EnqueueRequest {
    pub action: String,
    pub source: String,
    pub appconfig_id: Option<i64>,
    pub project_id: Option<i64>,
    pub project_name: Option<String>,
    pub environment: Option<i64>,
    pub backup_id: Option<i64>,
}

static QUEUE_STATE: OnceLock<Mutex<QueueState>> = OnceLock::new();
static QUEUE_NOTIFY: OnceLock<Arc<Notify>> = OnceLock::new();
static FRONTEND_READY: AtomicBool = AtomicBool::new(false);
static READY_NOTIFY: OnceLock<Arc<Notify>> = OnceLock::new();

fn state() -> &'static Mutex<QueueState> {
    QUEUE_STATE.get_or_init(|| Mutex::new(QueueState::default()))
}

fn notifier() -> &'static Arc<Notify> {
    QUEUE_NOTIFY.get_or_init(|| Arc::new(Notify::new()))
}

fn ready_notifier() -> &'static Arc<Notify> {
    READY_NOTIFY.get_or_init(|| Arc::new(Notify::new()))
}

pub fn frontend_loading() {
    FRONTEND_READY.store(false, Ordering::Release);
}

/// 标记前端已完成 `"mcp-action"` 事件监听注册，允许队列开始派发任务
pub fn mark_frontend_ready() {
    FRONTEND_READY.store(true, Ordering::Release);
    ready_notifier().notify_waiters();
}

pub(crate) async fn wait_frontend_ready() {
    while !FRONTEND_READY.load(Ordering::Acquire) {
        let notified = ready_notifier().notified();
        if FRONTEND_READY.load(Ordering::Acquire) {
            break;
        }
        notified.await;
    }
}

type WorkerTask = Arc<tokio::sync::Mutex<tauri::async_runtime::JoinHandle<()>>>;
static WORKER: Mutex<Option<(tokio::sync::watch::Sender<bool>, WorkerTask)>> = Mutex::new(None);

fn schedule_table_exists(conn: &rusqlite::Connection) -> Result<bool, String> {
    conn
        .query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='t_publish_schedule')",[], |r|r.get::<_,bool>(0))
        .map_err(|e| e.to_string())
}

fn recover(conn: &rusqlite::Connection, q: &mut QueueState) -> Result<(), String> {
    if q.initialized {
        return Ok(());
    }
    db::ensure_publish_job_table(conn)?;
    db::mark_jobs_interrupted_on_startup(conn)?;
    // 新安装的计划表由前端建表，首次启动可能还不存在。
    if schedule_table_exists(conn)? {
        conn.execute("UPDATE t_publish_schedule SET status='failed', execute_time=datetime('now','localtime'),result_log='应用重启导致任务中断' WHERE status='executing'", []).map_err(|e|e.to_string())?;
    }
    for row in db::query_active_jobs(conn)? {
        if row["status"] == "queued" {
            if let Some(id) = row["id"].as_i64() {
                if !q.queue.contains(&id) {
                    q.queue.push_back(id);
                }
            }
        }
    }
    q.initialized = true;
    Ok(())
}

pub fn start(app: tauri::AppHandle) {
    let mut worker = WORKER.lock().unwrap();
    if worker.is_some() {
        return;
    }
    let (stop, rx) = tokio::sync::watch::channel(false);
    if let Err(err) =
        db::open_db(&app).and_then(|conn| recover(&conn, &mut state().lock().unwrap()))
    {
        eprintln!("发布队列恢复待重试: {err}");
    }
    let task = tauri::async_runtime::spawn(worker_loop(app, rx));
    *worker = Some((stop, Arc::new(tokio::sync::Mutex::new(task))));
}

pub fn resume() {
    notifier().notify_one();
}

pub async fn stop() -> Result<(), String> {
    let task = {
        let worker = WORKER.lock().unwrap();
        let Some((stop, task)) = worker.as_ref() else {
            return Ok(());
        };
        stop.send_replace(true);
        task.clone()
    };
    let mut handle = task.lock().await;
    if !WORKER
        .lock()
        .unwrap()
        .as_ref()
        .is_some_and(|(_, t)| Arc::ptr_eq(&task, t))
    {
        return Ok(());
    }
    // 超时丢弃等待方时仍由 WORKER 持有句柄，下一次可继续等待。
    let result = (&mut *handle).await.map_err(|e| e.to_string());
    *WORKER.lock().unwrap() = None;
    result
}

pub fn authorized(kind: &str, id: &str) -> bool {
    if id.starts_with('0') || !id.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    let Ok(id) = id.parse::<i64>() else {
        return false;
    };
    let q = state().lock().unwrap();
    match kind {
        "job" => {
            q.running_job_id == Some(id)
                && !q.unknown
                && !q.cancel_requested.contains(&id)
                && bridge::pending_job(id)
        }
        "schedule" => q
            .schedules
            .get(&id)
            .is_some_and(|s| !s.unknown && s.result.is_none()),
        _ => false,
    }
}

pub fn receipt(kind: &str, id: &str) -> Option<bool> {
    state()
        .lock()
        .ok()?
        .receipts
        .get(&(kind.to_owned(), id.parse().ok()?))
        .copied()
}

#[derive(Default)]
struct Schedule {
    unknown: bool,
    result: Option<(String, String)>,
}

#[tauri::command]
pub fn scheduler_ready(app: tauri::AppHandle, session_id: String) -> Result<(), String> {
    let _permit = crate::shutdown::finishing()?;
    let reloaded = {
        let mut q = state().lock().unwrap();
        let changed = q
            .frontend_session
            .as_ref()
            .is_some_and(|v| v != &session_id);
        register_frontend(&mut q, session_id);
        changed
    };
    if reloaded {
        app.state::<crate::workspace::WorkspaceManager>()
            .frontend_lost()?;
    }
    Ok(())
}

fn register_frontend(q: &mut QueueState, session_id: String) {
    if q.frontend_session.as_ref() == Some(&session_id) {
        return;
    }
    if q.frontend_session.replace(session_id).is_none() {
        return;
    }
    for active in q.schedules.values_mut() {
        active.unknown = true;
    }
    if q.running_job_id.is_some() {
        q.unknown = true;
    }
}

#[tauri::command]
pub fn create_publish_schedule(
    app: tauri::AppHandle,
    project_id: i64,
    project_name: String,
    environment: i64,
    appconfig_id: i64,
    publish_type: String,
    scheduled_time: String,
) -> Result<i64, String> {
    let _permit = crate::shutdown::admit()?;
    db::create_schedule(
        &db::open_db(&app)?,
        project_id,
        &project_name,
        environment,
        appconfig_id,
        &publish_type,
        &scheduled_time,
    )
}

fn claim(conn: &rusqlite::Connection, id: i64, expected: &str) -> Result<bool, String> {
    conn.execute(
        "UPDATE t_publish_schedule SET status='executing', execute_time=datetime('now','localtime')
        WHERE id=?1 AND status='pending' AND scheduled_time=?2
        AND datetime(scheduled_time)<=datetime('now','localtime')",
        rusqlite::params![id, expected],
    )
    .map(|n| n == 1)
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn claim_schedule(
    app: tauri::AppHandle,
    schedule_id: i64,
    expected_scheduled_time: String,
) -> Result<&'static str, String> {
    let Ok(_permit) = crate::shutdown::admit() else {
        return Ok("paused");
    };
    let conn = db::open_db(&app)?;
    let mut q = state().lock().unwrap();
    recover(&conn, &mut q)?;
    if q.schedules.contains_key(&schedule_id)
        || !claim(&conn, schedule_id, &expected_scheduled_time)?
    {
        return Ok("skipped");
    }
    q.schedules.insert(schedule_id, Schedule::default());
    Ok("claimed")
}

fn commit_schedule(
    conn: &mut rusqlite::Connection,
    id: i64,
    status: &str,
    log: &str,
) -> Result<(), String> {
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    tx.execute("UPDATE t_publish_schedule SET status=?2,execute_time=datetime('now','localtime'),result_log=?3
        WHERE id=?1 AND status='executing' AND ?2 IN ('completed','failed')",rusqlite::params![id,status,log]).map_err(|e|e.to_string())?;
    let matches:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM t_publish_schedule WHERE id=?1 AND status=?2 AND result_log=?3)",
        rusqlite::params![id,status,log],|r|r.get(0)).map_err(|e|e.to_string())?;
    if !matches {
        return Err(format!("计划 {id} 终态未确认"));
    }
    tx.commit().map_err(|e| e.to_string())
}

fn settle_schedule(
    app: &tauri::AppHandle,
    id: i64,
    result: Option<(String, String)>,
) -> Result<(), String> {
    {
        let mut q = state().lock().unwrap();
        let Some(active) = q.schedules.get_mut(&id) else {
            if let Some((status, _)) = result {
                if q.receipts.get(&("schedule".into(), id)) != Some(&(status == "completed")) {
                    return Err("计划回执与登记不匹配".into());
                }
            }
            return Ok(());
        };
        if let Some(result) = result {
            if result.0 != "completed" && result.0 != "failed" {
                return Err("非法计划结果".into());
            }
            if active.result.as_ref().is_some_and(|r| r != &result) {
                return Err("计划回执冲突".into());
            }
            active.result = Some(result);
            active.unknown = true;
        }
        let Some((status, log)) = &active.result else {
            return Ok(());
        };
        let success = status == "completed";
        commit_schedule(&mut db::open_db(app)?, id, status, log)?;
        q.receipts.insert(("schedule".into(), id), success);
        // 此时事务已提交，未结算的工作区租约继续阻止删除。
        q.schedules.remove(&id);
    }
    app.state::<crate::workspace::WorkspaceManager>()
        .settle_owner("schedule", &id.to_string());
    Ok(())
}

#[tauri::command]
pub fn confirm_schedule(
    app: tauri::AppHandle,
    schedule_id: i64,
    status: String,
    result_log: String,
) -> Result<(), String> {
    let _permit = crate::shutdown::finishing()?;
    settle_schedule(&app, schedule_id, Some((status, result_log)))
}

pub fn snapshot(app: &tauri::AppHandle) -> Result<(Vec<crate::shutdown::Dispatch>, usize), String> {
    let schedules = state()
        .lock()
        .unwrap()
        .schedules
        .keys()
        .copied()
        .collect::<Vec<_>>();
    for id in schedules {
        settle_schedule(app, id, None)?;
    }
    let conn = db::open_db(app)?;
    let q = state().lock().unwrap();
    inspect(&conn, &q)
}

fn inspect(
    conn: &rusqlite::Connection,
    q: &QueueState,
) -> Result<(Vec<crate::shutdown::Dispatch>, usize), String> {
    use crate::shutdown::Dispatch;
    let mut result = Vec::new();
    if let Some(id) = q.running_job_id {
        result.push(Dispatch {
            kind: "job".into(),
            id: id.to_string(),
            state: if q.unknown { "unknown" } else { "running" }.into(),
            cancel_requested: q.cancel_requested.contains(&id),
        });
    }
    for (id, active) in &q.schedules {
        result.push(Dispatch {
            kind: "schedule".into(),
            id: id.to_string(),
            state: if active.unknown {
                "unknown"
            } else {
                "executing"
            }
            .into(),
            cancel_requested: false,
        });
    }
    // 以内存登记覆盖认领前和结算后的短窗口，同时查持久状态，避免遗漏无主派发。
    let queued = conn
        .query_row(
            "SELECT COUNT(*) FROM t_publish_job WHERE status='queued'",
            [],
            |r| r.get(0),
        )
        .map_err(|e| e.to_string())?;
    let mut queries = vec![("job", "SELECT id FROM t_publish_job WHERE status='running'")];
    if schedule_table_exists(conn)? {
        queries.push((
            "schedule",
            "SELECT id FROM t_publish_schedule WHERE status='executing'",
        ));
    }
    for (kind, sql) in queries {
        let mut stmt = conn.prepare(sql).map_err(|e| e.to_string())?;
        let ids = stmt
            .query_map([], |r| r.get::<_, i64>(0))
            .map_err(|e| e.to_string())?;
        for id in ids {
            let id = id.map_err(|e| e.to_string())?.to_string();
            if !result
                .iter()
                .any(|entry| entry.kind == kind && entry.id == id)
            {
                result.push(Dispatch {
                    kind: kind.into(),
                    id,
                    state: "unknown".into(),
                    cancel_requested: false,
                });
            }
        }
    }
    Ok((result, queued))
}

pub(super) fn mark_unknown(id: i64) {
    let mut q = state().lock().unwrap();
    if q.running_job_id == Some(id) {
        q.unknown = true;
    }
}

/// 将发布或还原任务入队，立即返回 job_id 与排队位置
pub fn enqueue(app_handle: &tauri::AppHandle, req: EnqueueRequest) -> Result<Value, String> {
    let _permit = crate::shutdown::admit()?;
    let conn = db::open_db(app_handle)?;
    let mut guard = state().lock().unwrap();
    recover(&conn, &mut guard)?;
    db::ensure_publish_job_table(&conn)?;

    let job_id = db::insert_job(
        &conn,
        &db::NewPublishJob {
            action: &req.action,
            source: Some(&req.source),
            appconfig_id: req.appconfig_id,
            project_id: req.project_id,
            project_name: req.project_name.as_deref(),
            environment: req.environment,
            status: "queued",
            message: None,
            backup_id: req.backup_id,
        },
    )?;

    guard.queue.push_back(job_id);
    drop(guard);
    notifier().notify_one();

    let queue_ahead = db::count_queued_ahead(&conn, job_id)?;
    Ok(serde_json::json!({
        "job_id": job_id,
        "status": "queued",
        "action": req.action,
        "queue_ahead": queue_ahead,
        "appconfig_id": req.appconfig_id,
        "backup_id": req.backup_id,
        "project_id": req.project_id,
        "project_name": req.project_name,
        "environment": req.environment,
    }))
}

/// 查询当前队列活动任务快照
pub fn get_queue_snapshot(app_handle: &tauri::AppHandle) -> Result<Value, String> {
    let conn = db::open_db(app_handle)?;
    db::ensure_publish_job_table(&conn)?;
    let active_jobs = db::query_active_jobs(&conn)?;
    let (running_job_id, cancel_requested_ids) = state()
        .lock()
        .map(|g| {
            (
                g.running_job_id,
                g.cancel_requested.iter().copied().collect::<Vec<_>>(),
            )
        })
        .unwrap_or((None, Vec::new()));

    Ok(serde_json::json!({
        "running_job_id": running_job_id,
        "cancel_requested_ids": cancel_requested_ids,
        "count": active_jobs.len(),
        "jobs": active_jobs,
    }))
}

/// 取消指定任务：queued 直接数据库取消；running 仅标记 cancel_requested 并广播 mcp-action-stop
pub fn cancel(app_handle: &tauri::AppHandle, job_id: i64) -> Result<Value, String> {
    let _permit = crate::shutdown::finishing()?;
    let conn = db::open_db(app_handle)?;
    let mut q = state().lock().unwrap();
    let canceled = db::cancel_job(&conn, job_id, "任务已从队列取消")?;
    if canceled {
        q.queue.retain(|id| *id != job_id);
    }
    let job = db::query_job_by_id(&conn, job_id)?.ok_or("任务不存在")?;
    if job["status"] != "running" {
        return Ok(
            serde_json::json!({"job_id":job_id,"status":job["status"],"canceled":canceled,"job":job}),
        );
    }
    q.cancel_requested.insert(job_id);
    drop(q);
    let _ = app_handle.emit(
        "mcp-action-stop",
        serde_json::json!({"job_id":job_id,"reason":"cancel-requested"}),
    );
    Ok(
        serde_json::json!({"job_id":job_id,"status":"running","cancel_requested":true,"message":"已发送停止信号，等待当前任务安全收尾"}),
    )
}

fn dequeue(q: &mut QueueState) -> Option<i64> {
    let id = q.queue.pop_front()?;
    q.running_job_id = Some(id);
    q.unknown = false;
    Some(id)
}

fn next(app: &tauri::AppHandle) -> Result<Option<i64>, String> {
    let Ok(_permit) = crate::shutdown::admit() else {
        return Ok(None);
    };
    let mut q = state().lock().unwrap();
    if !q.initialized {
        recover(&db::open_db(app)?, &mut q)?;
    }
    Ok(dequeue(&mut q))
}

async fn wait_or_stop(
    stop: &mut tokio::sync::watch::Receiver<bool>,
    wait: impl std::future::Future<Output = ()>,
) -> bool {
    if *stop.borrow() {
        return true;
    }
    tokio::select! {biased; _=stop.changed()=>true, _=wait=>false}
}

async fn worker_loop(app: tauri::AppHandle, mut stop: tokio::sync::watch::Receiver<bool>) {
    while !*stop.borrow() {
        if wait_or_stop(&mut stop, wait_frontend_ready()).await {
            return;
        }
        let delay = match next(&app) {
            Ok(Some(id)) => {
                let retry = run_job(&app, id).await;
                {
                    let mut q = state().lock().unwrap();
                    q.running_job_id = None;
                    q.cancel_requested.remove(&id);
                    q.unknown = false;
                }
                if !retry {
                    continue;
                }
                BUSY_RETRY_DELAY_SECS
            }
            Ok(None) => {
                if wait_or_stop(&mut stop, notifier().notified()).await {
                    return;
                }
                continue;
            }
            Err(_) => 2,
        };
        if wait_or_stop(&mut stop, tokio::time::sleep(Duration::from_secs(delay))).await {
            return;
        }
    }
}

fn requeue(q: &mut QueueState, id: i64) {
    q.queue.retain(|n| *n != id);
    q.queue.push_front(id);
}

enum Claim {
    Running,
    Retry,
    Done,
}
fn claim_job(conn: &rusqlite::Connection, q: &mut QueueState, id: i64) -> Result<Claim, String> {
    match db::update_job_status(conn, id, "running", Some("正在执行")) {
        Ok(()) => Ok(Claim::Running),
        Err(err) => match db::query_job_by_id(conn, id)?
            .and_then(|row| row["status"].as_str().map(str::to_owned))
            .as_deref()
        {
            Some("queued") => {
                requeue(q, id);
                Ok(Claim::Retry)
            }
            Some("canceled" | "success" | "failed") => Ok(Claim::Done),
            _ => Err(err),
        },
    }
}

fn prepare(
    conn: &rusqlite::Connection,
    id: i64,
) -> Result<(String, Option<Value>, Option<Value>), String> {
    let job = db::query_job_by_id(conn, id)?.ok_or("任务不存在")?;
    let action = job["action"].as_str().ok_or("缺少动作")?.to_string();
    if action == "restoreBackup" {
        let backup =
            db::query_backup_by_id(conn, job["backup_id"].as_i64().ok_or("缺少 backup_id")?)?
                .ok_or("关联的备份记录不存在")?;
        Ok((action, None, Some(backup)))
    } else {
        let cfg = db::query_app_config_for_action_by_id(
            conn,
            job["appconfig_id"].as_i64().ok_or("缺少 appconfig_id")?,
        )?
        .ok_or("关联的应用配置不存在")?;
        Ok((action, Some(cfg), None))
    }
}

fn persist(
    conn: &rusqlite::Connection,
    q: &mut QueueState,
    id: i64,
    result: &bridge::ActionResult,
) -> Result<bool, String> {
    let status = if q.cancel_requested.contains(&id) {
        "canceled"
    } else if result.code == Some(bridge::CODE_PUBLISH_BUSY) && !result.success {
        "queued"
    } else if result.success {
        "success"
    } else {
        "failed"
    };
    db::update_job_status(conn, id, status, Some(&result.message))?;
    if status == "queued" {
        requeue(q, id);
    } else {
        q.receipts.insert(("job".into(), id), result.success);
    }
    Ok(status == "queued")
}

async fn run_job(app: &tauri::AppHandle, id: i64) -> bool {
    loop {
        match db::open_db(app).and_then(|conn| claim_job(&conn, &mut state().lock().unwrap(), id)) {
            Ok(Claim::Running) => break,
            Ok(Claim::Retry) => return true,
            Ok(Claim::Done) => return false,
            Err(_) => {
                mark_unknown(id);
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
        }
    }
    let result = match db::open_db(app).and_then(|conn| prepare(&conn, id)) {
        Ok((action, cfg, backup)) => {
            let canceled = {
                let mut q = state().lock().unwrap();
                q.unknown = false;
                q.cancel_requested.contains(&id)
            };
            if canceled {
                bridge::ActionResult {
                    success: false,
                    message: "任务在执行前已取消".into(),
                    code: None,
                }
            } else {
                bridge::dispatch(app, &action, cfg, backup, DEFAULT_ACTION_TIMEOUT_SECS, id).await
            }
        }
        Err(message) => bridge::ActionResult {
            success: false,
            message,
            code: None,
        },
    };
    loop {
        match db::open_db(app)
            .and_then(|conn| persist(&conn, &mut state().lock().unwrap(), id, &result))
        {
            Ok(true) => return true,
            Ok(false) => {
                app.state::<crate::workspace::WorkspaceManager>()
                    .settle_owner("job", &id.to_string());
                return false;
            }
            Err(_) => {
                mark_unknown(id);
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> (rusqlite::Connection, QueueState) {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        db::ensure_publish_job_table(&conn).unwrap();
        conn.execute_batch("INSERT INTO t_publish_job(id,action,status) VALUES(1,'publish','queued'),(2,'publish','queued'),(3,'publish','running');
        CREATE TABLE t_workspace_lease(owner_kind TEXT,owner_ref TEXT,owner_state TEXT);
        CREATE TABLE t_publish_schedule(id INTEGER PRIMARY KEY,status TEXT,scheduled_time TEXT,execute_time TEXT,result_log TEXT);
        INSERT INTO t_publish_schedule(id,status,scheduled_time) VALUES(1,'pending','2020-01-01'),(2,'executing','2020-01-01');").unwrap();
        let mut q = QueueState::default();
        recover(&conn, &mut q).unwrap();
        (conn, q)
    }

    #[test]
    fn phase5_queue_schedule_receipt_and_lease_gate_deletion() {
        let (mut conn, mut q) = fixture();
        register_frontend(&mut q, "first".into());
        assert!(claim(&conn, 1, "2020-01-01").unwrap());
        q.schedules.insert(1, Schedule::default());
        register_frontend(&mut q, "first".into());
        assert!(!q.schedules[&1].unknown);
        register_frontend(&mut q, "reload".into());
        assert!(q.schedules[&1].unknown);
        assert!(db::delete_schedule(&conn, 1).is_err());
        conn.execute_batch("INSERT INTO t_workspace_lease VALUES('schedule','1','Active')")
            .unwrap();
        commit_schedule(&mut conn, 1, "completed", "done").unwrap();
        commit_schedule(&mut conn, 1, "completed", "done").unwrap();
        assert!(commit_schedule(&mut conn, 1, "failed", "done").is_err());
        assert!(commit_schedule(&mut conn, 1, "completed", "different").is_err());
        assert!(db::delete_schedule(&conn, 1).is_err());
        conn.execute_batch("UPDATE t_workspace_lease SET owner_state='OutcomeUncertain'")
            .unwrap();
        assert!(db::delete_schedule(&conn, 1).is_err());
        conn.execute_batch("UPDATE t_workspace_lease SET owner_state='ReleasedConfirmed'")
            .unwrap();
        db::delete_schedule(&conn, 1).unwrap();
    }

    #[test]
    fn phase5_queue_snapshot_detects_orphans_and_storage_failures() {
        let (conn, q) = fixture();
        assert!(claim(&conn, 1, "2020-01-01").unwrap());
        db::update_job_status(&conn, 1, "running", None).unwrap();
        let (active, queued) = inspect(&conn, &q).unwrap();
        assert_eq!(queued, 1);
        assert_eq!(active.len(), 2);
        assert!(active.iter().all(|d| d.state == "unknown"));
        conn.execute_batch("DROP TABLE t_publish_job").unwrap();
        assert!(inspect(&conn, &q).is_err());
    }

    #[test]
    fn phase5_queue_cold_start_and_schedule_claim() {
        let (conn, mut q) = fixture();
        assert_eq!(
            db::query_job_by_id(&conn, 3).unwrap().unwrap()["status"],
            "interrupted"
        );
        assert_eq!(db::get_schedule_status(&conn, 2).unwrap(), "failed");
        db::update_schedule_time(&conn, 1, "2999-01-01").unwrap();
        assert!(!claim(&conn, 1, "2020-01-01").unwrap());
        assert!(!claim(&conn, 1, "2999-01-01").unwrap());
        db::update_schedule_time(&conn, 1, "2021-01-01").unwrap();
        assert!(claim(&conn, 1, "2021-01-01").unwrap());
        recover(&conn, &mut q).unwrap();
        assert!(!claim(&conn, 1, "2021-01-01").unwrap());
        assert!(db::cancel_schedule(&conn, 1).is_err());
        assert!(db::update_schedule_time(&conn, 1, "2022-01-01").is_err());
        assert!(db::delete_schedule(&conn, 1).is_err());
        assert_eq!(db::get_schedule_status(&conn, 1).unwrap(), "executing");
    }

    #[test]
    fn phase5_queue_busy_retry_and_cancellation() {
        let (conn, mut q) = fixture();
        assert_eq!(dequeue(&mut q), Some(1));
        assert_eq!(q.running_job_id, Some(1));
        assert!(matches!(claim_job(&conn, &mut q, 1), Ok(Claim::Running)));
        assert!(prepare(&conn, 1).is_err());
        assert!(!db::cancel_job(&conn, 1, "cancel").unwrap());
        let busy = bridge::ActionResult {
            success: false,
            message: "busy".into(),
            code: Some(bridge::CODE_PUBLISH_BUSY),
        };
        assert!(persist(&conn, &mut q, 1, &busy).unwrap());
        assert_eq!(q.queue, VecDeque::from([1, 2]));
        dequeue(&mut q);
        assert!(matches!(claim_job(&conn, &mut q, 1), Ok(Claim::Running)));
        q.cancel_requested.insert(1);
        assert!(!persist(&conn, &mut q, 1, &busy).unwrap());
        assert!(!persist(&conn, &mut q, 1, &busy).unwrap());
        assert!(db::update_job_status(&conn, 1, "failed", None).is_err());
        assert_eq!(
            db::query_job_by_id(&conn, 1).unwrap().unwrap()["status"],
            "canceled"
        );
        assert_eq!(dequeue(&mut q), Some(2));
        assert!(db::cancel_job(&conn, 2, "cancel").unwrap());
        assert!(matches!(claim_job(&conn, &mut q, 2), Ok(Claim::Done)));
        assert!(q.queue.is_empty());
    }

    #[test]
    fn phase5_queue_failed_claim_restores_head() {
        let (conn, mut q) = fixture();
        conn.execute_batch("CREATE TRIGGER reject BEFORE UPDATE ON t_publish_job BEGIN SELECT RAISE(ABORT,'busy'); END;").unwrap();
        dequeue(&mut q);
        assert!(matches!(claim_job(&conn, &mut q, 1), Ok(Claim::Retry)));
        assert_eq!(q.queue, VecDeque::from([1, 2]));
    }

    #[tokio::test]
    async fn phase5_queue_stop_interrupts_all_idle_waits() {
        let (tx, rx) = tokio::sync::watch::channel(false);
        let mut ready = rx.clone();
        let mut idle = rx.clone();
        let mut busy = rx;
        let unready = Notify::new();
        let empty = Notify::new();
        let waiting = async {
            tokio::join!(
                wait_or_stop(&mut ready, unready.notified()),
                wait_or_stop(&mut idle, empty.notified()),
                wait_or_stop(
                    &mut busy,
                    tokio::time::sleep(Duration::from_secs(BUSY_RETRY_DELAY_SECS))
                )
            )
        };
        let stop = async {
            tokio::task::yield_now().await;
            tx.send_replace(true);
        };
        let (result, _) = tokio::join!(tokio::time::timeout(Duration::from_secs(1), waiting), stop);
        assert_eq!(result.unwrap(), (true, true, true));
    }

    #[test]
    fn phase5_queue_registration_precedes_claim() {
        let (conn, mut q) = fixture();
        let barrier = std::sync::Barrier::new(2);
        let q = Mutex::new(&mut q);
        std::thread::scope(|scope| {
            let q = &q;
            let barrier = &barrier;
            let worker = scope.spawn(move || {
                let id = dequeue(&mut q.lock().unwrap()).unwrap();
                barrier.wait();
                barrier.wait();
                assert!(matches!(
                    claim_job(&conn, &mut q.lock().unwrap(), id),
                    Ok(Claim::Running)
                ));
            });
            barrier.wait();
            assert_eq!(q.lock().unwrap().running_job_id, Some(1));
            barrier.wait();
            worker.join().unwrap();
        });
    }

    #[tokio::test]
    async fn wait_frontend_ready_unblocks_after_mark_frontend_ready() {
        let handle = tokio::spawn(async {
            wait_frontend_ready().await;
        });
        tokio::task::yield_now().await;
        mark_frontend_ready();
        tokio::time::timeout(Duration::from_secs(1), handle)
            .await
            .expect("wait_frontend_ready timed out")
            .expect("task panicked");
    }
}
