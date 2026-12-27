// SPDX-License-Identifier: MIT
//! Keep optional and bundled ESP32 installations on distinct signed update targets.

use std::fs;
use std::io::{self, Read};
use std::path::Path;

use serde::{Deserialize, de::DeserializeOwned};

use crate::{UpdateError, paths::resolve_contained_path};

const SUFFIX: &str = "-base";
const METADATA_LIMIT: u64 = 2 * 1024 * 1024;
const PACK_MARKER: &str =
    "node_modules/@scope/studio-extension/resources/arduino/offline/required.json";

#[derive(Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
enum InstallKind {
    #[default]
    Full,
    Base,
    Stm32,
    Esp32Validation,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct BuildInfo {
    #[serde(default)]
    profile: InstallKind,
    esp32_package: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct OfflineResources {
    optional_pack: Option<OptionalPack>,
}

#[derive(Deserialize)]
struct OptionalPack {
    sha256: String,
}

fn read_metadata<T: DeserializeOwned + Default>(root: &Path, rel: &str) -> Result<T, UpdateError> {
    let path = resolve_contained_path(root, rel)?;
    let metadata = match fs::symlink_metadata(&path) {
        Ok(meta) => meta,
        // Legacy payloads and small development builds may lack either marker.
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(T::default()),
        Err(err) => return Err(UpdateError::from_io("reading update profile", &path, err)),
    };
    if !metadata.is_file() || metadata.len() > METADATA_LIMIT {
        return Err(UpdateError::InvalidArgument {
            message: format!("invalid update profile marker {rel}"),
        });
    }
    let file = fs::File::open(&path)
        .map_err(|err| UpdateError::from_io("opening update profile", &path, err))?;
    let mut bytes = Vec::new();
    file.take(METADATA_LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|err| UpdateError::from_io("reading update profile", &path, err))?;
    if bytes.len() as u64 > METADATA_LIMIT {
        return Err(UpdateError::SizeLimitExceeded {
            context: rel.to_owned(),
            size: bytes.len() as u64,
            max: METADATA_LIMIT,
        });
    }
    serde_json::from_slice(&bytes).map_err(|source| UpdateError::Json {
        context: rel.to_owned(),
        source,
    })
}

/// Callers continue to supply the host tuple. Only the signed feed identity varies.
pub(crate) fn update_platform(root: &Path, host: &str) -> Result<String, UpdateError> {
    let info: BuildInfo = read_metadata(root, "build-info.json")?;
    let resources: OfflineResources = read_metadata(root, PACK_MARKER)?;
    let package = resources.optional_pack.map(|p| p.sha256);
    if info.esp32_package != package || (package.is_some() && info.profile != InstallKind::Base) {
        return Err(UpdateError::InvalidArgument {
            message: "inconsistent ESP32 package and application profile".to_owned(),
        });
    }
    let plain = host.strip_suffix(SUFFIX).unwrap_or(host);
    if plain.is_empty() || plain.ends_with(SUFFIX) {
        return Err(UpdateError::InvalidArgument {
            message: "invalid update platform".to_owned(),
        });
    }
    match info.profile {
        InstallKind::Base => Ok(format!("{plain}{SUFFIX}")),
        _ if plain != host => Err(UpdateError::PlatformMismatch {
            expected: plain.to_owned(),
            actual: host.to_owned(),
        }),
        _ => Ok(plain.to_owned()),
    }
}

/// Recheck the installed profile even if a previous process staged the transaction.
pub(crate) fn verify_platform(root: &Path, target: &str) -> Result<(), UpdateError> {
    let expected = update_platform(root, target)?;
    if expected != target {
        return Err(UpdateError::PlatformMismatch {
            expected,
            actual: target.to_owned(),
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scoped_target_is_stable_and_cannot_be_forced_on_a_legacy_app() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let info = root.join("build-info.json");
        let marker = root.join(PACK_MARKER);
        let host = "darwin-arm64";
        let scoped = "darwin-arm64-base";
        assert_eq!(update_platform(root, host).unwrap(), host);
        assert!(update_platform(root, scoped).is_err());
        fs::create_dir_all(marker.parent().unwrap()).unwrap();
        fs::write(&marker, br#"{"optionalPack":{"sha256":"one"}}"#).unwrap();
        assert!(
            update_platform(root, host).is_err(),
            "missing base identity"
        );
        fs::write(&info, br#"{"profile":"full","esp32Package":"one"}"#).unwrap();
        assert!(update_platform(root, host).is_err(), "conflicting markers");
        fs::write(&info, br#"{"profile":"base","esp32Package":"two"}"#).unwrap();
        assert!(update_platform(root, host).is_err(), "mismatched package");
        fs::write(&info, br#"{"profile":"base","esp32Package":"one"}"#).unwrap();
        assert_eq!(update_platform(root, host).unwrap(), scoped);
        assert_eq!(update_platform(root, scoped).unwrap(), scoped);
        assert!(update_platform(root, "darwin-arm64-base-base").is_err());
        assert!(verify_platform(root, host).is_err());
        fs::remove_file(&marker).unwrap();
        assert!(
            update_platform(root, host).is_err(),
            "missing package marker"
        );
        fs::write(&info, br#"{"profile":"stm32"}"#).unwrap();
        assert_eq!(update_platform(root, host).unwrap(), host);
    }

    #[test]
    fn invalid_profile_metadata_does_not_enable_a_full_update() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let info = root.join("build-info.json");
        for invalid in ["{", r#"{"profile":"unknown"}"#, r#"{"profile":null}"#] {
            fs::write(&info, invalid).unwrap();
            assert!(update_platform(root, "win32-x64").is_err());
        }
        fs::File::create(&info)
            .unwrap()
            .set_len(METADATA_LIMIT + 1)
            .unwrap();
        assert!(update_platform(root, "win32-x64").is_err());
        #[cfg(unix)]
        {
            fs::remove_file(&info).unwrap();
            fs::write(root.join("other.json"), b"{}").unwrap();
            std::os::unix::fs::symlink("other.json", &info).unwrap();
            assert!(update_platform(root, "win32-x64").is_err());
        }
    }
}
