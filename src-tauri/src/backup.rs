use crate::config::{atomic_write, Config, Result};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs::{self, File},
    io::{self, BufReader, BufWriter, Read, Seek, SeekFrom, Write},
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
};
use tempfile::TempDir;

const LIMIT: u64 = 512 * 1024 * 1024;
const CONFIG_LIMIT: u64 = 16 * 1024 * 1024;
const MAX_NAME: usize = 1024;
const MANAGED: [&str; 3] = ["icons", "fonts", "config.json"];
const RESTORE_MARKER: &str = ".restore-pending";
const RESTORE_PREFIX: &str = ".restore-";
const BAD_ZIP: &str = "备份 ZIP 已损坏或包含不受支持的条目。";
const TOO_LARGE: &str = "备份解包后不能超过 512 MB，配置文件不能超过 16 MB。";
const LOCAL: u32 = 0x0403_4b50;
const CENTRAL: u32 = 0x0201_4b50;
const END: u32 = 0x0605_4b50;
const UTF8: u16 = 1 << 11;
const REPARSE: u32 = 0x400;

#[derive(Default, Debug, PartialEq, Eq, Serialize)]
pub struct BackupSummary {
    icons: usize,
    fonts: usize,
}

impl BackupSummary {
    fn count(&mut self, name: &str) {
        if name.starts_with("icons/") {
            self.icons += 1;
        } else if name.starts_with("fonts/") {
            self.fonts += 1;
        }
    }
}

struct Entry {
    name: String,
    flags: u16,
    crc: u32,
    size: u32,
    offset: u32,
}

fn short(buf: &[u8], at: usize) -> u16 {
    u16::from_le_bytes(buf[at..at + 2].try_into().unwrap())
}

fn word(buf: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(buf[at..at + 4].try_into().unwrap())
}

fn copy_crc(input: &mut impl Read, output: &mut impl Write, mut size: u64) -> Result<u32> {
    let mut crc = u32::MAX;
    let mut buffer = [0; 64 * 1024];
    while size > 0 {
        let count = size.min(buffer.len() as u64) as usize;
        let chunk = &mut buffer[..count];
        input.read_exact(chunk)?;
        output.write_all(chunk)?;
        for &byte in chunk.iter() {
            crc = (crc >> 8) ^ CRC_TABLE[((crc ^ u32::from(byte)) & 255) as usize];
        }
        size -= count as u64;
    }
    Ok(!crc)
}

const CRC_TABLE: [u32; 256] = {
    let mut table = [0; 256];
    let mut i = 0;
    while i < table.len() {
        let mut crc = i as u32;
        let mut bit = 0;
        while bit < 8 {
            crc = (crc >> 1) ^ (0xedb8_8320 & 0u32.wrapping_sub(crc & 1));
            bit += 1;
        }
        table[i] = crc;
        i += 1;
    }
    table
};

fn entry_path(name: &str) -> Result<()> {
    if name.len() > MAX_NAME {
        return Err("备份文件路径过长。".into());
    }
    let path = name.strip_suffix('/').unwrap_or(name);
    if name == "config.json" {
        return Ok(());
    }
    let (root, tail) = path.split_once('/').ok_or(BAD_ZIP)?;
    if !matches!(root, "icons" | "fonts")
        || tail.split('/').any(|part| {
            let stem = part
                .split('.')
                .next()
                .unwrap_or_default()
                .trim_end()
                .to_ascii_uppercase();
            part.is_empty()
                || part.ends_with([' ', '.'])
                || part.contains(['\\', ':', '<', '>', '"', '|', '?', '*'])
                || part.chars().any(char::is_control)
                || matches!(
                    stem.as_str(),
                    "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
                )
                || ["COM", "LPT"].iter().any(|prefix| {
                    stem.strip_prefix(prefix).is_some_and(|suffix| {
                        matches!(
                            suffix,
                            "0" | "1"
                                | "2"
                                | "3"
                                | "4"
                                | "5"
                                | "6"
                                | "7"
                                | "8"
                                | "9"
                                | "¹"
                                | "²"
                                | "³"
                        )
                    })
                })
        })
    {
        return Err("备份包含不允许的文件路径。".into());
    }
    Ok(())
}

#[derive(Default)]
struct ZipWriter {
    entries: Vec<Entry>,
    size: u64,
}

