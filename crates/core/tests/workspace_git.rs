//! PH1-WORKSPACE: `git-worktree` 기준 기록·고정·Diff·반영·정리 (Spec §10, GIT-01~08, H0 D9).

#[path = "fixtures/workspace/mod.rs"]
mod support;

use std::path::Path;

use support::*;
use telos_core::artifact::ArtifactStore;
use telos_core::persistence::Store;
use telos_core::workspace::{DIFF_OUTPUT_NAME, WorkspaceError, WorkspaceManager};
use telos_schema::*;

fn writer(id: &str) -> TaskRecord {
    task(id, WorkspaceMode::GitWorktree, false)
}

fn approve(workspace_id: &str, revision: &str, branch: &str) -> SourceMergeRequest {
    SourceMergeRequest {
        workspace_id: workspace_id.into(),
        source_branch: branch.into(),
        approved_revision: revision.into(),
        approval_id: "approval-1".into(),
    }
}

fn head(dir: &Path) -> String {
    git(dir, &["rev-parse", "HEAD"])
}

fn branch_exists(dir: &Path, branch: &str) -> bool {
    std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args([
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("refs/heads/{branch}"),
        ])
        .output()
        .unwrap()
        .status
        .success()
}

/// Worktree에서 파일 하나를 바꾸고 고정합니다.
async fn change_and_freeze(env: &Env, ws: &str, root: &Path, file: &str, text: &str) -> String {
    write(&root.join(file), text);
    env.manager.freeze(ws, "change").await.unwrap()
}

// GIT-01·02: 기준을 기록하고, 원본 작업 트리는 건드리지 않으며, 같은 Workspace에 두 Writer가 들어오지 못합니다.
#[tokio::test]
async fn prepare_records_the_baseline_and_isolates_the_source() {
    let env = Env::git_repo("git-prepare");
    let base = head(&env.project);
    write(&env.project.join("README.md"), "staged\n");
    git(&env.project, &["add", "README.md"]);
    write(&env.project.join("src/lib.txt"), "unstaged\n");
    write(&env.project.join("scratch.txt"), "untracked\n");

    let record = env.manager.prepare(&writer("t1"), "run-1").await.unwrap();
    let baseline = record.baseline.clone().unwrap();
    assert_eq!(baseline.base_commit, base);
    assert_eq!(baseline.branch.as_deref(), Some("master"));
    assert_eq!(baseline.staged, vec!["README.md".to_string()]);
    assert_eq!(baseline.unstaged, vec!["src/lib.txt".to_string()]);
    assert_eq!(baseline.untracked, vec!["scratch.txt".to_string()]);
    assert_eq!(record.branch.as_deref(), Some("telos/ws-t1"));

    let wt = root(&record);
    assert!(wt.ends_with("state/worktrees/ws-t1") || wt.ends_with(r"state\worktrees\ws-t1"));
    assert_eq!(head(&wt), base);
    // Worktree는 기준 Commit에서 시작하고, 원본의 미반영 변경은 따라오지 않습니다.
    assert_eq!(
        std::fs::read_to_string(wt.join("README.md")).unwrap(),
        "readme\n"
    );
    assert!(!wt.join("scratch.txt").exists());
    // 원본은 그대로입니다.
    assert_eq!(
        git(&env.project, &["symbolic-ref", "--short", "HEAD"]),
        "master"
    );
    assert_eq!(
        std::fs::read_to_string(env.project.join("src/lib.txt")).unwrap(),
        "unstaged\n"
    );
    assert!(env.project.join("scratch.txt").is_file());

    assert!(matches!(
        env.manager.prepare(&writer("t1"), "run-2").await,
        Err(WorkspaceError::LockConflict { .. })
    ));
}

