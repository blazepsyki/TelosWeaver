//! 마스터의 사용자 질문(`ask_user`, §4.2·§17 Approval / Intervention, UI-03).
//!
//! 질문과 답은 저장소의 멱등 기록에 한 번씩 씁니다(scope `user-question`, `user-question-answer`). 질문 ID는 Plan마다
//! `<Plan ID>-q<번호>`이고 1부터 차례로 붙입니다. 목록은 1번부터 기록이 없을 때까지 읽습니다. 같은 질문에 두 번째로
//! 답하면 저장소가 거부하므로 답은 한 번만 반영됩니다. 질문 기록은 Journal 정리와 관계없이 남습니다.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use telos_schema::{
    AskUserPayload, IdempotencyRecord, JournalKind, JournalScope, JsonObject, args_digest,
};

use crate::persistence::{StateWrite, Store, StoreError, WriteBatch};

pub const QUESTION_SCOPE: &str = "user-question";
pub const ANSWER_SCOPE: &str = "user-question-answer";
/// Plan을 끝내는 선택지입니다. 모든 Task가 끝난 뒤의 질문에 Core가 붙이고, 고르면 마스터 Turn 없이 Plan을 `Completed`로 둡니다.
pub const FINISH_PLAN_OPTION: &str = "계획 완료";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UserQuestion {
    pub question_id: String,
    pub plan_id: String,
    pub question: String,
    pub reason: String,
    pub options: Vec<String>,
    pub related_task_ids: Vec<String>,
    /// 질문을 연 마스터 결정의 멱등 키. Core가 자동 진행을 멈추며 연 질문은 `core:auto-progress`입니다.
    pub decision_key: String,
    pub created_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UserAnswer {
    pub question_id: String,
    pub text: String,
    pub answered_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QuestionError {
    NotFound(String),
    AlreadyAnswered(String),
    Store(String),
}

fn store_error(e: StoreError) -> QuestionError {
    QuestionError::Store(format!("{e:?}"))
}

fn object<T: Serialize>(value: &T) -> JsonObject {
    match serde_json::to_value(value) {
        Ok(Value::Object(map)) => map,
        _ => unreachable!("question records serialize to objects"),
    }
}

fn question_id(plan_id: &str, number: u32) -> String {
    format!("{plan_id}-q{number}")
}

fn read<T: for<'de> Deserialize<'de>>(
    store: &dyn Store,
    scope: &str,
    key: &str,
) -> Result<Option<T>, QuestionError> {
    store
        .idempotency(scope, key)
        .map_err(store_error)?
        .map(|record| {
            serde_json::from_value(Value::Object(record.result))
                .map_err(|e| QuestionError::Store(format!("stored record is unreadable: {e}")))
        })
        .transpose()
}

/// 질문을 엽니다. 호출자는 Plan마다 결정을 한 번에 하나씩 집행합니다(번호가 겹치지 않음).
pub fn open(
    store: &dyn Store,
    plan_id: &str,
    payload: &AskUserPayload,
    decision_key: &str,
) -> Result<UserQuestion, QuestionError> {
    let mut number = 1;
    while store
        .idempotency(QUESTION_SCOPE, &question_id(plan_id, number))
        .map_err(store_error)?
        .is_some()
    {
        number += 1;
    }
    let question = UserQuestion {
        question_id: question_id(plan_id, number),
        plan_id: plan_id.to_owned(),
        question: payload.question.clone(),
        reason: payload.reason.clone(),
        options: payload.options.clone(),
        related_task_ids: payload.related_task_ids.clone(),
        decision_key: decision_key.to_owned(),
        created_at: crate::integration::timestamp(),
    };
    let result = object(&question);
    store
        .apply(WriteBatch::new(vec![
            StateWrite::Idempotency {
                record: IdempotencyRecord {
                    scope: QUESTION_SCOPE.into(),
                    key: question.question_id.clone(),
                    payload_digest: args_digest(&Value::Object(result.clone())),
                    result: result.clone(),
                    created_at: question.created_at.clone(),
                },
            },
            StateWrite::Journal {
                scope: JournalScope {
                    plan_id: Some(plan_id.to_owned()),
                    task_id: None,
                    run_id: None,
                },
                kind: JournalKind::Control,
                payload: {
                    let mut entry = result;
                    entry.insert("event".into(), "user-question-opened".into());
                    entry
                },
            },
        ]))
        .map_err(store_error)?;
    Ok(question)
}

pub fn get(store: &dyn Store, question_id: &str) -> Result<Option<UserQuestion>, QuestionError> {
    read(store, QUESTION_SCOPE, question_id)
}

pub fn answer_of(
    store: &dyn Store,
    question_id: &str,
) -> Result<Option<UserAnswer>, QuestionError> {
    read(store, ANSWER_SCOPE, question_id)
}

/// 답이 없는 질문입니다. 번호 순서입니다.
pub fn open_questions(
    store: &dyn Store,
    plan_id: &str,
) -> Result<Vec<UserQuestion>, QuestionError> {
    let mut open = Vec::new();
    let mut number = 1;
    while let Some(question) = get(store, &question_id(plan_id, number))? {
        if answer_of(store, &question.question_id)?.is_none() {
            open.push(question);
        }
        number += 1;
    }
    Ok(open)
}

/// 답을 남깁니다. 이미 답한 질문이면 `AlreadyAnswered`입니다.
pub fn answer(
    store: &dyn Store,
    question_id: &str,
    text: &str,
) -> Result<(UserQuestion, UserAnswer), QuestionError> {
    let question =
        get(store, question_id)?.ok_or_else(|| QuestionError::NotFound(question_id.to_owned()))?;
    let answer = UserAnswer {
        question_id: question_id.to_owned(),
        text: text.to_owned(),
        answered_at: crate::integration::timestamp(),
    };
    let result = object(&answer);
    let written = store.apply(WriteBatch::new(vec![
        StateWrite::Idempotency {
            record: IdempotencyRecord {
                scope: ANSWER_SCOPE.into(),
                key: question_id.to_owned(),
                payload_digest: args_digest(&Value::Object(result.clone())),
                result: result.clone(),
                created_at: answer.answered_at.clone(),
            },
        },
        StateWrite::Journal {
            scope: JournalScope {
                plan_id: Some(question.plan_id.clone()),
                task_id: None,
                run_id: None,
            },
            kind: JournalKind::Control,
            payload: {
                let mut entry = result;
                entry.insert("event".into(), "user-question-answered".into());
                entry
            },
        },
    ]));
    match written {
        Ok(_) => Ok((question, answer)),
        Err(StoreError::IdempotencyReplay { .. } | StoreError::IdempotencyConflict { .. }) => {
            Err(QuestionError::AlreadyAnswered(question_id.to_owned()))
        }
        Err(e) => Err(store_error(e)),
    }
}
