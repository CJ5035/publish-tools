use rusqlite::{params, Connection, Transaction, TransactionBehavior};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    path::{Component, Path},
    sync::{Arc, Mutex},
};
use tauri::{AppHandle, State};
use uuid::Uuid;

const CREATE: &str = "CREATE TABLE t_workspace_lease (
 operation_id TEXT NOT NULL, owner_kind TEXT NOT NULL, owner_ref TEXT NOT NULL,
 app_instance TEXT NOT NULL, path_key TEXT NOT NULL, display_path TEXT NOT NULL,
 access TEXT NOT NULL CHECK(access IN ('read','write')), owner_state TEXT NOT NULL,
 created_utc TEXT NOT NULL, confirmed_utc TEXT, resolution TEXT,
 PRIMARY KEY(operation_id,path_key))";

pub fn initialize(db: &mut Connection) -> rusqlite::Result<()> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let exists: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='t_workspace_lease' COLLATE NOCASE)",
        [],
        |r| r.get(0),
    )?;
    if !exists {
        if !crate::test_environment::store::allows_workspace_bootstrap(&tx)? {
            return Err(rusqlite::Error::InvalidQuery);
        }
        tx.execute_batch(CREATE)?;
    }
    verify(&tx)?;
    tx.commit()
}

pub(crate) fn verify(db: &Connection) -> rusqlite::Result<()> {
    let is_table: bool = db.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='t_workspace_lease' COLLATE NOCASE)",[],|r|r.get(0))?;
    if !is_table {
        return Err(rusqlite::Error::InvalidQuery);
    }
    let mut q = db.prepare("PRAGMA table_info(t_workspace_lease)")?;
    let mut rows = q.query([])?;
    for (i, name) in [
        "operation_id",
        "owner_kind",
        "owner_ref",
        "app_instance",
        "path_key",
        "display_path",
        "access",
        "owner_state",
        "created_utc",
        "confirmed_utc",
        "resolution",
    ]
    .iter()
    .enumerate()
    {
        let row = rows.next()?.ok_or(rusqlite::Error::InvalidQuery)?;
        let pk = match i {
            0 => 1,
            4 => 2,
            _ => 0,
        };
        if row.get::<_, String>(1)? != *name
            || !row.get::<_, String>(2)?.eq_ignore_ascii_case("TEXT")
            || row.get::<_, bool>(3)? != (i < 9)
            || row.get::<_, i64>(5)? != pk
        {
            return Err(rusqlite::Error::InvalidQuery);
        }
    }
    if rows.next()?.is_some() {
        return Err(rusqlite::Error::InvalidQuery);
    }
    Ok(())
}

#[derive(Clone, Deserialize, Serialize)]
pub struct Scope {
    pub path: String,
    pub access: String,
}

const UNVERIFIED: &str = "WorkspaceScopeUnverified";
#[cfg(windows)]
pub fn file_identity(path: &Path) -> Result<(String, u32), String> {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION, FILE_FLAG_BACKUP_SEMANTICS,
    };
    let f = std::fs::OpenOptions::new()
        .access_mode(0x80)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)
        .map_err(|e| format!("{UNVERIFIED}: {e}"))?;
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    if unsafe { GetFileInformationByHandle(f.as_raw_handle(), &mut info) } == 0 {
        return Err(UNVERIFIED.into());
    }
    Ok((
        format!(
            "{:08x}-{:08x}{:08x}",
            info.dwVolumeSerialNumber, info.nFileIndexHigh, info.nFileIndexLow
        ),
        info.nNumberOfLinks,
    ))
}
#[cfg(unix)]
pub fn file_identity(path: &Path) -> Result<(String, u32), String> {
    use std::os::unix::fs::MetadataExt;
    let m = std::fs::metadata(path).map_err(|e| format!("{UNVERIFIED}: {e}"))?;
    Ok((format!("{}-{}", m.dev(), m.ino()), m.nlink() as u32))
}

