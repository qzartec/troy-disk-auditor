fn main() {
    println!("cargo:rerun-if-env-changed=TROY_BUILD_NUMBER");
    println!("cargo:rerun-if-env-changed=TROY_RPM_RELEASE");

    let base = std::env::var("CARGO_PKG_VERSION").expect("CARGO_PKG_VERSION");

    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rerun-if-changed=../troy-ui/assets/troy-app.ico");

        let major: u64 = std::env::var("CARGO_PKG_VERSION_MAJOR")
            .unwrap_or_default()
            .parse()
            .unwrap_or(0);
        let minor: u64 = std::env::var("CARGO_PKG_VERSION_MINOR")
            .unwrap_or_default()
            .parse()
            .unwrap_or(0);
        let patch: u64 = std::env::var("CARGO_PKG_VERSION_PATCH")
            .unwrap_or_default()
            .parse()
            .unwrap_or(0);
        let build: u16 = std::env::var("TROY_BUILD_NUMBER")
            .unwrap_or_else(|_| "0".into())
            .parse()
            .expect("TROY_BUILD_NUMBER must be an unsigned 16-bit integer");

        let full_version = format!("{base}.{build}");
        let packed = (major << 48) | (minor << 32) | (patch << 16) | u64::from(build);
        println!("cargo:rustc-env=TROY_RELEASE_VERSION={full_version}");

        let mut res = winresource::WindowsResource::new();
        res.set_icon("../troy-ui/assets/troy-app.ico")
            .set_version_info(winresource::VersionInfo::FILEVERSION, packed)
            .set_version_info(winresource::VersionInfo::PRODUCTVERSION, packed)
            .set("CompanyName", "Qzartec")
            .set("ProductName", "Troy Disk Auditor")
            .set("FileDescription", "Troy Disk Auditor")
            .set("FileVersion", &full_version)
            .set("ProductVersion", &full_version)
            .set("InternalName", "troy-disk-auditor")
            .set("OriginalFilename", "troy-disk-auditor.exe")
            .set("LegalCopyright", "Copyright 2026 Andrey Filatov, Egor Filatov");
        res.compile().expect("compile Troy Windows resources");
        return;
    }

    let version = match std::env::var("TROY_RPM_RELEASE") {
        Ok(release) if !release.is_empty() => format!("{base}-{release}"),
        _ => base,
    };
    println!("cargo:rustc-env=TROY_RELEASE_VERSION={version}");
}
