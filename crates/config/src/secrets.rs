//! キーの保存。設定ファイル・ログ・診断には出さない。
//!
//! - Windows：DPAPI（その利用者だけが開ける暗号化）で包んでファイルに置く
//! - macOS：キーチェーン
//! - それ以外：保存する場所がない。[`MemorySecrets`]（アプリを閉じると消える）だけ

use std::collections::HashMap;
use std::sync::Mutex;

use splitfeed_core::Secret;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum SecretError {
    #[error("the secret name is not valid")]
    Name,
    /// OS の保存の仕組みが使えない、または失敗した。中身は含めない。
    #[error("the secret store failed: {0}")]
    Backend(String),
}

/// キーの置き場。
pub trait SecretStore: Send + Sync {
    fn get(&self, name: &str) -> Result<Option<Secret>, SecretError>;
    fn set(&self, name: &str, value: &Secret) -> Result<(), SecretError>;
    /// なくても成功にする。
    fn delete(&self, name: &str) -> Result<(), SecretError>;
    /// アプリを閉じても残るかどうか。
    fn persistent(&self) -> bool;
}

/// 置き場で使える名前か。英小文字・数字・`.`・`-` だけ（ファイル名にもなるため）。
pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && !name.starts_with('.')
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'.' || b == b'-')
}

/// 入力キーの置き場での名前。
pub fn input_key_name(input: splitfeed_core::InputId) -> String {
    format!("input.{}", input.as_str())
}

/// 配信先のキーの置き場での名前。
pub fn destination_key_name(id: &str) -> String {
    format!("destination.{id}")
}

/// 新しい入力キーを作る。OS の乱数から 192 ビット、英数字だけ。
pub fn generate_key() -> Secret {
    const ALPHABET: &[u8; 32] = b"abcdefghijkmnpqrstuvwxyz23456789";
    debug_assert_eq!(ALPHABET.len(), 32);
    let mut raw = [0u8; 39];
    rand::fill(&mut raw[..]);
    // 1文字あたり5ビット。39文字で195ビット。
    let text: String = raw
        .iter()
        .map(|byte| char::from(ALPHABET[usize::from(byte & 31)]))
        .collect();
    Secret::new(text)
}

/// メモリの中だけの置き場。テストと、保存の仕組みがないOSで使う。
#[derive(Default)]
pub struct MemorySecrets {
    values: Mutex<HashMap<String, Secret>>,
}

impl SecretStore for MemorySecrets {
    fn get(&self, name: &str) -> Result<Option<Secret>, SecretError> {
        if !valid_name(name) {
            return Err(SecretError::Name);
        }
        Ok(self.values.lock().expect("secrets lock").get(name).cloned())
    }

    fn set(&self, name: &str, value: &Secret) -> Result<(), SecretError> {
        if !valid_name(name) {
            return Err(SecretError::Name);
        }
        self.values
            .lock()
            .expect("secrets lock")
            .insert(name.to_owned(), value.clone());
        Ok(())
    }

    fn delete(&self, name: &str) -> Result<(), SecretError> {
        if !valid_name(name) {
            return Err(SecretError::Name);
        }
        self.values.lock().expect("secrets lock").remove(name);
        Ok(())
    }

    fn persistent(&self) -> bool {
        false
    }
}

/// このOSの置き場を開く。保存の仕組みがないOSでは `None`。
#[cfg(windows)]
pub fn platform_store(dir: &std::path::Path) -> Result<Option<Box<dyn SecretStore>>, SecretError> {
    Ok(Some(Box::new(dpapi::DpapiStore::open(dir)?)))
}

