//! PH1-HOST·PH1-MASTER 시험용 Phase 1 Core와 가짜 Provider입니다. 시험 파일 최상위에서
//! `#[path = "fixtures/workspace/mod.rs"] mod support;` 다음에 `#[path = "fixtures/host/phase1.rs"] mod phase1;`로 씁니다.
#![allow(dead_code)]

use std::{
    collections::{HashMap, VecDeque},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use crate::support::{self, HOST, TempDir, git, write};
use async_trait::async_trait;
use futures::{FutureExt, StreamExt, stream::BoxStream};
use telos_adapters::{AdapterError, AgentAdapter};
use telos_core::{
    config::{ConfigError, ConfigService, FileConfigService, user_config_path},
    execution::{LaunchBoard, LaunchPlan},
    integration::{Phase1Core, Phase1Options},
    persistence::{StateWrite, Store, WriteBatch},
    scheduler::{Actor, RunAdmission, RunReport, Scheduler},
};
use telos_schema::*;
use tokio::sync::watch;

pub const PLAN: &str = "plan-host";

/// 목표 문장으로 동작을 고르는 Provider입니다.
/// - `write <path> <text>`: 실행 폴더에 파일을 쓰고 정상 종료
/// - `quiet`: 파일 없이 정상 종료
/// - `hold`: 취소될 때까지 기다린 뒤 취소 종료
/// - `wait`: [`Fake::release`]를 부를 때까지 기다린 뒤 정상 종료
/// - `gap`: 순서 번호가 빠진 이벤트
/// - `say <text>`: 응답 본문으로 `text`를 내고 정상 종료. `$TOKEN`은 그 Run의 Task MCP 토큰(자격 파일)으로 바꿉니다
/// - `approve <action>`: 응답 가능한 승인 요청(`req-<Run ID>`)을 낸 뒤 답을 받으면 정상 종료. 답은 `answers`에 남습니다
/// - 마스터 Run(`role: master`): `replies`에서 꺼낸 글을 답합니다. 글의 `$REQUEST`는 Prompt에 보이는 첫 승인 요청 ID로,
///   `$RUN`은 Prompt에 보이는 마지막 Run ID로 바꿉니다. `copy-task <id> <objective>`는 Prompt의 Task 틀을 그대로 복사하고
///   두 자리만 바꾼 `create_tasks` 결정입니다(실제 마스터가 받는 지시와 같음).
pub struct Fake {
    board: Arc<LaunchBoard>,
    plans: Mutex<Vec<LaunchPlan>>,
    runs: Mutex<HashMap<String, (String, watch::Sender<bool>)>>,
    pub starts: AtomicUsize,
    pub replies: Mutex<VecDeque<String>>,
    /// `answer_approval`로 받은 (Run, 요청, 답)
    pub answers: Mutex<Vec<(String, String, ApprovalAnswer)>>,
}

impl Fake {
    fn new(board: Arc<LaunchBoard>) -> Arc<Self> {
        Arc::new(Self {
            board,
            plans: Mutex::new(vec![]),
            runs: Mutex::new(HashMap::new()),
            starts: AtomicUsize::new(0),
            replies: Mutex::new(VecDeque::new()),
            answers: Mutex::new(Vec::new()),
        })
    }
    pub fn plan(&self, i: usize) -> LaunchPlan {
        self.plans.lock().unwrap()[i].clone()
    }
    pub fn plans(&self) -> Vec<LaunchPlan> {
        self.plans.lock().unwrap().clone()
    }
    /// `wait` Run을 정상 종료시킵니다.
    pub fn release(&self, run_id: &str) {
        if let Some((_, signal)) = self.runs.lock().unwrap().get(run_id) {
            signal.send_replace(true);
        }
    }
}

fn event(run_id: &str, sequence: u64, payload: ProviderEventPayload) -> ProviderEvent {
    let mut e = fixtures::provider_event(run_id, sequence, payload);
    e.native_session_id = Some(format!("native-{run_id}"));
    e.native_turn_id = Some(format!("turn-{run_id}"));
    e
}

fn finished(
    run_id: &str,
    status: TurnStatus,
    termination: ProcessTermination,
) -> Vec<ProviderEvent> {
    finished_with(run_id, status, termination, "final answer")
}

fn finished_with(
    run_id: &str,
    status: TurnStatus,
    termination: ProcessTermination,
    reply: &str,
) -> Vec<ProviderEvent> {
    let payloads = vec![
        ProviderEventPayload::SessionStarted(SessionStartedPayload {
            provider_version: None,
            model: None,
        }),
        ProviderEventPayload::TextDelta(TextDeltaPayload {
            channel: TextChannel::Assistant,
            text: reply.into(),
        }),
        ProviderEventPayload::Usage(UsagePayload {
            scope: UsageScope::Delta,
            source: UsageSource::ProviderReported,
            input_tokens: Some(10),
            output_tokens: Some(5),
            cache_read_tokens: None,
            cache_write_tokens: None,
            cache_included_in_input: None,
            cost_usd: None,
        }),
        ProviderEventPayload::TurnFinished(TurnFinishedPayload {
            status,
            reason: None,
        }),
        ProviderEventPayload::ProcessExited(ProcessExitedPayload {
            exit_code: Some(if status == TurnStatus::Completed {
                0
            } else {
                1
            }),
            termination,
            children_reaped: Some(true),
        }),
    ];
    payloads
        .into_iter()
        .zip(1..)
        .map(|(p, seq)| event(run_id, seq, p))
        .collect()
}

#[async_trait]
impl AgentAdapter for Fake {
    fn id(&self) -> &str {
        "codex"
    }
    async fn detect(&self, _: &str) -> Result<HashMap<String, Capability>, AdapterError> {
        Ok(HashMap::new())
    }
    async fn start_run(
        &self,
        task: &TaskSpec,
        context: &RunContext,
    ) -> Result<RunStarted, AdapterError> {
        self.starts.fetch_add(1, Ordering::SeqCst);
        let plan = self.board.get(&context.run_id).expect("launch plan");
        self.plans.lock().unwrap().push(plan.clone());
        let mode = if task.agent.role == "master" {
            let mut reply = self.replies.lock().unwrap().pop_front().unwrap_or_default();
            if let Some((_, rest)) = plan.prompt.split_once("\"requestId\":\"")
                && let Some((request, _)) = rest.split_once('"')
            {
                reply = reply.replace("$REQUEST", request);
            }
            if let Some((_, rest)) = plan.prompt.rsplit_once("\"runId\":\"")
                && let Some((run, _)) = rest.split_once('"')
            {
                reply = reply.replace("$RUN", run);
            }
            if let Some(rest) = reply.strip_prefix("copy-task ") {
                let (id, objective) = rest.split_once(' ').unwrap();
                let template = plan
                    .prompt
                    .lines()
                    .map(str::trim)
                    .find(|line| line.starts_with("{\"id\":\"<NEW_TASK_ID>\""))
                    .expect("the prompt shows the task template")
                    .replace("<NEW_TASK_ID>", id)
                    .replace("<OBJECTIVE_AS_PLAIN_TEXT>", objective);
                reply = format!(
                    "```json\n{{\"kind\":\"create_tasks\",\"payload\":{{\"tasks\":[{template}]}},\"rationale\":\"copy\"}}\n```"
                );
            }
            format!("reply {reply}")
        } else if let Some(text) = task.objective.strip_prefix("say ") {
            let token = context
                .task_mcp
                .as_ref()
                .and_then(|b| std::fs::read_to_string(&b.credential_file).ok())
                .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
                .and_then(|v| v["token"].as_str().map(str::to_owned))
                .unwrap_or_default();
            format!("say {}", text.replace("$TOKEN", &token))
        } else {
            task.objective.clone()
        };
        if let Some(rest) = mode.strip_prefix("write ") {
            let (path, text) = rest.split_once(' ').unwrap();
            write(&plan.cwd.join(path), text);
        }
        self.runs
            .lock()
            .unwrap()
            .insert(context.run_id.clone(), (mode, watch::channel(false).0));
        Ok(RunStarted {
            run_id: context.run_id.clone(),
            native_session_id: Some(format!("native-{}", context.run_id)),
            native_turn_id: None,
        })
    }
    fn events(
        &self,
        id: &str,
        after: u64,
    ) -> BoxStream<'static, Result<ProviderEvent, AdapterError>> {
        let id = id.to_owned();
        let (mode, cancel) = self.runs.lock().unwrap().get(&id).unwrap().clone();
        if mode == "flood" || mode == "bulk" || mode == "huge" {
            // 상한 시험: 취소 뒤 다시 읽으면 종료 이벤트만 돌려줍니다.
            if after > 0 {
                let tail: Vec<_> = finished(
                    &id,
                    TurnStatus::Cancelled,
                    ProcessTermination::TerminatedOnRequest,
                )
                .into_iter()
                .skip(3)
                .zip(after + 1..)
                .map(|(mut e, seq)| {
                    e.sequence = seq;
                    e
                })
                .collect();
                return futures::stream::iter(tail.into_iter().map(Ok)).boxed();
            }
            let (count, text) = if mode == "flood" || mode == "bulk" {
                (telos_core::execution::MAX_RUN_EVENTS, "x".to_owned())
            } else {
                (1, "x".repeat(telos_core::execution::MAX_EVENT_BYTES))
            };
            let start = event(
                &id,
                1,
                ProviderEventPayload::SessionStarted(SessionStartedPayload {
                    provider_version: None,
                    model: None,
                }),
            );
            // flood는 수 상한이 총량 상한보다 먼저 걸리도록 native id 없이 작은 이벤트를 만들고,
            // bulk는 native id를 붙여 총량 상한(MAX_RUN_EVENT_BYTES)이 먼저 걸리게 합니다.
            let small = mode == "flood";
            let deltas = (0..count).map(move |i| {
                let payload = ProviderEventPayload::TextDelta(TextDeltaPayload {
                    channel: TextChannel::Assistant,
                    text: text.clone(),
                });
                if small {
                    fixtures::provider_event(&id, i as u64 + 2, payload)
                } else {
                    event(&id, i as u64 + 2, payload)
                }
            });
            return futures::stream::iter(std::iter::once(start).chain(deltas).map(Ok)).boxed();
        }
        if let Some(action) = mode.strip_prefix("approve ") {
            let head = vec![
                event(
                    &id,
                    1,
                    ProviderEventPayload::SessionStarted(SessionStartedPayload {
                        provider_version: None,
                        model: None,
                    }),
                ),
                event(
                    &id,
                    2,
                    ProviderEventPayload::ApprovalRequired(ApprovalRequiredPayload {
                        request_id: format!("req-{id}"),
                        action: action.into(),
                        summary: format!("wants {action}"),
                        answerable: true,
                        target: Some("cargo test".into()),
                        args_digest: None,
                    }),
                ),
            ];
            let tail_id = id.clone();
            let tail = async move {
                let mut answered = cancel.subscribe();
                let _ = answered.wait_for(|v| *v).await;
                let rest: Vec<_> =
                    finished(&tail_id, TurnStatus::Completed, ProcessTermination::Exited)
                        .into_iter()
                        .skip(1)
                        .map(|mut e| {
                            e.sequence += 1;
                            e
                        })
                        .collect();
                futures::stream::iter(rest.into_iter().map(Ok))
            }
            .into_stream()
            .flatten();
            return futures::stream::iter(head.into_iter().map(Ok))
                .chain(tail)
                .boxed();
        }
        async move {
            let events = if mode == "wait" {
                let mut released = cancel.subscribe();
                let _ = released.wait_for(|v| *v).await;
                finished(&id, TurnStatus::Completed, ProcessTermination::Exited)
            } else if mode == "hold" {
                let mut cancelled = cancel.subscribe();
                let _ = cancelled.wait_for(|v| *v).await;
                finished(
                    &id,
                    TurnStatus::Cancelled,
                    ProcessTermination::TerminatedOnRequest,
                )
            } else if let Some(reply) = mode
                .strip_prefix("reply ")
                .or_else(|| mode.strip_prefix("say "))
            {
                finished_with(
                    &id,
                    TurnStatus::Completed,
                    ProcessTermination::Exited,
                    reply,
                )
            } else if mode == "gap" {
                let mut e = finished(&id, TurnStatus::Completed, ProcessTermination::Exited);
                e[2].sequence = 9;
                e
            } else {
                finished(&id, TurnStatus::Completed, ProcessTermination::Exited)
            };
            futures::stream::iter(events.into_iter().map(Ok))
        }
        .into_stream()
        .flatten()
        .boxed()
    }
    async fn send_input(&self, _: &str, _: &str, _: &str) -> Result<(), AdapterError> {
        unreachable!()
    }
    async fn answer_approval(
        &self,
        run_id: &str,
        request_id: &str,
        answer: ApprovalAnswer,
    ) -> Result<(), AdapterError> {
        self.answers
            .lock()
            .unwrap()
            .push((run_id.into(), request_id.into(), answer));
        self.release(run_id);
        Ok(())
    }
    async fn cancel_run(&self, run_id: &str) -> Result<bool, AdapterError> {
        let runs = self.runs.lock().unwrap();
        let Some((_, cancel)) = runs.get(run_id) else {
            return Ok(false);
        };
        cancel.send_replace(true);
        Ok(true)
    }
    async fn inspect_run(&self, run_id: &str) -> Result<RunInspection, AdapterError> {
        Err(AdapterError::UnknownRun {
            run_id: run_id.into(),
        })
    }
}