impl ZipWriter {
    fn file(
        &mut self,
        out: &mut (impl Write + Seek),
        name: &str,
        input: &mut impl Read,
        size: u64,
    ) -> Result<()> {
        self.size = self
            .size
            .checked_add(size)
            .filter(|&size| size <= LIMIT)
            .ok_or(TOO_LARGE)?;
        if name.len() > MAX_NAME || self.entries.len() == usize::from(u16::MAX) {
            return Err("备份中的文件过多或文件路径过长。".into());
        }
        let offset = out.stream_position()? as u32;
        let mut header = [0; 30];
        header[0..4].copy_from_slice(&LOCAL.to_le_bytes());
        header[4..6].copy_from_slice(&20u16.to_le_bytes());
        header[6..8].copy_from_slice(&UTF8.to_le_bytes());
        header[12..14].copy_from_slice(&33u16.to_le_bytes()); // 1980-01-01
        let size_bytes = (size as u32).to_le_bytes();
        header[18..22].copy_from_slice(&size_bytes);
        header[22..26].copy_from_slice(&size_bytes);
        header[26..28].copy_from_slice(&(name.len() as u16).to_le_bytes());
        out.write_all(&header)?;
        out.write_all(name.as_bytes())?;
        let crc = copy_crc(input, out, size)?;
        let end = out.stream_position()?;
        out.seek(SeekFrom::Start(u64::from(offset) + 14))?;
        out.write_all(&crc.to_le_bytes())?;
        out.seek(SeekFrom::Start(end))?;
        self.entries.push(Entry {
            name: name.into(),
            flags: UTF8,
            crc,
            size: size as u32,
            offset,
        });
        Ok(())
    }

    fn finish(self, out: &mut (impl Write + Seek)) -> Result<()> {
        let start = out.stream_position()? as u32;
        let count = self.entries.len() as u16;
        for entry in self.entries {
            let mut header = [0; 46];
            header[0..4].copy_from_slice(&CENTRAL.to_le_bytes());
            header[4..6].copy_from_slice(&20u16.to_le_bytes());
            header[6..8].copy_from_slice(&20u16.to_le_bytes());
            header[8..10].copy_from_slice(&entry.flags.to_le_bytes());
            header[14..16].copy_from_slice(&33u16.to_le_bytes());
            header[16..20].copy_from_slice(&entry.crc.to_le_bytes());
            header[20..24].copy_from_slice(&entry.size.to_le_bytes());
            header[24..28].copy_from_slice(&entry.size.to_le_bytes());
            header[28..30].copy_from_slice(&(entry.name.len() as u16).to_le_bytes());
            header[42..46].copy_from_slice(&entry.offset.to_le_bytes());
            out.write_all(&header)?;
            out.write_all(entry.name.as_bytes())?;
        }
        let length = out.stream_position()? as u32 - start;
        let mut end = [0; 22];
        end[0..4].copy_from_slice(&END.to_le_bytes());
        end[8..10].copy_from_slice(&count.to_le_bytes());
        end[10..12].copy_from_slice(&count.to_le_bytes());
        end[12..16].copy_from_slice(&length.to_le_bytes());
        end[16..20].copy_from_slice(&start.to_le_bytes());
        out.write_all(&end)?;
        out.flush()?;
        Ok(())
    }
}

fn export_dir(
    root: &Path,
    prefix: &str,
    zip: &mut ZipWriter,
    out: &mut (impl Write + Seek),
    summary: &mut BackupSummary,
) -> Result<()> {
    let metadata = match fs::symlink_metadata(root) {
        Ok(metadata) => metadata,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(err.into()),
    };
    if metadata.file_attributes() & REPARSE != 0 {
        return Err("备份目录不能为链接。".into());
    }
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let metadata = fs::symlink_metadata(entry.path())?;
        if metadata.file_attributes() & REPARSE != 0 {
            continue;
        }
        let name = format!(
            "{prefix}/{}",
            entry
                .file_name()
                .to_str()
                .ok_or("备份文件名不是有效的 Unicode。")?
        );
        // Older releases stored disposable previews beside the UUID icons.
        if prefix == "icons"
            && name.starts_with("icons/preview-")
            && name.ends_with(".png")
            && metadata.is_file()
        {
            continue;
        }
        entry_path(&name)?;
        if metadata.is_dir() {
            export_dir(&entry.path(), &name, zip, out, summary)?;
        } else if metadata.is_file() {
            zip.file(out, &name, &mut File::open(entry.path())?, metadata.len())?;
            summary.count(&name);
        }
    }
    Ok(())
}

