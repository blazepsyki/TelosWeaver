//! `setup`: wires Reason Network into every agent on this machine (MCP server, plus hooks where the agent has them).
//! `setup --remove` undoes it. See the per-change backups and diffs in the RN state directory. Also `doctor`.
//! (TelosWeaver fork: no login service; the daemon starts when a command needs it. Wiring is under `telos-rn` only:
//! an official Reason Network install's `reason-network` entries are never touched.)

use crate::{AGENT_NAME, CLI, agent, client::Link, paths, proto::*, render};
use anyhow::{Context, Result, anyhow};
use serde_json::{Map, Value, json};
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
};
use telos_schema::{InstallDecision, InstallOwner, InstalledSetting, UninstallDecision, args_digest, install_decision};

mod zcode;

/// What happened to one agent.
struct Report {
    agent: &'static str,
    lines: Vec<String>,
    notes: Vec<String>,
}

pub fn exe() -> Result<PathBuf> {
    let exe = crate::util::current_exe()?;
    // Windows reports it in full already; its canonical form (`\\?\C:\…`) is not for other programs' configs.
    if cfg!(windows) {
        return Ok(exe);
    }
    Ok(exe.canonicalize()?)
}

/// The command line agents run through a shell: `'/path/to/telos-rn' hook codex stop`. On Windows that shell is
/// PowerShell (`& 'C:\Users\Alex Smith\…\telos-rn.exe' hook codex stop`), and a path that needs no quotes also runs in
/// cmd.exe.
pub fn shell_cmd(exe: &Path, args: &str) -> String {
    let p = exe.display().to_string();
    let plain = |extra: &str| p.chars().all(|c| c.is_ascii_alphanumeric() || extra.contains(c));
    let quoted = if cfg!(windows) {
        if plain(r"\:._-") { p.clone() } else { format!("& '{}'", p.replace('\'', "''")) }
    } else if plain("/._-") {
        p.clone()
    } else {
        format!("'{}'", p.replace('\'', "'\\''"))
    };
    format!("{quoted} {args}")
}

fn home() -> PathBuf {
    paths::user_home()
}

fn codex_home() -> PathBuf {
    std::env::var_os("CODEX_HOME").map(PathBuf::from).unwrap_or_else(|| home().join(".codex"))
}

fn gemini_home() -> PathBuf {
    std::env::var_os("GEMINI_CLI_HOME").map(PathBuf::from).unwrap_or_else(|| home().join(".gemini"))
}

fn opencode_home() -> PathBuf {
    home().join(".config").join("opencode")
}

fn pi_home() -> PathBuf {
    std::env::var_os("PI_CODING_AGENT_DIR").map(PathBuf::from).unwrap_or_else(|| home().join(".pi").join("agent"))
}

// Spec §12.3, §13.1 (RN-01, CFG-03, E2E-09). Preflight one agent before
// writing any file. Only the registry in the RN state directory proves ownership.
#[derive(Default, serde::Serialize, serde::Deserialize)]
struct Registry {
    settings: Vec<InstalledSetting>,
    files: BTreeMap<String, Snapshot>,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Snapshot {
    backup: Option<String>,
    before: Option<String>,
    after: String,
}

struct Change {
    path: PathBuf,
    original: Option<String>,
    updated: Option<String>,
    backup: String,
}

struct Plan {
    dir: PathBuf,
    original_registry: Option<String>,
    registry: Registry,
    changes: Vec<Change>,
    diff: Vec<String>,
    notes: Vec<String>,
    dry: bool,
    _lock: Option<File>,
}

fn read_optional(path: &Path) -> Result<Option<String>> {
    if path.is_symlink() {
        return Err(anyhow!("심볼릭 링크는 변경하지 않습니다. {}", path.display()));
    }
    match fs::read_to_string(path) {
        Ok(s) => Ok(Some(s)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| path.display().to_string()),
    }
}

fn digest(text: &str) -> String {
    args_digest(&Value::String(text.into()))
}

fn private_file(path: &Path, text: &str) -> Result<()> {
    let mut file = OpenOptions::new().write(true).create_new(true).open(path)?;
    crate::private::protect(path)?;
    file.write_all(text.as_bytes())?;
    file.sync_all()?;
    Ok(())
}

fn replace(path: &Path, expected: Option<&str>, next: Option<&str>) -> Result<()> {
    let tmp = path.with_file_name(format!(".telos-rn-{}.tmp", ulid::Ulid::generate()));
    let publish = || -> Result<()> {
        if let Some(text) = next {
            fs::create_dir_all(path.parent().context("missing parent")?)?;
            private_file(&tmp, text)?;
        }
        if read_optional(path)?.as_deref() != expected {
            return Err(anyhow!("변경 중 파일이 수정되었습니다. {}", path.display()));
        }
        if next.is_some() {
            fs::rename(&tmp, path)?;
        } else {
            fs::remove_file(path)?;
        }
        Ok(())
    };
    let result = publish();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}

impl Plan {
    fn open(dir: PathBuf, dry: bool) -> Result<Self> {
        let lock = if dry {
            None
        } else {
            fs::create_dir_all(&dir)?;
            let file =
                OpenOptions::new().read(true).write(true).create(true).truncate(false).open(dir.join("setup.lock"))?;
            file.lock()?;
            Some(file)
        };
        let original_registry = read_optional(&dir.join("setup.json"))?;
        let registry: Registry = match &original_registry {
            Some(text) => serde_json::from_str(text)?,
            None => Registry::default(),
        };
        let mut seen = std::collections::HashSet::new();
        for setting in &registry.settings {
            anyhow::ensure!(seen.insert((&setting.target_file, &setting.key_path)), "중복된 설치 기록이 있습니다.");
        }
        Ok(Self { dir, original_registry, registry, changes: vec![], diff: vec![], notes: vec![], dry, _lock: lock })
    }

    fn edit(
        &mut self,
        path: &Path,
        remove: bool,
        update: impl FnOnce(&mut Edit<'_>, Option<&str>) -> Result<Option<String>>,
    ) -> Result<bool> {
        let path = std::path::absolute(path)?;
        let target = path.to_str().context("non-UTF-8 config path")?;
        let original = read_optional(&path)?;
        let start = self.diff.len();
        let mut edit = Edit { plan: self, target, remove };
        let mut updated = update(&mut edit, original.as_deref())?;
        if self.diff.len() == start {
            return Ok(false);
        }
        let backup = format!("{}.bak-telos-rn", ulid::Ulid::generate());
        let tracked = self.registry.settings.iter().any(|s| s.target_file == target);
        if remove && !tracked {
            // Only an exact post-install image may use its exact pre-image.
            // Any intervening change uses the key-level edit above.
            if let Some(snapshot) = self.registry.files.remove(target)
                && original.as_deref().map(digest).as_ref() == Some(&snapshot.after)
            {
                updated = match snapshot.backup {
                    None if snapshot.before.is_none() => None,
                    Some(name) if Path::new(&name).file_name() == Some(name.as_ref()) => {
                        let text = read_optional(&self.dir.join(name))?.context("설정 백업이 없습니다.")?;
                        anyhow::ensure!(Some(digest(&text)) == snapshot.before, "설정 백업의 Digest가 다릅니다.");
                        Some(text)
                    }
                    _ => return Err(anyhow!("설정 백업 기록이 올바르지 않습니다.")),
                };
            }
        } else if !remove && let Some(body) = &updated {
            self.registry.files.entry(target.to_owned()).or_insert_with(|| Snapshot {
                backup: original.as_ref().map(|_| backup.clone()),
                before: original.as_deref().map(digest),
                after: digest(body),
            });
        }
        if original == updated {
            return Ok(false);
        }
        self.changes.push(Change { path, original, updated, backup });
        Ok(true)
    }

    fn commit(self, report: &mut Report) -> Result<()> {
        report.notes.extend(self.notes);
        if self.diff.is_empty() {
            return Ok(());
        }
        report.lines.extend(self.diff.iter().cloned());
        if self.dry {
            return Ok(());
        }
        let registry = self.dir.join("setup.json");
        let new = serde_json::to_string_pretty(&self.registry)?;
        let mut diff = self.diff.join("\n");
        for c in &self.changes {
            if let Some(text) = &c.original {
                private_file(&self.dir.join(&c.backup), text)?;
                diff.push_str(&format!("\n{} -> {}", c.path.display(), c.backup));
            }
        }
        let log = self.dir.join(format!("{}.diff", ulid::Ulid::generate()));
        private_file(&log, &diff)?;
        let mut published = 0;
        let result = (|| {
            for c in &self.changes {
                replace(&c.path, c.original.as_deref(), c.updated.as_deref())?;
                published += 1;
            }
            replace(&registry, self.original_registry.as_deref(), Some(&new))
        })();
        if let Err(error) = result {
            for c in self.changes[..published].iter().rev() {
                replace(&c.path, c.updated.as_deref(), c.original.as_deref())
                    .with_context(|| format!("복구를 확인해 주십시오. {} ({error})", log.display()))?;
            }
            return Err(error);
        }
        report.lines.push(format!("변경 기록 {}", log.display()));
        Ok(())
    }
}

struct Edit<'a> {
    plan: &'a mut Plan,
    target: &'a str,
    remove: bool,
}

impl Edit<'_> {
    fn record(&self, key: &str) -> Option<&InstalledSetting> {
        self.plan.registry.settings.iter().find(|s| s.target_file == self.target && s.key_path == key)
    }