/// 문맥 Snapshot 뒤 설정이 바뀐 상황을 만듭니다.
pub struct Drifting {
    pub inner: FileConfigService,
    pub calls: AtomicUsize,
}

impl ConfigService for Drifting {
    fn resolve(
        &self,
        root: &std::path::Path,
    ) -> Result<(ResolvedConfig, Vec<String>), ConfigError> {
        let (mut config, warnings) = self.inner.resolve(root)?;
        // 해석할 때마다 설정이 바뀐 것처럼 다른 Digest를 돌려줍니다.
        config.digest = format!("sha256:{}", self.calls.fetch_add(1, Ordering::SeqCst));
        Ok((config, warnings))
    }
    fn install(
        &self,
        owner: InstallOwner,
        target: &std::path::Path,
        key: &str,
        value: serde_json::Value,
    ) -> Result<InstalledSetting, ConfigError> {
        self.inner.install(owner, target, key, value)
    }
    fn uninstall(&self, setting: &InstalledSetting) -> Result<(), ConfigError> {
        self.inner.uninstall(setting)
    }
    fn installed(&self) -> Result<Vec<InstalledSetting>, ConfigError> {
        self.inner.installed()
    }
}

pub struct Core {
    pub dir: TempDir,
    pub project: std::path::PathBuf,
    pub fake: Arc<Fake>,
    pub core: Phase1Core,
}

