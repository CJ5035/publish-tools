use super::{file_module, upload_module, wpf_release_module, wpf_upgrade_module};
use crate::workspace::{Scope, WorkspaceManager};
use std::{future::Future, path::Path};
use tauri::{AppHandle, Manager};

pub(crate) fn read(path: &str) -> Scope {
    scope(path, "read")
}

pub(crate) fn write(path: &str) -> Scope {
    scope(path, "write")
}

fn scope(path: &str, access: &str) -> Scope {
    let absolute = !path.is_empty() && !Path::new(path).is_absolute() && path != "*";
    let path = if absolute {
        std::path::absolute(path)
            .ok()
            .and_then(|path| path.into_os_string().into_string().ok())
            .unwrap_or_else(|| path.to_owned())
    } else {
        path.to_owned()
    };
    Scope {
        path,
        access: access.to_owned(),
    }
}

fn check_tree(path: &str, write_files: bool) -> Result<(), String> {
    use std::{fs, os::windows::fs::MetadataExt};

    let root = Path::new(path);
    match fs::metadata(root) {
        Ok(metadata) if metadata.is_dir() => {}
        Ok(_) => return Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(format!("WorkspaceScopeUnverified: {path} ({error})")),
    }
    for entry in walkdir::WalkDir::new(root).follow_links(false).min_depth(1) {
        let entry = entry.map_err(|error| format!("WorkspaceScopeUnverified: {error}"))?;
        let metadata = entry
            .metadata()
            .map_err(|error| format!("WorkspaceScopeUnverified: {error}"))?;
        const REPARSE_POINT: u32 = 0x400;
        if metadata.file_attributes() & REPARSE_POINT != 0
            || (write_files
                && entry.file_type().is_file()
                && crate::workspace::file_identity(entry.path())?.1 != 1)
        {
            return Err(format!(
                "WorkspaceScopeUnverified: {}",
                entry.path().display()
            ));
        }
    }
    Ok(())
}

fn check_copy_scope(source: &str, destination: &str) -> Result<(), String> {
    check_tree(source, false)?;
    check_tree(destination, true)
}

pub(crate) async fn run<T: Send + 'static>(
    app: &AppHandle,
    parent: Option<String>,
    scopes: Vec<Scope>,
    work: impl Future<Output = Result<T, String>> + Send + 'static,
) -> Result<T, String> {
    let manager = app.state::<WorkspaceManager>().inner().clone();
    let own = parent.is_none();
    let id = match parent {
        Some(id) => id,
        None => manager.acquire("direct", "", &scopes)?,
    };
    let guard = match manager.begin_step(&id, &scopes) {
        Ok(guard) => guard,
        Err(error) => {
            if own {
                let _ = manager.finish(&id, "failed");
            }
            return Err(error);
        }
    };
    // Dropping the caller's future leaves the actual command and its guard running.
    tauri::async_runtime::spawn(async move {
        let result = work.await;
        if result.as_ref().is_err_and(|error|error.starts_with("WorkspaceOutcomeUncertain")){
            drop(guard);
        } else {guard.returned();}
        if own {
            let outcome = match &result {
                Ok(_) => "completed",
                Err(error) if error.starts_with("WorkspaceOutcomeUncertain") => "uncertain",
                Err(_) => "failed",
            };
            manager.finish(&id, outcome)?;
        }
        result
    })
    .await
    .map_err(|_| "WorkspaceOutcomeUncertain: 无法确认底层操作已结束".to_string())?
}