// GIT-04·08: 고정은 주입 경로를 빼고 Commit하며 다시 해도 같은 Revision입니다. Diff는 고정 뒤에만 만듭니다.
#[tokio::test]
async fn freeze_and_diff_cover_every_change_kind() {
    let env = Env::git_repo("git-diff");
    write(&env.project.join("notes.txt"), "a\nb\nc\n");
    git(&env.project, &["add", "-A"]);
    git(&env.project, &["commit", "-q", "-m", "notes"]);
    let task = writer("t1");
    env.put_task(&task);
    let record = env.manager.prepare(&task, "run-1").await.unwrap();
    let wt = root(&record);

    write(&wt.join("new.txt"), "new\n");
    write(&wt.join("notes.txt"), "a\nB\nc\n");
    std::fs::remove_file(wt.join("README.md")).unwrap();
    std::fs::rename(wt.join("src/lib.txt"), wt.join("src/moved.txt")).unwrap();
    write(&wt.join(".agents/skills/x/SKILL.md"), "injected\n");

    assert!(matches!(
        env.manager.diff("ws-t1").await,
        Err(WorkspaceError::SourceChanged { .. })
    ));

    let frozen = env.manager.freeze("ws-t1", "work").await.unwrap();
    assert_ne!(frozen, record.baseline.as_ref().unwrap().base_commit);
    assert_eq!(env.manager.freeze("ws-t1", "again").await.unwrap(), frozen);
    let tracked = git(&wt, &["ls-tree", "-r", "--name-only", "HEAD"]);
    assert!(!tracked.contains(".agents"), "{tracked}");
    assert_eq!(git(&wt, &["log", "-1", "--format=%an"]), "TelosWeaver");

    let summary = env.manager.diff("ws-t1").await.unwrap();
    assert_eq!(summary.target_revision, frozen);
    assert_eq!(
        summary.base_revision,
        record.baseline.as_ref().unwrap().base_commit
    );
    for change in [
        FileChange::Added {
            path: "new.txt".into(),
        },
        FileChange::Modified {
            path: "notes.txt".into(),
        },
        FileChange::Deleted {
            path: "README.md".into(),
        },
        FileChange::Renamed {
            from: "src/lib.txt".into(),
            path: "src/moved.txt".into(),
        },
    ] {
        assert!(summary.files.contains(&change), "{:?}", summary.files);
    }
    assert_eq!(summary.files.len(), 4, "{:?}", summary.files);

    let patch = env.artifacts.read(&summary.diff, 0, 1 << 20).unwrap();
    let patch = String::from_utf8(patch).unwrap();
    assert!(patch.contains("+B"), "{patch}");
    assert!(!patch.contains(".agents"));
    let version = env.db.artifact_version(&summary.diff).unwrap().unwrap();
    assert_eq!(version.output_name, DIFF_OUTPUT_NAME);
    assert_eq!(version.kind, ArtifactKind::Diff);
    assert_eq!(version.source_revision.as_deref(), Some(frozen.as_str()));
    assert_eq!(version.run_id, "run-1");
}

// GIT-05·08: 승인한 정확한 Revision만, 깨끗한 원본에만 Merge Commit으로 반영합니다.
#[tokio::test]
async fn merge_requires_the_exact_approved_head() {
    let env = Env::git_repo("git-merge-rules");
    let record = env.manager.prepare(&writer("t1"), "run-1").await.unwrap();
    let wt = root(&record);
    let first = change_and_freeze(&env, "ws-t1", &wt, "a.txt", "1\n").await;
    let second = change_and_freeze(&env, "ws-t1", &wt, "a.txt", "2\n").await;
    let source_head = head(&env.project);

    for (revision, why) in [
        (first.as_str(), "stale"),
        (&second[..12], "abbreviated"),
        ("0000000000000000000000000000000000000000", "unknown"),
    ] {
        assert!(
            matches!(
                env.manager
                    .merge(approve("ws-t1", revision, "master"))
                    .await,
                Err(WorkspaceError::MergeRejected { .. })
            ),
            "{why}"
        );
    }
    write(&wt.join("a.txt"), "3\n");
    assert!(matches!(
        env.manager.merge(approve("ws-t1", &second, "master")).await,
        Err(WorkspaceError::MergeRejected { .. })
    ));
    write(&wt.join("a.txt"), "2\n");
    assert!(matches!(
        env.manager
            .merge(approve("ws-t1", &second, "missing"))
            .await,
        Err(WorkspaceError::MergeRejected { .. })
    ));
    assert_eq!(head(&env.project), source_head);
    // 반영 시도는 잠금을 남기지 않습니다(Run 잠금만 남음).
    assert!(
        env.db
            .locks()
            .unwrap()
            .iter()
            .all(|l| l.holder_run_id == "run-1")
    );
}

