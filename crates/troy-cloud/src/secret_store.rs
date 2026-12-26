use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{compiler_fence, AtomicU64, Ordering};

use troy_model::sha256_hex;

use crate::traits::{CloudError, SecretStore};

static TEMP_FILE_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Default, PartialEq, Eq)]
pub struct ZeroizingString {
    inner: String,
}

impl ZeroizingString {
    #[must_use]
    pub fn new(value: impl Into<String>) -> Self {
        Self {
            inner: value.into(),
        }
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        self.inner.as_str()
    }

    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        self.inner.as_bytes()
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.inner.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.inner.is_empty()
    }

    #[must_use]
    pub fn constant_time_eq(&self, other: &str) -> bool {
        constant_time_str_eq(self.inner.as_str(), other)
    }
}

impl From<String> for ZeroizingString {
    fn from(value: String) -> Self {
        Self { inner: value }
    }
}

impl From<&str> for ZeroizingString {
    fn from(value: &str) -> Self {
        Self {
            inner: value.to_string(),
        }
    }
}

impl fmt::Debug for ZeroizingString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("<redacted>")
    }
}

impl Drop for ZeroizingString {
    fn drop(&mut self) {
        zeroize_bytes(unsafe { self.inner.as_bytes_mut() });
        self.inner.clear();
    }
}

pub(crate) fn zeroize_bytes(bytes: &mut [u8]) {
    for byte in bytes.iter_mut() {
        unsafe {
            std::ptr::write_volatile(byte, 0u8);
        }
    }
    compiler_fence(Ordering::SeqCst);
}

#[must_use]
pub fn constant_time_str_eq(a: &str, b: &str) -> bool {
    let ab = a.as_bytes();
    let bb = b.as_bytes();
    if ab.len() != bb.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in ab.iter().zip(bb.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

#[derive(Debug, Clone)]
pub struct OsSecretStore {
    root_dir: PathBuf,
}

impl OsSecretStore {
    #[must_use]
    pub fn new(root_dir: impl Into<PathBuf>) -> Self {
        Self {
            root_dir: root_dir.into(),
        }
    }

    pub fn default_location() -> Result<Self, CloudError> {
        let base = default_secret_store_dir()?;
        Ok(Self::new(base))
    }

    #[must_use]
    pub fn root_dir(&self) -> &Path {
        &self.root_dir
    }

    fn token_path(&self, account_id: &str) -> Result<PathBuf, CloudError> {
        if account_id.trim().is_empty() {
            return Err(CloudError::Config(
                "account_id must not be empty".to_string(),
            ));
        }
        let digest = sha256_hex(account_id.as_bytes());
        Ok(self.root_dir.join(format!("tok_{digest}.bin")))
    }

    pub fn save_token_zeroizing(
        &self,
        account_id: &str,
        token: &ZeroizingString,
    ) -> Result<(), CloudError> {
        self.save_token(account_id, token.as_str())
    }

    pub fn load_token_zeroizing(
        &self,
        account_id: &str,
    ) -> Result<Option<ZeroizingString>, CloudError> {
        Ok(self.load_token(account_id)?.map(ZeroizingString::new))
    }
}

impl SecretStore for OsSecretStore {
    fn save_token(&self, account_id: &str, token: &str) -> Result<(), CloudError> {
        fs::create_dir_all(&self.root_dir).map_err(|e| {
            CloudError::SecretStore(format!("failed to create secret store directory: {e}"))
        })?;
        let target = self.token_path(account_id)?;
        let protected = protect_bytes(token.as_bytes())?;
        atomic_write_secret_file(&self.root_dir, &target, &protected)
    }

    fn load_token(&self, account_id: &str) -> Result<Option<String>, CloudError> {
        let target = self.token_path(account_id)?;
        let encrypted = match fs::read(&target) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => {
                return Err(CloudError::SecretStore(format!(
                    "failed to read secret file: {e}"
                )));
            }
        };
        let mut plain = unprotect_bytes(&encrypted)?;
        let text = String::from_utf8(plain.clone()).map_err(|e| {
            zeroize_bytes(&mut plain);
            CloudError::SecretStore(format!("corrupt UTF-8 in secret store: {e}"))
        })?;
        zeroize_bytes(&mut plain);
        Ok(Some(text))
    }

    fn delete_token(&self, account_id: &str) -> Result<(), CloudError> {
        let target = self.token_path(account_id)?;
        match fs::remove_file(&target) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(CloudError::SecretStore(format!(
                "failed to remove secret file: {e}"
            ))),
        }
    }
}

fn default_secret_store_dir() -> Result<PathBuf, CloudError> {
    #[cfg(windows)]
    {
        if let Ok(local) = std::env::var("LOCALAPPDATA") {
            if !local.is_empty() {
                return Ok(PathBuf::from(local)
                    .join("TroyDiskAuditor")
                    .join("secrets"));
            }
        }
    }
    #[cfg(not(windows))]
    {
        if let Ok(xdg) = std::env::var("XDG_DATA_HOME") {
            if !xdg.is_empty() {
                return Ok(PathBuf::from(xdg)
                    .join("troy-disk-auditor")
                    .join("secrets"));
            }
        }
        if let Ok(home) = std::env::var("HOME") {
            if !home.is_empty() {
                return Ok(PathBuf::from(home)
                    .join(".local")
                    .join("share")
                    .join("troy-disk-auditor")
                    .join("secrets"));
            }
        }
    }
    Ok(std::env::temp_dir()
        .join("troy-disk-auditor")
        .join("secrets"))
}

