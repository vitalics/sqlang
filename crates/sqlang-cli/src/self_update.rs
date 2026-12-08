use std::io::{Read, Write};
use std::time::Duration;

use sha2::{Digest, Sha256};

const API_ROOT: &str = "https://api.github.com";
const DOWNLOAD_ROOT: &str = "https://github.com/vitalics/sqlang/releases/download";
const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
const MAX_RESPONSE: u64 = 128 * 1024 * 1024;
const USAGE: &str = "Usage: sqlang self-update [--check] [--version <vX.Y.Z>]\n\
                     \n\
                     --check    report whether a newer release is available; do not download it\n\
                     --version  install a specific release tag instead of the latest release";

#[derive(Default)]
struct Args {
    check: bool,
    version: Option<String>,
    help: bool,
}

fn parse_args(args: Vec<String>) -> Result<Args, String> {
    let mut parsed = Args::default();
    let mut it = args.into_iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "-h" | "--help" => parsed.help = true,
            "--check" => parsed.check = true,
            "--version" => {
                let version = it.next().ok_or("--version needs a release tag")?;
                if version.is_empty()
                    || !version.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
                {
                    return Err("invalid release tag".into());
                }
                parsed.version = Some(version);
            }
            _ => return Err(format!("unknown self-update argument '{arg}'\n\n{USAGE}")),
        }
    }
    Ok(parsed)
}

pub fn run(args: Vec<String>) -> Result<String, String> {
    let args = parse_args(args)?;
    if args.help {
        return Ok(USAGE.into());
    }
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(10))
        .timeout(Duration::from_secs(60))
        .user_agent(concat!("sqlang/", env!("CARGO_PKG_VERSION")))
        .build();
    let release = release(&agent, args.version.as_deref())?;
    if release.trim_start_matches('v') == CURRENT_VERSION {
        return Ok(format!("sqlang {CURRENT_VERSION} is already up to date"));
    }
    if args.check {
        return Ok(format!("update available: {CURRENT_VERSION} -> {release}\nRun `sqlang self-update` to install it"));
    }
    let binary = download(&agent, &release, DOWNLOAD_ROOT)?;
    install(&binary)?;
    Ok(format!("updated sqlang {CURRENT_VERSION} -> {release}"))
}

fn install(binary: &[u8]) -> Result<(), String> {
    let current = std::env::current_exe().map_err(|e| format!("could not locate the current executable: {e}"))?;
    let directory = current.parent().ok_or("current executable has no parent directory")?;
    let mut temporary = tempfile::NamedTempFile::new_in(directory)
        .map_err(|e| format!("could not create an update file beside {}: {e}", current.display()))?;
    temporary.write_all(binary).map_err(|e| format!("could not write the update file: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        temporary.as_file().set_permissions(std::fs::Permissions::from_mode(0o755))
            .map_err(|e| format!("could not make the update executable: {e}"))?;
    }
    temporary.flush().map_err(|e| format!("could not flush the update file: {e}"))?;
    self_replace::self_replace(temporary.path()).map_err(|e| format!("could not replace {}: {e}", current.display()))
}

fn release(agent: &ureq::Agent, requested: Option<&str>) -> Result<String, String> {
    let endpoint = match requested {
        Some(tag) => format!("{API_ROOT}/repos/vitalics/sqlang/releases/tags/{tag}"),
        None => format!("{API_ROOT}/repos/vitalics/sqlang/releases/latest"),
    };
    let body = get(agent, &endpoint, 1024 * 1024)?;
    let value: serde_json::Value = serde_json::from_slice(&body).map_err(|e| format!("invalid GitHub release response: {e}"))?;
    value
        .get("tag_name")
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| "GitHub release response has no tag_name".into())
}

fn target() -> Result<&'static str, String> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => Ok("aarch64-apple-darwin"),
        ("macos", "x86_64") => Ok("x86_64-apple-darwin"),
        ("linux", "x86_64") => Ok("x86_64-unknown-linux-gnu"),
        ("linux", "aarch64") => Ok("aarch64-unknown-linux-gnu"),
        ("windows", "x86_64") => Ok("x86_64-pc-windows-msvc"),
        (os, arch) => Err(format!("no prebuilt release for {os}/{arch}; reinstall from source instead")),
    }
}

fn asset_name(release: &str) -> Result<String, String> {
    let extension = if cfg!(windows) { "zip" } else { "tar.gz" };
    Ok(format!("sqlang-{release}-{}.{}", target()?, extension))
}

fn download(agent: &ureq::Agent, release: &str, root: &str) -> Result<Vec<u8>, String> {
    let asset = asset_name(release)?;
    let checksums = get(agent, &format!("{root}/{release}/SHA256SUMS"), 1024 * 1024)?;
    let expected = expected_checksum(&checksums, &asset)?;
    let archive = get(agent, &format!("{root}/{release}/{asset}"), MAX_RESPONSE)?;
    let actual = hex::encode(Sha256::digest(&archive));
    if actual != expected {
        return Err(format!("checksum mismatch for {asset}: expected {expected}, got {actual}"));
    }
    extract_binary(&archive)
}

