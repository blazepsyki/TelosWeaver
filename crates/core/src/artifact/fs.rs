//! 내용 해시 주소 파일 저장소 (Spec §5.3 "저장", H0 D2, ART-01·03).
//!
//! - 내용은 `<root>/sha256/<hex 앞 2자>/<hex>`에 한 번만 저장합니다. 임시 파일에 쓰고 해시를 계산한 뒤 이름을 바꿔
//!   넣으므로 반쯤 쓴 파일이 내용 주소로 보이지 않습니다.
//! - Version 기록·참조는 영속 저장소([`Store`])에 둡니다. 같은 내용이어도 Version 기록은 따로 만듭니다.
//! - 읽을 때마다 전체 내용의 Checksum과 크기를 확인하고, 다르면 [`ArtifactError::Corrupt`]입니다.
//! - 정리는 참조가 남은 Version의 내용을 지우지 않습니다. 등록 직후 참조를 붙이기 전의 내용을 지우지 않도록
//!   마지막 수정 뒤 [`FsArtifactOptions::gc_grace`]가 지나지 않은 파일도 남깁니다.

use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use sha2::{Digest, Sha256};
use telos_schema::{
    ArtifactHolder, ArtifactReference, ArtifactVersion, ArtifactVersionRef,
    DEFAULT_ARTIFACT_MAX_BYTES,
};

use super::{ArtifactError, ArtifactStore, NewArtifact};
use crate::persistence::{StateWrite, Store, StoreError, WriteBatch};

/// Core 상태 디렉터리 아래 Artifact 내용 위치입니다 (§5.3, §14.1).
pub fn artifacts_dir(state_dir: &Path) -> PathBuf {
    state_dir.join("artifacts")
}

const CHECKSUM_PREFIX: &str = "sha256:";
const URI_PREFIX: &str = "artifact://sha256/";
const COPY_CHUNK: usize = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FsArtifactOptions {
    /// Version 하나의 크기 상한입니다. 기본은 [`DEFAULT_ARTIFACT_MAX_BYTES`](64 MiB)이며 설정으로 바꿉니다 (H0 D2).
    pub max_bytes: u64,
    /// 참조가 없어도 마지막 수정 뒤 이 시간이 지나지 않은 내용은 정리하지 않습니다.
    pub gc_grace: Duration,
}

impl Default for FsArtifactOptions {
    fn default() -> Self {
        Self {
            max_bytes: DEFAULT_ARTIFACT_MAX_BYTES,
            gc_grace: Duration::from_secs(24 * 60 * 60),
        }
    }
}

pub struct FsArtifactStore {
    root: PathBuf,
    store: Arc<dyn Store>,
    options: FsArtifactOptions,
}

impl FsArtifactStore {
    /// `root`(보통 [`artifacts_dir`])를 만들고 저장소를 엽니다.
    pub fn open(
        root: impl Into<PathBuf>,
        store: Arc<dyn Store>,
        options: FsArtifactOptions,
    ) -> Result<Self, ArtifactError> {
        let root = root.into();
        fs::create_dir_all(root.join("sha256")).map_err(io_error)?;
        fs::create_dir_all(root.join("tmp")).map_err(io_error)?;
        Ok(Self {
            root,
            store,
            options,
        })
    }

    pub fn options(&self) -> &FsArtifactOptions {
        &self.options
    }

    /// 저장 내용 경로. `checksum`이 `sha256:<64 hex>` 형식이 아니면 `None`입니다.
    pub fn content_path(&self, checksum: &str) -> Option<PathBuf> {
        let hex = checksum.strip_prefix(CHECKSUM_PREFIX)?;
        is_hex64(hex).then(|| self.root.join("sha256").join(&hex[..2]).join(hex))
    }

