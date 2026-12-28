//! PH1-VALIDATION: StoreApprovalService 통합 시험 (Spec §11.2·§11.3, §13.1, VERIFY-03·07, GIT-05·08, SAFE-05, E2E-05).

#[path = "fixtures/validation/mod.rs"]
mod support;

use support::*;
use telos_core::persistence::{StateWrite, Store};
use telos_core::validation::{ApprovalRequest, ApprovalService, ValidationError};
use telos_schema::*;

fn git_merge_action(target: &str, digest: &str) -> ApprovalAction {
    ApprovalAction {
        action: "git-merge".into(),
        target: target.into(),
        args_digest: digest.into(),
    }
}

// §11.2, §13.1, SAFE-05, VERIFY-03: user_only 승인은 마스터 결정을 Forbidden으로 거부하고 사용자 결정만 수용합니다.
// 또한 masterApprovableActions에 없는 행위도 사용자 전용으로 강제합니다.
#[tokio::test]
async fn approval_user_only_rejects_master_and_enforces_master_approvable_actions() {
    let env = ValidationEnv::plain("appr-user-only");
    env.write_default_user_config("", &[]);
    let v1 = env.put_artifact(
        "t1",
        1,
        "run-1",
        "diff",
        ArtifactKind::Diff,
        "text/x-diff",
        None,
        b"diff-1",
    );

    // 1) 명시적 user_only = true (결과 검토)
    let req = ApprovalRequest {
        kind: ApprovalKind::ResultReview,
        plan_id: PLAN_ID.into(),
        task_id: Some("t1".into()),
        run_id: Some("run-1".into()),
        contract_revision: Some(1),
        targets: vec![v1.clone()],
        action: None,
        user_only: true,
        expires_at: None,
    };
    let pending = env.approvals.request(req).await.unwrap();
    assert_eq!(pending.state, ApprovalState::Pending);
    assert_eq!(pending.state_version, 1);
    assert!(pending.user_only);

    // 마스터가 결정하려 하면 Forbidden, 상태는 Pending 유지
    let err = env
        .approvals
        .decide(
            &pending.approval_id,
            ApprovalActor::Master {
                master_run_id: "run-master".into(),
            },
            ApprovalAnswer::Allow,
        )
        .await;
    assert!(
        matches!(err, Err(ValidationError::Forbidden { .. })),
        "{err:?}"
    );
    assert_eq!(
        env.db
            .approval(&pending.approval_id)
            .unwrap()
            .unwrap()
            .state,
        ApprovalState::Pending
    );

    // 사용자가 허용하면 Granted
    let granted = env
        .approvals
        .decide(
            &pending.approval_id,
            ApprovalActor::User,
            ApprovalAnswer::Allow,
        )
        .await
        .unwrap();
    assert_eq!(granted.state, ApprovalState::Granted);
    assert_eq!(granted.decided_by, Some(ApprovalActor::User));
    assert_eq!(granted.answer, Some(ApprovalAnswer::Allow));
    assert!(granted.decided_at.is_some());

    // 같은 승인에 중복 결정(중복 클릭)은 VersionConflict로 거부합니다.
    assert!(matches!(
        env.approvals
            .decide(
                &pending.approval_id,
                ApprovalActor::User,
                ApprovalAnswer::Deny
            )
            .await,
        Err(ValidationError::VersionConflict { .. })
    ));

    // 2) user_only = false여도 masterApprovableActions에 없는 행위(`git-push`)는 사용자 전용으로 강제합니다 (§13.1).
    let push_action = ApprovalAction {
        action: "git-push".into(),
        target: "origin/master".into(),
        args_digest: "sha256:push1".into(),
    };
    let push_req = env
        .approvals
        .request(ApprovalRequest {
            kind: ApprovalKind::Action,
            plan_id: PLAN_ID.into(),
            task_id: Some("t1".into()),
            run_id: None,
            contract_revision: Some(1),
            targets: vec![v1.clone()],
            action: Some(push_action),
            user_only: false,
            expires_at: None,
        })
        .await
        .unwrap();
    assert!(
        push_req.user_only,
        "action outside masterApprovableActions must be user_only"
    );
    assert!(matches!(
        env.approvals
            .decide(
                &push_req.approval_id,
                ApprovalActor::Master {
                    master_run_id: "run-master".into()
                },
                ApprovalAnswer::Allow
            )
            .await,
        Err(ValidationError::Forbidden { .. })
    ));

    // 3) masterApprovableActions에 있는 `git-merge`이고 user_only = false이면 마스터가 결정할 수 있습니다.
    let merge_action = git_merge_action("master", "sha256:m1");
    let merge_req = env
        .approvals
        .request(ApprovalRequest {
            kind: ApprovalKind::Action,
            plan_id: PLAN_ID.into(),
            task_id: Some("t1".into()),
            run_id: None,
            contract_revision: Some(1),
            targets: vec![v1.clone()],
            action: Some(merge_action.clone()),
            user_only: false,
            expires_at: None,
        })
        .await
        .unwrap();
    assert!(!merge_req.user_only);
    let merge_granted = env
        .approvals
        .decide(
            &merge_req.approval_id,
            ApprovalActor::Master {
                master_run_id: "run-master".into(),
            },
            ApprovalAnswer::Allow,
        )
        .await
        .unwrap();
    assert_eq!(merge_granted.state, ApprovalState::Granted);
    assert!(
        env.approvals
            .consume(
                &merge_req.approval_id,
                std::slice::from_ref(&v1),
                Some(&merge_action),
            )
            .await
            .unwrap()
    );

    // 4) 사용자가 반려(Deny)한 승인은 Denied로 기록되며 소비할 수 없습니다.
    let deny_req = env
        .approvals
        .request(ApprovalRequest {
            kind: ApprovalKind::ResultReview,
            plan_id: PLAN_ID.into(),
            task_id: Some("t1".into()),
            run_id: None,
            contract_revision: Some(1),
            targets: vec![v1.clone()],
            action: None,
            user_only: true,
            expires_at: None,
        })
        .await
        .unwrap();
    let denied = env
        .approvals
        .decide(
            &deny_req.approval_id,
            ApprovalActor::User,
            ApprovalAnswer::Deny,
        )
        .await
        .unwrap();
    assert_eq!(denied.state, ApprovalState::Denied);
    assert!(
        !env.approvals
            .consume(&deny_req.approval_id, &[v1], None)
            .await
            .unwrap()
    );
}

