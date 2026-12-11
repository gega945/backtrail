use std::ffi::OsString;
use std::io::Read;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Component, Path, PathBuf};

pub fn locations(roots: &[PathBuf], data_dir: &Path) -> Vec<(PathBuf, Option<PathBuf>)> {
    let uid = rustix::process::geteuid().as_raw();
    let mut locations = vec![(
        data_dir.parent().unwrap_or(data_dir).join("Trash/files"),
        None,
    )];
    let Some(mounts) = std::fs::read("/proc/self/mountinfo").ok() else {
        return locations;
    };
    for root in roots {
        let mount = mounts
            .split(|&b| b == b'\n')
            .filter_map(|line| {
                let field = line.split(|&b| b == b' ').nth(4)?;
                Some(PathBuf::from(OsString::from_vec(unescape_mount(field)?)))
            })
            .filter(|mount| root.starts_with(mount))
            .max_by_key(|mount| mount.components().count());
        if let Some(mount) = mount {
            for files in [
                mount.join(format!(".Trash-{uid}/files")),
                mount.join(format!(".Trash/{uid}/files")),
            ] {
                if !locations.iter().any(|(p, _)| p == &files) {
                    locations.push((files, Some(mount.clone())));
                }
            }
        }
    }
    locations
}

fn unescape_mount(mut bytes: &[u8]) -> Option<Vec<u8>> {
    let mut result = Vec::new();
    while let Some((&b, tail)) = bytes.split_first() {
        bytes = tail;
        if b == b'\\' {
            let digits = std::str::from_utf8(bytes.get(..3)?).ok()?;
            result.push(u8::from_str_radix(digits, 8).ok()?);
            bytes = &bytes[3..];
        } else {
            result.push(b);
        }
    }
    Some(result)
}

pub fn original(entry: &Path, mount: Option<&Path>) -> Option<PathBuf> {
    let mut name = entry.file_name()?.to_owned();
    name.push(".trashinfo");
    let info = entry.parent()?.parent()?.join("info");
    if !super::filter::valid_root(&info) {
        return None;
    }
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags((rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::NONBLOCK).bits() as i32)
        .open(info.join(name))
        .ok()?;
    let metadata = file.metadata().ok()?;
    if !metadata.is_file() || metadata.uid() != rustix::process::geteuid().as_raw() {
        return None;
    }
    let mut data = Vec::new();
    file.take(64 * 1024).read_to_end(&mut data).ok()?;
    parse(&data, mount)
}

fn parse(data: &[u8], mount: Option<&Path>) -> Option<PathBuf> {
    let mut lines = data
        .split(|&b| b == b'\n')
        .map(|line| line.strip_suffix(b"\r").unwrap_or(line));
    if lines.next()? != b"[Trash Info]" {
        return None;
    }
    let mut encoded = lines.find_map(|line| line.strip_prefix(b"Path="))?;
    let mut decoded = Vec::new();
    while let Some((&b, tail)) = encoded.split_first() {
        encoded = tail;
        if b == b'%' {
            let hex = std::str::from_utf8(encoded.get(..2)?).ok()?;
            decoded.push(u8::from_str_radix(hex, 16).ok()?);
            encoded = &encoded[2..];
        } else {
            decoded.push(b);
        }
    }
    let path = PathBuf::from(OsString::from_vec(decoded));
    if path.as_os_str().as_bytes().contains(&0)
        || path.as_os_str().is_empty()
        || path.components().any(|c| c == Component::ParentDir)
    {
        return None;
    }
    match mount {
        Some(mount) if !path.is_absolute() => Some(mount.join(path)),
        None if path.is_absolute() => Some(path),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_home_and_mount_paths_without_losing_bytes() {
        assert_eq!(
            parse(b"[Trash Info]\nPath=/docs/%ff%20a\n", None)
                .unwrap()
                .as_os_str()
                .as_bytes(),
            b"/docs/\xff a"
        );
        let mount = Some(Path::new("/media/disk"));
        assert_eq!(
            parse(b"[Trash Info]\r\nPath=docs/a\r\n", mount),
            Some(PathBuf::from("/media/disk/docs/a"))
        );
        assert_eq!(parse(b"[Trash Info]\nPath=%2e%2e/a\n", mount), None);
        assert_eq!(parse(b"[Trash Info]\nPath=/elsewhere/a\n", mount), None);
    }
}
