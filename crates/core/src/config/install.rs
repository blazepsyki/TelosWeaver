//! Ownership of explicitly requested MCP/Hook edits (Spec §12.3, §13.1, CFG-03).

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use telos_schema::{
    InstallDecision, InstallOwner, InstalledSetting, UninstallDecision, args_digest,
    install_decision,
};

use super::ConfigError;
use super::file::{invalid, io_error, path_text, read_optional};

const MAX_BYTES: u64 = 16 * 1024 * 1024;

pub(super) fn installed(registry: &Path) -> Result<Vec<InstalledSetting>, ConfigError> {
    match read_optional(registry, MAX_BYTES)? {
        Some(text) => serde_json::from_str(&text).map_err(|e| invalid(registry, e)),
        None => Ok(Vec::new()),
    }
}

// A stable sidecar serializes read-modify-write across services and processes.
fn lock(registry: &Path) -> Result<File, ConfigError> {
    let path = registry.with_added_extension("lock");
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(io_error)?;
    }
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
        .map_err(io_error)?;
    file.lock().map_err(io_error)?;
    Ok(file)
}

pub(super) fn install(
    registry: &Path,
    owner: InstallOwner,
    target_file: &Path,
    key_path: &str,
    value: Value,
) -> Result<InstalledSetting, ConfigError> {
    let target = std::path::absolute(target_file).map_err(io_error)?;
    let path = path_text(&target)?;
    let conflict = || modified(path, key_path);
    let _lock = lock(registry)?;
    let mut records = installed(registry)?;
    let mut document = Document::open(&target, registry)?;
    let (parent, key) = document.locate(key_path, true)?.ok_or_else(conflict)?;
    let current = parent.get(key).map(args_digest);
    let digest = args_digest(&value);
    let existing = records
        .iter()
        .find(|s| s.target_file == path && s.key_path == key_path);

    match install_decision(current.as_deref(), &digest) {
        // Identical user data without our exact record must never become removable.
        InstallDecision::AlreadyInstalled => {
            return existing
                .filter(|s| s.owner == owner && s.installed_digest == digest)
                .cloned()
                .ok_or_else(conflict);
        }
        InstallDecision::Conflict => return Err(conflict()),
        InstallDecision::Write => {}
    }
    // A second owner must not acquire a subtree of another installation.
    if records
        .iter()
        .any(|s| s.target_file == path && overlaps(&s.key_path, key_path))
    {
        return Err(conflict());
    }

    parent.insert(key.to_owned(), value.clone());
    let setting = InstalledSetting {
        owner,
        target_file: path.to_owned(),
        key_path: key_path.to_owned(),
        installed_digest: digest,
        installed_at: crate::integration::timestamp(),
    };
    records.push(setting.clone());
    document.commit(registry, &records, Some(Edit::Insert(key_path, value)))?;
    Ok(setting)
}

fn overlaps(a: &str, b: &str) -> bool {
    a == b
        || a.strip_prefix(b).is_some_and(|s| s.starts_with('.'))
        || b.strip_prefix(a).is_some_and(|s| s.starts_with('.'))
}

pub(super) fn uninstall(registry: &Path, setting: &InstalledSetting) -> Result<(), ConfigError> {
    let _lock = lock(registry)?;
    let mut records = installed(registry)?;
    let path = &setting.target_file;
    let key_path = &setting.key_path;
    let Some(index) = records.iter().position(|s| s == setting) else {
        // Never trust a caller-supplied digest as proof of ownership.
        if records
            .iter()
            .any(|s| s.target_file == *path && s.key_path == *key_path)
        {
            return Err(modified(path, key_path));
        }
        return Ok(());
    };
    let mut document = Document::open(Path::new(path), registry)?;
    let slot = document.locate(key_path, false)?;
    let current = slot
        .as_ref()
        .and_then(|(map, key)| map.get(*key))
        .map(args_digest);
    let decision = setting.uninstall_decision(current.as_deref());
    let edit = match decision {
        UninstallDecision::KeepUserModified => return Err(modified(path, key_path)),
        UninstallDecision::Absent => None,
        UninstallDecision::Remove => slot
            .and_then(|(map, key)| map.remove(key))
            .map(|value| Edit::Remove(key_path, value)),
    };
    records.remove(index);
    document.commit(registry, &records, edit)
}

fn modified(path: &str, key_path: &str) -> ConfigError {
    ConfigError::UserModified {
        target_file: path.to_owned(),
        key_path: key_path.to_owned(),
    }
}

type Slot<'a, 'k> = (&'a mut serde_json::Map<String, Value>, &'k str);

enum Edit<'a> {
    Insert(&'a str, Value),
    Remove(&'a str, Value),
}

struct Document<'a> {
    path: &'a Path,
    original: Option<String>,
    root: Value,
    toml: bool,
}