pub fn export(data: &Path, destination: &Path) -> Result<BackupSummary> {
    let parent = destination
        .parent()
        .ok_or("备份路径无效。")?
        .canonicalize()?;
    let destination = parent.join(destination.file_name().ok_or("备份文件名无效。")?);
    let destination_key = destination.to_string_lossy().to_lowercase();
    let data = data.canonicalize()?;
    if MANAGED.iter().any(|path| {
        Path::new(&destination_key).starts_with(data.join(path).to_string_lossy().to_lowercase())
    }) {
        return Err("请选择配置、图标和字体目录之外的位置保存备份。".into());
    }
    let config = serde_json::to_vec_pretty(&Config::read_saved(&data)?)?;
    if config.len() as u64 > CONFIG_LIMIT {
        return Err(TOO_LARGE.into());
    }
    let mut summary = BackupSummary::default();
    atomic_write(&destination, |file| {
        let mut out = BufWriter::new(file);
        let mut zip = ZipWriter::default();
        zip.file(
            &mut out,
            "config.json",
            &mut config.as_slice(),
            config.len() as u64,
        )?;
        for root in ["icons", "fonts"] {
            export_dir(&data.join(root), root, &mut zip, &mut out, &mut summary)?;
        }
        zip.finish(&mut out)
    })?;
    Ok(summary)
}

fn directory(input: &mut (impl Read + Seek)) -> Result<(Vec<Entry>, u64)> {
    let length = input.seek(SeekFrom::End(0))?;
    if length < 22 || length > LIMIT + 200 * 1024 * 1024 {
        return Err(BAD_ZIP.into());
    }
    let tail_size = length.min(22 + u16::MAX as u64);
    input.seek(SeekFrom::End(-(tail_size as i64)))?;
    let mut tail = vec![0; tail_size as usize];
    input.read_exact(&mut tail)?;
    let at = (0..=tail.len() - 22)
        .rev()
        .find(|&at| {
            word(&tail, at) == END && at + 22 + usize::from(short(&tail, at + 20)) == tail.len()
        })
        .ok_or(BAD_ZIP)?;
    let end = &tail[at..];
    let count = short(end, 10);
    let central_start = u64::from(word(end, 16));
    let central_end = length - tail_size + at as u64;
    if word(end, 4) != 0
        || short(end, 8) != count
        || central_start + u64::from(word(end, 12)) != central_end
    {
        return Err(BAD_ZIP.into());
    }
    input.seek(SeekFrom::Start(central_start))?;
    let mut entries = Vec::with_capacity(count.into());
    let mut seen = HashSet::new();
    let mut unpacked = 0;
    for _ in 0..count {
        let mut header = [0; 46];
        input.read_exact(&mut header)?;
        let flags = short(&header, 8);
        let size = word(&header, 24);
        let name_len = usize::from(short(&header, 28));
        let skip = u64::from(short(&header, 30)) + u64::from(short(&header, 32));
        let attributes = word(&header, 38);
        let kind = attributes >> 16 & 0o170000; // Unix file type, when present.
        if word(&header, 0) != CENTRAL
            || flags & !UTF8 != 0
            || short(&header, 10) != 0
            || word(&header, 20) != size
            || short(&header, 34) != 0
            || !matches!(kind, 0 | 0o100000 | 0o040000)
            || attributes & REPARSE != 0
            || !(1..=MAX_NAME).contains(&name_len)
            || input.stream_position()? + name_len as u64 + skip > central_end
        {
            return Err(BAD_ZIP.into());
        }
        let mut name = vec![0; name_len];
        input.read_exact(&mut name)?;
        let name = String::from_utf8(name)?;
        let normalized = name.replace('\\', "/");
        if !matches!(normalized.as_str(), "icons/" | "fonts/") {
            entry_path(&normalized)?;
        }
        if !seen.insert(normalized.trim_end_matches('/').to_lowercase()) {
            return Err("备份包含重复文件路径。".into());
        }
        if normalized.ends_with('/') && size > 0 || !normalized.ends_with('/') && kind == 0o040000 {
            return Err(BAD_ZIP.into());
        }
        unpacked += u64::from(size);
        if unpacked > LIMIT || (normalized == "config.json" && u64::from(size) > CONFIG_LIMIT) {
            return Err(TOO_LARGE.into());
        }
        input.seek(SeekFrom::Current(skip as i64))?;
        entries.push(Entry {
            name,
            flags,
            crc: word(&header, 16),
            size,
            offset: word(&header, 42),
        });
    }
    if input.stream_position()? != central_end || !seen.contains("config.json") {
        return Err("备份缺少 config.json，或 ZIP 目录已损坏。".into());
    }
    entries.sort_unstable_by_key(|entry| entry.offset);
    Ok((entries, central_start))
}