pub fn physical_key(path: &Path, write: bool) -> Result<String, String> {
    if !path.is_absolute() {
        return Err(UNVERIFIED.into());
    }
    for c in path.components() {
        match c {
            Component::ParentDir => return Err(UNVERIFIED.into()),
            Component::Normal(s) if cfg!(windows) => {
                let n = s.to_str().ok_or(UNVERIFIED)?;
                let base = n.split('.').next().unwrap_or("").to_ascii_uppercase();
                if n.ends_with([' ', '.'])
                    || n.contains([':', '*', '?', '"', '<', '>', '|'])
                    || matches!(
                        base.as_str(),
                        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
                    )
                    || (base.starts_with("COM") || base.starts_with("LPT"))
                        && base.chars().count() == 4
                        && base
                            .chars()
                            .last()
                            .is_some_and(|c| c.is_ascii_digit() || "¹²³".contains(c))
                {
                    return Err(UNVERIFIED.into());
                }
            }
            #[cfg(windows)]
            Component::Prefix(p)
                if !matches!(
                    p.kind(),
                    std::path::Prefix::Disk(_)
                        | std::path::Prefix::UNC(_, _)
                        | std::path::Prefix::VerbatimDisk(_)
                        | std::path::Prefix::VerbatimUNC(_, _)
                ) =>
            {
                return Err(UNVERIFIED.into())
            }
            _ => {}
        }
    }
    let mut existing = path;
    let mut tail = Vec::new();
    loop {
        match std::fs::symlink_metadata(existing) {
            Ok(_) => break,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                tail.push(existing.file_name().ok_or(UNVERIFIED)?);
                existing = existing.parent().ok_or(UNVERIFIED)?;
            }
            Err(e) => return Err(format!("{UNVERIFIED}: {e}")),
        }
    }
    let metadata = std::fs::metadata(existing).map_err(|e| format!("{UNVERIFIED}: {e}"))?;
    if !tail.is_empty() && !metadata.is_dir()
        || write && metadata.is_file() && file_identity(existing)?.1 != 1
    {
        return Err(UNVERIFIED.into());
    }
    let mut p = std::fs::canonicalize(existing).map_err(|e| format!("{UNVERIFIED}: {e}"))?;
    for s in tail.into_iter().rev() {
        p.push(s)
    }
    let s = p.to_str().ok_or(UNVERIFIED)?;
    Ok(if cfg!(windows) {
        s.to_lowercase()
    } else {
        s.to_owned()
    })
}

fn overlaps(a: &Path, b: &Path) -> bool {
    a.starts_with(b) || b.starts_with(a)
}

/// A driver can carry this snapshot through preparation and verify immediately before mutation.
#[derive(Debug, PartialEq, Eq)]
pub struct WriteIdentity {
    pub path_key: String,
    pub parent_identity: String,
    pub file_identity: Option<String>,
}
impl WriteIdentity {
    pub fn capture(path: &Path) -> Result<Self, String> {
        let path_key = physical_key(path, true)?;
        let parent = path.parent().ok_or(UNVERIFIED)?;
        let parent_identity = file_identity(parent)?.0;
        let file_identity = match std::fs::symlink_metadata(path) {
            Ok(_) => Some(file_identity(path)?.0),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(format!("{UNVERIFIED}: {e}")),
        };
        Ok(Self {
            path_key,
            parent_identity,
            file_identity,
        })
    }
    pub fn verify(&self, path: &Path) -> Result<(), String> {
        if Self::capture(path)? != *self {
            return Err(UNVERIFIED.into());
        }
        Ok(())
    }
}
fn db_error(e: rusqlite::Error) -> String {
    format!("WorkspaceUnavailable: {e}")
}
pub(crate) type PreparedScope = (String, String, String);

pub(crate) fn prepare(scopes: &[Scope]) -> Result<Vec<PreparedScope>, String> {
    let mut requested = Vec::new();
    for s in scopes {
        if !matches!(s.access.as_str(), "read" | "write") {
            return Err(UNVERIFIED.into());
        }
        if s.path == "*" {
            if s.access != "write" {
                return Err(UNVERIFIED.into());
            }
            requested.push(("*".to_owned(), s.path.clone(), s.access.clone()));
            continue;
        }
        if let Some(c) = s.path.strip_prefix("component:") {
            let (t, p) = c.split_once('|').ok_or(UNVERIFIED)?;
            if t.is_empty() || !t.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
                return Err(UNVERIFIED.into());
            }
            let k = physical_key(Path::new(p), true)?;
            requested.push((format!("component:{t}|{k}"), p.to_string(), "write".into()));
            requested.push((format!("file:{k}"), p.to_string(), "write".into()));
        } else {
            requested.push((
                format!(
                    "file:{}",
                    physical_key(Path::new(&s.path), s.access == "write")?
                ),
                s.path.clone(),
                s.access.clone(),
            ));
        }
    }
    Ok(requested)
}

