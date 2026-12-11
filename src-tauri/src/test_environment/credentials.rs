use super::TestEnvError;

pub(super) use platform::{delete, list_business_targets, read, write};

pub(super) fn active_business_targets() -> std::collections::HashSet<String> {
    list_business_targets()
        .unwrap_or_default()
        .into_iter()
        .collect()
}

static NAMESPACE: std::sync::OnceLock<String> = std::sync::OnceLock::new();

pub(super) fn initialize_namespace(app_id: &str) {
    if app_id != "com.smompublish.tool" {
        let _ = NAMESPACE.set(format!("SmomPublish/{app_id}/testenv/"));
    }
}

fn business_prefix() -> &'static str {
    NAMESPACE
        .get()
        .map_or("SmomPublish/testenv/", String::as_str)
}

pub(super) fn target(suffix: &str) -> String {
    format!("{}{suffix}", business_prefix())
}

#[cfg(any(windows, test))]
fn is_business_target(target: &str) -> bool {
    let Some(relative) = target.strip_prefix(business_prefix()) else {
        return false;
    };
    let relative = relative.strip_prefix("connectors/").unwrap_or(relative);
    let Some((owner, credential)) = relative.split_once('/') else {
        return false;
    };
    [owner, credential]
        .into_iter()
        .all(|value| uuid::Uuid::parse_str(value).is_ok_and(|id| id.to_string() == value))
}

#[cfg(windows)]
mod platform {
    use super::{business_prefix, is_business_target, TestEnvError};
    use std::{ffi::c_void, ptr, slice};
    use windows_sys::Win32::{
        Foundation::{GetLastError, ERROR_NOT_FOUND},
        Security::Credentials::{
            CredDeleteW, CredEnumerateW, CredFree, CredReadW, CredWriteW, CREDENTIALW,
            CRED_MAX_CREDENTIAL_BLOB_SIZE, CRED_MAX_GENERIC_TARGET_NAME_LENGTH,
            CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC,
        },
    };

    struct CredentialBuffer(*mut c_void);

