//! Safe file and path helpers, plus settings persistence.

use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::error::{DataError, Result};
use crate::settings::AppSettings;

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Joins a relative path to a base directory, rejecting absolute paths and
/// parent-directory components that could escape the base.
pub fn safe_join(base: &Path, relative: &Path) -> Result<PathBuf> {
    if relative.as_os_str().is_empty() {
        return Err(DataError::UnsafePath(
            "relative path must not be empty".to_owned(),
        ));
    }

    if relative.is_absolute() {
        return Err(DataError::UnsafePath(format!(
            "absolute path '{}' is not allowed",
            relative.display()
        )));
    }

    for component in relative.components() {
        match component {
            Component::Normal(_) | Component::CurDir => {}
            _ => {
                return Err(DataError::UnsafePath(format!(
                    "path '{}' escapes the base directory",
                    relative.display()
                )));
            }
        }
    }

    Ok(base.join(relative))
}

/// Checks that a path is non-empty and looks like a file path.
pub fn validate_file_path(path: &Path) -> Result<()> {
    if path.as_os_str().is_empty() {
        return Err(DataError::UnsafePath("path must not be empty".to_owned()));
    }

    let text = path.to_string_lossy();
    if text.contains('\0') {
        return Err(DataError::UnsafePath(
            "path must not contain NUL characters".to_owned(),
        ));
    }

    if text.ends_with('/') || text.ends_with('\\') {
        return Err(DataError::UnsafePath(format!(
            "path '{}' points to a directory, not a file",
            path.display()
        )));
    }

    if path.file_name().is_none() {
        return Err(DataError::UnsafePath(format!(
            "path '{}' does not have a file name",
            path.display()
        )));
    }

    Ok(())
}

/// Reads a UTF-8 text file with path-aware I/O errors.
pub fn read_to_string(path: &Path) -> Result<String> {
    validate_file_path(path)?;
    fs::read_to_string(path).map_err(|source| DataError::Io {
        path: path.to_path_buf(),
        source,
    })
}

/// Writes a file atomically: a temporary file is created in the destination
/// directory, flushed, and renamed over the target.
///
/// Parent directories are created when missing. On failure the temporary file
/// is removed.
pub fn write_atomic(path: &Path, contents: &str) -> Result<()> {
    validate_file_path(path)?;

    let parent = path.parent().filter(|dir| !dir.as_os_str().is_empty());
    if let Some(parent) = parent {
        fs::create_dir_all(parent).map_err(|source| DataError::Io {
            path: parent.to_path_buf(),
            source,
        })?;
    }

    let file_name = path.file_name().expect("validated file path has a name");
    let (temp_path, mut file) =
        create_temp_file(parent, file_name).map_err(|source| DataError::Io {
            path: path.to_path_buf(),
            source,
        })?;

    let write_result = (|| -> io::Result<()> {
        file.write_all(contents.as_bytes())?;
        file.flush()?;
        file.sync_all()?;
        Ok(())
    })();
    drop(file);

    if let Err(source) = write_result {
        let _ = fs::remove_file(&temp_path);
        return Err(DataError::Io {
            path: path.to_path_buf(),
            source,
        });
    }

    if let Err(source) = fs::rename(&temp_path, path) {
        let _ = fs::remove_file(&temp_path);
        return Err(DataError::Io {
            path: path.to_path_buf(),
            source,
        });
    }

    Ok(())
}

/// Loads settings from a TOML file.
pub fn load_settings(path: &Path) -> Result<AppSettings> {
    let contents = read_to_string(path)?;
    let settings = AppSettings::from_toml_str(&contents).map_err(|error| match error {
        DataError::InvalidSettings(message) => {
            DataError::InvalidSettings(format!("{}: {message}", path.display()))
        }
        other => other,
    })?;
    tracing::debug!(path = %path.display(), "settings loaded");
    Ok(settings)
}

/// Loads settings from a TOML file, returning defaults if the file is missing.
///
/// Corrupt files and I/O errors other than "not found" are reported as errors.
pub fn load_or_default_settings(path: &Path) -> Result<AppSettings> {
    match load_settings(path) {
        Ok(settings) => Ok(settings),
        Err(DataError::Io { source, .. }) if source.kind() == io::ErrorKind::NotFound => {
            tracing::debug!(path = %path.display(), "settings file not found, using defaults");
            Ok(AppSettings::default())
        }
        Err(error) => Err(error),
    }
}

/// Validates and atomically saves settings as TOML.
pub fn save_settings(path: &Path, settings: &AppSettings) -> Result<()> {
    let contents = settings.to_toml_string()?;
    write_atomic(path, &contents)?;
    tracing::debug!(path = %path.display(), "settings saved");
    Ok(())
}

fn create_temp_file(parent: Option<&Path>, file_name: &OsStr) -> io::Result<(PathBuf, File)> {
    for _ in 0..16 {
        let candidate = temp_file_path(parent, file_name);
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(file) => return Ok((candidate, file)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }

    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "could not create a unique temporary file",
    ))
}

fn temp_file_path(parent: Option<&Path>, file_name: &OsStr) -> PathBuf {
    let counter = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let name = format!(
        ".{}.{}.{}.{}.tmp",
        file_name.to_string_lossy(),
        std::process::id(),
        nanos,
        counter
    );

    match parent {
        Some(parent) => parent.join(name),
        None => PathBuf::from(name),
    }
}