fn claim(
    tx: &Transaction,
    instance: &str,
    id: &str,
    kind: &str,
    reference: &str,
    mut requested: Vec<PreparedScope>,
) -> Result<(), String> {
    verify(tx).map_err(db_error)?;
    if requested.is_empty() {
        return Err(UNVERIFIED.into());
    }
    let mut q = tx
        .prepare(
            "SELECT path_key,display_path,access,owner_kind,owner_ref,operation_id,app_instance
         FROM t_workspace_lease WHERE owner_state<>'ReleasedConfirmed' ORDER BY path_key",
        )
        .map_err(db_error)?;
    let mut rows = q.query([]).map_err(db_error)?;
    while let Some(r) = rows.next().map_err(db_error)? {
        let (k, p, a, owner, existing_ref): (String, String, String, String, String) = (
            r.get(0).map_err(db_error)?,
            r.get(1).map_err(db_error)?,
            r.get(2).map_err(db_error)?,
            r.get(3).map_err(db_error)?,
            r.get(4).map_err(db_error)?,
        );
        if k != "*"
            && !k.starts_with("component:")
            && !k
                .strip_prefix("file:")
                .is_some_and(|p| Path::new(p).is_absolute())
        {
            return Err(format!(
                "WorkspaceUnavailable: invalid path key for {owner} {existing_ref}"
            ));
        }
        if r.get::<_, String>(5).map_err(db_error)? == id {
            if owner != kind
                || existing_ref != reference
                || r.get::<_, String>(6).map_err(db_error)? != instance
            {
                return Err("WorkspaceOwnerMismatch".into());
            }
            requested.retain(|(n, _, mode)| {
                let covered = k == *n
                    || k == "*"
                    || k.strip_prefix("file:")
                        .zip(n.strip_prefix("file:"))
                        .is_some_and(|(parent, child)| {
                            Path::new(child).starts_with(Path::new(parent))
                        });
                !(covered && (a == "write" || *mode == "read"))
            });
            continue;
        }
        for (n, _, mode) in &requested {
            if a == "read" && *mode == "read" {
                continue;
            }
            let conflict = if k.starts_with("component:") && k == *n {
                Some("ResourceBusy")
            } else if k == "*"
                || n == "*"
                || k.strip_prefix("file:")
                    .zip(n.strip_prefix("file:"))
                    .is_some_and(|(a, b)| overlaps(Path::new(a), Path::new(b)))
            {
                Some("WorkspaceBusy")
            } else {
                None
            };
            if let Some(code) = conflict {
                return Err(format!("{code}: {p} ({owner}: {existing_ref})"));
            }
        }
    }
    for (k, p, mode) in requested {
        tx.execute("INSERT INTO t_workspace_lease (operation_id,owner_kind,owner_ref,app_instance,path_key,display_path,access,owner_state,created_utc) VALUES (?,?,?,?,?,?,?,'Active',strftime('%Y-%m-%dT%H:%M:%fZ','now')) ON CONFLICT(operation_id,path_key) DO UPDATE SET access=CASE WHEN excluded.access='write' THEN 'write' ELSE access END",params![id,kind,reference,instance,k,p,mode]).map_err(db_error)?;
    }
    Ok(())
}

pub fn acquire_test(
    tx: &Transaction,
    instance: &str,
    run_id: &str,
    scopes: &[Scope],
) -> Result<(), String> {
    acquire_prepared_test(tx, instance, run_id, prepare(scopes)?)
}

pub(crate) fn acquire_prepared_test(
    tx: &Transaction,
    instance: &str,
    run_id: &str,
    scopes: Vec<PreparedScope>,
) -> Result<(), String> {
    let exists: bool = tx
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM t_workspace_lease WHERE operation_id=?)",
            [run_id],
            |r| r.get(0),
        )
        .map_err(db_error)?;
    if exists {
        return Err("WorkspaceOwnerMismatch".into());
    }
    claim(tx, instance, run_id, "test", run_id, scopes)
}

pub(crate) fn check_test_read(
    db: &Connection,
    path: &Path,
    run_id: Option<&str>,
) -> Result<(), String> {
    verify(db).map_err(db_error)?;
    let physical = physical_key(path, true)?;
    let mut query = db
        .prepare(
            "SELECT path_key,display_path,owner_kind,owner_ref FROM t_workspace_lease
         WHERE owner_state<>'ReleasedConfirmed' AND access='write'
           AND (?1 IS NULL OR operation_id<>?1)",
        )
        .map_err(db_error)?;
    let mut rows = query.query([run_id]).map_err(db_error)?;
    while let Some(row) = rows.next().map_err(db_error)? {
        let key: String = row.get(0).map_err(db_error)?;
        if key == "*"
            || key
                .strip_prefix("file:")
                .is_some_and(|p| overlaps(Path::new(&physical), Path::new(p)))
        {
            let path: String = row.get(1).map_err(db_error)?;
            let kind: String = row.get(2).map_err(db_error)?;
            let owner: String = row.get(3).map_err(db_error)?;
            return Err(format!("WorkspaceBusy: {path} ({kind}: {owner})"));
        }
    }
    Ok(())
}

