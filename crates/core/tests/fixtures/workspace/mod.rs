//! PH1-WORKSPACE 시험용 임시 프로젝트·Git 저장소·관리자 생성 도우미입니다.
#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use telos_core::artifact::{FsArtifactOptions, FsArtifactStore, artifacts_dir};
use telos_core::persistence::{SqliteStore, StateWrite, Store, WriteBatch, core_db_path};
use telos_core::workspace::{LocalWorkspaceConfig, LocalWorkspaceManager};
use telos_schema::*;

pub const HOST: &str = "host-a";
pub const AT: &str = "2026-12-27T00:00:00Z";

pub struct TempDir {
    pub root: PathBuf,
}

impl TempDir {
    pub fn new(name: &str) -> Self {
        let root = std::env::temp_dir()
            .join("telos-workspace")
            .join(format!("{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        Self { root }
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

pub fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim_end().to_string()
}

pub fn write(path: &Path, text: &str) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(path, text).unwrap();
}

pub struct Env {
    pub dir: TempDir,
    pub project: PathBuf,
    pub state: PathBuf,
    pub db: Arc<SqliteStore>,
    pub artifacts: Arc<FsArtifactStore>,
    pub manager: LocalWorkspaceManager,
}

impl Env {
    /// `master`에 첫 Commit이 있는 Git 저장소
    pub fn git_repo(name: &str) -> Self {
        let env = Self::plain(name);
        git(&env.project, &["init", "-q", "-b", "master"]);
        git(&env.project, &["config", "user.name", "Tester"]);
        git(
            &env.project,
            &["config", "user.email", "tester@example.invalid"],
        );
        git(&env.project, &["config", "core.autocrlf", "false"]);
        write(&env.project.join("README.md"), "readme\n");
        write(&env.project.join("src/lib.txt"), "one\ntwo\nthree\n");
        git(&env.project, &["add", "-A"]);
        git(&env.project, &["commit", "-q", "-m", "initial"]);
        env
    }

    /// Git이 아닌 프로젝트 폴더
    pub fn plain(name: &str) -> Self {
        let dir = TempDir::new(name);
        let project = dir.root.join("project");
        let state = dir.root.join("state");
        std::fs::create_dir_all(&project).unwrap();
        let (db, artifacts, manager) = open(&project, &state);
        Self {
            dir,
            project,
            state,
            db,
            artifacts,
            manager,
        }
    }

    /// 저장소를 닫고 다시 엽니다(Core 재시작).
    pub fn reopen(self) -> Self {
        let Env {
            dir,
            project,
            state,
            db,
            artifacts,
            manager,
        } = self;
        drop(manager);
        drop(artifacts);
        drop(db);
        let (db, artifacts, manager) = open(&project, &state);
        Self {
            dir,
            project,
            state,
            db,
            artifacts,
            manager,
        }
    }

    /// Scheduler가 Run 종료 때 하듯 그 Run의 잠금을 풉니다.
    pub fn finish_run(&self, run_id: &str) {
        let writes: Vec<StateWrite> = self
            .db
            .locks()
            .unwrap()
            .into_iter()
            .filter(|l| l.holder_run_id == run_id)
            .map(|l| StateWrite::ReleaseLock {
                lock_id: l.lock_id,
                owner_epoch: l.owner_epoch,
            })
            .collect();
        if !writes.is_empty() {
            self.db.apply(WriteBatch::new(writes)).unwrap();
        }
    }

    pub fn put_task(&self, task: &TaskRecord) {
        self.db
            .apply(WriteBatch::new(vec![StateWrite::Task {
                record: task.clone(),
                expected_version: None,
            }]))
            .unwrap();
    }
}

fn open(
    project: &Path,
    state: &Path,
) -> (
    Arc<SqliteStore>,
    Arc<FsArtifactStore>,
    LocalWorkspaceManager,
) {
    let db = Arc::new(SqliteStore::open(&core_db_path(state)).unwrap());
    let artifacts = Arc::new(
        FsArtifactStore::open(
            artifacts_dir(state),
            db.clone() as Arc<dyn Store>,
            FsArtifactOptions::default(),
        )
        .unwrap(),
    );
    let manager = LocalWorkspaceManager::new(
        LocalWorkspaceConfig::new(HOST, project, state),
        db.clone() as Arc<dyn Store>,
        artifacts.clone(),
    );
    (db, artifacts, manager)
}

pub fn task(id: &str, mode: WorkspaceMode, read_only: bool) -> TaskRecord {
    let mut spec = fixtures::task_spec();
    spec.id = id.into();
    spec.workspace = WorkspaceRequest {
        mode,
        workspace_id: None,
        host_id: HOST.into(),
        read_only,
    };
    TaskRecord {
        spec,
        status: TaskStatus::Ready,
        state_version: 0,
        wait: None,
        cancel_propagation: CancelPropagation::Descendants,
        delegation_depth: 0,
        created_at: AT.into(),
        updated_at: AT.into(),
    }
}

pub fn root(record: &WorkspaceRecord) -> PathBuf {
    PathBuf::from(record.root_path.as_deref().expect("workspace has a root"))
}
