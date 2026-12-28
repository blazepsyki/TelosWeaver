//! Git CLI 호출과 출력 해석 (Spec §10, GIT-01~05·08).
//!
//! 셸을 거치지 않고 인자 배열로 실행하며, 대화형 입력(자격 묻기)과 사용자 Hook·서명을 끕니다.
//! 사람이 읽는 메시지가 아니라 `-z`·`--porcelain` 출력만 해석합니다.

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use telos_schema::{FileChange, INJECTED_WORKSPACE_PATHS};

use super::WorkspaceError;

/// Core가 만드는 Commit의 작성자입니다. 사용자 Git 설정의 서명·Hook을 쓰지 않습니다.
const IDENTITY: [&str; 8] = [
    "-c",
    "user.name=TelosWeaver",
    "-c",
    "user.email=telos-weaver@localhost",
    "-c",
    "commit.gpgsign=false",
    "-c",
    "core.hooksPath=",
];

#[derive(Debug, Clone)]
pub(super) struct Git {
    program: PathBuf,
}

impl Git {
    pub fn new(program: PathBuf) -> Self {
        Self { program }
    }

    fn command(&self, dir: &Path, args: &[&str]) -> Command {
        let mut command = crate::process::hidden_command(&self.program);
        command
            .arg("-C")
            .arg(dir)
            .args(args)
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_ASKPASS", "")
            .env("LC_ALL", "C")
            .stdin(Stdio::null());
        command
    }

    pub fn output(&self, dir: &Path, args: &[&str]) -> Result<Output, WorkspaceError> {
        self.command(dir, args)
            .output()
            .map_err(|e| WorkspaceError::Git {
                message: format!("git could not start: {e}"),
            })
    }

    /// 종료 코드 0이면 표준 출력(뒤 공백 제거)을, 아니면 표준 오류를 담은 오류를 돌려줍니다.
    pub fn text(&self, dir: &Path, args: &[&str]) -> Result<String, WorkspaceError> {
        let out = self.output(dir, args)?;
        if out.status.success() {
            Ok(String::from_utf8_lossy(&out.stdout).trim_end().to_string())
        } else {
            Err(failure(args, &out))
        }
    }

    pub fn bytes(&self, dir: &Path, args: &[&str]) -> Result<Vec<u8>, WorkspaceError> {
        let out = self.output(dir, args)?;
        if out.status.success() {
            Ok(out.stdout)
        } else {
            Err(failure(args, &out))
        }
    }

    /// Core 이름으로 Commit을 만드는 명령(사용자 서명·Hook 없음)
    pub fn text_as_core(&self, dir: &Path, args: &[&str]) -> Result<String, WorkspaceError> {
        let mut all: Vec<&str> = IDENTITY.to_vec();
        all.extend_from_slice(args);
        self.text(dir, &all)
    }

    pub fn output_as_core(&self, dir: &Path, args: &[&str]) -> Result<Output, WorkspaceError> {
        let mut all: Vec<&str> = IDENTITY.to_vec();
        all.extend_from_slice(args);
        self.output(dir, &all)
    }
}

pub(super) fn failure(args: &[&str], out: &Output) -> WorkspaceError {
    let stderr = String::from_utf8_lossy(&out.stderr);
    WorkspaceError::Git {
        message: format!(
            "git {} failed ({}): {}",
            args.first().copied().unwrap_or(""),
            out.status.code().map_or("signal".into(), |c| c.to_string()),
            stderr.trim()
        ),
    }
}

/// 주입 경로를 뺀 Pathspec (`-- . :(exclude).agents`)
pub(super) fn pathspec() -> Vec<String> {
    let mut spec = vec![".".to_string()];
    for prefix in INJECTED_WORKSPACE_PATHS {
        spec.push(format!(":(exclude){}", prefix.trim_end_matches('/')));
    }
    spec
}

/// `git status --porcelain=v1 -z` 결과입니다.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(super) struct Status {
    pub staged: Vec<String>,
    pub unstaged: Vec<String>,
    pub untracked: Vec<String>,
}

impl Status {
    pub fn is_clean(&self) -> bool {
        self.staged.is_empty() && self.unstaged.is_empty() && self.untracked.is_empty()
    }
}

