use crate::cmd_module::ssh_pool;
use ssh2::Sftp;
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, UNIX_EPOCH};
use tauri::Emitter;
use walkdir::WalkDir;

/// 单次写入 SFTP 的数据块大小（1MB）
const UPLOAD_CHUNK_SIZE: usize = 1024 * 1024;

/// 上传进度事件名
pub const UPLOAD_PROGRESS_EVENT: &str = "publish://upload-progress";

/// 上传取消消息（前端据此区分「用户主动中断」与真实传输失败）
pub const UPLOAD_CANCELLED_MSG: &str = "上传已取消";

/// 兼容未传 tab_id 调用方的全局取消标志
static GLOBAL_UPLOAD_CANCELLED: AtomicBool = AtomicBool::new(false);

/// 当前活跃中的上传任务数量，用于判断最后一个任务退出时重置全局取消标志
static ACTIVE_UPLOAD_COUNT: AtomicUsize = AtomicUsize::new(0);

/// 按 tab_id 隔离的取消注册表（避免本地手动发布与并行定时发布互相干扰）
static CANCELLED_TABS: OnceLock<Mutex<HashMap<String, Instant>>> = OnceLock::new();

fn cancelled_tabs() -> &'static Mutex<HashMap<String, Instant>> {
    CANCELLED_TABS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// 取消正在进行的目录上传：传入 tab_id 时仅中断对应上传，不传则触发全局取消
#[tauri::command]
pub fn cancel_sync_upload(tab_id: Option<String>) {
    if let Some(id) = tab_id.filter(|s| !s.is_empty()) {
        if let Ok(mut map) = cancelled_tabs().lock() {
            if map.len() > 64 {
                let ttl = Duration::from_secs(300);
                map.retain(|_, ts| ts.elapsed() < ttl);
            }
            map.insert(id, Instant::now());
        }
    } else if ACTIVE_UPLOAD_COUNT.load(Ordering::SeqCst) > 0 {
        GLOBAL_UPLOAD_CANCELLED.store(true, Ordering::SeqCst);
    }
}

fn is_upload_cancelled(tab_id: Option<&str>) -> bool {
    if GLOBAL_UPLOAD_CANCELLED.load(Ordering::SeqCst) {
        return true;
    }
    if let Some(id) = tab_id {
        if let Ok(map) = cancelled_tabs().lock() {
            return map.contains_key(id);
        }
    }
    false
}

/// 离开 exec_sync_dir_to_server 时自动清理本次上传的取消记录，防止残留或泄漏
struct CancelScopeGuard {
    tab_id: Option<String>,
}

impl CancelScopeGuard {
    fn new(tab_id: Option<String>) -> Self {
        ACTIVE_UPLOAD_COUNT.fetch_add(1, Ordering::SeqCst);
        Self { tab_id }
    }
}

impl Drop for CancelScopeGuard {
    fn drop(&mut self) {
        if let Some(id) = self.tab_id.as_deref() {
            if let Ok(mut map) = cancelled_tabs().lock() {
                map.remove(id);
            }
        }
        if ACTIVE_UPLOAD_COUNT.fetch_sub(1, Ordering::SeqCst) == 1 {
            GLOBAL_UPLOAD_CANCELLED.store(false, Ordering::SeqCst);
        }
    }
}

#[derive(serde::Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct UploadSyncResult {
    pub total: u32,
    pub uploaded: u32,
    pub skipped: u32,
    pub bytes: u64,
    pub scan_ms: u64,
    pub transfer_ms: u64,
}

#[derive(serde::Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct UploadProgressPayload {
    tab_id: Option<String>,
    current: u32,
    total: u32,
    uploaded: u32,
    skipped: u32,
    file_name: String,
}

struct LocalUploadFile {
    relative_path: String,
    size: u64,
    mtime: u64,
}

struct RemoteFileMeta {
    size: u64,
    mtime: Option<u64>,
}

