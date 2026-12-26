//! H2: 마스터의 나머지 결정 kind와 사용자 개입 (Spec §4.2·§4.3·§11.1·§11.2·§17, MASTER-02·03, VAL-01, UI-03, SAFE-05).
//!
//! 마스터·Worker 모두 가짜 Provider입니다. Local API는 소켓 없이 [`ApiBackend::call`]로 부릅니다.

#[path = "fixtures/host/phase1.rs"]
mod phase1;
#[path = "fixtures/workspace/mod.rs"]
mod support;

use std::{sync::Arc, time::Duration};

use phase1::*;
use serde_json::{Value, json};
use support::HOST;
use telos_core::{
    api::{ApiBackend, Phase1Api},
    config::user_config_path,
    integration::Phase1Core,
    master::{PlanController, PlanSettings},
    persistence::Store,
    validation::{ApprovalRequest, ApprovalService},
};
use telos_schema::{
    api::{ApiMethod, ConnectionScope},
    *,
};

const PLAN_ID: &str = "plan-h2";

fn settings() -> PlanSettings {
    let mut template = spec("template", "", WorkspaceMode::Directory, Some("ws-w1"));
    template.plan_id = PLAN_ID.into();
    template.outputs.push(file_output("report", "report.md"));
    PlanSettings {
        project_id: fixtures::PROJECT_ID.into(),
        host_id: HOST.into(),
        master: AgentSelection {
            provider: "codex".into(),
            model: Some("light".into()),
            role: "master".into(),
        },
        master_budget_profile_id: "default".into(),
        master_permission_profile_id: "read-only".into(),
        worker_template: template,
        turn_timeout: Duration::from_secs(20),
    }
}

struct H2 {
    dir: support::TempDir,
    fake: Arc<Fake>,
    core: Arc<Phase1Core>,
    plan: PlanController,
    api: Phase1Api,
}

impl H2 {
    async fn new(name: &str) -> Self {
        Self::with_timeout(name, None).await
    }

    async fn with_timeout(name: &str, approval_timeout: Option<Duration>) -> Self {
        let Core {
            dir, fake, core, ..
        } = Core::new_with(name, false, approval_timeout).await;
        let core = Arc::new(core);
        let plan = PlanController::create(
            core.plan_deps(),
            settings(),
            PLAN_ID,
            "write a report",
            vec![],
        )
        .await
        .unwrap();
        let api = Phase1Api::new(core.clone(), fixtures::PROJECT_ID.into(), settings());
        Self {
            dir,
            fake,
            core,
            plan,
            api,
        }
    }

    fn reply(&self, kind: &str, payload: Value) {
        self.fake.replies.lock().unwrap().push_back(format!(
            "```json\n{}\n```",
            json!({"kind": kind, "payload": payload, "rationale": "next step"})
        ));
    }

    async fn decide(&self, kind: &str, payload: Value) -> DecisionOutcome {
        self.reply(kind, payload);
        self.plan.turn("Continue.").await.unwrap().outcome
    }

    async fn call(&self, method: ApiMethod, params: Value) -> Result<Value, api::ApiError> {
        self.api
            .call(&ConnectionScope::Client, method, params)
            .await
    }

    fn task(&self, id: &str) -> TaskRecord {
        self.core.store.task(id).unwrap().unwrap()
    }
}

fn effects(outcome: &DecisionOutcome) -> Vec<DecisionEffect> {
    match outcome {
        DecisionOutcome::Accepted { effects, .. } => effects.clone(),
        other => panic!("expected an accepted decision, got {other:?}"),
    }
}

fn rejection(outcome: &DecisionOutcome) -> RejectionCode {
    match outcome {
        DecisionOutcome::Rejected { rejection, .. } => rejection.code,
        other => panic!("expected a rejected decision, got {other:?}"),
    }
}

fn worker(
    id: &str,
    workspace: &str,
    objective: &str,
    validation: Vec<ValidationContract>,
) -> Value {
    let mut task = settings().worker_template;
    task.id = id.into();
    task.objective = objective.into();
    task.workspace.workspace_id = Some(workspace.into());
    task.validation = validation;
    if objective.starts_with("approve ") {
        // 파일을 쓰지 않는 Worker입니다.
        task.outputs.clear();
    }
    serde_json::to_value(task).unwrap()
}

