// 빌드 번호(커밋 앞 7자리)를 TAXASS_BUILD로 넘긴다. CI는 GITHUB_SHA, 로컬은 git에서 읽는다.
fn main() {
    let sha = std::env::var("GITHUB_SHA").ok().or_else(|| {
        std::process::Command::new("git")
            .args(["rev-parse", "HEAD"])
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
    });
    let short = sha.map(|s| s.chars().take(7).collect::<String>()).unwrap_or_else(|| "dev".into());
    println!("cargo:rustc-env=TAXASS_BUILD={short}");
    // 화면에 보일 버전은 릴리스 태그에서 온다(ci.yml의 release). Cargo.toml의 버전은 올리지 않아 쓰지 않는다.
    let tag = std::env::var("TAXASS_TAG").unwrap_or_default();
    let version = tag.strip_prefix('v').unwrap_or(&tag);
    println!("cargo:rustc-env=TAXASS_VERSION={}", if version.is_empty() { "개발용" } else { version });
    println!("cargo:rerun-if-env-changed=TAXASS_TAG");
    // 업데이트가 앞뒤 버전을 가리는 커밋 시각. 모르면 0이고 그 빌드는 업데이트를 권하지 않는다.
    let time = std::process::Command::new("git")
        .args(["show", "-s", "--format=%ct", "HEAD"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8_lossy(&o.stdout).trim().parse::<u64>().ok())
        .unwrap_or(0);
    println!("cargo:rustc-env=TAXASS_TIME={time}");
    println!("cargo:rerun-if-env-changed=GITHUB_SHA");
    // Windows 주 스레드 스택은 1MB다. 화면을 그리는 도중 확인 창(rfd)을 띄우면 그 위에 창 처리가 겹쳐 개발 빌드가 넘쳤다.
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-link-arg-bins=/STACK:8388608");
    }
    println!("cargo:rerun-if-changed=../../.git/HEAD");
    println!("cargo:rerun-if-changed=../../.git/refs/heads");
}
