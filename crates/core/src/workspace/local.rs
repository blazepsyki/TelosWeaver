//! 로컬 Host의 Workspace 관리 (Spec §10, H0 D9, WS-01·02, GIT-01~05·08).
//!
//! - Workspace ID는 요청에 없으면 `ws-<Task ID>`입니다. 같은 Task의 다음 Run(재시도·재작업)은 같은 Workspace를 씁니다.
//! - 쓰기 `git-worktree`는 상태 디렉터리 `worktrees/<Workspace ID>`에 Branch `telos/<Workspace ID>`로 만듭니다.
//!   원본 작업 트리의 staged/unstaged/untracked 변경은 기록만 하고 건드리지 않습니다 (GIT-03).
//! - 쓰기 `directory`는 상태 디렉터리 `workspaces/<Workspace ID>`입니다. 읽기 Task는 원본 프로젝트 폴더를 씁니다.
//! - Writer 잠금은 Run에 묶어(`holder_run_id`) 잡고, Run이 끝나면 Scheduler가 풉니다. 원본을 읽는 Task는
//!   원본 잠금(`Named { "workspace-source" }`)의 Reader를 잡고, 원본 반영은 같은 잠금의 Writer를 잡습니다.
//! - 잠금은 기한이 지나도 넘겨받지 않습니다. 소유자 생존은 HOST만 확인할 수 있으므로 이 모듈은 대조로 넘깁니다 (§14.3).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use telos_schema::{
    ArtifactKind, DiffSummary, FileChange, GitBaseline, LockMode, LockResource, ResourceLock,
    SourceMergeRequest, SourceMergeResult, TaskRecord, WorkspaceMode, WorkspaceRecord,
    WorkspaceState,
};

use super::git::{self, Git, Status};
use super::{WorkspaceError, WorkspaceManager};
use crate::artifact::{ArtifactStore, NewArtifact};
use crate::persistence::{StateWrite, Store, StoreError, WriteBatch};

/// 원본 프로젝트 폴더의 읽기·반영을 조정하는 잠금 이름입니다.
pub const SOURCE_LOCK: &str = "workspace-source";
/// Diff Artifact의 Output 이름입니다.
pub const DIFF_OUTPUT_NAME: &str = "workspace-diff";

#[derive(Debug, Clone)]
pub struct LocalWorkspaceConfig {
    /// 이 Host의 ID. 다른 Host의 Workspace 요청은 거부합니다.
    pub host_id: String,
    /// 원본 프로젝트 폴더(Git 저장소면 그 작업 트리)
    pub project_root: PathBuf,
    /// Core 상태 디렉터리(§14.1). `worktrees/`·`workspaces/`를 그 아래 둡니다.
    pub state_dir: PathBuf,
    /// Git 실행 파일. 기본은 `git`(PATH)입니다.
    pub git: PathBuf,
}

impl LocalWorkspaceConfig {
    pub fn new(
        host_id: impl Into<String>,
        project_root: impl Into<PathBuf>,
        state_dir: impl Into<PathBuf>,
    ) -> Self {
        Self {
            host_id: host_id.into(),
            project_root: project_root.into(),
            state_dir: state_dir.into(),
            git: PathBuf::from("git"),
        }
    }
}

pub struct LocalWorkspaceManager {
    inner: Arc<Inner>,
}

struct Inner {
    config: LocalWorkspaceConfig,
    store: Arc<dyn Store>,
    artifacts: Arc<dyn ArtifactStore>,
    git: Git,
}

impl LocalWorkspaceManager {
    pub fn new(
        config: LocalWorkspaceConfig,
        store: Arc<dyn Store>,
        artifacts: Arc<dyn ArtifactStore>,
    ) -> Self {
        let git = Git::new(config.git.clone());
        Self {
            inner: Arc::new(Inner {
                config,
                store,
                artifacts,
                git,
            }),
        }
    }

    /// `revision`이 이미 원본 Branch에 들어 있는지입니다.
    pub async fn contains(&self, branch: &str, revision: &str) -> Result<bool, WorkspaceError> {
        let (branch, revision) = (branch.to_string(), revision.to_string());
        self.blocking(move |inner| {
            let source = inner.source_root()?;
            inner.is_ancestor(&source, &revision, &format!("refs/heads/{branch}"))
        })
        .await
    }

