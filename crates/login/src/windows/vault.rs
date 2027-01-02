//! Windows Credential Manager. Пароль больше никуда не пишется.

use std::ptr;

use windows::{
    Win32::{
        Foundation::ERROR_NOT_FOUND,
        Security::Credentials::{
            CRED_ENUMERATE_FLAGS, CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW,
            CredDeleteW, CredEnumerateW, CredFree, CredReadW, CredWriteW,
        },
    },
    core::{PCWSTR, PWSTR},
};

use crate::error::{ErrorCode as E, Res};
use crate::secret::{Secret, VAULT_PREFIX, Vault, wipe};

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}
fn not_found(e: &windows::core::Error) -> bool {
    e.code() == ERROR_NOT_FOUND.to_hresult()
}

pub(crate) struct CredentialManager;

impl Vault for CredentialManager {
    fn save(&self, target: &str, user: &str, secret: &Secret) -> Res<()> {
        let password = secret.expose();
        let mut target = wide(target);
        let mut username = wide(user);
        let credential = CREDENTIALW {
            Type: CRED_TYPE_GENERIC,
            TargetName: PWSTR(target.as_mut_ptr()),
            CredentialBlobSize: (password.len() * 2) as u32,
            CredentialBlob: password.as_ptr() as *mut u8,
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            UserName: PWSTR(username.as_mut_ptr()),
            ..Default::default()
        };
        unsafe { CredWriteW(&credential, 0) }.map_err(|_| E::VaultSave)
    }
    fn delete(&self, target: &str) -> Res<()> {
        let target = wide(target);
        match unsafe { CredDeleteW(PCWSTR(target.as_ptr()), CRED_TYPE_GENERIC, None) } {
            Ok(()) => Ok(()),
            Err(e) if not_found(&e) => Ok(()),
            Err(_) => Err(E::VaultDelete),
        }
    }
    fn read(&self, target: &str) -> Res<Secret> {
        let target = wide(target);
        let mut credential: *mut CREDENTIALW = ptr::null_mut();
        unsafe {
            CredReadW(
                PCWSTR(target.as_ptr()),
                CRED_TYPE_GENERIC,
                Some(0),
                &mut credential,
            )
        }
        .map_err(|e| {
            if not_found(&e) {
                E::PasswordNotSaved
            } else {
                E::VaultRead
            }
        })?;
        if credential.is_null() {
            return Err(E::VaultRead);
        }
        // CredReadW allocates one block. Clear its blob before freeing it.
        unsafe {
            let c = &mut *credential;
            let n = c.CredentialBlobSize as usize;
            let result = if c.Type == CRED_TYPE_GENERIC
                && !c.CredentialBlob.is_null()
                && (2..=512).contains(&n)
                && n.is_multiple_of(2)
            {
                let bytes = std::slice::from_raw_parts_mut(c.CredentialBlob, n);
                let mut units = Vec::with_capacity(n / 2);
                for pair in bytes.as_chunks::<2>().0 {
                    units.push(u16::from_le_bytes(*pair));
                }
                wipe(bytes);
                if units.contains(&0)
                    || char::decode_utf16(units.iter().copied())
                        .any(|c| c.is_err() || c.is_ok_and(|c| c.is_control()))
                {
                    wipe(&mut units);
                    Err(E::VaultRead)
                } else {
                    Ok(Secret::from_utf16(units))
                }
            } else {
                Err(E::VaultRead)
            };
            CredFree(credential.cast());
            result
        }
    }
    fn list(&self) -> Res<Vec<String>> {
        let filter = wide(&format!("{VAULT_PREFIX}*"));
        let mut count = 0u32;
        let mut list: *mut *mut CREDENTIALW = ptr::null_mut();
        let found = unsafe {
            CredEnumerateW(
                PCWSTR(filter.as_ptr()),
                None::<CRED_ENUMERATE_FLAGS>,
                &mut count,
                &mut list,
            )
        };
        if let Err(e) = found {
            return if not_found(&e) {
                Ok(Vec::new())
            } else {
                Err(E::VaultRead)
            };
        }
        // SAFETY: система вернула count указателей одним блоком; пароли стираются до CredFree.
        unsafe {
            let mut names = Vec::new();
            for &item in std::slice::from_raw_parts(list, count as usize) {
                let c = &mut *item;
                if !c.CredentialBlob.is_null() {
                    wipe(std::slice::from_raw_parts_mut(
                        c.CredentialBlob,
                        c.CredentialBlobSize as usize,
                    ));
                }
                if let Ok(name) = c.TargetName.to_string()
                    && c.Type == CRED_TYPE_GENERIC
                    && name.starts_with(VAULT_PREFIX)
                {
                    names.push(name);
                }
            }
            CredFree(list.cast());
            Ok(names)
        }
    }
}
