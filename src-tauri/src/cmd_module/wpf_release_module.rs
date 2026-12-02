use fs2::available_space;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};
use walkdir::WalkDir;
use zip::ZipArchive;

const REQUIRED_FREE_SPACE: u64 = 1024 * 1024 * 1024;
const FAILED_RETENTION_MS: i64 = 7 * 24 * 60 * 60 * 1000;
const SUCCESS_RETENTION_COUNT: usize = 3;
static ARCHIVE_WRITE_LOCK: Mutex<()> = Mutex::new(());

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchivedFile {
    pub path: String,
    pub file_name: String,
    pub role: String,
    pub remote_path: String,
    pub sha256: String,
    pub size: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunInfo {
    pub run_id: String,
    pub project_name: String,
    pub environment: i64,
    pub server_id: i64,
    pub remote_path: String,
    pub archive_dir: String,
    pub status: String,
    pub pinned: bool,
    pub files: Vec<ArchivedFile>,
    pub recovery_paths: Vec<String>,
    pub updated_at: i64,
    pub finished_at: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PruneReport {
    pub removed_runs: Vec<String>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StagedFile {
    pub staged_path: String,
    pub remote_path: String,
    pub sha256: String,
    pub previous_sha256: Option<String>,
    pub is_manifest: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PromotionResult {
    pub status: String,
    pub message: String,
    pub lock_path: String,
    pub live_paths: Vec<String>,
    pub staged_paths: Vec<String>,
    pub rollback_paths: Vec<String>,
    pub failed_paths: Vec<String>,
    pub recovery_paths: Vec<String>,
    pub warnings: Vec<String>,
}

/// 测试替身与 SFTP 适配器共用的远程文件操作接口。
pub trait RemoteFileOps {
    fn sha256(&self, path: &Path) -> Result<String, String>;
    fn exists(&self, path: &Path) -> Result<bool, String>;
    fn rename(&mut self, from: &Path, to: &Path) -> Result<(), String>;
    fn remove(&mut self, path: &Path) -> Result<(), String>;
    fn acquire_lock(&mut self, path: &Path, run_id: &str) -> Result<(), String>;
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

fn unique_suffix() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    format!("{}_{}", std::process::id(), nanos)
}

fn validate_run_id(run_id: &str) -> Result<(), String> {
    if run_id.is_empty()
        || !run_id.chars().all(|character| {
            character.is_ascii_alphanumeric() || character == '_' || character == '-'
        })
    {
        return Err("runId 仅允许字母、数字、下划线和短横线".to_string());
    }
    Ok(())
}

fn validate_file_name(file_name: &str) -> Result<(), String> {
    if file_name.is_empty()
        || file_name == "."
        || file_name == ".."
        || file_name.contains("..")
        || file_name.contains('/')
        || file_name.contains('\\')
        || Path::new(file_name).is_absolute()
        || Path::new(file_name).components().count() != 1
    {
        return Err("归档文件名必须是安全的单个文件名".to_string());
    }
    Ok(())
}

fn archive_run_dir(archive_root: &Path, server_id: i64, run_id: &str) -> Result<PathBuf, String> {
    if server_id <= 0 {
        return Err("serverId 必须是正整数".to_string());
    }
    validate_run_id(run_id)?;
    Ok(archive_root.join(server_id.to_string()).join(run_id))
}

fn run_info_path(run_dir: &Path) -> PathBuf {
    run_dir.join("run.json")
}

fn read_run_info(run_dir: &Path, server_id: i64, run_id: &str) -> Result<RunInfo, String> {
    let path = run_info_path(run_dir);
    let bytes = fs::read(&path)
        .map_err(|error| format!("读取归档批次元数据失败 {}：{}", path.display(), error))?;
    let mut info: RunInfo = serde_json::from_slice(&bytes)
        .map_err(|error| format!("解析归档批次元数据失败 {}：{}", path.display(), error))?;
    if info.server_id != server_id || info.run_id != run_id {
        return Err(format!("归档批次元数据与目录不匹配：{}", run_dir.display()));
    }
    info.archive_dir = run_dir.to_string_lossy().into_owned();
    Ok(info)
}

fn atomic_replace(source: &Path, destination: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        const MOVEFILE_REPLACE_EXISTING: u32 = 0x1;
        const MOVEFILE_WRITE_THROUGH: u32 = 0x8;
        #[link(name = "Kernel32")]
        extern "system" {
            fn MoveFileExW(existing: *const u16, new: *const u16, flags: u32) -> i32;
        }
        let source_wide: Vec<u16> = source.as_os_str().encode_wide().chain(Some(0)).collect();
        let destination_wide: Vec<u16> = destination
            .as_os_str()
            .encode_wide()
            .chain(Some(0))
            .collect();
        let succeeded = unsafe {
            MoveFileExW(
                source_wide.as_ptr(),
                destination_wide.as_ptr(),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            )
        };
        if succeeded == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        fs::rename(source, destination)
    }
}

fn write_run_info(run_dir: &Path, info: &RunInfo) -> Result<(), String> {
    fs::create_dir_all(run_dir).map_err(|error| format!("创建归档批次目录失败：{}", error))?;
    let destination = run_info_path(run_dir);
    let temp_path = run_dir.join(format!(".run.{}.tmp", unique_suffix()));
    let bytes = serde_json::to_vec_pretty(info)
        .map_err(|error| format!("序列化归档元数据失败：{}", error))?;
    let write_result = (|| -> io::Result<()> {
        let mut temp_file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp_path)?;
        temp_file.write_all(&bytes)?;
        temp_file.sync_all()?;
        atomic_replace(&temp_path, &destination)?;
        Ok(())
    })();
    if let Err(error) = write_result {
        let _ = fs::remove_file(&temp_path);
        return Err(format!("原子写入归档批次元数据失败：{}", error));
    }
    Ok(())
}

fn hash_file(path: &Path) -> Result<(u64, String), String> {
    let mut file = File::open(path)
        .map_err(|error| format!("打开归档源文件失败 {}：{}", path.display(), error))?;
    let mut hasher = Sha256::new();
    let mut size = 0_u64;
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|error| format!("读取归档源文件失败 {}：{}", path.display(), error))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
        size = size.saturating_add(read as u64);
    }
    let hash = hasher
        .finalize()
        .iter()
        .map(|byte| format!("{:02x}", byte))
        .collect();
    Ok((size, hash))
}

fn validate_zip(path: &Path) -> Result<(), String> {
    let file =
        File::open(path).map_err(|error| format!("打开 ZIP 失败 {}：{}", path.display(), error))?;
    let mut archive = ZipArchive::new(file)
        .map_err(|error| format!("读取 ZIP 目录失败 {}：{}", path.display(), error))?;
    for index in 0..archive.len() {
        let mut entry = archive
            .by_index(index)
            .map_err(|error| format!("读取 ZIP 条目失败 {}：{}", path.display(), error))?;
        io::copy(&mut entry, &mut io::sink())
            .map_err(|error| format!("ZIP 条目校验失败 {}：{}", path.display(), error))?;
    }
    Ok(())
}

fn hard_link_or_copy_with<F>(source: &Path, destination: &Path, hard_link: F) -> io::Result<bool>
where
    F: FnOnce(&Path, &Path) -> io::Result<()>,
{
    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent)?;
    }
    match hard_link(source, destination) {
        Ok(()) => Ok(true),
        Err(_) => fs::copy(source, destination).map(|_| false),
    }
}

fn find_matching_archive_file(
    archive_root: &Path,
    destination: &Path,
    expected_size: u64,
    expected_hash: &str,
) -> Option<PathBuf> {
    for entry in WalkDir::new(archive_root)
        .follow_links(false)
        .into_iter()
        .filter_map(Result::ok)
    {
        if !entry.file_type().is_file() || entry.path() == destination {
            continue;
        }
        if entry.metadata().ok()?.len() != expected_size {
            continue;
        }
        if hash_file(entry.path())
            .map(|(_, hash)| hash == expected_hash)
            .unwrap_or(false)
        {
            return Some(entry.path().to_path_buf());
        }
    }
    None
}

