//! Windows 실행 파일(`telos-weaver.exe`)에 아이콘을 넣습니다. 다른 OS에서는 아무 일도 하지 않습니다.

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    #[cfg(windows)]
    {
        println!("cargo::rerun-if-changed=../../assets/icons/TelosWeaver.ico");
        embed_resource::compile("../../assets/icons/TelosWeaver.rc", embed_resource::NONE)
            .manifest_optional()
            .unwrap();
    }
}
