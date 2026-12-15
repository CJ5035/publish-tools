// 防止在发布时在 Windows 上添加额外的控制台窗口，请勿删除！！
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use SmomPublish::shutdown;
use tauri::Manager;
use SmomPublish::cmd_module::auto_start_module;
use SmomPublish::cmd_module::file_module;
use SmomPublish::cmd_module::parse_sln_module;
use SmomPublish::cmd_module::tfs_module;
use SmomPublish::cmd_module::upload_module;
use SmomPublish::cmd_module::workspace_commands;

// 了解更多关于 Tauri 命令的信息，请访问：https://tauri.app/v1/guides/features/command
#[tauri::command]
fn greet(name: &str) -> String {
    format!("你好, {}! 欢迎来到 Rust!", name)
}

// 退出应用程序
#[tauri::command]
fn exit_app(app: tauri::AppHandle, code: i32) -> Result<shutdown::ShutdownReport,String> {
    shutdown::request_exit(&app,code)
}

#[tauri::command]
fn cancel_shutdown_job(app: tauri::AppHandle, job_id: i64) -> Result<(), String> {
    SmomPublish::mcp::queue::cancel(&app, job_id).map(|_| ())
}

/// 获取 MCP 配置
#[tauri::command]
fn get_mcp_config(app_handle: tauri::AppHandle) -> Result<SmomPublish::config::McpConfig, String> {
    let cfg = SmomPublish::config::load(&app_handle);
    Ok(cfg.mcp)
}

/// 更新 MCP 配置（保存后立即生效：启动/停止 MCP 服务）
#[tauri::command]
fn update_mcp_config(
    app_handle: tauri::AppHandle,
    mcp_enabled: Option<bool>,
    mcp_port: Option<u16>,
) -> Result<SmomPublish::config::McpConfig, String> {
    let _permit = shutdown::admit()?;
    let cfg = SmomPublish::config::update_mcp_config(&app_handle, mcp_enabled, mcp_port)?;
    Ok(cfg.mcp)
}

/// 获取 MCP 运行状态（持久化，不依赖事件时序）
#[tauri::command]
fn get_mcp_status() -> String {
    SmomPublish::config::get_mcp_status()
}

/// 前端回传 MCP 动作执行结果
#[tauri::command]
fn mcp_action_result(
    request_id: String,
    success: bool,
    message: String,
    code: Option<i32>,
) -> bool {
    SmomPublish::mcp::bridge::complete(&request_id, success, message, code)
}

/// 前端上报 MCP 动作心跳进度
#[tauri::command]
fn mcp_action_progress(request_id: String) -> bool {
    SmomPublish::mcp::bridge::progress(&request_id)
}