macro_rules! protected {
    ($(#[$attr:meta])* $name:ident($($arg:ident: $kind:ty),*) -> $ret:ty, $scopes:expr, $command:expr) => {
        $(#[$attr])*
        #[tauri::command]
        pub async fn $name(
            app: AppHandle, workspace_operation_id: Option<String>,
            $($arg: $kind),*
        ) -> Result<$ret, String> {
            let scopes = $scopes;
            run(&app, workspace_operation_id, scopes, async move { $command.await }).await
        }
    };
}

protected!(create_dir(path: String) -> bool, vec![write(&path)], file_module::create_dir(&path));
protected!(zip_dir(src_dir: String, dst_file: String) -> bool,
vec![read(&src_dir), write(&dst_file)], async {
    check_tree(&src_dir, false)?;
    file_module::zip_dir(&src_dir, &dst_file).await
});
protected!(compress_zip(file_paths: Vec<String>, dst_file: String) -> bool,
file_paths.iter().map(|path| read(path)).chain([write(&dst_file)]).collect(), async {
    for path in &file_paths { check_tree(path, false)?; }
    file_module::compress_zip(file_paths, &dst_file).await
});
protected!(un_zip(file_paths: Vec<String>, destination: String) -> bool,
    file_paths.iter().map(|path| read(path)).chain([write(&destination)]).collect(),
    file_module::un_zip(file_paths, &destination));
protected!(read_files(path: String) -> Vec<String>, vec![read(&path)], file_module::read_files(&path));
protected!(list_files_with_meta(path: String, recursive: Option<bool>) -> Vec<file_module::FileMeta>,
    vec![read(&path)], file_module::list_files_with_meta(&path, recursive));
protected!(is_dir_empty(path: String) -> bool, vec![read(&path)], file_module::is_dir_empty(&path));
protected!(copy_path(source: String, destination: String, retry_count: Option<u32>, retry_interval_secs: Option<u64>) -> bool,
vec![read(&source),write(&destination)],
async {
    check_copy_scope(&source, &destination)?;
    file_module::copy_path(&source,&destination,retry_count,retry_interval_secs).await
});
protected!(copy_path_by_time(source: String, destination: String, start_time: String, end_time: String) -> bool,
vec![read(&source),write(&destination)], async {
    check_copy_scope(&source, &destination)?;
    file_module::copy_path_by_time(&source,&destination,&start_time,&end_time).await
});
protected!(copy_dll_files(source: String, destination: String, del_destination: bool) -> bool,
vec![read(&source),write(&destination)], async {
    check_copy_scope(&source, &destination)?;
    file_module::copy_dll_files(&source,&destination,del_destination).await
});
protected!(copy_dll_files_by_time(source: String, destination: String, del_destination: bool, start_time: String, end_time: String) -> bool,
vec![read(&source),write(&destination)], async {
    check_copy_scope(&source, &destination)?;
    file_module::copy_dll_files_by_time(&source,&destination,del_destination,&start_time,&end_time).await
});
protected!(copy_dll_files_by_name(source: String, destination: String, patterns: String, del_destination: bool) -> bool,
vec![read(&source),write(&destination)], async {
    check_copy_scope(&source, &destination)?;
    file_module::copy_dll_files_by_name(&source,&destination,&patterns,del_destination).await
});
protected!(copy_dll_files_by_names(source: String, file_names: Vec<String>, destination: String) -> u32,
vec![read(&source),write(&destination)], async {
    if file_names.iter().any(|name| Path::new(name).file_name().is_none_or(|part| part != name.as_str())) {
        return Err("WorkspaceScopeUnverified: DLL 文件名不在已认领的目录内".into());
    }
    check_copy_scope(&source, &destination)?;
    file_module::copy_dll_files_by_names(&source,file_names,&destination).await
});
protected!(delete_paths(paths: Vec<String>, missing_ok: Option<bool>) -> bool,
    paths.iter().map(|path| write(path)).collect(), async {
        if missing_ok==Some(true) && paths.len()==1 {
            match std::fs::symlink_metadata(&paths[0]) {
                Err(e) if e.kind()==std::io::ErrorKind::NotFound=>return Ok(true),
                Err(_)=>return Err("WorkspaceScopeUnverified".into()),
                Ok(_)=>{}
            }
        }
        file_module::delete_paths(paths).await
    });
protected!(move_file(source: String, destination: String) -> bool,
    vec![write(&source),write(&destination)], file_module::move_file(&source,&destination));
protected!(download_server_files(local_paths: Vec<String>, remote_paths: Vec<String>, username: String, password: String, server: String) -> bool,
local_paths.iter().map(|path| write(path)).collect(), async {
    for path in &local_paths { check_tree(path, true)?; }
    file_module::download_server_files(local_paths, remote_paths, &username, &password, &server).await
});
protected!(#[allow(clippy::too_many_arguments, reason = "Keep existing Tauri IPC parameters")]
upload_server_files(remote_paths: Vec<String>, local_paths: Vec<String>, username: String, password: String, server: String,
retry_count: Option<u32>, retry_interval_secs: Option<u64>) -> bool,
local_paths.iter().map(|path| read(path)).collect(), async {
    for path in &local_paths { check_tree(path, false)?; }
    file_module::upload_server_files(remote_paths,local_paths,&username,&password,&server,retry_count,retry_interval_secs).await
});
protected!(read_all_dlls(dir: String) -> Vec<String>, vec![read(&dir)], file_module::read_all_dlls(&dir));
protected!(save_content_to_file(content: String, file_path: String) -> bool,
    vec![write(&file_path)], file_module::save_content_to_file(&content,&file_path));
protected!(read_content_to_file(file_path: String) -> String,
    vec![read(&file_path)], file_module::read_content_to_file(&file_path));
protected!(upgrade_module_version(file_path: String, module_name: String) -> String,
    vec![write(&file_path)], wpf_upgrade_module::upgrade_module_version(&file_path,&module_name));
protected!(delete_files_with_prefix(dir_path: String, prefix: String) -> bool,
    vec![write(&dir_path)], file_module::delete_files_with_prefix(&dir_path,&prefix));
protected!(copy_sie_dlls(src_dir: String, dest_dir: String) -> bool,
vec![read(&src_dir),write(&dest_dir)], async {
    check_copy_scope(&src_dir, &dest_dir)?;
    file_module::copy_sie_dlls(&src_dir,&dest_dir).await
});
protected!(copy_non_sie_dlls(src_dir: String, dest_dir: String) -> bool,
vec![read(&src_dir),write(&dest_dir)], async {
    check_copy_scope(&src_dir, &dest_dir)?;
    file_module::copy_non_sie_dlls(&src_dir,&dest_dir).await
});
protected!(read_dlls_by_name(dir: String, patterns: String) -> Vec<String>,
    vec![read(&dir)], file_module::read_dlls_by_name(&dir,&patterns));
protected!(exec_local_command_spawn(command: String, args: Vec<String>) -> (),
    local_command_scopes(&command, &args), file_module::exec_local_command_spawn(&command,args));
protected!(execute_local_command(command: String, args: Vec<String>, retry_count: Option<u32>, retry_interval_secs: Option<u64>) -> String,
    local_command_scopes(&command, &args), file_module::execute_local_command(&command,args,retry_count,retry_interval_secs));
protected!(execute_local_command_with_working_dir(command: String, args: Vec<String>, working_dir: String, retry_count: Option<u32>) -> String,
    vec![working_dir_scope(&command, &args, &working_dir)],
    file_module::execute_local_command_with_working_dir(&command,args,&working_dir,retry_count));
protected!(#[allow(clippy::too_many_arguments, reason = "Keep existing Tauri IPC parameters")]
execute_remote_command(username: String, password: String, server: String, command: String,
    retry_count: Option<u32>, retry_interval_secs: Option<u64>) -> String,
    Vec::new(), file_module::execute_remote_command(&username,&password,&server,&command,retry_count,retry_interval_secs));
protected!(#[allow(clippy::too_many_arguments, reason = "Keep existing Tauri IPC parameters")]
wpf_archive_file(archive_root: String, project_name: String, environment: i64, server_id: i64,
    remote_path: String, run_id: String, role: String, source_path: String, file_name: String) -> wpf_release_module::ArchivedFile,
    vec![read(&source_path), write(&archive_root)],
    wpf_release_module::wpf_archive_file(&archive_root,&project_name,environment,server_id,&remote_path,&run_id,&role,&source_path,&file_name));
protected!(wpf_finish_archive_run(archive_root: String, server_id: i64, run_id: String, status: String,
    recovery_paths: Option<Vec<String>>) -> wpf_release_module::RunInfo,
    vec![write(&archive_root)],
    wpf_release_module::wpf_finish_archive_run(&archive_root,server_id,&run_id,&status,recovery_paths));
protected!(wpf_pin_archive_run(archive_root: String, server_id: i64, run_id: String, pinned: bool) -> wpf_release_module::RunInfo,
    vec![write(&archive_root)], wpf_release_module::wpf_pin_archive_run(&archive_root,server_id,&run_id,pinned));
protected!(wpf_list_archive_runs(archive_root: String, server_id: i64) -> Vec<wpf_release_module::RunInfo>,
    vec![read(&archive_root)], wpf_release_module::wpf_list_archive_runs(&archive_root,server_id));
protected!(wpf_prune_archive(archive_root: String) -> wpf_release_module::PruneReport,
    vec![write(&archive_root)], wpf_release_module::wpf_prune_archive(&archive_root));
protected!(wpf_verify_promote(server: String, username: String, password: String, run_id: String,
    files: Vec<wpf_release_module::StagedFile>) -> wpf_release_module::PromotionResult,
    Vec::new(), wpf_release_module::wpf_verify_promote(&server,&username,&password,&run_id,files));

fn exe_name(command: &str) -> String {
    Path::new(command)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
}

fn local_command_scopes(command: &str, args: &[String]) -> Vec<Scope> {
    match (exe_name(command).as_str(), args) {
        ("tf" | "tfvc", [verb, root, recursive, no_prompt])
            if verb.eq_ignore_ascii_case("get")
                && recursive == "/recursive"
                && no_prompt == "/noprompt" =>
        {
            vec![write(root)]
        }
        ("tf" | "tfvc", [verb, collection, project, options @ ..])
            if verb.eq_ignore_ascii_case("history")
                && collection.starts_with("/collection:")
                && options.iter().all(|option| {
                    matches!(option.as_str(), "/noprompt" | "-R" | "-F:detailed")
                        || option.starts_with("-V:")
                }) =>
        {
            match project {
                value if value.starts_with("$/") => Vec::new(),
                value if Path::new(value).is_absolute() => vec![read(value)],
                _ => vec![write("*")],
            }
        }
        ("net" | "docker", [verb, _, ..]) if matches!(verb.as_str(), "start" | "stop") => {
            Vec::new()
        }
        ("sc", [verb, _, ..]) if verb == "query" => Vec::new(),
        _ => vec![write("*")],
    }
}

fn working_dir_scope(command: &str, args: &[String], directory: &str) -> Scope {
    if exe_name(command) != "git" {
        return write("*");
    }
    let words: Vec<_> = args.iter().map(String::as_str).collect();
    match words.as_slice() {
        ["rev-parse", "--abbrev-ref", "HEAD"] | ["diff", "--name-only", "--diff-filter=U"] => {
            read(directory)
        }
        ["pull", "--ff-only"] => write(directory),
        ["log", "--pretty=format:%H|%an|%ae|%ad|%s", "--name-status", rest @ ..]
            if rest.iter().all(|arg| {
                !arg.starts_with('-') || arg.starts_with("--since=") || arg.starts_with("--until=")
            }) =>
        {
            read(directory)
        }
        _ => write("*"),
    }
}

#[tauri::command]
#[allow(clippy::too_many_arguments, reason = "Keep existing Tauri IPC parameters")]
pub async fn sync_dir_to_server(
    app: AppHandle,
    workspace_operation_id: Option<String>,
    local_dir: String,
    remote_dir: String,
    username: String,
    password: String,
    server: String,
    tab_id: Option<String>,
    force: Option<bool>,
) -> Result<upload_module::UploadSyncResult, String> {
    let ipc_app = app.clone();
    run(
        &app,
        workspace_operation_id,
        vec![read(&local_dir)],
        async move {
            check_tree(&local_dir, false)?;
            upload_module::sync_dir_to_server(
                ipc_app, local_dir, remote_dir, username, password, server, tab_id, force,
            )
            .await
        },
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phase2_lease_rejects_nested_write_aliases_before_copying() {
        let root = std::env::temp_dir().join(format!("smom-copy-{}", uuid::Uuid::new_v4()));
        let source = root.join("source");
        let destination = root.join("destination");
        std::fs::create_dir_all(&source).unwrap();
        std::fs::create_dir(&destination).unwrap();
        let original = source.join("sample.dll");
        std::fs::write(&original, "isolated").unwrap();
        assert!(check_copy_scope(source.to_str().unwrap(), destination.to_str().unwrap()).is_ok());
        std::fs::hard_link(original, destination.join("sample.dll")).unwrap();
        let error =
            check_copy_scope(source.to_str().unwrap(), destination.to_str().unwrap()).unwrap_err();
        assert!(error.starts_with("WorkspaceScopeUnverified"));
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[tauri::command]
pub async fn build_project_release(
    app: AppHandle,
    workspace_operation_id: Option<String>,
    project_file_path: String,
    msbuild_path: String,
    is_rebuild: bool,
    build_mode: String,
) -> Result<bool, String> {
    let scopes = super::msbuild_scope::scopes(std::slice::from_ref(&project_file_path));
    let expected = scopes
        .iter()
        .map(|scope| scope.path.clone())
        .collect::<Vec<_>>();
    run(&app, workspace_operation_id, scopes, async move {
        let actual = super::msbuild_scope::scopes(std::slice::from_ref(&project_file_path));
        if !actual.iter().map(|scope| &scope.path).eq(expected.iter()) {
            return Err("WorkspaceScopeUnverified: 构建路径在取得租约后改变".into());
        }
        tauri::async_runtime::spawn_blocking(move || {
            crate::utils::msbuild::build_project(
                &project_file_path,
                &msbuild_path,
                is_rebuild,
                &build_mode,
            )
        })
        .await
        .map_err(|_| "WorkspaceOutcomeUncertain: 无法确认构建已退出".to_string())??;
        Ok(true)
    })
    .await
}
