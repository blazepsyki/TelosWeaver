//! Task MCP의 Run 단위 주입 (Spec §9.2, H0 D4·D5, REQ1-003, PH1-AGY P4·A1).
//!
//! `RunContext.taskMcp`가 있으면 그 Run에만 Workspace 안의 플러그인 디렉터리
//! `.agents/plugins/<PLUGIN_NAME>/{plugin.json, mcp_config.json}`을 만들고, 세션 한정
//! `--settings '{"permissions":{"allow":["mcp(<PLUGIN_NAME>_<server>/*)"]}}'`로 그 서버의 도구만 허용합니다.
//! - 주입 경로는 [`telos_schema::INJECTED_WORKSPACE_PATHS`](`.agents/`)와 일치합니다.
//! - 사용자 전역 설정(`~/.gemini/**`)은 읽지도 쓰지도 않습니다.
//! - `mcp_config.json`에는 서버 명령과 자격 파일 **경로**만 환경 변수 [`TASK_MCP_CREDENTIAL_FILE_ENV`]로 넘깁니다.
//!   Adapter는 자격 파일을 열지 않습니다.
//! - 이미 `.agents/`나 `.agents/plugins/`가 있는 Workspace에서는 사용자 파일을 건드리지 않고
//!   자기 플러그인 폴더(`<PLUGIN_NAME>`)만 만들고, Run 종료 때 자기 폴더만 지웁니다.
//!   `.agents/plugins/`와 `.agents/`는 이 주입이 새로 만든 경우에 한해 비어 있을 때만 지웁니다.

use std::path::{Path, PathBuf};

use telos_schema::{INJECTED_WORKSPACE_PATHS, TaskMcpBinding};

use super::configuration;
use crate::AdapterError;

/// MCP 서버 프로세스에 자격 파일 경로를 넘기는 환경 변수입니다. 계약 상수를 그대로 씁니다 (REQ1-003).
pub use telos_schema::TASK_MCP_CREDENTIAL_FILE_ENV;

/// Workspace 안에 만드는 플러그인 폴더 이름입니다. 고정 이름을 써서 Antigravity의 도구 Schema 캐시
/// (`~/.gemini/<app_data_dir>/mcp/<PLUGIN_NAME>_<server>/`)를 재사용합니다 (Spec §9.2, H0 D5).
pub const PLUGIN_NAME: &str = "telos-task";

const AGENTS_DIR: &str = ".agents";
const PLUGINS_DIR: &str = "plugins";

/// Run 하나의 Workspace 플러그인 주입입니다. 버려질 때 자기 플러그인 폴더를 지웁니다.
#[derive(Debug)]
pub(crate) struct Injection {
    agents_dir: PathBuf,
    plugins_dir: PathBuf,
    plugin_dir: PathBuf,
    created_agents: bool,
    created_plugins: bool,
    server_name: String,
}

