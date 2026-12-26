//! Spec §12.3, §13.1: installation ownership and preservation (CFG-03).

#[path = "fixtures/config/mod.rs"]
mod fixture;

use std::fs;

use fixture::Fixture;
use serde_json::{Value, json};
use telos_core::config::{ConfigError, ConfigService};
use telos_schema::{InstallOwner::*, args_digest};

const KEY: &str = "mcpServers.telos-rn";

#[test]
fn registry_survives_reopen_and_retries_do_not_claim_a_second_owner() {
    let f = Fixture::new();
    let target = f.root.join("client/config.json");
    let value = json!({"command":"telos-rn", "args":["stdio"]});
    let entry = f
        .service()
        .install(RnFork, &target, KEY, value.clone())
        .unwrap();
    assert_eq!(std::path::Path::new(&entry.target_file), target);
    assert_eq!(entry.installed_digest, args_digest(&value));
    assert!(entry.installed_at.ends_with('Z'));
    let service = f.service();
    assert_eq!(
        service
            .install(RnFork, &target, KEY, value.clone())
            .unwrap(),
        entry
    );
    assert!(matches!(
        service.install(TaskMcp, &target, KEY, value),
        Err(ConfigError::UserModified { .. })
    ));
    assert!(
        service
            .install(TaskMcp, &target, "mcpServers.telos-rn.extra", json!(1))
            .is_err()
    );
    assert_eq!(service.installed().unwrap(), std::slice::from_ref(&entry));
    assert!(!fs::read_to_string(&f.registry).unwrap().contains("stdio"));
    let mut other = entry.clone();
    other.owner = TaskMcp;
    assert!(matches!(
        service.uninstall(&other),
        Err(ConfigError::UserModified { .. })
    ));
    let stored: Value = serde_json::from_slice(&fs::read(&target).unwrap()).unwrap();
    assert_eq!(stored["mcpServers"]["telos-rn"]["command"], "telos-rn");
    service.uninstall(&entry).unwrap();
    service.uninstall(&entry).unwrap();
    assert!(service.installed().unwrap().is_empty());
}

#[test]
fn preexisting_values_including_equal_values_are_never_adopted() {
    let f = Fixture::new();
    let target = f.root.join("client.json");
    let service = f.service();
    for body in [
        r#"{"mcpServers":{"telos-rn":1}}"#,
        r#"{"mcpServers":{"telos-rn":null}}"#,
        r#"{"mcpServers":false}"#,
    ] {
        fs::write(&target, body).unwrap();
        assert!(matches!(
            service.install(RnFork, &target, KEY, json!(1)),
            Err(ConfigError::UserModified { .. })
        ));
        assert_eq!(fs::read_to_string(&target).unwrap(), body);
        assert!(service.installed().unwrap().is_empty());
    }
}

#[test]
fn edited_values_and_unrelated_changes_survive_removal() {
    let f = Fixture::new();
    let service = f.service();
    let target = f.root.join("client.json");
    let entry = service
        .install(RnFork, &target, KEY, json!({"command":"rn"}))
        .unwrap();
    let edited = r#"{"mcpServers":{"telos-rn":{"command":"custom"},"other":true},"ui":1}"#;
    fs::write(&target, edited).unwrap();
    let mut forged = entry.clone();
    forged.installed_digest = args_digest(&json!({"command":"custom"}));
    for record in [&entry, &forged] {
        assert!(matches!(
            service.uninstall(record),
            Err(ConfigError::UserModified { .. })
        ));
        assert_eq!(fs::read_to_string(&target).unwrap(), edited);
    }
    assert_eq!(service.installed().unwrap(), std::slice::from_ref(&entry));
    fs::write(&target, edited.replace("custom", "rn")).unwrap();
    service.uninstall(&entry).unwrap();
    let after: Value = serde_json::from_slice(&fs::read(&target).unwrap()).unwrap();
    assert_eq!(after, json!({"mcpServers":{"other":true},"ui":1}));
}