// §11.2: 기한이 지난 승인은 decide·consume 모두 막고 Store에 Expired로 기록합니다.
#[tokio::test]
async fn approval_expiry_blocks_decide_and_consume_and_records_expired() {
    let env = ValidationEnv::plain("appr-expiry");
    env.write_default_user_config("", &[]);
    let v1 = env.put_artifact(
        "t1",
        1,
        "run-1",
        "out",
        ArtifactKind::Text,
        "text/plain",
        None,
        b"payload",
    );

    // 1) decide 전에 만료
    let r1 = env
        .approvals
        .request(ApprovalRequest {
            kind: ApprovalKind::ResultReview,
            plan_id: PLAN_ID.into(),
            task_id: Some("t1".into()),
            run_id: None,
            contract_revision: Some(1),
            targets: vec![v1.clone()],
            action: None,
            user_only: true,
            expires_at: Some("2026-12-27T00:05:00Z".into()),
        })
        .await
        .unwrap();

    // 5분 경과 (BASE_EPOCH_SECS + 300 == 2026-12-27T00:05:00Z)
    env.clock.advance(300);
    assert!(matches!(
        env.approvals
            .decide(&r1.approval_id, ApprovalActor::User, ApprovalAnswer::Allow)
            .await,
        Err(ValidationError::NotAllowed { .. })
    ));
    assert_eq!(
        env.db.approval(&r1.approval_id).unwrap().unwrap().state,
        ApprovalState::Expired
    );

    // 2) Granted 뒤 consume 전에 만료
    let r2 = env
        .approvals
        .request(ApprovalRequest {
            kind: ApprovalKind::ResultReview,
            plan_id: PLAN_ID.into(),
            task_id: Some("t1".into()),
            run_id: None,
            contract_revision: Some(1),
            targets: vec![v1.clone()],
            action: None,
            user_only: true,
            expires_at: Some("2026-12-27T00:10:00Z".into()),
        })
        .await
        .unwrap();
    env.approvals
        .decide(&r2.approval_id, ApprovalActor::User, ApprovalAnswer::Allow)
        .await
        .unwrap();

    env.clock.advance(300); // 이제 00:10:00Z
    assert!(
        !env.approvals
            .consume(&r2.approval_id, &[v1], None)
            .await
            .unwrap()
    );
    assert_eq!(
        env.db.approval(&r2.approval_id).unwrap().unwrap().state,
        ApprovalState::Expired
    );
}