impl<'a> Document<'a> {
    fn open(path: &'a Path, registry: &Path) -> Result<Self, ConfigError> {
        let registry = std::path::absolute(registry).map_err(io_error)?;
        if path == registry || path == registry.with_added_extension("lock") || path.is_symlink() {
            return Err(invalid(path, "설치 대상 경로를 사용할 수 없습니다."));
        }
        let original = read_optional(path, MAX_BYTES)?;
        let toml = path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("toml"));
        let root = match original.as_deref() {
            None => json!({}),
            Some(text) if toml => {
                toml::from_str(text).map_err(|e: toml::de::Error| invalid(path, e.message()))?
            }
            Some(text) => serde_json::from_str(text).map_err(|e| invalid(path, e))?,
        };
        Ok(Self {
            path,
            original,
            root,
            toml,
        })
    }

    fn locate<'k>(
        &mut self,
        key_path: &'k str,
        create: bool,
    ) -> Result<Option<Slot<'_, 'k>>, ConfigError> {
        if key_path.split('.').any(|segment| segment.trim().is_empty()) {
            return Err(invalid(self.path, "설치 키 경로가 올바르지 않습니다."));
        }
        let path = path_text(self.path)?;
        let mut node = &mut self.root;
        let mut parts = key_path.split('.');
        let key = parts.next_back().unwrap();
        for segment in parts {
            let object = node
                .as_object_mut()
                .ok_or_else(|| modified(path, key_path))?;
            if !create && !object.contains_key(segment) {
                return Ok(None);
            }
            node = object.entry(segment).or_insert_with(|| json!({}));
        }
        let parent = node
            .as_object_mut()
            .ok_or_else(|| modified(path, key_path))?;
        Ok(Some((parent, key)))
    }

    // Prefer a standalone table so comments, order and formatting outside the edit survive.
    // Accept a textual edit only after re-parsing it and comparing the complete document.
    fn toml_body(&self, edit: Edit<'_>) -> Result<String, ConfigError> {
        let insert = matches!(edit, Edit::Insert(..));
        let (Edit::Insert(key, value) | Edit::Remove(key, value)) = edit;
        let subtree = key.split('.').rev().fold(value, |v, k| json!({(k): v}));
        let fragment = toml::to_string_pretty(&subtree).map_err(|e| invalid(self.path, e))?;
        let original = self.original.as_deref().unwrap_or_default();
        let mut candidate = original.to_owned();
        if insert {
            if !original.is_empty() && !original.ends_with('\n') {
                candidate.push('\n');
            }
            candidate.push_str(&fragment);
        } else if let Some(start) = original.rfind(&fragment) {
            candidate.replace_range(start..start + fragment.len(), "");
        }
        if let Ok(root) = toml::from_str(&candidate) {
            let mut parsed = Self {
                path: self.path,
                root,
                original: None,
                toml: true,
            };
            // Removing the last child can also drop its implicit parent tables.
            if !insert {
                parsed.locate(key, true)?;
            }
            if parsed.root == self.root {
                return Ok(candidate);
            }
        }
        // Inline tables may require re-serialization. Refuse to discard comments.
        if original.contains('#') {
            return Err(invalid(
                self.path,
                "TOML 주석을 보존할 수 없어 변경하지 않았습니다.",
            ));
        }
        let body = toml::to_string_pretty(&self.root).map_err(|e| invalid(self.path, e))?;
        if toml::from_str::<Value>(&body).ok().as_ref() != Some(&self.root) {
            return Err(invalid(self.path, "TOML 값이 변경되어 저장할 수 없습니다."));
        }
        Ok(body)
    }

    fn commit(
        &self,
        registry: &Path,
        records: &[InstalledSetting],
        edit: Option<Edit<'_>>,
    ) -> Result<(), ConfigError> {
        let log = serde_json::to_string_pretty(records).map_err(io_error)?;
        let staged_log = Staged::write(registry, &log)?;
        if let Some(edit) = edit {
            let body = if self.toml {
                self.toml_body(edit)?
            } else {
                serde_json::to_string_pretty(&self.root).map_err(io_error)?
            };
            let staged = Staged::write(self.path, &body)?;
            // Recheck after staging so an intervening manual edit is not silently replaced.
            if self.path.is_symlink() || read_optional(self.path, MAX_BYTES)? != self.original {
                return Err(invalid(self.path, "작업 중 파일이 변경되었습니다."));
            }
            staged.publish(self.path)?;
            if let Err(error) = staged_log.publish(registry) {
                // Roll back only our own write if publishing the registry failed.
                if !self.path.is_symlink()
                    && read_optional(self.path, MAX_BYTES)?.as_deref() == Some(body.as_str())
                {
                    match &self.original {
                        Some(text) => Staged::write(self.path, text)?.publish(self.path)?,
                        None => fs::remove_file(self.path).map_err(io_error)?,
                    }
                }
                return Err(error);
            }
            return Ok(());
        }
        staged_log.publish(registry)
    }
}

// Stage both files before publishing either one. Each rename stays on the same volume.
struct Staged(PathBuf);

impl Staged {
    fn write(path: &Path, text: &str) -> Result<Self, ConfigError> {
        if text.len() as u64 > MAX_BYTES {
            return Err(invalid(path, "저장할 파일이 너무 큽니다."));
        }
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(io_error)?;
        }
        let mut random = [0u8; 16];
        getrandom::fill(&mut random).map_err(io_error)?;
        let temp = path.with_file_name(format!(".telos-{:032x}.tmp", u128::from_le_bytes(random)));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&temp).map_err(io_error)?;
        let staged = Self(temp);
        file.write_all(text.as_bytes()).map_err(io_error)?;
        file.sync_all().map_err(io_error)?;
        Ok(staged)
    }

    fn publish(self, path: &Path) -> Result<(), ConfigError> {
        fs::rename(&self.0, path).map_err(io_error)
    }
}

impl Drop for Staged {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}