// 꺼내 둔 원본 Branch: 추적 파일 변경이 있으면 거부하고, 깨끗하면 두 부모 Merge Commit을 만들며 추적하지 않는 파일은 둡니다.
#[tokio::test]
async fn merge_into_the_checked_out_branch() {
    let env = Env::git_repo("git-merge-checkout");
    let record = env.manager.prepare(&writer("t1"), "run-1").await.unwrap();
    let wt = root(&record);
    let approved = change_and_freeze(&env, "ws-t1", &wt, "feature.txt", "f\n").await;
    let before = head(&env.project);

    write(&env.project.join("README.md"), "user edit\n");
    assert!(matches!(
        env.manager
            .merge(approve("ws-t1", &approved, "master"))
            .await,
        Err(WorkspaceError::SourceChanged { .. })
    ));
    git(&env.project, &["checkout", "--", "README.md"]);
    write(&env.project.join("mine.txt"), "untracked\n");

    let result = env
        .manager
        .merge(approve("ws-t1", &approved, "master"))
        .await
        .unwrap();
    assert_eq!(result.merged_revision, approved);
    assert_eq!(result.source_branch, "master");
    assert_eq!(head(&env.project), result.merge_commit);
    let parents = git(&env.project, &["rev-list", "--parents", "-n", "1", "HEAD"]);
    assert_eq!(
        parents,
        format!("{} {before} {approved}", result.merge_commit)
    );
    let message = git(&env.project, &["log", "-1", "--format=%B"]);
    assert!(message.contains("Telos-Workspace: ws-t1"), "{message}");
    assert!(message.contains("Telos-Approval: approval-1"), "{message}");
    assert!(message.contains(&format!("Telos-Revision: {approved}")));
    assert!(env.project.join("feature.txt").is_file());
    assert!(env.project.join("mine.txt").is_file());

    // 이미 들어 있는 Revision은 다시 합치지 않습니다.
    assert!(env.manager.contains("master", &approved).await.unwrap());
    let again = env
        .manager
        .merge(approve("ws-t1", &approved, "master"))
        .await
        .unwrap();
    assert_eq!(again.merge_commit, result.merge_commit);
    assert_eq!(head(&env.project), result.merge_commit);
}

// 꺼내지 않은 Branch는 작업 트리 없이 반영하고, 충돌은 거부하며 원본을 바꾸지 않습니다.
#[tokio::test]
async fn merge_into_other_branches_and_conflicts() {
    let env = Env::git_repo("git-merge-tree");
    let record = env.manager.prepare(&writer("t1"), "run-1").await.unwrap();
    let wt = root(&record);
    let approved = change_and_freeze(&env, "ws-t1", &wt, "src/lib.txt", "one\nTASK\nthree\n").await;

    // 충돌하는 `side` Branch(꺼내지 않음)
    write(&env.project.join("src/lib.txt"), "one\nUSER\nthree\n");
    git(&env.project, &["commit", "-q", "-am", "user change"]);
    git(&env.project, &["branch", "side"]);
    git(&env.project, &["reset", "-q", "--hard", "HEAD~1"]);
    git(&env.project, &["branch", "release"]);
    let side = git(&env.project, &["rev-parse", "side"]);
    let master = head(&env.project);

    assert!(matches!(
        env.manager.merge(approve("ws-t1", &approved, "side")).await,
        Err(WorkspaceError::MergeConflict { files }) if files == ["src/lib.txt"]
    ));
    assert_eq!(git(&env.project, &["rev-parse", "side"]), side);

    let result = env
        .manager
        .merge(approve("ws-t1", &approved, "release"))
        .await
        .unwrap();
    assert_eq!(
        git(&env.project, &["rev-parse", "release"]),
        result.merge_commit
    );
    assert_eq!(
        git(
            &env.project,
            &["rev-parse", &format!("{}^2", result.merge_commit)]
        ),
        approved
    );
    assert_eq!(
        git(
            &env.project,
            &["show", &format!("{}:src/lib.txt", result.merge_commit)]
        ),
        "one\nTASK\nthree"
    );
    // 꺼내 둔 `master`와 작업 트리는 그대로입니다.
    assert_eq!(head(&env.project), master);
    assert_eq!(
        std::fs::read_to_string(env.project.join("src/lib.txt")).unwrap(),
        "one\ntwo\nthree\n"
    );

    // 꺼내 둔 Branch에서 충돌하면 Merge를 되돌립니다.
    write(&env.project.join("src/lib.txt"), "one\nMASTER\nthree\n");
    git(&env.project, &["commit", "-q", "-am", "master change"]);
    let master = head(&env.project);
    assert!(matches!(
        env.manager
            .merge(approve("ws-t1", &approved, "master"))
            .await,
        Err(WorkspaceError::MergeConflict { files }) if files == ["src/lib.txt"]
    ));
    assert_eq!(head(&env.project), master);
    assert_eq!(git(&env.project, &["status", "--porcelain"]), "");
}