/// 增量上传目录到服务器（参数即前端 invoke 的扁平字段契约，保留扁平签名并显式放行 clippy）
#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub async fn sync_dir_to_server(
    app: tauri::AppHandle,
    local_dir: String,
    remote_dir: String,
    username: String,
    password: String,
    server: String,
    tab_id: Option<String>,
    force: Option<bool>,
) -> Result<UploadSyncResult, String> {
    tauri::async_runtime::spawn_blocking(move || {
        exec_sync_dir_to_server(
            &app,
            &local_dir,
            &remote_dir,
            &username,
            &password,
            &server,
            tab_id.as_deref(),
            force.unwrap_or(false),
        )
    })
    .await
    .map_err(|e| format!("上传任务异常终止：{}", e))?
}

#[allow(clippy::too_many_arguments)]
fn exec_sync_dir_to_server(
    app: &tauri::AppHandle,
    local_dir: &str,
    remote_dir: &str,
    username: &str,
    password: &str,
    server: &str,
    tab_id: Option<&str>,
    force: bool,
) -> Result<UploadSyncResult, String> {
    let normalized_tab_id = tab_id.filter(|s| !s.is_empty());
    let _cancel_guard = CancelScopeGuard::new(normalized_tab_id.map(str::to_string));

    let local_root = Path::new(local_dir);
    if !local_root.is_dir() {
        return Err(format!("本地目录不存在：{}", local_dir));
    }
    if remote_dir.trim().is_empty() {
        return Err("远程目录不能为空".to_string());
    }

    let scan_started = Instant::now();

    let mut files: Vec<LocalUploadFile> = Vec::new();
    let mut dirs: Vec<String> = Vec::new();
    for entry in WalkDir::new(local_root) {
        let entry = entry.map_err(|e| format!("无法读取本地目录条目：{}", e))?;
        let relative = match entry.path().strip_prefix(local_root) {
            Ok(p) => p,
            Err(_) => continue,
        };
        if relative.as_os_str().is_empty() {
            continue;
        }
        let relative_path = relative.to_string_lossy().replace('\\', "/");
        if entry.file_type().is_dir() {
            dirs.push(relative_path);
        } else if entry.file_type().is_file() {
            let metadata = entry
                .metadata()
                .map_err(|e| format!("无法读取文件信息[{}]：{}", relative_path, e))?;
            let mtime = metadata
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_secs())
                .unwrap_or(0);
            files.push(LocalUploadFile {
                relative_path,
                size: metadata.len(),
                mtime,
            });
        }
    }

    let total = files.len() as u32;
    let mut stats = UploadSyncResult {
        total,
        uploaded: 0,
        skipped: 0,
        bytes: 0,
        scan_ms: 0,
        transfer_ms: 0,
    };

    if is_upload_cancelled(normalized_tab_id) {
        return Err(UPLOAD_CANCELLED_MSG.to_string());
    }

    if files.is_empty() && dirs.is_empty() {
        stats.scan_ms = scan_started.elapsed().as_millis() as u64;
        return Ok(stats);
    }

    let remote_root_str = normalize_remote_root(remote_dir);
    let remote_root = Path::new(&remote_root_str);
    let shared = ssh_pool::get_session(username, password, server)?;
    let mut last_emit: Option<Instant> = None;

    let outcome: Result<(), String> = (|| {
        let mut entry = shared.lock().map_err(|_| "SSH 会话锁中毒".to_string())?;
        {
            let sftp = entry
                .session
                .sftp()
                .map_err(|e| format!("无法创建 SFTP 会话: {}", e))?;

            let mut remote_files: HashMap<String, RemoteFileMeta> = HashMap::new();
            let mut known_dirs: HashSet<String> = HashSet::new();
            if sftp.stat(remote_root).is_ok_and(|md| md.is_dir()) {
                known_dirs.insert(remote_root_str.clone());
                if !force {
                    let (wanted_files, descend_dirs) = build_scan_scope(&remote_root_str, &files);
                    scan_remote_for_local(
                        &sftp,
                        remote_root,
                        normalized_tab_id,
                        &wanted_files,
                        &descend_dirs,
                        &mut remote_files,
                        &mut known_dirs,
                    )?;
                }
            }

            ensure_dir_cached(&sftp, remote_root, &mut known_dirs)?;
            for dir in &dirs {
                if is_upload_cancelled(normalized_tab_id) {
                    return Err(UPLOAD_CANCELLED_MSG.to_string());
                }
                let remote_dir_path = join_remote_path(&remote_root_str, dir);
                ensure_dir_cached(&sftp, &remote_dir_path, &mut known_dirs)?;
            }

            stats.scan_ms = scan_started.elapsed().as_millis() as u64;
            let transfer_started = Instant::now();

            for (idx, file) in files.iter().enumerate() {
                // 逐文件边界检查取消标志：单个文件写入不会被截断
                if is_upload_cancelled(normalized_tab_id) {
                    return Err(UPLOAD_CANCELLED_MSG.to_string());
                }
                let remote_file_path = join_remote_path(&remote_root_str, &file.relative_path);
                if let Some(parent) = remote_file_path.parent() {
                    ensure_dir_cached(&sftp, parent, &mut known_dirs)?;
                }

                let need_upload = force
                    || requires_upload(remote_files.get(&remote_key(&remote_file_path)), file);
                if need_upload {
                    let local_file_path = local_root.join(&file.relative_path);
                    upload_file(&local_file_path, &remote_file_path, &sftp)?;
                    stats.uploaded += 1;
                    stats.bytes += file.size;
                } else {
                    stats.skipped += 1;
                }

                let current = (idx as u32) + 1;
                if current == total
                    || last_emit.is_none_or(|t| t.elapsed() >= Duration::from_millis(100))
                {
                    let _ = app.emit(
                        UPLOAD_PROGRESS_EVENT,
                        UploadProgressPayload {
                            tab_id: normalized_tab_id.map(str::to_string),
                            current,
                            total,
                            uploaded: stats.uploaded,
                            skipped: stats.skipped,
                            file_name: file.relative_path.clone(),
                        },
                    );
                    last_emit = Some(Instant::now());
                }
            }

            stats.transfer_ms = transfer_started.elapsed().as_millis() as u64;
        }
        entry.last_used = Instant::now();
        Ok(())
    })();

    match outcome {
        Ok(()) => Ok(stats),
        Err(e) => {
            // 用户主动取消：会话本身健康，保留在池内供恢复或下一服务复用
            if e != UPLOAD_CANCELLED_MSG {
                ssh_pool::invalidate(username, server);
            }
            Err(e)
        }
    }
}