impl Injection {
    /// 연결 정보를 검사하고 Workspace 안에 `.agents/plugins/telos-task/{plugin.json, mcp_config.json}`을 씁니다.
    /// 프로세스를 띄우기 전에 부릅니다.
    pub fn prepare(binding: &TaskMcpBinding, workspace_cwd: &Path) -> Result<Self, AdapterError> {
        debug_assert!(
            INJECTED_WORKSPACE_PATHS.contains(&".agents/"),
            "injection root must match telos_schema::INJECTED_WORKSPACE_PATHS"
        );

        let name = &binding.server_name;
        if name.is_empty()
            || !name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        {
            return Err(configuration(
                "taskMcp.serverName must be non-empty ASCII letters, digits, '-' or '_'",
            ));
        }
        if binding.command.is_empty() {
            return Err(configuration("taskMcp.command is empty"));
        }
        let credential = Path::new(&binding.credential_file);
        if !credential.is_absolute() {
            return Err(configuration(
                "taskMcp.credentialFile must be an absolute path",
            ));
        }
        // 존재만 확인합니다. 내용은 MCP 서버 프로세스만 읽습니다.
        if !credential.is_file() {
            return Err(configuration("taskMcp.credentialFile does not exist"));
        }
        if !workspace_cwd.is_dir() {
            return Err(configuration(
                "workspace cwd must be an existing directory for Task MCP plugin injection",
            ));
        }

        let agents_dir = workspace_cwd.join(AGENTS_DIR);
        let plugins_dir = agents_dir.join(PLUGINS_DIR);
        let plugin_dir = plugins_dir.join(PLUGIN_NAME);

        let created_agents = if agents_dir.exists() {
            if !agents_dir.is_dir() {
                return Err(configuration(
                    "workspace .agents exists and is not a directory",
                ));
            }
            false
        } else {
            std::fs::create_dir(&agents_dir).map_err(|error| {
                configuration(&format!("could not create .agents directory: {error}"))
            })?;
            true
        };

        let created_plugins = if plugins_dir.exists() {
            if !plugins_dir.is_dir() {
                if created_agents {
                    let _ = std::fs::remove_dir(&agents_dir);
                }
                return Err(configuration(
                    "workspace .agents/plugins exists and is not a directory",
                ));
            }
            false
        } else {
            if let Err(error) = std::fs::create_dir(&plugins_dir) {
                if created_agents {
                    let _ = std::fs::remove_dir(&agents_dir);
                }
                return Err(configuration(&format!(
                    "could not create .agents/plugins directory: {error}"
                )));
            }
            true
        };

        // 같은 이름의 기존 플러그인 폴더가 이미 있으면 덮어쓰지 않고 거부합니다 (사용자 파일 보호, A1).
        if let Err(error) = std::fs::create_dir(&plugin_dir) {
            if created_plugins {
                let _ = std::fs::remove_dir(&plugins_dir);
            }
            if created_agents {
                let _ = std::fs::remove_dir(&agents_dir);
            }
            return Err(configuration(&format!(
                "could not create Task MCP plugin directory '{}': {error}",
                plugin_dir.display()
            )));
        }

        // 여기서부터 Drop이 정리하므로 쓰기 실패 시에도 플러그인 폴더가 남지 않습니다.
        let injection = Self {
            agents_dir,
            plugins_dir,
            plugin_dir,
            created_agents,
            created_plugins,
            server_name: name.clone(),
        };

        let plugin_json = serde_json::json!({
            "name": PLUGIN_NAME,
            "version": "0.1.0",
            "description": "TelosWeaver per-run Task MCP plugin",
        });
        write_private(
            &injection.plugin_dir.join("plugin.json"),
            plugin_json.to_string().as_bytes(),
        )
        .map_err(|error| configuration(&format!("could not write plugin.json: {error}")))?;

        let mcp_config = serde_json::json!({
            "mcpServers": {
                name: {
                    "command": binding.command,
                    "args": binding.args,
                    "env": { TASK_MCP_CREDENTIAL_FILE_ENV: binding.credential_file },
                }
            }
        });
        write_private(
            &injection.plugin_dir.join("mcp_config.json"),
            mcp_config.to_string().as_bytes(),
        )
        .map_err(|error| configuration(&format!("could not write mcp_config.json: {error}")))?;

        Ok(injection)
    }

    /// Antigravity CLI가 등록하는 MCP 서버 이름(`<폴더 이름>_<서버 이름>`)입니다 (H0 A2, `agy` 1.6.4 확인).
    pub fn registered_server_name(&self) -> String {
        format!("{PLUGIN_NAME}_{}", self.server_name)
    }

    /// 세션 한정 `--settings`의 `permissions.allow`에 넣는 규칙입니다.
    /// 주입한 서버의 도구만 허용하며, 도구별 범위는 Core가 자격으로 집행합니다 (§9.2).
    pub fn permission_rule(&self) -> String {
        format!("mcp({}/*)", self.registered_server_name())
    }

    /// `--settings` 플래그에 전달할 인라인 JSON 문자열입니다.
    pub fn settings_arg(&self) -> String {
        serde_json::json!({
            "permissions": {
                "allow": [self.permission_rule()],
            }
        })
        .to_string()
    }
}

impl Drop for Injection {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.plugin_dir);
        // `remove_dir`는 디렉터리가 비어 있을 때만 지우므로 사용자 파일을 절대 건드리지 않습니다 (A1).
        if self.created_plugins {
            let _ = std::fs::remove_dir(&self.plugins_dir);
        }
        if self.created_agents {
            let _ = std::fs::remove_dir(&self.agents_dir);
        }
    }
}

/// 현재 사용자만 읽고 쓰는 파일로 씁니다. Windows에서는 부모 디렉터리의 ACL을 따릅니다.
fn write_private(path: &Path, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)?.write_all(data)
}
