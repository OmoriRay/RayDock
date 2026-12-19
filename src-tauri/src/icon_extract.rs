use crate::{
    config::Result,
    win32::{wide, ComApartment},
};
use std::{
    collections::HashSet,
    ffi::OsString,
    fs::File,
    io::{Read, Seek, SeekFrom},
    os::windows::ffi::OsStringExt,
    path::{Path, PathBuf},
    ptr,
    sync::mpsc,
};
use windows::{
    core::{Interface, Owned, BOOL, PCWSTR},
    Win32::{
        Foundation::{GENERIC_READ, HMODULE, SIZE},
        Graphics::{Gdi::DeleteObject, Imaging::*},
        System::{
            Com::{CoCreateInstance, CoTaskMemFree, IPersistFile, CLSCTX_INPROC_SERVER, STGM_READ},
            Environment::ExpandEnvironmentStringsW,
            LibraryLoader::{
                EnumResourceNamesW, FindResourceW, LoadLibraryExW, LoadResource, LockResource,
                SizeofResource, LOAD_LIBRARY_AS_DATAFILE, LOAD_LIBRARY_AS_IMAGE_RESOURCE,
            },
        },
        UI::{
            Controls::{IImageList, ILD_TRANSPARENT},
            Shell::{
                BHID_EnumItems, ExtractIconExW, FOLDERID_AppsFolder, IEnumShellItems, IShellItem,
                IShellItemImageFactory, IShellLinkW, SHCreateItemFromParsingName, SHGetFileInfoW,
                SHGetImageList, SHGetKnownFolderItem, ShellLink, KF_FLAG_DEFAULT, SHFILEINFOW,
                SHGFI_SYSICONINDEX, SHIL_EXTRALARGE, SHIL_JUMBO, SIGDN,
                SIGDN_DESKTOPABSOLUTEPARSING, SIGDN_NORMALDISPLAY, SIGDN_PARENTRELATIVEPARSING,
                SIIGBF_BIGGERSIZEOK, SIIGBF_ICONONLY, SIIGBF_RESIZETOFIT,
            },
            WindowsAndMessaging::{
                CreateIconFromResourceEx, DestroyIcon, HICON, IMAGE_FLAGS, RT_GROUP_ICON, RT_ICON,
            },
        },
    },
};
use winreg::{
    enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_32KEY, KEY_WOW64_64KEY},
    RegKey,
};

type Job = Box<dyn FnOnce(&IWICImagingFactory) + Send>;

pub struct Worker(mpsc::Sender<Job>);

pub struct Extracted {
    pub name: String,
    pub png: Result<Vec<u8>>,
    pub launch: Option<LinkLaunch>,
}

pub struct LinkLaunch {
    pub target: String,
    pub args: Option<String>,
    pub working_dir: Option<String>,
    pub custom_icon: bool,
}

#[derive(serde::Deserialize)]
pub struct IconPixels {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

impl Worker {
    pub fn start() -> Result<Self> {
        let (sender, receiver) = mpsc::channel::<Job>();
        let (ready, started) = mpsc::sync_channel::<Result<()>>(1);
        std::thread::Builder::new()
            .name("shell-icons".into())
            .spawn(move || {
                let init = (|| -> Result<_> {
                    let apartment = ComApartment::initialize()?;
                    let factory: IWICImagingFactory = unsafe {
                        CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?
                    };
                    Ok((apartment, factory))
                })();
                match init {
                    Ok((_apartment, factory)) => {
                        if ready.send(Ok(())).is_ok() {
                            for job in receiver {
                                job(&factory);
                            }
                        }
                    }
                    Err(err) => {
                        let _ = ready.send(Err(err));
                    }
                }
            })?;
        started.recv()??;
        Ok(Self(sender))
    }

    async fn request<T: Send + 'static>(
        &self,
        work: impl FnOnce(&IWICImagingFactory) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let (send, mut receive) = tauri::async_runtime::channel(1);
        self.0
            .send(Box::new(move |factory| {
                let _ = send.blocking_send(work(factory));
            }))
            .map_err(|_| "图标处理已停止。")?;
        receive.recv().await.ok_or("图标处理已停止。")?
    }

    pub async fn extract(&self, path: PathBuf) -> Result<Extracted> {
        tauri::async_runtime::spawn_blocking(move || extract(&path)).await?
    }

    pub async fn bin_has_items(&self) -> Result<bool> {
        self.request(|_| crate::launch::bin_has_items()).await
    }

    pub async fn recycle_icons(&self) -> Result<[Vec<u8>; 2]> {
        use windows::Win32::UI::Shell::{
            SHGetStockIconInfo, SHGSI_ICON, SHSTOCKICONINFO, SIID_RECYCLER, SIID_RECYCLERFULL,
        };
        self.request(|factory| {
            let stock = |id| -> Result<Vec<u8>> {
                let mut info = SHSTOCKICONINFO {
                    cbSize: std::mem::size_of::<SHSTOCKICONINFO>() as u32,
                    ..Default::default()
                };
                unsafe {
                    SHGetStockIconInfo(id, SHGSI_ICON, &mut info)?;
                }
                encode_icon(factory, info.hIcon)
            };
            Ok([stock(SIID_RECYCLER)?, stock(SIID_RECYCLERFULL)?])
        })
        .await
    }

    pub async fn import(&self, path: PathBuf, pixels: Option<IconPixels>) -> Result<Vec<u8>> {
        self.request(move |factory| unsafe {
            if extension(&path, "svg") || extension(&path, "webp") {
                let image = pixels.ok_or("缺少图标像素。")?;
                if !(1..=256).contains(&image.width)
                    || !(1..=256).contains(&image.height)
                    || image.rgba.len() != (image.width * image.height * 4) as usize
                {
                    return Err("无效的图标尺寸。".into());
                }
                return encode_rgba(image.width, image.height, &image.rgba);
            }
            let path = wide(path);
            let decoder = factory.CreateDecoderFromFilename(
                PCWSTR(path.as_ptr()),
                None,
                GENERIC_READ,
                WICDecodeMetadataCacheOnDemand,
            )?;
            encode(factory, &image_frame(&decoder)?.cast()?)
        })
        .await
    }

    pub async fn broken(&self, path: PathBuf) -> Result<bool> {
        self.request(move |_| {
            if crate::launch::is_shell_target(&path.to_string_lossy()) {
                return Ok(false);
            }
            if !path.try_exists()? {
                return Ok(true);
            }
            if extension(&path, "lnk") {
                if let Some(target) = link_target(&path).filter(|target| target.is_absolute()) {
                    return Ok(!target.try_exists()?);
                }
            }
            Ok(false)
        })
        .await
    }
}

pub fn repair_small_icons(
    shortcuts: Vec<(uuid::Uuid, bool, PathBuf, PathBuf)>,
    assets: &std::sync::RwLock<()>,
) -> Result<Vec<(uuid::Uuid, Vec<u8>)>> {
    let _apartment = ComApartment::initialize()?;
    let factory =
        unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)? };
    let mut repairs = Vec::new();
    for (id, custom, cache, target) in shortcuts {
        if custom {
            continue;
        }
        let saved = {
            let _assets = assets.read().expect("portable assets lock");
            std::fs::read(&cache)
        };
        let saved = match saved {
            Ok(saved) => saved,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
            Err(err) => {
                eprintln!("无法读取缓存图标 {}：{err}", cache.display());
                continue;
            }
        };
        match repair_small_icon(&factory, &saved, &target) {
            Ok(Some(png)) => repairs.push((id, png)),
            Ok(None) => (),
            Err(err) => eprintln!("无法修复缓存图标 {}：{err}", cache.display()),
        }
    }
    Ok(repairs)
}

pub fn extract(path: &Path) -> Result<Extracted> {
    let _apartment = ComApartment::initialize()?;
    let factory: IWICImagingFactory =
        unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)? };
    Ok(extract_with_factory(&factory, path))
}

