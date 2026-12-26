//! PH1-ARTIFACT: 내용 해시 저장·불변 Version·Checksum·상한·참조 수명 (Spec §5.3, §10, H0 D2, ART-01·03).

#[path = "fixtures/artifact/mod.rs"]
mod support;

use std::sync::Arc;

use support::*;
use telos_core::artifact::{
    ArtifactError, ArtifactStore, FsArtifactOptions, FsArtifactStore, artifacts_dir,
};
use telos_core::persistence::{SqliteStore, Store, core_db_path};
use telos_schema::*;

// ART-01·03: 등록한 내용을 그대로 읽고, Checksum·저장 위치·크기를 계약 형식으로 기록합니다.
#[test]
fn bytes_round_trip_with_contract_fields() {
    let env = Env::new("round-trip");
    let v = env
        .artifacts
        .put_bytes(meta("task-1", "run-1", "summary"), b"hello artifact")
        .unwrap();
    let hex = v.checksum.strip_prefix("sha256:").unwrap();
    assert_eq!(hex.len(), 64);
    assert_eq!(v.storage_uri, format!("artifact://sha256/{hex}"));
    assert_eq!(v.size_bytes, 14);
    assert_eq!(v.task_id, "task-1");
    assert_eq!(v.run_id, "run-1");
    assert_eq!(v.output_name, "summary");
    assert_eq!(
        env.artifacts.read(&vref(&v), 0, 1024).unwrap(),
        b"hello artifact"
    );
    // 일부 읽기와 범위 밖 읽기
    assert_eq!(env.artifacts.read(&vref(&v), 6, 3).unwrap(), b"art");
    assert_eq!(env.artifacts.read(&vref(&v), 10, 100).unwrap(), b"fact");
    assert!(env.artifacts.read(&vref(&v), 99, 10).unwrap().is_empty());
    // 저장소에 Version 기록이 남습니다.
    assert_eq!(env.db.artifact_version(&vref(&v)).unwrap(), Some(v.clone()));
    assert_eq!(env.db.task_artifacts("task-1").unwrap(), vec![v]);
}

// H0 D2: 같은 내용은 한 번만 저장하지만 Version 기록은 따로 둡니다.
#[test]
fn same_content_shares_storage_but_not_version_records() {
    let env = Env::new("dedup");
    let a = env
        .artifacts
        .put_bytes(meta("task-1", "run-1", "out"), b"same")
        .unwrap();
    let b = env
        .artifacts
        .put_bytes(meta("task-2", "run-2", "out"), b"same")
        .unwrap();
    assert_eq!(a.checksum, b.checksum);
    assert_ne!(a.version_id, b.version_id);
    assert_ne!(a.artifact_id, b.artifact_id);
    assert_eq!(env.content_files(), 1);
    // 기존 Artifact의 새 Version
    let mut next = meta("task-1", "run-3", "out");
    next.artifact_id = Some(a.artifact_id.clone());
    let c = env.artifacts.put_bytes(next, b"changed").unwrap();
    assert_eq!(c.artifact_id, a.artifact_id);
    assert_ne!(c.version_id, a.version_id);
    assert_eq!(env.artifacts.read(&vref(&a), 0, 64).unwrap(), b"same");
    assert_eq!(env.artifacts.read(&vref(&c), 0, 64).unwrap(), b"changed");
}

// §5.3: 파일은 복사해 고정합니다. 원본 Workspace 파일이 바뀌어도 Version 내용은 그대로입니다.
#[test]
fn file_is_copied_and_later_edits_do_not_change_the_version() {
    let env = Env::new("file-copy");
    let ws = env.workspace();
    let path = ws.join("report.md");
    std::fs::write(&path, "first").unwrap();
    let v = env
        .artifacts
        .put_file(meta("task-1", "run-1", "report"), &path)
        .unwrap();
    std::fs::write(&path, "second, longer").unwrap();
    assert_eq!(env.artifacts.read(&vref(&v), 0, 64).unwrap(), b"first");
    // 없는 파일과 디렉터리
    assert!(matches!(
        env.artifacts
            .put_file(meta("task-1", "run-1", "report"), &ws.join("missing.md")),
        Err(ArtifactError::NotFound { .. })
    ));
    assert!(matches!(
        env.artifacts
            .put_file(meta("task-1", "run-1", "report"), &ws),
        Err(ArtifactError::NotFound { .. })
    ));
}

