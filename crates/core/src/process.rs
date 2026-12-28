//! Core가 직접 부르는 짧은 도구(`git`)의 실행 준비입니다. Provider 실행은 Adapter의 프로세스 Runtime이 맡습니다.
use std::{path::Path, process::Command};

/// 콘솔 창을 띄우지 않는 명령입니다. 확장은 Core를 콘솔 없이 시작하므로, Windows에서 그대로 실행하면
/// 콘솔 프로그램마다 새 창이 잠깐 나타납니다.
pub(crate) fn hidden_command(program: &Path) -> Command {
    #[allow(unused_mut)]
    let mut command = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
    }
    command
}
