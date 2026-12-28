//! Worker가 보고한 출력의 등록과 출력 계약 검사 (Spec §5.2·§10, ART-01·02, DELEG-06·COMM-10의 P0).
//!
//! - 보고 전체를 먼저 검사하고, 하나라도 맞지 않으면 아무것도 등록하지 않습니다.
//! - Workspace 파일은 Workspace 안의 일반 파일만 받습니다. 절대 경로·`..`·Symlink 등으로 밖을 가리키거나
//!   주입 경로(`INJECTED_WORKSPACE_PATHS`)에 있는 파일은 거부합니다 (§10).
//! - 등록된 Version은 변경 가능한 경로가 아니라 복사한 내용입니다. 등록 뒤 Workspace 파일이 바뀌어도 영향이 없습니다.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

use telos_schema::{
    ArtifactKind, ArtifactVersion, INJECTED_WORKSPACE_PATHS, OutputContract, ReportedOutput,
    TaskSpec,
};

use super::{ArtifactError, ArtifactStore, NewArtifact};

/// 보고를 받은 Run입니다.
#[derive(Debug, Clone, Copy)]
pub struct OutputOrigin<'a> {
    pub task: &'a TaskSpec,
    pub run_id: &'a str,
    /// Run의 Workspace 루트. `none` Workspace면 `None`이며 파일 출력을 받지 않습니다.
    pub workspace_root: Option<&'a Path>,
    /// Git Workspace의 고정 Commit 등. 없으면 파일 출력은 Workspace 상대 경로를 출처로 적습니다.
    pub source_revision: Option<&'a str>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OutputError {
    /// Task 계약에 없는 출력 이름
    UnknownOutput {
        output_name: String,
    },
    /// `none` Workspace에서 파일 출력을 보고함
    NoWorkspace {
        output_name: String,
    },
    /// Workspace 밖을 가리키거나 형식이 잘못된 경로
    PathOutsideWorkspace {
        path: String,
    },
    /// Task MCP 주입 경로 안의 파일
    InjectedPath {
        path: String,
    },
    /// 계약이 정한 상대 경로와 다름
    PathMismatch {
        output_name: String,
        expected: String,
    },
    NotAFile {
        path: String,
    },
    /// 본문 출력의 Content Type이 계약과 다름
    ContentTypeMismatch {
        output_name: String,
        expected: String,
        found: String,
    },
    /// JSON 출력(`structured` 또는 `application/json`)이 JSON이 아님
    InvalidJson {
        output_name: String,
    },
    Artifact(ArtifactError),
}

impl From<ArtifactError> for OutputError {
    fn from(e: ArtifactError) -> Self {
        Self::Artifact(e)
    }
}