fn extract_with_factory(factory: &IWICImagingFactory, path: &Path) -> Extracted {
    let target = path.to_string_lossy();
    let link = extension(path, "lnk").then(|| load_link(path)).flatten();
    let resolved = link
        .as_ref()
        .and_then(target_of_link)
        .or_else(|| crate::launch::resolve_command(&target));
    let display = resolved.as_deref().unwrap_or(path);
    let custom = link.as_ref().and_then(|link| icon_of_link(link, path));
    let target_icon = || native_icon(factory, display, 0).or_else(|_| shell_icon(factory, display));
    let png = if let Some((file, index)) = &custom {
        native_icon(factory, file, *index)
            .or_else(|_| shell_icon(factory, path))
            .or_else(|_| target_icon())
    } else if link.is_some() && display != path {
        native_icon(factory, display, 0)
            .or_else(|_| shell_icon(factory, path))
            .or_else(|_| shell_icon(factory, display))
    } else {
        target_icon()
    }
    .or_else(|err| {
        let system = std::env::var_os("SystemRoot").map(PathBuf::from);
        let resource = match target.to_ascii_lowercase().as_str() {
            "ms-settings:" => {
                system.map(|dir| dir.join(r"ImmersiveControlPanel\SystemSettings.exe"))
            }
            "ms-screenclip:" => system.map(|dir| dir.join(r"System32\SnippingTool.exe")),
            _ if link.is_none() && display != path => Some(path.to_owned()),
            _ => None,
        };
        resource.map_or(Err(err), |p| {
            native_icon(factory, &p, 0).or_else(|_| shell_icon(factory, &p))
        })
    });
    Extracted {
        name: display_name(display),
        png,
        launch: link
            .as_ref()
            .and_then(|link| link_launch(link, resolved.as_deref()?, custom.is_some())),
    }
}

fn shell_name(item: &IShellItem, kind: SIGDN) -> Option<String> {
    unsafe {
        let ptr = item.GetDisplayName(kind).ok()?;
        let name = ptr.to_string().ok();
        CoTaskMemFree(Some(ptr.0.cast()));
        name.filter(|name| !name.trim().is_empty())
    }
}

#[derive(Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalApp {
    name: String,
    target: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    args: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    working_dir: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    icon_source: Option<String>,
}

pub fn installed_apps(extra_dirs: &[PathBuf]) -> Result<Vec<LocalApp>> {
    use windows::Win32::UI::Shell::{
        FOLDERID_CommonPrograms, FOLDERID_Desktop, FOLDERID_Programs, FOLDERID_PublicDesktop,
        SIGDN_FILESYSPATH,
    };
    let mut apps = Vec::new();
    // Portable roots can also contain Shell links, so COM spans the full scan.
    let _apartment = ComApartment::initialize()?;
    // Stable deduplication prefers Start Menu links on a metadata tie.
    for id in [
        FOLDERID_Programs,
        FOLDERID_CommonPrograms,
        FOLDERID_Desktop,
        FOLDERID_PublicDesktop,
    ] {
        if let Ok(item) = unsafe { SHGetKnownFolderItem::<IShellItem>(&id, KF_FLAG_DEFAULT, None) }
        {
            if let Some(path) = shell_name(&item, SIGDN_FILESYSPATH) {
                collect_shortcuts(Path::new(&path), 3, &mut apps);
            }
        }
    }
    if let Some(appdata) = std::env::var_os("APPDATA") {
        let pinned = PathBuf::from(appdata)
            .join(r"Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar");
        collect_shortcuts(&pinned, 1, &mut apps);
    }
    // Preserve any items already collected if the shell stops enumeration early.
    let _ = collect_apps_folder(&mut apps);
    collect_registry_apps(&mut apps);
    let mut seen_dirs = HashSet::new();
    for dir in default_portable_dirs()
        .into_iter()
        .chain(extra_dirs.iter().cloned())
    {
        let key = dir
            .to_string_lossy()
            .replace('/', "\\")
            .trim_end_matches('\\')
            .to_lowercase();
        if !key.is_empty() && seen_dirs.insert(key) {
            collect_portable_root(&dir, &mut apps);
        }
    }
    Ok(deduplicate_apps(apps))
}

fn default_portable_dirs() -> Vec<PathBuf> {
    use windows::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives};
    const DRIVE_FIXED: u32 = 3;
    let mask = unsafe { GetLogicalDrives() };
    let mut dirs = Vec::new();
    for bit in 0..26u8 {
        if mask & (1u32 << bit) == 0 {
            continue;
        }
        let letter = (b'A' + bit) as char;
        let root = format!("{letter}:\\");
        let root_w = wide(Path::new(&root));
        if unsafe { GetDriveTypeW(PCWSTR(root_w.as_ptr())) } != DRIVE_FIXED {
            continue;
        }
        for folder in ["Apps", "PortableApps"] {
            let candidate = Path::new(&root).join(folder);
            if candidate.is_dir() {
                dirs.push(candidate);
            }
        }
    }
    dirs
}

fn collect_portable_root(root: &Path, apps: &mut Vec<LocalApp>) {
    let Ok(entries) = root.read_dir() else { return };
    for entry in entries.flatten() {
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        let path = entry.path();
        if kind.is_file() {
            add_portable_file(apps, path);
        } else if kind.is_dir() && !skip_portable_dir(&path) {
            collect_portable_app_dir(&path, apps);
        }
    }
}

fn collect_portable_app_dir(dir: &Path, apps: &mut Vec<LocalApp>) {
    let Ok(entries) = dir.read_dir() else { return };
    let mut subdirs = Vec::new();
    let before = apps.len();
    for entry in entries.flatten() {
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        let path = entry.path();
        if kind.is_file() {
            add_portable_file(apps, path);
        } else if kind.is_dir() && !skip_portable_dir(&path) {
            subdirs.push(path);
        }
    }
    // Only descend one extra level when the app folder itself has no direct GUI executable
    // (e.g. WeChat\Weixin\Weixin.exe), avoiding version/plugin/driver subfolders.
    if apps[before..].iter().all(|app| app.icon_source.is_some()) {
        for sub in subdirs {
            let Ok(entries) = sub.read_dir() else {
                continue;
            };
            for entry in entries.flatten() {
                if entry.file_type().is_ok_and(|kind| kind.is_file()) {
                    add_portable_file(apps, entry.path());
                }
            }
        }
    }
}

fn add_portable_file(apps: &mut Vec<LocalApp>, path: PathBuf) {
    if extension(&path, "lnk") {
        return add_link(apps, &path);
    }
    if !path.is_absolute() || !extension(&path, "exe") {
        return;
    }
    if path
        .file_name()
        .is_some_and(|name| portable_auxiliary_name(&name.to_string_lossy()))
    {
        return;
    }
    if is_gui_executable(&path) {
        add_executable(apps, path, None);
    }
}

fn skip_portable_dir(path: &Path) -> bool {
    let Some(name) = path.file_name().map(|n| n.to_string_lossy().to_lowercase()) else {
        return true;
    };
    name.starts_with('.')
        || matches!(
            name.as_str(),
            "cache"
                | "temp"
                | "tmp"
                | "logs"
                | "log"
                | "downloads"
                | "download"
                | "backup"
                | "backups"
                | "data"
                | "tdata"
                | "locales"
                | "resources"
                | "node_modules"
                | "plugins"
                | "extensions"
                | "drivers"
                | "redist"
                | "sdk"
                | "lib"
                | "libs"
                | "docs"
                | "doc"
                | "update"
                | "updates"
                | "crashdumps"
                | "crashreports"
        )
}

fn portable_auxiliary_name(value: &str) -> bool {
    if maintenance_name(value) {
        return true;
    }
    let name = value.trim().to_lowercase();
    matches!(
        name.as_str(),
        "pythonw.exe"
            | "javaw.exe"
            | "wscript.exe"
            | "cscript.exe"
            | "conhost.exe"
            | "createdump.exe"
            | "squirrel.exe"
            | "7zg.exe"
    ) || [
        "crash",
        "update",
        "repair",
        "helper",
        "install",
        "repack",
        "setup",
        "redist",
        "statisticsender",
        "registrator",
        "telemetry",
        "reporter",
        "elevat",
    ]
    .iter()
    .any(|token| name.contains(token))
}