    /// 기준 Commit과 `revision` 사이에 바뀐 파일입니다. Diff Artifact는 만들지 않습니다.
    pub async fn changed_files(
        &self,
        workspace_id: &str,
        revision: &str,
    ) -> Result<Vec<FileChange>, WorkspaceError> {
        let (id, revision) = (workspace_id.to_string(), revision.to_string());
        self.blocking(move |inner| {
            let (record, root, _) = inner.worktree(&id)?;
            let base = base_commit(&record)?;
            inner.changed_files(&root, &base, &revision)
        })
        .await
    }

    async fn blocking<T, F>(&self, work: F) -> Result<T, WorkspaceError>
    where
        T: Send + 'static,
        F: FnOnce(&Inner) -> Result<T, WorkspaceError> + Send + 'static,
    {
        let inner = self.inner.clone();
        tokio::task::spawn_blocking(move || work(&inner))
            .await
            .map_err(|e| WorkspaceError::Storage {
                message: format!("workspace task failed: {e}"),
            })?
    }
}

#[async_trait]
impl WorkspaceManager for LocalWorkspaceManager {
    async fn prepare(
        &self,
        task: &TaskRecord,
        run_id: &str,
    ) -> Result<WorkspaceRecord, WorkspaceError> {
        let task = task.clone();
        let run_id = run_id.to_string();
        self.blocking(move |inner| inner.prepare(&task, &run_id))
            .await
    }

    async fn diff(&self, workspace_id: &str) -> Result<DiffSummary, WorkspaceError> {
        let id = workspace_id.to_string();
        self.blocking(move |inner| inner.diff(&id)).await
    }

    async fn freeze(&self, workspace_id: &str, message: &str) -> Result<String, WorkspaceError> {
        let id = workspace_id.to_string();
        let message = message.to_string();
        self.blocking(move |inner| inner.freeze(&id, &message))
            .await
    }

    async fn merge(
        &self,
        request: SourceMergeRequest,
    ) -> Result<SourceMergeResult, WorkspaceError> {
        self.blocking(move |inner| inner.merge(&request)).await
    }

    async fn release(&self, workspace_id: &str) -> Result<(), WorkspaceError> {
        let id = workspace_id.to_string();
        self.blocking(move |inner| inner.release(&id)).await
    }

    async fn acquire(
        &self,
        resource: LockResource,
        mode: LockMode,
        holder_task_id: &str,
    ) -> Result<ResourceLock, WorkspaceError> {
        let holder = holder_task_id.to_string();
        self.blocking(move |inner| {
            let lock = inner.lock(resource, mode, &holder, "")?;
            inner.apply(vec![StateWrite::AcquireLock { lock: lock.clone() }])?;
            Ok(lock)
        })
        .await
    }

    async fn release_lock(&self, lock: &ResourceLock) -> Result<(), WorkspaceError> {
        let lock = lock.clone();
        self.blocking(move |inner| {
            inner.apply(vec![StateWrite::ReleaseLock {
                lock_id: lock.lock_id.clone(),
                owner_epoch: lock.owner_epoch,
            }])
        })
        .await
    }
}

impl Inner {
    fn apply(&self, writes: Vec<StateWrite>) -> Result<(), WorkspaceError> {
        self.store
            .apply(WriteBatch::new(writes))
            .map(|_| ())
            .map_err(store_error)
    }

    fn lock(
        &self,
        resource: LockResource,
        mode: LockMode,
        task_id: &str,
        run_id: &str,
    ) -> Result<ResourceLock, WorkspaceError> {
        Ok(ResourceLock {
            lock_id: crate::execution::new_id("lock")
                .map_err(|e| WorkspaceError::Storage { message: e.message })?,
            resource,
            mode,
            holder_task_id: task_id.to_string(),
            holder_run_id: run_id.to_string(),
            owner_epoch: 1,
            process: None,
            acquired_at: crate::integration::timestamp(),
            expires_at: None,
        })
    }

    fn record(&self, workspace_id: &str) -> Result<WorkspaceRecord, WorkspaceError> {
        self.store
            .workspace(workspace_id)
            .map_err(store_error)?
            .ok_or_else(|| WorkspaceError::Storage {
                message: format!("unknown workspace {workspace_id}"),
            })
    }