fn copy_or_reuse_archive_file(
    source: &Path,
    destination: &Path,
    archive_root: &Path,
    expected_size: u64,
    expected_hash: &str,
) -> Result<(), String> {
    let parent = destination
        .parent()
        .ok_or_else(|| "归档目标路径无父目录".to_string())?;
    fs::create_dir_all(parent).map_err(|error| format!("创建归档目录失败：{}", error))?;
    let temp_path = parent.join(format!(".archive.{}.tmp", unique_suffix()));
    let reusable =
        find_matching_archive_file(archive_root, destination, expected_size, expected_hash);
    let copy_result = if let Some(existing) = reusable {
        hard_link_or_copy_with(&existing, &temp_path, |from, to| fs::hard_link(from, to))
            .map(|_| ())
            .map_err(|error| format!("复用归档文件失败：{}", error))
    } else {
        fs::copy(source, &temp_path)
            .map(|_| ())
            .map_err(|error| format!("复制归档文件失败：{}", error))
    };
    if let Err(error) = copy_result {
        let _ = fs::remove_file(&temp_path);
        return Err(error);
    }
    let copied = hash_file(&temp_path)?;
    if copied.0 != expected_size || copied.1 != expected_hash {
        let _ = fs::remove_file(&temp_path);
        return Err("归档副本大小或 SHA-256 与源文件不一致".to_string());
    }
    if let Err(error) = fs::rename(&temp_path, destination) {
        let _ = fs::remove_file(&temp_path);
        return Err(format!("切换归档临时文件失败：{}", error));
    }
    Ok(())
}

fn is_verified_rollback_bundle(info: &RunInfo) -> bool {
    let has_zip = info.files.iter().any(|file| {
        file.role == "previous" && file.file_name.to_ascii_lowercase().ends_with(".zip")
    });
    let has_manifest = info
        .files
        .iter()
        .any(|file| file.role == "previous" && file.file_name.eq_ignore_ascii_case("Manifest.xml"));
    has_zip && has_manifest
}

fn is_safe_status(status: &str) -> bool {
    matches!(
        status,
        "inProgress" | "success" | "failed" | "needsAttention"
    )
}

#[tauri::command]
pub async fn wpf_archive_file(
    archive_root: &str,
    project_name: &str,
    environment: i64,
    server_id: i64,
    remote_path: &str,
    run_id: &str,
    role: &str,
    source_path: &str,
    file_name: &str,
) -> Result<ArchivedFile, String> {
    if !matches!(role, "previous" | "candidate") {
        return Err("归档角色只允许 previous 或 candidate".to_string());
    }
    validate_file_name(file_name)?;
    validate_remote_path(remote_path)?;
    let remote_file_name = remote_path
        .rsplit(|character| character == '/' || character == '\\')
        .next()
        .unwrap_or("");
    if remote_file_name != file_name {
        return Err("归档文件名必须与正式远程路径文件名一致".to_string());
    }
    let (remote_directory, _) = remote_parent(remote_path)?;
    let run_dir = archive_run_dir(Path::new(archive_root), server_id, run_id)?;
    let source = Path::new(source_path);
    if !source.is_file() {
        return Err(format!(
            "归档源文件不存在或不是普通文件：{}",
            source.display()
        ));
    }
    if source.file_name().and_then(|name| name.to_str()) != Some(file_name) {
        return Err("归档文件名必须与源文件名一致".to_string());
    }
    let (size, sha256) = hash_file(source)?;
    if file_name.eq_ignore_ascii_case("Manifest.xml") && size == 0 {
        return Err("Manifest.xml 为空，不能归档".to_string());
    }
    if file_name.to_ascii_lowercase().ends_with(".zip") {
        validate_zip(source)?;
    }

    let archive_root = Path::new(archive_root);
    let _guard = ARCHIVE_WRITE_LOCK
        .lock()
        .map_err(|_| "归档操作锁中毒".to_string())?;
    fs::create_dir_all(archive_root).map_err(|error| format!("创建归档根目录失败：{}", error))?;
    let free_space = available_space(archive_root)
        .map_err(|error| format!("检查归档剩余空间失败：{}", error))?;
    let required_space = size
        .checked_add(REQUIRED_FREE_SPACE)
        .ok_or_else(|| "归档所需剩余空间计算溢出".to_string())?;
    if free_space < required_space {
        return Err(format!(
            "归档空间不足：需要至少 {} 字节可用空间",
            required_space
        ));
    }

    fs::create_dir_all(&run_dir).map_err(|error| format!("创建归档批次目录失败：{}", error))?;
    let mut info = if run_info_path(&run_dir).is_file() {
        read_run_info(&run_dir, server_id, run_id)?
    } else {
        RunInfo {
            run_id: run_id.to_string(),
            project_name: project_name.to_string(),
            environment,
            server_id,
            remote_path: remote_directory.clone(),
            archive_dir: run_dir.to_string_lossy().into_owned(),
            status: "inProgress".to_string(),
            pinned: false,
            files: Vec::new(),
            recovery_paths: Vec::new(),
            updated_at: now_ms(),
            finished_at: None,
        }
    };
    if info.project_name != project_name
        || info.environment != environment
        || info.remote_path != remote_directory
    {
        return Err("runId 已对应其他项目、环境或远程路径".to_string());
    }
    if info.status != "inProgress" {
        return Err(format!("归档批次已结束，不能继续追加文件：{}", info.status));
    }

    let destination = run_dir.join(role).join(file_name);
    if destination.is_file() {
        let existing = hash_file(&destination)?;
        if existing.0 != size || existing.1 != sha256 {
            return Err(format!(
                "归档目标已存在且内容不同：{}",
                destination.display()
            ));
        }
    } else {
        copy_or_reuse_archive_file(source, &destination, archive_root, size, &sha256)?;
    }
    let archived = ArchivedFile {
        path: destination.to_string_lossy().into_owned(),
        file_name: file_name.to_string(),
        role: role.to_string(),
        remote_path: remote_path.to_string(),
        sha256,
        size,
    };
    if let Some(existing) = info
        .files
        .iter_mut()
        .find(|item| item.path == archived.path)
    {
        *existing = archived.clone();
    } else {
        info.files.push(archived.clone());
    }
    info.updated_at = now_ms();
    write_run_info(&run_dir, &info)?;
    Ok(archived)
}

#[tauri::command]
pub async fn wpf_finish_archive_run(
    archive_root: &str,
    server_id: i64,
    run_id: &str,
    status: &str,
    recovery_paths: Option<Vec<String>>,
) -> Result<RunInfo, String> {
    if !is_safe_status(status) {
        return Err("无效的归档批次状态".to_string());
    }
    let run_dir = archive_run_dir(Path::new(archive_root), server_id, run_id)?;
    let _guard = ARCHIVE_WRITE_LOCK
        .lock()
        .map_err(|_| "归档操作锁中毒".to_string())?;
    let mut info = read_run_info(&run_dir, server_id, run_id)?;
    if info.status != "inProgress" && info.status != status {
        return Err(format!(
            "归档批次已结束，不能从 {} 改为 {}",
            info.status, status
        ));
    }
    let finished_at = if info.status == "inProgress" && status != "inProgress" {
        Some(now_ms())
    } else {
        info.finished_at
    };
    info.status = status.to_string();
    info.finished_at = finished_at;
    if let Some(paths) = recovery_paths {
        info.recovery_paths = paths;
    }
    info.updated_at = now_ms();
    write_run_info(&run_dir, &info)?;
    Ok(info)
}

