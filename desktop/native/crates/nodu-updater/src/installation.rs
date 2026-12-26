// SPDX-License-Identifier: MIT
//! Keep mutable update transactions off the sealed resources of a macOS app.

use std::ffi::OsStr;
use std::fs;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

use crate::{UPDATE_STATE_DIR_NAME, UpdateError};

/// Use a real installed layout only. Standalone payloads and other hosts keep
/// their original in-tree state. Callers provide the canonical application root.
pub(crate) fn bundle(app: &Path) -> Option<&Path> {
    if !cfg!(target_os = "macos") || !app.ends_with("Contents/Resources/app") {
        return None;
    }
    let root = app.ancestors().nth(3)?;
    (root
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case(OsStr::new("app")))
        && root.join("Contents/Info.plist").is_file())
    .then_some(root)
}

/// Neither staging nor transaction cleanup may touch another sealed app.
pub(crate) fn inside_bundle(path: &Path) -> bool {
    cfg!(target_os = "macos")
        && path.ancestors().any(|dir| {
            dir.extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case(OsStr::new("app")))
                && dir.join("Contents/Info.plist").is_file()
        })
}

/// A sibling on the same volume lets rollback continue to use atomic renames.
pub(crate) fn state_dir(app: &Path) -> PathBuf {
    if let Some(root) = bundle(app)
        && let (Some(parent), Some(name)) = (root.parent(), root.file_name())
    {
        let mut id = name.to_owned();
        id.push(".state");
        return parent.join(UPDATE_STATE_DIR_NAME).join(id);
    }
    app.join(UPDATE_STATE_DIR_NAME)
}

fn redirected(path: &Path) -> UpdateError {
    UpdateError::PathEscape {
        path: path.display().to_string(),
        reason: "update state must be a real directory outside the signed bundle".to_owned(),
    }
}

pub(crate) fn ensure_directory(dir: &Path) -> Result<(), UpdateError> {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    if let Err(err) = builder.create(dir)
        && err.kind() != ErrorKind::AlreadyExists
    {
        return Err(UpdateError::from_io("creating update directory", dir, err));
    }
    let meta = fs::symlink_metadata(dir)
        .map_err(|err| UpdateError::from_io("checking update directory", dir, err))?;
    if !meta.is_dir() || meta.file_type().is_symlink() {
        return Err(redirected(dir));
    }
    Ok(())
}

pub(crate) fn writable_state(app: &Path) -> Result<PathBuf, UpdateError> {
    let state = state_dir(app);
    if bundle(app).is_some() {
        let parent = state.parent().ok_or_else(|| redirected(&state))?;
        ensure_directory(parent)?;
    }
    ensure_directory(&state)?;
    let staging = state.join("staging");
    if fs::symlink_metadata(&staging).is_ok() {
        ensure_directory(&staging)?;
    }
    let _probe = tempfile::Builder::new()
        .prefix(".write-probe-")
        .tempfile_in(&state)
        .map_err(|err| UpdateError::from_io("probing update permissions", &state, err))?;
    Ok(state)
}

pub(crate) fn staging_root(app: &Path, custom: Option<&Path>) -> Result<PathBuf, UpdateError> {
    let state = writable_state(app)?;
    let Some(custom) = custom else {
        let staging = state.join("staging");
        ensure_directory(&staging)?;
        return Ok(staging);
    };
    if bundle(app).is_some() {
        // Resolve the nearest existing ancestor before creating anything,
        // including when the custom path traverses an alias for the bundle.
        if custom.components().any(|part| part == Component::ParentDir) {
            return Err(redirected(custom));
        }
        let absolute = std::path::absolute(custom).map_err(|_| redirected(custom))?;
        let parent = absolute
            .ancestors()
            .find(|p| p.exists())
            .ok_or_else(|| redirected(custom))?;
        let suffix = absolute
            .strip_prefix(parent)
            .map_err(|_| redirected(custom))?;
        let resolved = fs::canonicalize(parent)
            .map_err(|_| redirected(parent))?
            .join(suffix);
        if inside_bundle(&resolved) || (resolved.components().any(|part| {
            matches!(part, Component::Normal(name) if name.eq_ignore_ascii_case(OsStr::new(UPDATE_STATE_DIR_NAME)))
        }) && !resolved.starts_with(state.join("staging"))) {
            return Err(redirected(custom));
        }
    }
    fs::create_dir_all(custom)
        .map_err(|err| UpdateError::from_io("creating staging root", custom, err))?;
    ensure_directory(custom)?;
    Ok(custom.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standalone_state_stays_inside_application() {
        let tmp = tempfile::tempdir().expect("sandbox");
        let app = tmp.path().canonicalize().expect("root");
        let staging = staging_root(&app, None).expect("stage");
        assert_eq!(staging, app.join(".nodu-update/staging"));
        assert!(staging.is_dir());
    }

    #[cfg(target_os = "macos")]
    fn make_app(root: &Path, name: &str) -> PathBuf {
        let bundle = root.join(name);
        let app = bundle.join("Contents/Resources/app");
        fs::create_dir_all(&app).expect("make app");
        fs::write(bundle.join("Contents/Info.plist"), "fixture").expect("plist");
        app
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn mac_staging_is_per_install_and_cannot_enter_bundle() {
        let tmp = tempfile::tempdir().expect("sandbox");
        let root = tmp.path().canonicalize().expect("root");
        let app = make_app(&root, "教育版 Nodu.app");
        let other = make_app(&root, "Other.app");
        let other_state = staging_root(&other, None).expect("second stage");
        let staging = staging_root(&app, None).expect("stage");
        assert_eq!(
            staging,
            root.join(".nodu-update/教育版 Nodu.app.state/staging")
        );
        assert_ne!(staging, other_state);
        assert!(!app.join(".nodu-update").exists());
        let alias = root.join("alias");
        std::os::unix::fs::symlink(&app, &alias).expect("alias");
        for path in [
            app.join("bad"),
            alias.join("bad"),
            other_state,
            other.join("temp"),
            root.join(".nodu-update/Missing.app.state/staging"),
            root.join("教育版 Nodu.app/Contents/rollback"),
        ] {
            assert!(matches!(
                staging_root(&app, Some(&path)),
                Err(UpdateError::PathEscape { .. })
            ));
        }
        assert!(!app.join("bad").exists());
        assert!(!other.join("temp").exists());
        let separate = root.join("separate/stage");
        assert_eq!(
            staging_root(&app, Some(&separate)).expect("custom staging"),
            separate
        );
    }

    #[cfg(unix)]
    #[test]
    fn redirected_state_cannot_write_through_to_another_directory() {
        let tmp = tempfile::tempdir().expect("sandbox");
        let root = tmp.path().canonicalize().expect("root");
        let outside = root.join("outside");
        fs::create_dir(&outside).expect("outside");
        #[cfg(target_os = "macos")]
        let app = make_app(&root, "Nodu.app");
        #[cfg(not(target_os = "macos"))]
        let app = root.clone();
        std::os::unix::fs::symlink(&outside, root.join(".nodu-update")).expect("alias");
        assert!(matches!(
            staging_root(&app, None),
            Err(UpdateError::PathEscape { .. })
        ));
        assert_eq!(fs::read_dir(&outside).expect("scan outside").count(), 0);
    }
}