    fn save(
        &self,
        mut record: WorkspaceRecord,
        writes: Vec<StateWrite>,
    ) -> Result<WorkspaceRecord, WorkspaceError> {
        let expected = (record.state_version > 0).then_some(record.state_version);
        let mut all = writes;
        all.push(StateWrite::Workspace {
            record: record.clone(),
            expected_version: expected,
        });
        self.apply(all)?;
        record.state_version = expected.map_or(1, |v| v + 1);
        Ok(record)
    }

    fn worktrees_dir(&self) -> PathBuf {
        self.config.state_dir.join("worktrees")
    }

    fn directories_dir(&self) -> PathBuf {
        self.config.state_dir.join("workspaces")
    }

    fn source_root(&self) -> Result<PathBuf, WorkspaceError> {
        let top = self
            .git
            .text(&self.config.project_root, &["rev-parse", "--show-toplevel"])
            .map_err(|_| WorkspaceError::SourceChanged {
                reason: format!(
                    "{} is not a Git work tree",
                    self.config.project_root.display()
                ),
            })?;
        Ok(PathBuf::from(top))
    }

    fn status(&self, dir: &Path, untracked: bool) -> Result<Status, WorkspaceError> {
        let mut args = vec![
            "status".to_string(),
            "--porcelain=v1".to_string(),
            "-z".to_string(),
            format!("--untracked-files={}", if untracked { "all" } else { "no" }),
            "--".to_string(),
        ];
        args.extend(git::pathspec());
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        Ok(git::parse_status(&self.git.bytes(dir, &args)?))
    }

    fn baseline(&self, root: &Path) -> Result<GitBaseline, WorkspaceError> {
        let base_commit = self.git.text(root, &["rev-parse", "HEAD"])?;
        let branch = self
            .git
            .text(root, &["symbolic-ref", "--quiet", "--short", "HEAD"])
            .ok()
            .filter(|b| !b.is_empty());
        let status = self.status(root, true)?;
        Ok(GitBaseline {
            git_root: display_path(root),
            base_commit,
            branch,
            staged: status.staged,
            unstaged: status.unstaged,
            untracked: status.untracked,
            recorded_at: crate::integration::timestamp(),
        })
    }

    // --- prepare ---