pub(crate) fn narrow_test(
    db: &mut Connection,
    instance: &str,
    run_id: &str,
    keep: &[Scope],
) -> Result<(), String> {
    let mut required_paths = std::collections::BTreeMap::new();
    for (key, _, access) in prepare(keep)? {
        let write = required_paths.entry(key).or_insert(false);
        *write |= access == "write";
    }
    let tx = db
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(db_error)?;
    verify(&tx).map_err(db_error)?;
    let obsolete = {
        let mut stmt = tx
            .prepare(
                "SELECT path_key,access,owner_kind,owner_ref,app_instance,owner_state
             FROM t_workspace_lease WHERE operation_id=?1",
            )
            .map_err(db_error)?;
        let mut rows = stmt.query([run_id]).map_err(db_error)?;
        let mut found = 0;
        let mut obsolete = Vec::new();
        while let Some(row) = rows.next().map_err(db_error)? {
            let key: String = row.get(0).map_err(db_error)?;
            let access: String = row.get(1).map_err(db_error)?;
            if row.get::<_, String>(2).map_err(db_error)? != "test"
                || row.get::<_, String>(3).map_err(db_error)? != run_id
                || row.get::<_, String>(4).map_err(db_error)? != instance
                || row.get::<_, String>(5).map_err(db_error)? != "Active"
            {
                return Err("WorkspaceOwnerMismatch".into());
            }
            if let Some(write_required) = required_paths.get(&key) {
                if *write_required && access != "write" {
                    return Err("WorkspaceOwnerMismatch".into());
                }
                found += 1;
            } else {
                obsolete.push(key);
            }
        }
        if required_paths.is_empty() || found != required_paths.len() {
            return Err("WorkspaceOwnerMismatch".into());
        }
        obsolete
    };
    for key in obsolete {
        tx.execute(
            "DELETE FROM t_workspace_lease WHERE operation_id=?1 AND path_key=?2",
            params![run_id, key],
        )
        .map_err(db_error)?;
    }
    tx.commit().map_err(db_error)
}

pub fn require_test_write(tx: &Transaction, run_id: &str, path_key: &str) -> Result<(), String> {
    verify(tx).map_err(db_error)?;
    let physical = Path::new(path_key.strip_prefix("file:").unwrap_or(path_key));
    if !physical.is_absolute() {
        return Err(UNVERIFIED.into());
    }
    let mut query = tx
        .prepare(
            "SELECT path_key FROM t_workspace_lease
        WHERE operation_id=?1 AND owner_ref=?1 AND owner_kind='test'
        AND access='write' AND owner_state='Active'",
        )
        .map_err(db_error)?;
    let keys = query
        .query_map([run_id], |row| row.get::<_, String>(0))
        .map_err(db_error)?;
    for key in keys {
        let key = key.map_err(db_error)?;
        if key == "*"
            || key
                .strip_prefix("file:")
                .is_some_and(|root| physical.starts_with(Path::new(root)))
        {
            return Ok(());
        }
    }
    Err("WorkspaceOwnerMismatch".into())
}

pub fn release_test(tx: &Transaction, run_id: &str) -> Result<(), String> {
    let n=tx.execute("DELETE FROM t_workspace_lease WHERE operation_id=?1 AND owner_ref=?1 AND owner_kind='test'",[run_id]).map_err(db_error)?;
    if n == 0 {
        return Err("WorkspaceOwnerMismatch".into());
    }
    Ok(())
}

#[derive(Default)]
struct Operation {
    kind: String,
    reference: String,
    steps: usize,
    outcome: Option<String>,
}