fn is_gui_executable(path: &Path) -> bool {
    const IMAGE_FILE_DLL: u16 = 0x2000;
    const IMAGE_SUBSYSTEM_WINDOWS_GUI: u16 = 2;
    let Ok(mut file) = File::open(path) else {
        return false;
    };
    let mut dos = [0u8; 64];
    if file.read_exact(&mut dos).is_err() || &dos[0..2] != b"MZ" {
        return false;
    }
    let pe_offset = u32::from_le_bytes([dos[60], dos[61], dos[62], dos[63]]);
    if pe_offset < 64 || pe_offset > 16 * 1024 * 1024 {
        return false;
    }
    if file.seek(SeekFrom::Start(u64::from(pe_offset))).is_err() {
        return false;
    }
    let mut pe = [0u8; 94];
    if file.read_exact(&mut pe).is_err() || &pe[0..4] != b"PE\0\0" {
        return false;
    }
    let characteristics = u16::from_le_bytes([pe[22], pe[23]]);
    if characteristics & IMAGE_FILE_DLL != 0 {
        return false;
    }
    let magic = u16::from_le_bytes([pe[24], pe[25]]);
    if magic != 0x010b && magic != 0x020b {
        return false;
    }
    let subsystem = u16::from_le_bytes([pe[24 + 68], pe[24 + 69]]);
    subsystem == IMAGE_SUBSYSTEM_WINDOWS_GUI
}

fn collect_shortcuts(dir: &Path, depth: u8, apps: &mut Vec<LocalApp>) {
    let Ok(entries) = dir.read_dir() else { return };
    for entry in entries.flatten() {
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        let path = entry.path();
        if kind.is_dir() && depth > 0 {
            collect_shortcuts(&path, depth - 1, apps);
        } else if kind.is_file() && extension(&path, "lnk") {
            add_link(apps, &path);
        }
    }
}

fn collect_registry_apps(apps: &mut Vec<LocalApp>) {
    let machine = RegKey::predef(HKEY_LOCAL_MACHINE);
    let user = RegKey::predef(HKEY_CURRENT_USER);
    for (root, view) in [
        (&machine, KEY_WOW64_64KEY),
        (&machine, KEY_WOW64_32KEY),
        (&user, 0),
    ] {
        for (branch, uninstall) in [("Uninstall", true), ("App Paths", false)] {
            let path = format!(r"SOFTWARE\Microsoft\Windows\CurrentVersion\{branch}");
            let Ok(parent) = root.open_subkey_with_flags(path, KEY_READ | view) else {
                continue;
            };
            for subkey in parent.enum_keys().flatten() {
                let Ok(key) = parent.open_subkey_with_flags(subkey, KEY_READ | view) else {
                    continue;
                };
                let (name, value) = if uninstall {
                    let Ok(name) = key.get_value::<String, _>("DisplayName") else {
                        continue;
                    };
                    if name.trim().is_empty()
                        || key.get_value::<u32, _>("SystemComponent").ok() == Some(1)
                        || key
                            .get_value::<String, _>("ParentKeyName")
                            .is_ok_and(|s| !s.trim().is_empty())
                    {
                        continue;
                    }
                    (Some(name), "DisplayIcon")
                } else {
                    (None, "")
                };
                if let Ok(value) = key.get_value::<String, _>(value) {
                    if let Some(path) = registry_path(&value) {
                        add_executable(apps, path, name);
                    }
                }
            }
        }
    }
}

fn registry_path(value: &str) -> Option<PathBuf> {
    use windows::Win32::System::Environment::ExpandEnvironmentStringsW;
    let value = value
        .rsplit_once(',')
        .filter(|(_, i)| i.trim().parse::<i32>().is_ok())
        .map_or(value, |(path, _)| path)
        .trim()
        .trim_matches('"');
    if !value.contains('%') {
        return Some(PathBuf::from(value));
    }
    let source = wide(value);
    let mut buffer = vec![0; 32768];
    let len =
        unsafe { ExpandEnvironmentStringsW(PCWSTR(source.as_ptr()), Some(&mut buffer)) } as usize;
    (1..=buffer.len())
        .contains(&len)
        .then(|| PathBuf::from(OsString::from_wide(&buffer[..len - 1])))
}

fn maintenance_name(value: &str) -> bool {
    let name = value.trim().to_lowercase();
    name.starts_with("unins")
        || name.contains("uninstall")
        || name.contains("卸载")
        || name.contains("updater")
        || name.contains("helper")
        || name.contains("maintenance")
        || matches!(
            name.as_str(),
            "setup" | "setup.exe" | "msiexec" | "msiexec.exe" | "cmd.exe"
        )
}

fn add_link(apps: &mut Vec<LocalApp>, path: &Path) {
    let launch =
        load_link(path).and_then(|link| link_launch(&link, &target_of_link(&link)?, false));
    let source = path.to_string_lossy().into_owned();
    let mut app = LocalApp {
        name: display_name(path),
        ..Default::default()
    };
    if let Some(launch) = launch {
        let target = Path::new(&launch.target);
        if !target.is_file()
            || !["exe", "bat", "cmd", "ps1", "vbs"]
                .iter()
                .any(|ext| extension(target, ext))
        {
            return;
        }
        app.target = launch.target;
        app.args = launch.args;
        app.working_dir = launch.working_dir;
    } else {
        if crate::launch::validate(&source, "", "").is_err() {
            return;
        }
        app.target = source.clone();
    }
    app.icon_source = Some(source);
    apps.push(app);
}

fn add_executable(apps: &mut Vec<LocalApp>, path: PathBuf, name: Option<String>) {
    if path.is_absolute() && extension(&path, "exe") && path.is_file() {
        let name = name.unwrap_or_else(|| display_name(&path));
        apps.push(LocalApp {
            name,
            target: path.to_string_lossy().into_owned(),
            ..Default::default()
        });
    }
}

fn deduplicate_apps(mut apps: Vec<LocalApp>) -> Vec<LocalApp> {
    let mut targets = HashSet::new();
    let mut exe_names = HashSet::new();
    // Process executable aliases first, including aliases for an already seen target.
    apps.sort_by_key(|app| {
        (
            app.icon_source.is_none(),
            app.working_dir.is_none(),
            !Path::new(&app.target).is_absolute(),
        )
    });
    apps.retain_mut(|app| {
        app.name = app.name.trim().to_owned();
        let path = Path::new(&app.target);
        if maintenance_name(&app.name)
            || (app.args.is_none()
                && path.is_absolute()
                && path
                    .file_name()
                    .is_some_and(|s| maintenance_name(&s.to_string_lossy())))
        {
            return false;
        }
        let name = app.name.to_lowercase();
        if path.is_absolute() && extension(path, "exe") {
            exe_names.insert(name.clone());
        } else if !path.is_absolute() && exe_names.contains(&name) {
            return false;
        }
        targets.insert(crate::config::target_key(
            &app.target,
            app.args.as_deref().unwrap_or_default(),
        ))
    });
    apps.sort_by_cached_key(|app| (app.name.to_lowercase(), app.target.to_lowercase()));
    apps
}

fn collect_apps_folder(apps: &mut Vec<LocalApp>) -> Result<()> {
    unsafe {
        let folder: IShellItem = SHGetKnownFolderItem(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, None)?;
        let items: IEnumShellItems = folder.BindToHandler(None, &BHID_EnumItems)?;
        loop {
            let mut next = [None];
            items.Next(&mut next, None)?;
            let [Some(item)] = next else { break };
            let Some(name) = shell_name(&item, SIGDN_NORMALDISPLAY) else {
                continue;
            };
            let Some(parsing) = shell_name(&item, SIGDN_DESKTOPABSOLUTEPARSING)
                .or_else(|| shell_name(&item, SIGDN_PARENTRELATIVEPARSING))
            else {
                continue;
            };
            let target = if parsing.starts_with("::") {
                format!("shell:{parsing}")
            } else if Path::new(&parsing).is_absolute() || parsing.starts_with("shell:") {
                parsing
            } else {
                format!(r"shell:AppsFolder\{parsing}")
            };
            if Path::new(&target).is_absolute() && extension(Path::new(&target), "exe") {
                add_executable(apps, PathBuf::from(target), Some(name));
            } else {
                apps.push(LocalApp {
                    name,
                    target,
                    ..Default::default()
                });
            }
        }
    }
    Ok(())
}

