use std::ffi::OsStr;
use std::path::{Component, Path, PathBuf};

use backtrail_core::config::{is_forbidden_watch_root, Config};
use globset::{Glob, GlobSet, GlobSetBuilder};

pub struct Filter {
    home: PathBuf,
    ignored: Vec<String>,
    overrides: Vec<PathBuf>,
    excluded: Vec<PathBuf>,
    temporary: GlobSet,
}

impl Filter {
    pub fn new(cfg: &Config, home: PathBuf, private: &[PathBuf]) -> Result<Self, globset::Error> {
        let mut globs = GlobSetBuilder::new();
        for mask in &cfg.watch.temp_masks {
            globs.add(Glob::new(mask)?);
        }
        Ok(Self {
            home,
            ignored: cfg.watch.ignored_dirs.clone(),
            overrides: cfg
                .watch
                .ignore_overrides
                .iter()
                .map(PathBuf::from)
                .collect(),
            excluded: cfg
                .exclusions
                .folders
                .iter()
                .chain(private)
                .cloned()
                .collect(),
            temporary: globs.build()?,
        })
    }

    pub fn excluded(&self, path: &Path) -> bool {
        is_forbidden_watch_root(path) || self.excluded.iter().any(|p| path.starts_with(p))
    }

    pub fn allowed(&self, path: &Path, is_dir: bool) -> bool {
        if self.excluded(path) {
            return false;
        }
        if !is_dir
            && path
                .file_name()
                .is_some_and(|name| self.temporary.is_match(name))
        {
            return false;
        }
        let dir = if is_dir {
            path
        } else {
            path.parent().unwrap_or(path)
        };
        !self.ignored.iter().any(|rule| {
            if rule.is_empty() {
                return false;
            }
            dir.ancestors().any(|ancestor| {
                let matched = if rule.contains('/') {
                    ancestor
                        .strip_prefix(&self.home)
                        .is_ok_and(|p| p == Path::new(rule))
                } else {
                    ancestor.file_name() == Some(OsStr::new(rule))
                };
                matched
                    && !self
                        .overrides
                        .iter()
                        .any(|p| p == ancestor || self.home.join(p) == ancestor)
            })
        })
    }
}

pub fn valid_root(path: &Path) -> bool {
    path.is_absolute()
        && !is_forbidden_watch_root(path)
        && !path.components().any(|c| c == Component::ParentDir)
        && path.ancestors().all(|p| match p.symlink_metadata() {
            Ok(m) => m.is_dir() && !m.file_type().is_symlink(),
            Err(e) => e.kind() == std::io::ErrorKind::NotFound,
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ignore_components_and_home_relative_paths() {
        let mut cfg = Config::default();
        cfg.watch.ignore_overrides.push("Docs/target".into());
        cfg.exclusions.folders.push("/sample/Docs/private".into());
        let f = Filter::new(&cfg, "/sample".into(), &[]).unwrap();
        for p in [
            "/sample/code/target",
            "/sample/.config/google-chrome",
            "/sample/Docs/private",
        ] {
            assert!(!f.allowed(Path::new(p), true));
        }
        for p in [
            "/sample/Docs/target",
            "/sample/work/.config/google-chrome",
            "/sample/targeted",
        ] {
            assert!(f.allowed(Path::new(p), true));
        }
        assert!(!f.allowed(Path::new("/sample/Docs/foo.tmp"), false));
    }
}
