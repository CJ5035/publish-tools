use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};

/// 编译项目
///
/// # Arguments
/// * `project_file_path` - 项目文件路径
/// * `msbuild_path` - MSBuild编译路径
/// * `is_rebuild` - 是否重新编译
///
/// # Returns
/// * `Ok(())` 成功
/// * `Err(String)` 失败，返回 MSBuild 错误输出
pub fn build_project(
    project_file_path: &str,
    msbuild_path: &str,
    is_rebuild: bool,
    build_mode: &str,
) -> Result<(), String> {
    let mut command =
        configure_msbuild_command(project_file_path, msbuild_path, is_rebuild, build_mode);

    let output = command
        .output()
        .map_err(|e| format!("启动 MSBuild 进程失败: {}", e))?;

    if output.status.success() {
        println!("编译 【{}】 成功.", project_file_path);
        Ok(())
    } else {
        // 过滤输出，只保留包含错误/警告的行，去掉 MSBuild 版本横幅等无关信息
        let all_output = String::from_utf8_lossy(&output.stdout).to_string();
        let fallback_output = String::from_utf8_lossy(&output.stderr).to_string();

        let final_msg = all_output
            .lines()
            .chain(fallback_output.lines())
            .filter(|line| line.contains(": error"))
            .map(|line| line.trim())
            .collect::<Vec<_>>()
            .join("\n");

        let final_msg = if !final_msg.is_empty() {
            final_msg
        } else {
            "编译失败，但未捕获到错误输出。请检查 MSBuild 路径或项目配置。".to_string()
        };

        eprintln!("编译 【{}】 失败: {}", project_file_path, final_msg);
        Err(final_msg)
    }
}

fn configure_msbuild_command(
    project_file_path: &str,
    msbuild_path: &str,
    is_rebuild: bool,
    build_mode: &str,
) -> Command {
    let mut command = Command::new(msbuild_path);

    // 编译目标：Rebuild 或 Build
    if is_rebuild {
        command.arg("/t:Rebuild");
    } else {
        command.arg("/t:Build");
    }

    let configuration = format!("/p:Configuration={}", build_mode);

    command
        .arg(project_file_path)
        .arg("/restore")
        .arg(&configuration)
        .arg("/m")
        // 关闭节点复用：否则 /m 拉起的 worker 节点在编译结束后仍常驻 15 分钟，反复编译会不断累积
        .arg("/nodeReuse:false")
        .arg("/v:quiet")
        .arg("/clp:ErrorsOnly")
        // 环境变量覆盖整棵子进程树（含 /restore 独立进程）
        .env("MSBUILDDISABLENODEREUSE", "1")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(0x08000000); // CREATE_NO_WINDOW
    command
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;

    #[test]
    fn msbuild_disables_node_reuse_for_rebuild() {
        let cmd = configure_msbuild_command(
            "D:\\demo\\Demo.sln",
            "C:\\MSBuild.exe",
            true,
            "Release",
        );
        let args: Vec<&OsStr> = cmd.get_args().collect();
        assert!(args.contains(&OsStr::new("/t:Rebuild")));
        assert!(args.contains(&OsStr::new("D:\\demo\\Demo.sln")));
        assert!(args.contains(&OsStr::new("/restore")));
        assert!(args.contains(&OsStr::new("/p:Configuration=Release")));
        assert!(args.contains(&OsStr::new("/m")));
        assert!(args.contains(&OsStr::new("/nodeReuse:false")));
        assert!(args.contains(&OsStr::new("/v:quiet")));
        assert!(args.contains(&OsStr::new("/clp:ErrorsOnly")));

        let envs: Vec<(&OsStr, Option<&OsStr>)> = cmd.get_envs().collect();
        assert!(envs.contains(&(
            OsStr::new("MSBUILDDISABLENODEREUSE"),
            Some(OsStr::new("1"))
        )));
    }

    #[test]
    fn msbuild_uses_build_target_when_not_rebuild() {
        let cmd = configure_msbuild_command(
            "D:\\demo\\Demo.sln",
            "C:\\MSBuild.exe",
            false,
            "Debug",
        );
        let args: Vec<&OsStr> = cmd.get_args().collect();
        assert!(args.contains(&OsStr::new("/t:Build")));
        assert!(args.contains(&OsStr::new("/p:Configuration=Debug")));
        assert!(args.contains(&OsStr::new("/nodeReuse:false")));
    }
}