#[tauri::command]
pub async fn wpf_pin_archive_run(
    archive_root: &str,
    server_id: i64,
    run_id: &str,
    pinned: bool,
) -> Result<RunInfo, String> {
    let run_dir = archive_run_dir(Path::new(archive_root), server_id, run_id)?;
    let _guard = ARCHIVE_WRITE_LOCK
        .lock()
        .map_err(|_| "归档操作锁中毒".to_string())?;
    let mut info = read_run_info(&run_dir, server_id, run_id)?;
    info.pinned = pinned;
    info.updated_at = now_ms();
    write_run_info(&run_dir, &info)?;
    Ok(info)
}

#[tauri::command]
pub async fn wpf_list_archive_runs(
    archive_root: &str,
    server_id: i64,
) -> Result<Vec<RunInfo>, String> {
    if server_id <= 0 {
        return Err("serverId 必须是正整数".to_string());
    }
    let server_dir = Path::new(archive_root).join(server_id.to_string());
    if !server_dir.exists() {
        return Ok(Vec::new());
    }
    let entries =
        fs::read_dir(&server_dir).map_err(|error| format!("读取归档服务器目录失败：{}", error))?;
    let mut runs = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|error| format!("读取归档批次目录失败：{}", error))?;
        if !entry
            .file_type()
            .map_err(|error| format!("读取归档目录属性失败：{}", error))?
            .is_dir()
        {
            continue;
        }
        let run_id = entry.file_name().to_string_lossy().into_owned();
        validate_run_id(&run_id)?;
        runs.push(read_run_info(&entry.path(), server_id, &run_id)?);
    }
    runs.sort_by(|left, right| {
        right
            .finished_at
            .unwrap_or(right.updated_at)
            .cmp(&left.finished_at.unwrap_or(left.updated_at))
    });
    Ok(runs)
}

#[tauri::command]
pub async fn wpf_prune_archive(archive_root: &str) -> Result<PruneReport, String> {
    let root = Path::new(archive_root);
    if !root.exists() {
        return Ok(PruneReport {
            removed_runs: Vec::new(),
            warnings: Vec::new(),
        });
    }
    let _guard = ARCHIVE_WRITE_LOCK
        .lock()
        .map_err(|_| "归档操作锁中毒".to_string())?;
    let mut report = PruneReport {
        removed_runs: Vec::new(),
        warnings: Vec::new(),
    };
    let server_entries =
        fs::read_dir(root).map_err(|error| format!("读取归档根目录失败：{}", error))?;
    for server_entry in server_entries {
        let server_entry = match server_entry {
            Ok(entry) => entry,
            Err(error) => {
                report
                    .warnings
                    .push(format!("读取服务器归档目录失败：{}", error));
                continue;
            }
        };
        if !server_entry
            .file_type()
            .map(|kind| kind.is_dir())
            .unwrap_or(false)
        {
            continue;
        }
        let server_id = match server_entry.file_name().to_string_lossy().parse::<i64>() {
            Ok(id) if id > 0 => id,
            _ => continue,
        };
        let run_entries = match fs::read_dir(server_entry.path()) {
            Ok(entries) => entries,
            Err(error) => {
                report.warnings.push(format!(
                    "读取服务器 {} 的归档批次失败：{}",
                    server_id, error
                ));
                continue;
            }
        };
        let mut records: Vec<(PathBuf, RunInfo)> = Vec::new();
        for run_entry in run_entries {
            let run_entry = match run_entry {
                Ok(entry) => entry,
                Err(error) => {
                    report.warnings.push(format!("读取归档批次失败：{}", error));
                    continue;
                }
            };
            if !run_entry
                .file_type()
                .map(|kind| kind.is_dir())
                .unwrap_or(false)
            {
                continue;
            }
            let run_id = run_entry.file_name().to_string_lossy().into_owned();
            if let Err(error) = validate_run_id(&run_id) {
                report.warnings.push(format!(
                    "跳过无效归档批次目录 {}：{}",
                    run_entry.path().display(),
                    error
                ));
                continue;
            }
            match read_run_info(&run_entry.path(), server_id, &run_id) {
                Ok(info) => records.push((run_entry.path(), info)),
                Err(error) => report.warnings.push(error),
            }
        }

        let mut successes: Vec<&RunInfo> = records
            .iter()
            .map(|(_, info)| info)
            .filter(|info| info.status == "success")
            .collect();
        successes.sort_by(|left, right| {
            right
                .finished_at
                .unwrap_or(right.updated_at)
                .cmp(&left.finished_at.unwrap_or(left.updated_at))
        });
        let mut retained_successes: HashSet<String> = successes
            .iter()
            .take(SUCCESS_RETENTION_COUNT)
            .map(|info| info.run_id.clone())
            .collect();
        if let Some(last_rollback) = successes
            .iter()
            .find(|info| is_verified_rollback_bundle(info))
        {
            retained_successes.insert(last_rollback.run_id.clone());
        }

        for (run_dir, info) in records {
            let age = now_ms().saturating_sub(info.finished_at.unwrap_or(info.updated_at));
            let keep = info.pinned
                || info.status == "inProgress"
                || info.status == "needsAttention"
                || (info.status == "success" && retained_successes.contains(&info.run_id))
                || (info.status == "failed" && age <= FAILED_RETENTION_MS)
                || !matches!(
                    info.status.as_str(),
                    "success" | "failed" | "inProgress" | "needsAttention"
                );
            if keep {
                continue;
            }
            match fs::remove_dir_all(&run_dir) {
                Ok(()) => report.removed_runs.push(info.run_id),
                Err(error) => report.warnings.push(format!(
                    "清理归档批次失败 {}：{}",
                    run_dir.display(),
                    error
                )),
            }
        }
    }
    Ok(report)
}

fn validate_remote_path(path: &str) -> Result<(), String> {
    if path.is_empty()
        || path
            .chars()
            .any(|character| character == '\0' || character == '\r' || character == '\n')
        || path
            .split(|character| character == '/' || character == '\\')
            .any(|component| component == "..")
    {
        return Err(format!("远程路径无效：{}", path));
    }
    Ok(())
}

fn remote_parent(path: &str) -> Result<(String, char), String> {
    let (index, separator) = path
        .char_indices()
        .filter(|(_, character)| *character == '/' || *character == '\\')
        .last()
        .ok_or_else(|| format!("远程文件路径没有父目录：{}", path))?;
    let parent = if index == 0 {
        separator.to_string()
    } else {
        path[..index].to_string()
    };
    Ok((parent, separator))
}

fn remote_lock_path(path: &str) -> Result<String, String> {
    let (parent, separator) = remote_parent(path)?;
    Ok(format!("{}{}.wpf-release.lock", parent, separator))
}

fn staged_remote_path(file: &StagedFile, run_id: &str) -> String {
    format!("{}.uploading.{}", file.remote_path, run_id)
}

fn rollback_remote_path(file: &StagedFile, run_id: &str) -> String {
    format!("{}.rollback.{}", file.remote_path, run_id)
}

fn failed_remote_path(file: &StagedFile, run_id: &str) -> String {
    format!("{}.failed.{}", file.remote_path, run_id)
}

fn promotion_result(
    files: &[StagedFile],
    run_id: &str,
    status: &str,
    message: String,
) -> PromotionResult {
    let lock_path = files
        .first()
        .and_then(|file| remote_lock_path(&file.remote_path).ok())
        .unwrap_or_default();
    PromotionResult {
        status: status.to_string(),
        message,
        lock_path,
        live_paths: files.iter().map(|file| file.remote_path.clone()).collect(),
        staged_paths: files
            .iter()
            .map(|file| staged_remote_path(file, run_id))
            .collect(),
        rollback_paths: files
            .iter()
            .map(|file| rollback_remote_path(file, run_id))
            .collect(),
        failed_paths: files
            .iter()
            .map(|file| failed_remote_path(file, run_id))
            .collect(),
        recovery_paths: Vec::new(),
        warnings: Vec::new(),
    }
}

