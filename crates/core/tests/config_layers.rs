//! Spec §13.1, §13.2: CFG-01, CFG-02, AGENT-05, SAFE-01, SAFE-10.

#[path = "fixtures/config/mod.rs"]
mod fixture;

use std::fs;
use std::path::Path;

use fixture::Fixture;
use serde_json::json;
use telos_core::config::{ConfigError, ConfigService, effective_permissions, resolve_for_task};
use telos_schema::{
    BudgetProfile, ConfigLayer, ControlLimits, DEFAULT_ARTIFACT_MAX_BYTES, PermissionSet,
    ResolvedConfig, ResolvedSetting, ValidationCommand, WorkspaceMode, args_digest,
};

fn get<'a>(config: &'a ResolvedConfig, key: &str) -> &'a ResolvedSetting {
    config.settings.iter().find(|s| s.key == key).unwrap()
}

fn resolve(f: &Fixture) -> ResolvedConfig {
    let (config, warnings) = f.service().resolve(&f.root).unwrap();
    assert!(warnings.is_empty());
    config
}

fn invalid(f: &Fixture, path: &Path, text: &str) -> String {
    fs::write(path, text).unwrap();
    let Err(ConfigError::Invalid { file, message }) = f.service().resolve(&f.root) else {
        panic!("expected invalid configuration");
    };
    assert_eq!(Path::new(&file), path);
    fs::remove_file(path).unwrap();
    message
}

#[test]
fn missing_files_give_safe_defaults_without_creating_files() {
    let f = Fixture::new();
    assert!(f.user.ends_with("telos-weaver/config.toml"));
    assert!(f.project.ends_with(".telos-weaver/config.toml"));
    let c = resolve(&f);
    assert!(
        c.settings
            .iter()
            .all(|s| s.layer == ConfigLayer::ProductDefault && s.source_path.is_none())
    );
    assert_eq!(get(&c, "master.provider").value, "claude");
    assert_eq!(get(&c, "master.model").value, "sonnet");
    assert_eq!(get(&c, "providers.codex.vscodeListing").value, "listed");
    assert_eq!(
        get(&c, "artifactMaxBytes").value,
        DEFAULT_ARTIFACT_MAX_BYTES
    );
    assert_eq!(
        effective_permissions(&c, &[]).unwrap(),
        PermissionSet::default()
    );
    assert!(!f.user.exists() && !f.project.exists() && !f.registry.exists());
}

#[test]
fn layers_record_each_origin_and_pin_a_sorted_digest() {
    let f = Fixture::new();
    fs::write(
        &f.user,
        r#"
        rnExecutable = '/opt/telos-rn'
        artifactMaxBytes = 11
        [providers.claude]
        executable = 'C:\tools\claude.exe'
        models = ['a', 'b']
    "#,
    )
    .unwrap();
    fs::write(
        &f.project,
        "artifactMaxBytes=22\n[providers.claude]\nvscodeListing='hidden'",
    )
    .unwrap();
    let c = resolve(&f);
    let executable = get(&c, "providers.claude.executable");
    assert_eq!(executable.value, r"C:\tools\claude.exe");
    assert_eq!(executable.source_path.as_deref(), f.user.to_str());
    assert_eq!(executable.layer, ConfigLayer::UserHost);
    assert_eq!(get(&c, "rnExecutable").value, "/opt/telos-rn");
    assert_eq!(get(&c, "providers.claude.models").value, json!(["a", "b"]));
    assert_eq!(get(&c, "providers.claude.vscodeListing").value, "hidden");
    assert_eq!(get(&c, "artifactMaxBytes").layer, ConfigLayer::Project);
    assert_eq!(
        get(&c, "artifactMaxBytes").source_path.as_deref(),
        f.project.to_str()
    );
    assert_eq!(get(&c, "artifactMaxBytes").value, 22);
    assert!(c.settings.windows(2).all(|s| s[0].key < s[1].key));
    assert_eq!(c.digest, args_digest(&json!(c.settings)));

    fs::write(
        &f.project,
        "# comment\nproviders.claude.vscodeListing='hidden'\nartifactMaxBytes=22",
    )
    .unwrap();
    assert_eq!(resolve(&f), c);
    fs::write(&f.project, "artifactMaxBytes=23").unwrap();
    assert_ne!(resolve(&f).digest, c.digest);
    let task = resolve_for_task(&c, "artifactMaxBytes=33\nproviders.claude.models=[]").unwrap();
    assert_eq!(get(&task, "providers.claude.models").value, json!([]));
    assert_eq!(get(&task, "artifactMaxBytes").layer, ConfigLayer::Task);
    assert_eq!(get(&task, "artifactMaxBytes").source_path, None);
    assert_eq!(get(&task, "artifactMaxBytes").value, 33);
    assert_eq!(get(&task, "providers.claude.vscodeListing").value, "hidden");
    assert_ne!(task.digest, c.digest);
    assert_eq!(get(&c, "artifactMaxBytes").value, 22);
}

#[test]
fn equal_values_from_different_sources_have_different_digests() {
    let f = Fixture::new();
    let text = "artifactMaxBytes=100";
    fs::write(&f.user, text).unwrap();
    let first = resolve(&f);
    fs::write(&f.project, text).unwrap();
    let second = resolve(&f);
    assert_eq!(
        get(&first, "artifactMaxBytes").value,
        get(&second, "artifactMaxBytes").value
    );
    assert_ne!(first.digest, second.digest);
    assert_ne!(
        second.digest,
        resolve_for_task(&second, text).unwrap().digest
    );
}

