//! Deterministic resolution and provenance (Spec §13.1, CFG-01, CFG-02).

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde_json::{Value, json};
use telos_schema::{
    ConfigFile, ConfigLayer, DEFAULT_ARTIFACT_MAX_BYTES, PermissionSet, ResolvedConfig,
    ResolvedSetting, args_digest,
};

use super::ConfigError;
use super::file::{invalid, path_text, read_optional};

const MAX_CONFIG_BYTES: u64 = 256 * 1024;
type Settings = BTreeMap<String, ResolvedSetting>;

pub(super) fn load(user: &Path, project: &Path) -> Result<ResolvedConfig, ConfigError> {
    let mut settings = Settings::new();
    // §4.1, §5.3, §7.6: H0 D6, D2 and AGENT-05.
    let mut defaults = |key: &str, value| {
        settings.insert(
            key.into(),
            ResolvedSetting {
                key: key.into(),
                value,
                layer: ConfigLayer::ProductDefault,
                source_path: None,
            },
        );
    };
    defaults("master.provider", json!("claude"));
    defaults("master.model", json!("sonnet"));
    defaults("master.role", json!("master"));
    defaults("artifactMaxBytes", json!(DEFAULT_ARTIFACT_MAX_BYTES));
    defaults("permissions", json!(PermissionSet::default()));
    for provider in ["claude", "codex", "agy"] {
        defaults(
            &format!("providers.{provider}.vscodeListing"),
            json!("listed"),
        );
    }

    for (layer, file) in [
        (ConfigLayer::UserHost, user),
        (ConfigLayer::Project, project),
    ] {
        if let Some(text) = read_optional(file, MAX_CONFIG_BYTES)? {
            apply(&mut settings, layer, file, &text)?;
        }
    }
    Ok(finish(settings))
}

/// Apply an explicit task layer to a snapshot without reading the files again (§13.1).
pub fn resolve_for_task(
    base: &ResolvedConfig,
    task_toml: &str,
) -> Result<ResolvedConfig, ConfigError> {
    let mut settings = base
        .settings
        .iter()
        .cloned()
        .map(|s| (s.key.clone(), s))
        .collect();
    apply(
        &mut settings,
        ConfigLayer::Task,
        Path::new("<task>"),
        task_toml,
    )?;
    Ok(finish(settings))
}

/// Intersect the trusted ceiling with plan, delegation and request scopes (CFG-02, SAFE-01).
pub fn effective_permissions(
    config: &ResolvedConfig,
    scopes: &[PermissionSet],
) -> Result<PermissionSet, ConfigError> {
    let bound = config.settings.iter().find(|s| s.key == "permissions");
    let ceiling = permissions(bound)?;
    Ok(scopes
        .iter()
        .fold(ceiling, |acc, scope| acc.intersect(scope)))
}

fn permissions(setting: Option<&ResolvedSetting>) -> Result<PermissionSet, ConfigError> {
    let Some(setting) = setting else {
        return Ok(PermissionSet::default());
    };
    serde_json::from_value(setting.value.clone())
        .map_err(|e| invalid(Path::new("<permissions>"), e))
}

fn finish(settings: Settings) -> ResolvedConfig {
    let settings: Vec<_> = settings.into_values().collect();
    let digest = args_digest(&json!(settings));
    ResolvedConfig { settings, digest }
}

// Some shared types (PermissionSet, BudgetProfile, ControlLimits) ignore extra fields.
// Compare input keys to the serialized contract, including arrays of profiles.
fn unknown_key(input: &toml::Value, known: &Value, path: &str) -> Option<String> {
    match input {
        toml::Value::Table(table) => table.iter().find_map(|(k, v)| {
            let key = if path.is_empty() {
                k.clone()
            } else {
                format!("{path}.{k}")
            };
            match known.get(k) {
                None => Some(key),
                Some(field) => unknown_key(v, field, &key),
            }
        }),
        toml::Value::Array(items) => items
            .iter()
            .enumerate()
            .find_map(|(i, item)| unknown_key(item, &known[i], &format!("{path}[{i}]"))),
        _ => None,
    }
}