fn validate_staged_files(run_id: &str, files: &[StagedFile]) -> Result<String, String> {
    validate_run_id(run_id)?;
    if files.len() < 2 || files.iter().filter(|file| file.is_manifest).count() != 1 {
        return Err("本次发布必须包含至少一个 ZIP 和一个 Manifest.xml".to_string());
    }
    let mut remote_paths = HashSet::new();
    let first_parent = remote_parent(&files[0].remote_path)?;
    for file in files {
        validate_remote_path(&file.remote_path)?;
        validate_remote_path(&file.staged_path)?;
        if file.staged_path != staged_remote_path(file, run_id) {
            return Err(format!("暂存路径与正式路径不匹配：{}", file.staged_path));
        }
        if remote_parent(&file.remote_path)? != first_parent
            || remote_parent(&file.staged_path)? != first_parent
        {
            return Err("WpfClient 的 ZIP 与 Manifest 必须位于同一远程目录".to_string());
        }
        let file_name = file
            .remote_path
            .rsplit(|character| character == '/' || character == '\\')
            .next()
            .unwrap_or("");
        if file.is_manifest != file_name.eq_ignore_ascii_case("Manifest.xml") {
            return Err(format!(
                "Manifest 标记与远程文件名不匹配：{}",
                file.remote_path
            ));
        }
        if !file.is_manifest && !file_name.to_ascii_lowercase().ends_with(".zip") {
            return Err(format!(
                "WpfClient 候选文件必须是 ZIP 或 Manifest.xml：{}",
                file.remote_path
            ));
        }
        if !remote_paths.insert(file.remote_path.clone()) {
            return Err(format!("正式远程路径重复：{}", file.remote_path));
        }
    }
    remote_lock_path(&files[0].remote_path)
}

#[derive(Clone)]
struct PromotionChange {
    file: StagedFile,
    previous_moved: bool,
    promoted: bool,
}

fn release_remote_lock(
    ops: &mut dyn RemoteFileOps,
    lock_path: &Path,
    mut result: PromotionResult,
) -> PromotionResult {
    if result.status == "needsAttention" {
        if !result
            .recovery_paths
            .iter()
            .any(|path| path == &result.lock_path)
        {
            result.recovery_paths.push(result.lock_path.clone());
        }
        return result;
    }
    if let Err(error) = ops.remove(lock_path) {
        result.status = "needsAttention".to_string();
        result.message = format!("{}；释放远程发布锁失败：{}", result.message, error);
        if !result
            .recovery_paths
            .iter()
            .any(|path| path == &result.lock_path)
        {
            result.recovery_paths.push(result.lock_path.clone());
        }
    }
    result
}

fn rollback_changes(
    ops: &mut dyn RemoteFileOps,
    changes: &[PromotionChange],
    files: &[StagedFile],
    run_id: &str,
    error_message: String,
) -> PromotionResult {
    let had_changes = changes
        .iter()
        .any(|change| change.previous_moved || change.promoted);
    let mut recovery_paths = Vec::new();
    let mut rollback_errors = Vec::new();
    for change in changes.iter().rev() {
        if change.promoted {
            let live = Path::new(&change.file.remote_path);
            let failed_path = failed_remote_path(&change.file, run_id);
            let failed = Path::new(&failed_path);
            match ops.exists(live) {
                Ok(true) => {
                    if let Err(error) = ops.rename(live, failed) {
                        rollback_errors.push(format!("保留失败的新文件失败：{}", error));
                        recovery_paths
                            .extend([live.display().to_string(), failed.display().to_string()]);
                    } else if !change.previous_moved {
                        match ops.exists(live) {
                            Ok(false) => {}
                            Ok(true) => {
                                rollback_errors.push(format!(
                                    "新文件回退后正式路径仍存在：{}",
                                    live.display()
                                ));
                                recovery_paths.push(live.display().to_string());
                            }
                            Err(error) => {
                                rollback_errors.push(format!("验证正式路径已清除失败：{}", error));
                                recovery_paths.push(live.display().to_string());
                            }
                        }
                    }
                }
                Ok(false) => {}
                Err(error) => {
                    rollback_errors.push(format!("检查正式文件失败：{}", error));
                    recovery_paths.push(live.display().to_string());
                }
            }
        }
        if change.previous_moved {
            let live = Path::new(&change.file.remote_path);
            let rollback_path = rollback_remote_path(&change.file, run_id);
            let rollback = Path::new(&rollback_path);
            match ops.exists(rollback) {
                Ok(true) => {
                    if let Err(error) = ops.rename(rollback, live) {
                        rollback_errors.push(format!("恢复旧文件失败：{}", error));
                        recovery_paths
                            .extend([rollback.display().to_string(), live.display().to_string()]);
                    } else if let Some(expected) = change.file.previous_sha256.as_ref() {
                        match ops.sha256(live) {
                            Ok(actual) if &actual == expected => {}
                            Ok(_) => {
                                rollback_errors.push(format!(
                                    "恢复后的正式文件 SHA-256 不匹配：{}",
                                    live.display()
                                ));
                                recovery_paths.push(live.display().to_string());
                            }
                            Err(error) => {
                                rollback_errors
                                    .push(format!("无法验证恢复后的正式文件：{}", error));
                                recovery_paths.push(live.display().to_string());
                            }
                        }
                    }
                }
                Ok(false) => {
                    rollback_errors.push(format!("旧文件回退副本不存在：{}", rollback.display()));
                    recovery_paths
                        .extend([rollback.display().to_string(), live.display().to_string()]);
                }
                Err(error) => {
                    rollback_errors.push(format!("检查回退文件失败：{}", error));
                    recovery_paths.push(rollback.display().to_string());
                }
            }
        }
    }

    let mut result = if rollback_errors.is_empty() {
        let status = if had_changes {
            "rolledBack"
        } else {
            "unchanged"
        };
        promotion_result(files, run_id, status, error_message)
    } else {
        let mut result = promotion_result(
            files,
            run_id,
            "needsAttention",
            format!(
                "{}；自动回退未完成：{}",
                error_message,
                rollback_errors.join("；")
            ),
        );
        result.recovery_paths = recovery_paths;
        result
    };

    if result.status != "needsAttention" {
        for file in files {
            let staged_path = staged_remote_path(file, run_id);
            let staged = Path::new(&staged_path);
            match ops.exists(staged) {
                Ok(true) => {
                    if let Err(error) = ops.remove(staged) {
                        result.warnings.push(format!(
                            "清理暂存文件失败 {}：{}",
                            staged.display(),
                            error
                        ));
                    }
                }
                Ok(false) => {}
                Err(error) => result.warnings.push(format!(
                    "检查暂存文件失败 {}：{}",
                    staged.display(),
                    error
                )),
            }
        }
    }
    result
}

fn ambiguous_rename_attention(
    ops: &mut dyn RemoteFileOps,
    prior_changes: &[PromotionChange],
    prior_files: &[StagedFile],
    all_files: &[StagedFile],
    current_file: &StagedFile,
    run_id: &str,
    message: String,
) -> PromotionResult {
    let prior_result = rollback_changes(ops, prior_changes, prior_files, run_id, message.clone());
    let mut result = promotion_result(
        all_files,
        run_id,
        "needsAttention",
        format!(
            "{}；远程 rename 结果不确定，需人工核实。",
            prior_result.message
        ),
    );
    result.warnings = prior_result.warnings;
    result.recovery_paths = prior_result.recovery_paths;
    for path in [
        current_file.remote_path.clone(),
        current_file.staged_path.clone(),
        rollback_remote_path(current_file, run_id),
        failed_remote_path(current_file, run_id),
        result.lock_path.clone(),
    ] {
        if !result.recovery_paths.contains(&path) {
            result.recovery_paths.push(path);
        }
    }
    result
}

