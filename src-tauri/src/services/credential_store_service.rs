use tauri::AppHandle;

use crate::error::AppError;

fn validate_key(key: &str) -> Result<(), AppError> {
    if key.is_empty() || key.contains('\0') {
        return Err(AppError::Validation("凭据标识不能为空或包含空字符".into()));
    }
    Ok(())
}

pub fn set_secret(app: Option<&AppHandle>, key: &str, secret: &str) -> Result<(), AppError> {
    validate_key(key)?;
    if secret.is_empty() || secret.len() > 2048 {
        return Err(AppError::Validation(
            "令牌不能为空且不能超过 2048 字节".into(),
        ));
    }
    platform::set(app, key, secret)
}

pub fn get_secret(app: Option<&AppHandle>, key: &str) -> Result<Option<String>, AppError> {
    validate_key(key)?;
    platform::get(app, key)
}

pub fn has_secret(app: Option<&AppHandle>, key: &str) -> Result<bool, AppError> {
    Ok(get_secret(app, key)?.is_some())
}

pub fn delete_secret(app: Option<&AppHandle>, key: &str) -> Result<(), AppError> {
    validate_key(key)?;
    platform::delete(app, key)
}

#[cfg(windows)]
mod platform {
    use super::*;
    use windows_sys::Win32::{
        Foundation::{GetLastError, ERROR_NOT_FOUND},
        Security::Credentials::{
            CredDeleteW, CredFree, CredReadW, CredWriteW, CREDENTIALW, CRED_PERSIST_LOCAL_MACHINE,
            CRED_TYPE_GENERIC,
        },
    };

    fn target(key: &str) -> Vec<u16> {
        key.encode_utf16().chain(Some(0)).collect()
    }

    fn failure() -> AppError {
        AppError::Validation("系统凭据库操作失败，请检查当前用户的凭据访问权限".into())
    }

    pub fn set(_app: Option<&AppHandle>, key: &str, secret: &str) -> Result<(), AppError> {
        let mut name = target(key);
        let mut blob = secret.as_bytes().to_vec();
        let credential = CREDENTIALW {
            Type: CRED_TYPE_GENERIC,
            TargetName: name.as_mut_ptr(),
            CredentialBlobSize: blob.len() as u32,
            CredentialBlob: blob.as_mut_ptr(),
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            ..unsafe { std::mem::zeroed() }
        };
        let success = unsafe { CredWriteW(&credential, 0) } != 0;
        blob.fill(0);
        if success {
            Ok(())
        } else {
            Err(failure())
        }
    }

    pub fn get(_app: Option<&AppHandle>, key: &str) -> Result<Option<String>, AppError> {
        let name = target(key);
        let mut credential: *mut CREDENTIALW = std::ptr::null_mut();
        if unsafe { CredReadW(name.as_ptr(), CRED_TYPE_GENERIC, 0, &mut credential) } == 0 {
            return if unsafe { GetLastError() } == ERROR_NOT_FOUND {
                Ok(None)
            } else {
                Err(failure())
            };
        }
        // Copy before freeing the system-owned credential, including on UTF-8 errors.
        let bytes = unsafe {
            let value = &*credential;
            if value.CredentialBlobSize == 0 {
                Vec::new()
            } else {
                std::slice::from_raw_parts(value.CredentialBlob, value.CredentialBlobSize as usize)
                    .to_vec()
            }
        };
        unsafe { CredFree(credential.cast()) };
        String::from_utf8(bytes).map(Some).map_err(|_| failure())
    }

    pub fn delete(_app: Option<&AppHandle>, key: &str) -> Result<(), AppError> {
        let name = target(key);
        if unsafe { CredDeleteW(name.as_ptr(), CRED_TYPE_GENERIC, 0) } != 0
            || unsafe { GetLastError() } == ERROR_NOT_FOUND
        {
            Ok(())
        } else {
            Err(failure())
        }
    }
}

#[cfg(not(windows))]
mod platform {
    use super::*;
    use sha2::{Digest, Sha256};
    use std::{
        collections::HashMap,
        sync::{Mutex, OnceLock},
    };
    use tauri::Manager;

    fn memory() -> &'static Mutex<HashMap<String, String>> {
        static SECRETS: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
        SECRETS.get_or_init(Mutex::default)
    }

    fn failure() -> AppError {
        AppError::Validation("本地凭据存储操作失败".into())
    }

    pub fn set(app: Option<&AppHandle>, key: &str, secret: &str) -> Result<(), AppError> {
        if app.is_some() {
            return Err(AppError::Validation(
                "当前平台尚未接入系统凭据管理器，暂不支持持久化保存访问令牌".into(),
            ));
        }
        memory()
            .lock()
            .map_err(|_| failure())?
            .insert(key.into(), secret.into());
        Ok(())
    }

    fn cleanup_legacy_file(app: &AppHandle, key: &str) -> Result<(), AppError> {
        let directory = app
            .path()
            .app_data_dir()
            .map_err(|_| failure())?
            .join("credentials");
        match std::fs::symlink_metadata(&directory) {
            Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_dir() => {
                return Err(failure())
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(_) => return Err(failure()),
        }
        match std::fs::remove_file(
            directory.join(format!("{:x}.secret", Sha256::digest(key.as_bytes()))),
        ) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(_) => Err(failure()),
        }
    }

    pub fn get(app: Option<&AppHandle>, key: &str) -> Result<Option<String>, AppError> {
        if let Some(app) = app {
            cleanup_legacy_file(app, key)?;
            return Ok(None);
        }
        Ok(memory().lock().map_err(|_| failure())?.get(key).cloned())
    }

    pub fn delete(app: Option<&AppHandle>, key: &str) -> Result<(), AppError> {
        if let Some(app) = app {
            cleanup_legacy_file(app, key)?;
        } else {
            memory().lock().map_err(|_| failure())?.remove(key);
        }
        Ok(())
    }
}