pub const SETTINGS: &str = r#"
[permissions]
providers = ["codex"]
hostIds = ["host-a"]
workspaceModes = ["none", "directory", "git-worktree"]
writableWorkspaceIds = ["ws-w1", "ws-w2", "ws-g1"]
commands = []
network = false
masterApprovableActions = []

[providers.codex]
models = ["light"]
"#;

impl Core {
    pub async fn new(name: &str, git_repo: bool) -> Self {
        Self::new_with(name, git_repo, None).await
    }

    /// Provider 승인 요청의 응답 기한을 정해 만듭니다.
    pub async fn new_with(
        name: &str,
        git_repo: bool,
        approval_timeout: Option<std::time::Duration>,
    ) -> Self {
        let dir = TempDir::new(&format!("host-{name}"));
        let project = dir.root.join("project");
        std::fs::create_dir_all(&project).unwrap();
        if git_repo {
            git(&project, &["init", "-q", "-b", "master"]);
            git(&project, &["config", "user.name", "Tester"]);
            git(
                &project,
                &["config", "user.email", "tester@example.invalid"],
            );
            git(&project, &["config", "core.autocrlf", "false"]);
            write(&project.join("README.md"), "readme\n");
            git(&project, &["add", "-A"]);
            git(&project, &["commit", "-q", "-m", "initial"]);
        }
        write(&user_config_path(&dir.root.join("host")), SETTINGS);
        let core = Self::open_with(&dir, &project, None, None, approval_timeout).await;
        let mut plan = Plan {
            id: PLAN.into(),
            project_id: fixtures::PROJECT_ID.into(),
            revision: 1,
            goal: "goal".into(),
            constraints: vec![],
            status: PlanStatus::Active,
            controller_epoch: 1,
            master_task_id: "master".into(),
            created_at: support::AT.into(),
            updated_at: support::AT.into(),
        };
        plan.project_id = fixtures::PROJECT_ID.into();
        core.1
            .store
            .apply(WriteBatch::new(vec![StateWrite::Plan {
                plan,
                expected_version: None,
            }]))
            .unwrap();
        Self {
            dir,
            project,
            fake: core.0,
            core: core.1,
        }
    }