/// 先校验全部暂存/正式文件，再按 ZIP 在前、Manifest 最后切换。
pub fn promote_with_ops(
    ops: &mut dyn RemoteFileOps,
    run_id: &str,
    mut files: Vec<StagedFile>,
) -> PromotionResult {
    let lock_path = match validate_staged_files(run_id, &files) {
        Ok(path) => path,
        Err(error) => return promotion_result(&files, run_id, "unchanged", error),
    };
    files.sort_by_key(|file| file.is_manifest);
    let mut result = promotion_result(&files, run_id, "unchanged", String::new());
    if let Err(error) = ops.acquire_lock(Path::new(&lock_path), run_id) {
        result.message = format!("远程发布锁被占用或无法创建：{}", error);
        result.recovery_paths.push(lock_path);
        return result;
    }

    let validation = (|| -> Result<(), String> {
        for file in &files {
            let staged_path = Path::new(&file.staged_path);
            if !ops.exists(staged_path)? {
                return Err(format!("暂存文件不存在：{}", file.staged_path));
            }
            let staged_sha256 = ops.sha256(staged_path)?;
            if staged_sha256 != file.sha256 {
                return Err(format!("暂存文件 SHA-256 不匹配：{}", file.staged_path));
            }
            let live_path = Path::new(&file.remote_path);
            let live_exists = ops.exists(live_path)?;
            match (&file.previous_sha256, live_exists) {
                (Some(expected), true) => {
                    let live_sha256 = ops.sha256(live_path)?;
                    if &live_sha256 != expected {
                        return Err(format!("正式文件在下载后已变化：{}", file.remote_path));
                    }
                }
                (None, false) => {}
                (Some(_), false) => {
                    return Err(format!("正式旧文件已不存在：{}", file.remote_path))
                }
                (None, true) => return Err(format!("正式文件在下载后新增：{}", file.remote_path)),
            }
            for recovery_path in [
                rollback_remote_path(file, run_id),
                failed_remote_path(file, run_id),
            ] {
                if ops.exists(Path::new(&recovery_path))? {
                    return Err(format!("恢复目标已存在，拒绝覆盖：{}", recovery_path));
                }
            }
        }
        Ok(())
    })();
    if let Err(error) = validation {
        result.message = error;
        return release_remote_lock(ops, Path::new(&lock_path), result);
    }

    let mut changes: Vec<PromotionChange> = Vec::new();
    for file in &files {
        let mut change = PromotionChange {
            file: file.clone(),
            previous_moved: false,
            promoted: false,
        };
        if file.previous_sha256.is_some() {
            if let Err(error) = ops.rename(
                Path::new(&file.remote_path),
                Path::new(&rollback_remote_path(file, run_id)),
            ) {
                let live = Path::new(&file.remote_path);
                let rollback_path = rollback_remote_path(file, run_id);
                let rollback = Path::new(&rollback_path);
                match (ops.exists(live), ops.exists(rollback)) {
                    (Ok(true), Ok(false)) => match ops.sha256(live) {
                        Ok(actual) if Some(&actual) == file.previous_sha256.as_ref() => {
                            let result = rollback_changes(
                                ops,
                                &changes,
                                &files,
                                run_id,
                                format!("保留正式旧文件失败：{}", error),
                            );
                            return release_remote_lock(ops, Path::new(&lock_path), result);
                        }
                        _ => {
                            return ambiguous_rename_attention(
                                ops,
                                &changes,
                                &files[..changes.len()],
                                &files,
                                file,
                                run_id,
                                format!("保留正式旧文件失败：{}", error),
                            );
                        }
                    },
                    (Ok(false), Ok(true)) => match ops.sha256(rollback) {
                        Ok(actual) if Some(&actual) == file.previous_sha256.as_ref() => {
                            change.previous_moved = true;
                            changes.push(change);
                            let result = rollback_changes(
                                ops,
                                &changes,
                                &files,
                                run_id,
                                format!("保留正式旧文件返回异常：{}", error),
                            );
                            return release_remote_lock(ops, Path::new(&lock_path), result);
                        }
                        _ => {
                            return ambiguous_rename_attention(
                                ops,
                                &changes,
                                &files[..changes.len()],
                                &files,
                                file,
                                run_id,
                                format!("保留正式旧文件失败：{}", error),
                            );
                        }
                    },
                    _ => {
                        return ambiguous_rename_attention(
                            ops,
                            &changes,
                            &files[..changes.len()],
                            &files,
                            file,
                            run_id,
                            format!("保留正式旧文件失败：{}", error),
                        );
                    }
                }
            }
            change.previous_moved = true;
        }
        changes.push(change);
        if let Err(error) = ops.rename(Path::new(&file.staged_path), Path::new(&file.remote_path)) {
            let live = Path::new(&file.remote_path);
            let staged = Path::new(&file.staged_path);
            match (ops.exists(live), ops.exists(staged)) {
                (Ok(false), Ok(true)) | (Ok(false), Ok(false)) => {
                    let result = rollback_changes(
                        ops,
                        &changes,
                        &files,
                        run_id,
                        format!("切换正式文件失败：{}", error),
                    );
                    return release_remote_lock(ops, Path::new(&lock_path), result);
                }
                (Ok(true), Ok(false)) => match ops.sha256(live) {
                    Ok(actual) if actual == file.sha256 => {
                        changes.last_mut().unwrap().promoted = true;
                        let result = rollback_changes(
                            ops,
                            &changes,
                            &files,
                            run_id,
                            format!("切换正式文件返回异常：{}", error),
                        );
                        return release_remote_lock(ops, Path::new(&lock_path), result);
                    }
                    _ => {
                        let prior_count = changes.len() - 1;
                        return ambiguous_rename_attention(
                            ops,
                            &changes[..prior_count],
                            &files[..prior_count],
                            &files,
                            file,
                            run_id,
                            format!("切换正式文件失败：{}", error),
                        );
                    }
                },
                _ => {
                    let prior_count = changes.len() - 1;
                    return ambiguous_rename_attention(
                        ops,
                        &changes[..prior_count],
                        &files[..prior_count],
                        &files,
                        file,
                        run_id,
                        format!("切换正式文件失败：{}", error),
                    );
                }
            }
        }
        changes.last_mut().unwrap().promoted = true;
    }

    for file in &files {
        match ops.sha256(Path::new(&file.remote_path)) {
            Ok(actual) if actual == file.sha256 => {}
            Ok(_) => {
                let result = rollback_changes(
                    ops,
                    &changes,
                    &files,
                    run_id,
                    format!("正式文件切换后 SHA-256 不匹配：{}", file.remote_path),
                );
                return release_remote_lock(ops, Path::new(&lock_path), result);
            }
            Err(error) => {
                let result = rollback_changes(
                    ops,
                    &changes,
                    &files,
                    run_id,
                    format!("正式文件切换后无法校验 SHA-256：{}", error),
                );
                return release_remote_lock(ops, Path::new(&lock_path), result);
            }
        }
    }

    result.status = "success".to_string();
    result.message = "WpfClient 文件切换并校验成功".to_string();
    for file in &files {
        if file.previous_sha256.is_none() {
            continue;
        }
        let rollback_path = rollback_remote_path(file, run_id);
        let rollback = Path::new(&rollback_path);
        if let Err(error) = ops.remove(rollback) {
            result.warnings.push(format!(
                "清理远程回退文件失败 {}：{}",
                rollback.display(),
                error
            ));
        }
    }
    release_remote_lock(ops, Path::new(&lock_path), result)
}