    fn prepare(&self, task: &TaskRecord, run_id: &str) -> Result<WorkspaceRecord, WorkspaceError> {
        let request = &task.spec.workspace;
        if request.host_id != self.config.host_id {
            return Err(WorkspaceError::SourceChanged {
                reason: format!(
                    "workspace host {} is not this host {}",
                    request.host_id, self.config.host_id
                ),
            });
        }
        let workspace_id = request
            .workspace_id
            .clone()
            .unwrap_or_else(|| format!("ws-{}", task.spec.id));
        let task_id = task.spec.id.as_str();
        let existing = self.store.workspace(&workspace_id).map_err(store_error)?;

        // 이미 쓰는 Workspace(같은 Task의 다음 Run, 또는 다른 Task의 읽기)
        if let Some(record) = existing
            .clone()
            .filter(|r| r.state != WorkspaceState::Cleaned)
        {
            if !request.read_only && record.owner_task_id != task_id {
                return Err(WorkspaceError::LockConflict {
                    resource: format!(
                        "workspace {workspace_id} belongs to {}",
                        record.owner_task_id
                    ),
                });
            }
            if !request.read_only && record.read_only {
                return Err(WorkspaceError::SourceChanged {
                    reason: format!("workspace {workspace_id} was prepared read-only"),
                });
            }
            self.check_reusable(&record)?;
            let mut locks = vec![self.lock(
                LockResource::Workspace {
                    workspace_id: workspace_id.clone(),
                },
                if request.read_only {
                    LockMode::Reader
                } else {
                    LockMode::Writer
                },
                task_id,
                run_id,
            )?];
            if record.read_only && record.branch.is_none() && record.root_path.is_some() {
                locks.push(self.source_reader(task_id, run_id)?);
            }
            let writes: Vec<StateWrite> = locks
                .into_iter()
                .map(|lock| StateWrite::AcquireLock { lock })
                .collect();
            if record.state == WorkspaceState::Retained && !request.read_only {
                let mut active = record;
                active.state = WorkspaceState::Active;
                return self.save(active, writes);
            }
            self.apply(writes)?;
            return Ok(record);
        }

        // 새로 만들기(또는 정리된 기록을 다시 씀). 먼저 잠금을 잡고 파일을 만든 뒤 기록합니다.
        let mode = request.mode;
        if matches!(mode, WorkspaceMode::Sandbox | WorkspaceMode::Remote) {
            return Err(WorkspaceError::Git {
                message: format!("workspace mode {mode:?} is P1 and not available"),
            });
        }
        let mut locks = Vec::new();
        if mode != WorkspaceMode::None {
            locks.push(self.lock(
                LockResource::Workspace {
                    workspace_id: workspace_id.clone(),
                },
                if request.read_only {
                    LockMode::Reader
                } else {
                    LockMode::Writer
                },
                task_id,
                run_id,
            )?);
            if request.read_only {
                locks.push(self.source_reader(task_id, run_id)?);
            }
        }
        self.apply(
            locks
                .iter()
                .cloned()
                .map(|lock| StateWrite::AcquireLock { lock })
                .collect(),
        )?;
        let undo_locks = |inner: &Inner| {
            let _ = inner.apply(
                locks
                    .iter()
                    .map(|l| StateWrite::ReleaseLock {
                        lock_id: l.lock_id.clone(),
                        owner_epoch: l.owner_epoch,
                    })
                    .collect(),
            );
        };
        let built = self.create(&workspace_id, mode, request.read_only);
        let (root_path, branch, baseline) = match built {
            Ok(parts) => parts,
            Err(error) => {
                undo_locks(self);
                return Err(error);
            }
        };
        let record = WorkspaceRecord {
            workspace_id: workspace_id.clone(),
            mode,
            host_id: self.config.host_id.clone(),
            root_path,
            branch,
            baseline,
            owner_task_id: task_id.to_string(),
            created_by_run_id: run_id.to_string(),
            read_only: request.read_only,
            state: WorkspaceState::Active,
            state_version: existing.map_or(0, |r| r.state_version),
            created_at: crate::integration::timestamp(),
        };
        match self.save(record, vec![]) {
            Ok(record) => Ok(record),
            Err(error) => {
                undo_locks(self);
                Err(error)
            }
        }
    }

    fn source_reader(&self, task_id: &str, run_id: &str) -> Result<ResourceLock, WorkspaceError> {
        self.lock(
            LockResource::Named {
                resource_id: SOURCE_LOCK.into(),
            },
            LockMode::Reader,
            task_id,
            run_id,
        )
    }

    /// 다시 쓰려는 Workspace가 기록과 같은지 확인합니다.
    fn check_reusable(&self, record: &WorkspaceRecord) -> Result<(), WorkspaceError> {
        let Some(root) = record.root_path.as_deref() else {
            return Ok(());
        };
        let root = Path::new(root);
        if !root.is_dir() {
            return Err(WorkspaceError::SourceChanged {
                reason: format!("workspace folder {} is missing", root.display()),
            });
        }
        if let Some(branch) = &record.branch {
            let head = self
                .git
                .text(root, &["symbolic-ref", "--quiet", "--short", "HEAD"])
                .unwrap_or_default();
            if &head != branch {
                return Err(WorkspaceError::SourceChanged {
                    reason: format!("worktree is on {head:?}, expected {branch}"),
                });
            }
        }
        Ok(())
    }
}

/// 준비한 (루트 경로, Task Branch, Git 기준)
type Prepared = (Option<String>, Option<String>, Option<GitBaseline>);