fn extract(input: &mut (impl Read + Seek), stage: &Path) -> Result<(Config, BackupSummary)> {
    let (entries, central_start) = directory(input)?;
    input.seek(SeekFrom::Start(0))?;
    let mut summary = BackupSummary::default();
    for entry in entries {
        if input.stream_position()? != u64::from(entry.offset) {
            return Err(BAD_ZIP.into());
        }
        let mut header = [0; 30];
        input.read_exact(&mut header)?;
        let name_len = usize::from(short(&header, 26));
        let extra = u64::from(short(&header, 28));
        if word(&header, 0) != LOCAL
            || short(&header, 6) != entry.flags
            || short(&header, 8) != 0
            || word(&header, 14) != entry.crc
            || word(&header, 18) != entry.size
            || word(&header, 22) != entry.size
            || name_len != entry.name.len()
            || input.stream_position()? + name_len as u64 + extra + u64::from(entry.size)
                > central_start
        {
            return Err(BAD_ZIP.into());
        }
        let mut name = vec![0; name_len];
        input.read_exact(&mut name)?;
        if name != entry.name.as_bytes() {
            return Err(BAD_ZIP.into());
        }
        input.seek(SeekFrom::Current(extra as i64))?;
        let name = entry.name.replace('\\', "/");
        let path = stage.join(&name);
        let crc = if name.ends_with('/') {
            fs::create_dir_all(path)?;
            0
        } else {
            fs::create_dir_all(path.parent().unwrap())?;
            let mut output =
                BufWriter::new(File::options().write(true).create_new(true).open(path)?);
            let crc = copy_crc(input, &mut output, entry.size.into())?;
            output.flush()?;
            crc
        };
        if crc != entry.crc {
            return Err("备份 CRC 校验失败，文件内容已损坏。".into());
        }
        if !name.ends_with('/') {
            summary.count(&name);
        }
    }
    if input.stream_position()? != central_start {
        return Err(BAD_ZIP.into());
    }
    let config = Config::read_saved(stage).map_err(|err| format!("备份中的配置无效：{err}"))?;
    config.save(stage)?;
    Ok((config, summary))
}

#[derive(Deserialize, Serialize)]
struct PendingRestore {
    stage: String,
    originals: [bool; MANAGED.len()],
}

fn metadata(path: &Path) -> io::Result<Option<fs::Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => Ok(Some(metadata)),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err),
    }
}

impl PendingRestore {
    fn write(data: &Path, stage: &Path) -> Result<()> {
        let marker = data.join(RESTORE_MARKER);
        if metadata(&marker)?.is_some() {
            return Err("已有待回滚的备份恢复，请重新启动 RayDock。".into());
        }
        let mut originals = [false; MANAGED.len()];
        for (exists, name) in originals.iter_mut().zip(MANAGED) {
            *exists = metadata(&data.join(name))?.is_some();
        }
        let pending = Self {
            stage: stage
                .file_name()
                .and_then(|name| name.to_str())
                .ok_or("备份暂存目录名称无效。")?
                .into(),
            originals,
        };
        atomic_write(&marker, |file| {
            serde_json::to_writer(file, &pending)?;
            Ok(())
        })
    }
}

pub fn recover_incomplete(data: &Path) -> Result<()> {
    let retained = rollback_pending(data)?;
    // Only sweep on startup. Another runtime import may still be staging its archive.
    let entries = match fs::read_dir(data) {
        Ok(entries) => entries,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(err) => {
            eprintln!("无法扫描备份暂存目录：{err}");
            return Ok(());
        }
    };
    for entry in entries {
        let result = entry.and_then(|entry| {
            if !entry
                .file_name()
                .to_string_lossy()
                .starts_with(RESTORE_PREFIX)
            {
                return Ok(());
            }
            let info = entry.metadata()?;
            if info.is_dir()
                && info.file_attributes() & REPARSE == 0
                && retained.as_ref() != Some(&entry.path())
            {
                cleanup_stage(&entry.path());
            }
            Ok(())
        });
        if let Err(err) = result {
            eprintln!("无法检查备份暂存目录：{err}");
        }
    }
    Ok(())
}

