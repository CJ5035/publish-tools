use super::{run, TestEnvError};
use crate::workspace::{self, Scope, WorkspaceManager};
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::{Component, Path},
    ptr,
};
use tauri::{AppHandle, Manager};
use windows_sys::Win32::{
    Foundation::{LocalFree, FILETIME},
    Security::Cryptography::*,
    Storage::FileSystem::*,
};

type Result<T> = std::result::Result<T, TestEnvError>;
fn attention() -> TestEnvError {
    TestEnvError::new("NeedsAttention", "原件或台账需要本机核对")
}
fn conflict() -> TestEnvError {
    TestEnvError::new("RestoreConflict", "现场文件需要重新核对")
}
fn inspection_unavailable() -> TestEnvError {
    TestEnvError::new("RecoveryUnavailable", "当前无法读取文件或目录")
}
fn sql(_: rusqlite::Error) -> TestEnvError {
    attention()
}
pub(super) fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn protect(data: &[u8], encrypt: bool) -> Result<Vec<u8>> {
    let input = CRYPT_INTEGER_BLOB {
        cbData: data.len().try_into().map_err(|_| attention())?,
        pbData: data.as_ptr() as _,
    };
    let mut output = CRYPT_INTEGER_BLOB::default();
    let ok = unsafe {
        if encrypt {
            CryptProtectData(
                &input,
                ptr::null(),
                ptr::null(),
                ptr::null(),
                ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        } else {
            CryptUnprotectData(
                &input,
                ptr::null_mut(),
                ptr::null(),
                ptr::null(),
                ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        }
    };
    if ok == 0 {
        return Err(attention());
    }
    let bytes = if output.cbData == 0 {
        Vec::new()
    } else {
        unsafe { std::slice::from_raw_parts(output.pbData, output.cbData as usize) }.to_vec()
    };
    unsafe {
        LocalFree(output.pbData.cast());
    }
    Ok(bytes)
}
fn info(file: &File) -> Result<BY_HANDLE_FILE_INFORMATION> {
    let mut i = BY_HANDLE_FILE_INFORMATION::default();
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut i) } == 0 {
        return Err(inspection_unavailable());
    }
    Ok(i)
}
fn ticks(t: FILETIME) -> i64 {
    ((u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime)) as i64
}
fn identity(i: &BY_HANDLE_FILE_INFORMATION) -> String {
    format!(
        "{:08x}-{:08x}{:08x}-{:016x}",
        i.dwVolumeSerialNumber,
        i.nFileIndexHigh,
        i.nFileIndexLow,
        ticks(i.ftCreationTime)
    )
}
struct Parents {
    _handles: Vec<File>,
    id: String,
}
fn parents(path: &Path) -> Result<Parents> {
    if !path.is_absolute()
        || !matches!(path.components().next(),Some(Component::Prefix(p)) if matches!(p.kind(),std::path::Prefix::Disk(_)|std::path::Prefix::VerbatimDisk(_)))
    {
        return Err(conflict());
    }
    let parent = path.parent().ok_or_else(conflict)?;
    let mut handles = Vec::new();
    let mut id = None;
    for dir in parent.ancestors().collect::<Vec<_>>().into_iter().rev() {
        let f = OpenOptions::new()
            .access_mode(FILE_READ_ATTRIBUTES)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
            .open(dir)
            .map_err(|_| inspection_unavailable())?;
        let i = info(&f)?;
        if i.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
            || i.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY == 0
        {
            return Err(conflict());
        }
        id = Some(identity(&i));
        handles.push(f);
    }
    Ok(Parents {
        _handles: handles,
        id: id.ok_or_else(conflict)?,
    })
}
fn open(path: &Path, create: bool, writable: bool, delete: bool) -> Result<Option<File>> {
    let access =
        0x80000000 | if writable { 0x40000000 } else { 0 } | if delete { DELETE } else { 0 };
    match OpenOptions::new()
        .access_mode(access)
        .share_mode(FILE_SHARE_READ)
        .write(writable)
        .create_new(create)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
    {
        Ok(f) => {
            let i = info(&f)?;
            if i.nNumberOfLinks != 1
                || i.dwFileAttributes & (FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_DIRECTORY)
                    != 0
            {
                return Err(conflict());
            }
            Ok(Some(f))
        }
        Err(e) if !create && e.raw_os_error() == Some(2) => Ok(None),
        Err(error) if create && error.kind() == std::io::ErrorKind::AlreadyExists => {
            Err(conflict())
        }
        Err(_) => Err(inspection_unavailable()),
    }
}
fn read(f: &mut File) -> Result<Vec<u8>> {
    f.rewind().map_err(|_| inspection_unavailable())?;
    let mut bytes = Vec::new();
    f.read_to_end(&mut bytes)
        .map_err(|_| inspection_unavailable())?;
    Ok(bytes)
}
fn write(f: &mut File, bytes: &[u8], digest: &str) -> Result<()> {
    f.seek(SeekFrom::Start(0))
        .and_then(|_| f.write_all(bytes))
        .and_then(|_| f.set_len(bytes.len() as u64))
        .and_then(|_| f.sync_all())
        .map_err(|_| attention())?;
    if hash(&read(f)?) != digest {
        return Err(attention());
    }
    Ok(())
}
fn lease(db: &rusqlite::Transaction, run: &str, key: &str) -> Result<()> {
    workspace::require_test_write(db, run, key).map_err(|_| attention())
}
pub(super) fn apply_file(
    db: &mut Connection,
    run_id: &str,
    path: &Path,
    expected_input: Option<&str>,
    bytes: &[u8],
) -> Result<String> {
    apply_with_mtime(db, run_id, path, expected_input, bytes, None)
}