/// 规范化远端路径：统一使用 `/` 分隔并去除尾部多余 `/`（保留 `/` 根和 `X:/` 盘符根）
fn normalize_remote_root(remote_dir: &str) -> String {
    let unified = remote_dir.replace('\\', "/");
    let trimmed = unified.trim_end_matches('/');
    if trimmed.is_empty() {
        "/".to_string()
    } else if trimmed.len() == 2 && trimmed.ends_with(':') {
        format!("{}/", trimmed)
    } else {
        trimmed.to_string()
    }
}

/// 以 `/` 拼接远端路径（避免 Windows 宿主上 `Path::join` 产生 `\` 污染 Linux 远端路径）
fn join_remote_path(root: &str, relative: &str) -> PathBuf {
    let rel = relative.replace('\\', "/");
    let rel = rel.trim_start_matches('/');
    if rel.is_empty() {
        PathBuf::from(root)
    } else if root.ends_with('/') {
        PathBuf::from(format!("{}{}", root, rel))
    } else {
        PathBuf::from(format!("{}/{}", root, rel))
    }
}

fn remote_key(path: &Path) -> String {
    normalize_remote_root(&path.to_string_lossy())
}

fn build_scan_scope(
    remote_root: &str,
    files: &[LocalUploadFile],
) -> (HashSet<String>, HashSet<String>) {
    let mut wanted_files: HashSet<String> = HashSet::with_capacity(files.len());
    let mut descend_dirs: HashSet<String> = HashSet::new();
    for file in files {
        wanted_files.insert(remote_key(&join_remote_path(remote_root, &file.relative_path)));
        let mut parent = Path::new(&file.relative_path).parent();
        while let Some(dir) = parent {
            if dir.as_os_str().is_empty() {
                break;
            }
            let dir_rel = dir.to_string_lossy().replace('\\', "/");
            if !descend_dirs.insert(remote_key(&join_remote_path(remote_root, &dir_rel))) {
                break;
            }
            parent = dir.parent();
        }
    }
    (wanted_files, descend_dirs)
}

