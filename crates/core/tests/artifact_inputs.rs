//! PH1-ARTIFACT: Output 이름·Producer 기반 입력 연결 해석 (Spec §5.2, §6.1, ART-02, DELEG-06).

#[path = "fixtures/artifact/mod.rs"]
mod support;

use support::*;
use telos_core::artifact::{ArtifactStore, resolve_inputs};
use telos_schema::*;

fn from_task(name: &str, producer: &str, revision: u32, output: &str) -> InputBinding {
    InputBinding::TaskOutput {
        name: name.into(),
        producer_task_id: producer.into(),
        producer_task_revision: revision,
        output_name: output.into(),
    }
}

fn kinds(issues: &[InputIssue]) -> Vec<(InputIssueKind, bool)> {
    issues.iter().map(|i| (i.kind, i.blocking)).collect()
}

#[test]
fn explicit_artifact_binding_must_exist() {
    let env = Env::new("explicit");
    let v = env
        .artifacts
        .put_bytes(meta("task-1", "run-1", "out"), b"x")
        .unwrap();
    let missing = ArtifactVersionRef {
        artifact_id: "artifact-x".into(),
        version_id: "artifact-version-x".into(),
    };
    let r = resolve_inputs(
        env.db.as_ref(),
        &[
            InputBinding::Artifact {
                name: "given".into(),
                r#ref: vref(&v),
            },
            InputBinding::Artifact {
                name: "gone".into(),
                r#ref: missing,
            },
        ],
    )
    .unwrap();
    assert_eq!(r.inputs.len(), 1);
    assert_eq!(r.inputs[0].name, "given");
    assert_eq!(r.inputs[0].version, vref(&v));
    assert_eq!(r.inputs[0].producer_task_id, None);
    assert_eq!(kinds(&r.issues), vec![(InputIssueKind::Missing, true)]);
    assert_eq!(r.issues[0].subject, "gone");
}

// ART-02: Producer Revision의 결과로 채택된(TaskResult 참조) Version만 입력으로 씁니다.
#[test]
fn task_output_binding_uses_the_accepted_result() {
    let env = Env::new("accepted");
    env.put_task(spec("producer", vec![output("report", ArtifactKind::Text)]));
    // 실패한 첫 Run의 출력(채택 안 됨)과 성공한 둘째 Run의 출력(채택)
    env.artifacts
        .put_bytes(meta("producer", "run-1", "report"), b"draft")
        .unwrap();
    let good = env
        .artifacts
        .put_bytes(meta("producer", "run-2", "report"), b"final")
        .unwrap();
    env.artifacts
        .put_bytes(meta("producer", "run-2", "notes"), b"other output")
        .unwrap();
    env.artifacts
        .add_reference(&vref(&good), task_result(&good))
        .unwrap();
    let r = resolve_inputs(
        env.db.as_ref(),
        &[from_task("input", "producer", 1, "report")],
    )
    .unwrap();
    assert!(r.issues.is_empty(), "{:?}", r.issues);
    assert_eq!(
        r.inputs,
        vec![ResolvedInput {
            name: "input".into(),
            version: vref(&good),
            producer_task_id: Some("producer".into()),
            producer_task_revision: Some(1),
        }]
    );
}

#[test]
fn missing_or_unaccepted_outputs_block() {
    let env = Env::new("missing");
    env.put_task(spec("producer", vec![output("report", ArtifactKind::Text)]));
    env.artifacts
        .put_bytes(meta("producer", "run-1", "report"), b"draft")
        .unwrap();
    let r = resolve_inputs(
        env.db.as_ref(),
        &[
            from_task("unaccepted", "producer", 1, "report"),
            from_task("absent", "producer", 1, "summary"),
            from_task("other-revision", "producer", 2, "report"),
            from_task("no-producer", "ghost", 1, "report"),
        ],
    )
    .unwrap();
    assert!(r.inputs.is_empty());
    assert_eq!(kinds(&r.issues), vec![(InputIssueKind::Missing, true); 4]);
    assert!(
        r.issues[0].detail.contains("채택되지"),
        "{}",
        r.issues[0].detail
    );
}

// 같은 Revision의 서로 다른 Run 결과가 함께 채택돼 있으면 정할 수 없습니다.
#[test]
fn results_accepted_from_two_runs_conflict() {
    let env = Env::new("conflict");
    env.put_task(spec("producer", vec![output("report", ArtifactKind::Text)]));
    for run in ["run-1", "run-2"] {
        let v = env
            .artifacts
            .put_bytes(meta("producer", run, "report"), run.as_bytes())
            .unwrap();
        env.artifacts
            .add_reference(&vref(&v), task_result(&v))
            .unwrap();
    }
    let r = resolve_inputs(
        env.db.as_ref(),
        &[from_task("input", "producer", 1, "report")],
    )
    .unwrap();
    assert!(r.inputs.is_empty());
    assert_eq!(kinds(&r.issues), vec![(InputIssueKind::Conflict, true)]);
}

// 여러 개를 허용하는 출력은 같은 Run의 Version을 모두 넘깁니다. 이름이 겹치는 연결은 충돌입니다.
#[test]
fn multi_version_outputs_and_duplicate_names() {
    let env = Env::new("multi");
    env.put_task(spec("producer", vec![output("logs", ArtifactKind::File)]));
    let mut refs = Vec::new();
    for text in ["a", "b"] {
        let v = env
            .artifacts
            .put_bytes(meta("producer", "run-1", "logs"), text.as_bytes())
            .unwrap();
        env.artifacts
            .add_reference(&vref(&v), task_result(&v))
            .unwrap();
        refs.push(vref(&v));
    }
    let r = resolve_inputs(
        env.db.as_ref(),
        &[
            from_task("logs", "producer", 1, "logs"),
            from_task("logs", "producer", 1, "logs"),
        ],
    )
    .unwrap();
    assert_eq!(
        r.inputs
            .iter()
            .map(|i| i.version.clone())
            .collect::<Vec<_>>(),
        refs
    );
    assert_eq!(kinds(&r.issues), vec![(InputIssueKind::Conflict, true)]);
}

// Producer가 새 Revision으로 바뀌었으면 알리지만, 고정한 Revision의 결과는 계속 씁니다.
#[test]
fn newer_producer_revision_is_reported_as_stale() {
    let env = Env::new("stale");
    let mut producer = spec("producer", vec![output("report", ArtifactKind::Text)]);
    producer.revision = 2;
    env.put_task(producer);
    let v = env
        .artifacts
        .put_bytes(meta("producer", "run-1", "report"), b"rev1")
        .unwrap();
    env.artifacts
        .add_reference(&vref(&v), task_result(&v))
        .unwrap();
    let r = resolve_inputs(
        env.db.as_ref(),
        &[from_task("input", "producer", 1, "report")],
    )
    .unwrap();
    assert_eq!(r.inputs.len(), 1);
    assert_eq!(kinds(&r.issues), vec![(InputIssueKind::Stale, false)]);
}