fn apply(
    settings: &mut Settings,
    layer: ConfigLayer,
    file: &Path,
    text: &str,
) -> Result<(), ConfigError> {
    let error = |e: toml::de::Error| invalid(file, e.message());
    let raw: toml::Value = toml::from_str(text).map_err(error)?;
    let config: ConfigFile = raw.clone().try_into().map_err(error)?;
    if let Some(key) = unknown_key(&raw, &json!(config), "") {
        return Err(invalid(file, format!("정의되지 않은 설정입니다. {key}")));
    }
    // §13.1, SAFE-10: never partially apply a forbidden layer.
    let forbidden = config.host_bound_violations(layer);
    if !forbidden.is_empty() {
        return Err(invalid(
            file,
            format!("Host 전용 설정입니다. {}", forbidden.join(", ")),
        ));
    }
    if layer == ConfigLayer::Task && !config.commands.is_empty() {
        return Err(invalid(file, "Task에서 검증 명령을 정의할 수 없습니다."));
    }
    // Never carry a model to another provider when the selection omits it.
    if let Some(master) = &config.master
        && master.model.is_none()
        && settings
            .get("master.provider")
            .is_none_or(|s| s.value != master.provider)
    {
        settings.remove("master.model");
    }
    let ceiling = permissions(settings.get("permissions"))?;
    let source_path = if layer == ConfigLayer::Task {
        None
    } else {
        Some(path_text(file)?.to_owned())
    };
    let mut put = |key: &str, value| {
        settings.insert(
            key.into(),
            ResolvedSetting {
                key: key.into(),
                value,
                layer,
                source_path: source_path.clone(),
            },
        );
    };

    if let Some(master) = config.master {
        if master.provider.trim().is_empty() || master.role != "master" {
            return Err(invalid(
                file,
                "master.provider 또는 master.role이 올바르지 않습니다.",
            ));
        }
        put("master.provider", json!(master.provider));
        put("master.role", json!(master.role));
        if let Some(model) = master.model {
            put("master.model", json!(model));
        }
    }
    for (name, provider) in config.providers {
        if name.trim().is_empty() {
            return Err(invalid(file, "Provider 이름이 비어 있습니다."));
        }
        let prefix = format!("providers.{name}");
        if let Some(executable) = provider.executable {
            put(&format!("{prefix}.executable"), json!(executable));
        }
        if raw["providers"][&name].get("models").is_some() {
            put(&format!("{prefix}.models"), json!(provider.models));
        }
        if let Some(listing) = provider.vscode_listing {
            // §7.6, AGENT-05: Codex cannot hide managed threads.
            if !matches!(listing.as_str(), "listed" | "hidden")
                || (name == "codex" && listing == "hidden")
            {
                return Err(invalid(
                    file,
                    format!("{prefix}.vscodeListing 값이 지원되지 않습니다."),
                ));
            }
            put(&format!("{prefix}.vscodeListing"), json!(listing));
        }
    }
    if let Some(rn) = config.rn_executable {
        put("rnExecutable", json!(rn));
    }
    if let Some(bytes) = config.artifact_max_bytes {
        put("artifactMaxBytes", json!(bytes));
    }
    // §11.1, §13.2: replace whole definitions, never splice arguments or limits.
    for (name, command) in config.commands {
        if name.trim().is_empty() || command.program.trim().is_empty() || command.timeout_secs == 0
        {
            return Err(invalid(
                file,
                format!("검증 명령이 올바르지 않습니다. {name}"),
            ));
        }
        put(&format!("commands.{name}"), json!(command));
    }
    let mut ids = BTreeSet::new();
    for profile in config.budget_profiles {
        if profile.id.trim().is_empty()
            || !ids.insert(profile.id.clone())
            || profile.run_timeout_secs == 0
            || profile.wait_timeout_secs == 0
            || profile.plan_timeout_secs == Some(0)
            || profile
                .max_cost_usd
                .is_some_and(|cost| !cost.is_finite() || cost < 0.0)
        {
            return Err(invalid(
                file,
                format!("예산 Profile이 올바르지 않습니다. {}", profile.id),
            ));
        }
        put(&format!("budgetProfiles.{}", profile.id), json!(profile));
    }

    if let Some(scope) = config.permissions {
        // Only the host can grant rights. An absent host grant means deny all.
        let bound = if layer == ConfigLayer::UserHost {
            scope
        } else {
            ceiling.intersect(&scope)
        };
        put("permissions", json!(bound));
    }
    Ok(())
}
