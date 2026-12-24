//! Show files: named sets of fader banks persisted as human-editable TOML.

use std::fmt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::banks::{self, Bank};

#[derive(Debug)]
pub enum ShowError {
    Io(std::io::Error),
    Parse(toml::de::Error),
    Serialize(toml::ser::Error),
}

impl fmt::Display for ShowError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ShowError::Io(e) => write!(f, "I/O error: {e}"),
            ShowError::Parse(e) => write!(f, "invalid show file: {e}"),
            ShowError::Serialize(e) => write!(f, "cannot serialize show: {e}"),
        }
    }
}

impl std::error::Error for ShowError {}

impl From<std::io::Error> for ShowError {
    fn from(e: std::io::Error) -> Self {
        ShowError::Io(e)
    }
}

fn default_version() -> u32 {
    1
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Show {
    pub name: String,
    #[serde(default)]
    pub current_bank: usize,
    #[serde(default)]
    pub banks: Vec<Bank>,
    /// Web remote settings and pages.
    #[serde(default)]
    pub remote: xair_remote::RemoteConfig,
}

/// On-disk representation (adds `format_version`, keeps it first in the file).
#[derive(Serialize, Deserialize)]
struct ShowFile {
    #[serde(default = "default_version")]
    format_version: u32,
    #[serde(flatten)]
    show: Show,
}

impl Show {
    pub fn default_show() -> Show {
        Show { name: "Default".into(), banks: banks::defaults(), current_bank: 0, remote: Default::default() }
    }

    pub fn from_template(name: &str, template: &Show) -> Show {
        Show { name: name.into(), banks: template.banks.clone(), current_bank: 0, remote: template.remote.clone() }
    }

    pub fn load(path: &Path) -> Result<Show, ShowError> {
        let text = std::fs::read_to_string(path)?;
        let mut show = toml::from_str::<ShowFile>(&text).map_err(ShowError::Parse)?.show;
        if show.banks.is_empty() {
            show.banks = banks::defaults();
        }
        show.current_bank = show.current_bank.min(show.banks.len() - 1);
        Ok(show)
    }

    pub fn save(&self, path: &Path) -> Result<(), ShowError> {
        let file = ShowFile { format_version: 1, show: self.clone() };
        let text = toml::to_string_pretty(&file).map_err(ShowError::Serialize)?;
        let dir = path.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
        std::fs::create_dir_all(dir)?;
        let mut tmp_name = path.file_name().unwrap_or_default().to_os_string();
        tmp_name.push(".tmp");
        let tmp = dir.join(tmp_name);
        std::fs::write(&tmp, text)?;
        if let Err(e) = std::fs::rename(&tmp, path) {
            let _ = std::fs::remove_file(&tmp);
            return Err(e.into());
        }
        Ok(())
    }

    /// Append `other`'s banks and remote pages; a name already taken gets " (2)", " (3)", ….
    /// Remote settings (port, PIN, on/off) stay as they are.
    pub fn import_from(&mut self, other: &Show) {
        for b in &other.banks {
            let name = free_name(&b.name, |n| self.banks.iter().any(|x| x.name == n));
            self.banks.push(Bank { name, ..b.clone() });
        }
        for p in &other.remote.pages {
            let name = free_name(&p.name, |n| self.remote.pages.iter().any(|x| x.name == n));
            self.remote.pages.push(xair_remote::PageConfig { name, ..p.clone() });
        }
    }
}

/// `base`, or `base (2)`, `base (3)`, … — the first one `taken` refuses.
fn free_name(base: &str, taken: impl Fn(&str) -> bool) -> String {
    if !taken(base) {
        return base.to_string();
    }
    (2..).map(|n| format!("{base} ({n})")).find(|n| !taken(n)).expect("unbounded")
}

/// Write `show` to a file meant for another computer: banks and remote pages, but not this
/// computer's remote settings (on/off, port, PIN), so the PIN does not travel in plain text.
pub fn export_file(show: &Show, to: &Path) -> Result<(), ShowError> {
    let remote = xair_remote::RemoteConfig { pages: show.remote.pages.clone(), ..Default::default() };
    Show { remote, ..show.clone() }.save(to)
}

/// Copy a show file from elsewhere (another computer) into `dir`. An existing show is never
/// overwritten: a name already in use gets " (2)", " (3)", …. The remote settings (on/off, port,
/// PIN) are `local`'s, not the file's, so opening it does not change how the web remote runs here.
/// Returns the show and its new path.
pub fn import_file(dir: &Path, from: &Path, local: &xair_remote::RemoteConfig) -> Result<(Show, PathBuf), ShowError> {
    let mut show = Show::load(from)?;
    show.remote = xair_remote::RemoteConfig { pages: show.remote.pages, ..local.clone() };
    let names: Vec<String> = list_shows(dir).into_iter().map(|(n, _)| n).collect();
    show.name = free_name(&show.name, |n| names.iter().any(|x| x == n));
    let path = unique_path(dir, &show.name);
    show.save(&path)?;
    Ok((show, path))
}

pub fn shows_dir() -> PathBuf {
    directories::ProjectDirs::from("", "", "MacMischer")
        .map(|d| d.data_dir().join("shows"))
        .unwrap_or_else(|| PathBuf::from("./shows"))
}

pub fn list_shows(dir: &Path) -> Vec<(String, PathBuf)> {
    let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut out: Vec<(String, PathBuf)> = rd
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "toml"))
        .filter_map(|p| Show::load(&p).ok().map(|s| (s.name, p)))
        .collect();
    out.sort_by(|a, b| a.0.to_lowercase().cmp(&b.0.to_lowercase()).then_with(|| a.1.cmp(&b.1)));
    out
}