pub(super) fn apply_with_mtime(
    db: &mut Connection,
    run_id: &str,
    path: &Path,
    expected_input: Option<&str>,
    bytes: &[u8],
    expected_mtime: Option<i64>,
) -> Result<String> {
    let parent = parents(path)?;
    let key = workspace::physical_key(path, true).map_err(|_| conflict())?;
    let mut target = open(path, false, true, false)?;
    let meta = target.as_ref().map(info).transpose()?;
    let original = target.as_mut().map(read).transpose()?;
    let old_hash = original.as_deref().map(hash);
    if old_hash.as_deref() != expected_input {
        return Err(conflict());
    }
    let cipher = original.as_deref().map(|v| protect(v, true)).transpose()?;
    let id = uuid::Uuid::new_v4().to_string();
    let written = hash(bytes);
    let tx = db
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(sql)?;
    run::authorize_mutation(&tx, run_id)?;
    lease(&tx, run_id, &key)?;
    tx.execute("INSERT INTO t_test_env_mutation(id,run_id,path_key,display_path,original_exists,original_cipher,original_sha256,expected_sha256,original_mtime,original_attrs,parent_identity,file_identity,phase,expected_mtime) VALUES (?,?,?,?,?,?,?,?,?,?,?,?,'Prepared',?)",params![id,run_id,key,path.to_str().ok_or_else(conflict)?,original.is_some(),cipher,old_hash,written,meta.as_ref().map(|m|ticks(m.ftLastWriteTime)),meta.as_ref().map(|m|m.dwFileAttributes),parent.id,meta.as_ref().map(identity),expected_mtime]).map_err(sql)?;
    run::append(&tx, run_id, "Mutation", "Prepared", "已登记配置原件").map_err(sql)?;
    #[cfg(test)]
    fault("before_prepare");
    tx.commit().map_err(sql)?;
    #[cfg(test)]
    fault("prepared");
    if target.is_none() {
        let f = open(path, true, true, false)?.ok_or_else(conflict)?;
        #[cfg(test)]
        fault("created");
        let tx = db.transaction().map_err(sql)?;
        lease(&tx, run_id, &key)?;
        let count=tx.execute("UPDATE t_test_env_mutation SET file_identity=?,decision_rev=decision_rev+1 WHERE id=? AND phase='Prepared' AND file_identity IS NULL",params![identity(&info(&f)?),id]).map_err(sql)?;
        if count != 1 {
            return Err(conflict());
        }
        tx.commit().map_err(sql)?;
        target = Some(f);
    }
    if old_hash.as_deref() != Some(&written) {
        write(target.as_mut().ok_or_else(conflict)?, bytes, &written)?;
    }
    if let Some(time) = expected_mtime {
        let file = target.as_ref().ok_or_else(conflict)?;
        let basic = FILE_BASIC_INFO {
            LastWriteTime: time,
            ..Default::default()
        };
        set_basic_info(file, &basic)?;
        if ticks(info(file)?.ftLastWriteTime) != time {
            return Err(attention());
        }
    }
    #[cfg(test)]
    fault("written");
    change(db, &load(db, &id)?, "Applied", None)?;
    Ok(id)
}

pub(super) fn snapshot_file(path: &Path) -> Result<Option<(Vec<u8>, i64)>> {
    let _parents = parents(path)?;
    open(path, false, false, false)?
        .map(|mut file| Ok((read(&mut file)?, ticks(info(&file)?.ftLastWriteTime))))
        .transpose()
}

pub(super) fn protect_file(
    db: &Connection,
    path: &Path,
    expected_hash: &str,
    mutation_id: Option<&str>,
) -> Result<File> {
    let _parents = parents(path)?;
    let mut file = open(path, false, false, false)?.ok_or_else(conflict)?;
    let current = info(&file)?;
    if hash(&read(&mut file)?) != expected_hash {
        return Err(conflict());
    }
    if let Some(id) = mutation_id {
        let r = load(db, id)?;
        if r.phase != "Applied"
            || r.file.as_deref() != Some(&identity(&current))
            || r.written != expected_hash
            || r.expected_mtime
                .is_some_and(|t| t != ticks(current.ftLastWriteTime))
        {
            return Err(conflict());
        }
    }
    Ok(file)
}

