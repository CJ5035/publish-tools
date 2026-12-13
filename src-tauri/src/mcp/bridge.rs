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
    claimed: bool,
    job_id: Option<i64>,
    action: String,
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

pub(super) fn pending_job(id: i64) -> bool {
    pending_map()
        .lock()
        .is_ok_and(|requests| requests.values().any(|r| r.job_id == Some(id) && r.claimed))
}

// Until the owning page has claimed this exact request no business operation
// can run. Delivery failures may only be requeued on this side of the fence.
#[tauri::command]
pub fn claim_mcp_action(request_id: String, job_id: i64, action: String) -> bool {
    let Ok(mut pending) = pending_map().lock() else {
        return false;
    };
    let Some(entry) = pending.get_mut(&request_id) else {
        return false;
    };
    if entry.claimed || entry.job_id != Some(job_id) || entry.action != action {
        return false;
    }
    entry.claimed = true;
    entry.last_progress = Instant::now();
    true
}

fn withdraw_unclaimed(request_id: &str) -> bool {
    let Ok(mut map) = pending_map().lock() else {
        return false;
    };
    if !map
        .get(request_id)
        .is_some_and(|r| r.job_id.is_some() && !r.claimed)
    {
        return false;
    }
    map.remove(request_id);
    true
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
        guard
            .remove(request_id)
            .and_then(|mut entry| entry.tx.take())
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
    dispatch_event(
        app_handle,
        action,
        appconfig,
        backup,
        Duration::from_secs(timeout_secs),
        Some(job_id),
    )
    .await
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
            if let Ok(mut guard) = pending_map().lock() {
                guard.remove(self.0);
            }
        }
    }

    let request_id = next_request_id();
    let (tx, mut rx) = oneshot::channel::<ActionResult>();

    {
        if let Ok(mut guard) = pending_map().lock() {
            guard.insert(
                request_id.clone(),
                PendingRequest {
                    claimed: false,
                    job_id,
                    action: action.to_owned(),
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
        if job_id.is_none() || withdraw_unclaimed(&request_id) {
            return ActionResult {
                success: false,
                message: format!("发送前端动作事件失败: {e}"),
                code: None,
            };
        }
        // A page already claimed the request despite a different listener failing.
        // Continue to wait for its actual result.
    }

    let total_sleep = tokio::time::sleep(timeout);
    tokio::pin!(total_sleep);
    let mut heartbeat_interval =
        tokio::time::interval(Duration::from_secs(HEARTBEAT_CHECK_INTERVAL_SECS));
    heartbeat_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    // 消耗立即触发的首个 tick
    heartbeat_interval.tick().await;

    let delivery = tokio::time::sleep(Duration::from_secs(30));
    tokio::pin!(delivery);
    let mut awaiting_claim = job_id.is_some();
    let reason = loop {
        tokio::select! {
            _=&mut delivery, if awaiting_claim=>{
                if withdraw_unclaimed(&request_id) {
                    return ActionResult{success:false,message:"页面未认领，等待重新派发".into(),code:Some(CODE_PUBLISH_BUSY)};
                }
                awaiting_claim=false;
            }
            res=&mut rx=>match res {
                Ok(result)=>return result,
                Err(_)=>break "channel-closed",
            },
            _=heartbeat_interval.tick()=>{
                if pending_map().lock().ok().and_then(|guard|guard.get(&request_id).map(|entry|entry.last_progress.elapsed().as_secs()>=NO_PROGRESS_SECS)).unwrap_or(false) {
                    break "no-progress";
                }
            }
            _=&mut total_sleep=>break "timeout",
        }
    };
    if let Some(id) = job_id {
        super::queue::mark_unknown(id);
    }
    let _ = app_handle.emit(
        "mcp-action-stop",
        serde_json::json!({"request_id":request_id,"reason":reason}),
    );
    if let Some(id) = job_id {
        if reason != "channel-closed" {
            if let Ok(result) = rx.await {
                return result;
            }
        }
        // 原通道意外关闭，重新挂接同一请求；派发已撤权，不能重发业务事件。
        return reconnect(&request_id, id, action).await;
    }
    ActionResult {
        success: false,
        message: format!("前端动作超时或通道已关闭 ({reason})"),
        code: None,
    }
}

async fn reconnect(request_id: &str, id: i64, action: &str) -> ActionResult {
    loop {
        let (tx, rx) = oneshot::channel();
        pending_map()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(
                request_id.to_owned(),
                PendingRequest {
                    claimed: true,
                    job_id: Some(id),
                    action: action.to_owned(),
                    tx: Some(tx),
                    last_progress: Instant::now(),
                },
            );
        if let Ok(result) = rx.await {
            return result;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn phase5_publish_unclaimed_delivery_can_be_requeued_but_cannot_execute_late() {
        for claimed in [false, true] {
            let key = next_request_id();
            let (tx, _rx) = oneshot::channel();
            pending_map().lock().unwrap().insert(
                key.clone(),
                PendingRequest {
                    claimed: false,
                    job_id: Some(12341),
                    action: "publish".into(),
                    tx: Some(tx),
                    last_progress: Instant::now(),
                },
            );
            assert!(!pending_job(12341));
            assert!(!claim_mcp_action(key.clone(), 12341, "other".into()));
            assert!(!claim_mcp_action(key.clone(), 12342, "publish".into()));
            if claimed {
                assert!(claim_mcp_action(key.clone(), 12341, "publish".into()));
            }
            assert_eq!(withdraw_unclaimed(&key), !claimed);
            assert!(!claim_mcp_action(key.clone(), 12341, "publish".into()));
            assert_eq!(pending_job(12341), claimed);
            assert_eq!(complete(&key, true, String::new(), None), claimed);
        }
    }
    #[tokio::test]
    async fn phase5_publish_late_receipt_only_once() {
        let request = next_request_id();
        let key = request.clone();
        let task = tokio::spawn(async move { reconnect(&key, 99991, "oneClickPublish").await });
        tokio::task::yield_now().await;
        assert!(pending_job(99991));
        assert!(!complete("wrong", true, String::new(), None));
        assert!(complete(&request, true, String::new(), None));
        assert!(!complete(&request, false, String::new(), None));
        assert!(task.await.unwrap().success);
        assert!(!pending_job(99991));
    }
}