#[derive(Clone)]
pub struct WorkspaceManager {
    database: Database,
    pub instance: String,
    operations: Arc<Mutex<HashMap<String, Operation>>>,
}
#[derive(Clone)]
enum Database {
    Application(AppHandle),
    #[cfg(test)]
    Temporary(std::path::PathBuf),
}
impl Database {
    fn open(&self) -> Result<Connection, String> {
        match self {
            Self::Application(app) => crate::mcp::db::open_db(app),
            #[cfg(test)]
            Self::Temporary(path) => Connection::open(path).map_err(db_error),
        }
    }
}
impl WorkspaceManager {
    pub fn new(app: &AppHandle) -> Self {
        Self {
            database: Database::Application(app.clone()),
            instance: Uuid::new_v4().to_string(),
            operations: Default::default(),
        }
    }
    fn change<T>(&self, f: impl FnOnce(&Transaction) -> Result<T, String>) -> Result<T, String> {
        let mut db = self.database.open()?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(db_error)?;
        verify(&tx).map_err(db_error)?;
        let result = f(&tx)?;
        tx.commit().map_err(db_error)?;
        Ok(result)
    }
    pub fn acquire(&self, kind: &str, reference: &str, scopes: &[Scope]) -> Result<String, String> {
        if !publish_kind(kind) {
            return Err("WorkspaceOwnerMismatch".into());
        }
        let id = Uuid::new_v4().to_string();
        let reference = if reference.trim().is_empty() {
            &id
        } else {
            reference
        };
        let prepared = prepare(scopes)?;
        let mut operations = self.operations.lock().map_err(|_| "WorkspaceUnavailable")?;
        self.change(|tx| claim(tx, &self.instance, &id, kind, reference, prepared))?;
        operations.insert(
            id.clone(),
            Operation {
                kind: kind.to_owned(),
                reference: reference.to_owned(),
                ..Default::default()
            },
        );
        Ok(id)
    }
    fn enroll(&self, id: &str, scopes: &[Scope], step: bool) -> Result<(), String> {
        let prepared = prepare(scopes)?;
        let mut ops = self.operations.lock().map_err(|_| "WorkspaceUnavailable")?;
        let op = ops.get_mut(id).ok_or("WorkspaceOperationClosed")?;
        if op.outcome.is_some() {
            return Err("WorkspaceOperationClosed".into());
        }
        self.change(|tx|{
            let exists:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM t_workspace_lease WHERE operation_id=? AND owner_kind=? AND owner_ref=? AND app_instance=? AND owner_state='Active')",params![id,op.kind,op.reference,self.instance],|r|r.get(0)).map_err(db_error)?;
            if !exists{return Err("WorkspaceOwnerMismatch".into())}
            if prepared.is_empty() {
                Ok(())
            } else {
                claim(tx,&self.instance,id,&op.kind,&op.reference,prepared)
            }
        })?;
        if step {
            op.steps += 1
        }
        Ok(())
    }
    pub fn attach(&self, id: &str, scopes: &[Scope]) -> Result<(), String> {
        self.enroll(id, scopes, false)
    }
    pub fn begin_step(&self, id: &str, scopes: &[Scope]) -> Result<StepGuard, String> {
        self.enroll(id, scopes, true)?;
        Ok(StepGuard {
            manager: self.clone(),
            id: id.to_owned(),
        })
    }
    pub fn finish(&self, id: &str, outcome: &str) -> Result<(), String> {
        if !matches!(outcome, "completed" | "failed" | "uncertain") {
            return Err("WorkspaceOutcomeInvalid".into());
        }
        let mut ops = self.operations.lock().map_err(|_| "WorkspaceUnavailable")?;
        let op = ops.get_mut(id).ok_or("WorkspaceOperationClosed")?;
        if op.outcome.as_deref().is_some_and(|prev| prev != outcome) {
            return Err("WorkspaceOperationClosed".into());
        }
        op.outcome = Some(outcome.to_owned());
        if outcome == "uncertain" {
            self.change(|tx| {
                tx.execute(
                    "UPDATE t_workspace_lease SET owner_state='OutcomeUncertain'
                     WHERE operation_id=?1 AND app_instance=?2 AND owner_kind=?3 AND owner_ref=?4
                     AND owner_state='Active'",
                    params![id, self.instance, op.kind, op.reference],
                )
                .map_err(db_error)?;
                Ok(())
            })?;
        }
        self.settle(&mut ops, id)
    }
    fn settle(&self, ops: &mut HashMap<String, Operation>, id: &str) -> Result<(), String> {
        let op = ops.get(id).ok_or("WorkspaceOperationClosed")?;
        if op.steps != 0 || !matches!(op.outcome.as_deref(), Some("completed" | "failed")) {
            return Ok(());
        }
        self.change(|tx|{
            let n=tx.execute("DELETE FROM t_workspace_lease WHERE operation_id=? AND app_instance=? AND owner_kind=? AND owner_ref=?",params![id,self.instance,op.kind,op.reference]).map_err(db_error)?;
            if n==0{return Err("WorkspaceOwnerMismatch".into())} Ok(())
        })?;
        ops.remove(id);
        Ok(())
    }
    pub fn list_holds(&self) -> Result<Vec<Hold>, String> {
        let db = self.database.open()?;
        verify(&db).map_err(db_error)?;
        let mut q=db.prepare("SELECT operation_id,owner_kind,owner_ref,app_instance,path_key,display_path,access,owner_state,created_utc,confirmed_utc,resolution FROM t_workspace_lease ORDER BY created_utc,operation_id,path_key").map_err(db_error)?;
        let rows = q
            .query_map([], |r| {
                let owner_kind: String = r.get(1)?;
                let app_instance: String = r.get(3)?;
                let state: String = r.get(7)?;
                let can_confirm = app_instance != self.instance
                    && publish_kind(&owner_kind)
                    && state != "ReleasedConfirmed";
                Ok(Hold {
                    operation_id: r.get(0)?,
                    owner_kind,
                    owner_ref: r.get(2)?,
                    app_instance,
                    path_key: r.get(4)?,
                    display_path: r.get(5)?,
                    access: r.get(6)?,
                    owner_state: if can_confirm {
                        "AwaitingConfirmation".into()
                    } else {
                        state
                    },
                    created_utc: r.get(8)?,
                    confirmed_utc: r.get(9)?,
                    resolution: r.get(10)?,
                    can_confirm,
                })
            })
            .map_err(db_error)?;
        rows.collect::<rusqlite::Result<Vec<_>>>().map_err(db_error)
    }
}
fn publish_kind(kind: &str) -> bool {
    matches!(kind, "publish" | "job" | "schedule" | "deploy" | "direct")
}