#[cfg(target_os = "macos")]
pub fn platform_store(_dir: &std::path::Path) -> Result<Option<Box<dyn SecretStore>>, SecretError> {
    Ok(Some(Box::new(keychain::KeychainStore::new("SplitFeed"))))
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn platform_store(_dir: &std::path::Path) -> Result<Option<Box<dyn SecretStore>>, SecretError> {
    Ok(None)
}

#[cfg(windows)]
pub mod dpapi {
    //! DPAPI で包んだキーを、1つずつファイルに置く。

    use std::fs;
    use std::io::{self, Write};
    use std::path::{Path, PathBuf};

    use splitfeed_core::Secret;
    use windows::Win32::Foundation::{HLOCAL, LocalFree};
    use windows::Win32::Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
    };
    use windows::core::PCWSTR;

    use super::{SecretError, SecretStore, valid_name};

    /// 包むときに混ぜる固定の値。ほかのアプリが同じ利用者として包んだものと取り違えないため。
    const ENTROPY: &[u8] = b"SplitFeed secret v1";

    pub struct DpapiStore {
        dir: PathBuf,
    }

    impl DpapiStore {
        pub fn open(dir: &Path) -> Result<Self, SecretError> {
            let dir = dir.join("secrets");
            fs::create_dir_all(&dir).map_err(backend)?;
            Ok(Self { dir })
        }

        fn path(&self, name: &str) -> Result<PathBuf, SecretError> {
            if !valid_name(name) {
                return Err(SecretError::Name);
            }
            Ok(self.dir.join(format!("{name}.bin")))
        }
    }

    fn backend(error: impl std::fmt::Display) -> SecretError {
        SecretError::Backend(error.to_string())
    }

    fn blob(bytes: &[u8]) -> Result<CRYPT_INTEGER_BLOB, SecretError> {
        Ok(CRYPT_INTEGER_BLOB {
            cbData: u32::try_from(bytes.len()).map_err(backend)?,
            pbData: bytes.as_ptr().cast_mut(),
        })
    }

    #[derive(Clone, Copy)]
    enum Direction {
        Protect,
        Unprotect,
    }

    /// DPAPI を呼ぶ。この部品で unsafe を使うのはここだけ。
    #[allow(unsafe_code)]
    fn transform(direction: Direction, input: &[u8]) -> Result<Vec<u8>, SecretError> {
        let input_blob = blob(input)?;
        let entropy = blob(ENTROPY)?;
        let mut output = CRYPT_INTEGER_BLOB::default();
        // SAFETY: `input_blob` と `entropy` は、この関数の間ずっと生きている配列を指している。
        // DPAPI はそれらを読むだけで書き換えない。`output` は DPAPI が確保した領域を受け取り、
        // 下で中身を写したあと `LocalFree` で必ず返す。
        unsafe {
            match direction {
                Direction::Protect => CryptProtectData(
                    &input_blob,
                    PCWSTR::null(),
                    Some(&entropy),
                    None,
                    None,
                    CRYPTPROTECT_UI_FORBIDDEN,
                    &mut output,
                ),
                Direction::Unprotect => CryptUnprotectData(
                    &input_blob,
                    None,
                    Some(&entropy),
                    None,
                    None,
                    CRYPTPROTECT_UI_FORBIDDEN,
                    &mut output,
                ),
            }
            .map_err(backend)?;
            let bytes = if output.pbData.is_null() {
                Vec::new()
            } else {
                std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec()
            };
            LocalFree(Some(HLOCAL(output.pbData.cast())));
            Ok(bytes)
        }
    }

    impl SecretStore for DpapiStore {
        fn get(&self, name: &str) -> Result<Option<Secret>, SecretError> {
            let path = self.path(name)?;
            let wrapped = match fs::read(&path) {
                Ok(bytes) => bytes,
                Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
                Err(error) => return Err(backend(error)),
            };
            let plain = transform(Direction::Unprotect, &wrapped)?;
            let text = String::from_utf8(plain).map_err(|_| backend("not valid text"))?;
            Ok(Some(Secret::new(text)))
        }

        fn set(&self, name: &str, value: &Secret) -> Result<(), SecretError> {
            let path = self.path(name)?;
            let wrapped = transform(Direction::Protect, value.expose().as_bytes())?;
            let temp = path.with_extension("bin.tmp");
            let mut file = fs::File::create(&temp).map_err(backend)?;
            file.write_all(&wrapped).map_err(backend)?;
            file.sync_all().map_err(backend)?;
            drop(file);
            fs::rename(&temp, &path).map_err(backend)
        }

        fn delete(&self, name: &str) -> Result<(), SecretError> {
            match fs::remove_file(self.path(name)?) {
                Ok(()) => Ok(()),
                Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
                Err(error) => Err(backend(error)),
            }
        }

        fn persistent(&self) -> bool {
            true
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn round_trips_and_is_not_stored_in_plain_text() {
            let dir = tempfile::tempdir().unwrap();
            let store = DpapiStore::open(dir.path()).unwrap();
            let secret = Secret::new("destination-key-あ-12345");
            assert!(store.get("destination.d1").unwrap().is_none());
            store.set("destination.d1", &secret).unwrap();
            assert_eq!(store.get("destination.d1").unwrap(), Some(secret.clone()));

            let on_disk = fs::read(dir.path().join("secrets").join("destination.d1.bin")).unwrap();
            let needle = secret.expose().as_bytes();
            assert!(!on_disk.windows(needle.len()).any(|window| window == needle));

            store
                .set("destination.d1", &Secret::new("replaced"))
                .unwrap();
            assert_eq!(
                store.get("destination.d1").unwrap(),
                Some(Secret::new("replaced"))
            );
            store.delete("destination.d1").unwrap();
            store.delete("destination.d1").unwrap();
            assert!(store.get("destination.d1").unwrap().is_none());
            assert!(matches!(store.get("../escape"), Err(SecretError::Name)));
        }

        #[test]
        fn a_tampered_file_is_an_error_not_a_key() {
            let dir = tempfile::tempdir().unwrap();
            let store = DpapiStore::open(dir.path()).unwrap();
            store.set("input.landscape", &Secret::new("abc")).unwrap();
            fs::write(
                dir.path().join("secrets").join("input.landscape.bin"),
                b"garbage",
            )
            .unwrap();
            assert!(matches!(
                store.get("input.landscape"),
                Err(SecretError::Backend(_))
            ));
        }
    }
}

#[cfg(target_os = "macos")]
pub mod keychain {
    //! macOS のキーチェーンに置く。

    use security_framework::passwords::{
        delete_generic_password, get_generic_password, set_generic_password,
    };
    use splitfeed_core::Secret;

    use super::{SecretError, SecretStore, valid_name};

    /// 「その項目はない」を表す番号（errSecItemNotFound）。
    const NOT_FOUND: i32 = -25300;

    pub struct KeychainStore {
        service: String,
    }

    impl KeychainStore {
        pub fn new(service: &str) -> Self {
            Self {
                service: service.to_owned(),
            }
        }
    }

    fn backend(error: security_framework::base::Error) -> SecretError {
        // エラーの説明に中身は入らない（番号と、OS が持っている決まり文句だけ）。
        SecretError::Backend(error.to_string())
    }

    impl SecretStore for KeychainStore {
        fn get(&self, name: &str) -> Result<Option<Secret>, SecretError> {
            if !valid_name(name) {
                return Err(SecretError::Name);
            }
            match get_generic_password(&self.service, name) {
                Ok(bytes) => String::from_utf8(bytes)
                    .map(|text| Some(Secret::new(text)))
                    .map_err(|_| SecretError::Backend("not valid text".to_owned())),
                Err(error) if error.code() == NOT_FOUND => Ok(None),
                Err(error) => Err(backend(error)),
            }
        }

        fn set(&self, name: &str, value: &Secret) -> Result<(), SecretError> {
            if !valid_name(name) {
                return Err(SecretError::Name);
            }
            set_generic_password(&self.service, name, value.expose().as_bytes()).map_err(backend)
        }

        fn delete(&self, name: &str) -> Result<(), SecretError> {
            if !valid_name(name) {
                return Err(SecretError::Name);
            }
            match delete_generic_password(&self.service, name) {
                Ok(()) => Ok(()),
                Err(error) if error.code() == NOT_FOUND => Ok(()),
                Err(error) => Err(backend(error)),
            }
        }

        fn persistent(&self) -> bool {
            true
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn round_trips() {
            // ほかのテストや本物の設定とぶつからない名前にする。
            let store = KeychainStore::new(&format!("SplitFeed test {}", std::process::id()));
            let secret = Secret::new("destination-key-あ-12345");
            assert!(store.get("destination.d1").unwrap().is_none());
            store.set("destination.d1", &secret).unwrap();
            assert_eq!(store.get("destination.d1").unwrap(), Some(secret));
            store
                .set("destination.d1", &Secret::new("replaced"))
                .unwrap();
            assert_eq!(
                store.get("destination.d1").unwrap(),
                Some(Secret::new("replaced"))
            );
            store.delete("destination.d1").unwrap();
            store.delete("destination.d1").unwrap();
            assert!(store.get("destination.d1").unwrap().is_none());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_cannot_escape_the_folder() {
        for bad in [
            "",
            "../x",
            "a/b",
            "a\\b",
            ".hidden",
            "UPPER",
            "a b",
            &"x".repeat(65),
        ] {
            assert!(!valid_name(bad), "{bad}");
        }
        assert!(valid_name("input.landscape"));
        assert!(valid_name(&destination_key_name("d-1")));
        assert_eq!(
            input_key_name(splitfeed_core::InputId::Portrait),
            "input.portrait"
        );
    }

    #[test]
    fn generated_keys_are_long_and_different() {
        let a = generate_key();
        let b = generate_key();
        assert_eq!(a.expose().len(), 39);
        assert!(a.expose().bytes().all(|b| b.is_ascii_alphanumeric()));
        assert_ne!(a, b);
    }

    #[test]
    fn memory_store_round_trips() {
        let store = MemorySecrets::default();
        assert!(!store.persistent());
        assert!(store.get("input.landscape").unwrap().is_none());
        store.set("input.landscape", &Secret::new("abc")).unwrap();
        assert_eq!(
            store.get("input.landscape").unwrap(),
            Some(Secret::new("abc"))
        );
        store.delete("input.landscape").unwrap();
        assert!(store.get("input.landscape").unwrap().is_none());
        assert!(matches!(store.get("../x"), Err(SecretError::Name)));
    }
}