/// 보고를 검사하고 출력마다 불변 Version을 등록합니다. 보고 순서대로 돌려줍니다.
pub fn register_reported_outputs(
    store: &dyn ArtifactStore,
    origin: OutputOrigin<'_>,
    outputs: &[ReportedOutput],
) -> Result<Vec<ArtifactVersion>, OutputError> {
    enum Source {
        File(PathBuf, String),
        Text(String),
    }
    // 1단계: 모두 검사
    let mut plan = Vec::with_capacity(outputs.len());
    for output in outputs {
        let (name, content_type, source) = match output {
            ReportedOutput::WorkspaceFile {
                output_name,
                relative_path,
            } => {
                let contract = contract_for(origin.task, output_name)?;
                let root = origin
                    .workspace_root
                    .ok_or_else(|| OutputError::NoWorkspace {
                        output_name: output_name.clone(),
                    })?;
                let normalized = normalize_relative(relative_path)?;
                if let Some(expected) = &contract.relative_path
                    && normalize_relative(expected).ok().as_deref() != Some(normalized.as_str())
                {
                    return Err(OutputError::PathMismatch {
                        output_name: output_name.clone(),
                        expected: expected.clone(),
                    });
                }
                let path = resolve_inside(root, &normalized)?;
                let content_type = contract
                    .content_type
                    .clone()
                    .unwrap_or_else(|| default_content_type(contract.kind).to_string());
                (output_name, content_type, Source::File(path, normalized))
            }
            ReportedOutput::Inline {
                output_name,
                content_type,
                text,
            } => {
                // 여기서 거부해야 Worker가 같은 실행 안에서 고쳐 다시 보고할 수 있습니다.
                if let Some(expected) = &contract_for(origin.task, output_name)?.content_type
                    && !same_media_type(expected, content_type)
                {
                    return Err(OutputError::ContentTypeMismatch {
                        output_name: output_name.clone(),
                        expected: expected.clone(),
                        found: content_type.clone(),
                    });
                }
                (
                    output_name,
                    content_type.clone(),
                    Source::Text(text.clone()),
                )
            }
        };
        let contract = contract_for(origin.task, name)?;
        if expects_json(contract.kind, &content_type) {
            let valid = match &source {
                Source::Text(text) => serde_json::from_str::<serde_json::Value>(text).is_ok(),
                Source::File(path, _) => std::fs::read(path)
                    .ok()
                    .is_some_and(|b| serde_json::from_slice::<serde_json::Value>(&b).is_ok()),
            };
            if !valid {
                return Err(OutputError::InvalidJson {
                    output_name: name.clone(),
                });
            }
        }
        plan.push((contract.kind, name.clone(), content_type, source));
    }
    // 2단계: 등록
    let mut versions = Vec::with_capacity(plan.len());
    for (kind, output_name, content_type, source) in plan {
        let mut meta = NewArtifact {
            artifact_id: None,
            task_id: origin.task.id.clone(),
            task_revision: origin.task.revision,
            run_id: origin.run_id.to_string(),
            output_name,
            kind,
            content_type,
            source_revision: origin.source_revision.map(str::to_string),
        };
        let version = match source {
            Source::File(path, relative) => {
                if meta.source_revision.is_none() {
                    meta.source_revision = Some(relative);
                }
                store.put_file(meta, &path)?
            }
            Source::Text(text) => store.put_bytes(meta, text.as_bytes())?,
        };
        versions.push(version);
    }
    Ok(versions)
}

fn contract_for<'a>(task: &'a TaskSpec, name: &str) -> Result<&'a OutputContract, OutputError> {
    task.outputs
        .iter()
        .find(|o| o.name == name)
        .ok_or_else(|| OutputError::UnknownOutput {
            output_name: name.to_string(),
        })
}

fn expects_json(kind: ArtifactKind, content_type: &str) -> bool {
    kind == ArtifactKind::Structured
        || content_type
            .split(';')
            .next()
            .is_some_and(|t| t.trim().eq_ignore_ascii_case("application/json"))
}

/// 계약이 형식을 정하지 않았을 때 쓰는 기본 Content Type입니다.
pub fn default_content_type(kind: ArtifactKind) -> &'static str {
    match kind {
        ArtifactKind::Text | ArtifactKind::Document | ArtifactKind::Code => "text/plain",
        ArtifactKind::Diff => "text/x-diff",
        ArtifactKind::Structured => "application/json",
        ArtifactKind::File | ArtifactKind::Dataset => "application/octet-stream",
    }
}

/// Workspace 상대 경로를 `/` 구분의 정규 형식으로 바꿉니다. 절대 경로·드라이브·`..`·빈 경로는 거부합니다.
pub fn normalize_relative(path: &str) -> Result<String, OutputError> {
    let outside = || OutputError::PathOutsideWorkspace {
        path: path.to_string(),
    };
    let unified = path.replace('\\', "/");
    if unified.starts_with('/') || unified.contains(':') {
        return Err(outside());
    }
    let mut parts = Vec::new();
    for component in Path::new(&unified).components() {
        match component {
            Component::Normal(part) => parts.push(part.to_str().ok_or_else(outside)?.to_string()),
            Component::CurDir => {}
            _ => return Err(outside()),
        }
    }
    if parts.is_empty() {
        return Err(outside());
    }
    let normalized = parts.join("/");
    // 대소문자를 구분하지 않는 파일 시스템(Windows)에서 `.AGENTS/`로 우회하지 못하게 소문자로 비교합니다.
    let lower = normalized.to_ascii_lowercase();
    let injected = INJECTED_WORKSPACE_PATHS.iter().any(|prefix| {
        let prefix = prefix.to_ascii_lowercase();
        let dir = prefix.trim_end_matches('/');
        lower == dir || lower.starts_with(&prefix)
    });
    if injected {
        return Err(OutputError::InjectedPath { path: normalized });
    }
    Ok(normalized)
}

