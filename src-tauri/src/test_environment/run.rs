use super::config_profile::{self, identifier, invalid_input, Component, WebMode};
use super::{connector, TestEnvError};
use chrono::{SecondsFormat, Utc};
use rmcp::schemars;
use rusqlite::{params, Connection, OptionalExtension, Row, TransactionBehavior};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StartRequest {
    pub(super) profile_id: String,
    request_id: String,
    pub(super) components: Vec<Component>,
    pub(super) web_client_mode: Option<WebMode>,
    pub(super) web_account_alias: Option<String>,
    pub(super) pda_account_alias: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RunRequest {
    pub(super) run_id: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LogsRequest {
    run_id: String,
    cursor: Option<i64>,
    limit: Option<i64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListRequest {
    pub(super) profile_id: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Snapshot {
    pub revision: i64,
    pub project_id: i64,
    pub project_name: String,
    pub environment: u8,
    pub profile_name: String,
    pub components: Vec<Component>,
    pub config: serde_json::Value,
    pub connectors: Vec<SnapshotConnector>,
    pub credential_refs: Vec<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SnapshotConnector {
    #[serde(flatten)]
    pub item: connector::ConnectorItem,
    pub credential_ref: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SnapshotReferences {
    pub credential_refs: Vec<String>,
}

#[derive(Deserialize)]
struct SnapshotSummary {
    components: Vec<Component>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RunSummary {
    pub(super) run_id: String,
    profile_id: String,
    pub(super) status: String,
    stage: String,
    components: Vec<Component>,
    checks: Vec<RunCheck>,
    error: Option<TestEnvError>,
    cleanup: String,
    updated_utc: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct RunCheck {
    code: String,
    message: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LogPage {
    items: Vec<LogItem>,
    next_cursor: i64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LogItem {
    seq: i64,
    stage: String,
    code: String,
    message: String,
    created_utc: String,
}

const SUMMARY: &str =
    "SELECT id,profile_id,status,stage,snapshot_json,error_code,cleanup,updated_utc FROM t_test_env_run";

impl StartRequest {
    fn normalize(&mut self) -> Result<String, TestEnvError> {
        self.profile_id = identifier(&self.profile_id)?;
        self.request_id = identifier(&self.request_id)?;
        self.components.sort_unstable();
        if self.components.is_empty() || self.components.windows(2).any(|pair| pair[0] == pair[1]) {
            return Err(invalid_input());
        }
        for alias in [&mut self.web_account_alias, &mut self.pda_account_alias] {
            if let Some(value) = alias {
                *value = value.trim().to_owned();
                if value.is_empty() {
                    return Err(invalid_input());
                }
            }
        }
        let bytes = serde_json::to_vec(self).map_err(|_| TestEnvError::unavailable())?;
        Ok(format!("{:x}", Sha256::digest(bytes)))
    }
}

pub(super) fn now() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Nanos, true)
}

pub(super) fn error(code: &str) -> TestEnvError {
    let message = match code {
        "ComponentDriverUnavailable" => "当前版本还没有可用的组件启动驱动",
        "Interrupted" => "应用异常退出，已检查本轮占用及文件变更",
        "RestoreConflict" => "临时文件的当前状态需要人工核对",
        "RecoveryUnavailable" => "暂无法核对或恢复本轮工作区",
        "RunNotFound" => "运行记录不存在",
        "RequestConflict" => "此请求编号已用于不同的启动参数",
        "WorkspaceBusy" => "本轮测试需要的工作区正在被占用",
        "ResourceBusy" => "本轮测试需要的组件已被占用",
        "WorkspaceScopeUnverified" => "无法核对本轮测试的工作区路径",
        _ => "测试运行执行失败",
    };
    TestEnvError::new(code, message)
}

fn summary_row(row: &Row<'_>) -> rusqlite::Result<RunSummary> {
    let raw: String = row.get(4)?;
    let snapshot: SnapshotSummary = serde_json::from_str(&raw).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(4, rusqlite::types::Type::Text, Box::new(error))
    })?;
    let status: String = row.get(2)?;
    let error = if status == "NeedsAttention" {
        Some(error("RestoreConflict"))
    } else {
        row.get::<_, Option<String>>(5)?.as_deref().map(error)
    };
    let checks = error
        .iter()
        .filter(|error| error.code == "ComponentDriverUnavailable")
        .map(|error| RunCheck {
            code: error.code.clone(),
            message: error.message.clone(),
        })
        .collect();
    Ok(RunSummary {
        run_id: row.get(0)?,
        profile_id: row.get(1)?,
        status,
        stage: row.get(3)?,
        components: snapshot.components,
        checks,
        error,
        cleanup: row.get(6)?,
        updated_utc: row.get(7)?,
    })
}

pub(super) fn status(db: &Connection, run_id: &str) -> Result<RunSummary, TestEnvError> {
    let run_id = identifier(run_id)?;
    db.query_row(&format!("{SUMMARY} WHERE id=?1"), [run_id], summary_row)
        .optional()?
        .ok_or_else(|| error("RunNotFound"))
}

pub(super) fn list(
    db: &Connection,
    profile_id: Option<&str>,
) -> Result<Vec<RunSummary>, TestEnvError> {
    let profile_id = profile_id.map(identifier).transpose()?;
    let mut stmt = db.prepare(&format!(
        "{SUMMARY} WHERE (?1 IS NULL OR profile_id=?1) ORDER BY created_utc DESC,id DESC"
    ))?;
    let rows = stmt.query_map([profile_id], summary_row)?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

pub(super) fn accept(
    db: &mut Connection,
    mut request: StartRequest,
) -> Result<(RunSummary, bool), TestEnvError> {
    let hash = request.normalize()?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let existing: Option<(String, String)> = tx
        .query_row(
            "SELECT id,request_hash FROM t_test_env_run WHERE request_id=?1",
            [&request.request_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    if let Some((id, previous_hash)) = existing {
        if previous_hash != hash {
            return Err(error("RequestConflict"));
        }
        let summary = status(&tx, &id)?;
        tx.commit()?;
        return Ok((summary, false));
    }

    if request.web_client_mode.is_some() && !request.components.contains(&Component::WebClient) {
        return Err(invalid_input());
    }
    let snapshot = config_profile::snapshot(&tx, &request)?;
    let raw = serde_json::to_string(&snapshot).map_err(|_| TestEnvError::unavailable())?;
    let id = Uuid::new_v4().to_string();
    tx.execute(
        "INSERT INTO t_test_env_run(id,request_id,request_hash,profile_id,revision,snapshot_json,status,stage,cleanup,created_utc,updated_utc)
         VALUES(?1,?2,?3,?4,?5,?6,'Accepted','Accepted','Pending',?7,?7)",
        params![id, request.request_id, hash, request.profile_id, snapshot.revision, raw, now()],
    )?;
    append(&tx, &id, "Accepted", "Accepted", "已受理启动请求")?;
    let summary = status(&tx, &id)?;
    tx.commit()?;
    Ok((summary, true))
}

pub(super) fn append(
    db: &Connection,
    id: &str,
    stage: &str,
    code: &str,
    message: &str,
) -> rusqlite::Result<()> {
    db.execute(
        "INSERT INTO t_test_env_log(run_id,stage,code,message,created_utc) VALUES(?1,?2,?3,?4,?5)",
        params![id, stage, code, message, now()],
    )?;
    Ok(())
}

pub(super) fn logs(db: &mut Connection, request: LogsRequest) -> Result<LogPage, TestEnvError> {
    let id = identifier(&request.run_id)?;
    let cursor = request.cursor.unwrap_or(0);
    let limit = request.limit.unwrap_or(100);
    if cursor < 0 || !(1..=500).contains(&limit) {
        return Err(invalid_input());
    }
    let tx = db.transaction()?;
    status(&tx, &id)?;
    let items = {
        let mut stmt = tx.prepare(
            "SELECT seq,stage,code,message,created_utc FROM t_test_env_log
             WHERE run_id=?1 AND seq>?2 ORDER BY seq LIMIT ?3",
        )?;
        let rows = stmt.query_map(params![id, cursor, limit], |r| {
            Ok(LogItem {
                seq: r.get(0)?,
                stage: r.get(1)?,
                code: r.get(2)?,
                message: r.get(3)?,
                created_utc: r.get(4)?,
            })
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    tx.commit()?;
    let next_cursor = items.last().map_or(cursor, |item| item.seq);
    Ok(LogPage { items, next_cursor })
}

pub(super) fn stop(db: &mut Connection, id: &str) -> Result<RunSummary, TestEnvError> {
    let id = identifier(id)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if tx.execute(
        "UPDATE t_test_env_run SET cancel_requested=1,updated_utc=?2
         WHERE id=?1 AND cancel_requested=0 AND status IN ('Accepted','Preflighting','Starting','Verifying','Ready')",
        params![id, now()],
    )? == 1 {
        let run = status(&tx, &id)?;
        append(&tx, &id, &run.stage, "StopRequested", "已记录停止请求")?;
    }
    let run = status(&tx, &id)?;
    tx.commit()?;
    Ok(run)
}

pub(super) fn enter(
    db: &mut Connection,
    id: &str,
    from: &str,
    state: &str,
    stage: &str,
) -> Result<bool, TestEnvError> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let entered = tx.execute(
        "UPDATE t_test_env_run SET status=?3,stage=?4,updated_utc=?5
         WHERE id=?1 AND status=?2 AND cancel_requested=0",
        params![id, from, state, stage, now()],
    )? == 1;
    if entered {
        append(&tx, id, stage, state, "运行阶段已更新")?;
    } else {
        status(&tx, id)?;
    }
    tx.commit()?;
    Ok(entered)
}

pub(super) trait ComponentDriver {
    fn scopes(
        &self,
        snapshot: &serde_json::Value,
    ) -> Result<Vec<crate::workspace::Scope>, TestEnvError>;
    fn start(&self, db: &mut Connection, id: &str) -> Result<(), TestEnvError>;
    fn verify(&self, db: &mut Connection, id: &str) -> Result<(), TestEnvError>;
}

fn begin_start(
    db: &mut Connection,
    instance: &str,
    id: &str,
    scopes: &[crate::workspace::Scope],
) -> Result<bool, TestEnvError> {
    let prepared =
        crate::workspace::prepare(scopes).map_err(|_| error("WorkspaceScopeUnverified"))?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let allowed = tx.execute(
        "UPDATE t_test_env_run SET status='Starting',stage='Start',updated_utc=?2
         WHERE id=?1 AND status='Preflighting' AND cancel_requested=0",
        params![id, now()],
    )? == 1;
    if allowed {
        crate::workspace::acquire_prepared_test(&tx, instance, id, prepared).map_err(
            |message| {
                let code = message
                    .split(':')
                    .next()
                    .unwrap_or("WorkspaceScopeUnverified");
                TestEnvError::new(code, &message)
            },
        )?;
        append(
            &tx,
            id,
            "Start",
            "Starting",
            "工作区已认领，开始启动所选组件",
        )?;
    } else {
        status(&tx, id)?;
    }
    tx.commit()?;
    Ok(allowed)
}

pub(super) fn authorize_mutation(db: &Connection, id: &str) -> Result<(), TestEnvError> {
    let allowed: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM t_test_env_run WHERE id=?1 AND cancel_requested=0
         AND status IN ('Starting','Verifying','Ready'))",
        [id],
        |row| row.get(0),
    )?;
    allowed
        .then_some(())
        .ok_or_else(|| TestEnvError::new("RunClosed", "本轮已停止接纳新的文件操作"))
}

pub(super) fn execute(
    db: &mut Connection,
    instance: &str,
    id: &str,
    token: &CancellationToken,
    driver: Option<&dyn ComponentDriver>,
) -> Result<bool, TestEnvError> {
    let outcome = (|| {
        if !enter(db, id, "Accepted", "Preflighting", "Preflight")? {
            return Ok(());
        }
        let driver = driver.ok_or_else(|| error("ComponentDriverUnavailable"))?;
        let snapshot: String = db.query_row(
            "SELECT snapshot_json FROM t_test_env_run WHERE id=?1",
            [id],
            |row| row.get(0),
        )?;
        let snapshot = serde_json::from_str(&snapshot).map_err(|_| TestEnvError::unavailable())?;
        let scopes = driver.scopes(&snapshot)?;
        if !begin_start(db, instance, id, &scopes)? {
            return Ok(());
        }
        driver.start(db, id)?;
        if !enter(db, id, "Starting", "Verifying", "Verify")? {
            return Ok(());
        }
        driver.verify(db, id)?;
        if enter(db, id, "Verifying", "Ready", "Verified")? {
            tauri::async_runtime::block_on(token.cancelled());
        }
        Ok::<(), TestEnvError>(())
    })();
    claim_cleanup(
        db,
        id,
        outcome.as_ref().err().map(|error| error.code.as_str()),
        false,
    )
}

pub(super) fn claim_cleanup(
    db: &mut Connection,
    id: &str,
    failure: Option<&str>,
    interrupted: bool,
) -> Result<bool, TestEnvError> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let changed = tx.execute(
        "UPDATE t_test_env_run SET status='Stopping',stage='Cleanup',cleanup='InProgress',
            error_code=CASE WHEN ?3 THEN 'Interrupted' WHEN cancel_requested=0 THEN ?2 END,updated_utc=?4
         WHERE id=?1 AND (status IN ('Accepted','Preflighting','Starting','Verifying','Ready')
            OR (?3 AND status IN ('Stopping','Stopped','Failed')))",
        params![id, failure, interrupted, now()],
    )? == 1;
    let run = status(&tx, id)?;
    if let Some(code) = failure.filter(|_| changed) {
        append(&tx, id, "Cleanup", code, &error(code).message)?;
    }
    if changed && interrupted {
        append(
            &tx,
            id,
            "Cleanup",
            "Interrupted",
            "应用异常退出，开始核对本轮工作区",
        )?;
    }
    if changed && !interrupted && run.error.is_none() {
        append(&tx, id, "Cleanup", "Stopping", "开始清理本轮工作区")?;
    }
    tx.commit()?;
    Ok(changed)
}

pub(super) fn unfinished(db: &Connection) -> Result<Vec<String>, TestEnvError> {
    let leases = if crate::workspace::verify(db).is_ok() {
        "OR EXISTS (SELECT 1 FROM t_workspace_lease w WHERE w.owner_kind='test' AND w.owner_ref=r.id AND w.operation_id=r.id)"
    } else {
        ""
    };
    let mut stmt = db.prepare(&format!(
        "SELECT r.id FROM t_test_env_run r WHERE r.cleanup!='Complete'
         OR EXISTS (SELECT 1 FROM t_test_env_mutation m WHERE m.run_id=r.id AND m.phase NOT IN ('Restored','KeptCurrent'))
         {leases} ORDER BY r.created_utc,r.id"
    ))?;
    let rows = stmt.query_map([], |row| row.get(0))?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

pub(super) fn finish_cleanup(db: &mut Connection, id: &str) -> Result<(), TestEnvError> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let unresolved: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM t_test_env_mutation WHERE run_id=?1 AND phase NOT IN ('Restored','KeptCurrent'))",
        [id], |row| row.get(0),
    )?;
    let was_protected: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM t_test_env_log WHERE run_id=?1 AND stage='Start' AND code='Starting')",
        [id], |row| row.get(0),
    )?;
    let valid_workspace = crate::workspace::verify(&tx).is_ok();
    let protected = valid_workspace
        && tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM t_workspace_lease WHERE operation_id=?1)",
            [id],
            |r| r.get::<_, bool>(0),
        )?;
    let remaining = unresolved || (was_protected && !protected);
    let (code, message) = if remaining {
        ("RestoreConflict", "存在需要核对的文件，继续保留本轮占用")
    } else {
        ("CleanupCompleted", "已完成本轮清理")
    };
    let changed = tx.execute(
        "UPDATE t_test_env_run SET
           status=CASE WHEN ?2 THEN 'NeedsAttention' WHEN error_code IS NULL THEN 'Stopped' ELSE 'Failed' END,
           stage=CASE WHEN ?2 THEN 'Recovery' ELSE 'Finished' END,
           cleanup=CASE WHEN ?2 THEN 'NeedsAttention' ELSE 'Complete' END,updated_utc=?3
         WHERE id=?1 AND status IN ('Stopping','NeedsAttention')",
        params![id, remaining, now()],
    )?;
    if changed == 1 {
        if !remaining {
            if protected {
                crate::workspace::release_test(&tx, id)
                    .map_err(|_| error("RecoveryUnavailable"))?;
            }
        }
        append(&tx, id, "Cleanup", code, message)?;
    }
    tx.commit()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROFILE: &str = "00000000-0000-4000-8000-000000000001";
    const REQUEST: &str = "00000000-0000-4000-8000-000000000002";

    fn prepare(db: &mut Connection) {
        crate::workspace::initialize(db).unwrap();
        super::super::store::migrate(db).unwrap();
        db.execute_batch("CREATE TABLE t_project(id INTEGER PRIMARY KEY,name TEXT); INSERT INTO t_project VALUES(1,'快照项目');").unwrap();
        db.execute(
            "INSERT INTO t_test_env_profile VALUES(?1,1,1,'配置',7,?2,0)",
            params![PROFILE, r#"{"components":["WebApiHost","WebClient"],"web":{"projectFile":"web.csproj","launchProfile":"http","mode":"Local","autoLogin":true,"account":{"alias":"old","username":"demo","expectedOrg":"Org","credentialRef":"old-target"}}}"#],
        ).unwrap();
    }

    fn request(components: &[&str], alias: Option<&str>) -> StartRequest {
        serde_json::from_value(serde_json::json!({
            "profileId": PROFILE, "requestId": REQUEST, "components": components, "webAccountAlias": alias,
        })).unwrap()
    }

    #[test]
    fn phase2_run_accepts_once_across_independent_connections_and_keeps_snapshot() {
        let path = std::env::temp_dir().join(format!("smom-phase2-{}.sqlite", Uuid::new_v4()));
        let open = || {
            let db = Connection::open(&path).unwrap();
            db.execute_batch("PRAGMA busy_timeout=5000; PRAGMA journal_mode=WAL;")
                .unwrap();
            db
        };
        let mut main = open();
        prepare(&mut main);
        let other = open();
        let barrier = std::sync::Barrier::new(2);
        let (first, second) = std::thread::scope(|scope| {
            let wait = &barrier;
            let worker = scope.spawn(move || {
                let mut other = other;
                wait.wait();
                accept(
                    &mut other,
                    request(&["WebClient", "WebApiHost"], Some("old")),
                )
                .unwrap()
            });
            barrier.wait();
            let first = accept(
                &mut main,
                request(&["WebApiHost", "WebClient"], Some(" old ")),
            )
            .unwrap();
            (first, worker.join().unwrap())
        });
        assert_ne!(first.1, second.1);
        assert_eq!(first.0.run_id, second.0.run_id);
        let id = &first.0.run_id;
        main.execute("UPDATE t_project SET name='rename'", [])
            .unwrap();
        main.execute(
            "UPDATE t_test_env_profile SET config_json=?1,archived=1,revision=8",
            [r#"{"components":[]}"#],
        )
        .unwrap();
        let retry = accept(
            &mut main,
            request(&["WebApiHost", "WebClient"], Some("old")),
        )
        .unwrap();
        assert_eq!(retry.0.run_id, *id);
        assert!(!retry.1);
        assert_eq!(
            accept(
                &mut main,
                request(&["WebApiHost", "WebClient"], Some("other"))
            )
            .unwrap_err()
            .code,
            "RequestConflict"
        );
        let (count, revision): (i64, i64) = main
            .query_row(
                "SELECT count(*),max(revision) FROM t_test_env_run",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!((count, revision), (1, 7));
        assert!(config_profile::committed_references(&main)
            .unwrap()
            .contains("old-target"));
        assert!(claim_cleanup(&mut main, id, None, true).unwrap());
        finish_cleanup(&mut main, id).unwrap();
        assert!(!config_profile::committed_references(&main)
            .unwrap()
            .contains("old-target"));
        let after = status(&main, id).unwrap();
        assert_eq!(after.status, "Failed");
        assert_eq!(after.error.unwrap().code, "Interrupted");
        drop(main);
        std::fs::remove_file(path).unwrap();
    }

    struct FixtureDriver<F> {
        path: std::path::PathBuf,
        after_write: F,
        before_ready: bool,
    }

    impl<F: Fn()> ComponentDriver for FixtureDriver<F> {
        fn scopes(
            &self,
            _: &serde_json::Value,
        ) -> Result<Vec<crate::workspace::Scope>, TestEnvError> {
            Ok(vec![crate::workspace::Scope {
                path: self.path.parent().unwrap().to_string_lossy().into_owned(),
                access: "write".to_string(),
            }])
        }

        fn start(&self, db: &mut Connection, id: &str) -> Result<(), TestEnvError> {
            let original = format!("{:x}", Sha256::digest(b"phase2-original-config"));
            super::super::mutation::apply_file(
                db,
                id,
                &self.path,
                Some(&original),
                b"phase2-temporary-config",
            )?;
            if !self.before_ready {
                (self.after_write)();
            }
            Ok(())
        }

        fn verify(&self, _: &mut Connection, _: &str) -> Result<(), TestEnvError> {
            if self.before_ready {
                (self.after_write)();
            }
            Ok(())
        }
    }

    #[test]
    fn phase2_run_worker_serializes_stop_with_a_real_inflight_write_and_ready() {
        for before_ready in [false, true] {
            let root = std::env::temp_dir().join(format!("smom-worker-{}", Uuid::new_v4()));
            std::fs::create_dir(&root).unwrap();
            let mut control = Connection::open(root.join("test.db")).unwrap();
            control
                .execute_batch("PRAGMA journal_mode=WAL; PRAGMA busy_timeout=5000;")
                .unwrap();
            prepare(&mut control);
            let path = root.join("测试配置.txt");
            std::fs::write(&path, b"phase2-original-config").unwrap();
            let (accepted, _) = accept(&mut control, request(&["WebApiHost"], None)).unwrap();
            let id = &accepted.run_id;
            let token = CancellationToken::new();
            let barrier = std::sync::Barrier::new(2);
            std::thread::scope(|scope| {
                let worker = scope.spawn(|| {
                    let mut db = Connection::open(root.join("test.db")).unwrap();
                    db.execute_batch("PRAGMA busy_timeout=5000;").unwrap();
                    let driver = FixtureDriver {
                        path: path.clone(),
                        before_ready,
                        after_write: || {
                            barrier.wait();
                            barrier.wait();
                        },
                    };
                    assert!(execute(&mut db, "test", id, &token, Some(&driver)).unwrap());
                    super::super::mutation::restore_run(&mut db, id).unwrap();
                    finish_cleanup(&mut db, id).unwrap();
                });
                barrier.wait();
                let temporary = std::fs::read(&path);
                let stop1 = stop(&mut control, id);
                let stop2 = stop(&mut control, id);
                token.cancel();
                barrier.wait();
                worker.join().unwrap();
                assert_eq!(temporary.unwrap(), b"phase2-temporary-config");
                let expected = if before_ready {
                    "Verifying"
                } else {
                    "Starting"
                };
                assert_eq!(stop1.unwrap().status, expected);
                assert_eq!(stop2.unwrap().status, expected);
            });
            assert_eq!(std::fs::read(&path).unwrap(), b"phase2-original-config");
            assert_eq!(status(&control, id).unwrap().status, "Stopped");
            let page = logs(
                &mut control,
                LogsRequest {
                    run_id: id.clone(),
                    cursor: None,
                    limit: None,
                },
            )
            .unwrap();
            assert!(!page.items.iter().any(|item| item.code == "Ready"));
            assert_eq!(
                page.items
                    .iter()
                    .filter(|item| item.code == "CleanupCompleted")
                    .count(),
                1
            );
            drop(control);
            std::fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    #[ignore = "requires the isolated Phase 2 desktop app to be running"]
    fn phase2_desktop_fixture() {
        let root = std::path::PathBuf::from(std::env::var_os("SMOM_PHASE2_FIXTURE_DIR").unwrap());
        let root = std::fs::canonicalize(root).unwrap();
        let temp = std::fs::canonicalize(std::env::temp_dir()).unwrap();
        assert_eq!(root.parent(), Some(temp.as_path()));
        assert!(root
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("smom-phase2-desktop-"));
        let app_data = std::path::PathBuf::from(std::env::var_os("APPDATA").unwrap())
            .join("com.smompublish.phase2validation")
            .join("smom.db");
        let path = root.join("workspace").join("sample.txt");
        let mut db =
            Connection::open_with_flags(app_data, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)
                .unwrap();
        db.execute_batch("PRAGMA busy_timeout=5000;").unwrap();
        let profile = std::env::var("SMOM_PHASE2_FIXTURE_PROFILE").unwrap();
        let mut request = request(&["WebApiHost"], None);
        request.profile_id = profile;
        request.request_id = Uuid::new_v4().to_string();
        let (accepted, true) = accept(&mut db, request).unwrap() else {
            panic!("fixture request reused")
        };
        let driver = FixtureDriver {
            path,
            before_ready: false,
            after_write: || {
                std::fs::write(root.join("written"), &accepted.run_id).unwrap();
                for _ in 0..120 {
                    std::thread::sleep(std::time::Duration::from_secs(1));
                }
                panic!("fixture was not terminated");
            },
        };
        execute(
            &mut db,
            "isolated-desktop-fixture",
            &accepted.run_id,
            &CancellationToken::new(),
            Some(&driver),
        )
        .unwrap();
    }

    #[test]
    fn phase2_run_stop_wins_against_ready_and_late_failure() {
        for from in ["Starting", "Verifying"] {
            let mut db = Connection::open_in_memory().unwrap();
            prepare(&mut db);
            let (accepted, _) = accept(&mut db, request(&["WebApiHost"], None)).unwrap();
            let id = &accepted.run_id;
            assert!(enter(&mut db, id, "Accepted", "Preflighting", "Preflight").unwrap());
            assert!(enter(&mut db, id, "Preflighting", from, "BeforeStop").unwrap());
            stop(&mut db, id).unwrap();
            stop(&mut db, id).unwrap();
            assert!(!enter(&mut db, id, from, "Ready", "Verified").unwrap());
            assert!(claim_cleanup(&mut db, id, Some("ComponentDriverUnavailable"), false).unwrap());
            assert!(!claim_cleanup(&mut db, id, None, false).unwrap());
            finish_cleanup(&mut db, id).unwrap();
            assert_eq!(stop(&mut db, id).unwrap().status, "Stopped");
            let page = logs(
                &mut db,
                LogsRequest {
                    run_id: id.clone(),
                    cursor: None,
                    limit: None,
                },
            )
            .unwrap();
            assert_eq!(
                page.items
                    .iter()
                    .filter(|item| item.code == "CleanupCompleted")
                    .count(),
                1
            );
            assert_eq!(
                page.items
                    .iter()
                    .filter(|item| item.code == "StopRequested")
                    .count(),
                1
            );
        }
    }
}
