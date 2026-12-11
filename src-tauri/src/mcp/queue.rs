use crate::mcp::{bridge, db};
use serde_json::Value;
use std::collections::{HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use tauri::Emitter;
use tokio::sync::Notify;

const DEFAULT_ACTION_TIMEOUT_SECS: u64 = 3600;
const BUSY_RETRY_DELAY_SECS: u64 = 30;

#[derive(Default)]
struct QueueState {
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
static STARTED: OnceLock<()> = OnceLock::new();

fn state() -> &'static Mutex<QueueState> {
    QUEUE_STATE.get_or_init(|| Mutex::new(QueueState::default()))
}

fn notifier() -> &'static Arc<Notify> {
    QUEUE_NOTIFY.get_or_init(|| Arc::new(Notify::new()))
}

fn ready_notifier() -> &'static Arc<Notify> {
    READY_NOTIFY.get_or_init(|| Arc::new(Notify::new()))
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

/// 启动 MCP 发布队列单 worker（应用启动时调用一次）
pub fn start(app_handle: tauri::AppHandle) {
    if STARTED.set(()).is_err() {
        return;
    }

    if let Ok(conn) = db::open_db(&app_handle) {
        let _ = db::ensure_publish_job_table(&conn);
        let _ = db::mark_jobs_interrupted_on_startup(&conn);
        if let Ok(active) = db::query_active_jobs(&conn) {
            if let Ok(mut guard) = state().lock() {
                for job in active {
                    if job["status"].as_str() == Some("queued") {
                        if let Some(id) = job["id"].as_i64() {
                            if !guard.queue.contains(&id) {
                                guard.queue.push_back(id);
                            }
                        }
                    }
                }
            }
        }
    }

    let notify = Arc::clone(notifier());
    tauri::async_runtime::spawn(async move {
        worker_loop(app_handle, notify).await;
    });
}

/// 将发布或还原任务入队，立即返回 job_id 与排队位置
pub fn enqueue(app_handle: &tauri::AppHandle, req: EnqueueRequest) -> Result<Value, String> {
    let conn = db::open_db(app_handle)?;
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

    {
        let mut guard = state()
            .lock()
            .map_err(|_| "获取发布队列锁失败".to_string())?;
        guard.queue.push_back(job_id);
    }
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
        .map(|g| (g.running_job_id, g.cancel_requested.iter().copied().collect::<Vec<_>>()))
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
    let conn = db::open_db(app_handle)?;
    db::ensure_publish_job_table(&conn)?;
    let job = db::query_job_by_id(&conn, job_id)?
        .ok_or_else(|| format!("任务 job_id={} 不存在", job_id))?;
    let status = job["status"].as_str().unwrap_or("");

    match status {
        "queued" => {
            if let Ok(mut guard) = state().lock() {
                guard.queue.retain(|&id| id != job_id);
                guard.cancel_requested.remove(&job_id);
            }
            db::cancel_job(&conn, job_id, "任务已从队列取消")?;
            let updated = db::query_job_by_id(&conn, job_id)?.unwrap_or(job);
            Ok(serde_json::json!({
                "job_id": job_id,
                "status": "canceled",
                "canceled": true,
                "job": updated,
            }))
        }
        "running" => {
            if let Ok(mut guard) = state().lock() {
                guard.cancel_requested.insert(job_id);
            }
            // 仅通知前端置位 signal.stopped，由前端轮询器按专属 tabId 精准中断 SFTP；
            // 严禁在 Rust 侧直接调用 upload_module::cancel_sync_upload(None) 误伤并发定时任务。
            let _ = app_handle.emit(
                "mcp-action-stop",
                serde_json::json!({
                    "job_id": job_id,
                    "reason": "cancel-requested",
                }),
            );
            Ok(serde_json::json!({
                "job_id": job_id,
                "status": "running",
                "cancel_requested": true,
                "message": "已发送停止信号，等待当前任务安全收尾",
            }))
        }
        other => Err(format!("任务 job_id={} 当前状态为 {}，不可取消", job_id, other)),
    }
}