/// 실제 경로(Symlink 해석 뒤)가 Workspace 루트 안의 일반 파일인지 확인합니다.
fn resolve_inside(root: &Path, normalized: &str) -> Result<PathBuf, OutputError> {
    let outside = || OutputError::PathOutsideWorkspace {
        path: normalized.to_string(),
    };
    let root = root.canonicalize().map_err(|_| outside())?;
    let candidate = root.join(normalized);
    let real = candidate
        .canonicalize()
        .map_err(|_| OutputError::NotAFile {
            path: normalized.to_string(),
        })?;
    if !real.starts_with(&root) {
        return Err(outside());
    }
    // Symlink가 주입 경로 안을 가리키는 경우도 막습니다.
    if let Ok(rest) = real.strip_prefix(&root) {
        let rest = rest.to_string_lossy().replace('\\', "/");
        if rest != normalized {
            normalize_relative(&rest)?;
        }
    }
    if !real.is_file() {
        return Err(OutputError::NotAFile {
            path: normalized.to_string(),
        });
    }
    Ok(real)
}

/// 출력 계약을 만족하지 못한 이유입니다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OutputIssue {
    /// 필수 출력이 없음
    Missing { output_name: String },
    /// 개수가 `min_count`~`max_count` 밖
    Count {
        output_name: String,
        found: u32,
        min: u32,
        max: u32,
    },
    KindMismatch {
        output_name: String,
        expected: ArtifactKind,
        found: ArtifactKind,
    },
    ContentTypeMismatch {
        output_name: String,
        expected: String,
        found: String,
    },
    /// 계약에 없는 이름의 Version
    Unexpected { output_name: String },
}

/// Task 계약(`OutputContract`)과 결과 Version 목록을 대조합니다. 빈 목록이면 계약을 만족합니다 (§10 "산출물의 이름·개수·형식").
///
/// 실행 성공과 별개입니다. 문제가 있으면 Task는 완료되지 않습니다 (§5.3).
pub fn check_output_contract(
    contracts: &[OutputContract],
    versions: &[ArtifactVersion],
) -> Vec<OutputIssue> {
    let mut issues = Vec::new();
    let mut by_name: BTreeMap<&str, Vec<&ArtifactVersion>> = BTreeMap::new();
    for version in versions {
        by_name
            .entry(version.output_name.as_str())
            .or_default()
            .push(version);
    }
    for contract in contracts {
        let found = by_name.remove(contract.name.as_str()).unwrap_or_default();
        let count = found.len() as u32;
        if count == 0 {
            if contract.required || contract.min_count > 0 {
                issues.push(OutputIssue::Missing {
                    output_name: contract.name.clone(),
                });
            }
        } else if count < contract.min_count || count > contract.max_count {
            issues.push(OutputIssue::Count {
                output_name: contract.name.clone(),
                found: count,
                min: contract.min_count,
                max: contract.max_count,
            });
        }
        for version in found {
            if version.kind != contract.kind {
                issues.push(OutputIssue::KindMismatch {
                    output_name: contract.name.clone(),
                    expected: contract.kind,
                    found: version.kind,
                });
            }
            if let Some(expected) = &contract.content_type
                && !same_media_type(expected, &version.content_type)
            {
                issues.push(OutputIssue::ContentTypeMismatch {
                    output_name: contract.name.clone(),
                    expected: expected.clone(),
                    found: version.content_type.clone(),
                });
            }
        }
    }
    for name in by_name.into_keys() {
        issues.push(OutputIssue::Unexpected {
            output_name: name.to_string(),
        });
    }
    issues
}

fn same_media_type(a: &str, b: &str) -> bool {
    let base = |t: &str| {
        t.split(';')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase()
    };
    base(a) == base(b)
}
