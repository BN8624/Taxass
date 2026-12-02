// 빌드 번호(커밋 앞 7자리)를 TAXLOOM_BUILD로 넘긴다. CI는 GITHUB_SHA, 로컬은 git에서 읽는다.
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
    println!("cargo:rustc-env=TAXLOOM_BUILD={short}");
    println!("cargo:rerun-if-env-changed=GITHUB_SHA");
    println!("cargo:rerun-if-changed=../../.git/HEAD");
    println!("cargo:rerun-if-changed=../../.git/refs/heads");
}