    /// 내용을 임시 파일로 복사하며 해시를 계산하고, 상한을 넘으면 중단합니다. 성공하면 내용 주소로 옮깁니다.
    fn ingest(&self, mut reader: impl Read) -> Result<(String, u64), ArtifactError> {
        let limit = self.options.max_bytes;
        let tmp_path = self
            .root
            .join("tmp")
            .join(format!("{}.part", random_suffix()?));
        let result = (|| {
            let mut tmp = File::create(&tmp_path).map_err(io_error)?;
            let mut hasher = Sha256::new();
            let mut size: u64 = 0;
            let mut buf = vec![0u8; COPY_CHUNK];
            loop {
                let n = match reader.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => n,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(e) => return Err(io_error(e)),
                };
                size += n as u64;
                if size > limit {
                    return Err(ArtifactError::TooLarge {
                        size_bytes: size,
                        limit,
                    });
                }
                hasher.update(&buf[..n]);
                tmp.write_all(&buf[..n]).map_err(io_error)?;
            }
            tmp.sync_all().map_err(io_error)?;
            drop(tmp);
            let hex = to_hex(&hasher.finalize());
            let dest = self
                .content_path(&format!("{CHECKSUM_PREFIX}{hex}"))
                .expect("hex digest is a valid checksum");
            // 같은 내용이 이미 온전히 있으면 다시 쓰지 않습니다(크기가 다르면 손상으로 보고 바꿉니다).
            let existing = fs::metadata(&dest).ok().filter(|m| m.is_file());
            if existing.is_some_and(|m| m.len() == size) {
                let _ = fs::remove_file(&tmp_path);
            } else {
                if let Some(parent) = dest.parent() {
                    fs::create_dir_all(parent).map_err(io_error)?;
                }
                fs::rename(&tmp_path, &dest).map_err(io_error)?;
            }
            Ok((hex, size))
        })();
        if result.is_err() {
            let _ = fs::remove_file(&tmp_path);
        }
        result
    }

    fn record(
        &self,
        meta: NewArtifact,
        hex: String,
        size_bytes: u64,
    ) -> Result<ArtifactVersion, ArtifactError> {
        let artifact_id = match meta.artifact_id {
            Some(id) => id,
            None => new_id("artifact")?,
        };
        let version = ArtifactVersion {
            artifact_id,
            version_id: new_id("artifact-version")?,
            task_id: meta.task_id,
            task_revision: meta.task_revision,
            run_id: meta.run_id,
            output_name: meta.output_name,
            kind: meta.kind,
            content_type: meta.content_type,
            storage_uri: format!("{URI_PREFIX}{hex}"),
            checksum: format!("{CHECKSUM_PREFIX}{hex}"),
            size_bytes,
            source_revision: meta.source_revision,
            created_at: crate::integration::timestamp(),
        };
        self.store
            .apply(WriteBatch::new(vec![StateWrite::ArtifactVersion {
                version: version.clone(),
            }]))
            .map_err(store_error)?;
        Ok(version)
    }

    fn version(&self, target: &ArtifactVersionRef) -> Result<ArtifactVersion, ArtifactError> {
        self.store
            .artifact_version(target)
            .map_err(store_error)?
            .ok_or_else(|| ArtifactError::NotFound {
                target: label(target),
            })
    }
}

impl ArtifactStore for FsArtifactStore {
    fn put_file(&self, meta: NewArtifact, path: &Path) -> Result<ArtifactVersion, ArtifactError> {
        // Windows는 디렉터리를 열 때 권한 오류를 내므로 먼저 종류를 확인합니다.
        if path.is_dir() {
            return Err(ArtifactError::NotFound {
                target: path.display().to_string(),
            });
        }
        let file = File::open(path).map_err(|e| match e.kind() {
            io::ErrorKind::NotFound => ArtifactError::NotFound {
                target: path.display().to_string(),
            },
            _ => io_error(e),
        })?;
        let metadata = file.metadata().map_err(io_error)?;
        if !metadata.is_file() {
            return Err(ArtifactError::NotFound {
                target: path.display().to_string(),
            });
        }
        // 미리 알 수 있는 초과는 복사 전에 거부합니다. 복사 중에 커져도 ingest가 다시 막습니다.
        if metadata.len() > self.options.max_bytes {
            return Err(ArtifactError::TooLarge {
                size_bytes: metadata.len(),
                limit: self.options.max_bytes,
            });
        }
        let (hex, size) = self.ingest(file)?;
        self.record(meta, hex, size)
    }

    fn put_bytes(&self, meta: NewArtifact, bytes: &[u8]) -> Result<ArtifactVersion, ArtifactError> {
        if bytes.len() as u64 > self.options.max_bytes {
            return Err(ArtifactError::TooLarge {
                size_bytes: bytes.len() as u64,
                limit: self.options.max_bytes,
            });
        }
        let (hex, size) = self.ingest(bytes)?;
        self.record(meta, hex, size)
    }