// A locked marker still needs its stage for the next startup's idempotent rollback.
fn rollback_pending(data: &Path) -> Result<Option<PathBuf>> {
    let marker = data.join(RESTORE_MARKER);
    let Some(marker_info) = metadata(&marker)? else {
        return Ok(None);
    };
    if !marker_info.is_file()
        || marker_info.file_attributes() & REPARSE != 0
        || marker_info.len() > 1024
    {
        return Err("备份恢复标记无效。".into());
    }
    let pending: PendingRestore = serde_json::from_slice(&fs::read(&marker)?)?;
    if !pending
        .stage
        .strip_prefix(RESTORE_PREFIX)
        .is_some_and(|suffix| {
            !suffix.is_empty() && suffix.bytes().all(|byte| byte.is_ascii_alphanumeric())
        })
        || pending.stage == RESTORE_MARKER
    {
        return Err("备份暂存目录名称无效。".into());
    }
    let stage = data.join(&pending.stage);
    let previous = stage.join("previous");
    for dir in [&stage, &previous] {
        if !metadata(dir)?
            .is_some_and(|info| info.is_dir() && info.file_attributes() & REPARSE == 0)
        {
            return Err(format!("找不到有效的备份恢复目录：{}", dir.display()).into());
        }
    }
    for (name, existed) in MANAGED.into_iter().zip(pending.originals).rev() {
        let live = data.join(name);
        let old = previous.join(name);
        if !existed && metadata(&stage.join(name))?.is_some() {
            // Already rolled back (or never installed). Keep any subsequently created live files.
            continue;
        }
        if existed && metadata(&old)?.is_none() {
            // Either this rename never started or a previous recovery restored it.
            if metadata(&live)?.is_none() {
                return Err(format!("备份回滚缺少原始文件：{name}").into());
            }
            continue;
        }
        if metadata(&live)?.is_some() {
            fs::rename(&live, stage.join(name))?;
        }
        if existed {
            fs::rename(old, live)?;
        }
    }
    if let Err(err) = RestoreMarker(data).commit() {
        eprintln!("备份已回滚，无法清理恢复标记：{err}");
        return Ok(Some(stage));
    }
    cleanup_stage(&stage);
    Ok(None)
}

pub struct RestoreMarker<'a>(&'a Path);

impl RestoreMarker<'_> {
    // The last fallible step before publishing the new configuration.
    pub fn commit(self) -> Result<()> {
        fs::remove_file(self.0.join(RESTORE_MARKER))?;
        Ok(())
    }
}

fn cleanup_stage(stage: &Path) {
    if let Err(err) = fs::remove_dir_all(stage) {
        eprintln!("无法清理备份暂存目录 {}：{err}", stage.display());
    }
}

pub struct StagedBackup {
    stage: TempDir,
    config: Config,
    summary: BackupSummary,
}

impl StagedBackup {
    pub fn read(data: &Path, source: &Path) -> Result<Self> {
        let stage = tempfile::Builder::new()
            .prefix(RESTORE_PREFIX)
            .tempdir_in(data)?;
        for root in ["icons", "fonts"] {
            fs::create_dir(stage.path().join(root))?;
        }
        let (config, summary) = extract(&mut BufReader::new(File::open(source)?), stage.path())?;
        Ok(Self {
            stage,
            config,
            summary,
        })
    }