// §11.2: 한 번 쓰는 승인은 정확히 한 번만 consume되며, 동시 consume에서도 하나만 성공합니다.
#[tokio::test]
async fn approval_consume_succeeds_exactly_once() {
    let env = ValidationEnv::plain("appr-consume-once");
    env.write_default_user_config("", &[]);
    let v1 = env.put_artifact(
        "t1",
        1,
        "run-1",
        "diff",
        ArtifactKind::Diff,
        "text/x-diff",
        None,
        b"patch",
    );
    let action = git_merge_action("master", "sha256:abc");

    let req = env
        .approvals
        .request(ApprovalRequest {
            kind: ApprovalKind::Action,
            plan_id: PLAN_ID.into(),
            task_id: Some("t1".into()),
            run_id: None,
            contract_revision: Some(1),
            targets: vec![v1.clone()],
            action: Some(action.clone()),
            user_only: true,
            expires_at: None,
        })
        .await
        .unwrap();

    // Pending 상태에서는 소비 불가
    assert!(
        !env.approvals
            .consume(&req.approval_id, std::slice::from_ref(&v1), Some(&action))
            .await
            .unwrap()
    );

    env.approvals
        .decide(&req.approval_id, ApprovalActor::User, ApprovalAnswer::Allow)
        .await
        .unwrap();

    // 동시 consume 두 번 중 정확히 하나만 true
    let targets = [v1.clone()];
    let (a, b) = tokio::join!(
        env.approvals
            .consume(&req.approval_id, &targets, Some(&action)),
        env.approvals
            .consume(&req.approval_id, &targets, Some(&action)),
    );
    let results = [a.unwrap(), b.unwrap()];
    assert_eq!(results.iter().filter(|&&ok| ok).count(), 1, "{results:?}");

    // 이후 재시도도 false이며 상태는 Consumed
    assert!(
        !env.approvals
            .consume(&req.approval_id, &[v1], Some(&action))
            .await
            .unwrap()
    );
    assert_eq!(
        env.db.approval(&req.approval_id).unwrap().unwrap().state,
        ApprovalState::Consumed
    );
}

// §11.2·§11.3, VERIFY-07, GIT-05·08, E2E-05: 대상 Version·행위·인자 Digest·Policy Revision이 하나라도 다르면
// 실행 직전 consume이 거짓을 돌려주며, 대상 순서는 무관합니다.
#[tokio::test]
async fn approval_rejects_target_action_and_policy_mismatch() {
    let env = ValidationEnv::plain("appr-mismatch");
    env.write_default_user_config("", &[]);
    let v1 = env.put_artifact(
        "t1",
        1,
        "run-1",
        "a",
        ArtifactKind::Text,
        "text/plain",
        None,
        b"one",
    );
    let v2 = env.put_artifact(
        "t1",
        1,
        "run-1",
        "b",
        ArtifactKind::Text,
        "text/plain",
        None,
        b"two",
    );
    let v3 = env.put_artifact(
        "t1",
        1,
        "run-2",
        "b",
        ArtifactKind::Text,
        "text/plain",
        None,
        b"two-revised",
    );
    let action = git_merge_action("master", "sha256:args-1");

    let req = env
        .approvals
        .request(ApprovalRequest {
            kind: ApprovalKind::Action,
            plan_id: PLAN_ID.into(),
            task_id: Some("t1".into()),
            run_id: None,
            contract_revision: Some(1),
            targets: vec![v1.clone(), v2.clone()],
            action: Some(action.clone()),
            user_only: true,
            expires_at: None,
        })
        .await
        .unwrap();
    env.approvals
        .decide(&req.approval_id, ApprovalActor::User, ApprovalAnswer::Allow)
        .await
        .unwrap();

    // 1) 바뀐 출력 후보(v3)나 일부 누락 대상은 거부 (VERIFY-07, E2E-05)
    assert!(
        !env.approvals
            .consume(&req.approval_id, &[v1.clone(), v3.clone()], Some(&action))
            .await
            .unwrap()
    );
    assert!(
        !env.approvals
            .consume(&req.approval_id, std::slice::from_ref(&v1), Some(&action))
            .await
            .unwrap()
    );

    // 2) 바뀐 인자 Digest 또는 행위 누락은 거부
    let other_action = git_merge_action("master", "sha256:args-2");
    assert!(
        !env.approvals
            .consume(
                &req.approval_id,
                &[v1.clone(), v2.clone()],
                Some(&other_action)
            )
            .await
            .unwrap()
    );
    assert!(
        !env.approvals
            .consume(&req.approval_id, &[v1.clone(), v2.clone()], None)
            .await
            .unwrap()
    );

    // 3) Policy(설정)가 바뀌면 기존 Policy Revision의 승인은 거부됩니다 (§11.2).
    env.write_project_config("artifactMaxBytes = 1048576\n");
    assert!(
        !env.approvals
            .consume(&req.approval_id, &[v1.clone(), v2.clone()], Some(&action))
            .await
            .unwrap()
    );

    // 4) 설정을 되돌리고 대상 순서만 바꿔([v2, v1]) 호출하면 일치하므로 소비 성공!
    std::fs::remove_file(&env.project_config).unwrap();
    assert!(
        env.approvals
            .consume(&req.approval_id, &[v2, v1], Some(&action))
            .await
            .unwrap()
    );
}