#[test]
fn missing_target_only_removes_the_record() {
    let f = Fixture::new();
    let target = f.root.join("settings.json");
    let entry = f
        .service()
        .install(TaskMcp, &target, KEY, json!(1))
        .unwrap();
    fs::remove_file(&target).unwrap();
    f.service().uninstall(&entry).unwrap();
    assert!(!target.exists());
    assert!(f.service().installed().unwrap().is_empty());
}

#[test]
fn malformed_files_and_invalid_keys_are_not_overwritten() {
    let f = Fixture::new();
    let service = f.service();
    let target = f.project.with_extension("json");
    for key in ["", ".invalid", "x..y", "end."] {
        assert!(service.install(TaskMcp, &target, key, json!(1)).is_err());
    }
    assert!(!target.exists());
    fs::write(&target, "{").unwrap();
    assert!(service.install(TaskMcp, &target, KEY, json!(1)).is_err());
    assert_eq!(fs::read_to_string(&target).unwrap(), "{");
    fs::write(&target, "{}").unwrap();
    fs::write(&f.registry, "bad").unwrap();
    assert!(service.install(TaskMcp, &target, KEY, json!(1)).is_err());
    assert_eq!(fs::read_to_string(&target).unwrap(), "{}");
}

#[test]
fn toml_target_preserves_siblings_and_detects_manual_edits() {
    let f = Fixture::new();
    let service = f.service();
    let target = f.root.join("client.toml");
    let original = "# keep\nmodel='custom'\n[mcp_servers.other]\ncommand='user'\n";
    fs::write(&target, original).unwrap();
    let entry = service
        .install(
            TaskMcp,
            &target,
            "mcp_servers.task",
            json!({"command":"task", "args":["run"]}),
        )
        .unwrap();
    let installed = fs::read_to_string(&target).unwrap();
    assert!(installed.starts_with(original));
    let edited = installed.replace("\"task\"", "\"edited\"");
    fs::write(&target, &edited).unwrap();
    assert!(matches!(
        service.uninstall(&entry),
        Err(ConfigError::UserModified { .. })
    ));
    assert_eq!(fs::read_to_string(&target).unwrap(), edited);
    fs::write(&target, installed).unwrap();
    service.uninstall(&entry).unwrap();
    assert_eq!(fs::read_to_string(&target).unwrap(), original);
    let result: toml::Table = toml::from_str(&fs::read_to_string(&target).unwrap()).unwrap();
    assert_eq!(result["model"].as_str(), Some("custom"));
    assert_eq!(
        result["mcp_servers"]["other"]["command"].as_str(),
        Some("user")
    );
    assert!(result["mcp_servers"].get("task").is_none());
}

#[test]
fn concurrent_services_do_not_lose_sibling_entries() {
    let f = Fixture::new();
    let target = f.root.join("client.json");
    std::thread::scope(|scope| {
        for key in ["hooks.a", "hooks.b"] {
            let target = &target;
            let service = f.service();
            scope.spawn(move || service.install(RnFork, target, key, json!(true)).unwrap());
        }
    });
    assert_eq!(f.service().installed().unwrap().len(), 2);
    let stored: Value = serde_json::from_slice(&fs::read(&target).unwrap()).unwrap();
    assert_eq!(stored, json!({"hooks":{"a":true, "b":true}}));
}

#[cfg(windows)]
#[test]
fn failed_registry_replacement_rolls_back_the_target() {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;

    let f = Fixture::new();
    let target = f.root.join("settings.json");
    let original = r#"{"other":true}"#;
    fs::write(&target, original).unwrap();
    fs::create_dir_all(f.registry.parent().unwrap()).unwrap();
    fs::write(&f.registry, "[]").unwrap();
    let _reader = fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(&f.registry)
        .unwrap();
    assert!(matches!(
        f.service().install(RnFork, &target, KEY, json!(1)),
        Err(ConfigError::Io { .. })
    ));
    assert_eq!(fs::read_to_string(target).unwrap(), original);
    assert!(f.service().installed().unwrap().is_empty());
}