// 원본을 읽는 Run이 있으면 반영하지 않습니다(Named `workspace-source` Reader/Writer).
#[tokio::test]
async fn merge_waits_for_source_readers() {
    let env = Env::git_repo("git-merge-reader");
    let record = env.manager.prepare(&writer("t1"), "run-1").await.unwrap();
    let wt = root(&record);
    let approved = change_and_freeze(&env, "ws-t1", &wt, "f.txt", "f\n").await;

    let reader = env
        .manager
        .prepare(&task("r1", WorkspaceMode::GitWorktree, true), "run-r")
        .await
        .unwrap();
    assert_eq!(reader.branch, None);
    assert!(root(&reader).join("README.md").is_file());
    let before = head(&env.project);
    assert!(matches!(
        env.manager
            .merge(approve("ws-t1", &approved, "master"))
            .await,
        Err(WorkspaceError::LockConflict { .. })
    ));
    assert_eq!(head(&env.project), before);

    env.finish_run("run-r");
    env.manager
        .merge(approve("ws-t1", &approved, "master"))
        .await
        .unwrap();
}

// §10: 정리 결과. 사용 중·미고정은 보존, 반영된 Branch는 지우고, 반영 안 된 Branch는 남겨 다시 꺼냅니다.
#[tokio::test]
async fn release_retains_or_cleans_by_state() {
    let env = Env::git_repo("git-release");
    let record = env.manager.prepare(&writer("t1"), "run-1").await.unwrap();
    let wt = root(&record);

    // 사용 중
    env.manager.release("ws-t1").await.unwrap();
    assert_eq!(
        env.db.workspace("ws-t1").unwrap().unwrap().state,
        WorkspaceState::Retained
    );
    env.finish_run("run-1");

    // 고정하지 않은 변경
    write(&wt.join("draft.txt"), "draft\n");
    env.manager.release("ws-t1").await.unwrap();
    assert_eq!(
        env.db.workspace("ws-t1").unwrap().unwrap().state,
        WorkspaceState::Retained
    );
    assert!(wt.join("draft.txt").is_file());

    // 고정했지만 반영하지 않음: Worktree는 지우고 Branch는 남깁니다.
    let frozen = env.manager.freeze("ws-t1", "draft").await.unwrap();
    env.manager.release("ws-t1").await.unwrap();
    assert_eq!(
        env.db.workspace("ws-t1").unwrap().unwrap().state,
        WorkspaceState::Cleaned
    );
    assert!(!wt.exists());
    assert!(branch_exists(&env.project, "telos/ws-t1"));
    assert!(!git(&env.project, &["worktree", "list"]).contains("ws-t1"));

    // 다시 준비하면 남긴 Branch를 꺼냅니다.
    let again = env.manager.prepare(&writer("t1"), "run-2").await.unwrap();
    assert_eq!(head(&root(&again)), frozen);
    assert!(root(&again).join("draft.txt").is_file());

    // 반영한 뒤 정리하면 Branch도 지웁니다.
    env.manager
        .merge(approve("ws-t1", &frozen, "master"))
        .await
        .unwrap();
    env.finish_run("run-2");
    env.manager.release("ws-t1").await.unwrap();
    assert!(!branch_exists(&env.project, "telos/ws-t1"));
    assert!(env.project.join("draft.txt").is_file());
}

// 변경 없이 끝난 Worktree는 기준 Commit 그대로이므로 Branch까지 지웁니다.
#[tokio::test]
async fn release_of_an_untouched_worktree_removes_the_branch() {
    let env = Env::git_repo("git-release-clean");
    let record = env.manager.prepare(&writer("t1"), "run-1").await.unwrap();
    env.finish_run("run-1");
    env.manager.release("ws-t1").await.unwrap();
    assert!(!root(&record).exists());
    assert!(!branch_exists(&env.project, "telos/ws-t1"));
}

// Worktree가 기록한 Branch에서 벗어나면 다시 쓰지 않습니다.
#[tokio::test]
async fn reuse_checks_the_worktree_branch() {
    let env = Env::git_repo("git-reuse");
    let record = env.manager.prepare(&writer("t1"), "run-1").await.unwrap();
    env.finish_run("run-1");
    git(&root(&record), &["checkout", "-q", "--detach"]);
    assert!(matches!(
        env.manager.prepare(&writer("t1"), "run-2").await,
        Err(WorkspaceError::SourceChanged { .. })
    ));
    assert!(env.db.locks().unwrap().is_empty());
}