fn expected_checksum(checksums: &[u8], asset: &str) -> Result<String, String> {
    let text = std::str::from_utf8(checksums).map_err(|_| "SHA256SUMS is not UTF-8")?;
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        let Some(hash) = parts.next() else { continue };
        let Some(path) = parts.next() else { continue };
        if path.trim_start_matches('*').trim_start_matches("./") == asset {
            if hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Ok(hash.to_ascii_lowercase());
            }
            return Err(format!("invalid checksum for {asset}"));
        }
    }
    Err(format!("SHA256SUMS has no entry for {asset}"))
}

#[cfg(not(windows))]
fn extract_binary(archive: &[u8]) -> Result<Vec<u8>, String> {
    let decoder = flate2::read::GzDecoder::new(archive);
    let mut tar = tar::Archive::new(decoder);
    for entry in tar.entries().map_err(|e| format!("invalid release archive: {e}"))? {
        let entry = entry.map_err(|e| format!("invalid release archive: {e}"))?;
        if entry.path().map_err(|e| format!("invalid release archive path: {e}"))? == std::path::Path::new("sqlang") {
            let mut binary = Vec::new();
            entry.take(MAX_RESPONSE + 1).read_to_end(&mut binary).map_err(|e| format!("could not read sqlang from archive: {e}"))?;
            if binary.len() as u64 > MAX_RESPONSE {
                return Err("release binary is too large".into());
            }
            if binary.is_empty() {
                return Err("release binary is empty".into());
            }
            return Ok(binary);
        }
    }
    Err("release archive does not contain sqlang".into())
}

#[cfg(windows)]
fn extract_binary(archive: &[u8]) -> Result<Vec<u8>, String> {
    let cursor = std::io::Cursor::new(archive);
    let mut zip = zip::ZipArchive::new(cursor).map_err(|e| format!("invalid release archive: {e}"))?;
    let mut entry = zip.by_name("sqlang.exe").map_err(|_| "release archive does not contain sqlang.exe".to_owned())?;
    let mut binary = Vec::new();
    entry.take(MAX_RESPONSE + 1).read_to_end(&mut binary).map_err(|e| format!("could not read sqlang.exe from archive: {e}"))?;
    if binary.len() as u64 > MAX_RESPONSE {
        return Err("release binary is too large".into());
    }
    if binary.is_empty() {
        return Err("release binary is empty".into());
    }
    Ok(binary)
}

fn get(agent: &ureq::Agent, url: &str, limit: u64) -> Result<Vec<u8>, String> {
    let response = agent.get(url).call().map_err(|e| format!("GET {url} failed: {e}"))?;
    let mut body = Vec::new();
    response.into_reader().take(limit + 1).read_to_end(&mut body).map_err(|e| format!("could not read {url}: {e}"))?;
    if body.len() as u64 > limit {
        return Err(format!("response from {url} is too large"));
    }
    Ok(body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_support_check_and_a_specific_version() {
        let args = parse_args(vec!["--check".into(), "--version".into(), "v1.2.3".into()]).unwrap();
        assert!(args.check);
        assert_eq!(args.version.as_deref(), Some("v1.2.3"));
        assert!(parse_args(vec!["--version".into(), "../bad".into()]).is_err());
        assert!(parse_args(vec!["--write".into()]).is_err());
    }

    #[test]
    fn checksum_must_match_the_selected_asset() {
        let sums = b"abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789  ./sqlang-v1-a.tar.gz\n";
        assert_eq!(expected_checksum(sums, "sqlang-v1-a.tar.gz").unwrap(), "abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789");
        assert!(expected_checksum(sums, "sqlang-v2-a.tar.gz").is_err());
        assert!(expected_checksum(b"short  ./sqlang-v1-a.tar.gz", "sqlang-v1-a.tar.gz").is_err());
    }

    #[cfg(not(windows))]
    #[test]
    fn extracts_only_the_binary_from_the_release_archive() {
        let mut builder = tar::Builder::new(Vec::new());
        let bytes = b"new sqlang binary";
        let mut header = tar::Header::new_gnu();
        header.set_path("sqlang").unwrap();
        header.set_size(bytes.len() as u64);
        header.set_mode(0o755);
        header.set_cksum();
        builder.append(&header, &bytes[..]).unwrap();
        let tar = builder.into_inner().unwrap();
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        std::io::Write::write_all(&mut encoder, &tar).unwrap();
        let archive = encoder.finish().unwrap();
        assert_eq!(extract_binary(&archive).unwrap(), bytes);
    }

    #[test]
    fn current_platform_has_a_release_target() {
        let expected_os = match std::env::consts::OS {
            "macos" => "apple-darwin",
            "linux" => "unknown-linux-gnu",
            "windows" => "pc-windows-msvc",
            other => panic!("unexpected test platform {other}"),
        };
        assert!(target().unwrap().ends_with(expected_os));
        let asset = asset_name("v9.8.7").unwrap();
        assert!(asset.starts_with("sqlang-v9.8.7-"));
    }
}