fn contract(id: &str, kind: ValidationKind) -> ValidationContract {
    ValidationContract {
        id: id.into(),
        revision: 1,
        kind,
        target_output_names: vec!["report".into()],
        parameters: JsonObject::new(),
        required: true,
    }
}

async fn wait_status(h: &H2, task_id: &str, wanted: TaskStatus) {
    tokio::time::timeout(Duration::from_secs(20), async {
        while h.task(task_id).status != wanted {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("{task_id} is {:?}, not {wanted:?}", h.task(task_id).status));
}

/// API가 뒤에서 시작한 마스터 Turn이 끝날 때까지 기다립니다.
async fn wait_turn(h: &H2, after: u64) -> JsonObject {
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let entries = h
                .core
                .store
                .journal_after(Some(PLAN_ID), after, 1000)
                .unwrap()
                .unwrap();
            if let Some(entry) = entries.into_iter().find(|e| {
                e.kind == JournalKind::Control
                    && e.payload
                        .get("event")
                        .and_then(Value::as_str)
                        .is_some_and(|ev| ev.starts_with("master-turn-"))
            }) {
                return entry.payload;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("the background master turn finished")
}

async fn run_worker(h: &H2, task_id: &str) -> String {
    let revision = h.task(task_id).spec.revision;
    let outcome = h
        .decide(
            "request_run",
            json!({"taskId": task_id, "taskRevision": revision, "session": {"mode": "fresh"}}),
        )
        .await;
    let DecisionEffect::RunRequested { run_id, .. } = &effects(&outcome)[0] else {
        panic!("{outcome:?}")
    };
    run_id.clone()
}

#[tokio::test(flavor = "multi_thread")]
async fn validation_rework_and_completion_follow_master_decisions() {
    let h = H2::new("h2-validate").await;
    let outcome = h
        .decide(
            "create_tasks",
            json!({"tasks": [worker("w1", "ws-w1", "write report.md # done", vec![contract("v1", ValidationKind::File)])]}),
        )
        .await;
    assert_eq!(effects(&outcome).len(), 1);

    // 실행 → 재작업 → 다시 실행
    let first = run_worker(&h, "w1").await;
    wait_status(&h, "w1", TaskStatus::Executed).await;
    let outcome = h
        .decide(
            "request_rework",
            json!({"taskId": "w1", "taskRevision": 1, "failedRunId": first, "reason": "redo"}),
        )
        .await;
    assert_eq!(
        effects(&outcome),
        [DecisionEffect::ReworkRequested {
            task_id: "w1".into()
        }]
    );
    assert_eq!(h.task("w1").status, TaskStatus::Ready);
    let second = run_worker(&h, "w1").await;
    wait_status(&h, "w1", TaskStatus::Executed).await;

    // 필수 검증 전에는 완료하지 않습니다(판정 결과로 돌려줌).
    let outcome = h
        .decide(
            "propose_completion",
            json!({"taskId": "w1", "taskRevision": 1, "runId": second, "artifacts": [], "summary": "done"}),
        )
        .await;
    assert_eq!(
        effects(&outcome),
        [DecisionEffect::CompletionEvaluated {
            task_id: "w1".into(),
            completed: false
        }]
    );

    // 모르는 검증 ID와 오래된 Revision은 거부합니다.
    let outcome = h
        .decide(
            "request_validation",
            json!({"taskId": "w1", "taskRevision": 1, "runId": second, "validationIds": ["nope"]}),
        )
        .await;
    assert_eq!(rejection(&outcome), RejectionCode::InvalidPayload);
    let outcome = h
        .decide(
            "request_validation",
            json!({"taskId": "w1", "taskRevision": 7, "runId": second, "validationIds": []}),
        )
        .await;
    assert_eq!(rejection(&outcome), RejectionCode::InvalidPayload);

    // 검증은 그 Run이 낸 출력을 대상으로 합니다.
    let outcome = h
        .decide(
            "request_validation",
            json!({"taskId": "w1", "taskRevision": 1, "runId": second, "validationIds": []}),
        )
        .await;
    assert_eq!(
        effects(&outcome),
        [DecisionEffect::ValidationRequested {
            task_id: "w1".into(),
            run_id: second.clone()
        }]
    );
    wait_status(&h, "w1", TaskStatus::Verified).await;
    let jobs = h.core.store.task_validations("w1").unwrap();
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].verdict, Some(ValidationVerdict::Passed));
    let target = h
        .core
        .store
        .artifact_version(&jobs[0].targets[0])
        .unwrap()
        .unwrap();
    assert_eq!(
        (target.run_id.as_str(), target.output_name.as_str()),
        (second.as_str(), "report")
    );

    let outcome = h
        .decide(
            "propose_completion",
            json!({"taskId": "w1", "taskRevision": 1, "runId": second, "artifacts": [], "summary": "done"}),
        )
        .await;
    assert_eq!(
        effects(&outcome),
        [DecisionEffect::CompletionEvaluated {
            task_id: "w1".into(),
            completed: true
        }]
    );
    assert_eq!(h.task("w1").status, TaskStatus::Completed);
    // 마스터 Turn과 Worker Run의 사용량이 모두 Plan 사용량에 들어갑니다 (MASTER-05, FORK-04).
    let usage = h.core.store.plan_usage(PLAN_ID).unwrap();
    let master_task = h
        .core
        .store
        .plan(PLAN_ID)
        .unwrap()
        .unwrap()
        .value
        .master_task_id;
    assert!(
        usage
            .iter()
            .any(|u| u.role == UsageRole::Master && u.task_id == master_task),
        "{usage:?}"
    );
    assert!(
        usage
            .iter()
            .any(|u| u.role == UsageRole::Worker && u.task_id == "w1")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn ask_user_opens_a_question_answered_once_through_interventions() {
    let h = H2::new("h2-question").await;
    let empty = h
        .call(ApiMethod::InterventionsList, json!({"planId": PLAN_ID}))
        .await
        .unwrap();
    assert_eq!(empty["interventions"], json!([]));

    let outcome = h
        .decide(
            "ask_user",
            json!({"question": "Which format?", "reason": "unclear", "options": ["md", "txt"], "relatedTaskIds": ["missing"]}),
        )
        .await;
    assert_eq!(rejection(&outcome), RejectionCode::UnknownTask);
    let outcome = h
        .decide(
            "ask_user",
            json!({"question": "Which format?", "reason": "unclear", "options": ["md", "txt"], "relatedTaskIds": []}),
        )
        .await;
    let question_id = format!("{PLAN_ID}-q1");
    assert_eq!(
        effects(&outcome),
        [DecisionEffect::UserQuestionOpened {
            question_id: question_id.clone()
        }]
    );

    let listed = h
        .call(ApiMethod::InterventionsList, json!({"planId": PLAN_ID}))
        .await
        .unwrap();
    let item = &listed["interventions"][0];
    assert_eq!(item["interventionId"], question_id.as_str());
    assert_eq!(item["kind"], "question");
    assert_eq!(item["summary"], "Which format?");
    assert_eq!(item["options"], json!(["md", "txt"]));

    // 보기 밖의 답과 승인 형식의 답은 거부합니다.
    let wrong = h
        .call(
            ApiMethod::InterventionsAnswer,
            json!({"idempotencyKey": "a0", "interventionId": question_id, "answer": {"kind": "choice", "option": "pdf"}}),
        )
        .await
        .unwrap_err();
    assert_eq!(wrong.code, api::ApiErrorCode::InvalidRequest);
    let wrong = h
        .call(
            ApiMethod::InterventionsAnswer,
            json!({"idempotencyKey": "a0", "interventionId": question_id, "answer": {"kind": "approval", "answer": "allow"}}),
        )
        .await
        .unwrap_err();
    assert_eq!(wrong.code, api::ApiErrorCode::InvalidRequest);

    let cursor = h.core.store.last_sequence().unwrap();
    let params = json!({"idempotencyKey": "a1", "interventionId": question_id, "answer": {"kind": "choice", "option": "md"}});
    let accepted = h
        .call(ApiMethod::InterventionsAnswer, params.clone())
        .await
        .unwrap();
    assert_eq!(accepted["accepted"], true);
    // 같은 키는 처음 결과를 돌려주고, 다른 키로 다시 답하면 충돌입니다.
    assert_eq!(
        h.call(ApiMethod::InterventionsAnswer, params)
            .await
            .unwrap(),
        accepted
    );
    let again = h
        .call(
            ApiMethod::InterventionsAnswer,
            json!({"idempotencyKey": "a2", "interventionId": question_id, "answer": {"kind": "text", "text": "txt"}}),
        )
        .await
        .unwrap_err();
    assert_eq!(again.code, api::ApiErrorCode::Conflict);

    // 답은 마스터 Turn으로 전달됩니다.
    let turn = wait_turn(&h, cursor).await;
    assert_eq!(turn["event"], "master-turn-finished");
    let prompt = h.fake.plans().last().unwrap().prompt.clone();
    assert!(
        prompt.contains("The user answered your question"),
        "{prompt}"
    );
    assert!(prompt.contains(": md"), "{prompt}");
    let listed = h
        .call(ApiMethod::InterventionsList, json!({"planId": PLAN_ID}))
        .await
        .unwrap();
    assert_eq!(listed["interventions"], json!([]));
    let unknown = h
        .call(
            ApiMethod::InterventionsAnswer,
            json!({"idempotencyKey": "a3", "interventionId": "nope", "answer": {"kind": "text", "text": "x"}}),
        )
        .await
        .unwrap_err();
    assert_eq!(unknown.code, api::ApiErrorCode::NotFound);
}

#[tokio::test(flavor = "multi_thread")]
async fn human_validation_waits_for_the_users_approval() {
    let h = H2::new("h2-human").await;
    h.decide(
        "create_tasks",
        json!({"tasks": [worker("w1", "ws-w1", "write report.md # done", vec![contract("review", ValidationKind::Human)])]}),
    )
    .await;
    let run = run_worker(&h, "w1").await;
    wait_status(&h, "w1", TaskStatus::Executed).await;
    let outcome = h
        .decide(
            "request_validation",
            json!({"taskId": "w1", "taskRevision": 1, "runId": run, "validationIds": ["review"]}),
        )
        .await;
    assert_eq!(effects(&outcome).len(), 1);
    wait_status(&h, "w1", TaskStatus::WaitingUser).await;

    let listed = h
        .call(ApiMethod::InterventionsList, json!({"planId": PLAN_ID}))
        .await
        .unwrap();
    let item = &listed["interventions"][0];
    assert_eq!(item["kind"], "approval");
    assert_eq!(item["taskId"], "w1");
    let approval_id = item["approvalId"].as_str().unwrap().to_owned();
    assert_eq!(item["interventionId"], approval_id.as_str());
    let approval = h.core.store.approval(&approval_id).unwrap().unwrap();
    assert!(approval.user_only);

    let cursor = h.core.store.last_sequence().unwrap();
    let accepted = h
        .call(
            ApiMethod::InterventionsAnswer,
            json!({"idempotencyKey": "h1", "interventionId": approval_id, "answer": {"kind": "approval", "answer": "allow"}}),
        )
        .await
        .unwrap();
    assert_eq!(accepted["accepted"], true);
    wait_status(&h, "w1", TaskStatus::Verified).await;
    let job = &h.core.store.task_validations("w1").unwrap()[0];
    assert_eq!(job.verdict, Some(ValidationVerdict::Passed));
    let approval = h.core.store.approval(&approval_id).unwrap().unwrap();
    assert_eq!(approval.decided_by, Some(ApprovalActor::User));
    wait_turn(&h, cursor).await;
    // 이미 결정한 승인에 다시 답하면 충돌입니다.
    let again = h
        .call(
            ApiMethod::InterventionsAnswer,
            json!({"idempotencyKey": "h2", "interventionId": approval_id, "answer": {"kind": "approval", "answer": "deny"}}),
        )
        .await
        .unwrap_err();
    assert_eq!(again.code, api::ApiErrorCode::Conflict);
}

#[tokio::test(flavor = "multi_thread")]
async fn provider_approval_requests_go_to_the_master_or_the_user() {
    let h = H2::new("h2-provider").await;
    h.decide(
        "create_tasks",
        json!({"tasks": [
            worker("w1", "ws-w1", "approve command_execution", vec![]),
            worker("w2", "ws-w2", "approve command_execution", vec![]),
        ]}),
    )
    .await;

    // 정책의 masterApprovableActions가 비어 있으면 마스터는 답할 수 없고 사용자가 답합니다.
    let run1 = run_worker(&h, "w1").await;
    let request1 = format!("req-{run1}");
    let pending = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let listed = h
                .call(ApiMethod::InterventionsList, json!({"planId": PLAN_ID}))
                .await
                .unwrap();
            if let Some(item) = listed["interventions"]
                .as_array()
                .and_then(|a| a.first().cloned())
            {
                return item;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(pending["interventionId"], format!("provider:{request1}"));
    assert_eq!(pending["kind"], "approval");
    // 요청은 승인 기록으로 남고, 목록에는 `provider:` 항목 하나로만 나옵니다 (§4.3, SB-27).
    let approval1 = pending["approvalId"].as_str().unwrap().to_owned();
    assert!(pending["expiresAt"].is_string(), "{pending}");
    let listed = h
        .call(ApiMethod::InterventionsList, json!({"planId": PLAN_ID}))
        .await
        .unwrap();
    assert_eq!(listed["interventions"].as_array().unwrap().len(), 1);
    let record = h.core.store.approval(&approval1).unwrap().unwrap();
    assert_eq!(record.kind, ApprovalKind::Action);
    assert_eq!(record.state, ApprovalState::Pending);
    assert!(record.user_only);
    assert_eq!(record.run_id.as_deref(), Some(run1.as_str()));
    assert_eq!(record.action.as_ref().unwrap().action, "command_execution");
    assert_eq!(record.action.as_ref().unwrap().target, "cargo test");
    assert_eq!(pending["taskId"], "w1");
    assert_eq!(pending["reason"], "command_execution on cargo test");
    let outcome = h
        .decide(
            "answer_action",
            json!({"requestId": request1, "answer": "allow"}),
        )
        .await;
    assert_eq!(rejection(&outcome), RejectionCode::UserDecisionRequired);
    let outcome = h
        .decide(
            "answer_action",
            json!({"requestId": "req-unknown", "answer": "allow"}),
        )
        .await;
    assert_eq!(rejection(&outcome), RejectionCode::InvalidPayload);
    h.call(
        ApiMethod::InterventionsAnswer,
        json!({"idempotencyKey": "p1", "interventionId": format!("provider:{request1}"), "answer": {"kind": "approval", "answer": "deny"}}),
    )
    .await
    .unwrap();
    wait_status(&h, "w1", TaskStatus::Executed).await;
    assert_eq!(
        h.fake.answers.lock().unwrap().clone(),
        [(run1.clone(), request1.clone(), ApprovalAnswer::Deny)]
    );
    // 답한 요청과 끝난 Run의 요청은 목록에서 빠집니다.
    assert!(h.core.host.pending_approvals().is_empty());
    let record = h.core.store.approval(&approval1).unwrap().unwrap();
    assert_eq!(record.state, ApprovalState::Denied);
    assert_eq!(record.decided_by, Some(ApprovalActor::User));

    // 마스터가 결정할 수 있는 행위면 마스터의 답이 Provider로 갑니다.
    let config = user_config_path(&h.dir.root.join("host"));
    let text = std::fs::read_to_string(&config).unwrap().replace(
        "masterApprovableActions = []",
        "masterApprovableActions = [\"command_execution\"]",
    );
    std::fs::write(&config, text).unwrap();
    let run2 = run_worker(&h, "w2").await;
    let request2 = format!("req-{run2}");
    tokio::time::timeout(Duration::from_secs(20), async {
        while h.core.host.pending_approvals().is_empty() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap();
    let outcome = h
        .decide(
            "answer_action",
            json!({"requestId": request2, "answer": "allow"}),
        )
        .await;
    // 마스터는 Plan 상태의 `pendingApprovals`에서 요청을 봅니다.
    let prompt = h.fake.plans().last().unwrap().prompt.clone();
    assert!(prompt.contains("\"pendingApprovals\":[{"), "{prompt}");
    assert!(prompt.contains(&request2), "{prompt}");
    assert_eq!(
        effects(&outcome),
        [DecisionEffect::ActionAnswered {
            request_id: request2.clone()
        }]
    );
    wait_status(&h, "w2", TaskStatus::Executed).await;
    assert_eq!(
        h.fake.answers.lock().unwrap().last().cloned(),
        Some((run2.clone(), request2, ApprovalAnswer::Allow))
    );
    // 마스터의 허용은 마스터 결정으로 기록되고 전달 직전 확인에서 소비됩니다.
    let record = h
        .core
        .store
        .plan_approvals(PLAN_ID)
        .unwrap()
        .into_iter()
        .find(|a| a.run_id.as_deref() == Some(run2.as_str()))
        .unwrap();
    assert_eq!(record.state, ApprovalState::Consumed);
    assert!(matches!(
        record.decided_by,
        Some(ApprovalActor::Master { .. })
    ));
}

#[tokio::test(flavor = "multi_thread")]
async fn provider_approval_starts_a_master_turn_when_the_master_may_answer() {
    let h = H2::new("h2-auto").await;
    let config = user_config_path(&h.dir.root.join("host"));
    let text = std::fs::read_to_string(&config).unwrap().replace(
        "masterApprovableActions = []",
        "masterApprovableActions = [\"command_execution\"]",
    );
    std::fs::write(&config, text).unwrap();
    let api = Arc::new(Phase1Api::new(
        h.core.clone(),
        fixtures::PROJECT_ID.into(),
        settings(),
    ));
    let watch = Phase1Api::watch_provider_approvals(&api);
    h.decide(
        "create_tasks",
        json!({"tasks": [worker("w1", "ws-w1", "approve command_execution", vec![])]}),
    )
    .await;
    let revision = h.task("w1").spec.revision;
    // 첫 답은 실행 요청, 둘째 답은 요청이 오면 저절로 시작한 Turn의 답입니다.
    h.reply(
        "request_run",
        json!({"taskId": "w1", "taskRevision": revision, "session": {"mode": "fresh"}}),
    );
    h.reply(
        "answer_action",
        json!({"requestId": "$REQUEST", "answer": "allow"}),
    );
    let cursor = h
        .core
        .store
        .journal_after(Some(PLAN_ID), 0, 10_000)
        .unwrap()
        .unwrap()
        .last()
        .map(|e| e.sequence)
        .unwrap_or_default();
    h.plan.turn("Continue.").await.unwrap();
    wait_status(&h, "w1", TaskStatus::Executed).await;
    let turn = wait_turn(&h, cursor).await;
    assert_eq!(turn["event"], "master-turn-finished", "{turn:?}");
    let answers = h.fake.answers.lock().unwrap().clone();
    assert_eq!(answers.len(), 1);
    assert_eq!(answers[0].2, ApprovalAnswer::Allow);
    let prompt = h.fake.plans().last().unwrap().prompt.clone();
    assert!(
        prompt.contains("Provider approval request req-"),
        "{prompt}"
    );
    let record = h
        .core
        .store
        .plan_approvals(PLAN_ID)
        .unwrap()
        .into_iter()
        .find(|a| a.kind == ApprovalKind::Action)
        .unwrap();
    assert_eq!(record.state, ApprovalState::Consumed);
    watch.abort();
}

async fn wait_pending(h: &H2) -> telos_core::execution::PendingProviderApproval {
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            if let Some(p) = h.core.host.pending_approvals().into_iter().next() {
                return p;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn provider_approval_expires_into_a_denial() {
    let h = H2::with_timeout("h2-expire", Some(Duration::from_secs(1))).await;
    h.decide(
        "create_tasks",
        json!({"tasks": [worker("w1", "ws-w1", "approve command_execution", vec![])]}),
    )
    .await;
    let run = run_worker(&h, "w1").await;
    let pending = wait_pending(&h).await;
    let approval_id = pending.approval_id.clone().unwrap();
    wait_status(&h, "w1", TaskStatus::Executed).await;
    assert_eq!(
        h.fake.answers.lock().unwrap().clone(),
        [(run.clone(), format!("req-{run}"), ApprovalAnswer::Deny)]
    );
    let record = h.core.store.approval(&approval_id).unwrap().unwrap();
    assert_eq!(record.state, ApprovalState::Expired);
    let entries = h
        .core
        .store
        .journal_after(Some(PLAN_ID), 0, 1000)
        .unwrap()
        .unwrap();
    assert!(entries.iter().any(|e| e.payload.get("event")
        == Some(&json!("provider-approval-expired"))
        && e.payload.get("approvalId") == Some(&json!(approval_id))));
    // 기한이 지난 요청에는 답할 수 없습니다.
    let late = h
        .call(
            ApiMethod::InterventionsAnswer,
            json!({"idempotencyKey": "late", "interventionId": format!("provider:req-{run}"), "answer": {"kind": "approval", "answer": "allow"}}),
        )
        .await
        .unwrap_err();
    assert_eq!(late.code, api::ApiErrorCode::NotFound);
}

#[tokio::test(flavor = "multi_thread")]
async fn provider_approval_is_rechecked_against_the_policy_before_delivery() {
    let h = H2::new("h2-recheck").await;
    h.decide(
        "create_tasks",
        json!({"tasks": [worker("w1", "ws-w1", "approve command_execution", vec![])]}),
    )
    .await;
    let run = run_worker(&h, "w1").await;
    let pending = wait_pending(&h).await;
    let approval_id = pending.approval_id.clone().unwrap();
    // 요청 뒤 정책이 바뀌면 허용 답도 거부로 바뀌어 전달됩니다.
    let config = user_config_path(&h.dir.root.join("host"));
    let text = std::fs::read_to_string(&config).unwrap().replace(
        "masterApprovableActions = []",
        "masterApprovableActions = [\"command_execution\"]",
    );
    std::fs::write(&config, text).unwrap();
    // 승인 기록 ID로도 답할 수 있습니다.
    let refused = h
        .call(
            ApiMethod::InterventionsAnswer,
            json!({"idempotencyKey": "r1", "interventionId": approval_id, "answer": {"kind": "approval", "answer": "allow"}}),
        )
        .await
        .unwrap_err();
    assert_eq!(refused.code, api::ApiErrorCode::Conflict, "{refused:?}");
    wait_status(&h, "w1", TaskStatus::Executed).await;
    assert_eq!(
        h.fake.answers.lock().unwrap().clone(),
        [(
            run,
            format!("req-{run_id}", run_id = pending.run_id),
            ApprovalAnswer::Deny
        )]
    );
    let record = h.core.store.approval(&approval_id).unwrap().unwrap();
    assert_eq!(record.state, ApprovalState::Revoked);
    assert_eq!(record.decided_by, Some(ApprovalActor::User));
}

#[tokio::test(flavor = "multi_thread")]
async fn restart_revokes_provider_approval_records_left_pending() {
    let core = Core::new("h2-restart", false).await;
    let recorded = core
        .core
        .approvals
        .request(ApprovalRequest {
            kind: ApprovalKind::Action,
            plan_id: PLAN.into(),
            task_id: Some("w1".into()),
            run_id: Some("run-lost".into()),
            contract_revision: None,
            targets: vec![],
            action: Some(ApprovalAction {
                action: "command_execution".into(),
                target: "cargo test".into(),
                args_digest: String::new(),
            }),
            user_only: false,
            expires_at: None,
        })
        .await
        .unwrap();
    let core = core.crash_and_reopen().await;
    core.core.recover().await.unwrap();
    let record = core
        .core
        .store
        .approval(&recorded.approval_id)
        .unwrap()
        .unwrap();
    assert_eq!(record.state, ApprovalState::Revoked);
}