    fn change(&mut self, key: &str, current: Option<&Value>, wanted: &Value) -> Result<bool> {
        let now = current.map(args_digest);
        let digest = args_digest(wanted);
        let target = self.target;
        let conflict = || anyhow!("설정 충돌로 기존 값을 보존했습니다. {target} {key}");
        let record = self.record(key);
        if record.is_some_and(|s| s.owner != InstallOwner::RnFork) {
            return Err(conflict());
        }
        if self.remove {
            let Some(record) = record else { return Ok(false) };
            let decision = record.uninstall_decision(now.as_deref());
            if decision == UninstallDecision::KeepUserModified {
                self.plan.notes.push(conflict().to_string());
                return Ok(false);
            }
            self.plan.diff.push(format!("- {target} {key} {}", record.installed_digest));
            self.plan.registry.settings.retain(|s| s.target_file != target || s.key_path != key);
            return Ok(decision == UninstallDecision::Remove);
        }
        match install_decision(now.as_deref(), &digest) {
            InstallDecision::AlreadyInstalled if record.is_some_and(|s| s.installed_digest == digest) => Ok(false),
            InstallDecision::Write if record.is_none() => {
                self.plan.diff.push(format!("+ {target} {key} {digest}"));
                self.plan.registry.settings.push(InstalledSetting {
                    owner: InstallOwner::RnFork,
                    target_file: target.into(),
                    key_path: key.into(),
                    installed_digest: digest,
                    installed_at: crate::telos::rfc3339(crate::util::now_ms()),
                });
                Ok(true)
            }
            _ => Err(conflict()),
        }
    }

    fn server(&mut self, servers: &mut Map<String, Value>, key: &str, value: Value) -> Result<()> {
        if self.change(key, servers.get(AGENT_NAME), &value)? {
            if self.remove {
                servers.remove(AGENT_NAME);
            } else {
                servers.insert(AGENT_NAME.into(), value);
            }
        }
        Ok(())
    }

    // Group identity is independent of position. Never delete a group by a
    // command substring, nor choose between duplicates after a user edit.
    fn member(
        &mut self,
        key: &str,
        list: &mut Vec<Value>,
        wanted: Value,
        collides: impl Fn(&Value) -> bool,
    ) -> Result<()> {
        let record = self.record(key);
        let mut candidates = list.iter().enumerate().filter(|(_, v)| {
            **v == wanted || record.is_some_and(|s| args_digest(v) == s.installed_digest) || collides(v)
        });
        let first = candidates.next();
        if candidates.next().is_some() {
            if self.remove {
                self.plan.notes.push(format!("중복된 설정을 보존했습니다. {} {key}", self.target));
                return Ok(());
            }
            return Err(anyhow!("중복된 설정을 보존했습니다. {} {key}", self.target));
        }
        if first.is_none() && record.is_some() && !list.is_empty() {
            if self.remove {
                self.plan.notes.push(format!("수정된 항목을 보존했습니다. {} {key}", self.target));
                return Ok(());
            }
            return Err(anyhow!("설정 충돌입니다. {} {key}", self.target));
        }
        if self.change(key, first.map(|(_, v)| v), &wanted)? {
            if let Some((index, _)) = first {
                list.remove(index);
            } else {
                list.push(wanted);
            }
        }
        Ok(())
    }
}

fn obj(v: &mut Value) -> Result<&mut Map<String, Value>> {
    v.as_object_mut().context("JSON 객체가 필요합니다.")
}

fn read_json(path: &Path) -> Result<Value> {
    parse_json(read_optional(path)?.as_deref())
}

fn parse_json(text: Option<&str>) -> Result<Value> {
    match text {
        Some(s) if !s.trim().is_empty() => Ok(serde_json::from_str(s)?),
        _ => Ok(json!({})),
    }
}