struct Record {
    id: String,
    run: String,
    key: String,
    path: String,
    exists: bool,
    cipher: Option<Vec<u8>>,
    original: Option<String>,
    written: String,
    mtime: Option<i64>,
    expected_mtime: Option<i64>,
    attrs: Option<u32>,
    parent: String,
    file: Option<String>,
    phase: String,
    rev: i64,
}
fn load(db: &Connection, id: &str) -> Result<Record> {
    db.query_row("SELECT id,run_id,path_key,display_path,original_exists,original_cipher,original_sha256,expected_sha256,original_mtime,original_attrs,parent_identity,file_identity,phase,decision_rev,expected_mtime FROM t_test_env_mutation WHERE id=?",[id],|r|Ok(Record{id:r.get(0)?,run:r.get(1)?,key:r.get(2)?,path:r.get(3)?,exists:r.get(4)?,cipher:r.get(5)?,original:r.get(6)?,written:r.get(7)?,mtime:r.get(8)?,attrs:r.get(9)?,parent:r.get(10)?,file:r.get(11)?,phase:r.get(12)?,rev:r.get(13)?,expected_mtime:r.get(14)?})).map_err(sql)
}
impl Record {
    fn original_bytes(&self) -> Result<Vec<u8>> {
        let bytes = protect(self.cipher.as_deref().ok_or_else(attention)?, false)?;
        if !self.exists || Some(hash(&bytes)) != self.original {
            return Err(attention());
        }
        Ok(bytes)
    }
    fn site(&self) -> Result<Parents> {
        let path = Path::new(&self.path);
        let p = parents(path)?;
        if p.id != self.parent
            || workspace::physical_key(path, true).map_err(|_| conflict())? != self.key
        {
            return Err(conflict());
        }
        Ok(p)
    }
}
fn ids(db: &Connection, run: &str) -> Result<Vec<String>> {
    let mut q = db
        .prepare("SELECT id FROM t_test_env_mutation WHERE run_id=? ORDER BY rowid")
        .map_err(sql)?;
    let rows = q.query_map([run], |r| r.get(0)).map_err(sql)?;
    rows.collect::<rusqlite::Result<_>>().map_err(sql)
}
pub(super) fn run_id(db: &Connection, id: &str) -> Result<String> {
    Ok(load(db, id)?.run)
}
fn change(db: &mut Connection, r: &Record, phase: &str, evidence: Option<&Evidence>) -> Result<()> {
    let tx = db.transaction().map_err(sql)?;
    lease(&tx, &r.run, &r.key)?;
    let n=tx.execute("UPDATE t_test_env_mutation SET phase=?,decision_rev=decision_rev+1,confirmed_identity=?,confirmed_hash=?,confirmed_utc=? WHERE id=? AND phase=? AND decision_rev=?",params![phase,evidence.and_then(|e|e.current_identity.as_ref()),evidence.and_then(|e|e.current_hash.as_ref()),evidence.map(|_|run::now()),r.id,r.phase,r.rev]).map_err(sql)?;
    if n != 1 {
        return Err(conflict());
    }
    run::append(&tx, &r.run, "Mutation", phase, "配置变更状态已更新").map_err(sql)?;
    tx.commit().map_err(sql)
}
#[derive(Debug, PartialEq)]
enum RestoreAction {
    AlreadyOriginal,
    RestoreOriginal,
    Conflict,
}
fn classify(current: Option<&str>, original: Option<&str>, written: &str) -> RestoreAction {
    if current == original {
        RestoreAction::AlreadyOriginal
    } else if current == Some(written) {
        RestoreAction::RestoreOriginal
    } else {
        RestoreAction::Conflict
    }
}
fn metadata(f: &File, r: &Record) -> Result<bool> {
    let i = info(f)?;
    Ok(Some(ticks(i.ftLastWriteTime)) == r.mtime && Some(i.dwFileAttributes) == r.attrs)
}
fn restore_metadata(f: &File, r: &Record) -> Result<()> {
    let basic = FILE_BASIC_INFO {
        LastWriteTime: r.mtime.ok_or_else(attention)?,
        FileAttributes: r.attrs.ok_or_else(attention)?,
        ..Default::default()
    };
    set_basic_info(f, &basic)?;
    if !metadata(f, r)? {
        return Err(attention());
    }
    Ok(())
}
fn set_basic_info(f: &File, basic: &FILE_BASIC_INFO) -> Result<()> {
    if unsafe {
        SetFileInformationByHandle(
            f.as_raw_handle(),
            FileBasicInfo,
            (basic as *const FILE_BASIC_INFO).cast(),
            std::mem::size_of_val(basic) as u32,
        )
    } == 0
    {
        return Err(attention());
    }
    Ok(())
}
pub(super) fn delete(f: &File) -> Result<()> {
    let d = FILE_DISPOSITION_INFO { DeleteFile: true };
    if unsafe {
        SetFileInformationByHandle(
            f.as_raw_handle(),
            FileDispositionInfo,
            (&d as *const FILE_DISPOSITION_INFO).cast(),
            std::mem::size_of_val(&d) as u32,
        )
    } == 0
    {
        return Err(attention());
    }
    Ok(())
}
fn restore(db: &mut Connection, r: &Record) -> Result<()> {
    let _parents = r.site()?;
    let path = Path::new(&r.path);
    let mut target = open(path, false, true, !r.exists)?;
    if target
        .as_ref()
        .map(info)
        .transpose()?
        .as_ref()
        .map(identity)
        != r.file
        && target.is_some()
    {
        return Err(conflict());
    }
    if r.exists != r.original.is_some() {
        return Err(attention());
    }
    let current = target.as_mut().map(read).transpose()?.as_deref().map(hash);
    if let (Some(expected), Some(file)) = (r.expected_mtime, target.as_ref()) {
        let live = info(file)?;
        let time = ticks(live.ftLastWriteTime);
        if (expected != time && r.mtime != Some(time))
            || r.attrs.is_some_and(|attrs| attrs != live.dwFileAttributes)
        {
            return Err(conflict());
        }
    }
    match classify(current.as_deref(), r.original.as_deref(), &r.written) {
        RestoreAction::Conflict => return Err(conflict()),
        RestoreAction::AlreadyOriginal => {
            if let Some(f) = target.as_ref() {
                if !metadata(f, r)? {
                    if r.phase != "Restoring" && r.expected_mtime.is_none() {
                        return Err(conflict());
                    }
                    if r.phase != "Restoring" {
                        change(db, r, "Restoring", None)?;
                    }
                    restore_metadata(f, r)?;
                }
            }
        }
        RestoreAction::RestoreOriginal => {
            let data = if r.exists {
                Some(r.original_bytes()?)
            } else {
                None
            };
            if r.phase != "Restoring" {
                change(db, r, "Restoring", None)?;
            }
            #[cfg(test)]
            fault("restoring");
            let f = target.as_mut().ok_or_else(conflict)?;
            if let Some(bytes) = data {
                write(f, &bytes, r.original.as_deref().ok_or_else(attention)?)?;
                #[cfg(test)]
                fault("restored_bytes");
                restore_metadata(f, r)?;
            } else {
                delete(f)?;
                drop(target);
                if open(path, false, false, false)?.is_some() {
                    return Err(conflict());
                }
            }
        }
    }
    #[cfg(test)]
    fault("restored_metadata");
    change(db, &load(db, &r.id)?, "Restored", None)
}
pub(super) fn restore_file(db: &mut Connection, id: &str) -> Result<()> {
    let r = load(db, id)?;
    if matches!(r.phase.as_str(), "Restored" | "KeptCurrent") {
        return Ok(());
    }
    let tx = db.transaction().map_err(sql)?;
    if run::pending_resources(&tx, &r.run)? {
        return Err(run::error("OwnershipUnknown"));
    }
    lease(&tx, &r.run, &r.key)?;
    tx.commit().map_err(sql)?;
    let result = restore(db, &r);
    if let Err(e) = &result {
        let cur = load(db, id)?;
        if e.code == "RestoreConflict" || cur.phase != "Restoring" {
            change(db, &cur, "Conflict", None)?;
        }
    }
    result.map_err(|error| {
        if error.code == "RecoveryUnavailable" {
            conflict()
        } else {
            error
        }
    })
}
pub(super) fn restore_run(db: &mut Connection, run: &str) -> Result<()> {
    let mut last = None;
    for id in ids(db, run)? {
        if let Err(e) = restore_file(db, &id) {
            last = Some(e)
        }
    }
    last.map_or(Ok(()), Err)
}
#[derive(Default, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Evidence {
    current_exists: Option<bool>,
    current_identity: Option<String>,
    current_hash: Option<String>,
}
fn inspect(file: Option<&mut File>) -> Result<Evidence> {
    let Some(f) = file else {
        return Ok(Evidence {
            current_exists: Some(false),
            ..Default::default()
        });
    };
    Ok(Evidence {
        current_exists: Some(true),
        current_identity: Some(identity(&info(f)?)),
        current_hash: Some(hash(&read(f)?)),
    })
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecoveryDetail {
    mutation_id: String,
    display_path: String,
    original_exists: bool,
    phase: String,
    decision_rev: i64,
    #[serde(flatten)]
    current: Evidence,
}
pub(super) fn details(db: &Connection, run: &str) -> Result<Vec<RecoveryDetail>> {
    ids(db, run)?
        .iter()
        .map(|id| {
            let r = load(db, id)?;
            let current = (|| {
                let _parent = r.site()?;
                inspect(open(Path::new(&r.path), false, false, false)?.as_mut())
            })()
            .unwrap_or_default();
            let decision_rev = if r.phase == "Conflict" {
                let identity = match current.current_exists {
                    None => Some("unverified"),
                    Some(false) => Some("absent"),
                    Some(true) => current.current_identity.as_deref(),
                };
                let changed = db.execute("UPDATE t_test_env_mutation SET confirmed_identity=?1,confirmed_hash=?2,decision_rev=decision_rev+1 WHERE id=?3 AND decision_rev=?4 AND phase='Conflict' AND (confirmed_identity IS NOT ?1 OR confirmed_hash IS NOT ?2)",params![identity,current.current_hash,r.id,r.rev]).map_err(sql)?;
                r.rev + changed as i64
            } else { r.rev };
            Ok(RecoveryDetail {
                mutation_id: r.id,
                display_path: r.path,
                original_exists: r.exists,
                phase: r.phase,
                decision_rev,
                current,
            })
        })
        .collect()
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KeepRequest {
    pub mutation_id: String,
    decision_rev: i64,
    #[serde(flatten)]
    current: Evidence,
}
pub(super) fn keep(db: &mut Connection, request: KeepRequest) -> Result<String> {
    let r = load(db, &request.mutation_id)?;
    if run::pending_resources(db, &r.run)? {
        return Err(run::error("OwnershipUnknown"));
    }
    if r.phase != "Conflict" || r.rev != request.decision_rev {
        return Err(conflict());
    }
    let _parents = r.site()?;
    let mut target = open(Path::new(&r.path), false, false, false)?;
    let current = inspect(target.as_mut())?;
    let displayed: bool=db.query_row("SELECT confirmed_identity IS ?1 AND confirmed_hash IS ?2 FROM t_test_env_mutation WHERE id=?3",params![current.current_identity.as_deref().unwrap_or("absent"),current.current_hash,r.id],|row|row.get(0)).map_err(sql)?;
    if !displayed || current != request.current {
        return Err(conflict());
    }
    change(db, &r, "KeptCurrent", Some(&current))?;
    Ok(r.run)
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SaveCopyRequest {
    pub mutation_id: String,
    pub destination: String,
}
pub(super) fn save_copy(
    app: &AppHandle,
    db: &Connection,
    request: SaveCopyRequest,
    permit: &crate::shutdown::Permit,
) -> Result<()> {
    let r = load(db, &request.mutation_id)?;
    if r.phase != "Conflict" {
        return Err(conflict());
    }
    let path = Path::new(&request.destination);
    let _parents = parents(path)?;
    let scopes = [Scope {
        path: request.destination.clone(),
        access: "write".into(),
    }];
    let manager = app.state::<WorkspaceManager>();
    let id = manager
        .acquire_recovery(permit, &scopes)
        .map_err(|_| conflict())?;
    let result = (|| {
        let step = manager.begin_step(&id, &scopes).map_err(|_| conflict())?;
        let result = save_original_at(&r, path);
        step.returned();
        result
    })();
    manager
        .finish(
            &id,
            if result.is_ok() {
                "completed"
            } else {
                "failed"
            },
        )
        .map_err(|_| attention())?;
    result
}
fn save_original_at(r: &Record, path: &Path) -> Result<()> {
    let bytes = r.original_bytes()?;
    let mut target = open(path, true, true, true)?.ok_or_else(conflict)?;
    let result = write(
        &mut target,
        &bytes,
        r.original.as_deref().ok_or_else(attention)?,
    );
    if result.is_err() {
        delete(&target)?;
    }
    result
}
#[cfg(test)]
thread_local! {static INJECT:std::cell::Cell<Option<&'static str>>=const{std::cell::Cell::new(None)};}
#[cfg(test)]
fn fault(point: &str) {
    if INJECT.get() == Some(point) {
        INJECT.set(None);
        if std::env::var_os("SMOM_MUTATION_CHILD_DIR").is_some() {
            std::process::exit(73)
        }
        panic!("injected {point}")
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        panic::{catch_unwind, AssertUnwindSafe},
        path::PathBuf,
    };
    struct Fixture {
        root: PathBuf,
        db: Connection,
    }
    impl Fixture {
        fn new() -> Self {
            let root = std::env::temp_dir().join(format!("smom-恢复-{}", uuid::Uuid::new_v4()));
            fs::create_dir(&root).unwrap();
            Self::at(root)
        }
        fn at(root: PathBuf) -> Self {
            let mut db = Connection::open(root.join("store.sqlite")).unwrap();
            db.execute_batch("PRAGMA journal_mode=WAL").unwrap();
            workspace::initialize(&mut db).unwrap();
            super::super::store::migrate(&mut db).unwrap();
            db.execute("INSERT OR IGNORE INTO t_test_env_run
                (id,request_id,request_hash,profile_id,revision,snapshot_json,status,stage,cleanup,created_utc,updated_utc)
                VALUES('test-run','test-request','fixture','test-profile',1,'{}','Starting','Start','Pending','fixture','fixture')", []).unwrap();
            let tx = db.transaction().unwrap();
            workspace::acquire_test(
                &tx,
                "test-instance",
                "test-run",
                &[Scope {
                    path: root.to_str().unwrap().into(),
                    access: "write".into(),
                }],
            )
            .unwrap();
            tx.commit().unwrap();
            Self { root, db }
        }
        fn apply(&mut self, path: &Path, old: Option<&[u8]>, bytes: &[u8]) -> String {
            apply_file(
                &mut self.db,
                "test-run",
                path,
                old.map(hash).as_deref(),
                bytes,
            )
            .unwrap()
        }
        fn reopen(&mut self) {
            self.db = Connection::open(self.root.join("store.sqlite")).unwrap();
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            self.db = Connection::open_in_memory().unwrap();
            let _ = fs::remove_dir_all(&self.root);
        }
    }
    #[test]
    fn phase4_pda_files_restart_after_second_file_conflict() {
        let mut f = Fixture::new();
        let first = f.root.join("webpack.dev.conf.js");
        let second = f.root.join("devLogin.js");
        fs::write(&first, b"original").unwrap();
        fs::write(&second, b"modified").unwrap();
        let before = snapshot_file(&first).unwrap();
        f.apply(&first, Some(b"original"), b"temporary");
        assert!(apply_file(
            &mut f.db,
            "test-run",
            &second,
            Some(&hash(b"original")),
            b"synthetic"
        )
        .is_err());
        f.reopen();
        restore_run(&mut f.db, "test-run").unwrap();
        assert_eq!(before, snapshot_file(&first).unwrap());
        assert_eq!(fs::read(second).unwrap(), b"modified");
    }
    #[test]
    fn phase2_mutation_classification() {
        use RestoreAction::*;
        assert_eq!(classify(None, None, "n"), AlreadyOriginal);
        assert_eq!(classify(Some("n"), None, "n"), RestoreOriginal);
        assert_eq!(classify(None, Some("o"), "n"), Conflict);
        assert_eq!(classify(Some("x"), Some("o"), "n"), Conflict);
    }
    #[test]
    fn phase3_output_equal_bytes_protect_and_restore_original_filetime() {
        let mut fixture = Fixture::new();
        let path = fixture.root.join("output.json");
        let bytes = b"fixture config";
        fs::write(&path, bytes).unwrap();
        let (_, original_time) = snapshot_file(&path).unwrap().unwrap();
        let expected_time = original_time - 50_000_000;
        let id = apply_with_mtime(
            &mut fixture.db,
            "test-run",
            &path,
            Some(&hash(bytes)),
            bytes,
            Some(expected_time),
        )
        .unwrap();
        assert_eq!(snapshot_file(&path).unwrap().unwrap().1, expected_time);
        let held = protect_file(&fixture.db, &path, &hash(bytes), Some(&id)).unwrap();
        assert_eq!(fs::read(&path).unwrap(), bytes);
        assert!(fs::write(&path, b"unexpected").is_err());
        assert!(fs::rename(&path, fixture.root.join("away")).is_err());
        drop(held);
        restore_file(&mut fixture.db, &id).unwrap();
        assert_eq!(
            snapshot_file(&path).unwrap().unwrap(),
            (bytes.to_vec(), original_time)
        );
    }
    #[test]
    fn phase2_mutation_roundtrip() {
        let mut f = Fixture::new();
        for (name, original) in [
            ("缺失", None),
            ("空", Some(&b""[..])),
            ("二进制", Some(&b"synthetic-private-tag-2801\xff\0"[..])),
        ] {
            let p = f.root.join(name);
            if let Some(b) = original {
                fs::write(&p, b).unwrap();
            }
            let id = f.apply(&p, original, b"replacement");
            let rec = load(&f.db, &id).unwrap();
            f.reopen();
            restore_file(&mut f.db, &id).unwrap();
            restore_file(&mut f.db, &id).unwrap();
            if let Some(b) = original {
                assert_eq!(fs::read(&p).unwrap(), b);
                assert!(metadata(&File::open(p).unwrap(), &rec).unwrap());
            } else {
                assert!(!p.exists());
            }
        }
        for entry in fs::read_dir(&f.root)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with("store.sqlite"))
        {
            assert!(!fs::read(entry.path())
                .unwrap()
                .windows(26)
                .any(|w| w == b"synthetic-private-tag-2801"));
        }
    }
    #[test]
    fn phase2_mutation_interruptions() {
        for point in [
            "before_prepare",
            "prepared",
            "created",
            "written",
            "restoring",
            "restored_bytes",
            "restored_metadata",
        ] {
            let mut f = Fixture::new();
            let p = f.root.join("配置");
            let old = (point != "created").then_some(&b"original"[..]);
            if let Some(b) = old {
                fs::write(&p, b).unwrap();
            }
            let during_restore = point.starts_with("restor");
            let id = if during_restore {
                Some(f.apply(&p, old, b"changed"))
            } else {
                None
            };
            INJECT.set(Some(point));
            assert!(
                catch_unwind(AssertUnwindSafe(|| {
                    if let Some(id) = id {
                        restore_file(&mut f.db, &id).unwrap();
                    } else {
                        f.apply(&p, old, b"changed");
                    }
                }))
                .is_err(),
                "{point}"
            );
            f.reopen();
            if point == "created" {
                assert_eq!(
                    restore_run(&mut f.db, "test-run").unwrap_err().code,
                    "RestoreConflict"
                );
                assert!(p.exists());
            } else {
                restore_run(&mut f.db, "test-run").unwrap();
                assert_eq!(fs::read(p).unwrap(), b"original");
            }
        }
    }
    #[test]
    fn phase2_mutation_conflict_and_cipher_binding() {
        let mut f = Fixture::new();
        let p = f.root.join("a");
        let q = f.root.join("b");
        fs::write(&p, b"one").unwrap();
        fs::write(&q, b"two").unwrap();
        let a = f.apply(&p, Some(b"one"), b"written");
        let b = f.apply(&q, Some(b"two"), b"written");
        f.db.execute("UPDATE t_test_env_mutation SET original_cipher=(SELECT original_cipher FROM t_test_env_mutation WHERE id=?1) WHERE id=?2",params![a,b]).unwrap();
        assert_eq!(
            restore_file(&mut f.db, &b).unwrap_err().code,
            "NeedsAttention"
        );
        assert_eq!(fs::read(&q).unwrap(), b"written");
        assert!(load(&f.db, &b).unwrap().original_bytes().is_err());
        fs::rename(&p, f.root.join("former")).unwrap();
        fs::write(&p, b"written").unwrap();
        assert_eq!(
            restore_file(&mut f.db, &a).unwrap_err().code,
            "RestoreConflict"
        );
        let detail = details(&f.db, "test-run").unwrap().remove(0);
        fs::write(&p, b"human").unwrap();
        assert!(keep(
            &mut f.db,
            KeepRequest {
                mutation_id: a.clone(),
                decision_rev: detail.decision_rev,
                current: detail.current
            }
        )
        .is_err());
        let fresh = details(&f.db, "test-run").unwrap().remove(0);
        keep(
            &mut f.db,
            KeepRequest {
                mutation_id: a,
                decision_rev: fresh.decision_rev,
                current: fresh.current,
            },
        )
        .unwrap();
        assert_eq!(fs::read(&p).unwrap(), b"human");
        let tx = f.db.transaction().unwrap();
        lease(&tx, "test-run", &workspace::physical_key(&q, true).unwrap()).unwrap();
    }
    #[test]
    fn phase2_mutation_original_copy_and_external_changes() {
        let mut f = Fixture::new();
        let path = f.root.join("配置");
        let copy = f.root.join("另存");
        let other = f.root.join("第二");
        fs::write(&path, b"original").unwrap();
        fs::write(&other, b"other").unwrap();
        let a = f.apply(&path, Some(b"original"), b"written");
        let b = f.apply(&other, Some(b"other"), b"written");
        fs::write(&path, b"manual").unwrap();
        fs::remove_file(&other).unwrap();
        f.reopen();
        assert!(restore_run(&mut f.db, "test-run").is_err());
        let rec = load(&f.db, &a).unwrap();
        let bad = load(&f.db, &b).unwrap();
        assert_eq!(rec.phase, "Conflict");
        assert_eq!(bad.phase, "Conflict");
        let mut swapped = load(&f.db, &a).unwrap();
        swapped.cipher = bad.cipher;
        assert!(save_original_at(&swapped, &copy).is_err());
        assert!(!copy.exists());
        save_original_at(&rec, &copy).unwrap();
        assert_eq!(fs::read(&copy).unwrap(), b"original");
        fs::write(&copy, b"user-copy").unwrap();
        assert!(save_original_at(&rec, &copy).is_err());
        assert_eq!(fs::read(copy).unwrap(), b"user-copy");
        assert_eq!(fs::read(path).unwrap(), b"manual");
        assert!(!other.exists());
    }
    #[test]
    fn phase2_mutation_exact_timestamp_lock_and_metadata_interference() {
        let mut f = Fixture::new();
        let path = f.root.join("时间");
        fs::write(&path, b"old").unwrap();
        let handle = open(&path, false, true, false).unwrap().unwrap();
        let basic = FILE_BASIC_INFO {
            LastWriteTime: 133438281234567891,
            FileAttributes: FILE_ATTRIBUTE_HIDDEN,
            ..Default::default()
        };
        assert_ne!(
            unsafe {
                SetFileInformationByHandle(
                    handle.as_raw_handle(),
                    FileBasicInfo,
                    (&basic as *const FILE_BASIC_INFO).cast(),
                    std::mem::size_of_val(&basic) as u32,
                )
            },
            0
        );
        drop(handle);
        let id = f.apply(&path, Some(b"old"), b"new");
        let holder = open(&path, false, true, false).unwrap().unwrap();
        assert_eq!(
            restore_file(&mut f.db, &id).unwrap_err().code,
            "RestoreConflict"
        );
        drop(holder);
        INJECT.set(Some("restored_bytes"));
        assert!(catch_unwind(AssertUnwindSafe(|| restore_file(&mut f.db, &id))).is_err());
        let holder = open(&path, false, true, false).unwrap().unwrap();
        assert_eq!(
            restore_file(&mut f.db, &id).unwrap_err().code,
            "RestoreConflict"
        );
        assert_eq!(load(&f.db, &id).unwrap().phase, "Restoring");
        drop(holder);
        restore_file(&mut f.db, &id).unwrap();
        let meta = info(&File::open(&path).unwrap()).unwrap();
        assert_eq!(ticks(meta.ftLastWriteTime), basic.LastWriteTime);
        assert_eq!(meta.dwFileAttributes, basic.FileAttributes);
        let p = f.root.join("人工");
        fs::write(&p, b"old").unwrap();
        let id = f.apply(&p, Some(b"old"), b"new");
        fs::write(&p, b"old").unwrap();
        assert_eq!(
            restore_file(&mut f.db, &id).unwrap_err().code,
            "RestoreConflict"
        );
    }
    #[test]
    fn phase5_recovery_file_crash_windows() {
        const ENV: &str = "SMOM_MUTATION_CHILD_DIR";
        let points = [
            "prepared",
            "written",
            "restored_bytes",
            "restored_metadata",
            "pda_first",
            "pda_second",
        ];
        let pda = ["build/webpack.dev.conf.js", "src/assets/js/devLogin.js"];
        if let Some(dir) = std::env::var_os(ENV) {
            let mut f = Fixture::at(dir.into());
            let index = std::env::var("SMOM_PHASE5_WINDOW")
                .unwrap()
                .parse::<usize>()
                .unwrap();
            let path = f.root.join("config");
            let point = points[index];
            if point.starts_with("pda_") {
                for (n, name) in pda.iter().enumerate() {
                    if n == usize::from(point == "pda_second") {
                        INJECT.set(Some("written"));
                    }
                    f.apply(&f.root.join(name), Some(b"original"), b"patched");
                }
                panic!("missed PDA crash window");
            }
            INJECT.set(Some(point));
            let id = f.apply(&path, Some(b"original"), b"patched");
            restore_file(&mut f.db, &id).unwrap();
            panic!("missed crash window");
        }
        for (i, point) in points.into_iter().enumerate() {
            let dir = std::env::temp_dir().join(format!("smom-phase5-{}", uuid::Uuid::new_v4()));
            fs::create_dir(&dir).unwrap();
            let file = dir.join("config");
            fs::write(&file, b"original").unwrap();
            let baseline = snapshot_file(&file).unwrap();
            let pda_files = pda.map(|name| {
                let path = dir.join(name);
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(&path, b"original").unwrap();
                let before = snapshot_file(&path).unwrap();
                let attrs = info(&File::open(&path).unwrap()).unwrap().dwFileAttributes;
                (path, before, attrs)
            });
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .arg("phase5_recovery_file_crash_windows")
                .env(ENV, &dir)
                .env("SMOM_PHASE5_WINDOW", i.to_string())
                .status()
                .unwrap();
            assert_eq!(status.code(), Some(73), "{point}");
            let mut f = Fixture {
                db: Connection::open(dir.join("store.sqlite")).unwrap(),
                root: dir,
            };
            let leases = |db: &Connection| {
                db.query_row("SELECT COUNT(*) FROM t_workspace_lease", [], |r| {
                    r.get::<_, i64>(0)
                })
                .unwrap()
            };
            assert!(leases(&f.db) > 0);
            if point.starts_with("pda_") {
                assert_eq!(fs::read(&pda_files[0].0).unwrap(), b"patched");
                assert_eq!(
                    fs::read(&pda_files[1].0).unwrap(),
                    if point == "pda_second" {
                        &b"patched"[..]
                    } else {
                        &b"original"[..]
                    }
                );
            }
            // This fixture uses a synthetic non-UUID owner; the run tests cover claim_cleanup.
            f.db.execute(
                "UPDATE t_test_env_run SET status='Stopping' WHERE id='test-run'",
                [],
            )
            .unwrap();
            restore_run(&mut f.db, "test-run").unwrap();
            run::finish_cleanup(&mut f.db, "test-run").unwrap();
            assert_eq!(baseline, snapshot_file(&file).unwrap(), "{point}");
            assert_eq!(leases(&f.db), 0);
            for (path, before, attrs) in pda_files {
                assert_eq!(snapshot_file(&path).unwrap(), before);
                assert_eq!(
                    info(&File::open(&path).unwrap()).unwrap().dwFileAttributes,
                    attrs
                );
            }
            assert!(run::unfinished(&f.db).unwrap().is_empty());
        }
    }

    #[test]
    fn phase2_mutation_process_exit() {
        const ENV: &str = "SMOM_MUTATION_CHILD_DIR";
        if let Some(dir) = std::env::var_os(ENV) {
            let mut f = Fixture::at(dir.into());
            let p = f.root.join("config");
            fs::write(&p, b"old").unwrap();
            INJECT.set(Some("written"));
            f.apply(&p, Some(b"old"), b"new");
            panic!("exit point missed");
        }
        let dir = std::env::temp_dir().join(format!("smom-exit-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&dir).unwrap();
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["phase2_mutation_process_exit", "--nocapture"])
            .env(ENV, &dir)
            .status()
            .unwrap();
        assert_eq!(status.code(), Some(73));
        let mut f = Fixture {
            db: Connection::open(dir.join("store.sqlite")).unwrap(),
            root: dir,
        };
        assert_eq!(fs::read(f.root.join("config")).unwrap(), b"new");
        restore_run(&mut f.db, "test-run").unwrap();
        assert_eq!(fs::read(f.root.join("config")).unwrap(), b"old");
    }
}
