//! Self-update command (`rd-mcp --self-update`): checks GitHub Releases (or a custom URL) for
//! a newer release, verifies SHA-256 checksums, and atomically replaces the installed binaries.
//!
//! The default repository and optional base URL are baked in at compile time via `build.rs`:
//! - `RDMCP_UPDATE_REPO` (default: `hongkongkiwi-ai-lab/rustdesk-ai-remote`)
//! - `RDMCP_UPDATE_BASE_URL` (optional custom release mirror)

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use serde_json::Value;
use sha2::{Digest, Sha256};

/// Compile-time default GitHub `owner/repo` baked in by `build.rs`.
pub const DEFAULT_UPDATE_REPO: &str = env!("RDMCP_UPDATE_REPO");
/// Optional compile-time custom release base URL baked in by `build.rs` (empty = GitHub API).
pub const DEFAULT_UPDATE_BASE_URL: &str = env!("RDMCP_UPDATE_BASE_URL");

#[derive(Clone, Debug)]
pub struct SelfUpdateOptions {
    /// GitHub `owner/repo` override (default: compile-time `RDMCP_UPDATE_REPO`).
    pub repo: String,
    /// Optional custom base URL (serves `latest.json` or GitHub-compatible `/releases/latest`).
    pub base_url: Option<String>,
    /// Target release tag (e.g. `v0.2.0`); `None` = latest release.
    pub target_version: Option<String>,
    /// Check only without downloading/installing.
    pub check_only: bool,
    /// Force update even when already up-to-date or installed under Homebrew Cellar.
    pub force: bool,
}

impl Default for SelfUpdateOptions {
    fn default() -> Self {
        let base_url = (!DEFAULT_UPDATE_BASE_URL.trim().is_empty())
            .then(|| DEFAULT_UPDATE_BASE_URL.trim().to_string());
        Self {
            repo: DEFAULT_UPDATE_REPO.to_string(),
            base_url,
            target_version: None,
            check_only: false,
            force: false,
        }
    }
}

/// Target triple string matching our release tarball naming convention.
pub fn current_target_triple() -> &'static str {
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    { "x86_64-unknown-linux-gnu" }
    #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
    { "aarch64-unknown-linux-gnu" }
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    { "aarch64-apple-darwin" }
    #[cfg(all(target_os = "macos", target_arch = "x86_64"))]
    { "x86_64-apple-darwin" }
    #[cfg(not(any(
        all(target_os = "linux", target_arch = "x86_64"),
        all(target_os = "linux", target_arch = "aarch64"),
        all(target_os = "macos", target_arch = "aarch64"),
        all(target_os = "macos", target_arch = "x86_64"),
    )))]
    { "unknown" }
}

/// True if the running executable appears to be managed by Homebrew.
pub fn is_homebrew_managed(exe: &Path) -> bool {
    let s = exe.to_string_lossy();
    s.contains("/Cellar/") || s.contains("/homebrew/")
}

/// Parse a semver string (`"v0.2.1"` or `"0.2.1"`) into `(major, minor, patch)`.
pub fn parse_semver(tag: &str) -> Option<(u64, u64, u64)> {
    let clean = tag.trim().trim_start_matches('v');
    let main = clean.split(['-', '+']).next()?;
    let mut parts = main.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts.next()?.parse().ok()?;
    Some((major, minor, patch))
}

/// True when `latest` is strictly newer than `current`.
pub fn is_newer(current: &str, latest: &str) -> bool {
    match (parse_semver(current), parse_semver(latest)) {
        (Some(c), Some(l)) => l > c,
        _ => latest.trim().trim_start_matches('v') != current.trim().trim_start_matches('v'),
    }
}