    /// Task MCP 자격 발급을 켠 Core를 만듭니다. 자격 파일은 `<dir>/state/task-mcp`에 둡니다.
    pub async fn with_task_mcp(name: &str) -> Self {
        let dir = TempDir::new(&format!("host-{name}"));
        let project = dir.root.join("project");
        std::fs::create_dir_all(&project).unwrap();
        write(&user_config_path(&dir.root.join("host")), SETTINGS);
        let mcp = telos_core::mcp::CoreTaskMcpConfig {
            credential_dir: dir.root.join("state").join("task-mcp"),
            command: "telos-weaver".into(),
        };
        let (fake, core) = Self::open_with(&dir, &project, None, Some(mcp), None).await;
        core.store
            .apply(WriteBatch::new(vec![StateWrite::Plan {
                plan: Plan {
                    id: PLAN.into(),
                    project_id: fixtures::PROJECT_ID.into(),
                    revision: 1,
                    goal: "goal".into(),
                    constraints: vec![],
                    status: PlanStatus::Active,
                    controller_epoch: 1,
                    master_task_id: "master".into(),
                    created_at: support::AT.into(),
                    updated_at: support::AT.into(),
                },
                expected_version: None,
            }]))
            .unwrap();
        Self {
            dir,
            project,
            fake,
            core,
        }
    }

