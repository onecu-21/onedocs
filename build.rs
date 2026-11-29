//! 실행 파일에 앱 아이콘을 넣는다.

fn main() {
    println!("cargo:rerun-if-changed=assets/onedocs.rc");
    println!("cargo:rerun-if-changed=assets/onedocs.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        embed_resource::compile("assets/onedocs.rc", embed_resource::NONE)
            .manifest_optional()
            .expect("아이콘을 실행 파일에 넣지 못했습니다");
    }
}
