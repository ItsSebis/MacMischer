//! Updates for the headless host: its Release asset is the bare executable, which replaces the
//! running one in place; the service manager then starts the new version (ADR 0003).

use macmischer_release::{Asset, Release};
use std::path::{Path, PathBuf};

/// The Release asset name of the headless build (docs/RELEASING.md).
pub fn asset_name(version: &str) -> String {
    format!("MacMischer-{version}-linux-arm64-headless")
}

/// The executable an Update replaces: only a Release build platform (64-bit ARM Linux), and only
/// when its folder is writable by us. None means Releases are announced, not installed.
pub fn replaceable_exe() -> Option<PathBuf> {
    if !cfg!(all(target_os = "linux", target_arch = "aarch64")) {
        return None;
    }
    let exe = std::env::current_exe().ok()?.canonicalize().ok()?;
    let dir = exe.parent()?;
    let probe = dir.join(".mm-write-probe");
    std::fs::write(&probe, b"").ok()?;
    let _ = std::fs::remove_file(&probe);
    Some(exe)
}

/// The newest Release if it is newer than this build.
pub fn check() -> Result<Option<Release>, String> {
    let json = macmischer_release::fetch_latest().ok_or("GitHub could not be reached")?;
    Ok(macmischer_release::newer(env!("CARGO_PKG_VERSION"), &json, asset_name))
}

/// Download `asset`, check its digest, and put it in place of `exe`, keeping the old one as
/// `<exe>.old`. On any error `exe` is unchanged.
pub fn install(asset: &Asset, exe: &Path, download: impl Fn(&str) -> Result<Vec<u8>, String>) -> Result<(), String> {
    let bytes = download(&asset.url)?;
    if macmischer_release::sha256_hex(&bytes) != asset.sha256 {
        return Err("Download is corrupt (checksum mismatch)".into());
    }
    if !bytes.starts_with(b"\x7fELF") {
        return Err("The downloaded file is not a program".into());
    }
    let fresh = with_suffix(exe, ".new");
    let placed = write_executable(&fresh, &bytes)
        .and_then(|()| std::fs::copy(exe, with_suffix(exe, ".old")).map(|_| ()))
        .and_then(|()| std::fs::rename(&fresh, exe));
    placed.map_err(|e| {
        let _ = std::fs::remove_file(&fresh);
        format!("Cannot place the new version: {e}")
    })
}

fn write_executable(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    std::fs::write(path, bytes)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))?;
    }
    Ok(())
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(suffix);
    path.with_file_name(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asset_for(bytes: &[u8]) -> Asset {
        Asset { url: "https://x.test/bin".into(), sha256: macmischer_release::sha256_hex(bytes) }
    }

    fn installed(dir: &Path) -> PathBuf {
        let exe = dir.join("macmischer-headless");
        std::fs::write(&exe, b"\x7fELFold").unwrap();
        exe
    }

    #[test]
    fn replaces_the_program_and_keeps_the_old_one() {
        let d = tempfile::tempdir().unwrap();
        let exe = installed(d.path());
        let new = b"\x7fELFnew".to_vec();
        install(&asset_for(&new), &exe, |_| Ok(new.clone())).unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), new);
        assert_eq!(std::fs::read(with_suffix(&exe, ".old")).unwrap(), b"\x7fELFold");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&exe).unwrap().permissions().mode() & 0o777, 0o755);
        }
    }

    #[test]
    fn corrupt_or_foreign_downloads_leave_the_program_alone() {
        let d = tempfile::tempdir().unwrap();
        let exe = installed(d.path());
        let good = b"\x7fELFnew".to_vec();
        let corrupt = install(&asset_for(&good), &exe, |_| Ok(b"\x7fELFnevv".to_vec()));
        assert!(corrupt.unwrap_err().contains("checksum"));
        let html = b"<html>".to_vec();
        assert!(install(&asset_for(&html), &exe, |_| Ok(html.clone())).is_err());
        assert!(install(&asset_for(&good), &exe, |_| Err("offline".into())).is_err());
        assert_eq!(std::fs::read(&exe).unwrap(), b"\x7fELFold");
        assert!(!with_suffix(&exe, ".new").exists());
    }
}