struct SftpRemoteFileOps<'a> {
    sftp: &'a ssh2::Sftp,
}

impl RemoteFileOps for SftpRemoteFileOps<'_> {
    fn sha256(&self, path: &Path) -> Result<String, String> {
        let mut file = self
            .sftp
            .open(path)
            .map_err(|error| format!("读取远程文件失败 {}：{}", path.display(), error))?;
        let mut hasher = Sha256::new();
        let mut buffer = [0_u8; 64 * 1024];
        loop {
            let read = file
                .read(&mut buffer)
                .map_err(|error| format!("读取远程文件失败 {}：{}", path.display(), error))?;
            if read == 0 {
                break;
            }
            hasher.update(&buffer[..read]);
        }
        Ok(hasher
            .finalize()
            .iter()
            .map(|byte| format!("{:02x}", byte))
            .collect())
    }

    fn exists(&self, path: &Path) -> Result<bool, String> {
        match self.sftp.stat(path) {
            Ok(_) => Ok(true),
            Err(error) => {
                let io_error = io::Error::from(error);
                if io_error.kind() == io::ErrorKind::NotFound {
                    Ok(false)
                } else {
                    Err(format!("查询远程文件失败 {}：{}", path.display(), io_error))
                }
            }
        }
    }

    fn rename(&mut self, from: &Path, to: &Path) -> Result<(), String> {
        self.sftp
            .rename(from, to, Some(ssh2::RenameFlags::empty()))
            .map_err(|error| {
                format!(
                    "远程 rename 失败 {} -> {}：{}",
                    from.display(),
                    to.display(),
                    error
                )
            })
    }

    fn remove(&mut self, path: &Path) -> Result<(), String> {
        self.sftp
            .unlink(path)
            .map_err(|error| format!("删除远程文件失败 {}：{}", path.display(), error))
    }

    fn acquire_lock(&mut self, path: &Path, run_id: &str) -> Result<(), String> {
        let mut lock = self
            .sftp
            .open_mode(
                path,
                ssh2::OpenFlags::WRITE | ssh2::OpenFlags::EXCLUSIVE,
                0o600,
                ssh2::OpenType::File,
            )
            .map_err(|error| format!("创建远程发布锁失败 {}：{}", path.display(), error))?;
        if let Err(error) = lock.write_all(run_id.as_bytes()).and_then(|_| lock.flush()) {
            let _ = self.sftp.unlink(path);
            return Err(format!("写入远程发布锁失败 {}：{}", path.display(), error));
        }
        Ok(())
    }
}

