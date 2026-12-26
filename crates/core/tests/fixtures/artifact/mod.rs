//! PH1-ARTIFACT 시험용 저장소·Task 생성 도우미입니다.
#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use telos_core::artifact::{FsArtifactOptions, FsArtifactStore, NewArtifact, artifacts_dir};
use telos_core::persistence::{SqliteStore, StateWrite, Store, WriteBatch, core_db_path};
use telos_schema::*;

pub const AT: &str = "2026-12-27T00:00:00Z";

/// 시험마다 새로 만드는 임시 디렉터리입니다. Drop에서 지웁니다.
pub struct TempDir {
    pub root: PathBuf,
}

impl TempDir {
    pub fn new(name: &str) -> Self {
        let root = std::env::temp_dir()
            .join("telos-artifact")
            .join(format!("{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        Self { root }
    }

    pub fn path(&self, rel: &str) -> PathBuf {
        self.root.join(rel)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

pub struct Env {
    pub dir: TempDir,
    pub db: Arc<SqliteStore>,
    pub artifacts: FsArtifactStore,
}

impl Env {
    pub fn new(name: &str) -> Self {
        Self::with(name, FsArtifactOptions::default())
    }

    pub fn with(name: &str, options: FsArtifactOptions) -> Self {
        let dir = TempDir::new(name);
        let state = dir.path("state");
        let db = Arc::new(SqliteStore::open(&core_db_path(&state)).unwrap());
        let artifacts =
            FsArtifactStore::open(artifacts_dir(&state), db.clone() as Arc<dyn Store>, options)
                .unwrap();
        Self { dir, db, artifacts }
    }

    /// 정리 유예 없이 여는 저장소(정리 시험용)
    pub fn no_grace(name: &str) -> Self {
        Self::with(
            name,
            FsArtifactOptions {
                gc_grace: Duration::ZERO,
                ..FsArtifactOptions::default()
            },
        )
    }

    pub fn workspace(&self) -> PathBuf {
        let ws = self.dir.path("workspace");
        std::fs::create_dir_all(&ws).unwrap();
        ws
    }

    pub fn put_task(&self, spec: TaskSpec) {
        self.db
            .apply(WriteBatch::new(vec![StateWrite::Task {
                record: record(spec),
                expected_version: None,
            }]))
            .unwrap();
    }

    pub fn content_files(&self) -> usize {
        count_files(&artifacts_dir(&self.dir.path("state")).join("sha256"))
    }
}

fn count_files(dir: &Path) -> usize {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    entries
        .map(|e| e.unwrap().path())
        .map(|p| if p.is_dir() { count_files(&p) } else { 1 })
        .sum()
}

pub fn record(spec: TaskSpec) -> TaskRecord {
    TaskRecord {
        spec,
        status: TaskStatus::Created,
        state_version: 0,
        wait: None,
        cancel_propagation: CancelPropagation::Descendants,
        delegation_depth: 0,
        created_at: AT.into(),
        updated_at: AT.into(),
    }
}

pub fn output(name: &str, kind: ArtifactKind) -> OutputContract {
    OutputContract {
        id: format!("out-{name}"),
        name: name.into(),
        kind,
        content_type: None,
        relative_path: None,
        schema_id: None,
        required: true,
        min_count: 1,
        max_count: 1,
    }
}

pub fn spec(id: &str, outputs: Vec<OutputContract>) -> TaskSpec {
    let mut spec = fixtures::task_spec();
    spec.id = id.into();
    spec.revision = 1;
    spec.outputs = outputs;
    spec.inputs = vec![];
    spec
}

pub fn meta(task_id: &str, run_id: &str, output_name: &str) -> NewArtifact {
    NewArtifact {
        artifact_id: None,
        task_id: task_id.into(),
        task_revision: 1,
        run_id: run_id.into(),
        output_name: output_name.into(),
        kind: ArtifactKind::Text,
        content_type: "text/plain".into(),
        source_revision: None,
    }
}

pub fn vref(v: &ArtifactVersion) -> ArtifactVersionRef {
    ArtifactVersionRef {
        artifact_id: v.artifact_id.clone(),
        version_id: v.version_id.clone(),
    }
}

pub fn task_result(v: &ArtifactVersion) -> ArtifactHolder {
    ArtifactHolder::TaskResult {
        task_id: v.task_id.clone(),
        task_revision: v.task_revision,
        run_id: v.run_id.clone(),
    }
}
