//! Plan 자동 진행 판단 (§4.2 "결과를 다음 Turn의 입력으로", OD-47). 저장소 상태와 직전 Turn 결과로 다음 할 일을 정합니다.
//!
//! - 마스터가 정할 일이 있으면(시작할 수 있는 Task, 실행이 끝난 Task, 거부된 결정, 모두 끝난 Plan) 다음 Turn입니다.
//! - Worker·검증·승인처럼 끝나기를 기다릴 일만 있으면 기다립니다. 상태가 바뀌면 다시 판단합니다.
//! - 사용자 질문이 열려 있으면 답할 때까지 새 Turn을 시작하지 않습니다. 이미 실행 중인 Task는 계속됩니다.
//! - 사용자가 정할 원본 반영 승인이 있거나 그 답을 아직 처리하지 않았을 때도 새 Turn을 시작하지 않습니다. 다음 Task가 반영된 파일에서 시작하게 합니다.
//! - Plan 상태가 그대로인 Turn이 [`MAX_STALLED_TURNS`]번 이어지거나, 사용자 입력 없이 [`MAX_AUTO_TURNS`]번을 넘거나,
//!   Turn을 실행하지 못하면 멈추고 사용자에게 묻습니다.
use serde_json::json;
use telos_schema::{
    AskUserPayload, DecisionEffect, DecisionOutcome, PlanStatus, RunStatus, TaskRecord, TaskStatus,
    args_digest,
};

use super::{
    PlanController, PlanError, PlanTurn,
    questions::{self, FINISH_PLAN_OPTION},
};
use crate::persistence::{StateWrite, WriteBatch};

/// Plan 상태가 바뀌지 않은 Turn을 이어서 허용하는 횟수입니다.
pub const MAX_STALLED_TURNS: u32 = 3;
/// 사용자 입력 없이 Core가 이어서 시작하는 Turn의 상한입니다.
pub const MAX_AUTO_TURNS: u32 = 100;
const ERROR_CHARS: usize = 500;

/// 다음 할 일을 정할 때 보는 Plan 상태입니다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanView {
    /// 새 마스터 Turn을 시작할 수 있음(Plan이 `Active`, 제어용 Task가 Turn을 받을 수 있음, 열린 질문과 사용자가 정할 원본 반영 없음)
    pub open: bool,
    /// 끝나기를 기다리는 실행·검증·승인·대기열이 있음
    pub busy: bool,
    /// 마스터가 정할 Task가 있음
    pub actionable: bool,
    /// Task가 하나 이상이고 모두 종료됨
    pub finished: bool,
    /// 마스터가 보는 상태의 Digest
    pub fingerprint: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NextStep {
    Turn(String),
    Wait,
    Ask(AskUserPayload),
}

/// Plan 하나의 자동 진행 기억입니다. Core가 다시 시작하면 사라지고, 사용자가 메시지를 보내면 다시 이어 갑니다.
#[derive(Debug, Default)]
pub struct AutoProgress {
    auto_turns: u32,
    stalled: u32,
    /// 직전 Turn이 끝난 뒤의 상태 Digest
    seen: Option<String>,
    /// 직전 Turn의 결과를 마스터에게 알리는 문장
    last: String,
    /// 직전 Turn 뒤에 생긴 일. 다음 Turn에 한 번 알립니다.
    notes: Vec<String>,
    failure: Option<String>,
}