fn scan_remote_for_local(
    sftp: &Sftp,
    dir: &Path,
    tab_id: Option<&str>,
    wanted_files: &HashSet<String>,
    descend_dirs: &HashSet<String>,
    files: &mut HashMap<String, RemoteFileMeta>,
    dirs: &mut HashSet<String>,
) -> Result<(), String> {
    if is_upload_cancelled(tab_id) {
        return Err(UPLOAD_CANCELLED_MSG.to_string());
    }
    let entries = sftp
        .readdir(dir)
        .map_err(|e| format!("无法读取远程目录[{}]：{}", dir.display(), e))?;
    for (path, stat) in entries {
        let name = match path.file_name().and_then(|n| n.to_str()) {
            Some(name) => name,
            None => continue,
        };
        if name == "." || name == ".." {
            continue;
        }
        let key = remote_key(&path);
        if stat.is_dir() {
            dirs.insert(key.clone());
            if descend_dirs.contains(&key) {
                scan_remote_for_local(
                    sftp,
                    Path::new(&key),
                    tab_id,
                    wanted_files,
                    descend_dirs,
                    files,
                    dirs,
                )?;
            }
        } else if wanted_files.contains(&key) {
            files.insert(
                key,
                RemoteFileMeta {
                    size: stat.size.unwrap_or(0),
                    mtime: stat.mtime,
                },
            );
        }
    }
    Ok(())
}

fn requires_upload(remote_meta: Option<&RemoteFileMeta>, file: &LocalUploadFile) -> bool {
    match remote_meta {
        Some(meta) => {
            let same_size = meta.size == file.size;
            let remote_not_older = meta
                .mtime
                .is_some_and(|mtime| mtime.saturating_add(2) >= file.mtime);
            !(same_size && remote_not_older)
        }
        None => true,
    }
}

fn ensure_dir_cached(
    sftp: &Sftp,
    path: &Path,
    known_dirs: &mut HashSet<String>,
) -> Result<(), String> {
    if path.as_os_str().is_empty() {
        return Ok(());
    }
    let key = remote_key(path);
    if known_dirs.contains(&key) {
        return Ok(());
    }
    remote_ensure_dir(sftp, Path::new(&key))?;
    known_dirs.insert(key);
    Ok(())
}

fn remote_ensure_dir(sftp: &Sftp, path: &Path) -> Result<(), String> {
    if path.as_os_str().is_empty() {
        return Ok(());
    }
    if sftp.stat(path).is_ok_and(|md| md.is_dir()) {
        return Ok(());
    }
    if let Some(parent) = path.parent().filter(|p| *p != path) {
        remote_ensure_dir(sftp, parent)?;
    }
    match sftp.mkdir(path, 0o755) {
        Ok(_) => Ok(()),
        Err(e) => {
            if sftp.stat(path).is_ok_and(|m| m.is_dir()) {
                Ok(())
            } else {
                Err(format!("无法创建远程目录 {:?}: {}", path, e))
            }
        }
    }
}