// ART-01: 텍스트·파일·JSON·Diff를 같은 방식으로 등록·조회합니다.
#[test]
fn json_and_diff_kinds_are_registered_and_read() {
    let env = Env::new("kinds");
    let mut json = meta("task-1", "run-1", "data");
    json.kind = ArtifactKind::Structured;
    json.content_type = "application/json".into();
    let j = env.artifacts.put_bytes(json, br#"{"ok":true}"#).unwrap();
    let mut diff = meta("task-1", "run-1", "diff");
    diff.kind = ArtifactKind::Diff;
    diff.content_type = "text/x-diff".into();
    diff.source_revision = Some("0123abcd".into());
    let d = env
        .artifacts
        .put_bytes(diff, b"--- a/x\n+++ b/x\n@@ -1 +1 @@\n-a\n+b\n")
        .unwrap();
    assert_eq!(j.kind, ArtifactKind::Structured);
    assert_eq!(d.kind, ArtifactKind::Diff);
    assert_eq!(d.source_revision.as_deref(), Some("0123abcd"));
    let read: serde_json::Value =
        serde_json::from_slice(&env.artifacts.read(&vref(&j), 0, 64).unwrap()).unwrap();
    assert_eq!(read, serde_json::json!({"ok": true}));
}

// H0 D2: 상한을 넘으면 등록을 거부하고 Version·내용·임시 파일을 남기지 않습니다.
#[test]
fn over_limit_is_rejected_without_leftovers() {
    let env = Env::with(
        "limit",
        FsArtifactOptions {
            max_bytes: 8,
            ..FsArtifactOptions::default()
        },
    );
    assert_eq!(
        env.artifacts
            .put_bytes(meta("task-1", "run-1", "out"), b"123456789"),
        Err(ArtifactError::TooLarge {
            size_bytes: 9,
            limit: 8
        })
    );
    let path = env.workspace().join("big.bin");
    std::fs::write(&path, vec![7u8; 20]).unwrap();
    assert!(matches!(
        env.artifacts
            .put_file(meta("task-1", "run-1", "out"), &path),
        Err(ArtifactError::TooLarge { size_bytes: 20, .. })
    ));
    // 상한과 같은 크기는 받습니다.
    env.artifacts
        .put_bytes(meta("task-1", "run-1", "out"), b"12345678")
        .unwrap();
    assert_eq!(env.db.task_artifacts("task-1").unwrap().len(), 1);
    assert_eq!(env.content_files(), 1);
    let tmp = artifacts_dir(&env.dir.path("state")).join("tmp");
    assert_eq!(std::fs::read_dir(tmp).unwrap().count(), 0);
}

// ART-03: 읽을 때 Checksum을 확인하고, 내용이 바뀌거나 없어지면 손상으로 알립니다.
#[test]
fn tampered_or_missing_content_is_reported_as_corrupt() {
    let env = Env::new("corrupt");
    let v = env
        .artifacts
        .put_bytes(meta("task-1", "run-1", "out"), b"original")
        .unwrap();
    let path = env.artifacts.content_path(&v.checksum).unwrap();
    std::fs::write(&path, "tampered").unwrap();
    assert!(matches!(
        env.artifacts.read(&vref(&v), 0, 64),
        Err(ArtifactError::Corrupt { .. })
    ));
    // 같은 크기로 바꿔도 Checksum으로 잡습니다.
    std::fs::write(&path, "0riginal").unwrap();
    assert!(matches!(
        env.artifacts.read(&vref(&v), 0, 64),
        Err(ArtifactError::Corrupt { .. })
    ));
    std::fs::remove_file(&path).unwrap();
    assert!(matches!(
        env.artifacts.read(&vref(&v), 0, 64),
        Err(ArtifactError::Corrupt { .. })
    ));
    // 같은 내용을 다시 등록하면 온전한 내용으로 바뀝니다.
    env.artifacts
        .put_bytes(meta("task-1", "run-2", "out"), b"original")
        .unwrap();
    assert_eq!(env.artifacts.read(&vref(&v), 0, 64).unwrap(), b"original");
}

#[test]
fn unknown_versions_are_not_found() {
    let env = Env::new("unknown");
    let missing = ArtifactVersionRef {
        artifact_id: "artifact-x".into(),
        version_id: "artifact-version-x".into(),
    };
    assert!(matches!(
        env.artifacts.read(&missing, 0, 1),
        Err(ArtifactError::NotFound { .. })
    ));
    assert!(matches!(
        env.artifacts.add_reference(
            &missing,
            ArtifactHolder::RunInput {
                run_id: "run-1".into()
            }
        ),
        Err(ArtifactError::NotFound { .. })
    ));
}

// ART-03, §10: 참조가 남은 Version의 내용은 정리하지 않고, 참조 없는 내용만 지웁니다.
#[test]
fn garbage_collection_keeps_referenced_content() {
    let env = Env::no_grace("gc");
    let kept = env
        .artifacts
        .put_bytes(meta("task-1", "run-1", "out"), b"kept")
        .unwrap();
    let shared_a = env
        .artifacts
        .put_bytes(meta("task-1", "run-1", "a"), b"shared")
        .unwrap();
    let shared_b = env
        .artifacts
        .put_bytes(meta("task-2", "run-2", "b"), b"shared")
        .unwrap();
    let dropped = env
        .artifacts
        .put_bytes(meta("task-1", "run-1", "tmp"), b"dropped")
        .unwrap();
    env.artifacts
        .add_reference(&vref(&kept), task_result(&kept))
        .unwrap();
    // 같은 참조를 다시 붙여도 하나만 남습니다.
    env.artifacts
        .add_reference(&vref(&kept), task_result(&kept))
        .unwrap();
    assert_eq!(env.db.artifact_references(&vref(&kept)).unwrap().len(), 1);
    // 같은 내용의 다른 Version 하나만 참조돼도 내용은 남습니다.
    env.artifacts
        .add_reference(
            &vref(&shared_b),
            ArtifactHolder::Validation {
                validation_id: "val-1".into(),
            },
        )
        .unwrap();
    assert_eq!(env.content_files(), 3);
    assert_eq!(env.artifacts.collect_garbage().unwrap(), 1);
    assert_eq!(env.content_files(), 2);
    assert_eq!(env.artifacts.read(&vref(&kept), 0, 64).unwrap(), b"kept");
    assert_eq!(
        env.artifacts.read(&vref(&shared_a), 0, 64).unwrap(),
        b"shared"
    );
    assert!(matches!(
        env.artifacts.read(&vref(&dropped), 0, 64),
        Err(ArtifactError::Corrupt { .. })
    ));
    // 다시 돌려도 지울 것이 없습니다.
    assert_eq!(env.artifacts.collect_garbage().unwrap(), 0);
}

// 등록 직후 참조를 붙이기 전의 내용은 유예 시간 동안 정리하지 않습니다.
#[test]
fn fresh_unreferenced_content_survives_within_grace() {
    let env = Env::new("grace");
    let v = env
        .artifacts
        .put_bytes(meta("task-1", "run-1", "out"), b"fresh")
        .unwrap();
    assert_eq!(env.artifacts.collect_garbage().unwrap(), 0);
    assert_eq!(env.artifacts.read(&vref(&v), 0, 64).unwrap(), b"fresh");
}

// OPS-01: Core를 다시 열어도 Version 기록·참조·내용이 그대로입니다.
#[test]
fn versions_and_references_survive_reopen() {
    let dir = TempDir::new("reopen");
    let state = dir.path("state");
    let v = {
        let db = Arc::new(SqliteStore::open(&core_db_path(&state)).unwrap());
        let artifacts = FsArtifactStore::open(
            artifacts_dir(&state),
            db.clone() as Arc<dyn Store>,
            FsArtifactOptions::default(),
        )
        .unwrap();
        let v = artifacts
            .put_bytes(meta("task-1", "run-1", "out"), b"durable")
            .unwrap();
        artifacts
            .add_reference(
                &vref(&v),
                ArtifactHolder::RunInput {
                    run_id: "run-2".into(),
                },
            )
            .unwrap();
        v
    };
    let db = Arc::new(SqliteStore::open(&core_db_path(&state)).unwrap());
    let artifacts = FsArtifactStore::open(
        artifacts_dir(&state),
        db.clone() as Arc<dyn Store>,
        FsArtifactOptions::default(),
    )
    .unwrap();
    assert_eq!(artifacts.read(&vref(&v), 0, 64).unwrap(), b"durable");
    assert_eq!(db.artifact_references(&vref(&v)).unwrap().len(), 1);
    assert_eq!(
        db.referenced_artifact_checksums().unwrap(),
        vec![v.checksum.clone()]
    );
}