fn atomic_write_secret_file(dir: &Path, target: &Path, payload: &[u8]) -> Result<(), CloudError> {
    let seq = TEMP_FILE_SEQ.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let tmp_path = dir.join(format!(".secret.{pid}.{seq}.tmp"));

    let write_result = (|| -> std::io::Result<()> {
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut file: File = opts.open(&tmp_path)?;
        file.write_all(payload)?;
        file.sync_all()?;
        Ok(())
    })();

    if let Err(e) = write_result {
        let _ = fs::remove_file(&tmp_path);
        return Err(CloudError::SecretStore(format!(
            "failed to write staging secret file: {e}"
        )));
    }

    if let Err(e) = replace_file_atomically(&tmp_path, target) {
        let _ = fs::remove_file(&tmp_path);
        return Err(CloudError::SecretStore(format!(
            "failed to commit secret file: {e}"
        )));
    }

    Ok(())
}

fn replace_file_atomically(tmp_path: &Path, target: &Path) -> std::io::Result<()> {
    match fs::rename(tmp_path, target) {
        Ok(()) => Ok(()),
        Err(first_err) => {
            if target.exists() {
                let backup = target.with_extension("prev_bak");
                let _ = fs::remove_file(&backup);
                fs::rename(target, &backup)?;
                match fs::rename(tmp_path, target) {
                    Ok(()) => {
                        let _ = fs::remove_file(&backup);
                        Ok(())
                    }
                    Err(second_err) => {
                        let _ = fs::rename(&backup, target);
                        Err(second_err)
                    }
                }
            } else {
                Err(first_err)
            }
        }
    }
}

#[cfg(windows)]
struct LocalFreeGuard {
    ptr: *mut std::ffi::c_void,
    len: usize,
}

#[cfg(windows)]
impl Drop for LocalFreeGuard {
    fn drop(&mut self) {
        if !self.ptr.is_null() {
            if self.len > 0 {
                unsafe {
                    let slice = std::slice::from_raw_parts_mut(self.ptr.cast::<u8>(), self.len);
                    zeroize_bytes(slice);
                }
            }
            unsafe {
                windows_sys::Win32::Foundation::LocalFree(self.ptr);
            }
        }
    }
}

#[cfg(windows)]
fn protect_bytes(plaintext: &[u8]) -> Result<Vec<u8>, CloudError> {
    use windows_sys::Win32::Security::Cryptography::{
        CryptProtectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    let cb_data = u32::try_from(plaintext.len())
        .map_err(|_| CloudError::SecretStore("secret payload exceeds u32 length".to_string()))?;

    let mut input_copy = plaintext.to_vec();
    let mut empty_sentinel: u8 = 0;
    let in_blob = CRYPT_INTEGER_BLOB {
        cbData: cb_data,
        pbData: if input_copy.is_empty() {
            std::ptr::addr_of_mut!(empty_sentinel)
        } else {
            input_copy.as_mut_ptr()
        },
    };
    let mut out_blob = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: std::ptr::null_mut(),
    };

    let ok = unsafe {
        CryptProtectData(
            &in_blob,
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null_mut(),
            std::ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out_blob,
        )
    };
    zeroize_bytes(&mut input_copy);

    if ok == 0 {
        return Err(CloudError::SecretStore(
            "Windows DPAPI CryptProtectData failed".to_string(),
        ));
    }

    let out_len = out_blob.cbData as usize;
    let _guard = LocalFreeGuard {
        ptr: out_blob.pbData.cast::<std::ffi::c_void>(),
        len: 0,
    };

    if out_len == 0 || out_blob.pbData.is_null() {
        return Ok(Vec::new());
    }

    let protected = unsafe { std::slice::from_raw_parts(out_blob.pbData, out_len) }.to_vec();
    Ok(protected)
}

#[cfg(windows)]
fn unprotect_bytes(ciphertext: &[u8]) -> Result<Vec<u8>, CloudError> {
    use windows_sys::Win32::Security::Cryptography::{
        CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    let cb_data = u32::try_from(ciphertext.len())
        .map_err(|_| CloudError::SecretStore("ciphertext exceeds u32 length".to_string()))?;

    let mut input_copy = ciphertext.to_vec();
    let in_blob = CRYPT_INTEGER_BLOB {
        cbData: cb_data,
        pbData: if input_copy.is_empty() {
            std::ptr::null_mut()
        } else {
            input_copy.as_mut_ptr()
        },
    };
    let mut out_blob = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: std::ptr::null_mut(),
    };

    let ok = unsafe {
        CryptUnprotectData(
            &in_blob,
            std::ptr::null_mut(),
            std::ptr::null(),
            std::ptr::null_mut(),
            std::ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out_blob,
        )
    };

    if ok == 0 {
        return Err(CloudError::SecretStore(
            "Windows DPAPI CryptUnprotectData failed".to_string(),
        ));
    }

    let out_len = out_blob.cbData as usize;
    let _guard = LocalFreeGuard {
        ptr: out_blob.pbData.cast::<std::ffi::c_void>(),
        len: out_len,
    };

    if out_len == 0 || out_blob.pbData.is_null() {
        return Ok(Vec::new());
    }

    let plaintext = unsafe { std::slice::from_raw_parts(out_blob.pbData, out_len) }.to_vec();
    Ok(plaintext)
}

#[cfg(not(windows))]
fn protect_bytes(plaintext: &[u8]) -> Result<Vec<u8>, CloudError> {
    Ok(plaintext.to_vec())
}

#[cfg(not(windows))]
fn unprotect_bytes(ciphertext: &[u8]) -> Result<Vec<u8>, CloudError> {
    Ok(ciphertext.to_vec())
}


