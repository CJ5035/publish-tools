use serde::Serialize;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use tauri::Emitter;
use tokio::sync::oneshot;

pub const CODE_PUBLISH_BUSY: i32 = 2;
pub const NO_PROGRESS_SECS: u64 = 720;
const HEARTBEAT_CHECK_INTERVAL_SECS: u64 = 60;

#[derive(Debug, Clone, Serialize)]
pub struct ActionPayload {
    pub request_id: String,
    pub job_id: Option<i64>,
    pub action: String,
    pub appconfig: Option<Value>,
    pub backup: Option<Value>,
}

#[derive(Debug, Clone)]
pub struct ActionResult {
    pub success: bool,
    pub message: String,
    pub code: Option<i32>,
}

struct PendingRequest {
    tx: Option<oneshot::Sender<ActionResult>>,
    last_progress: Instant,
}

static PENDING: OnceLock<Mutex<HashMap<String, PendingRequest>>> = OnceLock::new();
static REQ_SEQ: AtomicU64 = AtomicU64::new(1);

fn pending_map() -> &'static Mutex<HashMap<String, PendingRequest>> {
    PENDING.get_or_init(|| Mutex::new(HashMap::new()))
}

fn next_request_id() -> String {
    let ts = chrono::Utc::now().timestamp_millis();
    let seq = REQ_SEQ.fetch_add(1, Ordering::Relaxed);
    format!("mcp-{ts}-{seq}")
}

/// 更新在途请求心跳时间戳
pub fn progress(request_id: &str) -> bool {
    if let Ok(mut guard) = pending_map().lock() {
        if let Some(entry) = guard.get_mut(request_id) {
            entry.last_progress = Instant::now();
            return true;
        }
    }
    false
}

/// 完成在途请求并唤醒等待方
pub fn complete(request_id: &str, success: bool, message: String, code: Option<i32>) -> bool {
    let tx = if let Ok(mut guard) = pending_map().lock() {
        guard.remove(request_id).and_then(|mut entry| entry.tx.take())
    } else {
        None
    };

    if let Some(sender) = tx {
        let _ = sender.send(ActionResult {
            success,
            message,
            code,
        });
        return true;
    }
    false
}

/// 派发前端动作事件并等待结果，附带心跳巡检与总超时控制
pub async fn dispatch(
    app_handle: &tauri::AppHandle,
    action: &str,
    appconfig: Option<Value>,
    backup: Option<Value>,
    timeout_secs: u64,
    job_id: i64,
) -> ActionResult {
    dispatch_event(app_handle, action, appconfig, backup, Duration::from_secs(timeout_secs), Some(job_id)).await
}

pub(crate) async fn dispatch_for(
    app_handle: &tauri::AppHandle,
    action: &str,
    appconfig: Option<Value>,
    backup: Option<Value>,
    timeout: Duration,
) -> ActionResult {
    dispatch_event(app_handle, action, appconfig, backup, timeout, None).await
}

async fn dispatch_event(
    app_handle: &tauri::AppHandle,
    action: &str,
    appconfig: Option<Value>,
    backup: Option<Value>,
    timeout: Duration,
    job_id: Option<i64>,
) -> ActionResult {
    struct PendingCleanup<'a>(&'a str);
    impl Drop for PendingCleanup<'_> {
        fn drop(&mut self) {
            if let Ok(mut guard) = pending_map().lock() { guard.remove(self.0); }
        }
    }

    let request_id = next_request_id();
    let (tx, mut rx) = oneshot::channel::<ActionResult>();

    {
        if let Ok(mut guard) = pending_map().lock() {
            guard.insert(
                request_id.clone(),
                PendingRequest {
                    tx: Some(tx),
                    last_progress: Instant::now(),
                },
            );
        } else {
            return ActionResult {
                success: false,
                message: "动作桥接锁获取失败".to_string(),
                code: None,
            };
        }
    }
    let _cleanup = PendingCleanup(&request_id);

    let payload = ActionPayload {
        request_id: request_id.clone(),
        job_id,
        action: action.to_string(),
        appconfig,
        backup,
    };

    if let Err(e) = app_handle.emit("mcp-action", &payload) {
        if let Ok(mut guard) = pending_map().lock() {
            guard.remove(&request_id);
        }
        return ActionResult {
            success: false,
            message: format!("发送前端动作事件失败: {e}"),
            code: None,
        };
    }

    let total_sleep = tokio::time::sleep(timeout);
    tokio::pin!(total_sleep);
    let mut heartbeat_interval =
        tokio::time::interval(Duration::from_secs(HEARTBEAT_CHECK_INTERVAL_SECS));
    heartbeat_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    // 消耗立即触发的首个 tick
    heartbeat_interval.tick().await;

    loop {
        tokio::select! {
            res = &mut rx => {
                return match res {
                    Ok(action_res) => action_res,
                    Err(_) => ActionResult {
                        success: false,
                        message: "动作桥接通道已关闭".to_string(),
                        code: None,
                    },
                };
            }
            _ = heartbeat_interval.tick() => {
                let is_stale = pending_map()
                    .lock()
                    .ok()
                    .and_then(|guard| guard.get(&request_id).map(|entry| entry.last_progress.elapsed().as_secs() >= NO_PROGRESS_SECS))
                    .unwrap_or(false);
                if is_stale {
                    if let Ok(mut guard) = pending_map().lock() {
                        guard.remove(&request_id);
                    }
                    let _ = app_handle.emit(
                        "mcp-action-stop",
                        serde_json::json!({
                            "request_id": request_id,
                            "reason": "no-progress"
                        }),
                    );
                    return ActionResult {
                        success: false,
                        message: format!("执行超时（连续 {} 秒无进度心跳）", NO_PROGRESS_SECS),
                        code: None,
                    };
                }
            }
            _ = &mut total_sleep => {
                if let Ok(mut guard) = pending_map().lock() {
                    guard.remove(&request_id);
                }
                let _ = app_handle.emit(
                    "mcp-action-stop",
                    serde_json::json!({
                        "request_id": request_id,
                        "reason": "timeout"
                    }),
                );
                return ActionResult {
                    success: false,
                    message: format!("执行超时（超过 {} 秒）", timeout.as_secs()),
                    code: None,
                };
            }
        }
    }
}