pub fn path_for(dir: &Path, name: &str) -> PathBuf {
    let clean: String = name
        .trim()
        .chars()
        .map(|c| if c.is_alphanumeric() || matches!(c, ' ' | '-' | '_') { c } else { '_' })
        .collect();
    let clean = if clean.is_empty() { "show".to_string() } else { clean };
    dir.join(format!("{clean}.toml"))
}

/// `path_for(dir, name)`, adding " 2", " 3", … if that file already exists.
pub fn unique_path(dir: &Path, name: &str) -> PathBuf {
    let mut p = path_for(dir, name);
    let mut i = 2;
    while p.exists() {
        p = path_for(dir, &format!("{name} {i}"));
        i += 1;
    }
    p
}

/// The first candidate that exists and parses; unreadable ones are logged and skipped.
pub fn load_first(candidates: impl IntoIterator<Item = PathBuf>) -> Option<(Show, PathBuf)> {
    for p in candidates {
        if p.exists() {
            match Show::load(&p) {
                Ok(s) => return Some((s, p)),
                Err(e) => tracing::warn!("could not load show {}: {e}", p.display()),
            }
        }
    }
    None
}

/// Rename a show file; a file that was never written yet is not an error.
pub fn move_file(from: &Path, to: &Path) -> std::io::Result<()> {
    if from.exists() { std::fs::rename(from, to) } else { Ok(()) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use xair_proto::{SendTo, StripId};

    #[test]
    fn round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let mut show = Show::default_show();
        show.name = "Sunday".into();
        let mut b = Bank::new("Band", [StripId::Ch(1), StripId::AuxIn, StripId::FxRtn(1), StripId::Bus(3), StripId::Dca(2), StripId::Main]);
        b.bus = Some(SendTo::Fx(2));
        b.positional = true;
        show.banks.push(b);
        show.current_bank = 5;
        let p = dir.path().join("sub/x.toml");
        show.save(&p).unwrap();
        let text = std::fs::read_to_string(&p).unwrap();
        assert!(text.starts_with("format_version = 1"), "{text}");
        assert_eq!(Show::load(&p).unwrap(), show);
        assert_eq!(list_shows(&dir.path().join("sub")), vec![("Sunday".to_string(), p)]);
    }

    #[test]
    fn unknown_strip_skipped_and_clamp() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.toml");
        std::fs::write(&p, "name='A'\ncurrent_bank=9\nfuture='x'\n[[banks]]\nname='B'\nstrips=['1','ZZ','99','B2']\nbus='Q9'\n").unwrap();
        let s = Show::load(&p).unwrap();
        assert_eq!(s.banks[0].strips, vec![StripId::Ch(1), StripId::Bus(2)]);
        assert_eq!(s.banks[0].bus, None);
        assert!(s.banks[0].positional, "bank position numbering is the default");
        assert_eq!(s.current_bank, 0);
    }

    #[test]
    fn empty_banks_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.toml");
        std::fs::write(&p, "name='A'\nbanks=[]\n").unwrap();
        assert_eq!(Show::load(&p).unwrap().banks, banks::defaults());
        std::fs::write(&p, "not toml [").unwrap();
        assert!(Show::load(&p).is_err());
    }

    #[test]
    fn import_renames() {
        let mut a = Show::default_show();
        let b = Show::default_show();
        let n = a.banks.len();
        a.import_from(&b);
        a.import_from(&b);
        assert_eq!(a.banks.len(), n * 3);
        assert_eq!(a.banks[n].name, format!("{} (2)", a.banks[0].name));
        assert_eq!(a.banks[2 * n].name, format!("{} (3)", a.banks[0].name));
    }

    #[test]
    fn import_brings_remote_pages_but_not_remote_settings() {
        use xair_remote::PageConfig;
        let mut a = Show::default_show();
        a.remote.pin = "1111".into();
        a.remote.pages.push(PageConfig::new("Band", vec![StripId::Ch(1)], None));
        let mut b = Show::default_show();
        b.remote.pin = "2222".into();
        b.remote.enabled = true;
        b.remote.pages.push(PageConfig::new("Band", vec![StripId::Ch(2)], Some(SendTo::Bus(1))));
        b.remote.pages.push(PageConfig::new("Drums", vec![StripId::Ch(3)], None));
        a.import_from(&b);
        let names: Vec<_> = a.remote.pages.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["Band", "Band (2)", "Drums"]);
        assert_eq!(a.remote.pages[1].bus, Some(SendTo::Bus(1)));
        assert_eq!((a.remote.pin.as_str(), a.remote.enabled), ("1111", false));
    }

    #[test]
    fn import_file_copies_into_the_shows_folder_without_overwriting() {
        let elsewhere = tempfile::tempdir().unwrap();
        let shows = tempfile::tempdir().unwrap();
        let mut gig = Show::default_show();
        gig.name = "Gig".into();
        gig.remote.pages.push(xair_remote::PageConfig::new("Mon", vec![StripId::Ch(4)], Some(SendTo::Bus(2))));
        let exported = elsewhere.path().join("whatever.toml");
        gig.save(&exported).unwrap();
        let local = xair_remote::RemoteConfig::default();
        let (show, path) = import_file(shows.path(), &exported, &local).unwrap();
        assert_eq!((show.clone(), path.clone()), (gig.clone(), path_for(shows.path(), "Gig")));
        assert_eq!(Show::load(&path).unwrap(), gig);

        let (again, path2) = import_file(shows.path(), &exported, &local).unwrap();
        assert_eq!(again.name, "Gig (2)");
        assert_ne!(path2, path);
        assert_eq!(again.remote.pages, gig.remote.pages);
        assert_eq!(Show::load(&path).unwrap().name, "Gig", "existing show untouched");

        std::fs::write(elsewhere.path().join("bad.toml"), "nope [").unwrap();
        assert!(import_file(shows.path(), &elsewhere.path().join("bad.toml"), &local).is_err());
    }

    #[test]
    fn remote_settings_stay_on_their_computer() {
        let dir = tempfile::tempdir().unwrap();
        let mut a = Show::default_show();
        a.remote.enabled = true;
        a.remote.port = 9000;
        a.remote.pin = "0000".into();
        a.remote.pages.push(xair_remote::PageConfig::new("Mon", vec![StripId::Ch(1)], None));
        let file = dir.path().join("out/a.toml");
        export_file(&a, &file).unwrap();
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(!text.contains("0000") && !text.contains("9000"), "{text}");

        let here = xair_remote::RemoteConfig { enabled: false, port: 8100, pin: "1234".into(), pages: vec![] };
        let (b, _) = import_file(&dir.path().join("shows"), &file, &here).unwrap();
        assert_eq!((b.remote.enabled, b.remote.port, b.remote.pin.as_str()), (false, 8100, "1234"));
        assert_eq!(b.remote.pages, a.remote.pages);
        assert_eq!(b.banks, a.banks);
    }

    #[test]
    fn path_sanitizing() {
        let d = Path::new("/x");
        assert_eq!(path_for(d, "Sun/day: 1-a_b"), d.join("Sun_day_ 1-a_b.toml"));
        assert_eq!(path_for(d, ""), d.join("show.toml"));
    }

    #[test]
    fn unique_path_counts_up() {
        let dir = tempfile::tempdir().unwrap();
        let a = unique_path(dir.path(), "Gig");
        assert_eq!(a, path_for(dir.path(), "Gig"));
        std::fs::write(&a, "").unwrap();
        let b = unique_path(dir.path(), "Gig");
        assert_eq!(b, path_for(dir.path(), "Gig 2"));
        std::fs::write(&b, "").unwrap();
        assert_eq!(unique_path(dir.path(), "Gig"), path_for(dir.path(), "Gig 3"));
    }

    #[test]
    fn load_first_skips_missing_and_corrupt_files() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("missing.toml");
        let corrupt = dir.path().join("corrupt.toml");
        std::fs::write(&corrupt, "this is [not toml").unwrap();
        let good = dir.path().join("good.toml");
        Show::default_show().save(&good).unwrap();
        let (show, path) = load_first([missing.clone(), corrupt.clone(), good.clone()]).unwrap();
        assert_eq!(path, good);
        assert_eq!(show.name, "Default");
        assert!(load_first([missing, corrupt]).is_none());
    }

    #[test]
    fn move_file_renames_and_tolerates_a_missing_source() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (dir.path().join("a.toml"), dir.path().join("b.toml"));
        move_file(&a, &b).unwrap(); // nothing written yet: fine
        std::fs::write(&a, "x").unwrap();
        move_file(&a, &b).unwrap();
        assert!(!a.exists() && b.exists());
    }
}