/// 前端通知后端已完成 `"mcp-action"` 事件监听注册
#[tauri::command]
fn mcp_frontend_ready() {
    SmomPublish::mcp::queue::mark_frontend_ready();
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_http::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_notification::init())
        .plugin(
            tauri_plugin_sql::Builder::default()
                .build(),
        )
        .plugin(tauri_plugin_single_instance::init(|app, args, cwd| {
            if let Some(window) = app.get_webview_window("main") {
                // 如果窗口最小化了，先恢复
                let _ = window.unminimize();
                // 显示window窗口
                let _ = window.show();
                // 然后将窗口激活、置顶
                let _ = window.set_focus();
            }
            println!("应用程序已启动，参数: {:?}, 工作目录: {:?}", args, cwd);
        }))
        .on_page_load(|webview, payload| {
            if webview.label()=="main" && matches!(payload.event(), tauri::webview::PageLoadEvent::Started) {
                SmomPublish::mcp::queue::frontend_loading();
            }
        })
        .setup(|app| {
            // 窗口标题动态带版本：标题文本取自 tauri.conf.json，版本取自 Cargo.toml（均派生自 package.json 单一事实源）
            // 注意：webview 内 document.title 不会同步到原生窗口标题，必须在 Rust 侧设置
            if let Some(window) = app.get_webview_window("main") {
                let base = window.title().unwrap_or_else(|_| "SMOM平台发布工具".to_string());
                let _ = window.set_title(&format!("{} v{}", base, app.package_info().version));
            }

            app.manage(shutdown::coordinator());

            let workspace_ready = SmomPublish::mcp::db::open_db(app.handle()).and_then(|mut db| {
                SmomPublish::workspace::initialize(&mut db).map_err(|error| error.to_string())
            });
            if let Err(error) = workspace_ready {
                shutdown::coordinator().initialization_failed("WorkspaceUnavailable");
                eprintln!("工作区保护初始化失败：{}", error);
            }
            app.manage(SmomPublish::workspace::WorkspaceManager::new(app.handle()));
            app.manage(SmomPublish::test_environment::TestEnvironmentManager::new(app.handle()));
            if let Err(error) = app.state::<SmomPublish::test_environment::TestEnvironmentManager>()
                .recover_startup(app.handle())
            {
                shutdown::coordinator().initialization_failed(&error.code);
                eprintln!("测试环境启动恢复不可用，错误码 {}", error.code);
            }

            // 初始化 MCP Server 管理（按配置启动；后续配置变更通过 update_mcp_config 动态启停）
            SmomPublish::mcp::manager::init(app.handle());

            // 启动 MCP 发布任务串行队列 worker
            SmomPublish::mcp::queue::start(app.handle().clone());
            SmomPublish::tray::smom_menu(app.handle())?;

            // 开机自启（--autostart）场景：静默驻留系统托盘，不显示主窗口
            if std::env::args().any(|arg| arg == "--autostart") {
                if let Some(window) = app.get_webview_window("main") {
                    let _ = window.hide();
                }
            }

            Ok(())
        })
        // 注册[前端调用]命令
        .invoke_handler(tauri::generate_handler![
            greet,
            exit_app,
            cancel_shutdown_job,
            shutdown::get_shutdown_status,
            shutdown::cancel_shutdown,
            shutdown::retry_shutdown,
            shutdown::prepare_update,
            SmomPublish::mcp::queue::create_publish_schedule,
            SmomPublish::mcp::queue::claim_schedule,
            SmomPublish::mcp::queue::confirm_schedule,
            SmomPublish::mcp::queue::scheduler_ready,
            SmomPublish::workspace::workspace_recheck,
            SmomPublish::workspace::workspace_begin_deploy,
            SmomPublish::workspace::workspace_cleanup_failed,
            auto_start_module::get_auto_start,
            auto_start_module::set_auto_start,
            get_mcp_config,
            update_mcp_config,
            get_mcp_status,
            mcp_action_result,
            SmomPublish::mcp::bridge::claim_mcp_action,
            mcp_action_progress,
            mcp_frontend_ready,
            SmomPublish::test_environment::commands::test_env_list_profiles,
            SmomPublish::test_environment::commands::test_env_start,
            SmomPublish::test_environment::commands::test_env_status,
            SmomPublish::test_environment::commands::test_env_check_environment,
            SmomPublish::test_environment::commands::test_env_resource_recovery_details,
            SmomPublish::test_environment::commands::test_env_logs,
            SmomPublish::test_environment::commands::test_env_retry_login,
            SmomPublish::test_environment::commands::test_env_stop,
            SmomPublish::test_environment::commands::test_env_list_runs,
            SmomPublish::test_environment::commands::test_env_get_recovery_details,
            SmomPublish::test_environment::commands::test_env_retry_recovery,
            SmomPublish::test_environment::commands::test_env_keep_current,
            SmomPublish::test_environment::commands::test_env_save_recovery_copy,
            SmomPublish::test_environment::commands::test_env_preview_template,
            SmomPublish::test_environment::commands::test_env_export_template,
            SmomPublish::test_environment::commands::test_env_get_profile,
            SmomPublish::test_environment::commands::test_env_save_profile,
            SmomPublish::test_environment::commands::test_env_save_project_profile,
            SmomPublish::test_environment::commands::test_env_archive_profile,
            SmomPublish::test_environment::commands::test_env_take_project_draft,
            SmomPublish::test_environment::commands::test_env_publish_candidates,
            SmomPublish::test_environment::commands::test_env_scan,
            SmomPublish::test_environment::commands::test_env_database_projects,
            SmomPublish::test_environment::commands::test_env_list_connectors,
            SmomPublish::test_environment::commands::test_env_save_connector,
            SmomPublish::test_environment::commands::test_env_preview_connector_file,
            SmomPublish::test_environment::commands::test_env_import_connector,
            SmomPublish::test_environment::commands::test_env_get_endpoints,
            SmomPublish::test_environment::commands::test_env_set_mcp_enabled,
            SmomPublish::test_environment::commands::test_env_get_client_config,
            SmomPublish::workspace::workspace_acquire,
            SmomPublish::workspace::workspace_attach,
            SmomPublish::workspace::workspace_finish,
            SmomPublish::workspace::workspace_list_holds,
            SmomPublish::workspace::workspace_confirm_finished,
            SmomPublish::cmd_module::msbuild_scope::workspace_build_scopes,
            file_module::exists,
            workspace_commands::create_dir,
            file_module::open_dir,
            workspace_commands::copy_dll_files,
            workspace_commands::copy_dll_files_by_time,
            workspace_commands::copy_path,
            workspace_commands::compress_zip,
            workspace_commands::read_files,
            workspace_commands::list_files_with_meta,
            workspace_commands::delete_paths,
            workspace_commands::move_file,
            workspace_commands::copy_path_by_time,
            workspace_commands::is_dir_empty,
            workspace_commands::build_project_release,
            workspace_commands::upload_server_files,
            workspace_commands::download_server_files,
            workspace_commands::execute_remote_command,
            workspace_commands::execute_local_command,
            workspace_commands::exec_local_command_spawn,
            workspace_commands::execute_local_command_with_working_dir,
            file_module::server_connection,
            workspace_commands::un_zip,
            workspace_commands::read_all_dlls,
            file_module::read_dlls_in_date_range,
            workspace_commands::save_content_to_file,
            workspace_commands::read_content_to_file,
            workspace_commands::zip_dir,
            file_module::get_encryption_key,
            workspace_commands::delete_files_with_prefix,
            workspace_commands::copy_sie_dlls,
            workspace_commands::copy_non_sie_dlls,
            workspace_commands::copy_dll_files_by_name,
            workspace_commands::copy_dll_files_by_names,
            workspace_commands::read_dlls_by_name,
            file_module::invalidate_ssh_session,
            workspace_commands::sync_dir_to_server,
            upload_module::cancel_sync_upload,
            file_module::scan_server_directories,
            file_module::scan_server_services,
            file_module::scan_wpf_publish_dirs,
            file_module::check_service_health,
            workspace_commands::upgrade_module_version,
            workspace_commands::wpf_archive_file,
            workspace_commands::wpf_finish_archive_run,
            workspace_commands::wpf_pin_archive_run,
            workspace_commands::wpf_prune_archive,
            workspace_commands::wpf_list_archive_runs,
            workspace_commands::wpf_verify_promote,
            parse_sln_module::parse_sln_project,
            parse_sln_module::find_assembly_name,
            tfs_module::detect_tfs_workspace,
            file_module::find_tf_exe_path,
            file_module::find_msbuild_path,
            file_module::find_git_exe_path,
        ])
        // 保持前端在后台运行
        .on_window_event(|window, event| if let tauri::WindowEvent::CloseRequested { api, .. } = event {
            if let Err(e) = window.hide() {
                eprintln!("隐藏窗口失败: {:?}", e);
            }
            api.prevent_close();
        })
        .build(tauri::generate_context!())
        .expect("运行Tauri应用程序出错，请检查！")
        .run(|app, event| {
            if let tauri::RunEvent::ExitRequested { api, code, .. } = event {
                if !shutdown::coordinator().allows_exit(code) {
                    api.prevent_exit();
                    let _ = shutdown::request_exit(app, code.unwrap_or(0));
                }
            }
        });

    // 应用退出时停止 MCP 服务（清理管理循环）
    SmomPublish::mcp::manager::stop_after_run();
}