async fn worker_loop(app_handle: tauri::AppHandle, notify: Arc<Notify>) {
    wait_frontend_ready().await;
    loop {
        let next_id = {
            state()
                .lock()
                .ok()
                .and_then(|mut guard| {
                    let id = guard.queue.pop_front();
                    if let Some(jid) = id {
                        guard.running_job_id = Some(jid);
                    }
                    id
                })
        };

        let Some(job_id) = next_id else {
            notify.notified().await;
            continue;
        };

        let requeued_busy = run_job(&app_handle, job_id).await;

        if let Ok(mut guard) = state().lock() {
            guard.running_job_id = None;
            guard.cancel_requested.remove(&job_id);
        }

        if requeued_busy {
            tokio::time::sleep(Duration::from_secs(BUSY_RETRY_DELAY_SECS)).await;
        }
    }
}

/// 返回 true 表示收到 CODE_PUBLISH_BUSY 并已回退队列，worker 需等待 30s 后重试
async fn run_job(app_handle: &tauri::AppHandle, job_id: i64) -> bool {
    let (action, appconfig, backup) = {
        let Ok(conn) = db::open_db(app_handle) else {
            return false;
        };
        let _ = db::ensure_publish_job_table(&conn);

        let Ok(Some(job)) = db::query_job_by_id(&conn, job_id) else {
            return false;
        };
        if job["status"].as_str() != Some("queued") {
            return false;
        }

        let cancel_before_start = state()
            .lock()
            .map(|g| g.cancel_requested.contains(&job_id))
            .unwrap_or(false);
        if cancel_before_start {
            let _ = db::update_job_status(&conn, job_id, "canceled", Some("任务在执行前已取消"));
            return false;
        }

        let action = job["action"].as_str().unwrap_or("").to_string();
        if action == "restoreBackup" {
            let Some(backup_id) = job["backup_id"].as_i64() else {
                let _ = db::update_job_status(&conn, job_id, "failed", Some("缺少 backup_id"));
                return false;
            };
            match db::query_backup_by_id(&conn, backup_id) {
                Ok(Some(bk)) => {
                    if let Err(e) = db::update_job_status(&conn, job_id, "running", Some("正在执行")) {
                        eprintln!("[mcp-queue] 更新任务状态失败: {e}");
                        return false;
                    }
                    (action, None, Some(bk))
                }
                Ok(None) => {
                    let _ = db::update_job_status(&conn, job_id, "failed", Some("关联的备份记录不存在"));
                    return false;
                }
                Err(e) => {
                    let _ = db::update_job_status(&conn, job_id, "failed", Some(&e));
                    return false;
                }
            }
        } else {
            let Some(appconfig_id) = job["appconfig_id"].as_i64() else {
                let _ = db::update_job_status(&conn, job_id, "failed", Some("缺少 appconfig_id"));
                return false;
            };
            match db::query_app_config_for_action_by_id(&conn, appconfig_id) {
                Ok(Some(cfg)) => {
                    if let Err(e) = db::update_job_status(&conn, job_id, "running", Some("正在执行")) {
                        eprintln!("[mcp-queue] 更新任务状态失败: {e}");
                        return false;
                    }
                    (action, Some(cfg), None)
                }
                Ok(None) => {
                    let _ = db::update_job_status(&conn, job_id, "failed", Some("关联的应用配置不存在"));
                    return false;
                }
                Err(e) => {
                    let _ = db::update_job_status(&conn, job_id, "failed", Some(&e));
                    return false;
                }
            }
        }
    };

    let res = bridge::dispatch(
        app_handle,
        &action,
        appconfig,
        backup,
        DEFAULT_ACTION_TIMEOUT_SECS,
        job_id,
    )
    .await;

    let was_canceled = state()
        .lock()
        .map(|g| g.cancel_requested.contains(&job_id))
        .unwrap_or(false);

    if was_canceled {
        if let Ok(conn) = db::open_db(app_handle) {
            let msg = if res.message.is_empty() {
                "任务已取消"
            } else {
                &res.message
            };
            let _ = db::update_job_status(&conn, job_id, "canceled", Some(msg));
        }
        return false;
    }

    if res.code == Some(bridge::CODE_PUBLISH_BUSY) {
        if let Ok(conn) = db::open_db(app_handle) {
            let _ = db::update_job_status(&conn, job_id, "queued", Some(&res.message));
        }
        if let Ok(mut guard) = state().lock() {
            guard.queue.push_front(job_id);
        }
        return true;
    }

    if let Ok(conn) = db::open_db(app_handle) {
        let final_status = if res.success { "success" } else { "failed" };
        let _ = db::update_job_status(&conn, job_id, final_status, Some(&res.message));
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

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
