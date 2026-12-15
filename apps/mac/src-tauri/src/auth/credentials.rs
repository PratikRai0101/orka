use keyring::{credential::CredentialApi, Entry, Error, Result};
use std::{
    any::Any,
    ffi::OsStr,
    io,
    ptr::{null, null_mut},
    slice,
};
use windows_sys::Win32::{
    Foundation::{LocalFree, ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS},
    Security::Cryptography::{
        CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    },
    System::Registry::{
        RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegGetValueW, RegOpenKeyExW, RegSetValueExW,
        HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_BINARY,
        REG_OPTION_NON_VOLATILE, RRF_RT_REG_BINARY,
    },
};
use zeroize::Zeroize;

const MAX_SECRET_BYTES: usize = 64 * 1024;
const MAX_BLOB_BYTES: usize = MAX_SECRET_BYTES + 4096;
const KEY: *const u16 = windows_sys::w!("Software\\Orka\\Credentials");

pub(crate) fn credential(service: &str, name: &str) -> Entry {
    let scope = crate::db::digest(format!("{service}\0{name}").as_bytes());
    Entry::new_with_credential(Box::new(ProtectedCredential { scope }))
}

struct Key(HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        // The wrapper owns the non-predefined handle returned by the registry.
        unsafe { RegCloseKey(self.0) };
    }
}

fn registry_result(status: u32) -> Result<()> {
    match status {
        ERROR_SUCCESS => Ok(()),
        ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => Err(Error::NoEntry),
        _ => Err(Error::NoStorageAccess(Box::new(
            io::Error::from_raw_os_error(status as i32),
        ))),
    }
}

struct ProtectedCredential {
    scope: String,
}

impl ProtectedCredential {
    fn name(&self) -> Vec<u16> {
        crate::windows_platform::wide(OsStr::new(&self.scope))
            .expect("Credential scope is hexadecimal")
    }

    fn open_key(create: bool) -> Result<Key> {
        let mut handle = null_mut();
        // The static subkey name is terminated. The output slot is written only on success.
        let status = unsafe {
            if create {
                RegCreateKeyExW(
                    HKEY_CURRENT_USER,
                    KEY,
                    0,
                    null(),
                    REG_OPTION_NON_VOLATILE,
                    KEY_SET_VALUE,
                    null(),
                    &mut handle,
                    null_mut(),
                )
            } else {
                RegOpenKeyExW(HKEY_CURRENT_USER, KEY, 0, KEY_SET_VALUE, &mut handle)
            }
        };
        registry_result(status)?;
        Ok(Key(handle))
    }

    fn transform(&self, bytes: &[u8], protect: bool) -> Result<Vec<u8>> {
        if bytes.len() > MAX_BLOB_BYTES {
            return Err(Error::TooLong(
                "credential data".into(),
                MAX_BLOB_BYTES as u32,
            ));
        }
        let blob = |bytes: &[u8]| CRYPT_INTEGER_BLOB {
            cbData: bytes.len() as u32,
            pbData: bytes.as_ptr().cast_mut(),
        };
        let input = blob(bytes);
        let scope = blob(self.scope.as_bytes());
        let mut output = CRYPT_INTEGER_BLOB::default();
        // DPAPI only reads input and scope. The flags bind the blob to the current
        // Windows user and forbid a UI prompt in the background daemon.
        let success = unsafe {
            if protect {
                CryptProtectData(
                    &input,
                    null(),
                    &scope,
                    null(),
                    null(),
                    CRYPTPROTECT_UI_FORBIDDEN,
                    &mut output,
                )
            } else {
                CryptUnprotectData(
                    &input,
                    null_mut(),
                    &scope,
                    null(),
                    null(),
                    CRYPTPROTECT_UI_FORBIDDEN,
                    &mut output,
                )
            }
        };
        if success == 0 {
            return Err(Error::NoStorageAccess(Box::new(io::Error::last_os_error())));
        }
        if output.pbData.is_null() {
            return Ok(Vec::new());
        }
        // A successful call owns a DPAPI allocation of exactly cbData bytes.
        let result = unsafe {
            let output_bytes = slice::from_raw_parts_mut(output.pbData, output.cbData as usize);
            let result = output_bytes.to_vec();
            output_bytes.zeroize();
            LocalFree(output.pbData.cast());
            result
        };
        Ok(result)
    }
}

impl CredentialApi for ProtectedCredential {
    fn set_secret(&self, secret: &[u8]) -> Result<()> {
        if secret.len() > MAX_SECRET_BYTES {
            return Err(Error::TooLong("credential".into(), MAX_SECRET_BYTES as u32));
        }
        let protected = self.transform(secret, true)?;
        let key = Self::open_key(true)?;
        let name = self.name();
        // Write one complete encrypted value under the current user's registry hive.
        registry_result(unsafe {
            RegSetValueExW(
                key.0,
                name.as_ptr(),
                0,
                REG_BINARY,
                protected.as_ptr(),
                protected.len() as u32,
            )
        })
    }

    fn get_secret(&self) -> Result<Vec<u8>> {
        let name = self.name();
        let mut handle = null_mut();
        // The static subkey name is terminated and the handle slot is valid for this call.
        registry_result(unsafe {
            RegOpenKeyExW(HKEY_CURRENT_USER, KEY, 0, KEY_QUERY_VALUE, &mut handle)
        })?;
        let key = Key(handle);
        let mut protected = vec![0u8; MAX_BLOB_BYTES];
        let mut size = protected.len() as u32;
        // The supplied buffer remains writable for its stated capacity until this synchronous call returns.
        registry_result(unsafe {
            RegGetValueW(
                key.0,
                null(),
                name.as_ptr(),
                RRF_RT_REG_BINARY,
                null_mut(),
                protected.as_mut_ptr().cast(),
                &mut size,
            )
        })?;
        self.transform(&protected[..size as usize], false)
    }

    fn delete_credential(&self) -> Result<()> {
        let key = Self::open_key(false)?;
        let name = self.name();
        // The handle and terminated value name remain valid through the call.
        registry_result(unsafe { RegDeleteValueW(key.0, name.as_ptr()) })
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn large_credentials_round_trip_and_remain_scope_bound() {
        let service = uuid::Uuid::new_v4().to_string();
        let first = credential(&service, "one");
        let second = credential(&service, "two");
        let value = "sample with accented text é".repeat(600);

        assert!(matches!(first.get_password(), Err(Error::NoEntry)));
        first.set_password(&value).unwrap();
        let loaded = credential(&service, "one").get_password();
        let other = second.get_password();
        first.delete_credential().unwrap();

        assert_eq!(loaded.unwrap(), value);
        assert!(matches!(other, Err(Error::NoEntry)));
        assert!(matches!(first.get_password(), Err(Error::NoEntry)));
    }
}