    impl Drop for CredentialBuffer {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: The successful Win32 call allocated this entire buffer.
                unsafe { CredFree(self.0) };
            }
        }
    }

    fn wide_target(target: &str) -> Result<Vec<u16>, TestEnvError> {
        let mut wide: Vec<_> = target.encode_utf16().collect();
        if wide.is_empty()
            || wide.len() > CRED_MAX_GENERIC_TARGET_NAME_LENGTH as usize
            || wide.contains(&0)
        {
            return Err(TestEnvError::new("InvalidCredential", "凭据标识无效"));
        }
        wide.push(0);
        Ok(wide)
    }

    pub(crate) fn write(target: &str, secret: &[u8]) -> Result<(), TestEnvError> {
        let mut target = wide_target(target)?;
        if secret.is_empty() || secret.len() > CRED_MAX_CREDENTIAL_BLOB_SIZE as usize {
            return Err(TestEnvError::new("InvalidCredential", "凭据内容长度无效"));
        }
        let credential = CREDENTIALW {
            Type: CRED_TYPE_GENERIC,
            TargetName: target.as_mut_ptr(),
            CredentialBlobSize: secret.len() as u32,
            CredentialBlob: secret.as_ptr().cast_mut(),
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            ..Default::default()
        };
        // SAFETY: CredWriteW reads the live, terminated target and input blob for this call.
        if unsafe { CredWriteW(&credential, 0) } == 0 {
            return Err(TestEnvError::new(
                "CredentialUnavailable",
                "写入本机凭据失败",
            ));
        }
        Ok(())
    }

    pub(crate) fn read(target: &str) -> Result<Option<Vec<u8>>, TestEnvError> {
        let target = wide_target(target)?;
        let mut raw = ptr::null_mut();
        // SAFETY: target is terminated and raw is a valid output slot.
        if unsafe { CredReadW(target.as_ptr(), CRED_TYPE_GENERIC, 0, &mut raw) } == 0 {
            // SAFETY: Read the calling thread's most recent Win32 error.
            return if unsafe { GetLastError() } == ERROR_NOT_FOUND {
                Ok(None)
            } else {
                Err(TestEnvError::new(
                    "CredentialUnavailable",
                    "读取本机凭据失败",
                ))
            };
        }
        let _buffer = CredentialBuffer(raw.cast());
        // SAFETY: On success raw points to the returned credential until CredFree.
        let credential = unsafe { &*raw };
        let size = credential.CredentialBlobSize as usize;
        if size == 0 {
            return Ok(Some(Vec::new()));
        }
        // SAFETY: Win32 returns a blob of CredentialBlobSize bytes in the same allocation.
        let blob = unsafe { slice::from_raw_parts(credential.CredentialBlob, size) };
        Ok(Some(blob.to_vec()))
    }

    pub(crate) fn delete(target: &str) -> Result<(), TestEnvError> {
        let target = wide_target(target)?;
        // SAFETY: target is a live, terminated UTF-16 string.
        if unsafe { CredDeleteW(target.as_ptr(), CRED_TYPE_GENERIC, 0) } == 0
            // SAFETY: Read the calling thread's most recent Win32 error.
            && unsafe { GetLastError() } != ERROR_NOT_FOUND
        {
            return Err(TestEnvError::new(
                "CredentialUnavailable",
                "删除本机凭据失败",
            ));
        }
        Ok(())
    }

    pub(crate) fn list_business_targets() -> Result<Vec<String>, TestEnvError> {
        let filter = wide_target(&format!("{}*", business_prefix()))?;
        let mut count = 0;
        let mut raw = ptr::null_mut();
        // SAFETY: filter is terminated and both out pointers refer to live variables.
        if unsafe { CredEnumerateW(filter.as_ptr(), 0, &mut count, &mut raw) } == 0 {
            // SAFETY: Read the calling thread's most recent Win32 error.
            return if unsafe { GetLastError() } == ERROR_NOT_FOUND {
                Ok(Vec::new())
            } else {
                Err(TestEnvError::new(
                    "CredentialUnavailable",
                    "枚举测试环境凭据失败",
                ))
            };
        }
        let _buffer = CredentialBuffer(raw.cast());
        if count == 0 {
            return Ok(Vec::new());
        }
        // SAFETY: Success returns count pointers with credentials inside the one buffer.
        let credentials = unsafe { slice::from_raw_parts(raw, count as usize) };
        let mut targets = Vec::new();
        for &pointer in credentials {
            // SAFETY: Every entry in the successfully enumerated array points to a credential.
            let credential = unsafe { &*pointer };
            if credential.Type != CRED_TYPE_GENERIC || credential.TargetName.is_null() {
                continue;
            }
            let name = credential.TargetName;
            let mut len = 0;
            // SAFETY: Win32 returns TargetName as a terminated UTF-16 string.
            while unsafe { *name.add(len) } != 0 {
                len += 1;
            }
            // SAFETY: len covers the returned UTF-16 string before its terminator.
            if let Ok(target) = String::from_utf16(unsafe { slice::from_raw_parts(name, len) }) {
                if is_business_target(&target) {
                    targets.push(target);
                }
            }
        }
        Ok(targets)
    }
}

#[cfg(not(windows))]
mod platform {
    use super::TestEnvError;

    fn unavailable() -> TestEnvError {
        TestEnvError::new("CredentialUnavailable", "本机凭据需要 Windows 凭据管理器")
    }

    pub(crate) fn write(_target: &str, _secret: &[u8]) -> Result<(), TestEnvError> {
        Err(unavailable())
    }

    pub(crate) fn read(_target: &str) -> Result<Option<Vec<u8>>, TestEnvError> {
        Err(unavailable())
    }

    pub(crate) fn delete(_target: &str) -> Result<(), TestEnvError> {
        Err(unavailable())
    }

    pub(crate) fn list_business_targets() -> Result<Vec<String>, TestEnvError> {
        Err(unavailable())
    }
}

#[cfg(test)]
mod tests {
    use super::is_business_target;

    #[test]
    fn phase1_credentials_only_enumerates_business_targets() {
        let owner = "78b46f47-3240-49fd-bda1-f79dbbbb21c7";
        let credential = "a5105127-c87e-4a71-9c56-fd966aee0b21";
        assert!(is_business_target(&format!(
            "SmomPublish/testenv/{owner}/{credential}"
        )));
        assert!(is_business_target(&format!(
            "SmomPublish/testenv/connectors/{owner}/{credential}"
        )));
        assert!(!is_business_target("SmomPublish/testenv/mcp-token"));
        assert!(!is_business_target(&format!(
            "SmomPublish/testenv/other/{owner}/{credential}"
        )));
        assert!(!is_business_target(&format!(
            "SmomPublish/testenv/{owner}/{credential}/other"
        )));
        assert!(!is_business_target(&format!(
            "SmomPublish/testenv/{owner}/test"
        )));
        assert!(!is_business_target(&format!(
            "Other/testenv/{owner}/{credential}"
        )));
    }
}
