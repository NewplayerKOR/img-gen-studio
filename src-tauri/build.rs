fn main() {
    // 아이콘 파일 교체 시 Windows 리소스(resource.lib)와 컨텍스트 아이콘이 자동 재빌드되도록 감지 등록함
    println!("cargo:rerun-if-changed=icons/icon.ico");
    println!("cargo:rerun-if-changed=icons/32x32.png");
    println!("cargo:rerun-if-changed=icons/128x128.png");
    println!("cargo:rerun-if-changed=icons/128x128@2x.png");
    println!("cargo:rerun-if-changed=icons/icon.png");
    tauri_build::build()
}
