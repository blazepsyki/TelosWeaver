//! PH1-ARTIFACT: 보고된 출력의 등록, Workspace 밖·주입 경로 거부, 출력 계약 검사 (Spec §5.2, §10, ART-01·02).

#[path = "fixtures/artifact/mod.rs"]
mod support;

use support::*;
use telos_core::artifact::{
    ArtifactStore, OutputError, OutputIssue, OutputOrigin, check_output_contract,
    normalize_relative, register_reported_outputs,
};
use telos_core::persistence::Store;
use telos_schema::*;

fn file(name: &str, path: &str) -> ReportedOutput {
    ReportedOutput::WorkspaceFile {
        output_name: name.into(),
        relative_path: path.into(),
    }
}

fn inline(name: &str, content_type: &str, text: &str) -> ReportedOutput {
    ReportedOutput::Inline {
        output_name: name.into(),
        content_type: content_type.into(),
        text: text.into(),
    }
}

// ART-01, DELEG-06: 파일·본문 출력을 계약의 종류로 등록하고, 파일은 상대 경로를 출처로 적습니다.
#[test]
fn reported_outputs_become_immutable_versions() {
    let env = Env::new("register");
    let ws = env.workspace();
    std::fs::create_dir_all(ws.join("docs")).unwrap();
    std::fs::write(ws.join("docs/report.md"), "# report").unwrap();
    let mut data = output("data", ArtifactKind::Structured);
    data.content_type = Some("application/json".into());
    let task = spec(
        "task-1",
        vec![
            output("report", ArtifactKind::Document),
            output("summary", ArtifactKind::Text),
            data,
        ],
    );
    let origin = OutputOrigin {
        task: &task,
        run_id: "run-1",
        workspace_root: Some(&ws),
        source_revision: None,
    };
    let versions = register_reported_outputs(
        &env.artifacts,
        origin,
        &[
            file("report", "docs\\report.md"),
            inline("summary", "text/markdown", "done"),
        ],
    )
    .unwrap();
    assert_eq!(versions.len(), 2);
    let report = &versions[0];
    assert_eq!(report.kind, ArtifactKind::Document);
    assert_eq!(report.content_type, "text/plain");
    assert_eq!(report.source_revision.as_deref(), Some("docs/report.md"));
    assert_eq!(report.task_revision, 1);
    assert_eq!(versions[1].content_type, "text/markdown");
    // 등록 뒤 Workspace 파일이 바뀌어도 Version은 그대로
    std::fs::write(ws.join("docs/report.md"), "# changed").unwrap();
    assert_eq!(
        env.artifacts.read(&vref(report), 0, 64).unwrap(),
        b"# report"
    );
    // Git Workspace는 고정 Commit을 출처로 적습니다.
    std::fs::write(ws.join("data.json"), r#"{"n":1}"#).unwrap();
    let pinned = register_reported_outputs(
        &env.artifacts,
        OutputOrigin {
            source_revision: Some("abc123"),
            ..origin
        },
        &[file("data", "./data.json")],
    )
    .unwrap();
    assert_eq!(pinned[0].source_revision.as_deref(), Some("abc123"));
    assert_eq!(pinned[0].content_type, "application/json");
}

// 보고 하나라도 틀리면 아무것도 등록하지 않습니다.
#[test]
fn one_bad_output_registers_nothing() {
    let env = Env::new("atomic");
    let ws = env.workspace();
    std::fs::write(ws.join("a.txt"), "a").unwrap();
    let task = spec("task-1", vec![output("a", ArtifactKind::Text)]);
    let origin = OutputOrigin {
        task: &task,
        run_id: "run-1",
        workspace_root: Some(&ws),
        source_revision: None,
    };
    assert_eq!(
        register_reported_outputs(
            &env.artifacts,
            origin,
            &[file("a", "a.txt"), inline("b", "text/plain", "x")]
        ),
        Err(OutputError::UnknownOutput {
            output_name: "b".into()
        })
    );
    assert!(env.db.task_artifacts("task-1").unwrap().is_empty());
    assert_eq!(env.content_files(), 0);
}

// §10: 절대 경로·`..`·드라이브·주입 경로(`.agents/`)는 거부합니다.
#[test]
fn paths_outside_the_workspace_or_injected_are_rejected() {
    for bad in [
        "../secret.txt",
        "a/../../secret.txt",
        "/etc/passwd",
        "C:/Windows/win.ini",
        "C:secret",
        "",
        ".",
    ] {
        assert!(
            matches!(
                normalize_relative(bad),
                Err(OutputError::PathOutsideWorkspace { .. })
            ),
            "{bad}"
        );
    }
    for injected in [
        ".agents/plugins/telos/mcp_config.json",
        ".agents",
        ".AGENTS/x",
    ] {
        assert!(
            matches!(
                normalize_relative(injected),
                Err(OutputError::InjectedPath { .. })
            ),
            "{injected}"
        );
    }
    assert_eq!(normalize_relative("./a\\b/c.txt").unwrap(), "a/b/c.txt");
    assert_eq!(normalize_relative("a/./b").unwrap(), "a/b");
    // `..`로 시작하는 일반 이름은 받습니다.
    assert_eq!(normalize_relative("..notes/x").unwrap(), "..notes/x");

    let env = Env::new("outside");
    let ws = env.workspace();
    std::fs::write(env.dir.path("secret.txt"), "secret").unwrap();
    let task = spec("task-1", vec![output("a", ArtifactKind::Text)]);
    let origin = OutputOrigin {
        task: &task,
        run_id: "run-1",
        workspace_root: Some(&ws),
        source_revision: None,
    };
    assert!(matches!(
        register_reported_outputs(&env.artifacts, origin, &[file("a", "../secret.txt")]),
        Err(OutputError::PathOutsideWorkspace { .. })
    ));
    assert!(matches!(
        register_reported_outputs(&env.artifacts, origin, &[file("a", "missing.txt")]),
        Err(OutputError::NotAFile { .. })
    ));
    std::fs::create_dir_all(ws.join("dir")).unwrap();
    assert!(matches!(
        register_reported_outputs(&env.artifacts, origin, &[file("a", "dir")]),
        Err(OutputError::NotAFile { .. })
    ));
}

// §10 "Symlink 등 우회": Workspace 안의 링크가 밖을 가리키면 거부합니다.
// Windows에서 Symlink를 만들 권한이 없으면 이 부분은 건너뜁니다.
#[test]
fn symlink_escaping_the_workspace_is_rejected() {
    let env = Env::new("symlink");
    let ws = env.workspace();
    let outside = env.dir.path("outside.txt");
    std::fs::write(&outside, "outside").unwrap();
    std::fs::create_dir_all(ws.join(".agents")).unwrap();
    std::fs::write(ws.join(".agents/token"), "t").unwrap();
    #[cfg(unix)]
    let made = std::os::unix::fs::symlink(&outside, ws.join("link.txt")).is_ok()
        && std::os::unix::fs::symlink(ws.join(".agents/token"), ws.join("inner.txt")).is_ok();
    #[cfg(windows)]
    let made = std::os::windows::fs::symlink_file(&outside, ws.join("link.txt")).is_ok()
        && std::os::windows::fs::symlink_file(ws.join(".agents/token"), ws.join("inner.txt"))
            .is_ok();
    if !made {
        eprintln!("symlink creation not permitted; skipped");
        return;
    }
    let task = spec("task-1", vec![output("a", ArtifactKind::Text)]);
    let origin = OutputOrigin {
        task: &task,
        run_id: "run-1",
        workspace_root: Some(&ws),
        source_revision: None,
    };
    assert!(matches!(
        register_reported_outputs(&env.artifacts, origin, &[file("a", "link.txt")]),
        Err(OutputError::PathOutsideWorkspace { .. })
    ));
    assert!(matches!(
        register_reported_outputs(&env.artifacts, origin, &[file("a", "inner.txt")]),
        Err(OutputError::InjectedPath { .. })
    ));
}

#[test]
fn file_outputs_need_a_workspace_and_the_contract_path() {
    let env = Env::new("contract-path");
    let ws = env.workspace();
    std::fs::write(ws.join("other.md"), "x").unwrap();
    let mut report = output("report", ArtifactKind::Document);
    report.relative_path = Some("docs/report.md".into());
    let task = spec("task-1", vec![report]);
    let origin = OutputOrigin {
        task: &task,
        run_id: "run-1",
        workspace_root: Some(&ws),
        source_revision: None,
    };
    assert_eq!(
        register_reported_outputs(&env.artifacts, origin, &[file("report", "other.md")]),
        Err(OutputError::PathMismatch {
            output_name: "report".into(),
            expected: "docs/report.md".into()
        })
    );
    assert_eq!(
        register_reported_outputs(
            &env.artifacts,
            OutputOrigin {
                workspace_root: None,
                ..origin
            },
            &[file("report", "docs/report.md")]
        ),
        Err(OutputError::NoWorkspace {
            output_name: "report".into()
        })
    );
}

// ART-01: JSON 출력은 JSON이어야 합니다.
#[test]
fn json_outputs_must_parse() {
    let env = Env::new("json");
    let task = spec(
        "task-1",
        vec![
            output("data", ArtifactKind::Structured),
            output("text", ArtifactKind::Text),
        ],
    );
    let origin = OutputOrigin {
        task: &task,
        run_id: "run-1",
        workspace_root: None,
        source_revision: None,
    };
    assert_eq!(
        register_reported_outputs(
            &env.artifacts,
            origin,
            &[inline("data", "application/json", "{not json")]
        ),
        Err(OutputError::InvalidJson {
            output_name: "data".into()
        })
    );
    assert_eq!(
        register_reported_outputs(
            &env.artifacts,
            origin,
            &[inline("text", "application/json; charset=utf-8", "[1,")]
        ),
        Err(OutputError::InvalidJson {
            output_name: "text".into()
        })
    );
    let ok = register_reported_outputs(
        &env.artifacts,
        origin,
        &[inline("data", "application/json", r#"{"a":[1,2]}"#)],
    )
    .unwrap();
    assert_eq!(ok[0].kind, ArtifactKind::Structured);
}

fn version(name: &str, kind: ArtifactKind, content_type: &str) -> ArtifactVersion {
    ArtifactVersion {
        artifact_id: format!("a-{name}"),
        version_id: format!("v-{name}"),
        task_id: "task-1".into(),
        task_revision: 1,
        run_id: "run-1".into(),
        output_name: name.into(),
        kind,
        content_type: content_type.into(),
        storage_uri: "artifact://sha256/00".into(),
        checksum: "sha256:00".into(),
        size_bytes: 1,
        source_revision: None,
        created_at: AT.into(),
    }
}

// §10 "산출물의 이름·개수·형식 계약": 실행 성공과 별개로 계약을 검사합니다 (§5.3).
#[test]
fn output_contract_check_reports_each_problem() {
    let mut json = output("data", ArtifactKind::Structured);
    json.content_type = Some("application/json".into());
    let mut logs = output("logs", ArtifactKind::File);
    logs.required = false;
    logs.min_count = 0;
    logs.max_count = 2;
    let contracts = vec![output("report", ArtifactKind::Document), json, logs];

    let good = vec![
        version("report", ArtifactKind::Document, "text/markdown"),
        version(
            "data",
            ArtifactKind::Structured,
            "application/json; charset=utf-8",
        ),
    ];
    assert!(check_output_contract(&contracts, &good).is_empty());

    let bad = vec![
        version("data", ArtifactKind::Text, "text/plain"),
        version("logs", ArtifactKind::File, "text/plain"),
        version("logs", ArtifactKind::File, "text/plain"),
        version("logs", ArtifactKind::File, "text/plain"),
        version("extra", ArtifactKind::Text, "text/plain"),
    ];
    assert_eq!(
        check_output_contract(&contracts, &bad),
        vec![
            OutputIssue::Missing {
                output_name: "report".into()
            },
            OutputIssue::KindMismatch {
                output_name: "data".into(),
                expected: ArtifactKind::Structured,
                found: ArtifactKind::Text
            },
            OutputIssue::ContentTypeMismatch {
                output_name: "data".into(),
                expected: "application/json".into(),
                found: "text/plain".into()
            },
            OutputIssue::Count {
                output_name: "logs".into(),
                found: 3,
                min: 0,
                max: 2
            },
            OutputIssue::Unexpected {
                output_name: "extra".into()
            },
        ]
    );
}

// 본문 출력의 Content Type이 계약과 다르면 등록하지 않고 기대한 형식을 알려 줍니다.
#[test]
fn inline_outputs_must_use_the_contract_content_type() {
    let env = Env::new("content-type");
    let mut answer = output("answer", ArtifactKind::Text);
    answer.content_type = Some("text/markdown".into());
    let task = spec("task-1", vec![answer]);
    let report = |content_type: &str| {
        register_reported_outputs(
            &env.artifacts,
            OutputOrigin {
                task: &task,
                run_id: "run-1",
                workspace_root: None,
                source_revision: None,
            },
            &[inline("answer", content_type, "done")],
        )
    };
    assert_eq!(
        report("text/plain").unwrap_err(),
        OutputError::ContentTypeMismatch {
            output_name: "answer".into(),
            expected: "text/markdown".into(),
            found: "text/plain".into(),
        }
    );
    assert!(report("text/markdown; charset=utf-8").is_ok());
}