#[test]
fn provider_switch_never_inherits_an_unrelated_model() {
    let f = Fixture::new();
    fs::write(
        &f.user,
        "[master]\nprovider='claude'\nrole='master'\nmodel='custom'",
    )
    .unwrap();
    fs::write(&f.project, "[master]\nprovider='claude'\nrole='master'").unwrap();
    assert_eq!(get(&resolve(&f), "master.model").value, "custom");
    fs::write(&f.project, "[master]\nprovider='codex'\nrole='master'").unwrap();
    let c = resolve(&f);
    assert_eq!(get(&c, "master.provider").value, "codex");
    assert!(!c.settings.iter().any(|s| s.key == "master.model"));
}

const HOST: &str = r#"
[permissions]
providers = ["claude", "codex"]
hostIds = ["local"]
workspaceModes = ["none", "directory"]
writableWorkspaceIds = ["src"]
commands = ["check", "test"]
network = false
masterApprovableActions = ["read"]
"#;

const PROJECT: &str = r#"
[permissions]
providers = ["codex", "agy"]
hostIds = ["local", "remote"]
workspaceModes = ["directory", "git-worktree"]
writableWorkspaceIds = ["other"]
commands = ["check", "new"]
network = true
masterApprovableActions = ["read", "git-merge"]
"#;

#[test]
fn only_host_may_grant_and_all_scopes_can_narrow() {
    let f = Fixture::new();
    fs::write(&f.project, PROJECT).unwrap();
    let c = resolve(&f);
    assert_eq!(
        effective_permissions(&c, &[]).unwrap(),
        PermissionSet::default()
    );
    fs::write(&f.user, HOST).unwrap();
    let c = resolve(&f);
    let bound = effective_permissions(&c, &[]).unwrap();
    assert_eq!(
        bound,
        PermissionSet {
            providers: vec!["codex".into()],
            host_ids: vec!["local".into()],
            workspace_modes: vec![WorkspaceMode::Directory],
            writable_workspace_ids: vec![],
            commands: vec!["check".into()],
            network: false,
            master_approvable_actions: vec!["read".into()],
        }
    );
    let task = resolve_for_task(&c, &PROJECT.replace("check", "test")).unwrap();
    let mut plan = bound.clone();
    plan.providers.clear();
    let mut parent = bound.clone();
    parent.host_ids.clear();
    let mut request = bound.clone();
    request.network = true;
    request.master_approvable_actions.clear();
    let actual = effective_permissions(&task, &[plan, parent, request]).unwrap();
    assert_eq!(
        actual,
        PermissionSet {
            workspace_modes: vec![WorkspaceMode::Directory],
            ..Default::default()
        }
    );
}

#[test]
fn host_bound_keys_reject_entire_project_and_task() {
    let f = Fixture::new();
    let base = resolve(&f);
    for key in ["providers.codex.executable", "rnExecutable"] {
        let text = format!("artifactMaxBytes = 1\n{key} = 'untrusted'");
        assert!(invalid(&f, &f.project, &text).contains(key));
        assert!(
            matches!(resolve_for_task(&base, &text), Err(ConfigError::Invalid { message, .. }) if message.contains(key))
        );
    }
}

#[test]
fn unsupported_listing_syntax_and_unknown_fields_are_rejected() {
    let f = Fixture::new();
    for text in [
        "providers.codex.vscodeListing='hidden'",
        "providers.agy.vscodeListing='other'",
        "providers.claude.auth='secret'",
        "providers.codex = [",
        "bypassPermissions=true",
        "[master]\nprovider='claude'\nrole='master'\ntypo=true",
        "[commands.test]\nprogram='cargo'\ntimeoutSecs=5\nextra=true",
    ] {
        invalid(&f, &f.user, text);
    }
    assert!(invalid(&f, &f.project, &format!("{HOST}typo=true")).contains("permissions.typo"));
}

const PROFILE: &str = r#"
[[budgetProfiles]]
id = "quick"
runTimeoutSecs = 30
waitTimeoutSecs = 120
requireExactCost = false
masterReserveTasks = 1
[budgetProfiles.limits]
providerConcurrency = 1
maxDelegationDepth = 3
maxPlanTasks = 32
executionRetryLimit = 1
reworkLimit = 2
"#;

#[test]
fn named_commands_and_profiles_are_atomic_and_validated() {
    let f = Fixture::new();
    let command = "[commands.check]\nprogram='cargo'\nargs=['test']\nallowedExtraArgs=['--offline']\ntimeoutSecs=90";
    fs::write(&f.user, format!("{PROFILE}\n{command}")).unwrap();
    fs::write(&f.project, PROFILE.replace("= 30", "= 45")).unwrap();
    let c = resolve(&f);
    let b: BudgetProfile =
        serde_json::from_value(get(&c, "budgetProfiles.quick").value.clone()).unwrap();
    assert_eq!(b.run_timeout_secs, 45);
    assert_eq!(b.limits, ControlLimits::default());
    let cmd: ValidationCommand =
        serde_json::from_value(get(&c, "commands.check").value.clone()).unwrap();
    assert_eq!(cmd.allowed_extra_args, ["--offline"]);
    assert!(resolve_for_task(&c, command).is_err());
    fs::write(
        &f.project,
        "[commands.check]\nprogram='cargo'\ntimeoutSecs=120",
    )
    .unwrap();
    assert_eq!(get(&resolve(&f), "commands.check").value["args"], json!([]));
    invalid(&f, &f.project, &command.replace("90", "0"));
    invalid(&f, &f.project, &PROFILE.replace("= 30", "= 0"));
    invalid(&f, &f.project, &format!("{PROFILE}{PROFILE}"));
    invalid(&f, &f.project, &PROFILE.replace("id =", "bad=true\nid ="));
    invalid(&f, &f.project, &format!("{PROFILE}bad=true"));
}
