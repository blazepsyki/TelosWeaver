//! Local Core API 서버 (Spec §3.3, §17). 소유: PH0-HOST, Phase 1 확장 PH1-HOST.
//! Wire types follow `telos_schema::api`. 서버는 연결·인증·구독을 맡고 메서드 처리는 [`ApiBackend`]가 합니다.

mod backend;
mod phase1;
mod security;
mod server;

pub use backend::{ApiBackend, EventStream, IntoApiBackend, JournalStream, Phase0Api};
pub use phase1::{PHASE1_API_PROTOCOL_VERSION, Phase1Api};
pub(crate) use security::write_private_file;
pub use server::{ApiServer, ApiServerConfig};
