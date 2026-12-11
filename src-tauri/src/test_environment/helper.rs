use super::TestEnvError;
use tauri::{path::BaseDirectory, AppHandle, Manager};

pub(super) fn probe(app: &AppHandle, path: &str) -> Result<String, TestEnvError> {
    let script = app
        .path()
        .resolve("test_environment/bridge.ps1", BaseDirectory::Resource)
        .map_err(|_| unavailable())?;
    if !script.is_file() {
        return Err(unavailable());
    }
    platform::probe(&script, path)
}

fn unavailable() -> TestEnvError {
    TestEnvError::new(
        "HelperUnavailable",
        "找不到测试环境 helper 或系统 Windows PowerShell",
    )
}

#[cfg(windows)]
mod platform {
    use super::{unavailable, TestEnvError};
    use serde::Deserialize;
    use std::{
        ffi::OsString,
        io::{Read, Write},
        os::windows::{ffi::OsStringExt, process::CommandExt},
        path::{Path, PathBuf},
        process::{Child, Command, ExitStatus, Stdio},
        thread,
        time::{Duration, Instant},
    };
    use windows_sys::Win32::System::{
        SystemInformation::GetSystemDirectoryW, Threading::CREATE_NO_WINDOW,
    };

    const TIMEOUT: Duration = Duration::from_secs(10);
    const MAX_BYTES: usize = 256 * 1024;

    fn powershell() -> Result<PathBuf, TestEnvError> {
        let mut system = [0u16; 32768];
        // SAFETY: The buffer has the passed length and remains live during the call.
        let length =
            unsafe { GetSystemDirectoryW(system.as_mut_ptr(), system.len() as u32) } as usize;
        if length == 0 || length >= system.len() {
            return Err(unavailable());
        }
        Ok(PathBuf::from(OsString::from_wide(&system[..length]))
            .join("WindowsPowerShell/v1.0/powershell.exe"))
    }

    fn protocol_error() -> TestEnvError {
        TestEnvError::new(
            "HelperProtocolError",
            "PowerShell helper 的 JSON 回显校验失败",
        )
    }

    fn process_error() -> TestEnvError {
        TestEnvError::new(
            "HelperExecutionFailed",
            "PowerShell helper 执行失败，请检查系统脚本执行策略",
        )
    }

    fn wait(child: &mut Child) -> Result<ExitStatus, TestEnvError> {
        let deadline = Instant::now() + TIMEOUT;
        loop {
            match child.try_wait() {
                Ok(Some(status)) => return Ok(status),
                Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(20)),
                Ok(None) => {
                    return Err(TestEnvError::new(
                        "HelperTimeout",
                        "PowerShell helper 在 10 秒内未完成探测",
                    ))
                }
                Err(_) => return Err(process_error()),
            }
        }
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Reply {
        op: String,
        path: String,
        ps_major: u32,
        ps_minor: u32,
    }

    pub(super) fn probe(script: &Path, path: &str) -> Result<String, TestEnvError> {
        let input = serde_json::to_vec(&serde_json::json!({"op":"probe", "path":path}))
            .map_err(|_| protocol_error())?;
        if input.len() > MAX_BYTES {
            return Err(protocol_error());
        }
        let powershell = powershell()?;
        let modules = powershell.with_file_name("Modules");
        let mut child = Command::new(powershell)
            .args(["-NoProfile", "-NonInteractive", "-File"])
            // Windows PowerShell 5.1 rejects the verbatim prefix returned by Tauri.
            .arg(dunce::simplified(script))
            .env("PSModulePath", modules)
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| unavailable())?;
        let mut stdin = child.stdin.take().expect("helper stdin is piped");
        let stdout = child.stdout.take().expect("helper stdout is piped");
        let bytes = thread::scope(|scope| {
            let writer = scope.spawn(move || stdin.write_all(&input));
            let reader = scope.spawn(move || {
                let mut output = Vec::new();
                stdout
                    .take((MAX_BYTES + 1) as u64)
                    .read_to_end(&mut output)?;
                Ok::<_, std::io::Error>(output)
            });
            let status = wait(&mut child);
            if status.is_err() {
                let _ = child.kill();
                let _ = child.wait();
            }
            if !status?.success() {
                return Err(process_error());
            }
            writer
                .join()
                .map_err(|_| process_error())?
                .map_err(|_| process_error())?;
            reader
                .join()
                .map_err(|_| process_error())?
                .map_err(|_| process_error())
        })?;
        if bytes.len() > MAX_BYTES {
            return Err(protocol_error());
        }
        let reply: Reply = serde_json::from_slice(&bytes).map_err(|_| protocol_error())?;
        if reply.op != "probe" || reply.path != path || (reply.ps_major, reply.ps_minor) != (5, 1) {
            return Err(protocol_error());
        }
        Ok(format!(
            "PowerShell {}.{} JSON 往返验证通过",
            reply.ps_major, reply.ps_minor
        ))
    }
}

#[cfg(not(windows))]
mod platform {
    use super::{unavailable, TestEnvError};
    use std::path::Path;

    pub(super) fn probe(_: &Path, _: &str) -> Result<String, TestEnvError> {
        Err(unavailable())
    }
}