    pub async fn open(
        dir: &TempDir,
        project: &std::path::Path,
        settings: Option<Arc<dyn ConfigService>>,
    ) -> (Arc<Fake>, Phase1Core) {
        Self::open_with(dir, project, settings, None, None).await
    }

    pub async fn open_with(
        dir: &TempDir,
        project: &std::path::Path,
        settings: Option<Arc<dyn ConfigService>>,
        task_mcp: Option<telos_core::mcp::CoreTaskMcpConfig>,
        approval_timeout: Option<std::time::Duration>,
    ) -> (Arc<Fake>, Phase1Core) {
        let board = Arc::new(LaunchBoard::default());
        let fake = Fake::new(board.clone());
        let core = Phase1Core::open(Phase1Options {
            host_id: HOST.into(),
            project_root: project.to_path_buf(),
            state_dir: dir.root.join("state"),
            user_config: user_config_path(&dir.root.join("host")),
            install_registry: dir.root.join("installed.json"),
            adapters: vec![fake.clone()],
            discoveries: vec![],
            board,
            settings,
            task_mcp,
            approval_timeout,
        })
        .await
        .unwrap();
        (fake, core)
    }

    /// Core를 닫고 같은 상태 디렉터리로 다시 엽니다. 감시 중인 Run은 보고 없이 버립니다(비정상 종료).
    pub async fn crash_and_reopen(self) -> Self {
        let Self {
            dir, project, core, ..
        } = self;
        core.host.abandon().await;
        drop(core);
        let (fake, core) = Self::open(&dir, &project, None).await;
        Self {
            dir,
            project,
            fake,
            core,
        }
    }

