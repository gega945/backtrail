use std::path::{Path, PathBuf};

use crate::consts::*;

#[derive(Debug, Clone)]
pub struct Paths {
    pub config_dir: PathBuf,
    pub data_dir: PathBuf,
    pub state_dir: PathBuf,
    pub runtime_dir: PathBuf,
    pub autostart_dir: PathBuf,
}

impl Paths {
    pub fn from_env() -> Option<Self> {
        let home = std::env::var_os("HOME").map(PathBuf::from)?;
        let xdg = |var: &str, fallback: &str| -> PathBuf {
            match std::env::var_os(var) {
                Some(v) if Path::new(&v).is_absolute() => PathBuf::from(v),
                _ => home.join(fallback),
            }
        };
        let config_home = xdg("XDG_CONFIG_HOME", ".config");
        let data_home = xdg("XDG_DATA_HOME", ".local/share");
        let state_home = xdg("XDG_STATE_HOME", ".local/state");
        let state_dir = state_home.join(APP_NAME);
        let runtime_dir = match std::env::var_os("XDG_RUNTIME_DIR") {
            Some(v) if Path::new(&v).is_absolute() => PathBuf::from(v),
            _ => state_dir.clone(),
        };
        Some(Self {
            config_dir: config_home.join(APP_NAME),
            data_dir: data_home.join(APP_NAME),
            state_dir,
            runtime_dir,
            autostart_dir: config_home.join("autostart"),
        })
    }

    pub fn under_root(root: &Path) -> Self {
        Self {
            config_dir: root.join("config").join(APP_NAME),
            data_dir: root.join("data").join(APP_NAME),
            state_dir: root.join("state").join(APP_NAME),
            runtime_dir: root.join("run"),
            autostart_dir: root.join("config").join("autostart"),
        }
    }

    pub fn config_file(&self) -> PathBuf {
        self.config_dir.join(CONFIG_FILE_NAME)
    }

    pub fn db_file(&self) -> PathBuf {
        self.data_dir.join(DB_FILE_NAME)
    }

    pub fn log_file(&self) -> PathBuf {
        self.state_dir.join(LOG_FILE_NAME)
    }

    pub fn socket_file(&self) -> PathBuf {
        self.runtime_dir.join(SOCKET_FILE_NAME)
    }

    pub fn lock_file(&self) -> PathBuf {
        self.runtime_dir.join(LOCK_FILE_NAME)
    }

    pub fn autostart_file(&self) -> PathBuf {
        self.autostart_dir.join(AUTOSTART_FILE_NAME)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn under_root_keeps_everything_inside_root() {
        let root = Path::new("/tmp/x");
        let p = Paths::under_root(root);
        for f in [
            p.config_file(),
            p.db_file(),
            p.log_file(),
            p.socket_file(),
            p.lock_file(),
            p.autostart_file(),
        ] {
            assert!(f.starts_with(root), "{f:?}");
        }
    }
}