/// Parse a `SHA256SUMS` file and find the expected lowercase hex digest for `filename`.
pub fn find_checksum(sums: &str, filename: &str) -> Option<String> {
    for line in sums.lines() {
        let mut parts = line.split_whitespace();
        let Some(hash) = parts.next() else { continue };
        let Some(name) = parts.next() else { continue };
        let name = name.trim_start_matches('*').trim_start_matches("./");
        if name == filename && hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(bytes);
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// Build the release metadata URL from options.
pub fn release_metadata_url(opts: &SelfUpdateOptions) -> String {
    if let Some(base) = opts.base_url.as_deref() {
        let base = base.trim_end_matches('/');
        match opts.target_version.as_deref() {
            Some(tag) => format!("{base}/releases/tags/{tag}"),
            None => format!("{base}/releases/latest"),
        }
    } else {
        match opts.target_version.as_deref() {
            Some(tag) => format!("https://api.github.com/repos/{}/releases/tags/{tag}", opts.repo),
            None => format!("https://api.github.com/repos/{}/releases/latest", opts.repo),
        }
    }
}

/// Run the self-update workflow and print human-readable status to `out`.
pub async fn run(opts: SelfUpdateOptions, out: &mut dyn std::io::Write) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| format!("cannot locate running executable: {e}"))?;
    let install_dir = exe
        .parent()
        .ok_or_else(|| "running executable has no parent directory".to_string())?;

    if !opts.check_only && !opts.force && is_homebrew_managed(&exe) {
        return Err(format!(
            "rd-mcp appears to be managed by Homebrew ({}). Run `brew upgrade rd-mcp` instead, or pass `--self-update-force` to override.",
            exe.display()
        ));
    }

    let target = current_target_triple();
    if target == "unknown" {
        return Err("self-update is not supported on this OS/architecture".into());
    }

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(60))
        .user_agent(format!("rd-mcp/{}", crate::VERSION))
        .build()
        .map_err(|e| format!("HTTP client error: {e}"))?;

    let meta_url = release_metadata_url(&opts);
    let _ = writeln!(out, "Checking for updates from {meta_url}...");
    let resp = client
        .get(&meta_url)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .map_err(|e| format!("failed to fetch release metadata: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("release lookup failed with HTTP {} ({meta_url})", resp.status()));
    }
    let release: Value = resp
        .json()
        .await
        .map_err(|e| format!("invalid release JSON: {e}"))?;

    let tag = release
        .get("tag_name")
        .and_then(Value::as_str)
        .ok_or_else(|| "release metadata missing tag_name".to_string())?;
    let latest_ver = tag.trim_start_matches('v');
    let current_ver = crate::VERSION;

    if !opts.force && !is_newer(current_ver, latest_ver) {
        let _ = writeln!(out, "rd-mcp {current_ver} is already up to date (latest: {latest_ver}).");
        return Ok(());
    }

    let expected_asset = format!("rd-mcp-{latest_ver}-{target}.tar.gz");
    let assets = release
        .get("assets")
        .and_then(Value::as_array)
        .ok_or_else(|| "release metadata missing assets array".to_string())?;

    let asset = assets
        .iter()
        .find(|a| {
            let name = a.get("name").and_then(Value::as_str).unwrap_or("");
            name == expected_asset || (name.starts_with("rd-mcp-") && name.ends_with(&format!("-{target}.tar.gz")))
        })
        .ok_or_else(|| format!("no release asset found for target {target} (expected {expected_asset})"))?;

    let asset_name = asset["name"].as_str().unwrap_or(&expected_asset).to_string();
    let download_url = asset["browser_download_url"]
        .as_str()
        .ok_or_else(|| "release asset missing browser_download_url".to_string())?;

    if opts.check_only {
        let _ = writeln!(out, "Update available: {current_ver} -> {latest_ver} ({asset_name})");
        let _ = writeln!(out, "Download URL: {download_url}");
        return Ok(());
    }

    let _ = writeln!(out, "Downloading {asset_name} ({current_ver} -> {latest_ver})...");
    let archive_bytes = client
        .get(download_url)
        .send()
        .await
        .map_err(|e| format!("download failed: {e}"))?
        .error_for_status()
        .map_err(|e| format!("download returned error: {e}"))?
        .bytes()
        .await
        .map_err(|e| format!("failed to read archive body: {e}"))?;

    // Verify SHA-256 against SHA256SUMS asset when present in the release (required unless absent).
    if let Some(sums_asset) = assets.iter().find(|a| a.get("name").and_then(Value::as_str) == Some("SHA256SUMS")) {
        let sums_url = sums_asset["browser_download_url"]
            .as_str()
            .ok_or_else(|| "SHA256SUMS asset missing browser_download_url".to_string())?;
        let sums_text = client
            .get(sums_url)
            .send()
            .await
            .map_err(|e| format!("failed to download SHA256SUMS: {e}"))?
            .error_for_status()
            .map_err(|e| format!("SHA256SUMS download error: {e}"))?
            .text()
            .await
            .map_err(|e| format!("failed to read SHA256SUMS: {e}"))?;
        let expected_hash = find_checksum(&sums_text, &asset_name)
            .ok_or_else(|| format!("SHA256SUMS does not contain an entry for {asset_name}"))?;
        let actual_hash = sha256_hex(&archive_bytes);
        if actual_hash != expected_hash {
            return Err(format!(
                "SHA-256 checksum mismatch for {asset_name}: expected {expected_hash}, got {actual_hash}"
            ));
        }
        let _ = writeln!(out, "Verified SHA-256: {actual_hash}");
    } else {
        return Err("release does not provide SHA256SUMS; refusing unverified binary update".into());
    }

    // Extract tarball into a sibling temp dir and atomically replace installed binaries.
    let stage = install_dir.join(format!(".rd-mcp-update-{}", std::process::id()));
    let _ = fs::remove_dir_all(&stage);
    fs::create_dir_all(&stage).map_err(|e| format!("cannot create staging dir {}: {e}", stage.display()))?;
    let archive_path = stage.join(&asset_name);
    fs::write(&archive_path, &archive_bytes)
        .map_err(|e| format!("cannot write archive {}: {e}", archive_path.display()))?;

    let status = Command::new("tar")
        .args(["-xzf", archive_path.to_str().unwrap_or(""), "-C", stage.to_str().unwrap_or("")])
        .status()
        .map_err(|e| format!("failed to run tar: {e}"))?;
    if !status.success() {
        let _ = fs::remove_dir_all(&stage);
        return Err("tar extraction failed".into());
    }

    let mut installed = Vec::new();
    for bin_name in ["rd-mcp", "rd-mcp-devices", "headless-client"] {
        let src = find_extracted_bin(&stage, bin_name);
        if let Some(src_path) = src {
            let dst = install_dir.join(bin_name);
            atomic_replace(&src_path, &dst)?;
            installed.push(bin_name);
        }
    }
    let _ = fs::remove_dir_all(&stage);

    if installed.is_empty() {
        return Err("archive did not contain rd-mcp binaries".into());
    }
    let _ = writeln!(
        out,
        "Updated {} to {latest_ver} in {}",
        installed.join(", "),
        install_dir.display()
    );
    Ok(())
}