fn display_name(path: &Path) -> String {
    let part = if path.is_dir() {
        path.file_name()
    } else {
        path.file_stem()
    };
    part.unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

fn extension(path: &Path, ext: &str) -> bool {
    path.extension()
        .is_some_and(|value| value.eq_ignore_ascii_case(ext))
}

fn load_link(path: &Path) -> Option<IShellLinkW> {
    let source = wide(path);
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        let persist: IPersistFile = link.cast().ok()?;
        persist.Load(PCWSTR(source.as_ptr()), STGM_READ).ok()?;
        Some(link)
    }
}

fn target_of_link(link: &IShellLinkW) -> Option<PathBuf> {
    let mut target = vec![0; 32768];
    unsafe {
        link.GetPath(&mut target, ptr::null_mut(), 0).ok()?;
    }
    link_text(&target).map(PathBuf::from)
}

fn link_text(buffer: &[u16]) -> Option<String> {
    let end = buffer.iter().position(|&ch| ch == 0)?;
    let text = String::from_utf16(&buffer[..end]).ok()?;
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

fn link_target(path: &Path) -> Option<PathBuf> {
    target_of_link(&load_link(path)?)
}

fn link_launch(link: &IShellLinkW, target: &Path, custom_icon: bool) -> Option<LinkLaunch> {
    if !target.is_absolute() || !target.exists() {
        return None;
    }
    let target = target.to_str()?.to_owned();
    let mut buffer = vec![0; 32768];
    unsafe { link.GetArguments(&mut buffer).ok()? };
    let args = link_text(&buffer);
    buffer[0] = 0;
    unsafe { link.GetWorkingDirectory(&mut buffer).ok()? };
    let working_dir = link_text(&buffer);
    crate::launch::validate(
        &target,
        working_dir.as_deref().unwrap_or_default(),
        args.as_deref().unwrap_or_default(),
    )
    .ok()?;
    Some(LinkLaunch {
        target,
        args,
        working_dir,
        custom_icon,
    })
}

fn icon_of_link(link: &IShellLinkW, path: &Path) -> Option<(PathBuf, i32)> {
    let mut icon = vec![0; 32768];
    let mut index = 0;
    unsafe {
        link.GetIconLocation(&mut icon, &mut index).ok()?;
    }
    if icon[0] == 0 {
        return None;
    }
    let mut expanded = vec![0; 32768];
    let size =
        unsafe { ExpandEnvironmentStringsW(PCWSTR(icon.as_ptr()), Some(&mut expanded)) } as usize;
    if !(2..=expanded.len()).contains(&size) {
        return None;
    }
    let file = PathBuf::from(OsString::from_wide(&expanded[..size - 1]));
    let file = if file.is_absolute() {
        file
    } else {
        path.parent()?.join(file)
    };
    Some((file, index))
}

fn image_frame(decoder: &IWICBitmapDecoder) -> Result<IWICBitmapFrameDecode> {
    unsafe {
        let mut frame = decoder.GetFrame(0)?;
        if decoder.GetContainerFormat()? == GUID_ContainerFormatIco {
            let mut best = area(&frame)?;
            for index in 1..decoder.GetFrameCount()? {
                let candidate = decoder.GetFrame(index)?;
                let size = area(&candidate)?;
                if size > best {
                    frame = candidate;
                    best = size;
                }
            }
        }
        Ok(frame)
    }
}

fn native_icon(factory: &IWICImagingFactory, path: &Path, index: i32) -> Result<Vec<u8>> {
    let file = wide(path);
    if extension(path, "ico") {
        let decoder = unsafe {
            factory.CreateDecoderFromFilename(
                PCWSTR(file.as_ptr()),
                None,
                GENERIC_READ,
                WICDecodeMetadataCacheOnDemand,
            )?
        };
        return encode(factory, &image_frame(&decoder)?.cast()?);
    }
    if !path.is_absolute()
        || !["exe", "dll", "icl", "mun", "cpl", "ocx", "scr", "sys"]
            .iter()
            .any(|ext| extension(path, ext))
    {
        return Err("目标没有独立的图标资源。".into());
    }
    let module = unsafe {
        Owned::new(LoadLibraryExW(
            PCWSTR(file.as_ptr()),
            None,
            LOAD_LIBRARY_AS_DATAFILE | LOAD_LIBRARY_AS_IMAGE_RESOURCE,
        )?)
    };
    let group = if index < 0 {
        let id = u16::try_from(index.unsigned_abs())?;
        unsafe { FindResourceW(Some(*module), PCWSTR(id as usize as _), RT_GROUP_ICON) }
    } else {
        let mut search = IconGroup {
            remaining: index as u32,
            resource: Default::default(),
        };
        unsafe {
            // The callback stops enumeration as soon as it finds the requested group.
            let _ = EnumResourceNamesW(
                Some(*module),
                RT_GROUP_ICON,
                Some(find_icon_group),
                &mut search as *mut IconGroup as isize,
            );
        }
        if search.resource.is_invalid() {
            return Err("找不到对应的图标资源组。".into());
        }
        search.resource
    };
    let group = resource_bytes(&module, group)?;
    let count = group.get(4..6).ok_or("图标资源组无效。")?;
    let count = u16::from_le_bytes([count[0], count[1]]) as usize;
    let frames = group.get(6..6 + count * 14).ok_or("图标资源组无效。")?;
    let dimension = |n: u8| if n == 0 { 256 } else { i32::from(n) };
    let frame = frames
        .chunks_exact(14)
        .max_by_key(|frame| {
            (
                dimension(frame[0]) * dimension(frame[1]),
                u16::from_le_bytes([frame[6], frame[7]]),
            )
        })
        .ok_or("图标资源组为空。")?;
    let id = u16::from_le_bytes([frame[12], frame[13]]);
    let resource = unsafe { FindResourceW(Some(*module), PCWSTR(id as usize as _), RT_ICON) };
    let bytes = resource_bytes(&module, resource)?;
    let icon = unsafe {
        CreateIconFromResourceEx(
            bytes,
            true,
            0x0003_0000,
            dimension(frame[0]),
            dimension(frame[1]),
            IMAGE_FLAGS(0),
        )?
    };
    encode_icon(factory, icon)
}

use windows::Win32::Foundation::HRSRC;

struct IconGroup {
    remaining: u32,
    resource: HRSRC,
}

unsafe extern "system" fn find_icon_group(
    module: HMODULE,
    kind: PCWSTR,
    name: PCWSTR,
    user: isize,
) -> BOOL {
    let search = &mut *(user as *mut IconGroup);
    if search.remaining == 0 {
        search.resource = FindResourceW(Some(module), name, kind);
        return false.into();
    }
    search.remaining -= 1;
    true.into()
}

fn resource_bytes(module: &Owned<HMODULE>, resource: HRSRC) -> Result<&[u8]> {
    if resource.is_invalid() {
        return Err("找不到图标资源。".into());
    }
    unsafe {
        let size = SizeofResource(Some(**module), resource);
        let data = LockResource(LoadResource(Some(**module), resource)?);
        if size == 0 || data.is_null() {
            return Err("图标资源为空。".into());
        }
        Ok(std::slice::from_raw_parts(data.cast(), size as usize))
    }
}

fn shell_icon(factory: &IWICImagingFactory, path: &Path) -> Result<Vec<u8>> {
    let png = shell_png(factory, path)?;
    Ok(trim_saved_icon(factory, &png)?.unwrap_or(png))
}

fn shell_png(factory: &IWICImagingFactory, path: &Path) -> Result<Vec<u8>> {
    let path = wide(path);
    unsafe {
        if let Ok(item) =
            SHCreateItemFromParsingName::<_, _, IShellItem>(PCWSTR(path.as_ptr()), None)
        {
            if let Ok(images) = item.cast::<IShellItemImageFactory>() {
                for flags in [SIIGBF_BIGGERSIZEOK | SIIGBF_ICONONLY, SIIGBF_RESIZETOFIT] {
                    if let Ok(handle) = images.GetImage(SIZE { cx: 256, cy: 256 }, flags) {
                        let bitmap = factory.CreateBitmapFromHBITMAP(
                            handle,
                            Default::default(),
                            WICBitmapUsePremultipliedAlpha,
                        );
                        let _ = DeleteObject(handle.into());
                        if let Ok(bitmap) = bitmap {
                            if let Ok(png) = encode(factory, &bitmap.cast()?) {
                                return Ok(png);
                            }
                        }
                    }
                }
            }
        }
        let mut info = SHFILEINFOW::default();
        let found = SHGetFileInfoW(
            PCWSTR(path.as_ptr()),
            Default::default(),
            Some(&mut info),
            std::mem::size_of_val(&info) as u32,
            SHGFI_SYSICONINDEX,
        );
        if found != 0 {
            for size in [SHIL_JUMBO, SHIL_EXTRALARGE] {
                let list: windows::core::Result<IImageList> = SHGetImageList(size as i32);
                if let Ok(icon) =
                    list.and_then(|images| images.GetIcon(info.iIcon, ILD_TRANSPARENT.0))
                {
                    if let Ok(png) = encode_icon(factory, icon) {
                        return Ok(png);
                    }
                }
            }
        }
        let mut icon = HICON::default();
        let count = ExtractIconExW(PCWSTR(path.as_ptr()), 0, Some(&mut icon), None, 1);
        if count == 0 || icon.is_invalid() {
            return Err("Windows 未提供此目标的图标。".into());
        }
        encode_icon(factory, icon)
    }
}

fn encode_icon(factory: &IWICImagingFactory, icon: HICON) -> Result<Vec<u8>> {
    unsafe {
        let bitmap = factory.CreateBitmapFromHICON(icon);
        DestroyIcon(icon)?;
        encode(factory, &bitmap?.cast()?)
    }
}

fn area(source: &IWICBitmapSource) -> Result<u64> {
    let (mut width, mut height) = (0, 0);
    unsafe {
        source.GetSize(&mut width, &mut height)?;
    }
    Ok(u64::from(width) * u64::from(height))
}

fn encode(factory: &IWICImagingFactory, source: &IWICBitmapSource) -> Result<Vec<u8>> {
    unsafe {
        let (mut width, mut height) = (0, 0);
        source.GetSize(&mut width, &mut height)?;
        let mut source = source.clone();
        if let max @ 257.. = width.max(height) {
            width = (u64::from(width) * 256 / u64::from(max)).max(1) as u32;
            height = (u64::from(height) * 256 / u64::from(max)).max(1) as u32;
            let scaler = factory.CreateBitmapScaler()?;
            scaler.Initialize(&source, width, height, WICBitmapInterpolationModeFant)?;
            source = scaler.cast()?;
        }
        encode_rgba(
            width,
            height,
            &rgba_pixels(factory, &source, width, height)?,
        )
    }
}

fn rgba_pixels(
    factory: &IWICImagingFactory,
    source: &IWICBitmapSource,
    width: u32,
    height: u32,
) -> Result<Vec<u8>> {
    unsafe {
        let converter = factory.CreateFormatConverter()?;
        converter.Initialize(
            source,
            &GUID_WICPixelFormat32bppRGBA,
            WICBitmapDitherTypeNone,
            None::<&IWICPalette>,
            0.0,
            WICBitmapPaletteTypeCustom,
        )?;
        let mut pixels = vec![0; (width * height * 4) as usize];
        converter.CopyPixels(ptr::null(), width * 4, &mut pixels)?;
        Ok(pixels)
    }
}

type Pixel = [u8; 4];

fn color_close(a: Pixel, b: Pixel) -> bool {
    (a[3] <= 16 && b[3] <= 16) || a.iter().zip(b).all(|(&a, b)| a.abs_diff(b) <= 10)
}

fn pale_or_transparent(p: Pixel) -> bool {
    let lo = p[..3].iter().min().unwrap();
    let hi = p[..3].iter().max().unwrap();
    p[3] <= 16 || (hi - lo <= 16 && (*lo >= 165 || p[3] <= 96))
}

fn trim_shell_jumbo_frame(width: u32, height: u32, rgba: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    if width < 128 || width != height {
        return None;
    }
    let size = width as usize;
    let pixel = |x, y| -> Pixel {
        let at: usize = (y * size + x) * 4;
        rgba[at..at + 4].try_into().unwrap()
    };
    let crop = |inset: usize, background| {
        let matches = |p: Pixel| p[3] <= 16 || color_close(p, background);
        let (mut left, mut top, mut right, mut bottom) = (size, size, 0, 0);
        for y in inset..size - inset {
            for x in inset..size - inset {
                if !matches(pixel(x, y)) {
                    left = left.min(x);
                    top = top.min(y);
                    right = right.max(x + 1);
                    bottom = bottom.max(y + 1);
                }
            }
        }
        if left >= right || top >= bottom {
            return None;
        }
        let (w, h) = (right - left, bottom - top);
        if w.max(h) * 100 > size * 45 {
            return None;
        }
        let mut cropped = Vec::with_capacity(w * h * 4);
        for y in top..bottom {
            for x in left..right {
                let p = pixel(x, y);
                cropped.extend(if matches(p) { [0; 4] } else { p });
            }
        }
        Some((w as u32, h as u32, cropped))
    };

    // Transparent jumbo entries can have artwork flush with the top-left edge.
    if let Some(cropped) = crop(0, [0; 4]) {
        return Some(cropped);
    }
    let middle = size / 2;
    let outer = pixel(middle, 0);
    let ring_matches = |inset, color| {
        let last = size - 1 - inset;
        let mut matched = [0; 4];
        for i in inset..=last {
            for (count, p) in matched.iter_mut().zip([
                pixel(i, inset),
                pixel(i, last),
                pixel(inset, i),
                pixel(last, i),
            ]) {
                *count += usize::from(color_close(p, color));
            }
        }
        // Explorer anti-aliases the corners of its faint outline.
        matched
            .into_iter()
            .all(|count| count * 100 >= (last - inset + 1) * 95)
    };
    // Explorer may feather a two-pixel border inward across three translucent rings.
    for inset in 0..=6 {
        let background = pixel(middle, inset);
        if !pale_or_transparent(background) || !ring_matches(inset, background) {
            break;
        }
        // A solid light canvas needs a distinct border to qualify.
        let frame = inset > 0 && !color_close(outer, background);
        if frame || background[3] <= 96 {
            if let Some(cropped) = crop(inset, background) {
                return Some(cropped);
            }
        }
    }
    None
}

fn upscaled_square(factory: &IWICImagingFactory, w: u32, h: u32, rgba: &[u8]) -> Result<Vec<u8>> {
    const CONTENT: u32 = 220;
    const SIZE: u32 = 256;
    let largest = w.max(h);
    let width = (w * CONTENT / largest).max(1);
    let height = (h * CONTENT / largest).max(1);
    let scaled = unsafe {
        let bitmap =
            factory.CreateBitmapFromMemory(w, h, &GUID_WICPixelFormat32bppRGBA, w * 4, rgba)?;
        let premultiplied = factory.CreateFormatConverter()?;
        premultiplied.Initialize(
            &bitmap,
            &GUID_WICPixelFormat32bppPBGRA,
            WICBitmapDitherTypeNone,
            None::<&IWICPalette>,
            0.0,
            WICBitmapPaletteTypeCustom,
        )?;
        let scaler = factory.CreateBitmapScaler()?;
        scaler.Initialize(
            &premultiplied,
            width,
            height,
            WICBitmapInterpolationModeHighQualityCubic,
        )?;
        rgba_pixels(factory, &scaler.cast()?, width, height)?
    };
    let mut square = vec![0; (SIZE * SIZE * 4) as usize];
    let (x, y) = ((SIZE - width) / 2, (SIZE - height) / 2);
    for row in 0..height {
        let src = (row * width * 4) as usize;
        let dst = (((y + row) * SIZE + x) * 4) as usize;
        let len = (width * 4) as usize;
        square[dst..dst + len].copy_from_slice(&scaled[src..src + len]);
    }
    encode_rgba(SIZE, SIZE, &square)
}

fn trim_saved_icon(factory: &IWICImagingFactory, png: &[u8]) -> Result<Option<Vec<u8>>> {
    let mut decoder = png::Decoder::new(png);
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info()?;
    let (width, height) = (reader.info().width, reader.info().height);
    if width != height || !(128..=256).contains(&width) {
        return Ok(None);
    }
    let mut bytes = vec![0; reader.output_buffer_size()];
    let output = reader.next_frame(&mut bytes)?;
    let rgba = match output.color_type {
        png::ColorType::Rgba => bytes,
        png::ColorType::Rgb => bytes
            .chunks_exact(3)
            .flat_map(|c| [c[0], c[1], c[2], 255])
            .collect(),
        png::ColorType::GrayscaleAlpha => bytes
            .chunks_exact(2)
            .flat_map(|c| [c[0], c[0], c[0], c[1]])
            .collect(),
        png::ColorType::Grayscale => bytes.iter().flat_map(|&v| [v, v, v, 255]).collect(),
        png::ColorType::Indexed => return Ok(None),
    };
    trim_shell_jumbo_frame(width, height, &rgba)
        .map(|(w, h, rgba)| upscaled_square(factory, w, h, &rgba))
        .transpose()
}

fn repair_small_icon(
    factory: &IWICImagingFactory,
    saved: &[u8],
    target: &Path,
) -> Result<Option<Vec<u8>>> {
    let Some(fallback) = trim_saved_icon(factory, saved)? else {
        return Ok(None);
    };
    let Some(icon) = reextract_small_icon(factory, target)? else {
        return Ok(Some(fallback));
    };
    // A native 256px image can also have tiny artwork. Store a normalized
    // replacement so the next pass never treats the repaired cache as stale.
    Ok(Some(trim_saved_icon(factory, &icon)?.unwrap_or(icon)))
}

fn reextract_small_icon(factory: &IWICImagingFactory, target: &Path) -> Result<Option<Vec<u8>>> {
    if target.is_absolute() && !target.try_exists()? {
        return Ok(None);
    }
    if extension(target, "lnk") {
        if let Some(link) = load_link(target) {
            if let Some(resolved) = target_of_link(&link).filter(|path| path.is_absolute()) {
                if !resolved.try_exists()? {
                    return Ok(icon_of_link(&link, target)
                        .and_then(|(file, index)| native_icon(factory, &file, index).ok()));
                }
            }
        }
    }
    match extract_with_factory(factory, target).png {
        Ok(icon) => Ok(Some(icon)),
        Err(err) => {
            eprintln!("无法重新提取图标，使用已保存的图像：{err}");
            Ok(None)
        }
    }
}

fn encode_rgba(width: u32, height: u32, pixels: &[u8]) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut png = png::Encoder::new(&mut out, width, height);
    png.set_color(png::ColorType::Rgba);
    png.set_depth(png::BitDepth::Eight);
    let mut writer = png.write_header()?;
    writer.write_image_data(pixels)?;
    writer.finish()?;
    Ok(out)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn save_link(
        path: &Path,
        target: &Path,
        args: &str,
        dir: &Path,
        custom_icon: bool,
    ) -> Result<()> {
        let _apartment = ComApartment::initialize()?;
        unsafe {
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
            link.SetPath(PCWSTR(wide(target).as_ptr()))?;
            link.SetArguments(PCWSTR(wide(args).as_ptr()))?;
            link.SetWorkingDirectory(PCWSTR(wide(dir).as_ptr()))?;
            if custom_icon {
                let ico = Path::new(env!("CARGO_MANIFEST_DIR")).join("icons/icon.ico");
                link.SetIconLocation(PCWSTR(wide(ico).as_ptr()), 0)?;
            }
            link.cast::<IPersistFile>()?
                .Save(PCWSTR(wide(path).as_ptr()), true)?;
        }
        Ok(())
    }

    fn sample_png(pixel: impl Fn(usize, usize) -> Pixel) -> Result<Vec<u8>> {
        let mut pixels = Vec::with_capacity(256 * 256 * 4);
        for y in 0..256 {
            for x in 0..256 {
                pixels.extend(pixel(x, y));
            }
        }
        encode_rgba(256, 256, &pixels)
    }

    fn icon_bounds(png: &[u8]) -> Result<(u32, u32, usize, usize, usize, usize)> {
        let mut reader = png::Decoder::new(png).read_info()?;
        let mut buffer = vec![0; reader.output_buffer_size()];
        let output = reader.next_frame(&mut buffer)?;
        let (w, h) = (output.width as usize, output.height as usize);
        let (mut left, mut top, mut right, mut bottom) = (w, h, 0, 0);
        for (i, pixel) in buffer.chunks_exact(4).enumerate() {
            if pixel[3] > 16 {
                left = left.min(i % w);
                top = top.min(i / w);
                right = right.max(i % w + 1);
                bottom = bottom.max(i / w + 1);
            }
        }
        Ok((output.width, output.height, left, top, right, bottom))
    }

    fn test_factory() -> Result<(ComApartment, IWICImagingFactory)> {
        let apartment = ComApartment::initialize()?;
        let factory =
            unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)? };
        Ok((apartment, factory))
    }

    #[test]
    fn trims_framed_explorer_icons_and_transparent_corner_icons() -> Result<()> {
        let (_apartment, factory) = test_factory()?;
        for fill in [[255, 255, 255, 255], [255, 255, 255, 90], [0; 4]] {
            let framed = sample_png(|x, y| {
                if (104..152).contains(&x) && (104..152).contains(&y) {
                    [15, 70, 210, 255]
                } else if x == 0 || y == 0 || x == 255 || y == 255 {
                    [210, 210, 210, 55]
                } else {
                    fill
                }
            })?;
            let png = trim_saved_icon(&factory, &framed)?.expect("jumbo icon detected");
            assert_eq!(icon_bounds(&png)?, (256, 256, 18, 18, 238, 238));
        }
        let corner = sample_png(|x, y| {
            if x < 32 && y < 32 {
                [0, 80, 210, 255]
            } else {
                [0; 4]
            }
        })?;
        let png = trim_saved_icon(&factory, &corner)?.expect("corner icon detected");
        assert_eq!(icon_bounds(&png)?, (256, 256, 18, 18, 238, 238));
        Ok(())
    }

    #[test]
    fn trims_the_feathered_explorer_frame_measured_in_the_live_cache() -> Result<()> {
        let (_apartment, factory) = test_factory()?;
        let png = sample_png(|x, y| {
            let inset = x.min(y).min(255 - x).min(255 - y);
            let corner = x.min(255 - x) < 4 && y.min(255 - y) < 4;
            match (inset, corner) {
                (0..=4, true) => [0; 4],
                (0..=1, _) => [0, 0, 0, 38],
                (2..=4, _) => [255, 255, 255, [77, 51, 26][inset - 2]],
                _ if (86..170).contains(&x) && (86..170).contains(&y) => [20, 80, 190, 255],
                _ => [0; 4],
            }
        })?;
        let png = trim_saved_icon(&factory, &png)?.expect("feathered frame detected");
        assert_eq!(icon_bounds(&png)?, (256, 256, 18, 18, 238, 238));
        Ok(())
    }

    #[test]
    fn full_size_rounded_circular_and_shadowed_icons_keep_their_canvas() -> Result<()> {
        let (_apartment, factory) = test_factory()?;
        let rounded = sample_png(|x, y| {
            let corner = x.abs_diff(128).saturating_sub(87).pow(2)
                + y.abs_diff(128).saturating_sub(87).pow(2);
            if corner <= 20 * 20 {
                [16, 90, 190, 255]
            } else {
                [0; 4]
            }
        })?;
        let circle = sample_png(|x, y| {
            if x.abs_diff(128).pow(2) + y.abs_diff(128).pow(2) <= 108 * 108 {
                [24, 100, 180, 255]
            } else {
                [0; 4]
            }
        })?;
        let shadowed = sample_png(|x, y| {
            if (28..228).contains(&x) && (22..222).contains(&y) {
                [245, 245, 245, 255]
            } else if (20..236).contains(&x) && (22..239).contains(&y) {
                [0, 0, 0, 32]
            } else {
                [0; 4]
            }
        })?;
        let light_card = sample_png(|x, y| {
            if (104..152).contains(&x) && (104..152).contains(&y) {
                [35, 90, 190, 255]
            } else {
                [245, 245, 245, 255]
            }
        })?;
        for png in [rounded, circle, shadowed, light_card] {
            assert!(trim_saved_icon(&factory, &png)?.is_none());
        }
        Ok(())
    }

    #[test]
    fn blocking_repair_only_returns_a_replacement_for_automatic_tiny_icons() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let missing = dir.path().join("missing.exe");
        let tiny = sample_png(|x, y| {
            if x < 32 && y < 32 {
                [0, 80, 210, 255]
            } else {
                [0; 4]
            }
        })?;
        let normal = sample_png(|_, _| [20, 50, 200, 255])?;
        let repair_id = uuid::Uuid::new_v4();
        let files = [
            (repair_id, false, &tiny),
            (uuid::Uuid::new_v4(), true, &tiny),
            (uuid::Uuid::new_v4(), false, &normal),
        ];
        let mut jobs = Vec::new();
        for (id, custom, data) in files {
            let cache = dir.path().join(format!("{id}.png"));
            std::fs::write(&cache, data)?;
            jobs.push((id, custom, cache, missing.clone()));
        }
        let assets = std::sync::RwLock::new(());
        let repairs = repair_small_icons(jobs.clone(), &assets)?;
        assert_eq!(repairs.len(), 1);
        assert_eq!(repairs[0].0, repair_id);
        assert_eq!(icon_bounds(&repairs[0].1)?, (256, 256, 18, 18, 238, 238));
        for (id, _, data) in files {
            assert_eq!(&std::fs::read(dir.path().join(format!("{id}.png")))?, data);
        }

        let repaired_path = dir.path().join(format!("{repair_id}.png"));
        std::fs::write(&repaired_path, &repairs[0].1)?;
        let modified = std::fs::metadata(&repaired_path)?.modified()?;
        let second = repair_small_icons(jobs, &assets)?;
        assert!(second.is_empty());
        assert_eq!(std::fs::read(&repaired_path)?, repairs[0].1);
        assert_eq!(std::fs::metadata(&repaired_path)?.modified()?, modified);
        for (id, _, data) in files.into_iter().filter(|(id, _, _)| *id != repair_id) {
            assert_eq!(&std::fs::read(dir.path().join(format!("{id}.png")))?, data);
        }
        Ok(())
    }

    #[test]
    fn a_native_jumbo_image_that_still_looks_tiny_is_normalized_once() -> Result<()> {
        let (_apartment, factory) = test_factory()?;
        let dir = tempfile::tempdir()?;
        let target = dir.path().join("tiny.ico");
        let tiny = sample_png(|x, y| {
            if x < 32 && y < 32 {
                [0, 80, 210, 255]
            } else {
                [0; 4]
            }
        })?;
        // A single 256px PNG-backed ICO entry with intentionally tiny artwork.
        let mut ico = vec![0, 0, 1, 0, 1, 0, 0, 0, 0, 0, 1, 0, 32, 0];
        ico.extend_from_slice(&(tiny.len() as u32).to_le_bytes());
        ico.extend_from_slice(&22u32.to_le_bytes());
        ico.extend_from_slice(&tiny);
        std::fs::write(&target, ico)?;
        let native = native_icon(&factory, &target, 0)?;
        assert!(trim_saved_icon(&factory, &native)?.is_some());
        let repaired = repair_small_icon(&factory, &tiny, &target)?.unwrap();
        assert_eq!(icon_bounds(&repaired)?, (256, 256, 18, 18, 238, 238));
        assert!(repair_small_icon(&factory, &repaired, &target)?.is_none());
        Ok(())
    }

    #[test]
    fn native_icon_uses_the_largest_ico_and_honors_shortcut_custom_location() -> Result<()> {
        let (_apartment, factory) = test_factory()?;
        let dir = tempfile::tempdir()?;
        let ico = Path::new(env!("CARGO_MANIFEST_DIR")).join("icons/icon.ico");
        let exe = crate::launch::resolve_command("explorer.exe").expect("Windows Explorer");
        let native = native_icon(&factory, &exe, 0)?;
        assert!(icon_bounds(&native)?.0 > 0);
        let plain = dir.path().join("plain.lnk");
        save_link(&plain, &exe, "", dir.path(), false)?;
        assert_eq!(extract_with_factory(&factory, &plain).png?, native);
        let expected = native_icon(&factory, &ico, 0)?;
        assert_eq!(icon_bounds(&expected)?.0, 256);
        let shortcut = dir.path().join("custom.lnk");
        save_link(&shortcut, &exe, "", dir.path(), true)?;
        assert_eq!(extract_with_factory(&factory, &shortcut).png?, expected);
        Ok(())
    }

    #[test]
    fn display_icon_paths_preserve_embedded_commas_and_strip_resource_indices() {
        for (value, expected) in [
            (r#""D:\App\foo.exe",0"#, r"D:\App\foo.exe"),
            (r"D:\My, App\foo.exe, -123", r"D:\My, App\foo.exe"),
            (r#""D:\My, App\foo.exe""#, r"D:\My, App\foo.exe"),
        ] {
            assert_eq!(registry_path(value).as_deref(), Some(Path::new(expected)));
        }
    }

    #[test]
    fn discovery_prefers_executables_and_keeps_unmatched_shell_apps() {
        let entries = [
            (" Writer ", r"shell:AppsFolder\writer"),
            ("Writer", r"D:\Apps\Writer.exe"),
            ("editor", r"d:/apps/WRITER.EXE"),
            ("Editor", r"shell:AppsFolder\editor"),
            ("WRITER", r"C:\Old\writer.exe"),
            ("Viewer", r"C:\Old\writer.exe"),
            ("Store", r"shell:AppsFolder\store"),
        ];
        let apps = deduplicate_apps(
            entries
                .map(|(name, target)| LocalApp {
                    name: name.into(),
                    target: target.into(),
                    ..Default::default()
                })
                .into(),
        );
        assert_eq!(
            apps.iter()
                .map(|app| (app.name.as_str(), app.target.as_str()))
                .collect::<Vec<_>>(),
            [entries[6], entries[4], entries[1]]
        );
    }

    #[test]
    fn discovery_filters_maintenance_names_and_executables() {
        for value in [
            "Unins000.exe",
            "Uninstall Tools",
            "软件卸载",
            "MsiExec.EXE",
            "Tool Updater",
            "Setup.exe",
            "cmd.exe",
        ] {
            assert!(maintenance_name(value), "{value}");
        }
        let apps = deduplicate_apps(vec![
            LocalApp {
                name: "Editor".into(),
                target: r"D:\Editor\UNINS000.exe".into(),
                ..Default::default()
            },
            LocalApp {
                name: "卸载编辑器".into(),
                target: r"D:\Editor\Editor.exe".into(),
                ..Default::default()
            },
        ]);
        assert!(apps.is_empty());
    }

    #[test]
    fn stock_recycle_icons_decode_for_both_states() -> Result<()> {
        let worker = Worker::start()?;
        let icons = tauri::async_runtime::block_on(worker.recycle_icons())?;
        for icon in icons {
            let reader = png::Decoder::new(icon.as_slice()).read_info()?;
            assert!(reader.info().width > 0 && reader.info().height > 0);
        }
        Ok(())
    }

    #[test]
    fn recycle_state_query_runs_on_the_shell_worker() -> Result<()> {
        let worker = Worker::start()?;
        tauri::async_runtime::block_on(worker.bin_has_items())?;
        Ok(())
    }

    #[test]
    fn discovery_keeps_script_and_host_launch_metadata() -> Result<()> {
        let _apartment = ComApartment::initialize()?;
        let root = tempfile::tempdir()?;
        let dir = root.path();
        for file in [
            "task.ps1",
            "task.bat",
            "task.cmd",
            "task.vbs",
            "cmd.exe",
            "notes.txt",
        ] {
            let target = dir.join(file);
            std::fs::write(&target, [])?;
            save_link(
                &dir.join(format!("Launch {file}.lnk")),
                &target,
                "  /c  task  ",
                dir,
                false,
            )?;
        }
        save_link(
            &dir.join("Tool Helper.lnk"),
            &dir.join("cmd.exe"),
            "/c help",
            dir,
            false,
        )?;
        let folder = dir.join("folder.exe");
        std::fs::create_dir(&folder)?;
        save_link(&dir.join("Folder.lnk"), &folder, "", dir, false)?;
        let mut apps = Vec::new();
        collect_shortcuts(dir, 0, &mut apps);
        let apps = deduplicate_apps(apps);
        assert_eq!(apps.len(), 5);
        for app in apps {
            let file = app.name.strip_prefix("Launch ").unwrap();
            assert_ne!(file, "notes.txt");
            assert_eq!(
                std::fs::canonicalize(app.target)?,
                dir.join(file).canonicalize()?
            );
            assert_eq!(app.args.as_deref(), Some("/c  task"));
            assert_eq!(
                std::fs::canonicalize(app.working_dir.unwrap())?,
                dir.canonicalize()?
            );
            assert_eq!(
                PathBuf::from(app.icon_source.unwrap()),
                dir.join(format!("{}.lnk", app.name))
            );
        }
        Ok(())
    }

    #[test]
    fn discovery_falls_back_to_link_without_stale_launch_metadata() -> Result<()> {
        let _apartment = ComApartment::initialize()?;
        let root = tempfile::tempdir()?;
        let dir = root.path();
        let link = dir.join("Virtual.lnk");
        save_link(&link, &dir.join("missing.exe"), "--profile", dir, true)?;
        let mut apps = Vec::new();
        collect_shortcuts(dir, 0, &mut apps);
        assert_eq!(apps.len(), 1);
        let app = &apps[0];
        assert_eq!(Path::new(&app.target), link);
        assert_eq!(app.icon_source.as_ref(), Some(&app.target));
        assert!(app.args.is_none() && app.working_dir.is_none());
        Ok(())
    }

    #[test]
    fn discovery_keeps_same_name_instances_and_prefers_richer_duplicates() {
        let entry = |args: &str| LocalApp {
            name: "Player".into(),
            target: "C:/Apps/Player.exe".into(),
            args: (!args.is_empty()).then(|| args.into()),
            ..Default::default()
        };
        let apps = deduplicate_apps(vec![
            entry(""),
            entry("--vm 1"),
            entry("--vm 2"),
            LocalApp {
                target: r"c:\apps\PLAYER.exe".into(),
                icon_source: Some("Player.lnk".into()),
                working_dir: Some("C:/Apps".into()),
                ..entry("--vm  1")
            },
        ]);
        assert_eq!(apps.len(), 3);
        assert!(apps.iter().any(|app| app.args.is_none()));
        assert!(apps.iter().any(|app| app.args.as_deref() == Some("--vm 2")));
        assert!(apps
            .iter()
            .any(|app| app.icon_source.is_some() && app.working_dir.is_some()));
    }

    #[test]
    fn discovery_resolves_portable_links_after_shell_enumeration() -> Result<()> {
        let root = tempfile::tempdir()?;
        let portable = root.path().join("portable");
        std::fs::create_dir(&portable)?;
        let target = root.path().join("RayDockLinkTarget.exe");
        std::fs::write(&target, [])?;
        {
            let _apartment = ComApartment::initialize()?;
            let file = wide(portable.join("RayDockLinkTest.lnk"));
            let path = wide(&target);
            unsafe {
                let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
                link.SetPath(PCWSTR(path.as_ptr()))?;
                link.cast::<IPersistFile>()?
                    .Save(PCWSTR(file.as_ptr()), true)?;
            }
        }
        let apps = installed_apps(&[portable])?;
        let expected = std::fs::canonicalize(&target)?;
        assert!(apps.iter().any(|app| {
            app.name == "RayDockLinkTest"
                && std::fs::canonicalize(&app.target).ok().as_deref() == Some(expected.as_path())
        }));
        Ok(())
    }

    #[test]
    fn apps_folder_returns_sorted_unique_launch_targets() -> Result<()> {
        let apps = installed_apps(&[])?;
        assert!(!apps.is_empty());
        let mut seen = std::collections::HashSet::new();
        for app in &apps {
            assert!(!app.name.trim().is_empty());
            let args = app.args.as_deref().unwrap_or_default();
            assert!(seen.insert(crate::config::target_key(&app.target, args)));
            crate::launch::validate(
                &app.target,
                app.working_dir.as_deref().unwrap_or_default(),
                args,
            )?;
        }
        assert!(apps
            .windows(2)
            .all(|pair| pair[0].name.to_lowercase() <= pair[1].name.to_lowercase()));
        Ok(())
    }

    #[test]
    fn portable_scanner_finds_gui_apps_and_filters_cui_and_auxiliary_tools() -> Result<()> {
        fn fake_pe(subsystem: u16, dll: bool) -> Vec<u8> {
            let mut bytes = vec![0u8; 256];
            bytes[0..2].copy_from_slice(b"MZ");
            bytes[60..64].copy_from_slice(&128u32.to_le_bytes());
            bytes[128..132].copy_from_slice(b"PE\0\0");
            let chars: u16 = if dll { 0x2002 } else { 0x0002 };
            bytes[128 + 22..128 + 24].copy_from_slice(&chars.to_le_bytes());
            bytes[128 + 24..128 + 26].copy_from_slice(&0x020bu16.to_le_bytes());
            bytes[128 + 24 + 68..128 + 24 + 70].copy_from_slice(&subsystem.to_le_bytes());
            bytes
        }
        let root = tempfile::tempdir()?;
        let write_pe = |rel: &str, subsystem: u16, dll: bool| -> Result<PathBuf> {
            let p = root.path().join(rel);
            std::fs::create_dir_all(p.parent().unwrap())?;
            std::fs::write(&p, fake_pe(subsystem, dll))?;
            Ok(p)
        };
        let tg = write_pe(r"Telegram Desktop\Telegram.exe", 2, false)?;
        let _unins = write_pe(r"Telegram Desktop\unins000.exe", 2, false)?;
        let _updater = write_pe(r"Telegram Desktop\Updater.exe", 2, false)?;
        let _cui = write_pe(r"Telegram Desktop\cli_tool.exe", 3, false)?;
        let _dll = write_pe(r"Telegram Desktop\fake.exe", 2, true)?;
        let weixin = write_pe(r"WeChat\Weixin\Weixin.exe", 2, false)?;
        let wemeet = write_pe(r"WeMeet\WeMeetApp.exe", 2, false)?;
        let _nested = write_pe(r"WeMeet\3.43.2.406\ExtraGui.exe", 2, false)?;
        let direct = write_pe("DirectTool.exe", 2, false)?;

        assert!(is_gui_executable(&tg));
        assert!(!is_gui_executable(
            &root.path().join(r"Telegram Desktop\cli_tool.exe")
        ));
        assert!(!is_gui_executable(
            &root.path().join(r"Telegram Desktop\fake.exe")
        ));

        let mut apps = Vec::new();
        collect_portable_root(root.path(), &mut apps);
        let apps = deduplicate_apps(apps);
        let targets: Vec<&str> = apps.iter().map(|a| a.target.as_str()).collect();
        assert_eq!(
            targets,
            vec![
                direct.to_string_lossy().as_ref(),
                tg.to_string_lossy().as_ref(),
                weixin.to_string_lossy().as_ref(),
                wemeet.to_string_lossy().as_ref(),
            ]
        );
        Ok(())
    }

    #[test]
    fn extracts_real_shell_and_command_icons_without_launching() -> Result<()> {
        for target in [
            "shell:::{20D04FE0-3AEA-1069-A2D8-08002B30309D}",
            "explorer.exe",
            "ms-settings:",
        ] {
            let bytes = extract(Path::new(target))?.png?;
            let reader = png::Decoder::new(bytes.as_slice()).read_info()?;
            assert_eq!(reader.info().color_type, png::ColorType::Rgba);
        }
        Ok(())
    }

    #[test]
    fn com_worker_imports_the_largest_ico_frame_as_png() -> Result<()> {
        let worker = Worker::start()?;
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("icons/icon.ico");
        let bytes = tauri::async_runtime::block_on(worker.import(path, None))?;
        let decoder = png::Decoder::new(bytes.as_slice());
        let reader = decoder.read_info()?;
        assert_eq!((reader.info().width, reader.info().height), (256, 256));
        assert_eq!(reader.info().color_type, png::ColorType::Rgba);
        Ok(())
    }
}
