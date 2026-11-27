//! Auto-updater. Checks GitHub Releases, downloads the new exe, verifies its
//! SHA-256 against the published `.sha256` file, and swaps it in on restart.

use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

pub const REPO: &str = "larosa023/Driftcord-Rust";
pub const ASSET: &str = "Driftcord.exe";

#[derive(Debug, thiserror::Error)]
pub enum UpdateError {
    #[error("network: {0}")]
    Http(#[from] reqwest::Error),
    #[error("file: {0}")]
    Io(#[from] std::io::Error),
    #[error("the release is missing {0}")]
    MissingAsset(String),
    #[error("download didn't match its checksum")]
    Checksum,
    #[error("bad version: {0}")]
    Version(#[from] semver::Error),
}

#[derive(Debug, Clone, Deserialize)]
pub struct Asset {
    pub name: String,
    pub browser_download_url: String,
    #[serde(default)]
    pub size: u64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Release {
    pub tag_name: String,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub prerelease: bool,
    #[serde(default)]
    pub draft: bool,
    pub assets: Vec<Asset>,
}

impl Release {
    pub fn version(&self) -> Result<semver::Version, semver::Error> {
        semver::Version::parse(self.tag_name.trim_start_matches('v'))
    }
    fn asset(&self, name: &str) -> Option<&Asset> {
        self.assets.iter().find(|a| a.name.eq_ignore_ascii_case(name))
    }
}

#[derive(Debug, Clone)]
pub struct Available {
    pub version: semver::Version,
    pub notes: String,
    release: Release,
}

/// Is `release` newer than `current` and usable?
pub fn is_update(current: &str, release: &Release) -> bool {
    let (Ok(cur), Ok(new)) = (semver::Version::parse(current), release.version()) else { return false };
    !release.draft && !release.prerelease && new > cur && release.asset(ASSET).is_some()
}

pub async fn check(http: &reqwest::Client, current: &str) -> Result<Option<Available>, UpdateError> {
    let rel: Release = http
        .get(format!("https://api.github.com/repos/{REPO}/releases/latest"))
        .header("User-Agent", "Driftcord-Rust-Updater")
        .header("Accept", "application/vnd.github+json")
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    if !is_update(current, &rel) {
        return Ok(None);
    }
    Ok(Some(Available { version: rel.version()?, notes: rel.body.clone(), release: rel }))
}

pub fn verify(data: &[u8], sha_file: &str) -> bool {
    let want = sha_file.split_whitespace().next().unwrap_or_default().to_ascii_lowercase();
    hex::encode(Sha256::digest(data)) == want
}

/// Download and verify the update, writing it next to the running exe as
/// `<exe>.new`. Call [`apply_on_restart`] (or restart) to finish.
pub async fn download(http: &reqwest::Client, up: &Available, exe: &Path) -> Result<PathBuf, UpdateError> {
    let bin = up.release.asset(ASSET).ok_or_else(|| UpdateError::MissingAsset(ASSET.into()))?;
    let sum_name = format!("{ASSET}.sha256");
    let sum = up.release.asset(&sum_name).ok_or(UpdateError::MissingAsset(sum_name))?;
    let get = |url: String| http.get(url).header("User-Agent", "Driftcord-Rust-Updater").send();
    let data = get(bin.browser_download_url.clone()).await?.error_for_status()?.bytes().await?;
    let sha = get(sum.browser_download_url.clone()).await?.error_for_status()?.text().await?;
    if !verify(&data, &sha) {
        return Err(UpdateError::Checksum);
    }
    let staged = exe.with_extension("exe.new");
    std::fs::write(&staged, &data)?;
    Ok(staged)
}

/// Swap the staged exe in. Windows lets a running exe be renamed but not
/// overwritten, so the current one becomes `.old` and is cleaned up next launch.
pub fn apply_on_restart(exe: &Path) -> Result<(), UpdateError> {
    let staged = exe.with_extension("exe.new");
    let old = exe.with_extension("exe.old");
    let _ = std::fs::remove_file(&old);
    std::fs::rename(exe, &old)?;
    if let Err(e) = std::fs::rename(&staged, exe) {
        let _ = std::fs::rename(&old, exe);
        return Err(e.into());
    }
    Ok(())
}

/// Remove leftovers from a previous update. Call at startup.
pub fn cleanup(exe: &Path) {
    let _ = std::fs::remove_file(exe.with_extension("exe.old"));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rel(tag: &str, assets: &[&str]) -> Release {
        Release {
            tag_name: tag.into(),
            body: String::new(),
            prerelease: false,
            draft: false,
            assets: assets.iter().map(|n| Asset { name: n.to_string(), browser_download_url: String::new(), size: 0 }).collect(),
        }
    }

    #[test]
    fn newer_with_asset_is_update() {
        assert!(is_update("1.0.0", &rel("v1.1.0", &[ASSET])));
        assert!(!is_update("1.1.0", &rel("v1.1.0", &[ASSET])));
        assert!(!is_update("1.0.0", &rel("v2.0.0", &["other.zip"])));
    }

    #[test]
    fn checksum() {
        let sum = hex::encode(Sha256::digest(b"abc"));
        assert!(verify(b"abc", &format!("{sum}  Driftcord.exe\n")));
        assert!(!verify(b"abd", &sum));
    }

    #[test]
    fn swap_and_rollback_files() {
        let dir = std::env::temp_dir().join(format!("dc-upd-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("Driftcord.exe");
        std::fs::write(&exe, b"old").unwrap();
        std::fs::write(exe.with_extension("exe.new"), b"new").unwrap();
        apply_on_restart(&exe).unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), b"new");
        cleanup(&exe);
        assert!(!exe.with_extension("exe.old").exists());
        std::fs::remove_dir_all(dir).ok();
    }
}