fn clip(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

impl AutoProgress {
    /// 사용자가 입력했으므로 상한을 처음부터 셉니다.
    pub fn user_input(&mut self) {
        self.auto_turns = 0;
        self.stalled = 0;
        self.failure = None;
    }

    /// Turn 하나의 결과를 기억합니다. `before`·`after`는 Turn 앞뒤의 상태 Digest입니다.
    pub fn turn_finished(&mut self, before: &str, after: &str, turn: &PlanTurn) {
        self.stalled = if before == after { self.stalled + 1 } else { 0 };
        self.seen = Some(after.to_owned());
        self.last = if turn.run_status == RunStatus::Succeeded {
            describe(&turn.outcome)
        } else {
            format!("Your previous turn ended as {:?}.", turn.run_status)
        };
    }

    /// 다음 Turn에 알릴 일을 더합니다.
    pub fn note(&mut self, notes: Vec<String>) {
        self.notes.extend(notes);
    }

    /// Turn을 실행하지 못했습니다. 사용자가 확인할 때까지 다시 시도하지 않습니다.
    pub fn turn_failed(&mut self, error: &str) {
        self.failure = Some(clip(error, ERROR_CHARS));
    }

    pub fn next(&mut self, view: &PlanView) -> NextStep {
        if !view.open {
            return NextStep::Wait;
        }
        if let Some(error) = &self.failure {
            return ask(
                "마스터 실행을 시작하거나 끝내지 못해 자동 진행을 멈췄습니다. 원인을 해결한 뒤 계속할까요?",
                error.clone(),
            );
        }
        let changed = self.seen.as_deref() != Some(view.fingerprint.as_str());
        if changed {
            self.stalled = 0;
        }
        // 진전이 없던 Turn 뒤에 기다릴 일이 있으면, 같은 상태로 다시 묻지 않고 상태가 바뀌기를 기다립니다.
        if view.busy && (!view.actionable || self.stalled > 0) {
            return NextStep::Wait;
        }
        if self.stalled >= MAX_STALLED_TURNS {
            return ask(
                "마스터가 여러 번 이어서 계획을 진행하지 못해 자동 진행을 멈췄습니다. 어떻게 할까요?",
                clip(&self.last, ERROR_CHARS),
            );
        }
        if self.auto_turns >= MAX_AUTO_TURNS {
            return ask(
                "사용자 입력 없이 진행할 수 있는 마스터 실행 횟수를 모두 썼습니다. 계속할까요?",
                format!("{MAX_AUTO_TURNS} automatic master turns were used"),
            );
        }
        self.auto_turns += 1;
        let guide = if view.finished {
            "Every task has ended. If the goal still needs work, create the next tasks. If it is met, or cannot be met, \
             use ask_user to report the result to the user in the language of the goal and ask whether to finish the plan. \
             Core adds the option that finishes the plan."
        } else {
            "Decide the next step from the current plan state."
        };
        let mut lines = vec![self.last.clone()];
        lines.append(&mut self.notes);
        lines.push(guide.into());
        NextStep::Turn(lines.join("\n").trim().to_owned())
    }
}

fn ask(question: &str, reason: String) -> NextStep {
    NextStep::Ask(AskUserPayload {
        question: question.into(),
        reason,
        options: vec!["계속".into()],
        related_task_ids: vec![],
    })
}

fn describe(outcome: &DecisionOutcome) -> String {
    match outcome {
        DecisionOutcome::Rejected { rejection, .. } => format!(
            "Core rejected your previous decision and did nothing: {}{}. Do not repeat it unchanged.",
            rejection.message,
            rejection
                .field
                .as_deref()
                .map(|f| format!(" (field {f})"))
                .unwrap_or_default()
        ),
        DecisionOutcome::Accepted { effects, .. } => {
            let incomplete = effects.iter().any(|e| {
                matches!(
                    e,
                    DecisionEffect::CompletionEvaluated {
                        completed: false,
                        ..
                    }
                )
            });
            format!(
                "Core applied your previous decision: {}.{}",
                json!(effects),
                if incomplete {
                    " The task is not completed: its required validation or approval is still missing."
                } else {
                    ""
                }
            )
        }
    }
}

/// 실행·대기 중이라 마스터가 손댈 일이 없는 상태입니다.
fn in_progress(task: &TaskRecord) -> bool {
    match task.status {
        TaskStatus::Running
        | TaskStatus::Validating
        | TaskStatus::Cancelling
        | TaskStatus::WaitingChild
        | TaskStatus::WaitingUser => true,
        // 실행 중인 Run이 답을 기다리면 승인 경로로 따로 알립니다. 검증 판정 불가는 마스터가 정합니다.
        TaskStatus::WaitingMaster => task
            .wait
            .as_ref()
            .is_some_and(|wait| wait.resume_status == TaskStatus::Running),
        _ => false,
    }
}

fn store_error<E: std::fmt::Debug>(e: E) -> PlanError {
    PlanError::Store(format!("{e:?}"))
}

impl PlanController {
    /// 자동 진행 판단에 쓰는 현재 상태입니다.
    pub async fn view(&self) -> Result<PlanView, PlanError> {
        // 대기열을 먼저 읽습니다. 끝난 Run의 뒤처리(대기열 실행)가 진행 중이면 그 뒤의 상태를 보게 됩니다.
        let queued = self
            .scheduler
            .queued_tasks()
            .await
            .map_err(|e| PlanError::Scheduler(format!("{e:?}")))?;
        let store = self.store.as_ref();
        let (plan, _) = self.plan()?;
        let master = store
            .task(&Self::master_task_id(self.plan_id()))
            .map_err(store_error)?;
        let questions = questions::open_questions(store, self.plan_id()).map_err(store_error)?;
        // 답을 기다리는 승인을 먼저 읽습니다. 순서를 바꾸면 그 사이에 한 답을 놓치고, 반영하기 전에 다음 Turn이 시작됩니다.
        let merges = self.pending_merges()?;
        let settling = self.merges_settling()?;
        let open = plan.status == PlanStatus::Active
            && !settling
            && !merges.iter().any(|(approval, _)| approval.user_only)
            && questions.is_empty()
            && master.is_some_and(|task| {
                matches!(
                    task.status,
                    TaskStatus::Ready | TaskStatus::Executed | TaskStatus::Failed
                )
            });
        let tasks = self.worker_tasks()?;
        let approvals = store.plan_approvals(self.plan_id()).map_err(store_error)?;
        let awaiting_user = |task_id: &str| {
            approvals.iter().any(|a| {
                a.state == telos_schema::ApprovalState::Pending
                    && a.task_id.as_deref() == Some(task_id)
            })
        };
        let mut busy = false;
        // 마스터가 결정할 수 있는 원본 반영이 남아 있으면 그것부터 정합니다.
        let mut actionable = !merges.is_empty();
        for task in &tasks {
            if task.status.is_terminal() {
                continue;
            }
            // 위임된 자식은 부모가 실행 중인 동안 부모가 돌봅니다 (§9.3).
            let parent_active =
                task.spec.parent_task_id.as_ref().is_some_and(|parent| {
                    tasks.iter().any(|t| &t.spec.id == parent && in_progress(t))
                });
            if in_progress(task)
                || parent_active
                || awaiting_user(&task.spec.id)
                || queued.contains(&task.spec.id)
            {
                busy = true;
            } else if !matches!(task.status, TaskStatus::Created | TaskStatus::Blocked) {
                actionable = true;
            }
        }
        Ok(PlanView {
            open,
            busy,
            actionable,
            finished: !tasks.is_empty()
                && merges.is_empty()
                && tasks.iter().all(|t| t.status.is_terminal()),
            fingerprint: args_digest(&self.state_json()?),
        })
    }

    /// 모든 Task가 끝났으면 Plan을 `Completed`로 둡니다. 남은 Task가 있으면 바꾸지 않고 `false`입니다.
    pub fn finish(&self) -> Result<bool, PlanError> {
        if self.worker_tasks()?.iter().any(|t| !t.status.is_terminal()) {
            return Ok(false);
        }
        self.set_status(PlanStatus::Completed)?;
        Ok(true)
    }

    pub fn status(&self) -> Result<PlanStatus, PlanError> {
        Ok(self.plan()?.0.status)
    }

    /// Plan 상태를 바꿉니다. 이미 그 상태면 아무것도 쓰지 않습니다.
    pub fn set_status(&self, status: PlanStatus) -> Result<(), PlanError> {
        let (mut plan, version) = self.plan()?;
        if plan.status == status {
            return Ok(());
        }
        plan.status = status;
        plan.updated_at = crate::integration::timestamp();
        self.store
            .apply(WriteBatch::new(vec![StateWrite::Plan {
                plan,
                expected_version: Some(version),
            }]))
            .map(|_| ())
            .map_err(store_error)
    }

    /// 마스터의 질문이 Plan을 끝낼 수 있는 시점(모든 Task 종료)이면 끝내는 선택지를 붙입니다.
    pub(super) fn with_finish_option(
        &self,
        mut payload: AskUserPayload,
    ) -> Result<AskUserPayload, PlanError> {
        let tasks = self.worker_tasks()?;
        if !tasks.is_empty()
            && tasks.iter().all(|t| t.status.is_terminal())
            && !payload.options.iter().any(|o| o == FINISH_PLAN_OPTION)
        {
            payload.options.push(FINISH_PLAN_OPTION.into());
        }
        Ok(payload)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(fingerprint: &str) -> PlanView {
        PlanView {
            open: true,
            busy: false,
            actionable: true,
            finished: false,
            fingerprint: fingerprint.into(),
        }
    }

    fn rejected() -> PlanTurn {
        PlanTurn {
            run_id: "run".into(),
            run_status: RunStatus::Succeeded,
            text: String::new(),
            outcome: DecisionOutcome::Rejected {
                decision_id: "d".into(),
                idempotency_key: "k".into(),
                rejection: telos_schema::DecisionRejection {
                    code: telos_schema::RejectionCode::PermissionDenied,
                    message: "not permitted".into(),
                    field: Some("/tasks/0".into()),
                },
                replayed: false,
                recorded_at: "2026-01-01T00:00:00Z".into(),
            },
        }
    }

    #[test]
    fn rejections_are_fed_back_and_then_stop_with_a_question() {
        let mut progress = AutoProgress::default();
        for _ in 1..MAX_STALLED_TURNS {
            progress.turn_finished("a", "a", &rejected());
            let NextStep::Turn(text) = progress.next(&view("a")) else {
                panic!("the reason goes back to the master");
            };
            assert!(text.contains("not permitted (field /tasks/0)"), "{text}");
        }
        progress.turn_finished("a", "a", &rejected());
        let NextStep::Ask(question) = progress.next(&view("a")) else {
            panic!("repeated rejections stop");
        };
        assert!(question.reason.contains("not permitted"));
        // 진전이 있거나 사용자가 답하면 다시 셉니다.
        progress.user_input();
        assert!(matches!(progress.next(&view("a")), NextStep::Turn(_)));
    }

    #[test]
    fn waiting_work_holds_the_next_turn_until_the_state_changes() {
        let mut progress = AutoProgress::default();
        let busy = |fingerprint: &str, actionable| PlanView {
            busy: true,
            actionable,
            ..view(fingerprint)
        };
        assert_eq!(progress.next(&busy("a", false)), NextStep::Wait);
        // 실행 중인 Task가 있어도 시작할 수 있는 Task가 있으면 이어 갑니다.
        assert!(matches!(progress.next(&busy("a", true)), NextStep::Turn(_)));
        progress.turn_finished("a", "a", &rejected());
        assert_eq!(progress.next(&busy("a", true)), NextStep::Wait);
        assert!(matches!(progress.next(&busy("b", true)), NextStep::Turn(_)));
        let closed = PlanView {
            open: false,
            ..view("c")
        };
        assert_eq!(progress.next(&closed), NextStep::Wait);
    }

    #[test]
    fn turn_failures_and_the_turn_limit_ask_the_user() {
        let mut progress = AutoProgress::default();
        progress.turn_failed("provider is gone");
        let NextStep::Ask(question) = progress.next(&view("a")) else {
            panic!("a failed turn is not retried");
        };
        assert_eq!(question.reason, "provider is gone");
        progress.user_input();
        for _ in 0..MAX_AUTO_TURNS {
            assert!(matches!(progress.next(&view("a")), NextStep::Turn(_)));
        }
        assert!(matches!(progress.next(&view("a")), NextStep::Ask(_)));
    }
}
