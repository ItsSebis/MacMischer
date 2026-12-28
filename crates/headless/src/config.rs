//! The host's settings (`config.toml` in the state folder) and the admin password (`password`,
//! a separate file so the running service never overwrites a password set from the command line).

use serde::{Deserialize, Serialize};
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use xair_remote::RemoteConfig;

pub const DEFAULT_ADMIN_PORT: u16 = 8080;
pub const MIN_PASSWORD_LEN: usize = 8;

/// What the admin page edits, plus the server's stable ID.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Shown in the iOS app's server list; empty = the host name.
    pub name: String,
    /// Mixer address ("10.0.0.5" or "10.0.0.5:10024"); empty = find one on the network.
    pub mixer: String,
    /// Install new Releases without asking (only while no remote client is connected).
    pub auto_update: bool,
    /// Port of the admin page.
    pub admin_port: u16,
    /// Stable ID announced to the iOS app (created on first start).
    pub server_id: String,
    pub remote: RemoteConfig,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            name: String::new(),
            mixer: String::new(),
            auto_update: true,
            admin_port: DEFAULT_ADMIN_PORT,
            server_id: String::new(),
            // A host exists to serve the remote: on unless switched off.
            remote: RemoteConfig { enabled: true, ..Default::default() },
        }
    }
}

impl Settings {
    /// The configured mixer address, if any. Err when it is set but not an address.
    pub fn mixer_addr(&self) -> Result<Option<SocketAddr>, String> {
        let s = self.mixer.trim();
        if s.is_empty() {
            return Ok(None);
        }
        s.parse::<SocketAddr>()
            .or_else(|_| s.parse::<IpAddr>().map(|ip| SocketAddr::new(ip, xair_proto::MIXER_PORT)))
            .map(Some)
            .map_err(|_| format!("\"{s}\" is not an IP address"))
    }

    /// Checks what the admin page sent before it is applied.
    pub fn validate(&self) -> Result<(), String> {
        self.mixer_addr()?;
        if self.remote.port == self.admin_port {
            return Err(format!("The remote cannot use port {}: the admin page is there", self.admin_port));
        }
        if self.remote.port < 1024 {
            return Err("Use a remote port of 1024 or above".into());
        }
        if !self.remote.pin.chars().all(|c| c.is_ascii_digit()) {
            return Err("The PIN can only have digits".into());
        }
        Ok(())
    }

    pub fn load(path: &Path) -> Settings {
        match std::fs::read_to_string(path) {
            Ok(text) => toml::from_str(&text).unwrap_or_else(|e| {
                tracing::warn!("invalid settings {}: {e}; using defaults", path.display());
                Settings::default()
            }),
            Err(_) => Settings::default(),
        }
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        write_atomic(path, &toml::to_string_pretty(self).map_err(std::io::Error::other)?)
    }
}

/// The files of one host, all in its state folder.
#[derive(Debug, Clone)]
pub struct Paths {
    pub dir: PathBuf,
}

impl Paths {
    pub fn settings(&self) -> PathBuf {
        self.dir.join("config.toml")
    }
    fn password(&self) -> PathBuf {
        self.dir.join("password")
    }

    pub fn has_password(&self) -> bool {
        self.password().exists()
    }

    /// Store a new admin password (as an Argon2 hash, readable only by its owner).
    pub fn set_password(&self, password: &str) -> Result<(), String> {
        use argon2::password_hash::PasswordHasher;
        if password.chars().count() < MIN_PASSWORD_LEN {
            return Err(format!("The password needs at least {MIN_PASSWORD_LEN} characters"));
        }
        let hash = argon2::Argon2::default().hash_password(password.as_bytes()).map_err(|e| e.to_string())?;
        let path = self.password();
        write_atomic(&path, &hash.to_string()).map_err(|e| format!("Cannot save the password: {e}"))?;
        restrict_to_owner_of_dir(&path, &self.dir);
        Ok(())
    }

    /// Whether `password` is the admin password. False when none is set.
    pub fn check_password(&self, password: &str) -> bool {
        use argon2::password_hash::PasswordVerifier;
        let Ok(hash) = std::fs::read_to_string(self.password()) else { return false };
        argon2::Argon2::default().verify_password(password.as_bytes(), hash.trim()).is_ok()
    }
}

fn write_atomic(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

/// Mode 0600, and owned by the state folder's owner: `sudo macmischer-headless set-password`
/// runs as root, but the service user must read the file.
fn restrict_to_owner_of_dir(path: &Path, dir: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
        if let Ok(meta) = std::fs::metadata(dir) {
            let _ = std::os::unix::fs::chown(path, Some(meta.uid()), Some(meta.gid()));
        }
    }
    #[cfg(not(unix))]
    let _ = (path, dir);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn password_round_trip() {
        let d = tempfile::tempdir().unwrap();
        let p = Paths { dir: d.path().to_path_buf() };
        assert!(!p.has_password());
        assert!(!p.check_password("anything at all"));
        assert!(p.set_password("short").is_err());
        p.set_password("correct horse").unwrap();
        assert!(p.check_password("correct horse"));
        assert!(!p.check_password("wrong horse!"));
    }

    #[test]
    fn settings_round_trip_and_defaults() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("config.toml");
        let fresh = Settings::load(&path);
        assert!(fresh.remote.enabled && fresh.auto_update);
        let s = Settings { name: "Stage Pi".into(), mixer: "10.0.0.5".into(), ..fresh };
        s.save(&path).unwrap();
        assert_eq!(Settings::load(&path), s);
    }

    #[test]
    fn mixer_address_accepts_ip_with_or_without_port() {
        let s = |m: &str| Settings { mixer: m.into(), ..Default::default() };
        assert_eq!(s("").mixer_addr(), Ok(None));
        assert_eq!(s("10.0.0.5").mixer_addr().unwrap().unwrap().port(), xair_proto::MIXER_PORT);
        assert_eq!(s("10.0.0.5:9000").mixer_addr().unwrap().unwrap().port(), 9000);
        assert!(s("mixer.local").mixer_addr().is_err());
    }

    #[test]
    fn validation_refuses_clashing_ports_and_bad_pins() {
        let mut s = Settings::default();
        assert!(s.validate().is_ok());
        s.remote.port = s.admin_port;
        assert!(s.validate().is_err());
        s.remote.port = 8018;
        s.remote.pin = "12a4".into();
        assert!(s.validate().is_err());
    }
}
