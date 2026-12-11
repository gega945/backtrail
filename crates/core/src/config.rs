use std::fs;
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::features::FeatureSet;

pub const DEFAULT_IGNORED_DIRS: &[&str] = &[
    ".git",
    ".hg",
    ".svn",
    "node_modules",
    "target",
    "__pycache__",
    ".venv",
    "venv",
    ".cache",
    ".npm",
    ".cargo",
    ".rustup",
    ".gradle",
    ".m2",
    ".mozilla",
    ".config/google-chrome",
    ".config/chromium",
    ".config/BraveSoftware",
    ".thumbnails",
    ".var",
    "snap",
    ".steam",
    ".local/share/Steam",
    ".wine",
];

pub const DEFAULT_TEMP_MASKS: &[&str] = &[
    "*.swp",
    "*.swx",
    "*~",
    "*.tmp",
    "*.part",
    "*.crdownload",
    ".~lock.*#",
    ".goutputstream-*",
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Config {
    pub features: FeatureSet,
    pub ui: UiConfig,
    pub watch: WatchConfig,
    pub exclusions: Exclusions,
    pub tuning: Tuning,
    pub db: DbConfig,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct UiConfig {
    pub language: Option<String>,
    pub wizard_done: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WatchConfig {
    pub folders: Vec<PathBuf>,
    pub ignored_dirs: Vec<String>,
    pub ignore_overrides: Vec<String>,
    pub temp_masks: Vec<String>,
}

impl Default for WatchConfig {
    fn default() -> Self {
        Self {
            folders: Vec::new(),
            ignored_dirs: DEFAULT_IGNORED_DIRS.iter().map(|s| s.to_string()).collect(),
            ignore_overrides: Vec::new(),
            temp_masks: DEFAULT_TEMP_MASKS.iter().map(|s| s.to_string()).collect(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Exclusions {
    pub folders: Vec<PathBuf>,
    pub apps: Vec<String>,
    pub title_regex: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Tuning {
    pub modify_coalesce_secs: u64,
    pub storm_threshold: u32,
    pub storm_window_secs: u64,
    pub idle_threshold_secs: u64,
    pub title_coalesce_secs: u64,
    pub min_span_secs: u64,
    pub batch_secs: u64,
    pub batch_max_events: usize,
}

impl Default for Tuning {
    fn default() -> Self {
        Self {
            modify_coalesce_secs: 5,
            storm_threshold: 500,
            storm_window_secs: 5,
            idle_threshold_secs: 300,
            title_coalesce_secs: 5,
            min_span_secs: 2,
            batch_secs: 3,
            batch_max_events: 5000,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DbConfig {
    pub size_warn_mb: u64,
}

impl Default for DbConfig {
    fn default() -> Self {
        Self { size_warn_mb: 1024 }
    }
}

#[derive(Debug)]
pub enum ConfigError {
    Io(std::io::Error),
    Parse(String),
    Serialize(String),
}

impl std::fmt::Display for ConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ConfigError::Io(e) => write!(f, "config io error: {e}"),
            ConfigError::Parse(e) => write!(f, "config parse error: {e}"),
            ConfigError::Serialize(e) => write!(f, "config serialize error: {e}"),
        }
    }
}

impl std::error::Error for ConfigError {}

impl From<std::io::Error> for ConfigError {
    fn from(e: std::io::Error) -> Self {
        ConfigError::Io(e)
    }
}

impl Config {
    pub fn load(path: &Path) -> Result<Config, ConfigError> {
        match fs::read_to_string(path) {
            Ok(text) => toml::from_str(&text).map_err(|e| ConfigError::Parse(e.to_string())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
            Err(e) => Err(e.into()),
        }
    }

    pub fn save(&self, path: &Path) -> Result<(), ConfigError> {
        let text =
            toml::to_string_pretty(self).map_err(|e| ConfigError::Serialize(e.to_string()))?;
        let dir = path.parent().ok_or_else(|| {
            ConfigError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "no parent dir",
            ))
        })?;
        crate::fsutil::create_private_dir(dir)?;
        let tmp = dir.join(format!(".config.toml.{}.tmp", std::process::id()));
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp)?;
        let result = file
            .write_all(text.as_bytes())
            .and_then(|_| file.sync_all())
            .and_then(|_| fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600)))
            .and_then(|_| fs::rename(&tmp, path));
        if result.is_err() {
            let _ = fs::remove_file(&tmp);
        }
        result.map_err(Into::into)
    }
}

pub const FORBIDDEN_WATCH_ROOTS: &[&str] = &["/", "/proc", "/sys", "/dev", "/run"];

pub fn is_forbidden_watch_root(path: &Path) -> bool {
    FORBIDDEN_WATCH_ROOTS.iter().any(|root| {
        let root = Path::new(root);
        if root == Path::new("/") {
            path == root
        } else {
            path.starts_with(root)
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::features::Feature;

    #[test]
    fn missing_file_gives_defaults_with_everything_off() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = Config::load(&dir.path().join("nope.toml")).unwrap();
        assert!(cfg.features.is_empty());
        assert!(cfg.watch.folders.is_empty());
        assert!(cfg.watch.ignored_dirs.contains(&".git".to_string()));
    }

    #[test]
    fn save_and_load_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub").join("config.toml");
        let mut cfg = Config::default();
        cfg.features.set(Feature::Files, true);
        cfg.watch.folders.push(PathBuf::from("/data/docs"));
        cfg.ui.language = Some("ru".into());
        cfg.save(&path).unwrap();
        assert_eq!(Config::load(&path).unwrap(), cfg);
    }

    #[test]
    fn saved_file_is_private_and_no_temp_left() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cfg").join("config.toml");
        Config::default().save(&path).unwrap();
        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let dir_mode = fs::metadata(path.parent().unwrap())
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(dir_mode, 0o700);
        let leftovers = fs::read_dir(path.parent().unwrap()).unwrap().count();
        assert_eq!(leftovers, 1);
    }

    #[test]
    fn unknown_keys_and_missing_sections_are_tolerated() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        fs::write(
            &path,
            "[features]\nfiles = true\nfuture_thing = true\n\n[something_new]\nx = 1\n",
        )
        .unwrap();
        let cfg = Config::load(&path).unwrap();
        assert!(cfg.features.contains(Feature::Files));
        assert_eq!(cfg.tuning.storm_threshold, 500);
    }

    #[test]
    fn broken_file_is_an_error_not_silent_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        fs::write(&path, "[features\nfiles = ").unwrap();
        assert!(matches!(Config::load(&path), Err(ConfigError::Parse(_))));
    }

    #[test]
    fn forbidden_roots() {
        assert!(is_forbidden_watch_root(Path::new("/")));
        assert!(is_forbidden_watch_root(Path::new("/proc")));
        assert!(is_forbidden_watch_root(Path::new("/proc/1")));
        assert!(is_forbidden_watch_root(Path::new("/sys/kernel")));
        assert!(is_forbidden_watch_root(Path::new("/run/user/1000")));
        assert!(!is_forbidden_watch_root(Path::new("/home/x/Docs")));
        assert!(!is_forbidden_watch_root(Path::new("/mnt/HDD")));
    }
}
