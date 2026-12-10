use crate::config::Result;
use serde::Serialize;
use std::{
    fs,
    io::Read,
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
};
use windows::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT,
};

const MAX_SIZE: u64 = 50 * 1024 * 1024;

#[derive(Clone, Serialize)]
pub struct CustomFont {
    pub file: String,
    name: String,
    version: String,
}

pub fn mime(file: &str) -> Result<&'static str> {
    let invalid = "字体文件名无效或格式不受支持。";
    if file.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|'])
        || file.chars().any(char::is_control)
    {
        return Err(invalid.into());
    }
    let (stem, ext) = file.rsplit_once('.').ok_or(invalid)?;
    let device = stem
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    if stem.trim_matches([' ', '.']).is_empty()
        || matches!(
            device.as_str(),
            "CON" | "NUL" | "AUX" | "PRN" | "CONIN$" | "CONOUT$"
        )
        || ["COM", "LPT"].iter().any(|prefix| {
            device.strip_prefix(prefix).is_some_and(|suffix| {
                matches!(
                    suffix,
                    "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                )
            })
        })
    {
        return Err(invalid.into());
    }
    match ext.to_ascii_lowercase().as_str() {
        "ttf" => Ok("font/ttf"),
        "otf" => Ok("font/otf"),
        "woff" => Ok("font/woff"),
        "woff2" => Ok("font/woff2"),
        _ => Err(invalid.into()),
    }
}

fn regular_font(meta: &fs::Metadata) -> bool {
    meta.is_file()
        && meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 == 0
        && (1..=MAX_SIZE).contains(&meta.len())
}

pub fn read(path: &Path) -> Result<Vec<u8>> {
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(path)?;
    let invalid = "字体必须为非空文件，且不能超过 50 MB。";
    if !regular_font(&file.metadata()?) {
        return Err(invalid.into());
    }
    let mut bytes = Vec::new();
    file.take(MAX_SIZE + 1).read_to_end(&mut bytes)?;
    if !(1..=MAX_SIZE).contains(&(bytes.len() as u64)) {
        return Err(invalid.into());
    }
    Ok(bytes)
}

pub fn directory(data: &Path) -> Result<std::path::PathBuf> {
    let dir = data.join("fonts");
    if fs::symlink_metadata(&dir)?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
        return Err("字体目录不能为链接。".into());
    }
    Ok(dir)
}

pub fn scan(data: &Path) -> Result<Vec<CustomFont>> {
    let mut fonts = Vec::new();
    for entry in fs::read_dir(directory(data)?)? {
        let entry = entry?;
        let Ok(file) = entry.file_name().into_string() else {
            continue;
        };
        if mime(&file).is_err() {
            continue;
        }
        let meta = fs::symlink_metadata(entry.path())?;
        if regular_font(&meta) {
            let name = Path::new(&file)
                .file_stem()
                .unwrap()
                .to_str()
                .unwrap()
                .to_owned();
            let version = meta.last_write_time().to_string();
            fonts.push(CustomFont {
                file,
                name,
                version,
            });
        }
    }
    fonts.sort_by_cached_key(|font| (font.name.to_lowercase(), font.file.clone()));
    Ok(fonts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allows_only_safe_font_names() {
        for (file, kind) in [
            ("文 楷.TtF", "ttf"),
            ("a.otf", "otf"),
            ("A.WOFF", "woff"),
            ("a.b.Woff2", "woff2"),
        ] {
            assert_eq!(mime(file).unwrap(), format!("font/{kind}"));
        }
        for file in [
            "../bad.ttf",
            r"..\bad.ttf",
            "C:bad.otf",
            "/bad.ttf",
            "a:b.ttf",
            "CON.foo.ttf",
            "Lpt¹.ttf",
            "x.ttf.",
            ".woff",
            "font.png",
            "x\n.ttf",
            "font.ttf ",
        ] {
            assert!(mime(file).is_err(), "{file:?}");
        }
    }

    #[test]
    fn validates_font_size_and_scans_by_name() -> Result<()> {
        let data = tempfile::tempdir()?;
        let dir = data.path().join("fonts");
        fs::create_dir(&dir)?;
        let path = dir.join("z.TTF");
        assert!(read(&path).is_err());
        let file = fs::File::create(&path)?;
        assert!(read(&path).is_err());
        file.set_len(MAX_SIZE + 1)?;
        assert!(read(&path).is_err());
        drop(file);
        fs::write(&path, b"z")?;
        fs::write(dir.join("a.woff2"), b"a")?;
        fs::write(dir.join("ignored.png"), b"png")?;
        let fonts = scan(data.path())?;
        assert_eq!(
            fonts.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(),
            ["a", "z"]
        );
        Ok(())
    }
}
