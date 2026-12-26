//! Execution Supervisor — Adapter 실행 감독·이벤트 수집·취소 (Spec §7.3, §15). 소유: PH0-HOST·PH1-HOST.
//! OS 프로세스 제어는 `telos_adapters::runtime`을 사용합니다.
//!
//! - [`ExecutionSupervisor`]: Phase 0 메모리 실행 감독(Local API `runs.*`).
//! - [`HostExecutor`]: Phase 1 Scheduler의 [`crate::scheduler::RunExecutor`] 구현. 이벤트·사용량을 저장소에 남기고
//!   출력을 등록한 뒤 종료를 Scheduler에 보고합니다.
//! - [`LaunchBoard`]와 `Board*Launcher`: 저장된 문맥 Snapshot으로 Provider별 실행 조건을 만듭니다.

mod host;
mod launch;
mod mask;
mod outcome;
mod supervisor;
pub use host::*;
pub use launch::*;
pub use mask::{SecretSource, mask_text, mask_value};
pub use outcome::{RunOutcome, assistant_text, run_outcome};
pub use supervisor::*;
