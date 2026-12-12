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
        let mut excluded = Vec::new();
        for folder in cfg.exclusions.folders.iter().chain(private) {
            let path = if folder.is_absolute() {
                folder.clone()
            } else {
                home.join(folder)
            };
            let mut normalized = PathBuf::new();
            for part in path.components() {
                match part {
                    Component::ParentDir if normalized != Path::new("/") => {
                        normalized.pop();
                    }
                    Component::ParentDir | Component::CurDir => {}
                    part => normalized.push(part.as_os_str()),
                }
            }
            // Resolve an existing prefix even if the excluded directory will be created later.
            for ancestor in path.ancestors() {
                if let Ok(canonical) = ancestor.canonicalize() {
                    excluded.push(canonical.join(path.strip_prefix(ancestor).unwrap()));
                    break;
                }
            }
            if normalized != path {
                excluded.push(normalized);
            }
            excluded.push(path);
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
            excluded,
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

    #[test]
    fn excludes_home_relative_paths_and_symlink_targets() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path();
        let actual = home.join("actual");
        std::fs::create_dir(&actual).unwrap();
        std::os::unix::fs::symlink(&actual, home.join("alias")).unwrap();
        let mut cfg = Config::default();
        cfg.exclusions.folders.push("alias".into());
        cfg.exclusions.folders.push("not-created".into());
        cfg.exclusions.folders.push("alias/future".into());
        cfg.exclusions.folders.push("missing/../other".into());
        cfg.exclusions.folders.retain(|p| p != Path::new("alias"));
        let filter = Filter::new(&cfg, home.into(), &[]).unwrap();
        assert!(filter.excluded(&actual.join("future/private.txt")));
        assert!(!filter.excluded(&actual.join("public.txt")));
        assert!(filter.excluded(&home.join("other/private.txt")));
        assert!(filter.excluded(&home.join("not-created/private.txt")));
        assert!(!filter.excluded(&home.join("neighbor/private.txt")));
        cfg.exclusions.folders.push("alias".into());
        let filter = Filter::new(&cfg, home.into(), &[]).unwrap();
        assert!(filter.excluded(&actual.join("private.txt")));
    }
}