impl Inner {
    /// 모드별 폴더·Branch를 준비합니다.
    fn create(
        &self,
        workspace_id: &str,
        mode: WorkspaceMode,
        read_only: bool,
    ) -> Result<Prepared, WorkspaceError> {
        match mode {
            WorkspaceMode::None => Ok((None, None, None)),
            WorkspaceMode::Directory => {
                if read_only {
                    let root = canonical(&self.config.project_root)?;
                    return Ok((Some(display_path(&root)), None, None));
                }
                let dir = self.directories_dir().join(workspace_id);
                std::fs::create_dir_all(&dir).map_err(io_error)?;
                Ok((Some(display_path(&canonical(&dir)?)), None, None))
            }
            WorkspaceMode::GitWorktree => {
                let source = self.source_root()?;
                let baseline = self.baseline(&source)?;
                if read_only {
                    return Ok((
                        Some(display_path(&canonical(&source)?)),
                        None,
                        Some(baseline),
                    ));
                }
                let branch = format!("telos/{workspace_id}");
                let path = self.worktrees_dir().join(workspace_id);
                if path.exists() {
                    return Err(WorkspaceError::SourceChanged {
                        reason: format!("{} already exists", path.display()),
                    });
                }
                std::fs::create_dir_all(self.worktrees_dir()).map_err(io_error)?;
                let path_text = path.to_string_lossy().to_string();
                let reference = format!("refs/heads/{branch}");
                let exists = self
                    .git
                    .output(&source, &["rev-parse", "--verify", "--quiet", &reference])?
                    .status
                    .success();
                if exists {
                    // 정리 때 남긴 Branch(반영 전 Commit 보존)를 다시 꺼냅니다.
                    self.git
                        .text(&source, &["worktree", "add", &path_text, &branch])?;
                } else {
                    self.git.text(
                        &source,
                        &[
                            "worktree",
                            "add",
                            "-b",
                            &branch,
                            &path_text,
                            &baseline.base_commit,
                        ],
                    )?;
                }
                Ok((
                    Some(display_path(&canonical(&path)?)),
                    Some(branch),
                    Some(baseline),
                ))
            }
            WorkspaceMode::Sandbox | WorkspaceMode::Remote => Err(WorkspaceError::Git {
                message: format!("workspace mode {mode:?} is P1 and not available"),
            }),
        }
    }

    /// 쓰기 `git-worktree`의 (기록, 루트, Branch)를 돌려줍니다. 다른 모드는 거부합니다.
    fn worktree(
        &self,
        workspace_id: &str,
    ) -> Result<(WorkspaceRecord, PathBuf, String), WorkspaceError> {
        let record = self.record(workspace_id)?;
        match (&record.mode, &record.root_path, &record.branch) {
            (WorkspaceMode::GitWorktree, Some(root), Some(branch)) if !record.read_only => {
                let root = PathBuf::from(root);
                let branch = branch.clone();
                Ok((record, root, branch))
            }
            _ => Err(WorkspaceError::Git {
                message: format!("workspace {workspace_id} is not a writable git worktree"),
            }),
        }
    }

    // --- diff·freeze ---

