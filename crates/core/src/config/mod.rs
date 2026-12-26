//! Layered TOML settings and installation ownership (Spec §13.1, CFG-01, CFG-02, CFG-03).
//! Host-bound keys in project or task input invalidate the entire configuration.

mod file;
mod install;
mod resolve;

pub use file::{FileConfigService, project_config_path, user_config_path};
pub use resolve::{effective_permissions, resolve_for_task};

use std::path::Path;

use telos_schema::{InstallOwner, InstalledSetting, ResolvedConfig};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigError {
    /// Invalid syntax, unknown keys or forbidden settings.
    Invalid {
        file: String,
        message: String,
    },
    /// The service cannot prove ownership of the current value.
    UserModified {
        target_file: String,
        key_path: String,
    },
    Io {
        message: String,
    },
}

pub trait ConfigService: Send + Sync {
    /// Pin the resolved settings and digest at run admission (CFG-01).
    fn resolve(&self, project_root: &Path) -> Result<(ResolvedConfig, Vec<String>), ConfigError>;
    fn install(
        &self,
        owner: InstallOwner,
        target_file: &Path,
        key_path: &str,
        value: serde_json::Value,
    ) -> Result<InstalledSetting, ConfigError>;
    fn uninstall(&self, setting: &InstalledSetting) -> Result<(), ConfigError>;
    fn installed(&self) -> Result<Vec<InstalledSetting>, ConfigError>;
}
