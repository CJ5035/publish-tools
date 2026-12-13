use super::TestEnvError;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::{path::PathBuf, time::Duration};
use tauri::{path::BaseDirectory, AppHandle, Manager};

pub(super) fn probe(app: &AppHandle, path: &str) -> Result<String, TestEnvError> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Reply {
        path: String,
        ps_major: u32,
        ps_minor: u32,
    }
    let reply: Reply = call(
        app,
        "probe",
        &serde_json::json!({"path": path}),
        Duration::from_secs(10),
    )?;
    if reply.path != path || (reply.ps_major, reply.ps_minor) != (5, 1) {
        return Err(protocol_error());
    }
    Ok(format!(
        "PowerShell {}.{} JSON 往返验证通过",
        reply.ps_major, reply.ps_minor
    ))
}

fn script_path(app: &AppHandle) -> Result<PathBuf, TestEnvError> {
    let script = app
        .path()
        .resolve("test_environment/bridge.ps1", BaseDirectory::Resource)
        .map_err(|_| unavailable())?;
    if !script.is_file() {
        return Err(unavailable());
    }
    Ok(script)
}

pub(super) fn call<T: DeserializeOwned>(
    app: &AppHandle,
    op: &'static str,
    fields: &impl Serialize,
    timeout: Duration,
) -> Result<T, TestEnvError> {
    let mut request = serde_json::to_value(fields).map_err(|_| protocol_error())?;
    request
        .as_object_mut()
        .ok_or_else(protocol_error)?
        .insert("op".into(), op.into());
    let input = serde_json::to_vec(&request).map_err(|_| protocol_error())?;
    let bytes = platform::request(&script_path(app)?, input, timeout)?;
    let mut reply =
        serde_json::from_slice::<serde_json::Value>(&bytes).map_err(|_| protocol_error())?;
    if reply
        .as_object_mut()
        .and_then(|fields| fields.remove("op"))
        .as_ref()
        .and_then(serde_json::Value::as_str)
        != Some(op)
    {
        return Err(protocol_error());
    }
    serde_json::from_value(reply).map_err(|_| protocol_error())
}

fn protocol_error() -> TestEnvError {
    TestEnvError::new(
        "HelperProtocolError",
        "PowerShell helper 的 JSON 回显校验失败",
    )
}

fn unavailable() -> TestEnvError {
    TestEnvError::new(
        "HelperUnavailable",
        "找不到测试环境 helper 或系统 Windows PowerShell",
    )
}

#[cfg(windows)]
mod platform {
    use super::{protocol_error, unavailable, TestEnvError};
    use std::{
        ffi::OsString,
        io::{BufRead, BufReader, Read, Write},
        os::windows::{ffi::OsStringExt, process::CommandExt},
        path::{Path, PathBuf},
        process::{Child, Command, ExitStatus, Stdio},
        sync::mpsc,
        thread,
        time::{Duration, Instant},
    };
    use windows_sys::Win32::System::{
        SystemInformation::GetSystemDirectoryW, Threading::CREATE_NO_WINDOW,
    };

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

    fn process_error() -> TestEnvError {
        TestEnvError::new(
            "HelperExecutionFailed",
            "PowerShell helper 执行失败，请检查系统脚本执行策略",
        )
    }

    fn wait(child: &mut Child, timeout: Duration) -> Result<ExitStatus, TestEnvError> {
        let deadline = Instant::now() + timeout;
        loop {
            match child.try_wait() {
                Ok(Some(status)) => return Ok(status),
                Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(20)),
                Ok(None) => {
                    return Err(TestEnvError::new(
                        "HelperTimeout",
                        "PowerShell helper 未在操作截止时间前返回",
                    ))
                }
                Err(_) => return Err(process_error()),
            }
        }
    }

    pub(super) fn request(
        script: &Path,
        input: Vec<u8>,
        timeout: Duration,
    ) -> Result<Vec<u8>, TestEnvError> {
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
        let deadline = Instant::now() + timeout;
        let (sent, written) = mpsc::channel();
        thread::spawn(move || {
            let result = stdin.write_all(&input);
            drop(stdin);
            let _ = sent.send(result);
        });
        let (reply, received) = mpsc::channel();
        thread::spawn(move || {
            let mut output = Vec::new();
            let result = BufReader::new(stdout.take((MAX_BYTES + 1) as u64))
                .read_until(b'\n', &mut output)
                .map(|_| output);
            let _ = reply.send(result);
        });
        let status = match wait(
            &mut child,
            deadline.saturating_duration_since(Instant::now()),
        ) {
            Ok(status) => status,
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(error);
            }
        };
        if !status.success() {
            return Err(process_error());
        }
        written
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .map_err(|_| process_error())?
            .map_err(|_| process_error())?;
        let bytes = received
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .map_err(|_| process_error())?
            .map_err(|_| process_error())?;
        if bytes.len() > MAX_BYTES {
            return Err(protocol_error());
        }
        Ok(bytes)
    }
}

#[cfg(not(windows))]
mod platform {
    use super::{unavailable, TestEnvError};
    use std::path::Path;

    pub(super) fn request(
        _: &Path,
        _: Vec<u8>,
        _: std::time::Duration,
    ) -> Result<Vec<u8>, TestEnvError> {
        Err(unavailable())
    }
}

// Client tools may process credentials. Only bounded JSON crosses the pipe.
pub(super) fn client_json(
    mut command: std::process::Command,
    input: Vec<u8>,
    deadline: std::time::Instant,
    cancel: &tokio_util::sync::CancellationToken,
    failure: &str,
) -> Result<serde_json::Value, TestEnvError> {
    use std::os::windows::process::CommandExt;
    use std::{
        io::{Read, Write},
        process::Stdio,
        sync::mpsc,
        thread,
    };
    let fail = || super::run::error(failure);
    if cancel.is_cancelled() {
        return Err(super::run::error("Cancelled"));
    }
    if std::time::Instant::now() >= deadline {
        return Err(super::run::error("LoginTimeout"));
    }
    let mut child = command
        .creation_flags(0x08000000)
        .stdin(Stdio::piped())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|_| fail())?;
    let mut stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let _ = stdin.write_all(&input);
    });
    thread::spawn(move || {
        let mut bytes = vec![];
        let _ = tx.send(stdout.take(4194305).read_to_end(&mut bytes).map(|_| bytes));
    });
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => break,
            Ok(Some(_)) => return Err(fail()),
            Ok(None) if !cancel.is_cancelled() && std::time::Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(25))
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(super::run::error(if cancel.is_cancelled() {
                    "Cancelled"
                } else {
                    "LoginTimeout"
                }));
            }
        }
    }
    let bytes = rx
        .recv_timeout(deadline.saturating_duration_since(std::time::Instant::now()))
        .map_err(|_| fail())?
        .map_err(|_| fail())?;
    if bytes.len() > 4194304 || cancel.is_cancelled() || std::time::Instant::now() >= deadline {
        return Err(fail());
    }
    serde_json::from_slice(&bytes).map_err(|_| fail())
}