#[tauri::command]
pub async fn wpf_verify_promote(
    server: &str,
    username: &str,
    password: &str,
    run_id: &str,
    files: Vec<StagedFile>,
) -> Result<PromotionResult, String> {
    validate_run_id(run_id)?;
    let shared = super::ssh_pool::get_session(username, password, server)?;
    let mut entry = shared.lock().map_err(|_| "SSH 会话锁中毒".to_string())?;
    let sftp = entry
        .session
        .sftp()
        .map_err(|error| format!("无法创建 SFTP 会话：{}", error))?;
    let mut ops = SftpRemoteFileOps { sftp: &sftp };
    let result = promote_with_ops(&mut ops, run_id, files);
    entry.last_used = std::time::Instant::now();
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::io::{Read, Write};
    use std::path::{Path, PathBuf};
    use std::time::{SystemTime, UNIX_EPOCH};
    use zip::write::FileOptions;
    use zip::{ZipArchive, ZipWriter};

    const DAY_MS: i64 = 24 * 60 * 60 * 1000;

    fn unique_temp_dir(prefix: &str) -> PathBuf {
        let mut path = std::env::temp_dir();
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        path.push(format!("{}_{}_{}", prefix, std::process::id(), nanos));
        fs::create_dir_all(&path).unwrap();
        path
    }

    fn now_ms() -> i64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64
    }

    fn create_zip(path: &Path, entry_name: &str, content: &[u8]) {
        let file = fs::File::create(path).unwrap();
        let mut zip = ZipWriter::new(file);
        zip.start_file(entry_name, FileOptions::default()).unwrap();
        zip.write_all(content).unwrap();
        zip.finish().unwrap();
    }

    fn write_run(
        root: &Path,
        run_id: &str,
        status: &str,
        updated_at: i64,
        pinned: bool,
        has_rollback_bundle: bool,
    ) -> PathBuf {
        let run_dir = root.join("7").join(run_id);
        fs::create_dir_all(&run_dir).unwrap();
        fs::write(run_dir.join("marker.txt"), run_id).unwrap();
        let files = if has_rollback_bundle {
            fs::create_dir_all(run_dir.join("previous")).unwrap();
            fs::write(run_dir.join("previous/Plugins.zip"), b"rollback zip").unwrap();
            fs::write(run_dir.join("previous/Manifest.xml"), b"<Manifest />").unwrap();
            vec![
                ArchivedFile {
                    path: run_dir
                        .join("previous/Plugins.zip")
                        .to_string_lossy()
                        .into_owned(),
                    file_name: "Plugins.zip".to_string(),
                    role: "previous".to_string(),
                    remote_path: "/srv/wpf/Plugins.zip".to_string(),
                    sha256: "zip-hash".to_string(),
                    size: 12,
                },
                ArchivedFile {
                    path: run_dir
                        .join("previous/Manifest.xml")
                        .to_string_lossy()
                        .into_owned(),
                    file_name: "Manifest.xml".to_string(),
                    role: "previous".to_string(),
                    remote_path: "/srv/wpf/Manifest.xml".to_string(),
                    sha256: "manifest-hash".to_string(),
                    size: 11,
                },
            ]
        } else {
            Vec::new()
        };
        let info = RunInfo {
            run_id: run_id.to_string(),
            project_name: "Project".to_string(),
            environment: 1,
            server_id: 7,
            remote_path: "/srv/wpf".to_string(),
            archive_dir: run_dir.to_string_lossy().into_owned(),
            status: status.to_string(),
            pinned,
            files,
            recovery_paths: Vec::new(),
            updated_at,
            finished_at: if status == "inProgress" {
                None
            } else {
                Some(updated_at)
            },
        };
        fs::write(run_dir.join("run.json"), serde_json::to_vec(&info).unwrap()).unwrap();
        run_dir
    }

    #[tokio::test]
    async fn archive_rejects_missing_source_file() {
        let root = unique_temp_dir("wpf_archive_missing");
        let result = wpf_archive_file(
            root.to_str().unwrap(),
            "Project",
            1,
            7,
            "/srv/wpf/Plugins.zip",
            "run_1",
            "previous",
            root.join("Plugins.zip").to_str().unwrap(),
            "Plugins.zip",
        )
        .await;

        assert!(result.is_err());
        let _ = fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn archive_validates_and_preserves_complete_zip_with_same_hash_reuse() {
        let root = unique_temp_dir("wpf_archive_zip");
        let previous_source_dir = root.join("previous-source");
        let candidate_source_dir = root.join("candidate-source");
        fs::create_dir_all(&previous_source_dir).unwrap();
        fs::create_dir_all(&candidate_source_dir).unwrap();
        let source_previous = previous_source_dir.join("Plugins.zip");
        let source_candidate = candidate_source_dir.join("Plugins.zip");
        create_zip(
            &source_previous,
            "Domain/SIE.Core.dll",
            b"complete dll payload",
        );
        fs::copy(&source_previous, &source_candidate).unwrap();

        let previous = wpf_archive_file(
            root.to_str().unwrap(),
            "Project",
            1,
            7,
            "/srv/wpf/Plugins.zip",
            "run_2",
            "previous",
            source_previous.to_str().unwrap(),
            "Plugins.zip",
        )
        .await
        .unwrap();
        let candidate = wpf_archive_file(
            root.to_str().unwrap(),
            "Project",
            1,
            7,
            "/srv/wpf/Plugins.zip",
            "run_2",
            "candidate",
            source_candidate.to_str().unwrap(),
            "Plugins.zip",
        )
        .await
        .unwrap();

        assert_eq!(previous.sha256, candidate.sha256);
        assert_eq!(previous.size, candidate.size);
        let runs = wpf_list_archive_runs(root.to_str().unwrap(), 7)
            .await
            .unwrap();
        assert_eq!(runs[0].remote_path, "/srv/wpf");
        let mut zip = ZipArchive::new(fs::File::open(&previous.path).unwrap()).unwrap();
        let mut entry = zip.by_name("Domain/SIE.Core.dll").unwrap();
        let mut payload = String::new();
        entry.read_to_string(&mut payload).unwrap();
        assert_eq!(payload, "complete dll payload");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn failed_hard_link_reuse_falls_back_to_copy() {
        let root = unique_temp_dir("wpf_archive_link_fallback");
        let source = root.join("existing.zip");
        let destination = root.join("candidate/Plugins.zip");
        fs::write(&source, b"identical package").unwrap();

        let used_hard_link = hard_link_or_copy_with(&source, &destination, |_, _| {
            Err(std::io::Error::new(
                std::io::ErrorKind::Other,
                "forced hard-link failure",
            ))
        })
        .unwrap();

        assert!(!used_hard_link);
        assert_eq!(fs::read(destination).unwrap(), b"identical package");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn matching_archive_content_prefers_hard_link() {
        let root = unique_temp_dir("wpf_archive_link");
        let source = root.join("existing.zip");
        let destination = root.join("candidate/Plugins.zip");
        fs::write(&source, b"identical package").unwrap();

        let used_hard_link =
            hard_link_or_copy_with(&source, &destination, |from, to| fs::hard_link(from, to))
                .unwrap();

        assert!(used_hard_link);
        assert_eq!(fs::read(destination).unwrap(), b"identical package");
        let _ = fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn archive_rejects_empty_manifest() {
        let root = unique_temp_dir("wpf_archive_manifest");
        let source = root.join("Manifest.xml");
        fs::write(&source, b"").unwrap();
        let result = wpf_archive_file(
            root.to_str().unwrap(),
            "Project",
            1,
            7,
            "/srv/wpf/Manifest.xml",
            "run_3",
            "previous",
            source.to_str().unwrap(),
            "Manifest.xml",
        )
        .await;

        assert!(result.is_err());
        let _ = fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn prune_keeps_three_successes_recent_failures_and_protected_runs() {
        let root = unique_temp_dir("wpf_archive_prune");
        let now = now_ms();
        let kept = [
            write_run(
                &root,
                "success_2",
                "success",
                now - 3 * DAY_MS,
                false,
                false,
            ),
            write_run(
                &root,
                "success_3",
                "success",
                now - 2 * DAY_MS,
                false,
                false,
            ),
            write_run(&root, "success_4", "success", now - DAY_MS, false, false),
            write_run(
                &root,
                "failed_recent",
                "failed",
                now - 6 * DAY_MS,
                false,
                false,
            ),
            write_run(
                &root,
                "in_progress",
                "inProgress",
                now - 30 * DAY_MS,
                false,
                false,
            ),
            write_run(
                &root,
                "failed_pinned",
                "failed",
                now - 30 * DAY_MS,
                true,
                false,
            ),
            write_run(
                &root,
                "needs_attention",
                "needsAttention",
                now - 30 * DAY_MS,
                false,
                false,
            ),
        ];
        let rollback_success = write_run(
            &root,
            "success_rollback",
            "success",
            now - 10 * DAY_MS,
            false,
            true,
        );
        let removed_success = write_run(
            &root,
            "success_old",
            "success",
            now - 11 * DAY_MS,
            false,
            false,
        );
        let removed_failure = write_run(
            &root,
            "failed_old",
            "failed",
            now - 8 * DAY_MS,
            false,
            false,
        );

        let report = wpf_prune_archive(root.to_str().unwrap()).await.unwrap();

        assert!(report.removed_runs.contains(&"success_old".to_string()));
        assert!(report.removed_runs.contains(&"failed_old".to_string()));
        assert!(!removed_success.exists());
        assert!(!removed_failure.exists());
        assert_eq!(
            fs::read(rollback_success.join("previous/Plugins.zip")).unwrap(),
            b"rollback zip"
        );
        for run in kept {
            assert!(
                run.join("marker.txt").is_file(),
                "protected archive was removed: {}",
                run.display()
            );
        }
        let _ = fs::remove_dir_all(root);
    }
}

#[cfg(test)]
mod promotion_tests {
    use super::*;
    use std::collections::{HashMap, HashSet};

    #[derive(Default)]
    struct MockRemoteFileOps {
        files: HashMap<PathBuf, Vec<u8>>,
        failed_renames: HashSet<(PathBuf, PathBuf)>,
        rename_errors_after: HashSet<(PathBuf, PathBuf)>,
        rename_log: Vec<(PathBuf, PathBuf)>,
    }

    impl RemoteFileOps for MockRemoteFileOps {
        fn sha256(&self, path: &Path) -> Result<String, String> {
            let bytes = self
                .files
                .get(path)
                .ok_or_else(|| format!("missing {}", path.display()))?;
            Ok(hash_bytes(bytes))
        }

        fn exists(&self, path: &Path) -> Result<bool, String> {
            Ok(self.files.contains_key(path))
        }

        fn rename(&mut self, from: &Path, to: &Path) -> Result<(), String> {
            self.rename_log.push((from.to_path_buf(), to.to_path_buf()));
            if self
                .failed_renames
                .contains(&(from.to_path_buf(), to.to_path_buf()))
            {
                return Err(format!(
                    "forced rename failure {} -> {}",
                    from.display(),
                    to.display()
                ));
            }
            if self.files.contains_key(to) {
                return Err(format!("destination exists {}", to.display()));
            }
            let bytes = self
                .files
                .remove(from)
                .ok_or_else(|| format!("missing {}", from.display()))?;
            self.files.insert(to.to_path_buf(), bytes);
            if self
                .rename_errors_after
                .contains(&(from.to_path_buf(), to.to_path_buf()))
            {
                return Err(format!(
                    "forced post-rename failure {} -> {}",
                    from.display(),
                    to.display()
                ));
            }
            Ok(())
        }

        fn remove(&mut self, path: &Path) -> Result<(), String> {
            self.files.remove(path);
            Ok(())
        }

        fn acquire_lock(&mut self, path: &Path, run_id: &str) -> Result<(), String> {
            if self.files.contains_key(path) {
                return Err("lock occupied".to_string());
            }
            self.files
                .insert(path.to_path_buf(), run_id.as_bytes().to_vec());
            Ok(())
        }
    }

    fn hash_bytes(bytes: &[u8]) -> String {
        Sha256::digest(bytes)
            .iter()
            .map(|byte| format!("{:02x}", byte))
            .collect()
    }

    fn staged_file(name: &str, is_manifest: bool, old: &[u8], new: &[u8]) -> StagedFile {
        let remote_path = PathBuf::from(format!("/srv/wpf/{}", name));
        StagedFile {
            staged_path: format!("{}.uploading.run_4", remote_path.display()),
            remote_path: remote_path.to_string_lossy().into_owned(),
            sha256: hash_bytes(new),
            previous_sha256: Some(hash_bytes(old)),
            is_manifest,
        }
    }

    fn make_remote_state() -> (MockRemoteFileOps, Vec<StagedFile>) {
        let old_zip = b"old-zip";
        let new_zip = b"new-zip";
        let old_manifest = b"old-manifest";
        let new_manifest = b"new-manifest";
        let zip = staged_file("Plugins.zip", false, old_zip, new_zip);
        let manifest = staged_file("Manifest.xml", true, old_manifest, new_manifest);
        let mut ops = MockRemoteFileOps::default();
        ops.files
            .insert(PathBuf::from(&zip.remote_path), old_zip.to_vec());
        ops.files
            .insert(PathBuf::from(&zip.staged_path), new_zip.to_vec());
        ops.files
            .insert(PathBuf::from(&manifest.remote_path), old_manifest.to_vec());
        ops.files
            .insert(PathBuf::from(&manifest.staged_path), new_manifest.to_vec());
        (ops, vec![manifest, zip])
    }

    #[test]
    fn interrupted_staged_upload_is_unchanged() {
        let (mut ops, files) = make_remote_state();
        ops.files.remove(Path::new(&files[1].staged_path));

        let result = promote_with_ops(&mut ops, "run_4", files);

        assert_eq!(result.status, "unchanged");
        assert_eq!(
            ops.files.get(Path::new("/srv/wpf/Plugins.zip")).unwrap(),
            b"old-zip"
        );
        assert!(!ops
            .files
            .contains_key(Path::new("/srv/wpf/.wpf-release.lock")));
    }

    #[test]
    fn staged_checksum_mismatch_is_unchanged() {
        let (mut ops, files) = make_remote_state();
        ops.files.insert(
            PathBuf::from(&files[1].staged_path),
            b"corrupt-zip".to_vec(),
        );

        let result = promote_with_ops(&mut ops, "run_4", files);

        assert_eq!(result.status, "unchanged");
        assert_eq!(
            ops.files.get(Path::new("/srv/wpf/Plugins.zip")).unwrap(),
            b"old-zip"
        );
    }

    #[test]
    fn remote_old_file_changed_after_download_is_unchanged() {
        let (mut ops, files) = make_remote_state();
        ops.files.insert(
            PathBuf::from(&files[1].remote_path),
            b"changed remotely".to_vec(),
        );

        let result = promote_with_ops(&mut ops, "run_4", files);

        assert_eq!(result.status, "unchanged");
        assert_eq!(
            ops.files.get(Path::new("/srv/wpf/Plugins.zip")).unwrap(),
            b"changed remotely"
        );
    }

    #[test]
    fn occupied_remote_lock_is_unchanged_and_preserved() {
        let (mut ops, files) = make_remote_state();
        let lock = PathBuf::from("/srv/wpf/.wpf-release.lock");
        ops.files.insert(lock.clone(), b"other-run".to_vec());

        let result = promote_with_ops(&mut ops, "run_4", files);

        assert_eq!(result.status, "unchanged");
        assert_eq!(ops.files.get(&lock).unwrap(), b"other-run");
    }

    #[test]
    fn first_rename_failure_leaves_live_files_unchanged() {
        let (mut ops, files) = make_remote_state();
        ops.failed_renames.insert((
            PathBuf::from("/srv/wpf/Plugins.zip"),
            PathBuf::from("/srv/wpf/Plugins.zip.rollback.run_4"),
        ));

        let result = promote_with_ops(&mut ops, "run_4", files);

        assert_eq!(result.status, "unchanged");
        assert_eq!(
            ops.files.get(Path::new("/srv/wpf/Plugins.zip")).unwrap(),
            b"old-zip"
        );
    }

    #[test]
    fn middle_rename_failure_rolls_back_previously_promoted_files() {
        let (mut ops, files) = make_remote_state();
        ops.failed_renames.insert((
            PathBuf::from("/srv/wpf/Manifest.xml.uploading.run_4"),
            PathBuf::from("/srv/wpf/Manifest.xml"),
        ));

        let result = promote_with_ops(&mut ops, "run_4", files);

        assert_eq!(result.status, "rolledBack");
        assert_eq!(
            ops.files.get(Path::new("/srv/wpf/Plugins.zip")).unwrap(),
            b"old-zip"
        );
        assert_eq!(
            ops.files.get(Path::new("/srv/wpf/Manifest.xml")).unwrap(),
            b"old-manifest"
        );
        assert!(!ops
            .files
            .contains_key(Path::new("/srv/wpf/.wpf-release.lock")));
    }

    #[test]
    fn rollback_rename_failure_requires_manual_attention_and_keeps_lock() {
        let (mut ops, files) = make_remote_state();
        ops.failed_renames.insert((
            PathBuf::from("/srv/wpf/Manifest.xml.uploading.run_4"),
            PathBuf::from("/srv/wpf/Manifest.xml"),
        ));
        ops.failed_renames.insert((
            PathBuf::from("/srv/wpf/Manifest.xml.rollback.run_4"),
            PathBuf::from("/srv/wpf/Manifest.xml"),
        ));

        let result = promote_with_ops(&mut ops, "run_4", files);

        assert_eq!(result.status, "needsAttention");
        assert!(ops
            .files
            .contains_key(Path::new("/srv/wpf/.wpf-release.lock")));
        assert!(!result.recovery_paths.is_empty());
    }

    #[test]
    fn success_promotes_manifest_last_and_releases_lock() {
        let (mut ops, files) = make_remote_state();

        let result = promote_with_ops(&mut ops, "run_4", files);

        assert_eq!(result.status, "success");
        assert_eq!(
            ops.files.get(Path::new("/srv/wpf/Plugins.zip")).unwrap(),
            b"new-zip"
        );
        assert_eq!(
            ops.files.get(Path::new("/srv/wpf/Manifest.xml")).unwrap(),
            b"new-manifest"
        );
        let manifest_promotion = ops
            .rename_log
            .iter()
            .position(|(from, to)| {
                from == Path::new("/srv/wpf/Manifest.xml.uploading.run_4")
                    && to == Path::new("/srv/wpf/Manifest.xml")
            })
            .unwrap();
        let zip_promotion = ops
            .rename_log
            .iter()
            .position(|(from, to)| {
                from == Path::new("/srv/wpf/Plugins.zip.uploading.run_4")
                    && to == Path::new("/srv/wpf/Plugins.zip")
            })
            .unwrap();
        assert!(zip_promotion < manifest_promotion);
        assert!(!ops
            .files
            .contains_key(Path::new("/srv/wpf/.wpf-release.lock")));
    }

    #[test]
    fn old_file_rename_error_after_remote_move_restores_old_file() {
        let (mut ops, files) = make_remote_state();
        ops.rename_errors_after.insert((
            PathBuf::from("/srv/wpf/Plugins.zip"),
            PathBuf::from("/srv/wpf/Plugins.zip.rollback.run_4"),
        ));

        let result = promote_with_ops(&mut ops, "run_4", files);

        assert_eq!(result.status, "rolledBack");
        assert_eq!(
            ops.files.get(Path::new("/srv/wpf/Plugins.zip")).unwrap(),
            b"old-zip"
        );
        assert!(!ops
            .files
            .contains_key(Path::new("/srv/wpf/.wpf-release.lock")));
    }

    #[test]
    fn staged_rename_error_after_remote_move_restores_old_manifest() {
        let (mut ops, files) = make_remote_state();
        ops.rename_errors_after.insert((
            PathBuf::from("/srv/wpf/Manifest.xml.uploading.run_4"),
            PathBuf::from("/srv/wpf/Manifest.xml"),
        ));

        let result = promote_with_ops(&mut ops, "run_4", files);

        assert_eq!(result.status, "rolledBack");
        assert_eq!(
            ops.files.get(Path::new("/srv/wpf/Plugins.zip")).unwrap(),
            b"old-zip"
        );
        assert_eq!(
            ops.files.get(Path::new("/srv/wpf/Manifest.xml")).unwrap(),
            b"old-manifest"
        );
        assert!(!ops
            .files
            .contains_key(Path::new("/srv/wpf/.wpf-release.lock")));
    }
}
