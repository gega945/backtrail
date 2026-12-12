use std::fs;
use std::io::{self, Write};
use std::path::Path;

use crate::consts::APP_NAME;

fn quote_exec(path: &Path) -> String {
    let s = path.to_string_lossy();
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' | '`' | '$' => {
                // The desktop-entry string parser runs before Exec parsing.
                out.push_str("\\\\");
                out.push(c);
            }
            '\\' => out.push_str("\\\\\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '%' => out.push_str("%%"),
            _ => out.push(c),
        }
    }
    out.push('"');
    out
}

pub fn desktop_entry(exe: &Path) -> String {
    let command = quote_exec(exe);
    // GLib checks the first token before expanding %% in executable paths.
    let prefix = if exe.to_string_lossy().contains('%') {
        "/usr/bin/env -- "
    } else {
        ""
    };
    format!(
        "[Desktop Entry]\nType=Application\nName={APP_NAME} service\nComment=Personal activity journal (background service)\nExec={prefix}{command}\nTerminal=false\nX-GNOME-Autostart-enabled=true\n",
    )
}

pub fn set_autostart(desktop_file: &Path, exe: &Path, enabled: bool) -> io::Result<()> {
    if enabled {
        let dir = desktop_file.parent().ok_or(io::ErrorKind::InvalidInput)?;
        fs::create_dir_all(dir)?;
        let wanted = desktop_entry(exe);
        if fs::read_to_string(desktop_file).is_ok_and(|cur| cur == wanted) {
            return Ok(());
        }
        let mut file = tempfile::NamedTempFile::new_in(dir)?;
        file.write_all(wanted.as_bytes())?;
        file.as_file().sync_all()?;
        file.persist(desktop_file).map_err(|error| error.error)?;
        Ok(())
    } else {
        match fs::remove_file(desktop_file) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enable_creates_and_disable_removes() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("autostart").join("x.desktop");
        let exe = Path::new("/opt/my apps/backtraild");
        set_autostart(&file, exe, true).unwrap();
        let text = fs::read_to_string(&file).unwrap();
        assert!(text.contains("Exec=\"/opt/my apps/backtraild\""));
        set_autostart(&file, exe, true).unwrap();
        set_autostart(&file, exe, false).unwrap();
        assert!(!file.exists());
        set_autostart(&file, exe, false).unwrap();
    }

    #[test]
    fn exec_quoting_escapes_specials() {
        assert_eq!(quote_exec(Path::new("/a/b$c")), r#""/a/b\\$c""#);
        assert_eq!(quote_exec(Path::new(r"/a/b\c")), r#""/a/b\\\\c""#);
        assert_eq!(quote_exec(Path::new("/a/b\nc")), r#""/a/b\nc""#);
        assert_eq!(quote_exec(Path::new("/a/100%")), "\"/a/100%%\"");
        assert!(desktop_entry(Path::new("/a/100%/backtraild"))
            .contains("Exec=/usr/bin/env -- \"/a/100%%/backtraild\"\n"));
    }
}
