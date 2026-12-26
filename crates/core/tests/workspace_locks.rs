//! PH1-WORKSPACE: 일반 자원 잠금 (Spec §9.1, §14.3, GIT-02).

#[path = "fixtures/workspace/mod.rs"]
mod support;

use support::*;
use telos_core::persistence::{StateWrite, Store, WriteBatch};
use telos_core::workspace::{WorkspaceError, WorkspaceManager};
use telos_schema::*;

fn named(id: &str) -> LockResource {
    LockResource::Named {
        resource_id: id.into(),
    }
}

#[tokio::test]
async fn writer_excludes_everyone_and_readers_share() {
    let env = Env::plain("locks-modes");
    let writer = env
        .manager
        .acquire(named("device"), LockMode::Writer, "t1")
        .await
        .unwrap();
    for mode in [LockMode::Writer, LockMode::Reader] {
        assert!(matches!(
            env.manager.acquire(named("device"), mode, "t2").await,
            Err(WorkspaceError::LockConflict { .. })
        ));
    }
    // 다른 자원은 영향이 없습니다.
    env.manager
        .acquire(named("port-8080"), LockMode::Writer, "t2")
        .await
        .unwrap();
    env.manager.release_lock(&writer).await.unwrap();

    let a = env
        .manager
        .acquire(named("device"), LockMode::Reader, "t1")
        .await
        .unwrap();
    let b = env
        .manager
        .acquire(named("device"), LockMode::Reader, "t2")
        .await
        .unwrap();
    assert_ne!(a.lock_id, b.lock_id);
    assert!(matches!(
        env.manager
            .acquire(named("device"), LockMode::Writer, "t3")
            .await,
        Err(WorkspaceError::LockConflict { .. })
    ));
    env.manager.release_lock(&a).await.unwrap();
    env.manager.release_lock(&b).await.unwrap();
    env.manager
        .acquire(named("device"), LockMode::Writer, "t3")
        .await
        .unwrap();
}

// §14.3: 이전 세대의 해제는 거부합니다.
#[tokio::test]
async fn release_with_a_stale_epoch_is_rejected() {
    let env = Env::plain("locks-epoch");
    let lock = env
        .manager
        .acquire(named("device"), LockMode::Writer, "t1")
        .await
        .unwrap();
    let mut stale = lock.clone();
    stale.owner_epoch = lock.owner_epoch + 1;
    assert!(env.manager.release_lock(&stale).await.is_err());
    assert_eq!(env.db.locks().unwrap().len(), 1);
    env.manager.release_lock(&lock).await.unwrap();
    assert!(env.db.locks().unwrap().is_empty());
}

// §14.3: 기한이 지난 잠금도 대조 전에는 넘겨받지 않습니다.
#[tokio::test]
async fn an_expired_lock_is_not_taken_over() {
    let env = Env::plain("locks-expired");
    let mut lock = env
        .manager
        .acquire(named("device"), LockMode::Writer, "t1")
        .await
        .unwrap();
    env.manager.release_lock(&lock).await.unwrap();
    lock.lock_id = "lock-expired".into();
    lock.expires_at = Some("2000-01-01T00:00:00Z".into());
    env.db
        .apply(WriteBatch::new(vec![StateWrite::AcquireLock { lock }]))
        .unwrap();
    assert!(matches!(
        env.manager
            .acquire(named("device"), LockMode::Writer, "t2")
            .await,
        Err(WorkspaceError::LockConflict { .. })
    ));
}

// Workspace 잠금도 같은 저장소 잠금이며, 재시작 뒤에도 남습니다.
#[tokio::test]
async fn locks_survive_restart() {
    let env = Env::plain("locks-restart");
    env.manager
        .acquire(named("device"), LockMode::Writer, "t1")
        .await
        .unwrap();
    let env = env.reopen();
    assert!(matches!(
        env.manager
            .acquire(named("device"), LockMode::Reader, "t2")
            .await,
        Err(WorkspaceError::LockConflict { .. })
    ));
}