    fn read(
        &self,
        target: &ArtifactVersionRef,
        offset: u64,
        length: u32,
    ) -> Result<Vec<u8>, ArtifactError> {
        let version = self.version(target)?;
        let corrupt = || ArtifactError::Corrupt {
            target: label(target),
        };
        let path = self.content_path(&version.checksum).ok_or_else(corrupt)?;
        let mut file = match File::open(&path) {
            Ok(file) => file,
            // Version 기록은 있으나 내용이 없음: 정리됐거나 외부에서 지워짐
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Err(corrupt()),
            Err(e) => return Err(io_error(e)),
        };
        // 전체 내용을 확인한 뒤 요청한 범위만 돌려줍니다.
        let mut hasher = Sha256::new();
        let mut size: u64 = 0;
        let mut buf = vec![0u8; COPY_CHUNK];
        loop {
            let n = match file.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(io_error(e)),
            };
            size += n as u64;
            hasher.update(&buf[..n]);
        }
        if size != version.size_bytes
            || format!("{CHECKSUM_PREFIX}{}", to_hex(&hasher.finalize())) != version.checksum
        {
            return Err(corrupt());
        }
        if offset >= size {
            return Ok(Vec::new());
        }
        let take = (size - offset).min(u64::from(length));
        file.seek(SeekFrom::Start(offset)).map_err(io_error)?;
        let mut out = vec![0u8; take as usize];
        file.read_exact(&mut out).map_err(io_error)?;
        Ok(out)
    }

    fn add_reference(
        &self,
        target: &ArtifactVersionRef,
        holder: ArtifactHolder,
    ) -> Result<(), ArtifactError> {
        self.version(target)?;
        self.store
            .apply(WriteBatch::new(vec![StateWrite::ArtifactReference {
                reference: ArtifactReference {
                    target: target.clone(),
                    holder,
                    created_at: crate::integration::timestamp(),
                },
            }]))
            .map_err(store_error)?;
        Ok(())
    }

    fn collect_garbage(&self) -> Result<u64, ArtifactError> {
        let keep: HashSet<String> = self
            .store
            .referenced_artifact_checksums()
            .map_err(store_error)?
            .into_iter()
            .collect();
        let now = SystemTime::now();
        let grace = self.options.gc_grace;
        let old_enough = |path: &Path| -> bool {
            fs::metadata(path)
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| now.duration_since(t).ok())
                .is_some_and(|age| age >= grace)
        };
        let mut removed = 0;
        for shard in read_dir(&self.root.join("sha256"))? {
            if !shard.is_dir() {
                continue;
            }
            for file in read_dir(&shard)? {
                let Some(hex) = file.file_name().and_then(|n| n.to_str()) else {
                    continue;
                };
                if !file.is_file() || !is_hex64(hex) {
                    continue;
                }
                if keep.contains(&format!("{CHECKSUM_PREFIX}{hex}")) || !old_enough(&file) {
                    continue;
                }
                fs::remove_file(&file).map_err(io_error)?;
                removed += 1;
            }
        }
        // 중단된 등록이 남긴 임시 파일
        for file in read_dir(&self.root.join("tmp"))? {
            if file.is_file() && old_enough(&file) {
                let _ = fs::remove_file(&file);
            }
        }
        Ok(removed)
    }
}

fn read_dir(dir: &Path) -> Result<Vec<PathBuf>, ArtifactError> {
    match fs::read_dir(dir) {
        Ok(entries) => entries
            .map(|e| e.map(|e| e.path()).map_err(io_error))
            .collect(),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(io_error(e)),
    }
}

fn is_hex64(text: &str) -> bool {
    text.len() == 64
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn label(target: &ArtifactVersionRef) -> String {
    format!("{}/{}", target.artifact_id, target.version_id)
}

fn new_id(prefix: &str) -> Result<String, ArtifactError> {
    crate::execution::new_id(prefix).map_err(|e| ArtifactError::Io { message: e.message })
}

fn random_suffix() -> Result<String, ArtifactError> {
    let mut bytes = [0u8; 12];
    getrandom::fill(&mut bytes).map_err(|e| ArtifactError::Io {
        message: e.to_string(),
    })?;
    Ok(to_hex(&bytes))
}

fn io_error(e: io::Error) -> ArtifactError {
    ArtifactError::Io {
        message: e.to_string(),
    }
}

fn store_error(e: StoreError) -> ArtifactError {
    ArtifactError::Io {
        message: e.to_string(),
    }
}