// §11.2, §14.1: revoke는 승인을 Revoked로 무효화하고 ApprovalRecorded + Control Journal을 기록합니다.
#[tokio::test]
async fn approval_revoke_invalidates_and_writes_journal() {
    let env = ValidationEnv::plain("appr-revoke");
    env.write_default_user_config("", &[]);
    let v1 = env.put_artifact(
        "t1",
        1,
        "run-1",
        "out",
        ArtifactKind::Text,
        "text/plain",
        None,
        b"body",
    );

    let req = env
        .approvals
        .request(ApprovalRequest {
            kind: ApprovalKind::ResultReview,
            plan_id: PLAN_ID.into(),
            task_id: Some("t1".into()),
            run_id: Some("run-1".into()),
            contract_revision: Some(1),
            targets: vec![v1.clone()],
            action: None,
            user_only: true,
            expires_at: None,
        })
        .await
        .unwrap();
    env.approvals
        .decide(&req.approval_id, ApprovalActor::User, ApprovalAnswer::Allow)
        .await
        .unwrap();

    env.approvals
        .revoke(&req.approval_id, "output superseded by new revision")
        .await
        .unwrap();

    let stored = env.db.approval(&req.approval_id).unwrap().unwrap();
    assert_eq!(stored.state, ApprovalState::Revoked);
    assert_eq!(stored.state_version, 3);

    // 철회된 승인은 소비할 수 없습니다.
    assert!(
        !env.approvals
            .consume(&req.approval_id, std::slice::from_ref(&v1), None)
            .await
            .unwrap()
    );

    // 같은 승인의 반복 철회는 멱등합니다.
    env.approvals
        .revoke(&req.approval_id, "duplicate revoke")
        .await
        .unwrap();

    // Journal에 ApprovalRecorded와 철회 사유 Control 항목이 모두 남았습니다.
    let journal = env
        .db
        .journal_after(Some(PLAN_ID), 0, 100)
        .unwrap()
        .unwrap();
    assert!(
        journal
            .iter()
            .any(|e| e.kind == JournalKind::ApprovalRecorded && e.entity_version == 3)
    );
    assert!(journal.iter().any(|e| {
        e.kind == JournalKind::Control
            && e.payload.get("event").and_then(|v| v.as_str()) == Some("approval_revoked")
            && e.payload.get("reason").and_then(|v| v.as_str())
                == Some("output superseded by new revision")
    }));

    // 이미 Consumed된 승인을 revoke하려 하면 VersionConflict입니다.
    let req2 = env
        .approvals
        .request(ApprovalRequest {
            kind: ApprovalKind::ResultReview,
            plan_id: PLAN_ID.into(),
            task_id: Some("t1".into()),
            run_id: None,
            contract_revision: Some(1),
            targets: vec![v1.clone()],
            action: None,
            user_only: true,
            expires_at: None,
        })
        .await
        .unwrap();
    env.approvals
        .decide(
            &req2.approval_id,
            ApprovalActor::User,
            ApprovalAnswer::Allow,
        )
        .await
        .unwrap();
    assert!(
        env.approvals
            .consume(&req2.approval_id, &[v1], None)
            .await
            .unwrap()
    );
    assert!(matches!(
        env.approvals.revoke(&req2.approval_id, "too late").await,
        Err(ValidationError::VersionConflict { .. })
    ));
}

