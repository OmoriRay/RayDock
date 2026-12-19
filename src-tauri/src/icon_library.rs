use crate::config::Result;
use serde::Serialize;
use std::{
    fs, io,
    os::windows::fs::MetadataExt,
    path::{Component, Path, PathBuf},
};
use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;

#[derive(Serialize)]
pub struct LibraryIcon {
    name: String,
    path: String,
}

pub fn mime(path: &Path) -> Option<&'static str> {
    match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "png" => Some("image/png"),
        "ico" => Some("image/x-icon"),
        "svg" => Some("image/svg+xml"),
        "webp" => Some("image/webp"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        _ => None,
    }
}

pub fn detect_mime(bytes: &[u8], fallback: &'static str) -> &'static str {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        "image/png"
    } else if bytes.starts_with(b"\xFF\xD8\xFF") {
        "image/jpeg"
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        "image/webp"
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        "image/gif"
    } else if bytes.starts_with(&[0, 0, 1, 0]) || bytes.starts_with(&[0, 0, 2, 0]) {
        "image/x-icon"
    } else if bytes.starts_with(b"BM") {
        "image/bmp"
    } else {
        fallback
    }
}

fn excluded(name: &str) -> bool {
    name.starts_with('.') || name.eq_ignore_ascii_case("node_modules")
}

pub fn scan(root: &Path) -> Result<Vec<LibraryIcon>> {
    scan_with(root, |dir| fs::read_dir(dir))
}

fn scan_with(
    root: &Path,
    read_dir: impl Fn(&Path) -> io::Result<fs::ReadDir>,
) -> Result<Vec<LibraryIcon>> {
    let mut icons = Vec::new();
    if root.as_os_str().is_empty() || !root.try_exists()? {
        return Ok(icons);
    }
    let mut dirs = vec![root.to_owned()];
    while let Some(dir) = dirs.pop() {
        let entries = match read_dir(&dir) {
            Ok(entries) => entries,
            Err(err) if dir != root && err.kind() == io::ErrorKind::PermissionDenied => continue,
            Err(err) => return Err(err.into()),
        };
        for entry in entries {
            let entry = entry?;
            let meta = entry.metadata()?;
            if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
                continue;
            }
            let path = entry.path();
            if meta.is_dir() {
                if !excluded(&entry.file_name().to_string_lossy()) {
                    dirs.push(path);
                }
            } else if meta.is_file() && mime(&path).is_some() {
                let name = path
                    .strip_prefix(root)?
                    .to_str()
                    .ok_or("图标路径无法编码。")?
                    .replace('\\', "/");
                icons.push(LibraryIcon {
                    path: format!("library/{name}"),
                    name,
                });
            }
        }
    }
    icons.sort_by_cached_key(|icon| icon.name.to_lowercase());
    Ok(icons)
}

pub fn resolve(root: &Path, relative: &Path) -> Result<PathBuf> {
    let invalid = || io::Error::new(io::ErrorKind::InvalidInput, "无效的图标库路径。");
    if root.as_os_str().is_empty() || mime(relative).is_none() {
        return Err(invalid().into());
    }
    let root = root.canonicalize()?;
    resolve_under(&root, relative)
}

