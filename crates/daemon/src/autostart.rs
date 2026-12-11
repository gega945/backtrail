use std::fs;
use std::io;
use std::path::Path;

use backtrail_core::consts::APP_NAME;

fn quote_exec(path: &Path) -> String {
    let s = path.to_string_lossy();
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' | '`' | '$' | '\\' => {
                out.push('\\');
                out.push(c);
            }
            '%' => out.push_str("%%"),
            _ => out.push(c),
        }
    }
    out.push('"');
    out
}

pub fn desktop_entry(exe: &Path) -> String {
    format!(
        "[Desktop Entry]\nType=Application\nName={APP_NAME} service\nComment=Personal activity journal (background service)\nExec={}\nTerminal=false\nX-GNOME-Autostart-enabled=true\n",
        quote_exec(exe)
    )
}

pub fn set_autostart(desktop_file: &Path, exe: &Path, enabled: bool) -> io::Result<()> {
    if enabled {
        if let Some(dir) = desktop_file.parent() {
            fs::create_dir_all(dir)?;
        }
        let wanted = desktop_entry(exe);
        if fs::read_to_string(desktop_file).is_ok_and(|cur| cur == wanted) {
            return Ok(());
        }
        fs::write(desktop_file, wanted)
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
        assert_eq!(quote_exec(Path::new("/a/b$c")), "\"/a/b\\$c\"");
        assert_eq!(quote_exec(Path::new("/a/100%")), "\"/a/100%%\"");
    }
}