fn upload_file(local_path: &Path, remote_path: &Path, sftp: &Sftp) -> Result<(), String> {
    let mut local_file = File::open(local_path)
        .map_err(|e| format!("无法打开本地文件[{}]：{}", local_path.display(), e))?;
    let mut remote_file = sftp
        .create(remote_path)
        .map_err(|e| format!("无法创建远程文件[{}]：{}", remote_path.display(), e))?;
    let mut buffer = vec![0u8; UPLOAD_CHUNK_SIZE];
    loop {
        let read_len = local_file
            .read(&mut buffer)
            .map_err(|e| format!("读取本地文件[{}]失败：{}", local_path.display(), e))?;
        if read_len == 0 {
            break;
        }
        remote_file
            .write_all(&buffer[..read_len])
            .map_err(|e| format!("上传文件[{}]失败：{}", remote_path.display(), e))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn local_file(relative_path: &str) -> LocalUploadFile {
        LocalUploadFile {
            relative_path: relative_path.to_string(),
            size: 1024,
            mtime: 1000,
        }
    }

    #[test]
    fn scan_scope_only_covers_local_files() {
        let files = vec![
            local_file("WebApiHost.dll"),
            local_file("Resources/appsettings.json"),
            local_file("Resources/Views/index.html"),
        ];
        let (wanted, descend) = build_scan_scope("/opt/smom/webapihost", &files);
        assert_eq!(wanted.len(), 3);
        assert!(wanted.contains("/opt/smom/webapihost/WebApiHost.dll"));
        assert!(wanted.contains("/opt/smom/webapihost/Resources/appsettings.json"));
        assert_eq!(descend.len(), 2);
        assert!(descend.contains("/opt/smom/webapihost/Resources"));
        assert!(descend.contains("/opt/smom/webapihost/Resources/Views"));
    }

    #[test]
    fn scan_scope_collects_all_ancestors() {
        let files = vec![local_file("a/b/c/deep.dll")];
        let (_, descend) = build_scan_scope("/opt/x", &files);
        assert_eq!(descend.len(), 3);
        for dir in ["/opt/x/a", "/opt/x/a/b", "/opt/x/a/b/c"] {
            assert!(descend.contains(dir), "缺少祖先目录 {dir}");
        }
    }

    #[test]
    fn requires_upload_checks_size_and_mtime_tolerance() {
        let file = local_file("A.dll");
        assert!(requires_upload(None, &file));
        assert!(!requires_upload(
            Some(&RemoteFileMeta {
                size: 1024,
                mtime: Some(998),
            }),
            &file
        ));
        assert!(requires_upload(
            Some(&RemoteFileMeta {
                size: 1024,
                mtime: Some(997),
            }),
            &file
        ));
        assert!(requires_upload(
            Some(&RemoteFileMeta {
                size: 2048,
                mtime: Some(1000),
            }),
            &file
        ));
        assert!(requires_upload(
            Some(&RemoteFileMeta {
                size: 1024,
                mtime: None,
            }),
            &file
        ));
    }

    #[test]
    fn normalize_and_join_remote_path_handles_slashes_and_windows_drives() {
        assert_eq!(normalize_remote_root("/opt/smom/app/"), "/opt/smom/app");
        assert_eq!(
            normalize_remote_root("D:\\smom\\WebApiHost\\"),
            "D:/smom/WebApiHost"
        );
        assert_eq!(normalize_remote_root("D:\\"), "D:/");
        assert_eq!(normalize_remote_root("/"), "/");
        assert_eq!(
            join_remote_path("/opt/smom/app", "Resources/appsettings.json").to_string_lossy(),
            "/opt/smom/app/Resources/appsettings.json"
        );
        assert_eq!(
            join_remote_path("D:/", "WebApiHost.dll").to_string_lossy(),
            "D:/WebApiHost.dll"
        );
    }

    static TEST_CANCEL_MUTEX: Mutex<()> = Mutex::new(());

    #[test]
    fn cancel_is_isolated_per_tab_id() {
        let _lock = TEST_CANCEL_MUTEX.lock().unwrap_or_else(|e| e.into_inner());
        let tab_a = "test_cancel_tab_a";
        let tab_b = "test_cancel_tab_b";
        {
            let _guard_a = CancelScopeGuard::new(Some(tab_a.to_string()));
            cancel_sync_upload(Some(tab_a.to_string()));
            assert!(is_upload_cancelled(Some(tab_a)));
            assert!(!is_upload_cancelled(Some(tab_b)));
        }
        assert!(!is_upload_cancelled(Some(tab_a)));
    }

    #[test]
    fn global_cancel_does_not_stick_after_tab_scoped_upload_exits() {
        let _lock = TEST_CANCEL_MUTEX.lock().unwrap_or_else(|e| e.into_inner());
        cancel_sync_upload(None);
        {
            let _guard_first = CancelScopeGuard::new(Some("test_global_tab_1".to_string()));
            assert!(!is_upload_cancelled(Some("test_global_tab_1")));

            cancel_sync_upload(None);
            assert!(is_upload_cancelled(Some("test_global_tab_1")));
        }
        let _guard_next = CancelScopeGuard::new(Some("test_global_tab_2".to_string()));
        assert!(!is_upload_cancelled(Some("test_global_tab_2")));
    }
}