pub fn resolve_under(canonical_root: &Path, relative: &Path) -> Result<PathBuf> {
    let invalid = || io::Error::new(io::ErrorKind::InvalidInput, "无效的图标库路径。");
    if canonical_root.as_os_str().is_empty() || mime(relative).is_none() {
        return Err(invalid().into());
    }
    let mut file = canonical_root.to_path_buf();
    let mut parts = relative.components().peekable();
    while let Some(part) = parts.next() {
        let Component::Normal(name) = part else {
            return Err(invalid().into());
        };
        let name = name.to_str().ok_or_else(invalid)?;
        if name.contains(':')
            || name.ends_with(['.', ' '])
            || (parts.peek().is_some() && excluded(name))
        {
            return Err(invalid().into());
        }
        file.push(name);
        if file.symlink_metadata()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
            return Err(invalid().into());
        }
    }
    let file = file.canonicalize()?;
    if !file.starts_with(canonical_root) || !file.is_file() || mime(&file) != mime(relative) {
        return Err(invalid().into());
    }
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn denied_subdirectories_are_skipped_but_root_and_io_errors_surface() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let denied = root.join("private");
        fs::create_dir(&denied)?;
        fs::write(root.join("keep.png"), [])?;
        let read = |dir: &Path| {
            if dir == denied {
                Err(io::ErrorKind::PermissionDenied.into())
            } else {
                fs::read_dir(dir)
            }
        };
        let icons = scan_with(root, read)?;
        assert_eq!(icons.len(), 1);
        assert_eq!(icons[0].name, "keep.png");
        assert!(scan_with(&denied, read).is_err());
        assert!(scan_with(root, |dir| if dir == denied {
            Err(io::ErrorKind::Other.into())
        } else {
            fs::read_dir(dir)
        })
        .is_err());
        Ok(())
    }

    #[test]
    fn nested_scan_returns_sorted_relative_paths_for_all_formats() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let names = [
            "a.ico",
            "jpg/a.jpg",
            "jpg/deep/b.JPEG",
            "png/a.PNG",
            "svg/a.svg",
            "webp/a.webp",
        ];
        for name in names.iter().copied().chain([
            ".git/a.png",
            "png/.cursor/b.jpg",
            ".vscode/d.ico",
            "png/Node_Modules/e.png",
            "notes.txt",
        ]) {
            let file = root.join(name);
            fs::create_dir_all(file.parent().unwrap())?;
            fs::write(file, [])?;
        }
        let icons = scan(root)?;
        assert_eq!(
            icons.iter().map(|i| i.name.as_str()).collect::<Vec<_>>(),
            names
        );
        for icon in icons {
            let relative = Path::new(&icon.path).strip_prefix("library")?;
            assert_eq!(
                resolve(root, relative)?,
                root.join(icon.name).canonicalize()?
            );
        }
        assert!(scan(&root.join("missing"))?.is_empty());
        assert!(scan(Path::new(""))?.is_empty());
        Ok(())
    }

    #[test]
    fn library_reads_reject_traversal_hidden_dirs_and_junctions() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().join("icons");
        let outside = temp.path().join("other");
        fs::create_dir_all(root.join(".git"))?;
        fs::create_dir_all(&outside)?;
        fs::write(outside.join("secret.png"), [])?;
        fs::write(root.join(".git/hidden.png"), [])?;
        fs::write(root.join("notes.txt"), [])?;
        let link = root.join("junction");
        let output = std::process::Command::new("cmd.exe")
            .args(["/d", "/c", "mklink", "/J"])
            .arg(&link)
            .arg(&outside)
            .output()?;
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        for path in [
            "../other/secret.png",
            ".git/hidden.png",
            "junction/secret.png",
            "notes.txt",
            "notes.txt:stream.png",
            r"C:\secret.png",
            r"\secret.png",
            r"\\server\share\a.png",
        ] {
            assert!(resolve(&root, Path::new(path)).is_err(), "{path}");
        }
        assert!(scan(&root)?.is_empty());
        Ok(())
    }

    #[test]
    fn detect_mime_sniffs_real_raster_headers_even_with_mismatched_extension() {
        assert_eq!(
            detect_mime(b"\x89PNG\r\n\x1a\nIHDR", "image/svg+xml"),
            "image/png"
        );
        assert_eq!(
            detect_mime(b"RIFF\x24\x00\x00\x00WEBPVP8 ", "image/svg+xml"),
            "image/webp"
        );
        assert_eq!(detect_mime(b"\xFF\xD8\xFF\xE0", "image/png"), "image/jpeg");
        assert_eq!(detect_mime(b"GIF89a...", "image/png"), "image/gif");
        assert_eq!(
            detect_mime(&[0, 0, 1, 0, 1, 0], "image/png"),
            "image/x-icon"
        );
        assert_eq!(detect_mime(b"BM\x00\x00", "image/png"), "image/bmp");
        assert_eq!(
            detect_mime(
                b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>",
                "image/svg+xml"
            ),
            "image/svg+xml"
        );
    }
}
