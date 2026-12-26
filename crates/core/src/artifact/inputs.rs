//! 입력 연결(`InputBinding`) 해석 (Spec §5.2·§6.1, ART-02, DELEG-06의 P0).
//!
//! - `artifact`: 지정한 Version이 있는지 확인합니다.
//! - `task-output`: Producer Task Revision의 결과로 **채택된** Version 중 Output 이름이 같은 것을 고릅니다.
//!   채택은 `ArtifactHolder::TaskResult` 참조로 판단합니다. 같은 Revision의 서로 다른 Run 결과가 함께 채택돼 있으면
//!   어느 쪽인지 정할 수 없으므로 충돌입니다.
//! - 해석한 Version은 Run 입력으로 고정하고, 문제는 `InputIssue`로 돌려줍니다. 막는 문제(`blocking`)가 있으면
//!   Context Snapshot이 실행을 보류합니다 (§6.1).

use std::collections::{BTreeSet, HashSet};

use telos_schema::{
    ArtifactHolder, ArtifactVersionRef, InputBinding, InputIssue, InputIssueKind, ResolvedInput,
};

use crate::persistence::{Store, StoreError};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InputResolution {
    pub inputs: Vec<ResolvedInput>,
    pub issues: Vec<InputIssue>,
}

/// 입력 연결 목록을 해석합니다. 저장소 오류는 그대로 돌려주고 호출자가 실행을 보류합니다.
pub fn resolve_inputs(
    store: &dyn Store,
    bindings: &[InputBinding],
) -> Result<InputResolution, StoreError> {
    let mut out = InputResolution::default();
    let mut names = HashSet::new();
    for binding in bindings {
        let name = match binding {
            InputBinding::Artifact { name, .. } | InputBinding::TaskOutput { name, .. } => name,
        };
        if !names.insert(name.clone()) {
            out.issues.push(issue(
                InputIssueKind::Conflict,
                name,
                "같은 이름의 입력 연결이 여럿입니다",
                true,
            ));
            continue;
        }
        match binding {
            InputBinding::Artifact { name, r#ref } => {
                if store.artifact_version(r#ref)?.is_some() {
                    out.inputs.push(ResolvedInput {
                        name: name.clone(),
                        version: r#ref.clone(),
                        producer_task_id: None,
                        producer_task_revision: None,
                    });
                } else {
                    out.issues.push(issue(
                        InputIssueKind::Missing,
                        name,
                        &format!(
                            "Artifact Version {}/{}이 없습니다",
                            r#ref.artifact_id, r#ref.version_id
                        ),
                        true,
                    ));
                }
            }
            InputBinding::TaskOutput {
                name,
                producer_task_id,
                producer_task_revision,
                output_name,
            } => resolve_task_output(
                store,
                name,
                producer_task_id,
                *producer_task_revision,
                output_name,
                &mut out,
            )?,
        }
    }
    Ok(out)
}

fn resolve_task_output(
    store: &dyn Store,
    name: &str,
    producer: &str,
    revision: u32,
    output_name: &str,
    out: &mut InputResolution,
) -> Result<(), StoreError> {
    let Some(task) = store.task(producer)? else {
        out.issues.push(issue(
            InputIssueKind::Missing,
            name,
            &format!("Producer Task {producer}가 없습니다"),
            true,
        ));
        return Ok(());
    };
    let mut accepted = Vec::new();
    let mut runs = BTreeSet::new();
    let mut unaccepted = 0;
    for version in store.task_artifacts(producer)? {
        if version.task_revision != revision || version.output_name != output_name {
            continue;
        }
        let target = ArtifactVersionRef {
            artifact_id: version.artifact_id.clone(),
            version_id: version.version_id.clone(),
        };
        let chosen = store.artifact_references(&target)?.iter().any(|r| {
            matches!(&r.holder, ArtifactHolder::TaskResult { task_id, task_revision, run_id }
                if task_id == producer && *task_revision == revision && *run_id == version.run_id)
        });
        if chosen {
            runs.insert(version.run_id.clone());
            accepted.push(target);
        } else {
            unaccepted += 1;
        }
    }
    if accepted.is_empty() {
        let detail = if unaccepted > 0 {
            format!(
                "{producer} Revision {revision}의 출력 {output_name}은 등록됐지만 결과로 채택되지 않았습니다"
            )
        } else {
            format!("{producer} Revision {revision}에 출력 {output_name}이 없습니다")
        };
        out.issues
            .push(issue(InputIssueKind::Missing, name, &detail, true));
        return Ok(());
    }
    if runs.len() > 1 {
        out.issues.push(issue(
            InputIssueKind::Conflict,
            name,
            &format!(
                "{producer} Revision {revision}의 출력 {output_name}이 서로 다른 Run({})에서 채택됐습니다",
                runs.into_iter().collect::<Vec<_>>().join(", ")
            ),
            true,
        ));
        return Ok(());
    }
    // 연결이 고정한 Revision보다 Producer가 새 Revision이면 알리되 막지는 않습니다(고정한 Revision의 결과는 유효).
    if task.spec.revision > revision {
        out.issues.push(issue(
            InputIssueKind::Stale,
            name,
            &format!(
                "{producer}는 Revision {}까지 바뀌었지만 이 입력은 Revision {revision}의 결과입니다",
                task.spec.revision
            ),
            false,
        ));
    }
    for target in accepted {
        out.inputs.push(ResolvedInput {
            name: name.to_string(),
            version: target,
            producer_task_id: Some(producer.to_string()),
            producer_task_revision: Some(revision),
        });
    }
    Ok(())
}

fn issue(kind: InputIssueKind, subject: &str, detail: &str, blocking: bool) -> InputIssue {
    InputIssue {
        kind,
        subject: subject.to_string(),
        detail: detail.to_string(),
        blocking,
    }
}