// §14.1, SAFE-06: Store를 닫고 다시 열어도 승인 기록·소비 상태·대상 참조·Journal이 보존됩니다.
#[tokio::test]
async fn restart_reopen_store_preserves_approvals_and_journal() {
    let env = ValidationEnv::plain("appr-restart");
    env.write_default_user_config("", &[]);
    let v1 = env.put_artifact(
        "t1",
        1,
        "run-1",
        "diff",
        ArtifactKind::Diff,
        "text/x-diff",
        None,
        b"diff-content",
    );
    let action = git_merge_action("master", "sha256:persist");

    let granted_req = env
        .approvals
        .request(ApprovalRequest {
            kind: ApprovalKind::Action,
            plan_id: PLAN_ID.into(),
            task_id: Some("t1".into()),
            run_id: None,
            contract_revision: Some(1),
            targets: vec![v1.clone()],
            action: Some(action.clone()),
            user_only: true,
            expires_at: None,
        })
        .await
        .unwrap();
    env.approvals
        .decide(
            &granted_req.approval_id,
            ApprovalActor::User,
            ApprovalAnswer::Allow,
        )
        .await
        .unwrap();

    let consumed_req = env
        .approvals
        .request(ApprovalRequest {
            kind: ApprovalKind::Action,
            plan_id: PLAN_ID.into(),
            task_id: Some("t1".into()),
            run_id: None,
            contract_revision: Some(1),
            targets: vec![v1.clone()],
            action: Some(action.clone()),
            user_only: true,
            expires_at: None,
        })
        .await
        .unwrap();
    env.approvals
        .decide(
            &consumed_req.approval_id,
            ApprovalActor::User,
            ApprovalAnswer::Allow,
        )
        .await
        .unwrap();
    assert!(
        env.approvals
            .consume(
                &consumed_req.approval_id,
                std::slice::from_ref(&v1),
                Some(&action),
            )
            .await
            .unwrap()
    );

    // Core 재시작 재현
    let env = env.reopen();
    let stored_granted = env.db.approval(&granted_req.approval_id).unwrap().unwrap();
    assert_eq!(stored_granted.state, ApprovalState::Granted);
    let stored_consumed = env.db.approval(&consumed_req.approval_id).unwrap().unwrap();
    assert_eq!(stored_consumed.state, ApprovalState::Consumed);

    // 대상 Artifact 참조도 보존됩니다.
    assert!(
        env.db
            .artifact_references(&v1)
            .unwrap()
            .iter()
            .any(|r| r.holder
                == ArtifactHolder::Approval {
                    approval_id: granted_req.approval_id.clone()
                })
    );

    // 재시작 뒤 이미 소비된 승인은 여전히 재소비 불가, Granted 승인은 한 번 소비 가능
    assert!(
        !env.approvals
            .consume(
                &consumed_req.approval_id,
                std::slice::from_ref(&v1),
                Some(&action),
            )
            .await
            .unwrap()
    );
    assert!(
        env.approvals
            .consume(&granted_req.approval_id, &[v1], Some(&action))
            .await
            .unwrap()
    );

    // Journal 항목도 재시작 후 보존됩니다.
    let journal = env
        .db
        .journal_after(Some(PLAN_ID), 0, 200)
        .unwrap()
        .unwrap();
    assert!(
        journal
            .iter()
            .filter(|e| e.kind == JournalKind::ApprovalRecorded)
            .count()
            >= 6
    );
}

// §14.3, SB-33: 승인과 함께 저장할 기록이 거부되면 승인도 남지 않습니다.
#[tokio::test]
async fn linked_records_are_stored_with_the_approval_or_not_at_all() {
    let env = ValidationEnv::plain("appr-linked");
    env.write_default_user_config("", &[]);
    let request = || ApprovalRequest {
        kind: ApprovalKind::Action,
        plan_id: PLAN_ID.into(),
        task_id: Some("t1".into()),
        run_id: None,
        contract_revision: Some(1),
        targets: vec![],
        action: Some(git_merge_action("main", "digest-1")),
        user_only: true,
        expires_at: None,
    };
    let record = |digest: &str| IdempotencyRecord {
        scope: "linked".into(),
        key: "one".into(),
        payload_digest: digest.into(),
        result: Default::default(),
        created_at: "2026-12-28T00:00:00Z".into(),
    };
    let first = record("a");
    let stored = env
        .approvals
        .request_with(
            request(),
            Box::new(move |_| vec![StateWrite::Idempotency { record: first }]),
        )
        .await
        .unwrap();
    assert!(env.db.idempotency("linked", "one").unwrap().is_some());

    let conflicting = record("b");
    env.approvals
        .request_with(
            request(),
            Box::new(move |_| {
                vec![StateWrite::Idempotency {
                    record: conflicting,
                }]
            }),
        )
        .await
        .unwrap_err();
    let left = env.db.plan_approvals(PLAN_ID).unwrap();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].approval_id, stored.approval_id);
}