    pub fn apply(
        self,
        data: &Path,
        commit: impl FnOnce(Config, RestoreMarker<'_>) -> Result<()>,
    ) -> Result<BackupSummary> {
        let StagedBackup {
            stage,
            config,
            summary,
        } = self;
        let previous = stage.path().join("previous");
        fs::create_dir(&previous)?;
        PendingRestore::write(data, stage.path())?;
        let stage = stage.keep();
        let result = (|| -> Result<()> {
            for name in MANAGED {
                match fs::rename(data.join(name), previous.join(name)) {
                    Ok(()) => (),
                    Err(err) if err.kind() == io::ErrorKind::NotFound => (),
                    Err(err) => return Err(err.into()),
                }
                fs::rename(stage.join(name), data.join(name))?;
            }
            commit(config, RestoreMarker(data))
        })();
        if let Err(err) = result {
            if let Err(rollback) = rollback_pending(data) {
                return Err(format!(
                    "恢复失败：{err}。回滚未完成：{rollback}。备份暂存目录：{}。",
                    stage.display()
                )
                .into());
            }
            return Err(err);
        }
        cleanup_stage(&stage);
        Ok(summary)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{io::Cursor, os::windows::fs::OpenOptionsExt};

    fn fixture(path: &Path, entries: &[(&str, &[u8])]) -> Result<()> {
        let mut out = File::create(path)?;
        let mut zip = ZipWriter::default();
        for (name, bytes) in entries {
            zip.file(&mut out, name, &mut &bytes[..], bytes.len() as u64)?;
        }
        zip.finish(&mut out)
    }

    #[test]
    fn crc_uses_the_zip_ieee_polynomial() -> Result<()> {
        assert_eq!(
            copy_crc(&mut Cursor::new(b"123456789"), &mut io::sink(), 9)?,
            0xcbf4_3926
        );
        Ok(())
    }

    #[test]
    fn portable_round_trip_replaces_stale_assets_and_preserves_config() -> Result<()> {
        let source = tempfile::tempdir()?;
        let mut original = Config::load(source.path())?;
        original.settings.custom_css = ".shelf { opacity: .7; }".into();
        original.save(source.path())?;
        fs::create_dir(source.path().join("icons/子目录"))?;
        fs::write(source.path().join("icons/子目录/图标.png"), b"icon")?;
        fs::write(source.path().join("fonts/手写.woff2"), b"font")?;

        let archive = source.path().join("备份.zip");
        let expected = BackupSummary { icons: 1, fonts: 1 };
        assert_eq!(export(source.path(), &archive)?, expected);
        let data = tempfile::tempdir()?;
        Config::load(data.path())?;
        fs::write(data.path().join("icons/stale.png"), b"old")?;
        fs::write(data.path().join("fonts/stale.woff2"), b"old")?;
        let restored =
            StagedBackup::read(data.path(), &archive)?.apply(data.path(), |config, marker| {
                assert_eq!(config.settings.custom_css, original.settings.custom_css);
                marker.commit()
            })?;
        assert_eq!(restored, expected);
        assert_eq!(
            serde_json::to_value(Config::read_saved(data.path())?)?,
            serde_json::to_value(original)?
        );
        assert_eq!(
            fs::read(data.path().join("icons/子目录/图标.png"))?,
            b"icon"
        );
        assert_eq!(fs::read(data.path().join("fonts/手写.woff2"))?, b"font");
        assert!(!data.path().join("icons/stale.png").exists());
        assert!(!data.path().join("fonts/stale.woff2").exists());
        assert_eq!(fs::read_dir(data.path())?.count(), 3);
        Ok(())
    }

    #[test]
    fn empty_assets_restore_as_empty_directories() -> Result<()> {
        let source = tempfile::tempdir()?;
        Config::load(source.path())?;
        fs::create_dir_all(source.path().join("cache/preview"))?;
        fs::write(source.path().join("cache/preview/a.png"), b"preview")?;
        fs::write(source.path().join("icons/preview-old.png"), b"legacy")?;
        let archive = source.path().join("backup.zip");
        assert_eq!(export(source.path(), &archive)?, BackupSummary::default());
        let data = tempfile::tempdir()?;
        let restored = StagedBackup::read(data.path(), &archive)?
            .apply(data.path(), |_, marker| marker.commit())?;
        assert_eq!(restored, BackupSummary::default());
        for name in ["icons", "fonts"] {
            assert_eq!(fs::read_dir(data.path().join(name))?.count(), 0);
        }
        Ok(())
    }

    #[test]
    fn duplicate_ids_block_export_and_import_before_replacement() -> Result<()> {
        let data = tempfile::tempdir()?;
        Config::load(data.path())?;
        let archive = data.path().join("backup.zip");
        export(data.path(), &archive)?;
        let good = fs::read(&archive)?;
        let id = uuid::Uuid::new_v4();
        let invalid = serde_json::to_vec(&serde_json::json!({
            "schemaVersion":1, "settings":{}, "items":[
                {"kind":"group", "id":id}, {"kind":"separator", "id":id}
            ]
        }))?;
        fs::write(data.path().join("config.json"), &invalid)?;
        assert!(export(data.path(), &archive).is_err());
        assert_eq!(fs::read(&archive)?, good);
        let live = tempfile::tempdir()?;
        Config::load(live.path())?;
        fixture(&archive, &[("config.json", &invalid)])?;
        assert!(StagedBackup::read(live.path(), &archive).is_err());
        assert!(Config::read_saved(live.path())?.items.is_empty());
        Ok(())
    }

    #[test]
    fn invalid_archives_leave_live_data_untouched() -> Result<()> {
        let data = tempfile::tempdir()?;
        let config = Config::load(data.path())?;
        let original = fs::read(data.path().join("config.json"))?;
        let json = serde_json::to_vec(&config)?;
        fs::write(data.path().join("icons/keep.png"), b"keep")?;
        let source = tempfile::tempdir()?;
        let archive = source.path().join("backup.zip");
        let good = ("config.json", json.as_slice());
        for entries in [
            vec![("icons/a.png", &b"a"[..])],
            vec![("config.json", &b"{}"[..])],
            vec![good, ("icons/../escape.png", &b"a"[..])],
            vec![good, ("fonts\\..\\escape.png", &b"a"[..])],
            vec![good, ("icons/C:/escape.png", &b"a"[..])],
            vec![good, ("/icons/escape.png", &b"a"[..])],
            vec![good, ("other/a.png", &b"a"[..])],
            vec![good, ("icons/a.png", &b"a"[..]), ("icons/A.png", &b"b"[..])],
        ] {
            fixture(&archive, &entries)?;
            assert!(
                StagedBackup::read(data.path(), &archive).is_err(),
                "{entries:?}"
            );
        }
        fixture(&archive, &[good])?;
        let mut bytes = fs::read(&archive)?;
        bytes[30 + "config.json".len()] ^= 1;
        fs::write(&archive, &bytes)?;
        assert!(StagedBackup::read(data.path(), &archive)
            .err()
            .unwrap()
            .to_string()
            .contains("CRC"));
        fs::write(&archive, b"not a zip")?;
        assert!(StagedBackup::read(data.path(), &archive).is_err());
        assert_eq!(fs::read(data.path().join("config.json"))?, original);
        assert_eq!(fs::read(data.path().join("icons/keep.png"))?, b"keep");
        assert_eq!(fs::read_dir(data.path())?.count(), 3);
        Ok(())
    }

    #[test]
    fn interrupted_restore_recovers_old_data_before_config_load() -> Result<()> {
        let data = tempfile::tempdir()?;
        let original = Config::load(data.path())?;
        let config_path = data.path().join("config.json");
        let original_config = fs::read(&config_path)?;
        fs::write(data.path().join("icons/keep.png"), b"old")?;
        fs::remove_dir(data.path().join("fonts"))?;
        let source = tempfile::tempdir()?;
        let archive = source.path().join("backup.zip");
        fixture(
            &archive,
            &[
                ("config.json", &serde_json::to_vec(&original)?),
                ("icons/new.png", b"new"),
                ("fonts/new.woff2", b"new"),
            ],
        )?;
        let staged = StagedBackup::read(data.path(), &archive)?;
        let stage = staged.stage.keep();
        let previous = stage.join("previous");
        fs::create_dir(&previous)?;
        PendingRestore::write(data.path(), &stage)?;
        fs::rename(data.path().join("icons"), previous.join("icons"))?;
        fs::rename(stage.join("icons"), data.path().join("icons"))?;
        fs::rename(stage.join("fonts"), data.path().join("fonts"))?;
        fs::rename(&config_path, previous.join("config.json"))?;
        assert!(!config_path.exists());

        recover_incomplete(data.path())?;
        recover_incomplete(data.path())?;
        assert_eq!(fs::read(&config_path)?, original_config);
        assert_eq!(fs::read(data.path().join("icons/keep.png"))?, b"old");
        assert!(!data.path().join("icons/new.png").exists());
        assert!(!data.path().join("fonts").exists());
        assert_eq!(fs::read_dir(data.path())?.count(), 2);
        Ok(())
    }

    #[test]
    fn locked_marker_rolls_back_before_publication() -> Result<()> {
        let data = tempfile::tempdir()?;
        let mut config = Config::load(data.path())?;
        config.settings.custom_css = "new".into();
        let archive = data.path().join("backup.zip");
        fixture(&archive, &[("config.json", &serde_json::to_vec(&config)?)])?;
        let staged = StagedBackup::read(data.path(), &archive)?;
        let mut published = false;
        let result = staged.apply(data.path(), |_, marker| {
            let _lock = File::options()
                .read(true)
                .share_mode(1)
                .open(data.path().join(RESTORE_MARKER))?;
            marker.commit()?;
            published = true;
            Ok(())
        });
        assert!(result.is_err());
        assert!(!published);
        assert!(Config::read_saved(data.path())?
            .settings
            .custom_css
            .is_empty());
        assert!(!data.path().join(RESTORE_MARKER).exists());
        Ok(())
    }

    #[test]
    fn startup_retains_a_locked_marker_stage_and_preserves_later_edits() -> Result<()> {
        let data = tempfile::tempdir()?;
        let root = data.path();
        let stage = root.join(".restore-test");
        fs::create_dir_all(stage.join("previous"))?;
        fs::create_dir(stage.join("icons"))?;
        fs::create_dir(stage.join("fonts"))?;
        PendingRestore::write(root, &stage)?;
        fs::write(root.join("config.json"), b"interrupted restore")?;
        let lock = File::options()
            .read(true)
            .share_mode(1)
            .open(root.join(RESTORE_MARKER))?;
        recover_incomplete(root)?;
        assert!(stage.is_dir());
        assert!(!root.join("config.json").exists());
        let mut config = Config::load(root)?;
        fs::write(root.join("icons/later.png"), b"keep")?;
        config.settings.custom_css = "later edits".into();
        config.save(root)?;
        drop(lock);
        recover_incomplete(root)?;
        assert!(!stage.exists());
        assert_eq!(Config::read_saved(root)?.settings.custom_css, "later edits");
        assert_eq!(fs::read(root.join("icons/later.png"))?, b"keep");
        Ok(())
    }

    #[test]
    fn locked_previous_file_does_not_fail_a_committed_restore() -> Result<()> {
        let data = tempfile::tempdir()?;
        let mut config = Config::load(data.path())?;
        config.settings.custom_css = "new".into();
        let archive = data.path().join("backup.zip");
        fixture(&archive, &[("config.json", &serde_json::to_vec(&config)?)])?;
        let staged = StagedBackup::read(data.path(), &archive)?;
        let stage = staged.stage.path().to_owned();
        let mut lock = None;
        staged.apply(data.path(), |_, marker| {
            lock = Some(
                File::options()
                    .read(true)
                    .share_mode(1)
                    .open(stage.join("previous/config.json"))?,
            );
            marker.commit()
        })?;
        assert!(!data.path().join(RESTORE_MARKER).exists());
        recover_incomplete(data.path())?;
        assert!(stage.exists());
        assert_eq!(Config::read_saved(data.path())?.settings.custom_css, "new");
        drop(lock);
        recover_incomplete(data.path())?;
        assert!(!stage.exists());
        Ok(())
    }

    #[test]
    fn startup_sweeps_only_stale_restore_directories() -> Result<()> {
        let data = tempfile::tempdir()?;
        fs::create_dir_all(data.path().join(".restore-old/previous"))?;
        fs::create_dir(data.path().join(".restore-unused"))?;
        fs::create_dir(data.path().join("cache"))?;
        fs::write(data.path().join(".restore-file"), b"keep")?;
        recover_incomplete(data.path())?;
        assert!(data.path().join("cache").is_dir());
        assert!(data.path().join(".restore-file").is_file());
        assert_eq!(fs::read_dir(data.path())?.count(), 2);
        Ok(())
    }

    #[test]
    fn failed_commit_rolls_back_replacement() -> Result<()> {
        let data = tempfile::tempdir()?;
        let mut config = Config::load(data.path())?;
        fs::write(data.path().join("fonts/keep.woff2"), b"keep")?;
        let original = fs::read(data.path().join("config.json"))?;
        let source = tempfile::tempdir()?;
        let archive = source.path().join("backup.zip");
        config.settings.custom_css = ".dock-cell { opacity: .5; }".into();
        fixture(
            &archive,
            &[
                ("config.json", &serde_json::to_vec(&config)?),
                ("icons/new.png", b"new"),
            ],
        )?;
        let staged = StagedBackup::read(data.path(), &archive)?;
        assert!(staged
            .apply(data.path(), |_, _| Err("commit failed".into()))
            .is_err());
        assert_eq!(fs::read(data.path().join("config.json"))?, original);
        assert_eq!(fs::read(data.path().join("fonts/keep.woff2"))?, b"keep");
        assert!(!data.path().join("icons/new.png").exists());
        assert_eq!(fs::read_dir(data.path())?.count(), 3);
        Ok(())
    }
}