pub(super) fn parse_status(raw: &[u8]) -> Status {
    let mut status = Status::default();
    let mut fields = raw.split(|b| *b == 0).filter(|f| !f.is_empty());
    while let Some(entry) = fields.next() {
        if entry.len() < 4 {
            continue;
        }
        let (x, y) = (entry[0], entry[1]);
        let path = String::from_utf8_lossy(&entry[3..]).to_string();
        // 이름 바꾸기·복사는 원래 경로가 다음 필드에 옵니다.
        if matches!(x, b'R' | b'C') {
            fields.next();
        }
        if x == b'?' {
            status.untracked.push(path);
            continue;
        }
        if x == b'!' {
            continue;
        }
        if x != b' ' {
            status.staged.push(path.clone());
        }
        if y != b' ' {
            status.unstaged.push(path);
        }
    }
    status
}

/// `git diff --name-status -z -M` 결과를 변경 목록으로 바꿉니다.
pub(super) fn parse_name_status(raw: &[u8]) -> Vec<FileChange> {
    let mut changes = Vec::new();
    let mut fields = raw
        .split(|b| *b == 0)
        .filter(|f| !f.is_empty())
        .map(|f| String::from_utf8_lossy(f).to_string());
    while let Some(code) = fields.next() {
        let Some(kind) = code.chars().next() else {
            continue;
        };
        match kind {
            'R' => {
                let (Some(from), Some(path)) = (fields.next(), fields.next()) else {
                    break;
                };
                changes.push(FileChange::Renamed { from, path });
            }
            'C' => {
                let (Some(_from), Some(path)) = (fields.next(), fields.next()) else {
                    break;
                };
                changes.push(FileChange::Added { path });
            }
            'A' => {
                if let Some(path) = fields.next() {
                    changes.push(FileChange::Added { path });
                }
            }
            'D' => {
                if let Some(path) = fields.next() {
                    changes.push(FileChange::Deleted { path });
                }
            }
            _ => {
                if let Some(path) = fields.next() {
                    changes.push(FileChange::Modified { path });
                }
            }
        }
    }
    changes
}

/// `-z` 파일 이름 목록을 읽습니다.
pub(super) fn parse_names(raw: &[u8]) -> Vec<String> {
    raw.split(|b| *b == 0)
        .filter(|name| !name.is_empty())
        .map(|name| {
            String::from_utf8_lossy(name)
                .trim_end_matches('\n')
                .to_string()
        })
        .collect()
}

/// `git worktree list --porcelain`에서 그 Branch를 꺼내 둔 작업 트리 경로를 찾습니다.
pub(super) fn checked_out_at(worktree_list: &str, branch: &str) -> Option<PathBuf> {
    let target = format!("branch refs/heads/{branch}");
    let mut current: Option<PathBuf> = None;
    for line in worktree_list.lines() {
        if let Some(path) = line.strip_prefix("worktree ") {
            current = Some(PathBuf::from(path));
        } else if line == target {
            return current;
        } else if line.is_empty() {
            current = None;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_separates_staged_unstaged_and_untracked() {
        let raw =
            b"M  staged.txt\0 M unstaged.txt\0MM both.txt\0?? new.txt\0R  renamed.txt\0old.txt\0";
        let status = parse_status(raw);
        assert_eq!(status.staged, vec!["staged.txt", "both.txt", "renamed.txt"]);
        assert_eq!(status.unstaged, vec!["unstaged.txt", "both.txt"]);
        assert_eq!(status.untracked, vec!["new.txt"]);
    }

    #[test]
    fn name_status_maps_each_change() {
        let raw = b"A\0a.txt\0M\0m.txt\0D\0d.txt\0R100\0old.txt\0new.txt\0T\0t.txt\0";
        assert_eq!(
            parse_name_status(raw),
            vec![
                FileChange::Added {
                    path: "a.txt".into()
                },
                FileChange::Modified {
                    path: "m.txt".into()
                },
                FileChange::Deleted {
                    path: "d.txt".into()
                },
                FileChange::Renamed {
                    from: "old.txt".into(),
                    path: "new.txt".into()
                },
                FileChange::Modified {
                    path: "t.txt".into()
                },
            ]
        );
    }

    #[test]
    fn finds_the_worktree_holding_a_branch() {
        let list = "worktree /repo\nHEAD 1111\nbranch refs/heads/master\n\nworktree /wt/a\nHEAD 2222\nbranch refs/heads/telos/ws-a\n\nworktree /wt/d\nHEAD 3333\ndetached\n";
        assert_eq!(checked_out_at(list, "master"), Some(PathBuf::from("/repo")));
        assert_eq!(
            checked_out_at(list, "telos/ws-a"),
            Some(PathBuf::from("/wt/a"))
        );
        assert_eq!(checked_out_at(list, "other"), None);
    }
}