fn find_extracted_bin(stage: &Path, name: &str) -> Option<PathBuf> {
    let direct = stage.join(name);
    if direct.is_file() {
        return Some(direct);
    }
    for entry in fs::read_dir(stage).ok()?.flatten() {
        let candidate = entry.path().join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn atomic_replace(src: &Path, dst: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(src, fs::Permissions::from_mode(0o755))
        .map_err(|e| format!("chmod failed on {}: {e}", src.display()))?;
    let tmp_dst = dst.with_file_name(format!(
        ".{}.new.{}",
        dst.file_name().and_then(|n| n.to_str()).unwrap_or("bin"),
        std::process::id()
    ));
    fs::copy(src, &tmp_dst).map_err(|e| format!("copy to {} failed: {e}", tmp_dst.display()))?;
    fs::set_permissions(&tmp_dst, fs::Permissions::from_mode(0o755))
        .map_err(|e| format!("chmod failed on {}: {e}", tmp_dst.display()))?;
    fs::rename(&tmp_dst, dst).map_err(|e| {
        let _ = fs::remove_file(&tmp_dst);
        format!("cannot replace {}: {e}", dst.display())
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_comparison_and_url_building() {
        assert!(is_newer("0.1.0", "0.2.0"));
        assert!(is_newer("0.1.0", "v0.1.1"));
        assert!(!is_newer("0.2.0", "0.2.0"));
        assert!(!is_newer("0.2.0", "0.1.9"));

        let mut opts = SelfUpdateOptions::default();
        assert_eq!(opts.repo, "hongkongkiwi-ai-lab/rustdesk-ai-remote");
        assert_eq!(
            release_metadata_url(&opts),
            "https://api.github.com/repos/hongkongkiwi-ai-lab/rustdesk-ai-remote/releases/latest"
        );
        opts.target_version = Some("v0.3.0".into());
        assert_eq!(
            release_metadata_url(&opts),
            "https://api.github.com/repos/hongkongkiwi-ai-lab/rustdesk-ai-remote/releases/tags/v0.3.0"
        );
        opts.base_url = Some("https://mirror.example.com/rd".into());
        assert_eq!(
            release_metadata_url(&opts),
            "https://mirror.example.com/rd/releases/tags/v0.3.0"
        );
    }

    #[test]
    fn checksum_parsing_and_homebrew_detection() {
        let hash = sha256_hex(b"hello");
        let sums = format!("{hash}  rd-mcp-0.2.0-aarch64-apple-darwin.tar.gz\n");
        assert_eq!(
            find_checksum(&sums, "rd-mcp-0.2.0-aarch64-apple-darwin.tar.gz").as_deref(),
            Some(hash.as_str())
        );
        assert!(find_checksum(&sums, "other.tar.gz").is_none());
        assert!(is_homebrew_managed(Path::new("/opt/homebrew/Cellar/rd-mcp/0.2.0/bin/rd-mcp")));
        assert!(!is_homebrew_managed(Path::new("/home/user/.local/opt/rd-mcp/rd-mcp")));
    }
}