pub struct StepGuard {
    manager: WorkspaceManager,
    id: String,
}
impl Drop for StepGuard {
    fn drop(&mut self) {
        if let Ok(mut ops) = self.manager.operations.lock() {
            if let Some(op) = ops.get_mut(&self.id) {
                op.steps -= 1;
                if std::thread::panicking() {
                    op.outcome = Some("uncertain".into())
                }
                if let Err(e) = self.manager.settle(&mut ops, &self.id) {
                    eprintln!("工作区子步骤结束后保留租约: {e}")
                }
            }
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Hold {
    pub operation_id: String,
    pub owner_kind: String,
    pub owner_ref: String,
    pub app_instance: String,
    pub path_key: String,
    pub display_path: String,
    pub access: String,
    pub owner_state: String,
    pub created_utc: String,
    pub confirmed_utc: Option<String>,
    pub resolution: Option<String>,
    pub can_confirm: bool,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcquireRequest {
    owner_kind: String,
    owner_ref: String,
    scopes: Vec<Scope>,
    parent_id: Option<String>,
}
#[tauri::command]
pub fn workspace_acquire(
    state: State<'_, WorkspaceManager>,
    request: AcquireRequest,
) -> Result<String, String> {
    if let Some(id) = request.parent_id {
        state.attach(&id, &request.scopes)?;
        Ok(id)
    } else {
        state.acquire(&request.owner_kind, &request.owner_ref, &request.scopes)
    }
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AttachRequest {
    operation_id: String,
    scopes: Vec<Scope>,
}
#[tauri::command]
pub fn workspace_attach(
    state: State<'_, WorkspaceManager>,
    request: AttachRequest,
) -> Result<(), String> {
    state.attach(&request.operation_id, &request.scopes)
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FinishRequest {
    operation_id: String,
    outcome: String,
}
#[tauri::command]
pub fn workspace_finish(
    state: State<'_, WorkspaceManager>,
    request: FinishRequest,
) -> Result<(), String> {
    state.finish(&request.operation_id, &request.outcome)
}
#[tauri::command]
pub fn workspace_list_holds(state: State<'_, WorkspaceManager>) -> Result<Vec<Hold>, String> {
    state.list_holds()
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfirmRequest {
    operation_id: String,
    #[serde(alias = "observedAppInstance")]
    app_instance: String,
    #[serde(alias = "evidence", alias = "note")]
    resolution: String,
}
fn confirm(tx: &Transaction, current: &str, r: &ConfirmRequest) -> Result<(), String> {
    if r.app_instance == current || r.resolution.trim().is_empty() {
        return Err("WorkspaceConfirmationRejected".into());
    }
    let mut q = tx
        .prepare("SELECT owner_kind,app_instance FROM t_workspace_lease WHERE operation_id=?")
        .map_err(db_error)?;
    let mut rows = q.query([&r.operation_id]).map_err(db_error)?;
    let mut found = false;
    while let Some(row) = rows.next().map_err(db_error)? {
        if !publish_kind(&row.get::<_, String>(0).map_err(db_error)?)
            || row.get::<_, String>(1).map_err(db_error)? != r.app_instance
        {
            return Err("WorkspaceConfirmationRejected".into());
        }
        found = true;
    }
    if !found {
        return Err("WorkspaceConfirmationRejected".into());
    }
    tx.execute("UPDATE t_workspace_lease SET owner_state='ReleasedConfirmed',confirmed_utc=strftime('%Y-%m-%dT%H:%M:%fZ','now'),resolution=? WHERE operation_id=? AND app_instance=? AND owner_state<>'ReleasedConfirmed'",params![r.resolution,r.operation_id,r.app_instance]).map_err(db_error)?;
    Ok(())
}
#[tauri::command]
pub fn workspace_confirm_finished(
    state: State<'_, WorkspaceManager>,
    request: ConfirmRequest,
) -> Result<(), String> {
    let ops = state
        .operations
        .lock()
        .map_err(|_| "WorkspaceUnavailable")?;
    if ops.contains_key(&request.operation_id) {
        return Err("WorkspaceConfirmationRejected".into());
    }
    state.change(|tx| confirm(tx, &state.instance, &request))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, path::PathBuf};

    struct Fixture {
        dir: PathBuf,
        manager: WorkspaceManager,
    }
    impl Fixture {
        fn new() -> Self {
            let dir = std::env::temp_dir().join(format!("smom-lease-{}", Uuid::new_v4()));
            fs::create_dir(&dir).unwrap();
            let path = dir.join("smom.db");
            let mut db = Connection::open(&path).unwrap();
            db.execute_batch("PRAGMA journal_mode=WAL").unwrap();
            initialize(&mut db).unwrap();
            Self {
                dir,
                manager: WorkspaceManager {
                    database: Database::Temporary(path),
                    instance: Uuid::new_v4().to_string(),
                    operations: Default::default(),
                },
            }
        }
        fn scope(&self, path: &str, access: &str) -> Scope {
            Scope {
                path: self.dir.join(path).to_str().unwrap().into(),
                access: access.into(),
            }
        }
        fn restarted(&self) -> WorkspaceManager {
            WorkspaceManager {
                instance: Uuid::new_v4().to_string(),
                operations: Default::default(),
                ..self.manager.clone()
            }
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn phase3_output_narrowing_keeps_unique_paths_at_their_strongest_access() {
        let f = Fixture::new();
        let mut db = f.manager.database.open().unwrap();
        let component = Scope {
            path: format!(
                "component:WebApiHost|{}",
                f.scope("root/host.csproj", "write").path
            ),
            access: "write".into(),
        };
        let write = f.scope("root/host.csproj", "write");
        let read = f.scope("root/host.csproj", "read");
        let build = f.scope("other", "write");
        let tx = db.transaction().unwrap();
        acquire_test(
            &tx,
            &f.manager.instance,
            "test",
            &[component.clone(), write.clone(), build.clone()],
        )
        .unwrap();
        tx.commit().unwrap();
        narrow_test(
            &mut db,
            &f.manager.instance,
            "test",
            &[component, write.clone(), read],
        )
        .unwrap();
        assert!(f.manager.acquire("job", "unrelated", &[build]).is_ok());
        assert!(f.manager.acquire("job", "overlap", &[write]).is_err());
    }

    #[test]
    fn phase2_lease_schema_reopens_with_existing_owner() {
        let f = Fixture::new();
        let scopes = [f.scope("output", "write")];
        let id = f.manager.acquire("job", "7", &scopes).unwrap();
        let mut db = f.manager.database.open().unwrap();
        initialize(&mut db).unwrap();
        drop(db);
        let restarted = f.restarted();
        assert!(restarted
            .acquire("job", "8", &scopes)
            .unwrap_err()
            .contains("WorkspaceBusy"));
        assert!(restarted.finish(&id, "completed").is_err());
        let r = ConfirmRequest {
            operation_id: id.clone(),
            app_instance: f.manager.instance.clone(),
            resolution: "核实发布子进程已退出".into(),
        };
        assert!(f
            .manager
            .change(|tx| confirm(tx, &f.manager.instance, &r))
            .is_err());
        restarted
            .change(|tx| confirm(tx, &restarted.instance, &r))
            .unwrap();
        restarted
            .change(|tx| confirm(tx, &restarted.instance, &r))
            .unwrap();
        assert_eq!(
            restarted.list_holds().unwrap()[0].owner_state,
            "ReleasedConfirmed"
        );
        restarted.acquire("job", "8", &scopes).unwrap();
    }

    #[test]
    fn phase2_lease_schema_missing_protection_and_wrong_primary_key() {
        let mut db = Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE t_test_env_mutation (id TEXT)")
            .unwrap();
        assert!(initialize(&mut db).is_err());
        assert!(!db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='t_workspace_lease')",
                [],
                |r| r.get::<_, bool>(0)
            )
            .unwrap());
        let mut db = Connection::open_in_memory().unwrap();
        db.execute_batch(&CREATE.replace(
            "PRIMARY KEY(operation_id,path_key)",
            "PRIMARY KEY(path_key,operation_id)",
        ))
        .unwrap();
        assert!(initialize(&mut db).is_err());
    }
    #[test]
    fn phase2_lease_component_boundary() {
        for (first, second, a, b, conflict) in [
            ("A", "A", "read", "read", false),
            ("A", "A", "read", "write", true),
            ("A", "A/child", "write", "read", true),
            ("A/missing", "A", "read", "write", true),
            ("A", "AB", "write", "write", false),
            ("A", "B", "write", "read", false),
        ] {
            let f = Fixture::new();
            f.manager
                .acquire("job", "first", &[f.scope(first, a)])
                .unwrap();
            assert_eq!(
                f.manager
                    .acquire("job", "second", &[f.scope(second, b)])
                    .is_err(),
                conflict
            );
        }
    }
    #[test]
    fn phase2_lease_finish_waits_for_actual_step() {
        let f = Fixture::new();
        let scopes = [f.scope("output", "write")];
        let id = f.manager.acquire("schedule", "4", &scopes).unwrap();
        let guard = f
            .manager
            .begin_step(&id, &[f.scope("output/bin", "read")])
            .unwrap();
        let unrelated = f
            .manager
            .acquire("deploy", "other", &[f.scope("other", "write")])
            .unwrap();
        assert!(f.manager.attach(&id, &[f.scope("other", "write")]).is_err());
        f.manager.finish(&id, "completed").unwrap();
        assert!(f.manager.attach(&id, &scopes).is_err());
        assert!(f.manager.acquire("job", "next", &scopes).is_err());
        drop(guard);
        f.manager.acquire("job", "next", &scopes).unwrap();
        f.manager.finish(&unrelated, "uncertain").unwrap();
        assert!(f
            .manager
            .acquire("job", "next", &[f.scope("other", "write")])
            .is_err());
    }
    #[test]
    fn phase2_lease_two_wal_connections_atomic_batch() {
        for second_path in ["shared", "shared/child"] {
            let f = Fixture::new();
            let barrier = Arc::new(std::sync::Barrier::new(2));
            let results = std::thread::scope(|s| {
                let mut joins = Vec::new();
                for (name, common) in [("a", "shared"), ("b", second_path)] {
                    let m = f.restarted();
                    let b = barrier.clone();
                    let scopes = [f.scope(name, "write"), f.scope(common, "write")];
                    joins.push(s.spawn(move || {
                        b.wait();
                        m.acquire("job", name, &scopes)
                    }));
                }
                joins
                    .into_iter()
                    .map(|j| j.join().unwrap())
                    .collect::<Vec<_>>()
            });
            assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
            assert!(results
                .iter()
                .filter_map(|r| r.as_ref().err())
                .all(|e| e.contains("WorkspaceBusy")));
            let holds = f.manager.list_holds().unwrap();
            assert_eq!(holds.len(), 2);
            assert_eq!(holds[0].operation_id, holds[1].operation_id);
        }
    }
    #[test]
    fn phase2_lease_test_owner_and_components() {
        let f = Fixture::new();
        let p = f.scope("shared", "read").path;
        let scopes = [Scope {
            path: format!("component:smom|{p}"),
            access: "write".into(),
        }];
        f.manager
            .change(|tx| acquire_test(tx, "old", "test1", &scopes))
            .unwrap();
        assert!(f
            .manager
            .change(|tx| confirm(
                tx,
                "new",
                &ConfirmRequest {
                    operation_id: "test1".into(),
                    app_instance: "old".into(),
                    resolution: "已核实".into()
                }
            ))
            .is_err());
        assert!(f
            .manager
            .change(|tx| acquire_test(tx, "new", "test2", &scopes))
            .unwrap_err()
            .contains("ResourceBusy"));
        assert!(f
            .manager
            .acquire("job", "build", &[f.scope("shared/bin", "read")])
            .unwrap_err()
            .contains("WorkspaceBusy"));
        f.manager.change(|tx| release_test(tx, "test1")).unwrap();
        f.manager
            .acquire("job", "build", &[f.scope("shared", "write")])
            .unwrap();
    }
    #[test]
    fn phase2_lease_refuses_unverified_write() {
        let f = Fixture::new();
        let path = f.dir.join("target");
        let initial = WriteIdentity::capture(&path).unwrap();
        fs::write(&path, b"a").unwrap();
        assert!(initial.verify(&path).is_err());
        let id = WriteIdentity::capture(&path).unwrap();
        fs::hard_link(&path, f.dir.join("alias")).unwrap();
        assert!(id.verify(&path).is_err());
    }
    #[cfg(windows)]
    #[test]
    fn phase2_lease_junction_alias() {
        let f = Fixture::new();
        let target = f.dir.join("real");
        let junction = f.dir.join("junction");
        fs::create_dir(&target).unwrap();
        let result = std::process::Command::new("cmd.exe")
            .args(["/d", "/c", "mklink", "/J"])
            .arg(&junction)
            .arg(&target)
            .output()
            .unwrap();
        assert!(result.status.success(), "{:?}", result.stderr);
        f.manager
            .acquire("job", "first", &[f.scope("real/missing", "write")])
            .unwrap();
        assert!(f
            .manager
            .acquire(
                "schedule",
                "second",
                &[f.scope("junction/missing/file", "read")]
            )
            .unwrap_err()
            .contains("WorkspaceBusy"));
        fs::remove_dir(&junction).unwrap();
    }
}
