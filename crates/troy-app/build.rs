const COMPONENT_MAX: u64 = u16::MAX as u64;

struct VersionInfo {
    full: String,
    packed: u64,
}

fn warn(message: &str) {
    println!("cargo:warning={message}");
}

fn read_env(name: &str) -> Option<String> {
    match std::env::var(name) {
        Ok(value) => Some(value),
        Err(std::env::VarError::NotPresent) => None,
        Err(std::env::VarError::NotUnicode(_)) => {
            warn(&format!("{name} is not valid unicode and was ignored"));
            None
        }
    }
}

fn read_env_nonempty(name: &str) -> Option<String> {
    read_env(name)
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

fn clamp_component(value: u64) -> u64 {
    value.min(COMPONENT_MAX)
}

fn pack_version(major: u64, minor: u64, patch: u64, build: u64) -> u64 {
    (clamp_component(major) << 48)
        | (clamp_component(minor) << 32)
        | (clamp_component(patch) << 16)
        | clamp_component(build)
}

fn parse_numeric_components(version: &str) -> [u64; 4] {
    let mut components = [0u64; 4];
    let mut index = 0usize;
    let mut digits = String::new();
    let mut flush = |digits: &mut String, index: &mut usize| {
        if digits.is_empty() || *index >= components.len() {
            digits.clear();
            return;
        }
        components[*index] = digits.parse::<u64>().unwrap_or(u64::MAX);
        *index += 1;
        digits.clear();
    };
    for ch in version.chars() {
        if ch.is_ascii_digit() {
            digits.push(ch);
        } else {
            flush(&mut digits, &mut index);
            if ch != '.' {
                break;
            }
        }
    }
    flush(&mut digits, &mut index);
    components
}

fn cargo_numeric(name: &str) -> u64 {
    match read_env(name) {
        Some(raw) => match raw.parse::<u64>() {
            Ok(value) => value,
            Err(_) => {
                warn(&format!("{name}='{raw}' is not a number; using 0"));
                0
            }
        },
        None => 0,
    }
}

fn build_number() -> u64 {
    match read_env_nonempty("TROY_BUILD_NUMBER") {
        Some(raw) => match raw.parse::<u64>() {
            Ok(value) => {
                if value > COMPONENT_MAX {
                    warn(&format!(
                        "TROY_BUILD_NUMBER={value} exceeds {COMPONENT_MAX}; clamped"
                    ));
                }
                clamp_component(value)
            }
            Err(_) => {
                warn(&format!(
                    "TROY_BUILD_NUMBER='{raw}' is not an unsigned integer; using 0"
                ));
                0
            }
        },
        None => 0,
    }
}

fn resolve_version(is_windows_target: bool) -> VersionInfo {
    let base = read_env_nonempty("CARGO_PKG_VERSION").unwrap_or_else(|| {
        warn("CARGO_PKG_VERSION is missing; using 0.0.0");
        "0.0.0".to_string()
    });

    if let Some(release) = read_env_nonempty("TROY_RELEASE_VERSION") {
        let [major, minor, patch, build] = parse_numeric_components(&release);
        return VersionInfo {
            packed: pack_version(major, minor, patch, build),
            full: release,
        };
    }

    let major = cargo_numeric("CARGO_PKG_VERSION_MAJOR");
    let minor = cargo_numeric("CARGO_PKG_VERSION_MINOR");
    let patch = cargo_numeric("CARGO_PKG_VERSION_PATCH");

    if is_windows_target {
        let build = build_number();
        return VersionInfo {
            full: format!("{base}.{build}"),
            packed: pack_version(major, minor, patch, build),
        };
    }

    let full = match read_env_nonempty("TROY_RPM_RELEASE") {
        Some(release) => format!("{base}-{release}"),
        None => base,
    };
    VersionInfo {
        full,
        packed: pack_version(major, minor, patch, 0),
    }
}

#[cfg(windows)]
fn embed_windows_resources(version: &VersionInfo) {
    println!("cargo:rerun-if-changed=../troy-ui/assets/troy-app.ico");

    let mut res = winresource::WindowsResource::new();
    res.set_icon("../troy-ui/assets/troy-app.ico")
        .set_version_info(winresource::VersionInfo::FILEVERSION, version.packed)
        .set_version_info(winresource::VersionInfo::PRODUCTVERSION, version.packed)
        .set("CompanyName", "Qzartec")
        .set("ProductName", "Troy Disk Auditor")
        .set("FileDescription", "Troy Disk Auditor")
        .set("FileVersion", &version.full)
        .set("ProductVersion", &version.full)
        .set("InternalName", "troy-disk-auditor")
        .set("OriginalFilename", "troy-disk-auditor.exe")
        .set("LegalCopyright", "Copyright 2026 Andrey Filatov, Egor Filatov");

    if let Err(err) = res.compile() {
        let is_release = read_env("PROFILE").as_deref() == Some("release");
        if is_release {
            eprintln!("error: failed to compile Troy Windows resources: {err}");
            std::process::exit(1);
        }
        warn(&format!(
            "failed to compile Troy Windows resources: {err}; building without icon and version info"
        ));
    }
}

fn main() {
    println!("cargo:rerun-if-env-changed=TROY_BUILD_NUMBER");
    println!("cargo:rerun-if-env-changed=TROY_RPM_RELEASE");
    println!("cargo:rerun-if-env-changed=TROY_RELEASE_VERSION");
    println!("cargo:rerun-if-env-changed=PROFILE");

    let is_windows_target = read_env("CARGO_CFG_TARGET_OS").as_deref() == Some("windows");
    let version = resolve_version(is_windows_target);
    println!("cargo:rustc-env=TROY_RELEASE_VERSION={}", version.full);

    #[cfg(windows)]
    if is_windows_target {
        embed_windows_resources(&version);
    }
    #[cfg(not(windows))]
    let _ = version.packed;
}