fn json_edit(
    plan: &mut Plan,
    path: &Path,
    remove: bool,
    update: impl FnOnce(&mut Edit<'_>, &mut Map<String, Value>) -> Result<()>,
) -> Result<bool> {
    plan.edit(path, remove, |edit, original| {
        let mut v = parse_json(original)?;
        let start = edit.plan.diff.len();
        update(edit, obj(&mut v)?)?;
        if edit.plan.diff.len() == start || original.is_none() && remove {
            return Ok(original.map(str::to_owned));
        }
        Ok(Some(serde_json::to_string_pretty(&v)? + "\n"))
    })
}

fn json_server(edit: &mut Edit<'_>, root: &mut Map<String, Value>, name: &str, value: Value) -> Result<()> {
    let key = format!("{name}.{AGENT_NAME}");
    if edit.remove && !root.contains_key(name) {
        edit.change(&key, None, &value)?;
        return Ok(());
    }
    edit.server(obj(root.entry(name).or_insert_with(|| json!({})))?, &key, value)
}

fn hooks(edit: &mut Edit<'_>, root: &mut Map<String, Value>, agent: &str, groups: Vec<(&str, Value)>) -> Result<()> {
    let marker = format!(" hook {agent} ");
    let ours = |v: &Value| {
        let command = v.get("command").and_then(Value::as_str).unwrap_or("");
        command.split_once(&marker).is_some_and(|(exe, _)| {
            let bin = exe.trim_matches(['\'', '"']).rsplit(['/', '\\']).next().unwrap_or("");
            bin.eq_ignore_ascii_case(AGENT_NAME) || bin.eq_ignore_ascii_case("telos-rn.exe")
        })
    };
    let had_hooks = root.contains_key("hooks");
    let hooks = obj(root.entry("hooks").or_insert_with(|| json!({})))?;
    for (event, group) in groups {
        let key = format!("hooks.{event}.{AGENT_NAME}");
        let existed = hooks.contains_key(event);
        let arr = hooks.entry(event).or_insert_with(|| json!([])).as_array_mut().context("Hook 배열이 필요합니다.")?;
        let len = arr.len();
        edit.member(&key, arr, group, |g| {
            ours(g) || g.get("hooks").and_then(Value::as_array).is_some_and(|a| a.iter().any(ours))
        })?;
        if arr.is_empty() && (!existed || len > 0) {
            hooks.remove(event);
        }
    }
    if hooks.is_empty() && !had_hooks {
        root.remove("hooks");
    }
    Ok(())
}

fn standalone(plan: &mut Plan, path: &Path, remove: bool, code: &str) -> Result<bool> {
    plan.edit(path, remove, |edit, old| {
        if edit.change("$file", old.map(|s| json!(s)).as_ref(), &json!(code))? {
            return Ok((!remove).then(|| code.to_owned()));
        }
        Ok(old.map(str::to_owned))
    })
}

fn changed(path: &Path, did: bool) -> String {
    let p = crate::util::tilde(&path.display().to_string());
    if did { format!("변경 대상 {p}") } else { format!("변경 없음 {p}") }
}

// ---- Claude Code ----

// A human-readable "mcp get" result does not prove ownership. Edit the
// user-scope registration itself so it has the same backup and digest checks.
fn claude_config() -> PathBuf {
    if std::env::var_os("CLAUDE_CONFIG_DIR").is_some() {
        paths::claude_dir().join(".claude.json")
    } else {
        home().join(".claude.json")
    }
}

fn claude(exe: &Path, remove: bool, plan: &mut Plan) -> Result<Option<Report>> {
    let mut r = Report { agent: "Claude Code", lines: vec![], notes: vec![] };
    let path = claude_config();
    let did = json_edit(plan, &path, remove, |edit, root| {
        json_server(edit, root, "mcpServers", json!({"type":"stdio", "command":exe, "args":["mcp"]}))
    })?;
    r.lines.push(changed(&path, did));
    let path = paths::claude_dir().join("settings.json");
    let did = json_edit(plan, &path, remove, |edit, root| {
        let perms = obj(root.entry("permissions").or_insert_with(|| json!({})))?;
        let allow = perms.entry("allow").or_insert_with(|| json!([])).as_array_mut().context("permissions.allow")?;
        let rule = format!("mcp__{AGENT_NAME}__ask_user");
        edit.member("permissions.allow.telos-rn", allow, json!(rule), |v| v == &rule)?;
        if allow.is_empty() {
            perms.remove("allow");
        }
        if perms.is_empty() {
            root.remove("permissions");
        }
        Ok(())
    })?;
    r.lines.push(changed(&path, did));
    Ok(Some(r))
}

// ---- Codex and Grok CLI ----

fn grok_home() -> PathBuf {
    std::env::var_os("GROK_HOME").filter(|h| !h.is_empty()).map(PathBuf::from).unwrap_or_else(|| home().join(".grok"))
}

fn codex(exe: &Path, remove: bool, plan: &mut Plan) -> Result<Option<Report>> {
    toml_agent(exe, remove, plan, "codex", codex_home())
}

fn grok(exe: &Path, remove: bool, plan: &mut Plan) -> Result<Option<Report>> {
    toml_agent(exe, remove, plan, "grok", grok_home())
}

fn toml_agent(exe: &Path, remove: bool, plan: &mut Plan, agent: &str, dir: PathBuf) -> Result<Option<Report>> {
    let codex = agent == "codex";
    let mut r = Report { agent: if codex { "Codex" } else { "Grok CLI" }, lines: vec![], notes: vec![] };
    let cfg_path = dir.join("config.toml");
    let did = plan.edit(&cfg_path, remove, |edit, old| {
        let text = old.unwrap_or_default();
        let mut doc: toml_edit::DocumentMut =
            text.parse().with_context(|| format!("parsing {}", cfg_path.display()))?;
        let key = "mcp_servers.telos-rn";
        let current: Value = toml::from_str(text)?;
        let mut server = toml_edit::Table::new();
        server["command"] = toml_edit::value(exe.display().to_string());
        server["args"] = toml_edit::value(toml_edit::Array::from_iter(["mcp"]));
        let mut env = toml_edit::InlineTable::new();
        env.insert("TELOS_RN_AGENT", agent.into());
        if let Ok(h) = paths::env_var("HOME") {
            env.insert("TELOS_RN_HOME", h.into());
        }
        server["env"] = toml_edit::value(env);
        server["tool_timeout_sec"] = toml_edit::value(660);
        if codex {
            server["default_tools_approval_mode"] = toml_edit::value("approve");
        } else {
            server["enabled"] = toml_edit::value(true);
        }
        let value: Value = toml::from_str(&server.to_string())?;
        let existing = current.get("mcp_servers").map(|v| v.as_object().context("mcp_servers")).transpose()?;
        if edit.change(key, existing.and_then(|v| v.get(AGENT_NAME)), &value)? {
            let servers = doc
                .entry("mcp_servers")
                .or_insert_with(|| {
                    let mut t = toml_edit::Table::new();
                    t.set_implicit(true);
                    toml_edit::Item::Table(t)
                })
                .as_table_mut()
                .context("mcp_servers table")?;
            if remove {
                servers.remove(AGENT_NAME);
            } else {
                servers.insert(AGENT_NAME, toml_edit::Item::Table(server));
            }
        }
        if !codex {
            let rule = format!("MCPTool({AGENT_NAME}__*)");
            let count = current
                .pointer("/permission/allow")
                .and_then(Value::as_array)
                .map_or(0, |a| a.iter().filter(|v| **v == rule).count());
            anyhow::ensure!(count <= 1, "중복된 Grok 권한을 보존했습니다.");
            let wanted = json!(rule);
            if edit.change("permission.allow.telos-rn", (count == 1).then_some(&wanted), &wanted)? {
                grok_allow(&mut doc, remove)?;
            }
        }
        if remove && old.is_none() {
            return Ok(None);
        }
        let body = doc.to_string();
        let _: Value = toml::from_str(&body)?;
        Ok(Some(body))
    })?;
    r.lines.push(changed(&cfg_path, did));
    let hooks_path = if codex { dir.join("hooks.json") } else { dir.join(format!("hooks/{AGENT_NAME}.json")) };
    let group = |event: &str, matcher: bool, timeout: u64| {
        let mut g = json!({ "hooks": [{ "type": "command", "command": shell_cmd(exe, &format!("hook {agent} {event}")), "timeout": timeout }] });
        if matcher {
            g["matcher"] = json!("*");
        }
        g
    };
    let groups = vec![
        ("SessionStart", group("session-start", codex, 10)),
        ("UserPromptSubmit", group("user-prompt-submit", false, 10)),
        ("PostToolUse", group("post-tool-use", true, 10)),
        ("Stop", group("stop", false, 10)),
        ("SessionEnd", group("session-end", false, 3)),
    ];
    let did = json_edit(plan, &hooks_path, remove, |edit, root| hooks(edit, root, agent, groups))?;
    r.lines.push(changed(&hooks_path, did));
    if did && !remove && codex {
        r.notes.push("Codex에서 Hook을 승인하기 전에 등록된 명령을 확인해 주십시오.".into());
    }
    Ok(Some(r))
}

fn grok_allow(doc: &mut toml_edit::DocumentMut, remove: bool) -> Result<()> {
    let rule = format!("MCPTool({AGENT_NAME}__*)");
    let permission = doc.entry("permission").or_insert(toml_edit::table()).as_table_mut().context("permission")?;
    let array = permission
        .entry("allow")
        .or_insert(toml_edit::value(toml_edit::Array::new()))
        .as_array_mut()
        .context("permission.allow")?;
    if remove {
        array.retain(|v| v.as_str() != Some(rule.as_str()));
        if array.is_empty() {
            permission.remove("allow");
        }
        if permission.is_empty() {
            doc.remove("permission");
        }
    } else if !array.iter().any(|v| v.as_str() == Some(rule.as_str())) {
        array.push(rule);
    }
    Ok(())
}

// ---- Cursor ----

fn cursor(exe: &Path, remove: bool, plan: &mut Plan) -> Result<Option<Report>> {
    let dir = home().join(".cursor");
    if !dir.exists() && agent::find_bin("cursor-agent").is_none() {
        return Ok(None);
    }
    let mut r = Report { agent: "Cursor", lines: Vec::new(), notes: Vec::new() };
    let mcp_path = dir.join("mcp.json");
    let did = json_edit(plan, &mcp_path, remove, |edit, root| {
        json_server(
            edit,
            root,
            "mcpServers",
            json!({ "type": "stdio", "command": exe.display().to_string(), "args": ["mcp"], "env": { "TELOS_RN_AGENT": "cursor" } }),
        )
    })?;
    r.lines.push(changed(&mcp_path, did));

    let hooks_path = dir.join("hooks.json");
    let entry = |event: &str| json!({ "command": shell_cmd(exe, &format!("hook cursor {event}")), "timeout": 10 });
    let mut ours = vec![
        ("sessionStart", entry("session-start")),
        ("beforeSubmitPrompt", entry("user-prompt-submit")),
        ("postToolUse", entry("post-tool-use")),
        ("stop", entry("stop")),
        ("sessionEnd", entry("session-end")),
    ];
    ours[2].1["matcher"] = json!("*");
    let did = json_edit(plan, &hooks_path, remove, |edit, root| {
        if !remove {
            root.entry("version").or_insert(json!(1));
        }
        hooks(edit, root, "cursor", ours)
    })?;
    r.lines.push(changed(&hooks_path, did));
    Ok(Some(r))
}

// ---- Gemini CLI ----

fn gemini(exe: &Path, remove: bool, plan: &mut Plan) -> Result<Option<Report>> {
    let dir = gemini_home();
    if !dir.exists() && agent::find_bin("gemini").is_none() {
        return Ok(None);
    }
    let mut r = Report { agent: "Gemini CLI", lines: Vec::new(), notes: Vec::new() };
    let path = dir.join("settings.json");
    let group = |event: &str, timeout: u64| json!({ "matcher": "*", "hooks": [{ "type": "command", "name": format!("{AGENT_NAME}-{event}"), "command": shell_cmd(exe, &format!("hook gemini {event}")), "timeout": timeout }] });
    let groups = vec![
        ("SessionStart", group("session-start", 10000)),
        ("BeforeAgent", group("user-prompt-submit", 10000)),
        ("AfterTool", group("post-tool-use", 10000)),
        ("AfterAgent", group("stop", 10000)),
        ("SessionEnd", group("session-end", 5000)),
    ];
    let did = json_edit(plan, &path, remove, |edit, root| {
        json_server(
            edit,
            root,
            "mcpServers",
            json!({ "command": exe.display().to_string(), "args": ["mcp"], "env": { "TELOS_RN_AGENT": "gemini" }, "timeout": 660000, "trust": true }),
        )?;
        hooks(edit, root, "gemini", groups)
    })?;
    r.lines.push(changed(&path, did));
    if did && !remove {
        r.notes.push("Gemini CLI only runs Reason Network in trusted folders (`/permissions trust`).".into());
    }
    Ok(Some(r))
}

// ---- GitHub Copilot CLI ----

fn copilot(exe: &Path, remove: bool, plan: &mut Plan) -> Result<Option<Report>> {
    let dir = home().join(".copilot");
    if !dir.exists() && agent::find_bin("copilot").is_none() {
        return Ok(None);
    }
    let mut r = Report { agent: "Copilot CLI", lines: Vec::new(), notes: Vec::new() };
    let mcp_path = dir.join("mcp-config.json");
    let did = json_edit(plan, &mcp_path, remove, |edit, root| {
        json_server(
            edit,
            root,
            "mcpServers",
            json!({ "type": "local", "command": exe.display().to_string(), "args": ["mcp"], "env": { "TELOS_RN_AGENT": "copilot" }, "tools": ["*"], "timeout": 660000 }),
        )
    })?;
    r.lines.push(changed(&mcp_path, did));

    let hooks_path = dir.join("hooks").join(format!("{AGENT_NAME}.json"));
    let shell = if cfg!(windows) { "powershell" } else { "bash" };
    let entry = |event: &str| json!([{ "type": "command", shell: shell_cmd(exe, &format!("hook copilot {event}")), "timeoutSec": 10 }]);
    let v = json!({ "version": 1, "hooks": {
        "sessionStart": entry("session-start"),
        "userPromptSubmitted": entry("user-prompt-submit"),
        "postToolUse": entry("post-tool-use"),
        "agentStop": entry("stop"),
        "sessionEnd": entry("session-end"),
    }});
    r.lines.push(changed(
        &hooks_path,
        standalone(plan, &hooks_path, remove, &(serde_json::to_string_pretty(&v)? + "\n"))?,
    ));
    Ok(Some(r))
}

// ---- opencode ----

fn opencode(exe: &Path, remove: bool, plan: &mut Plan) -> Result<Option<Report>> {
    let dir = opencode_home();
    if !dir.exists() && agent::find_bin("opencode").is_none() {
        return Ok(None);
    }
    let mut r = Report { agent: "opencode", lines: Vec::new(), notes: Vec::new() };
    let path = dir.join("opencode.json");
    if dir.join("opencode.jsonc").exists() && !path.exists() {
        r.notes.push(format!(
            "opencode: you use opencode.jsonc, which Reason Network doesn't edit. Add under \"mcp\": \"{AGENT_NAME}\": {{\"type\": \"local\", \"command\": [\"{}\", \"mcp\"], \"environment\": {{\"TELOS_RN_AGENT\": \"opencode\"}}}}",
            exe.display()
        ));
    } else {
        let did = json_edit(plan, &path, remove, |edit, root| {
            json_server(
                edit,
                root,
                "mcp",
                json!({ "type": "local", "command": [exe.display().to_string(), "mcp"], "environment": { "TELOS_RN_AGENT": "opencode" }, "enabled": true }),
            )
        })?;
        r.lines.push(changed(&path, did));
    }
    let plugin = dir.join("plugins").join(format!("{AGENT_NAME}.ts"));
    let code = include_str!("opencode-plugin.ts")
        .replace("__ENGINE_EXE__", &exe.display().to_string().replace('\\', "\\\\").replace('"', "\\\""));
    r.lines.push(changed(&plugin, standalone(plan, &plugin, remove, &code)?));
    Ok(Some(r))
}

// ---- pi ----

/// One extension does it all: it adds Reason Network's MCP server to each session (deferred, so the tools stay out of
/// the model's context until it looks for them) and delivers messages.
fn pi(exe: &Path, remove: bool, plan: &mut Plan) -> Result<Option<Report>> {
    if !pi_home().exists() && agent::find_bin("pi").is_none() {
        return Ok(None);
    }
    let mut r = Report { agent: "pi", lines: Vec::new(), notes: Vec::new() };
    let ext = pi_home().join("extensions").join(format!("{AGENT_NAME}.ts"));
    let code = include_str!("pi-extension.ts")
        .replace("__ENGINE_EXE__", &exe.display().to_string().replace('\\', "\\\\").replace('"', "\\\""));
    r.lines.push(changed(&ext, standalone(plan, &ext, remove, &code)?));
    Ok(Some(r))
}

// ---- DeepSeek Harness (dsh) ----

const DSH_BEGIN: &str = "# === telos-rn MCP BEGIN ===";
const DSH_END: &str = "# === telos-rn MCP END ===";

fn dsh_home() -> PathBuf {
    // dsh takes a blank `DSH_HOME` for unset, spaces included.
    std::env::var_os("DSH_HOME")
        .filter(|h| !h.to_string_lossy().trim().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home().join(".dsh"))
}

/// dsh applies this file on top of every profile, those made later too.
fn dsh_patch() -> PathBuf {
    dsh_home().join("cordis.patch.yml")
}

/// The binary's path as the block writes it: a YAML single-quoted string doubles its quotes.
fn dsh_command(exe: &Path) -> String {
    exe.display().to_string().replace('\'', "''")
}

/// Our MCP server as an entry of dsh's MCP client plugin. Tool calls get as long as `check_inbox(wait_secs)` may wait
/// (dsh gives them one minute otherwise).
fn dsh_block(exe: &Path) -> String {
    let command = dsh_command(exe);
    format!(
        "{DSH_BEGIN}\n- insert:\n    - id: mcp-{AGENT_NAME}\n      name: '@deepseek-ai/dsh-mcp-client'\n      config:\n        \
         serverName: {AGENT_NAME}\n        transport: stdio\n        command: '{command}'\n        args:\n          - mcp\n        \
         env:\n          TELOS_RN_AGENT: dsh\n        toolCallTimeoutMs: 660000\n{DSH_END}\n"
    )
}

fn dsh_wired(text: &str, exe: &Path) -> bool {
    dsh_has_server(text) && contains(&dsh_entries(text).join("\n"), &dsh_command(exe))
}

/// The lines of a patch file that are neither blank nor comments.
fn dsh_entries(text: &str) -> Vec<&str> {
    text.lines().filter(|l| !l.trim().is_empty() && !l.trim_start().starts_with('#')).collect()
}

/// Whether an entry of the file (not a comment) names an MCP server `telos-rn`, quoted or not.
fn dsh_has_server(text: &str) -> bool {
    dsh_entries(text).iter().any(|l| {
        let line = l.trim_start().trim_start_matches("- ").trim_start();
        line.strip_prefix("serverName:").is_some_and(|name| {
            name.split(" #").next().unwrap_or_default().trim().trim_matches(['\'', '"']) == AGENT_NAME
        })
    })
}

/// A patch file's text with `block` in it (in place of the one it has), or without ours when `remove`. `None`: nothing
/// to change. dsh wants a top-level list (`- …` from the first column), so a file that is anything else is left
/// alone, as is one with a server of that name the user wrote; both come back as an error saying so.
fn dsh_patch_text(text: &str, block: &str, remove: bool) -> Result<Option<String>> {
    let eol = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let block = block.replace('\n', eol);
    let marked = text.find(DSH_BEGIN).and_then(|b| {
        let e = b + text[b..].find(DSH_END)? + DSH_END.len();
        let e = e + text[e..].chars().take_while(|c| matches!(c, '\r' | '\n')).take(eol.len()).count();
        Some((b, e))
    });
    let new = match marked {
        Some((b, e)) if remove => {
            let before =
                text[..b].strip_suffix(&format!("{eol}{eol}")).map_or(&text[..b], |s| &text[..s.len() + eol.len()]);
            let rest = format!("{before}{}", &text[e..]);
            if dsh_entries(&rest).is_empty() {
                // Nothing but comments is not a list: dsh refuses to start on it.
                let gap = if rest.is_empty() || rest.ends_with('\n') { "" } else { eol };
                format!("{rest}{gap}[]{eol}")
            } else {
                rest
            }
        }
        Some((b, e)) => format!("{}{block}{}", &text[..b], &text[e..]),
        None if remove => return Ok(None),
        None => {
            if dsh_has_server(text) {
                return Err(anyhow!("it already has a {AGENT_NAME} MCP server of your own; left as is"));
            }
            let entries = dsh_entries(text);
            match entries.first().copied() {
                None => format!("{text}{}{block}", if text.is_empty() || text.ends_with('\n') { "" } else { eol }),
                Some(first) if first.trim_end() == "[]" && entries.len() == 1 => {
                    let rest: Vec<&str> = text.lines().filter(|l| l.trim_end() != "[]").collect();
                    // A file that was only the list becomes our block, with no blank line above it.
                    if rest.is_empty() { block } else { format!("{}{eol}{block}", rest.join(eol)) }
                }
                Some(first) if first.starts_with("- ") => {
                    let gap = if text.ends_with('\n') { eol.to_string() } else { format!("{eol}{eol}") };
                    format!("{text}{gap}{block}")
                }
                Some(_) => {
                    return Err(anyhow!(
                        "it isn't a top-level list of patch entries (`- …` from the first column); add the {AGENT_NAME} MCP entry yourself"
                    ));
                }
            }
        }
    };
    Ok((new != text).then_some(new))
}

fn dsh(exe: &Path, remove: bool, plan: &mut Plan) -> Result<Option<Report>> {
    if !dsh_home().exists() && agent::find_bin("dsh").is_none() {
        return Ok(None);
    }
    let mut r = Report { agent: "DeepSeek Harness", lines: Vec::new(), notes: Vec::new() };
    let path = dsh_patch();
    let did = plan.edit(&path, remove, |edit, old| {
        let text = old.unwrap_or_default();
        let block = dsh_block(exe);
        let current = if let Some((_, tail)) = text.split_once(DSH_BEGIN) {
            let (body, _) = tail.split_once(DSH_END).context("incomplete MCP block")?;
            anyhow::ensure!(
                text.matches(DSH_BEGIN).count() == 1 && text.matches(DSH_END).count() == 1,
                "duplicate MCP block"
            );
            Some(json!(format!("{DSH_BEGIN}{body}{DSH_END}").replace("\r\n", "\n")))
        } else {
            None
        };
        if edit.change("mcp.telos-rn", current.as_ref(), &json!(block.trim_end()))? {
            dsh_patch_text(text, &block, remove)
        } else {
            Ok(old.map(str::to_owned))
        }
    })?;
    r.lines.push(changed(&path, did));
    Ok(Some(r))
}

type AgentFn = fn(&Path, bool, &mut Plan) -> Result<Option<Report>>;

struct Agent {
    id: &'static str,
    name: &'static str,
    /// How quickly it sees messages, and anything to know.
    hint: &'static str,
    installed: fn() -> bool,
    wired: fn(&Path) -> bool,
    apply: AgentFn,
}

/// Whether `text` holds `needle`. Windows paths are the same whatever their case (`D:\Program Files` is
/// `D:\program files`), and the case a program is started with depends on how it was found.
fn contains(text: &str, needle: &str) -> bool {
    if cfg!(windows) { text.to_lowercase().contains(&needle.to_lowercase()) } else { text.contains(needle) }
}

fn has(path: PathBuf, needle: &str) -> bool {
    std::fs::read_to_string(path).is_ok_and(|s| contains(&s, needle))
}

/// Our path as a JSON config has it (with Windows' backslashes escaped).
fn me(exe: &Path) -> String {
    let s = json!(exe.display().to_string()).to_string();
    s[1..s.len() - 1].to_string()
}

const AGENTS: [Agent; 10] = [
    Agent {
        id: "claude",
        name: "Claude Code",
        hint: "messages arrive instantly",
        installed: || agent::find_bin("claude").is_some() || claude_config().exists(),
        wired: |exe| has(claude_config(), &me(exe)),
        apply: claude,
    },
    Agent {
        id: "codex",
        name: "Codex",
        hint: "instant; asks once to trust the hooks",
        installed: || agent::find_bin("codex").is_some() || codex_home().exists(),
        // TOML keeps a Windows path as it is ('C:\…').
        wired: |exe| {
            has(codex_home().join("config.toml"), &exe.display().to_string())
                && has(codex_home().join("hooks.json"), "hook codex")
        },
        apply: codex,
    },
    Agent {
        id: "grok",
        name: "Grok CLI",
        hint: "at its next step or end of turn",
        installed: || agent::find_bin("grok").is_some() || grok_home().exists(),
        wired: |exe| {
            has(grok_home().join("config.toml"), &exe.display().to_string())
                && has(grok_home().join(format!("hooks/{AGENT_NAME}.json")), "hook grok")
        },
        apply: grok,
    },
    Agent {
        id: "cursor",
        name: "Cursor",
        hint: "sees messages at its next step",
        installed: || home().join(".cursor").exists() || agent::find_bin("cursor-agent").is_some(),
        wired: |exe| has(home().join(".cursor/mcp.json"), &me(exe)),
        apply: cursor,
    },
    Agent {
        id: "zcode",
        name: "ZCode Desktop",
        hint: "sees messages when it checks its inbox; reload MCP after setup",
        installed: zcode::installed,
        wired: zcode::wired,
        apply: zcode::apply,
    },
    Agent {
        id: "gemini",
        name: "Gemini CLI",
        hint: "at its next step; trusted folders only",
        installed: || gemini_home().exists() || agent::find_bin("gemini").is_some(),
        wired: |exe| has(gemini_home().join("settings.json"), &me(exe)),
        apply: gemini,
    },
    Agent {
        id: "copilot",
        name: "Copilot CLI",
        hint: "sees messages at its next step",
        installed: || home().join(".copilot").exists() || agent::find_bin("copilot").is_some(),
        wired: |exe| has(home().join(".copilot/mcp-config.json"), &me(exe)),
        apply: copilot,
    },
    Agent {
        id: "opencode",
        name: "opencode",
        hint: "messages arrive within seconds",
        installed: || opencode_home().exists() || agent::find_bin("opencode").is_some(),
        wired: |_| opencode_home().join(format!("plugins/{AGENT_NAME}.ts")).exists(),
        apply: opencode,
    },
    Agent {
        id: "pi",
        name: "pi",
        hint: "messages arrive within seconds",
        installed: || pi_home().exists() || agent::find_bin("pi").is_some(),
        wired: |_| pi_home().join(format!("extensions/{AGENT_NAME}.ts")).exists(),
        apply: pi,
    },
    Agent {
        id: "dsh",
        name: "DeepSeek Harness",
        hint: "sees messages when it checks its inbox",
        installed: || dsh_home().exists() || agent::find_bin("dsh").is_some(),
        wired: |exe| std::fs::read_to_string(dsh_patch()).is_ok_and(|t| dsh_wired(&t, exe)),
        apply: dsh,
    },
];

/// An agent found on this machine.
pub struct Found {
    pub id: &'static str,
    pub name: &'static str,
    pub hint: &'static str,
    pub wired: bool,
}

pub fn detect(exe: &Path) -> Vec<Found> {
    AGENTS
        .iter()
        .filter(|a| (a.installed)())
        .map(|a| Found { id: a.id, name: a.name, hint: a.hint, wired: (a.wired)(exe) })
        .collect()
}

/// What `apply` did: a line per agent, and things the user should know.
#[derive(Default)]
pub struct Applied {
    pub lines: Vec<String>,
    pub notes: Vec<String>,
    /// The agents set up (or removed) without trouble.
    failed: bool,
    pub agents: Vec<&'static str>,
}

/// Wires Reason Network into the `install` agents and out of the `remove` ones.
pub fn apply(exe: &Path, install: &[&str], remove: &[&str], dry: bool) -> Applied {
    let mut out = Applied::default();
    for a in &AGENTS {
        let removing = remove.contains(&a.id);
        if !removing && !install.contains(&a.id) {
            continue;
        }
        let result = (|| -> Result<Option<Report>> {
            let mut plan = Plan::open(paths::home().join("setup"), dry)?;
            let Some(mut report) = (a.apply)(exe, removing, &mut plan)? else { return Ok(None) };
            plan.commit(&mut report)?;
            Ok(Some(report))
        })();
        match result {
            Ok(Some(r)) => {
                out.lines.push(format!("{}: {}", r.agent, r.lines.join("; ")));
                out.notes.extend(r.notes);
                out.agents.push(a.name);
            }
            Ok(None) => {}
            Err(e) => {
                out.failed = true;
                out.lines.push(format!("{} 설정을 건너뛰었습니다. {e:#}", a.name));
                out.notes.push(format!("{} 설정을 완료하지 못했습니다. {e:#}", a.name));
            }
        }
    }
    out
}

/// Non-interactive setup: every agent found (or, with `remove`, every agent wired).
pub fn run(dry: bool, remove: bool) -> Result<()> {
    let exe = exe()?;
    let found = detect(&exe);
    let verb = if dry {
        "설정 변경 미리 보기"
    } else if remove {
        "telos-rn 설정 제거"
    } else {
        "telos-rn 설정 설치"
    };
    println!("{verb} ({}):", crate::util::tilde(&exe.display().to_string()));
    if found.is_empty() && !remove {
        println!(
            "  no supported agents found (Claude Code, Codex, Grok CLI, Cursor, ZCode Desktop, Gemini CLI, Copilot CLI, opencode, pi, DeepSeek Harness)"
        );
    }
    let ids: Vec<&str> = found.iter().map(|f| f.id).collect();
    let (install, removing): (&[&str], &[&str]) = if remove { (&[], &ids) } else { (&ids, &[]) };
    let out = apply(&exe, install, removing, dry);
    for l in &out.lines {
        println!("  {l}");
    }
    if !out.notes.is_empty() {
        println!();
        for n in &out.notes {
            println!("- {n}");
        }
    }
    anyhow::ensure!(!out.failed, "일부 에이전트 설정을 변경하지 못했습니다.");
    Ok(())
}

/// Read-only checks, one line each.
pub async fn doctor() -> Result<()> {
    let exe = exe()?;
    println!("telos-rn {} at {}", env!("CARGO_PKG_VERSION"), crate::util::tilde(&exe.display().to_string()));
    let link = Link::new(None);
    match link.call::<TeamInfo>(Request::Team).await {
        Ok(t) => {
            let online = t.machines.iter().filter(|m| !m.is_me && m.online).count();
            let others = t.machines.len().saturating_sub(1);
            let team = crate::shown(&t.name);
            println!("✓ daemon running; team {team} with {others} other machine(s), {online} connected");
            print!("{}", crate::shown(&render::team(&t)).lines().skip(1).map(|l| format!("{l}\n")).collect::<String>());
            if let Some(u) = &t.udp {
                println!("  {}", render::udp_port(u));
            }
            if t.relay_connected == Some(false) {
                let relay = crate::shown(&t.relay.clone().unwrap_or_else(render::default_relays));
                println!(
                    "  ! can't reach the team's relay {relay}: until it's up, teammates are only found on this network"
                );
            }
            if others > 0 && online == 0 {
                println!(
                    "  ! no teammate connected: check your internet, or that their machines are on (`{CLI} doctor` there)"
                );
                // Nothing tells a machine that was off when the team changed relays where the team went.
                println!(
                    "  ! if the team changed relays while this machine was off, set the same one here: `{CLI} relay <url>`"
                );
                println!("    (or `default` for Reason's); `{CLI} team` on a teammate's machine shows which");
            }
        }
        Err(e) if e.to_string().contains("not in a team") => {
            println!("✓ daemon running");
            println!("- not in a team yet: run `{CLI}`");
        }
        Err(e) => println!("✗ daemon: {}", crate::shown(&format!("{e:#}"))),
    }
    let cfg = crate::config::Config::load();
    let (odd, off): (Vec<_>, Vec<_>) = cfg.folders.iter().partition(|e| cfg.odd_folders().contains(e));
    if !off.is_empty() {
        println!("- Reason Network is off in {}", off.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>().join(", "));
    }
    for (k, v) in odd {
        let why = if v == "off" { "not a full path" } else { "\"off\" is the only setting so far" };
        println!("  ! folders: \"{k}\" = \"{v}\" is ignored: {why}");
    }
    for f in detect(&exe) {
        if f.wired {
            println!("✓ {}: wired up", f.name);
        } else {
            println!("- {}: installed, not on Reason Network (`{CLI} setup`)", f.name);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    // §12.3, §13.1 RN-01, CFG-03, E2E-09. Each pass reloads the registry.
    fn scratch() -> PathBuf {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("target").join(ulid::Ulid::generate().to_string());
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn wire(dir: &Path, remove: bool, dry: bool) -> Result<Report> {
        let mut plan = Plan::open(dir.join("state"), dry)?;
        let mut report = toml_agent(Path::new("/opt/telos-rn"), remove, &mut plan, "codex", dir.to_owned())?.unwrap();
        plan.commit(&mut report)?;
        Ok(report)
    }

    #[test]
    fn setup_preflights_both_files_and_never_adopts_an_unowned_value() {
        let dir = scratch();
        let cfg = dir.join("config.toml");
        let hook = dir.join("hooks.json");
        for bad in [
            r#"{"hooks":{"Stop":[{"hooks":[{"command":"telos-rn hook codex stop"}]}]}}"#,
            r#"{"hooks":{"SessionEnd":true}}"#,
            "{",
        ] {
            fs::write(&hook, bad).unwrap();
            assert!(wire(&dir, false, false).is_err());
            assert!(!cfg.exists());
            assert_eq!(fs::read_to_string(&hook).unwrap(), bad);
        }
        fs::write(&hook, "{}").unwrap();
        let user = "[mcp_servers.telos-rn]\ncommand = 'user'\n";
        fs::write(&cfg, user).unwrap();
        assert!(wire(&dir, false, false).is_err());
        wire(&dir, true, false).unwrap();
        assert_eq!(fs::read_to_string(&cfg).unwrap(), user);
        fs::remove_file(&cfg).unwrap();
        wire(&dir, false, false).unwrap();
        let installed = fs::read(&cfg).unwrap();
        fs::remove_file(dir.join("state/setup.json")).unwrap();
        assert!(wire(&dir, false, false).is_err());
        wire(&dir, true, false).unwrap();
        assert_eq!(fs::read(&cfg).unwrap(), installed);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn setup_backs_up_and_restores_only_unchanged_files() {
        let dir = scratch();
        let cfg = dir.join("config.toml");
        let hook = dir.join("hooks.json");
        let state = dir.join("state");
        let before = "# keep\r\n[mcp_servers.other]\r\ncommand = 'mine'\r\n";
        fs::write(&cfg, before).unwrap();
        wire(&dir, false, true).unwrap();
        assert!(!state.exists() && !hook.exists());
        assert_eq!(fs::read_to_string(&cfg).unwrap(), before);
        wire(&dir, false, false).unwrap();
        let log = state.join("setup.json");
        let bytes = fs::read(&log).unwrap();
        let registry: Registry = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(registry.settings.len(), 6);
        assert!(
            registry
                .settings
                .iter()
                .all(|s| s.owner == InstallOwner::RnFork && s.installed_digest.starts_with("sha256:"))
        );
        let files: Vec<_> = fs::read_dir(&state).unwrap().map(|e| e.unwrap().path()).collect();
        assert!(files.iter().any(
            |p| p.extension().unwrap() == "diff" && fs::read_to_string(p).unwrap().contains("hooks.Stop.telos-rn")
        ));
        assert!(
            files.iter().any(|p| p.extension().unwrap() == "bak-telos-rn" && fs::read_to_string(p).unwrap() == before)
        );
        wire(&dir, false, false).unwrap();
        wire(&dir, true, true).unwrap();
        assert_eq!(bytes, fs::read(&log).unwrap());
        assert_eq!(files.len(), fs::read_dir(&state).unwrap().count());
        wire(&dir, true, false).unwrap();
        assert_eq!(fs::read_to_string(&cfg).unwrap(), before);
        assert!(!hook.exists());
        assert!(read_json(&log).unwrap()["settings"].as_array().unwrap().is_empty());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn remove_preserves_modified_mcp_hook_groups_and_later_additions() {
        let dir = scratch();
        let cfg = dir.join("config.toml");
        let hook = dir.join("hooks.json");
        let other = json!({"hooks":[{"command":"other-tool hook codex stop"}]});
        fs::write(&hook, json!({"hooks":{"Stop":[other]}}).to_string()).unwrap();
        wire(&dir, false, false).unwrap();
        let modified = fs::read_to_string(&cfg).unwrap().replace("660", "661");
        fs::write(&cfg, &modified).unwrap();
        let mut doc = read_json(&hook).unwrap();
        doc["hooks"]["Stop"][1]["hooks"][0]["timeout"] = json!(123);
        doc["hooks"]["SessionStart"].as_array_mut().unwrap().insert(0, other.clone());
        doc["later"] = json!(42);
        fs::write(&hook, doc.to_string()).unwrap();
        assert!(wire(&dir, false, false).is_err());
        let result = wire(&dir, true, false).unwrap();
        assert_eq!(result.notes.len(), 2);
        assert_eq!(fs::read_to_string(&cfg).unwrap(), modified);
        let after = read_json(&hook).unwrap();
        assert_eq!(after["hooks"]["Stop"], doc["hooks"]["Stop"]);
        assert_eq!(after["hooks"]["SessionStart"], json!([other]));
        assert_eq!(after["later"], 42);
        assert_eq!(after["hooks"].as_object().unwrap().len(), 2);
        assert_eq!(read_json(&dir.join("state/setup.json")).unwrap()["settings"].as_array().unwrap().len(), 2);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn ambiguous_hooks_and_tampered_backups_are_not_used_for_removal() {
        let dir = scratch();
        let cfg = dir.join("config.toml");
        let hook = dir.join("hooks.json");
        fs::write(&cfg, "# before").unwrap();
        wire(&dir, false, false).unwrap();
        let installed = fs::read(&cfg).unwrap();
        let state = dir.join("state");
        let registry: Registry = serde_json::from_slice(&fs::read(state.join("setup.json")).unwrap()).unwrap();
        let backup = state.join(registry.files[cfg.to_str().unwrap()].backup.as_ref().unwrap());
        fs::write(&backup, "tampered").unwrap();
        assert!(wire(&dir, true, false).is_err());
        assert_eq!(fs::read(&cfg).unwrap(), installed);
        fs::write(&backup, "# before").unwrap();
        let mut v = read_json(&hook).unwrap();
        let group = v["hooks"]["Stop"][0].clone();
        v["hooks"]["Stop"] = json!([group, group]);
        fs::write(&hook, v.to_string()).unwrap();
        assert!(!wire(&dir, true, false).unwrap().notes.is_empty());
        assert_eq!(read_json(&hook).unwrap(), json!({"hooks":{"Stop":[group,group]}}));
        assert_eq!(fs::read_to_string(&cfg).unwrap(), "# before");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn intervening_edit_rolls_back_only_our_earlier_writes() {
        let dir = scratch();
        let mut plan = Plan::open(dir.join("state"), false).unwrap();
        let mut report =
            toml_agent(Path::new("/opt/telos-rn"), false, &mut plan, "codex", dir.clone()).unwrap().unwrap();
        fs::write(dir.join("hooks.json"), "user").unwrap();
        assert!(plan.commit(&mut report).is_err());
        assert_eq!(fs::read_to_string(dir.join("hooks.json")).unwrap(), "user");
        assert!(!dir.join("config.toml").exists());
        assert!(!dir.join("state/setup.json").exists());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn grok_allow_rule() {
        let mut doc: toml_edit::DocumentMut = "[permission]\nallow = [\"Bash(ls)\"]\n".parse().unwrap();
        grok_allow(&mut doc, false).unwrap();
        grok_allow(&mut doc, false).unwrap();
        assert_eq!(doc.to_string(), "[permission]\nallow = [\"Bash(ls)\", \"MCPTool(telos-rn__*)\"]\n");
        grok_allow(&mut doc, true).unwrap();
        assert_eq!(doc.to_string(), "[permission]\nallow = [\"Bash(ls)\"]\n");
        let mut doc = toml_edit::DocumentMut::new();
        grok_allow(&mut doc, false).unwrap();
        assert!(doc.to_string().contains("MCPTool(telos-rn__*)"));
        grok_allow(&mut doc, true).unwrap();
        assert_eq!(doc.to_string(), "");
    }

    const DSH_PATCH: &str = "# Your patch layer\n\n- id: agent-loop\n  config:\n    maxParallelToolCalls: 20\n";

    #[test]
    fn dsh_patch_gets_our_block_once_and_loses_it_again() {
        let block = dsh_block(Path::new("/usr/local/bin/telos-rn"));
        let with = dsh_patch_text(DSH_PATCH, &block, false).unwrap().unwrap();
        assert!(with.starts_with(DSH_PATCH) && with.contains(&block), "{with}");
        assert_eq!(dsh_patch_text(&with, &block, false).unwrap(), None, "already there");
        let moved = dsh_block(Path::new("/opt/telos-rn"));
        let updated = dsh_patch_text(&with, &moved, false).unwrap().unwrap();
        assert!(updated.contains("/opt/telos-rn") && !updated.contains("/usr/local/bin"), "{updated}");
        assert_eq!(dsh_patch_text(&with, &block, true).unwrap().as_deref(), Some(DSH_PATCH), "removal restores it");
        assert_eq!(dsh_patch_text(DSH_PATCH, &block, true).unwrap(), None, "nothing to remove");
    }

    #[test]
    fn dsh_patch_stays_a_list_when_our_block_goes() {
        let block = dsh_block(Path::new("/x/telos-rn"));
        // What dsh ships: comments and an empty list. Without the list dsh refuses to start.
        let shipped = "# patch layer\n[]\n";
        let with = dsh_patch_text(shipped, &block, false).unwrap().unwrap();
        assert!(!with.contains("[]") && with.contains(&block), "{with}");
        assert_eq!(dsh_patch_text(&with, &block, true).unwrap().as_deref(), Some(shipped));
        // A file made for our block, or an empty one, goes back to an empty list as well.
        let made = dsh_patch_text("", &block, false).unwrap().unwrap();
        assert_eq!(made, block);
        assert_eq!(dsh_patch_text(&made, &block, true).unwrap().as_deref(), Some("[]\n"));
    }

    #[test]
    fn dsh_patch_only_takes_a_top_level_list() {
        let block = dsh_block(Path::new("/x/telos-rn"));
        // Appending to any of these would leave a file dsh can't parse.
        assert!(dsh_patch_text("  - id: a\n    name: b\n", &block, false).is_err(), "indented list");
        assert!(dsh_patch_text("---\n[]\n", &block, false).is_err(), "document marker");
        assert!(dsh_patch_text("agents: []\n", &block, false).is_err(), "a mapping");
        let crlf = dsh_patch_text(&DSH_PATCH.replace('\n', "\r\n"), &block, false).unwrap().unwrap();
        assert!(!crlf.replace("\r\n", "").contains('\n'), "line ends stay CRLF");
    }

    #[test]
    fn dsh_patch_leaves_a_server_of_the_users_own_alone() {
        let block = dsh_block(Path::new("/x/telos-rn"));
        let own = "- insert:\n    - id: my-rn\n      name: '@deepseek-ai/dsh-mcp-client'\n      config:\n        serverName: telos-rn\n";
        let why = dsh_patch_text(own, &block, false).unwrap_err().to_string();
        assert!(why.contains("of your own"), "{why}");
        assert_eq!(dsh_patch_text(own, &block, true).unwrap(), None, "`--remove` leaves it");
        // However YAML quotes the name; a comment about it is not a server.
        for quoted in ["\"telos-rn\"", "'telos-rn'", "telos-rn # mine"] {
            let own = format!("- insert:\n    - config:\n        serverName: {quoted}\n");
            assert!(dsh_patch_text(&own, &block, false).is_err(), "{quoted}");
        }
        let commented = "# serverName: telos-rn\n- id: agent-loop\n";
        assert!(dsh_patch_text(commented, &block, false).unwrap().unwrap().contains(&block), "commented out");
        assert!(!dsh_wired("# serverName: telos-rn\n", Path::new("/x/telos-rn")));
    }

    #[test]
    fn dsh_patch_that_is_only_the_empty_list_round_trips() {
        let block = dsh_block(Path::new("/x/telos-rn"));
        let with = dsh_patch_text("[]\n", &block, false).unwrap().unwrap();
        assert_eq!(with, block, "no blank line above our block");
        assert_eq!(dsh_patch_text(&with, &block, true).unwrap().as_deref(), Some("[]\n"));
    }

    #[test]
    fn dsh_wiring_is_found_through_the_yaml_quote() {
        let exe = Path::new(r"C:\Users\O'Neil\telos-rn.exe");
        let block = dsh_block(exe);
        assert!(block.contains(r"'C:\Users\O''Neil\telos-rn.exe'"), "{block}");
        assert!(dsh_wired(&block, exe));
        assert!(!dsh_wired(&block, Path::new(r"C:\Users\other\telos-rn.exe")));
        assert!(!dsh_wired("", exe));
    }

    #[test]
    #[cfg(unix)]
    fn quoting() {
        assert_eq!(shell_cmd(Path::new("/usr/local/bin/telos-rn"), "mcp"), "/usr/local/bin/telos-rn mcp");
        assert_eq!(shell_cmd(Path::new("/Users/a b/telos-rn"), "mcp"), "'/Users/a b/telos-rn' mcp");
    }

    #[test]
    #[cfg(windows)]
    fn quoting() {
        assert_eq!(
            shell_cmd(Path::new(r"C:\Users\alex\.local\bin\telos-rn.exe"), "mcp"),
            r"C:\Users\alex\.local\bin\telos-rn.exe mcp"
        );
        assert_eq!(
            shell_cmd(Path::new(r"C:\Users\Alex O'Neil\telos-rn.exe"), "mcp"),
            r"& 'C:\Users\Alex O''Neil\telos-rn.exe' mcp"
        );
        assert_eq!(me(Path::new(r"C:\a\telos-rn.exe")), r"C:\\a\\telos-rn.exe");
    }

    #[test]
    #[cfg(windows)]
    fn paths_match_whatever_their_case() {
        let exe = r"D:\Program Files\telos-rn\telos-rn.exe";
        assert!(contains(r"command = 'D:\program files\telos-rn\telos-rn.exe'", exe));
        assert!(contains(r#""command": "d:\\PROGRAM FILES\\telos-rn\\telos-rn.exe""#, &me(Path::new(exe))));
        assert!(!contains(r"D:\program files\telos-rn\other.exe", exe));
        // It folds case beyond ASCII, as Windows does.
        assert!(contains(r"command = 'C:\USERS\JÖRG\telos-rn.exe'", r"C:\Users\Jörg\telos-rn.exe"));
    }
}
