//! PH1-WORKSPACE: none·directory 모드, Writer 소유권, 정리와 보존, 재시작 (Spec §10, WS-01·02, §14.3).

#[path = "fixtures/workspace/mod.rs"]
mod support;

use support::*;
use telos_core::persistence::Store;
use telos_core::workspace::{WorkspaceError, WorkspaceManager};
use telos_schema::*;

// WS-01: `none`은 쓰기 위치와 잠금이 없습니다.
#[tokio::test]
async fn none_mode_has_no_root_and_no_lock() {
    let env = Env::plain("none");
    let record = env
        .manager
        .prepare(&task("t1", WorkspaceMode::None, false), "run-1")
        .await
        .unwrap();
    assert_eq!(record.workspace_id, "ws-t1");
    assert_eq!(record.mode, WorkspaceMode::None);
    assert_eq!(record.root_path, None);
    assert_eq!(record.state, WorkspaceState::Active);
    assert_eq!(record.host_id, HOST);
    assert!(env.db.locks().unwrap().is_empty());
    assert_eq!(env.db.workspace("ws-t1").unwrap(), Some(record));
}

// WS-02: 쓰기 `directory`는 상태 디렉터리 아래 전용 폴더와 Writer 잠금을 받습니다.
#[tokio::test]
async fn directory_writer_owns_its_folder_exclusively() {
    let env = Env::plain("dir-writer");
    let t1 = task("t1", WorkspaceMode::Directory, false);
    let record = env.manager.prepare(&t1, "run-1").await.unwrap();
    let dir = root(&record);
    assert!(dir.is_dir());
    assert!(dir.ends_with("state/workspaces/ws-t1") || dir.ends_with(r"state\workspaces\ws-t1"));
    assert!(!dir.to_string_lossy().starts_with(r"\\?\"));
    let locks = env.db.locks().unwrap();
    assert_eq!(locks.len(), 1);
    assert_eq!(locks[0].mode, LockMode::Writer);
    assert_eq!(locks[0].holder_run_id, "run-1");

    // 같은 Task의 다음 Run도 앞 Run이 끝나기 전에는 쓸 수 없습니다.
    assert!(matches!(
        env.manager.prepare(&t1, "run-2").await,
        Err(WorkspaceError::LockConflict { .. })
    ));
    // 다른 Task가 같은 Workspace에 쓰려고 하면 거부합니다.
    let mut other = task("t2", WorkspaceMode::Directory, false);
    other.spec.workspace.workspace_id = Some("ws-t1".into());
    assert!(matches!(
        env.manager.prepare(&other, "run-3").await,
        Err(WorkspaceError::LockConflict { .. })
    ));
    // 앞 Run이 끝나면 같은 Workspace를 이어 씁니다.
    env.finish_run("run-1");
    let again = env.manager.prepare(&t1, "run-2").await.unwrap();
    assert_eq!(root(&again), dir);
    assert_eq!(again.created_by_run_id, "run-1");
}

// 읽기 Task는 원본 폴더를 쓰고 Reader끼리는 함께 잡습니다.
#[tokio::test]
async fn read_only_directory_uses_the_project_and_readers_share() {
    let env = Env::plain("dir-reader");
    write(&env.project.join("notes.md"), "n");
    let a = env
        .manager
        .prepare(&task("r1", WorkspaceMode::Directory, true), "run-1")
        .await
        .unwrap();
    let b = env
        .manager
        .prepare(&task("r2", WorkspaceMode::Directory, true), "run-2")
        .await
        .unwrap();
    assert!(root(&a).join("notes.md").is_file());
    assert_eq!(root(&a), root(&b));
    assert!(a.read_only);
    assert!(
        env.db
            .locks()
            .unwrap()
            .iter()
            .all(|l| l.mode == LockMode::Reader)
    );
}

#[tokio::test]
async fn other_hosts_and_p1_modes_are_rejected() {
    let env = Env::plain("reject");
    let mut remote = task("t1", WorkspaceMode::Directory, false);
    remote.spec.workspace.host_id = "host-b".into();
    assert!(matches!(
        env.manager.prepare(&remote, "run-1").await,
        Err(WorkspaceError::SourceChanged { .. })
    ));
    for mode in [WorkspaceMode::Sandbox, WorkspaceMode::Remote] {
        assert!(matches!(
            env.manager.prepare(&task("t2", mode, false), "run-2").await,
            Err(WorkspaceError::Git { .. })
        ));
    }
    assert!(env.db.locks().unwrap().is_empty());
    assert_eq!(env.db.workspace("ws-t2").unwrap(), None);
    // Git이 아닌 폴더에서 `git-worktree`를 요청하면 원본 상태 문제로 알립니다.
    assert!(matches!(
        env.manager
            .prepare(&task("t3", WorkspaceMode::GitWorktree, false), "run-3")
            .await,
        Err(WorkspaceError::SourceChanged { .. })
    ));
    assert!(env.db.locks().unwrap().is_empty());
}

// §10: 사용 중(잠금)인 Workspace는 지우지 않고 `Retained`로 두며, 끝나면 정리합니다.
#[tokio::test]
async fn release_keeps_locked_workspaces_and_cleans_finished_ones() {
    let env = Env::plain("release-dir");
    let t1 = task("t1", WorkspaceMode::Directory, false);
    let record = env.manager.prepare(&t1, "run-1").await.unwrap();
    let dir = root(&record);
    write(&dir.join("out.txt"), "x");
    env.manager.release("ws-t1").await.unwrap();
    assert_eq!(
        env.db.workspace("ws-t1").unwrap().unwrap().state,
        WorkspaceState::Retained
    );
    assert!(dir.join("out.txt").is_file());
    env.finish_run("run-1");
    env.manager.release("ws-t1").await.unwrap();
    assert_eq!(
        env.db.workspace("ws-t1").unwrap().unwrap().state,
        WorkspaceState::Cleaned
    );
    assert!(!dir.exists());
    // 다시 정리해도 아무 일도 하지 않습니다.
    env.manager.release("ws-t1").await.unwrap();
    // 정리된 Workspace를 다시 준비하면 새 폴더를 만듭니다.
    let fresh = env.manager.prepare(&t1, "run-2").await.unwrap();
    assert_eq!(fresh.state, WorkspaceState::Active);
    assert!(root(&fresh).is_dir());
    assert!(!root(&fresh).join("out.txt").exists());
}

// 읽기 Workspace(원본)를 정리해도 원본 파일은 지우지 않습니다.
#[tokio::test]
async fn releasing_a_read_only_workspace_never_deletes_the_project() {
    let env = Env::plain("release-reader");
    write(&env.project.join("keep.md"), "k");
    env.manager
        .prepare(&task("r1", WorkspaceMode::Directory, true), "run-1")
        .await
        .unwrap();
    env.finish_run("run-1");
    env.manager.release("ws-r1").await.unwrap();
    assert!(env.project.join("keep.md").is_file());
}

// OPS-01: Core를 다시 열어도 Workspace 기록과 잠금이 남고, 같은 Workspace를 이어 씁니다.
#[tokio::test]
async fn records_and_locks_survive_restart() {
    let env = Env::plain("restart");
    let t1 = task("t1", WorkspaceMode::Directory, false);
    let record = env.manager.prepare(&t1, "run-1").await.unwrap();
    let env = env.reopen();
    assert_eq!(env.db.workspace("ws-t1").unwrap(), Some(record.clone()));
    // 앞 Run의 잠금은 재시작으로 풀리지 않습니다(대조 전까지 넘겨받지 않음, §14.3).
    assert!(matches!(
        env.manager.prepare(&t1, "run-2").await,
        Err(WorkspaceError::LockConflict { .. })
    ));
    env.finish_run("run-1");
    let again = env.manager.prepare(&t1, "run-2").await.unwrap();
    assert_eq!(again.root_path, record.root_path);
}