    /// 기준 Commit과 고정된 HEAD 사이의 변경입니다. 고정하지 않은 변경이 있으면 먼저 `freeze`해야 합니다 (GIT-04·08).
    fn diff(&self, workspace_id: &str) -> Result<DiffSummary, WorkspaceError> {
        let (record, root, _) = self.worktree(workspace_id)?;
        if !self.status(&root, true)?.is_clean() {
            return Err(WorkspaceError::SourceChanged {
                reason: "worktree has changes that are not frozen; freeze first".into(),
            });
        }
        let base = base_commit(&record)?;
        let target = self.git.text(&root, &["rev-parse", "HEAD"])?;
        let spec = git::pathspec();
        let files = self.changed_files(&root, &base, &target)?;
        let mut full: Vec<String> = ["diff", "--binary", "-M", &base, &target, "--"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        full.extend(spec);
        let full: Vec<&str> = full.iter().map(String::as_str).collect();
        let patch = self.git.bytes(&root, &full)?;
        let task_revision = self
            .store
            .task(&record.owner_task_id)
            .map_err(store_error)?
            .map_or(0, |t| t.spec.revision);
        let version = self
            .artifacts
            .put_bytes(
                NewArtifact {
                    artifact_id: None,
                    task_id: record.owner_task_id.clone(),
                    task_revision,
                    run_id: record.created_by_run_id.clone(),
                    output_name: DIFF_OUTPUT_NAME.into(),
                    kind: ArtifactKind::Diff,
                    content_type: "text/x-diff".into(),
                    source_revision: Some(target.clone()),
                },
                &patch,
            )
            .map_err(|e| WorkspaceError::Storage {
                message: format!("diff artifact: {e}"),
            })?;
        Ok(DiffSummary {
            workspace_id: workspace_id.to_string(),
            base_revision: base,
            target_revision: target,
            files,
            diff: telos_schema::ArtifactVersionRef {
                artifact_id: version.artifact_id,
                version_id: version.version_id,
            },
        })
    }

    fn changed_files(
        &self,
        root: &Path,
        base: &str,
        target: &str,
    ) -> Result<Vec<FileChange>, WorkspaceError> {
        let mut names: Vec<String> = ["diff", "--name-status", "-z", "-M", base, target, "--"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        names.extend(git::pathspec());
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        Ok(git::parse_name_status(&self.git.bytes(root, &names)?))
    }

    fn is_ancestor(
        &self,
        source: &Path,
        revision: &str,
        target: &str,
    ) -> Result<bool, WorkspaceError> {
        let args = ["merge-base", "--is-ancestor", revision, target];
        let out = self.git.output(source, &args)?;
        match out.status.code() {
            Some(0) => Ok(true),
            Some(1) => Ok(false),
            _ => Err(git::failure(&args, &out)),
        }
    }

    /// 주입 경로를 뺀 현재 내용을 Commit으로 고정합니다. 바뀐 것이 없으면 지금 HEAD입니다.
    fn freeze(&self, workspace_id: &str, message: &str) -> Result<String, WorkspaceError> {
        let (_, root, _) = self.worktree(workspace_id)?;
        let mut add: Vec<String> = vec!["add".into(), "-A".into(), "--".into()];
        add.extend(git::pathspec());
        let add: Vec<&str> = add.iter().map(String::as_str).collect();
        self.git.text(&root, &add)?;
        let staged = self
            .git
            .output(&root, &["diff", "--cached", "--quiet"])?
            .status
            .code();
        match staged {
            Some(0) => {}
            Some(1) => {
                let message = if message.trim().is_empty() {
                    "TelosWeaver: freeze workspace"
                } else {
                    message
                };
                self.git
                    .text_as_core(&root, &["commit", "--no-verify", "-q", "-m", message])?;
            }
            _ => {
                return Err(WorkspaceError::Git {
                    message: "could not inspect staged changes".into(),
                });
            }
        }
        self.git.text(&root, &["rev-parse", "HEAD"])
    }

    // --- merge ---

    /// 승인된 Revision을 원본 Branch에 Merge Commit으로 반영합니다. push하지 않습니다 (H0 D9, GIT-05·08).
    fn merge(&self, request: &SourceMergeRequest) -> Result<SourceMergeResult, WorkspaceError> {
        let (record, root, branch) = self.worktree(&request.workspace_id)?;
        let head = self.git.text(&root, &["rev-parse", "HEAD"])?;
        let approved = self
            .git
            .text(
                &root,
                &[
                    "rev-parse",
                    "--verify",
                    &format!("{}^{{commit}}", request.approved_revision),
                ],
            )
            .map_err(|_| WorkspaceError::MergeRejected {
                reason: format!("approved revision {} is unknown", request.approved_revision),
            })?;
        if approved != head || request.approved_revision.len() < head.len() {
            return Err(WorkspaceError::MergeRejected {
                reason: format!(
                    "approved revision {} is not the worktree head {head}",
                    request.approved_revision
                ),
            });
        }
        if !self.status(&root, true)?.is_clean() {
            return Err(WorkspaceError::MergeRejected {
                reason: "worktree changed after the approved revision".into(),
            });
        }
        let source = self.source_root()?;
        // 원본을 읽는 Run이 있으면 반영하지 않습니다.
        let lock = self.lock(
            LockResource::Named {
                resource_id: SOURCE_LOCK.into(),
            },
            LockMode::Writer,
            &record.owner_task_id,
            "",
        )?;
        self.apply(vec![StateWrite::AcquireLock { lock: lock.clone() }])?;
        let result = self.merge_into(&source, request, &branch, &head);
        let _ = self.apply(vec![StateWrite::ReleaseLock {
            lock_id: lock.lock_id,
            owner_epoch: lock.owner_epoch,
        }]);
        result
    }

    fn merge_into(
        &self,
        source: &Path,
        request: &SourceMergeRequest,
        task_branch: &str,
        approved: &str,
    ) -> Result<SourceMergeResult, WorkspaceError> {
        let target = &request.source_branch;
        let reference = format!("refs/heads/{target}");
        let tip = self
            .git
            .text(source, &["rev-parse", "--verify", &reference])
            .map_err(|_| WorkspaceError::MergeRejected {
                reason: format!("source branch {target} does not exist"),
            })?;
        // 이미 들어 있으면(사용자가 직접 합쳤거나 기록 전에 Core가 멈춤) 아무것도 바꾸지 않습니다.
        if self.is_ancestor(source, approved, &tip)? {
            return Ok(SourceMergeResult {
                merge_commit: tip,
                source_branch: target.clone(),
                merged_revision: approved.to_string(),
            });
        }
        let message = format!(
            "TelosWeaver: merge {task_branch} into {target}\n\nTelos-Workspace: {}\nTelos-Approval: {}\nTelos-Revision: {approved}",
            request.workspace_id, request.approval_id
        );
        let list = self
            .git
            .text(source, &["worktree", "list", "--porcelain"])?;
        let merge_commit = if let Some(checkout) = git::checked_out_at(&list, target) {
            // 꺼내 둔 원본 작업 트리: 추적 파일 변경이 있으면 사용자 작업을 보호하려고 반영하지 않습니다 (GIT-03).
            if !self.status(&checkout, false)?.is_clean() {
                return Err(WorkspaceError::SourceChanged {
                    reason: format!("{target} has uncommitted changes in {}", checkout.display()),
                });
            }
            let out = self.git.output_as_core(
                &checkout,
                &[
                    "merge",
                    "--no-ff",
                    "--no-verify",
                    "-q",
                    "-m",
                    &message,
                    approved,
                ],
            )?;
            if !out.status.success() {
                let files = self
                    .git
                    .bytes(&checkout, &["diff", "--name-only", "-z", "--diff-filter=U"])
                    .map(|raw| git::parse_names(&raw))
                    .unwrap_or_default();
                let _ = self.git.output(&checkout, &["merge", "--abort"]);
                if !files.is_empty() {
                    return Err(WorkspaceError::MergeConflict { files });
                }
                return Err(WorkspaceError::MergeRejected {
                    reason: format!(
                        "merge into {target} failed: {}",
                        String::from_utf8_lossy(&out.stderr).trim()
                    ),
                });
            }
            self.git.text(&checkout, &["rev-parse", "HEAD"])?
        } else {
            // 꺼내지 않은 Branch: 작업 트리 없이 Merge Commit을 만들고 Ref를 비교 후 교체합니다.
            let out = self.git.output(
                source,
                &[
                    "merge-tree",
                    "--write-tree",
                    "--name-only",
                    "-z",
                    &tip,
                    approved,
                ],
            )?;
            // 출력은 Tree ID, 충돌한 파일들, 빈 항목, 안내 순서입니다. 충돌이면 종료 코드 1입니다.
            let end = out
                .stdout
                .windows(2)
                .position(|pair| pair == [0, 0])
                .unwrap_or(out.stdout.len());
            let mut parts = git::parse_names(&out.stdout[..end]).into_iter();
            let tree = parts.next().unwrap_or_default();
            match out.status.code() {
                Some(0) => {}
                Some(1) => {
                    return Err(WorkspaceError::MergeConflict {
                        files: parts.collect(),
                    });
                }
                _ => return Err(git::failure(&["merge-tree"], &out)),
            }
            let commit = self.git.text_as_core(
                source,
                &[
                    "commit-tree",
                    &tree,
                    "-p",
                    &tip,
                    "-p",
                    approved,
                    "-m",
                    &message,
                ],
            )?;
            self.git
                .text(source, &["update-ref", &reference, &commit, &tip])
                .map_err(|_| WorkspaceError::SourceChanged {
                    reason: format!("{target} moved during the merge"),
                })?;
            commit
        };
        Ok(SourceMergeResult {
            merge_commit,
            source_branch: target.clone(),
            merged_revision: approved.to_string(),
        })
    }

    // --- release ---

    /// 정리합니다. 잠금이 남았거나 고정하지 않은 변경이 있으면 지우지 않고 `Retained`로 둡니다 (§10).
    fn release(&self, workspace_id: &str) -> Result<(), WorkspaceError> {
        let record = self.record(workspace_id)?;
        if record.state == WorkspaceState::Cleaned {
            return Ok(());
        }
        let held = self
            .store
            .locks()
            .map_err(store_error)?
            .into_iter()
            .any(|l| {
                l.resource
                    == LockResource::Workspace {
                        workspace_id: workspace_id.to_string(),
                    }
            });
        let retain = |inner: &Inner, record: WorkspaceRecord| -> Result<(), WorkspaceError> {
            if record.state != WorkspaceState::Retained {
                let mut kept = record;
                kept.state = WorkspaceState::Retained;
                inner.save(kept, vec![])?;
            }
            Ok(())
        };
        if held {
            return retain(self, record);
        }
        match (
            &record.mode,
            record.read_only,
            &record.root_path,
            &record.branch,
        ) {
            (WorkspaceMode::GitWorktree, false, Some(root), Some(branch)) => {
                let root = PathBuf::from(root);
                if root.is_dir() && !self.status(&root, true)?.is_clean() {
                    return retain(self, record);
                }
                let source = self.source_root()?;
                if root.is_dir() {
                    let path = root.to_string_lossy().to_string();
                    self.git
                        .text(&source, &["worktree", "remove", "--force", &path])?;
                }
                let _ = self.git.text(&source, &["worktree", "prune"]);
                // 반영되지 않은 Commit이 있으면 Branch를 남겨 고정 Commit을 보존합니다.
                let reference = format!("refs/heads/{branch}");
                if let Ok(tip) = self
                    .git
                    .text(&source, &["rev-parse", "--verify", &reference])
                {
                    let keep_point = record
                        .baseline
                        .as_ref()
                        .and_then(|b| b.branch.clone())
                        .map(|b| format!("refs/heads/{b}"));
                    let merged = keep_point.is_some_and(|base| {
                        self.git
                            .output(&source, &["merge-base", "--is-ancestor", &tip, &base])
                            .is_ok_and(|o| o.status.success())
                    }) || record
                        .baseline
                        .as_ref()
                        .is_some_and(|b| b.base_commit == tip);
                    if merged {
                        self.git.text(&source, &["branch", "-D", branch])?;
                    }
                }
            }
            (WorkspaceMode::Directory, false, Some(root), _) => {
                let root = PathBuf::from(root);
                // 상태 디렉터리 아래 Core가 만든 폴더만 지웁니다.
                if root.starts_with(canonical(&self.directories_dir()).unwrap_or_default())
                    && root.is_dir()
                {
                    std::fs::remove_dir_all(&root).map_err(io_error)?;
                }
            }
            _ => {}
        }
        let mut cleaned = record;
        cleaned.state = WorkspaceState::Cleaned;
        self.save(cleaned, vec![])?;
        Ok(())
    }
}

fn base_commit(record: &WorkspaceRecord) -> Result<String, WorkspaceError> {
    record
        .baseline
        .as_ref()
        .map(|b| b.base_commit.clone())
        .ok_or_else(|| WorkspaceError::Git {
            message: "worktree has no recorded baseline".into(),
        })
}

/// 실제 경로로 정규화합니다. Windows의 `\\?\` 접두사는 다른 도구가 Workspace 밖으로 오해하므로 뗍니다 (§7.5).
fn canonical(path: &Path) -> Result<PathBuf, WorkspaceError> {
    let real = path.canonicalize().map_err(io_error)?;
    Ok(strip_verbatim(real))
}

fn strip_verbatim(path: PathBuf) -> PathBuf {
    let text = path.to_string_lossy();
    if let Some(rest) = text.strip_prefix(r"\\?\")
        && !rest.starts_with("UNC\\")
    {
        return PathBuf::from(rest.to_string());
    }
    path
}

fn display_path(path: &Path) -> String {
    path.to_string_lossy().to_string()
}

fn io_error(e: std::io::Error) -> WorkspaceError {
    WorkspaceError::Storage {
        message: e.to_string(),
    }
}

fn store_error(e: StoreError) -> WorkspaceError {
    match e {
        StoreError::LockConflict { resource } => WorkspaceError::LockConflict { resource },
        other => WorkspaceError::Storage {
            message: other.to_string(),
        },
    }
}
