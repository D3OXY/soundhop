use keyring_core::{Entry, Error};
use std::{fs, io::ErrorKind, path::Path};

const ACCESS: &str =
    "Could not access Windows Credential Manager. Check your Windows account and retry.";
const INVALID: &str = "The Soundhop pairing key is invalid. Restore the original 32-byte key.";
const CONFLICT: &str = "soundhop.key differs from the pairing in Credential Manager. Both were preserved. Move the file aside to use the saved pairing.";
type Key = [u8; 32];

#[cfg(windows)]
pub fn load() -> Result<Key, &'static str> {
    let exe =
        std::env::current_exe().map_err(|_| "Cannot locate the Soundhop application folder.")?;
    let store: std::sync::Arc<keyring_core::CredentialStore> =
        windows_native_keyring_store::Store::new().map_err(|_| ACCESS)?;
    let entry = Entry::new_in_store_with_modifiers(
        &store,
        "dev.d3oxy.Soundhop",
        "pairing-v1",
        &std::collections::HashMap::from([
            ("persistence", "Local"),
            ("target", "Soundhop/Pairing/v1"),
        ]),
    )
    .map_err(|_| ACCESS)?;
    load_from(&entry, &exe.with_file_name("soundhop.key"))
}

fn saved(entry: &Entry) -> Result<Option<Key>, &'static str> {
    match entry.get_secret() {
        Ok(data) => data.try_into().map(Some).map_err(|_| INVALID),
        Err(Error::NoEntry) => Ok(None),
        Err(_) => Err(ACCESS),
    }
}

fn load_from(entry: &Entry, legacy: &Path) -> Result<Key, &'static str> {
    let current = saved(entry)?;
    match fs::symlink_metadata(legacy) {
        Err(e) if e.kind()==ErrorKind::NotFound=>return current.ok_or(
            "No pairing found. Place this update beside your original soundhop.key and run it again."
        ),
        Ok(meta) if meta.is_file() && meta.len()==32=>{},
        _=>return Err(INVALID),
    }
    let source: Key = fs::read(legacy)
        .map_err(|_| "Cannot read soundhop.key.")?
        .try_into()
        .map_err(|_| INVALID)?;
    match current {
        Some(existing) if existing != source => return Err(CONFLICT),
        Some(_) => {}
        None => {
            entry.set_secret(&source).map_err(|_| ACCESS)?;
            if saved(entry)? != Some(source) {
                return Err(
                    "Credential Manager verification failed. The original key was preserved.",
                );
            }
        }
    }
    // Retry cleanup after an interrupted migration, but never delete a different key.
    if fs::read(legacy).as_deref().ok() != Some(source.as_slice()) {
        return Err(CONFLICT);
    }
    fs::remove_file(legacy).map_err(|_|"Pairing saved and verified. Remove soundhop.key from the application folder and restart Soundhop.")?;
    Ok(source)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migration_preserves_conflicts_and_recovers_after_an_interrupted_cleanup() {
        let store: std::sync::Arc<keyring_core::CredentialStore> =
            keyring_core::mock::Store::new().unwrap();
        let entry = Entry::new_in_store(&store, "test", "pair").unwrap();
        let folder =
            std::env::temp_dir().join(format!("soundhop-test-{}", getrandom::u64().unwrap()));
        fs::create_dir(&folder).unwrap();
        let path = folder.join("soundhop.key");
        assert!(load_from(&entry, &path).is_err());
        fs::write(&path, [1u8; 31]).unwrap();
        assert_eq!(load_from(&entry, &path), Err(INVALID));
        assert!(saved(&entry).unwrap().is_none());
        fs::write(&path, [8u8; 32]).unwrap();
        let mock = entry
            .as_any()
            .downcast_ref::<keyring_core::mock::Cred>()
            .unwrap();
        mock.set_error(Error::Invalid("test".into(), "denied".into()));
        assert_eq!(load_from(&entry, &path), Err(ACCESS));
        assert!(path.exists());
        assert_eq!(load_from(&entry, &path), Ok([8; 32]));
        assert!(!path.exists());
        assert_eq!(load_from(&entry, &path), Ok([8; 32]));
        fs::write(&path, [3u8; 32]).unwrap();
        assert_eq!(load_from(&entry, &path), Err(CONFLICT));
        assert_eq!(fs::read(&path).unwrap(), [3; 32]);
        fs::write(&path, [8u8; 32]).unwrap();
        assert_eq!(load_from(&entry, &path), Ok([8; 32]));
        assert!(!path.exists());
        fs::remove_dir(folder).unwrap();
    }
}
