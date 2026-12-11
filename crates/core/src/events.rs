use std::os::unix::ffi::OsStrExt;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileOp {
    Create,
    Modify,
    Move,
    MoveIn,
    MoveOut,
    Delete,
    Trash,
    Bulk,
    MovedFrom,
    MovedTo,
}

impl FileOp {
    pub fn as_str(self) -> &'static str {
        match self {
            FileOp::Create => "create",
            FileOp::Modify => "modify",
            FileOp::Move => "move",
            FileOp::MoveIn => "move_in",
            FileOp::MoveOut => "move_out",
            FileOp::Delete => "delete",
            FileOp::Trash => "trash",
            FileOp::Bulk => "bulk",
            FileOp::MovedFrom => "moved_from",
            FileOp::MovedTo => "moved_to",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SystemKind {
    Login,
    Logout,
    Suspend,
    Resume,
    Boot,
    Shutdown,
    Lock,
    Unlock,
    Gap,
}

impl SystemKind {
    pub fn as_str(self) -> &'static str {
        match self {
            SystemKind::Login => "login",
            SystemKind::Logout => "logout",
            SystemKind::Suspend => "suspend",
            SystemKind::Resume => "resume",
            SystemKind::Boot => "boot",
            SystemKind::Shutdown => "shutdown",
            SystemKind::Lock => "lock",
            SystemKind::Unlock => "unlock",
            SystemKind::Gap => "gap",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileEvent {
    pub ts: i64,
    pub op: FileOp,
    pub path: std::path::PathBuf,
    pub old_path: Option<std::path::PathBuf>,
    pub is_dir: bool,
    pub count: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemEvent {
    pub ts: i64,
    pub kind: SystemKind,
    pub detail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct AppIdentity {
    pub name: String,
    pub class: String,
    pub exe: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    File(FileEvent),
    System(SystemEvent),
    Window {
        start: i64,
        end: Option<i64>,
        app: AppIdentity,
        title: Option<String>,
        pid: Option<u32>,
    },
    Idle {
        start: i64,
        minimum_window_ms: i64,
    },
    CloseWindow {
        start: i64,
        end: i64,
        keep: bool,
    },
    CloseIdle {
        start: i64,
        end: i64,
    },
    App {
        ts: i64,
        app: AppIdentity,
        started: bool,
    },
    Trashed(FileEvent),
    TrashRestored(FileEvent),
    TrashPurged {
        entry: std::path::PathBuf,
        ts: i64,
        is_dir: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EncodedPath {
    pub text: String,
    pub name: String,
    pub raw: Vec<u8>,
}

pub fn encode_path(path: &Path) -> EncodedPath {
    let text = path.to_string_lossy().into_owned();
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| text.clone());
    let raw = if path.to_str().is_some() {
        Vec::new()
    } else {
        path.as_os_str().as_bytes().to_vec()
    };
    EncodedPath { text, name, raw }
}

/// Apply directory renames in journal order, matching whole path components.
pub fn follow_directory_moves<'a>(
    path: &Path,
    moves: impl IntoIterator<Item = (&'a Path, &'a Path)>,
) -> std::path::PathBuf {
    let mut current = path.to_owned();
    for (source, target) in moves {
        if let Ok(suffix) = current.strip_prefix(source) {
            current = if suffix.as_os_str().is_empty() {
                target.to_owned()
            } else {
                target.join(suffix)
            };
        }
    }
    current
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;

    #[test]
    fn directory_moves_follow_components_in_order() {
        let moves = [
            (Path::new("/a"), Path::new("/b")),
            (Path::new("/b/sub"), Path::new("/c")),
        ];
        assert_eq!(
            follow_directory_moves(Path::new("/a/sub/file"), moves),
            Path::new("/c/file")
        );
        assert_eq!(
            follow_directory_moves(Path::new("/abc/file"), moves),
            Path::new("/abc/file")
        );
    }

    #[test]
    fn utf8_path_has_no_raw_bytes() {
        let e = encode_path(Path::new("/home/x/Документы/отчёт.pdf"));
        assert_eq!(e.name, "отчёт.pdf");
        assert!(e.raw.is_empty());
    }

    #[test]
    fn non_utf8_path_keeps_raw_bytes_and_lossy_text() {
        let bytes = b"/data/bad\xff\xfename.txt";
        let p = Path::new(OsStr::from_bytes(bytes));
        let e = encode_path(p);
        assert_eq!(e.raw, bytes);
        assert!(e.text.contains('\u{FFFD}'));
        assert!(e.name.starts_with("bad"));
    }

    #[test]
    fn two_different_invalid_names_do_not_collide() {
        let a = encode_path(Path::new(OsStr::from_bytes(b"/d/\xff")));
        let b = encode_path(Path::new(OsStr::from_bytes(b"/d/\xfe")));
        assert_eq!(a.text, b.text);
        assert_ne!(a.raw, b.raw);
    }

    #[test]
    fn op_and_kind_strings_match_schema() {
        assert_eq!(FileOp::MoveOut.as_str(), "move_out");
        assert_eq!(FileOp::MovedFrom.as_str(), "moved_from");
        assert_eq!(SystemKind::Gap.as_str(), "gap");
    }
}
