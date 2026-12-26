//! Isolated host, project and installation state for CFG-01 through CFG-03.

use std::fs;
use std::path::{Path, PathBuf};

use telos_core::config::{FileConfigService, project_config_path, user_config_path};

pub struct Fixture {
    pub root: PathBuf,
    pub user: PathBuf,
    pub project: PathBuf,
    pub registry: PathBuf,
}

impl Fixture {
    pub fn new() -> Self {
        let mut id = [0; 8];
        getrandom::fill(&mut id).unwrap();
        let target = Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(2)
            .unwrap()
            .join("target");
        fs::create_dir_all(&target).unwrap();
        let root = target.join(format!("config-{:016x}", u64::from_le_bytes(id)));
        fs::create_dir(&root).unwrap();
        let user = user_config_path(&root.join("host"));
        let project = project_config_path(&root);
        let registry = root.join("state/installed.json");
        for file in [&user, &project] {
            fs::create_dir_all(file.parent().unwrap()).unwrap();
        }
        Self {
            root,
            user,
            project,
            registry,
        }
    }

    pub fn service(&self) -> FileConfigService {
        FileConfigService::new(&self.user, &self.registry)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.root).unwrap();
    }
}
