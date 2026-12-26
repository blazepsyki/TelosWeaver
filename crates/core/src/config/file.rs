//! Host-local paths and file access (Spec §13.1, CFG-01, SAFE-10).

use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use telos_schema::{InstallOwner, InstalledSetting, ResolvedConfig};

use super::{ConfigError, ConfigService, install, resolve};

/// Pass the execution host's APPDATA or XDG_CONFIG_HOME (H0 D7).
pub fn user_config_path(config_home: &Path) -> PathBuf {
    config_home.join("telos-weaver").join("config.toml")
}

pub fn project_config_path(project_root: &Path) -> PathBuf {
    project_root.join(".telos-weaver").join("config.toml")
}

pub struct FileConfigService {
    user_file: PathBuf,
    registry: PathBuf,
}

impl FileConfigService {
    /// Both paths are supplied by the host, never by the repository.
    pub fn new(user_file: impl Into<PathBuf>, registry: impl Into<PathBuf>) -> Self {
        Self {
            user_file: user_file.into(),
            registry: registry.into(),
        }
    }
}

impl ConfigService for FileConfigService {
    fn resolve(&self, project_root: &Path) -> Result<(ResolvedConfig, Vec<String>), ConfigError> {
        let resolved = resolve::load(&self.user_file, &project_config_path(project_root))?;
        Ok((resolved, Vec::new()))
    }

    fn install(
        &self,
        owner: InstallOwner,
        target_file: &Path,
        key_path: &str,
        value: serde_json::Value,
    ) -> Result<InstalledSetting, ConfigError> {
        install::install(&self.registry, owner, target_file, key_path, value)
    }

    fn uninstall(&self, setting: &InstalledSetting) -> Result<(), ConfigError> {
        install::uninstall(&self.registry, setting)
    }

    fn installed(&self) -> Result<Vec<InstalledSetting>, ConfigError> {
        install::installed(&self.registry)
    }
}

pub(super) fn invalid(file: &Path, message: impl ToString) -> ConfigError {
    ConfigError::Invalid {
        file: file.display().to_string(),
        message: message.to_string(),
    }
}

pub(super) fn io_error(error: impl ToString) -> ConfigError {
    ConfigError::Io {
        message: error.to_string(),
    }
}

pub(super) fn path_text(file: &Path) -> Result<&str, ConfigError> {
    file.to_str()
        .ok_or_else(|| invalid(file, "경로를 UTF-8로 표현할 수 없습니다."))
}

pub(super) fn read_optional(file: &Path, limit: u64) -> Result<Option<String>, ConfigError> {
    // Check before opening: a repository path may name a blocking FIFO on Unix.
    match fs::metadata(file) {
        Ok(meta) if meta.is_file() => {}
        Ok(_) => return Err(invalid(file, "일반 파일이 필요합니다.")),
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(io_error(e)),
    }
    let input = fs::File::open(file).map_err(io_error)?;
    let mut bytes = Vec::new();
    input
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(io_error)?;
    if bytes.len() as u64 > limit {
        return Err(invalid(
            file,
            format!("파일 크기가 {limit}바이트를 초과합니다."),
        ));
    }
    String::from_utf8(bytes)
        .map(Some)
        .map_err(|_| invalid(file, "UTF-8 파일이 필요합니다."))
}