    pub async fn run(&self, spec: TaskSpec) -> (String, RunReport) {
        let mut reports = self.core.host.subscribe();
        let id = spec.id.clone();
        self.core
            .scheduler
            .register_tasks(Actor::User, vec![spec], &format!("reg-{id}"))
            .await
            .unwrap();
        let run_id = self.start(&id).await;
        let report = tokio::time::timeout(Duration::from_secs(20), async {
            loop {
                let report = reports.recv().await.unwrap();
                if report.run_id == run_id {
                    return report;
                }
            }
        })
        .await
        .expect("run report");
        (run_id, report)
    }

    pub async fn start(&self, task_id: &str) -> String {
        match self
            .core
            .scheduler
            .request_run(Actor::User, task_id, fresh(), &format!("run-{task_id}"))
            .await
            .unwrap()
        {
            RunAdmission::Started { run_id } => run_id,
            other => panic!("expected a started run, got {other:?}"),
        }
    }

    pub fn task(&self, id: &str) -> TaskRecord {
        self.core.store.task(id).unwrap().unwrap()
    }
}

pub fn fresh() -> SessionRequest {
    SessionRequest {
        mode: SessionMode::Fresh,
        source_session_id: None,
        source_turn_id: None,
        capsule_version_id: None,
    }
}

pub fn spec(
    id: &str,
    objective: &str,
    mode: WorkspaceMode,
    workspace_id: Option<&str>,
) -> TaskSpec {
    let mut spec = fixtures::task_spec();
    spec.id = id.into();
    spec.plan_id = PLAN.into();
    spec.objective = objective.into();
    spec.agent.model = Some("light".into());
    spec.workspace = WorkspaceRequest {
        mode,
        workspace_id: workspace_id.map(Into::into),
        host_id: HOST.into(),
        read_only: workspace_id.is_none(),
    };
    spec
}

pub fn file_output(name: &str, path: &str) -> OutputContract {
    OutputContract {
        id: format!("out-{name}"),
        name: name.into(),
        kind: ArtifactKind::File,
        content_type: Some("text/markdown".into()),
        relative_path: Some(path.into()),
        schema_id: None,
        required: true,
        min_count: 1,
        max_count: 1,
    }
}

pub fn result_refs(core: &Phase1Core, version: &ArtifactVersion) -> Vec<ArtifactHolder> {
    core.store
        .artifact_references(&ArtifactVersionRef {
            artifact_id: version.artifact_id.clone(),
            version_id: version.version_id.clone(),
        })
        .unwrap()
        .into_iter()
        .map(|r| r.holder)
        .collect()
}

pub fn fixtures_plan() -> Plan {
    Plan {
        id: PLAN.into(),
        project_id: fixtures::PROJECT_ID.into(),
        revision: 1,
        goal: "goal".into(),
        constraints: vec![],
        status: PlanStatus::Active,
        controller_epoch: 1,
        master_task_id: "master".into(),
        created_at: support::AT.into(),
        updated_at: support::AT.into(),
    }
}
