use crate::{
    backup::{self, BackupSummary, StagedBackup},
    config::{
        self, Config, Item, Result, SettingsTheme, SettingsUpdate, SettingsWindowState, Shortcut,
    },
    dock_menu::{self as menus, Action},
    fonts::{self, CustomFont},
    group_drawer,
    icon_extract::{IconPixels, Worker},
    icon_library, launch, settings_window, tray,
    win32::{autohide, dock_hit::DockHitTest, menu_owner, positioning, webview::StartupArguments},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{
        atomic::{
            AtomicBool, AtomicU32,
            Ordering::{Acquire, Relaxed, Release},
        },
        Mutex as StdMutex, OnceLock, RwLock,
    },
    time::{Duration, Instant},
};
use tauri::{
    async_runtime::{channel, Mutex, Sender},
    ipc::Channel,
    AppHandle, Emitter, Manager, State as Managed, WebviewWindow, WindowEvent,
};
use uuid::Uuid;
use windows::Win32::{
    Foundation::{HWND, POINT},
    UI::WindowsAndMessaging::{GetCursorPos, LoadCursorW, SetCursor, IDC_ARROW},
};

#[derive(Default)]
pub struct Interaction {
    pub(crate) menu: AtomicBool,
    pub(crate) reordering: AtomicBool,
    pub(crate) dropping: AtomicBool,
    pub moving: AtomicBool,
    pub position_dirty: AtomicBool,
}

impl Interaction {
    fn begin_menu(&self) -> bool {
        !self.moving.load(Acquire) && !self.menu.swap(true, std::sync::atomic::Ordering::AcqRel)
    }

    pub fn active(&self) -> bool {
        self.menu.load(Relaxed) || self.reordering.load(Relaxed) || self.dropping.load(Relaxed)
    }

    pub fn allows_drawer_hover(&self, external: bool) -> bool {
        self.dropping.load(Relaxed) == external
            && !self.menu.load(Relaxed)
            && !self.reordering.load(Relaxed)
            && !self.moving.load(Acquire)
    }
}

struct InteractionGuard<'a>(&'a AtomicBool);
impl Drop for InteractionGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, Release);
    }
}

enum ConfigWrite<'a> {
    Save,
    Reload,
    Restore(backup::RestoreMarker<'a>),
}

pub struct State {
    dir: PathBuf,
    pub(crate) snapshot: RwLock<Snapshot>,
    changes: Mutex<()>,
    assets: RwLock<()>,
    close: Mutex<()>,
    clients: StdMutex<HashMap<String, FlushClient>>,
    flush_request: AtomicU32,
    bounds: StdMutex<WindowBounds>,
    worker: Worker,
    recycle_icons: OnceLock<[Vec<u8>; 2]>,
    recycle_sync: Mutex<()>,
    image_paths: RwLock<HashSet<PathBuf>>,
    library_root: RwLock<Option<(PathBuf, PathBuf)>>,
    view: RwLock<SettingsView>,
    pub reveal: AtomicBool,
    pub interaction: Interaction,
    pub(crate) dock_hit: StdMutex<DockHitTest>,
}

struct FlushClient {
    channel: Channel<Option<u32>>,
    ack: Option<(u32, Sender<Reply<()>>)>,
}

impl FlushClient {
    fn take_ack(&mut self, request: u32) -> Option<Sender<Reply<()>>> {
        if self.ack.as_ref()?.0 != request {
            return None;
        }
        self.ack.take().map(|(_, ack)| ack)
    }
}

struct WindowBounds {
    latest: Option<SettingsWindowState>,
    dirty: bool,
    deadline: Option<Instant>,
}

impl State {
    fn load() -> Result<Self> {
        let dir = config::data_dir()?;
        backup::recover_incomplete(&dir)?;
        let config = Config::load(&dir)?;
        let custom_fonts = fonts::scan(&dir)?;
        Ok(Self {
            dir,
            bounds: StdMutex::new(WindowBounds {
                latest: config.settings_window,
                dirty: false,
                deadline: None,
            }),
            close: Mutex::new(()),
            clients: StdMutex::default(),
            flush_request: AtomicU32::new(0),
            snapshot: RwLock::new(Snapshot {
                config,
                revision: 0,
                asset_revision: 0,
                custom_fonts,
            }),
            changes: Mutex::new(()),
            assets: RwLock::new(()),
            worker: Worker::start()?,
            recycle_icons: OnceLock::new(),
            recycle_sync: Mutex::new(()),
            image_paths: RwLock::new(HashSet::new()),
            library_root: RwLock::new(None),
            view: RwLock::new(SettingsView::Preferences {
                tab: PreferencesTab::Behavior,
            }),
            reveal: AtomicBool::new(false),
            interaction: Interaction::default(),
            dock_hit: StdMutex::default(),
        })
    }

    pub(crate) fn current(&self) -> Config {
        self.snapshot
            .read()
            .expect("configuration lock")
            .config
            .clone()
    }

    fn commit(&self, app: &AppHandle, config: Config) -> Result<u64> {
        self.apply_config(app, config, ConfigWrite::Save)
    }

    fn apply_config(&self, app: &AppHandle, config: Config, write: ConfigWrite<'_>) -> Result<u64> {
        let restoring = matches!(write, ConfigWrite::Restore(_));
        let custom_fonts = fonts::scan(&self.dir)?;
        let previous = self.current().settings;
        let autostart = restoring || config.settings.autostart != previous.autostart;
        let theme = config.settings.settings_theme;
        let undo = autostart
            .then(|| set_autostart(config.settings.autostart))
            .transpose()?;
        let result = match write {
            ConfigWrite::Save => config.save(&self.dir),
            ConfigWrite::Reload => Ok(()),
            ConfigWrite::Restore(marker) => marker.commit(),
        };
        if let Err(err) = result {
            if let Some(undo) = undo {
                if let Err(rollback) = undo() {
                    report(app, format!("无法恢复随 Windows 启动设置：{rollback}"));
                }
            }
            return Err(err);
        }
        if restoring {
            let mut bounds = self.bounds.lock().expect("window bounds");
            *bounds = WindowBounds {
                latest: config.settings_window,
                dirty: false,
                deadline: None,
            };
        }
        let removed_group = group_drawer::active(app).filter(|id| config.group(*id).is_err());
        let revision = {
            let mut snapshot = self.snapshot.write().expect("configuration lock");
            snapshot.config = config;
            snapshot.custom_fonts = custom_fonts;
            snapshot.revision += 1;
            if restoring {
                snapshot.asset_revision = snapshot.revision;
            }
            snapshot.revision
        };
        if let Some(id) = removed_group {
            if let Err(err) = group_drawer::removed(app, id) {
                report(app, err.to_string());
            }
        }
        if restoring && removed_group.is_none() {
            if let Err(err) = group_drawer::dismiss(app) {
                report(app, err.to_string());
            }
        }
        if theme != previous.settings_theme {
            if let Err(err) = sync_settings_background(app, theme) {
                report(app, err.to_string());
            }
        }
        if let Err(err) = app.emit("dock-config", ()) {
            report(app, format!("无法刷新 Dock：{err}"));
        }
        Ok(revision)
    }

    fn icon_file(&self, id: Uuid) -> PathBuf {
        self.dir.join("icons").join(format!("{id}.png"))
    }

    async fn recycle_icon(&self, full: bool) -> Result<&[u8]> {
        if self.recycle_icons.get().is_none() {
            let pair = self.worker.recycle_icons().await?;
            self.recycle_icons.get_or_init(|| pair);
        }
        Ok(&self.recycle_icons.get().expect("initialized stock icons")[usize::from(full)])
    }

    fn image_path(&self, path: &Path) -> Result<PathBuf> {
        if let Ok(relative) = path.strip_prefix("library") {
            let root = self
                .snapshot
                .read()
                .expect("configuration lock")
                .config
                .settings
                .library_path
                .clone();
            if root.as_os_str().is_empty() {
                return icon_library::resolve(&root, relative);
            }
            let cached = self
                .library_root
                .read()
                .expect("library root cache")
                .as_ref()
                .filter(|(raw, _)| *raw == root)
                .map(|(_, canonical)| canonical.clone());
            let canonical = match cached {
                Some(canonical) => canonical,
                None => {
                    let canonical = root.canonicalize()?;
                    *self.library_root.write().expect("library root cache") =
                        Some((root, canonical.clone()));
                    canonical
                }
            };
            return icon_library::resolve_under(&canonical, relative);
        }
        if self.image_paths.read().expect("image paths").contains(path) {
            return Ok(path.to_owned());
        }
        Err("请通过图标库选择图片。".into())
    }
}

#[derive(Clone, Copy, Serialize)]
#[serde(tag = "page", rename_all = "snake_case")]
enum SettingsView {
    Preferences { tab: PreferencesTab },
    Editor { id: Option<Uuid>, relocate: bool },
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "lowercase")]
enum PreferencesTab {
    Behavior,
    Appearance,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Snapshot {
    pub config: Config,
    custom_fonts: Vec<CustomFont>,
    asset_revision: u64,
    pub(crate) revision: u64,
}

type Reply<T> = std::result::Result<T, String>;

fn reply<T>(result: Result<T>) -> Reply<T> {
    result.map_err(|err| err.to_string())
}

pub fn report(app: &AppHandle, message: String) {
    eprintln!("{message}");
    if let Err(err) = app.emit("dock-error", message) {
        eprintln!("Could not display the error: {err}");
    }
}

fn sync_settings_background(app: &AppHandle, theme: SettingsTheme) -> Result<()> {
    use tauri::window::Color;
    let window = app
        .get_webview_window("settings")
        .expect("configured settings window");
    let dark = match theme {
        SettingsTheme::Light => false,
        SettingsTheme::Dark => true,
        SettingsTheme::System => window.theme()? == tauri::Theme::Dark,
    };
    let color = if dark {
        Color(28, 28, 30, 255)
    } else {
        Color(242, 242, 247, 255)
    };
    window.set_background_color(Some(color))?;
    Ok(())
}

fn open_settings(app: &AppHandle, view: SettingsView) -> Result<()> {
    let handle = app.clone();
    app.run_on_main_thread(move || {
        if let Err(err) = show_settings(&handle, view) {
            report(&handle, err.to_string());
        }
    })?;
    Ok(())
}

fn show_settings(app: &AppHandle, view: SettingsView) -> Result<()> {
    group_drawer::dismiss(app)?;
    let state = app.state::<State>();
    let window = app
        .get_webview_window("settings")
        .expect("configured settings window");
    *state.view.write().expect("settings view lock") = view;
    window.emit("settings-view", view)?;
    let hidden = !window.is_visible()?;
    if window.is_minimized()? {
        window.unminimize()?;
    }
    if hidden {
        let saved = {
            let mut bounds = state.bounds.lock().expect("window bounds");
            if !bounds.dirty {
                bounds.latest = Config::read_saved(&state.dir)?.settings_window;
            }
            bounds.latest
        };
        let bounds = settings_window::restore(&window, saved)?;
        window.show()?;
        track_bounds(app, HWND(window.hwnd()?.0))?;
        if bounds.maximized {
            window.maximize()?;
        }
    }
    window.set_focus()?;
    Ok(())
}

fn track_bounds(app: &AppHandle, hwnd: HWND) -> Result<()> {
    let state = app.state::<State>();
    let mut bounds = state.bounds.lock().expect("window bounds");
    let next = settings_window::capture(app, hwnd, bounds.latest)?;
    if bounds.latest != next {
        bounds.latest = next;
        bounds.dirty = true;
        let deadline = Instant::now() + Duration::from_millis(180);
        if bounds.deadline.replace(deadline).is_none() {
            let app = app.clone();
            tauri::async_runtime::spawn_blocking(move || {
                let state = app.state::<State>();
                loop {
                    let deadline = state.bounds.lock().expect("window bounds").deadline;
                    let Some(deadline) = deadline else { break };
                    if deadline > Instant::now() {
                        std::thread::sleep(deadline.saturating_duration_since(Instant::now()));
                        continue;
                    }
                    let _guard = state.changes.blocking_lock();
                    if let Err(err) = flush_bounds(&state, false) {
                        report(&app, err.to_string());
                        break;
                    }
                }
            });
        }
    }
    Ok(())
}

// All config writers take changes first. Geometry does not invalidate either UI.
fn flush_bounds(state: &State, immediate: bool) -> Result<()> {
    let mut bounds = state.bounds.lock().expect("window bounds");
    if !immediate && bounds.deadline.is_none_or(|time| time > Instant::now()) {
        return Ok(());
    }
    bounds.deadline = None;
    if bounds.dirty {
        let mut config = Config::read_saved(&state.dir)?;
        config.settings_window = bounds.latest;
        config.save(&state.dir)?;
        state
            .snapshot
            .write()
            .expect("configuration lock")
            .config
            .settings_window = bounds.latest;
        bounds.dirty = false;
    }
    Ok(())
}

#[tauri::command]
async fn register_flush(
    window: WebviewWindow,
    state: Managed<'_, State>,
    channel: Channel<Option<u32>>,
) -> Reply<()> {
    // Reloading a renderer drops its previous acknowledgement and wakes any waiter.
    state
        .clients
        .lock()
        .expect("flush clients")
        .remove(window.label());
    let _close = state.close.lock().await;
    state
        .clients
        .lock()
        .expect("flush clients")
        .insert(window.label().into(), FlushClient { channel, ack: None });
    Ok(())
}

#[tauri::command]
fn finish_flush(
    window: WebviewWindow,
    state: Managed<'_, State>,
    request: u32,
    error: Option<String>,
) {
    if let Some(ack) = state
        .clients
        .lock()
        .expect("flush clients")
        .get_mut(window.label())
        .and_then(|client| client.take_ack(request))
    {
        let _ = ack.try_send(error.map_or(Ok(()), Err));
    }
}

async fn drain_webview(state: &State, label: &str) -> Result<()> {
    let request = state.flush_request.fetch_add(1, Relaxed);
    let (send, mut receive) = channel(1);
    {
        let mut clients = state.clients.lock().expect("flush clients");
        // Registration precedes rendering. A webview still starting has no edits.
        let Some(client) = clients.get_mut(label) else {
            return Ok(());
        };
        client.channel.send(Some(request))?;
        client.ack = Some((request, send));
    }
    match tokio::time::timeout(Duration::from_secs(2), receive.recv()).await {
        Ok(reply) => reply.ok_or("窗口在保存完成前已重新加载。")??,
        Err(_) => {
            if let Some(client) = state.clients.lock().expect("flush clients").get_mut(label) {
                client.take_ack(request);
            }
            return Err("等待窗口保存超时，请重试关闭。".into());
        }
    }
    Ok(())
}

fn close_flush(exit: bool, label: &str, result: Result<()>) -> Result<()> {
    if !exit {
        return result;
    }
    if let Err(err) = result {
        eprintln!("退出时无法保存 {label}：{err}");
    }
    Ok(())
}

pub fn request_close(app: &AppHandle, exit: bool) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let state = app.state::<State>();
        let _close = state.close.lock().await;
        let settings = app.get_webview_window("settings");
        if !exit && settings.is_none() {
            return;
        }
        let result: Result<()> = async {
            for label in ["settings", "dock", "group-drawer"] {
                if exit || label == "settings" {
                    close_flush(exit, label, drain_webview(&state, label).await)?;
                }
            }
            let _guard = state.changes.lock().await;
            let (send, mut receive) = channel(1);
            let handle = app.clone();
            app.run_on_main_thread(move || {
                let result: Result<()> = (|| {
                    if let Some(window) = settings {
                        let save_bounds = || -> Result<()> {
                            track_bounds(&handle, HWND(window.hwnd()?.0))?;
                            flush_bounds(&handle.state::<State>(), true)
                        };
                        close_flush(exit, "settings bounds", save_bounds())?;
                        if !exit {
                            window.hide()?;
                        }
                    }
                    if exit {
                        // Wry exits after the last Destroyed event, after WebView2 teardown.
                        for (_, webview) in handle.webview_windows() {
                            webview.destroy()?;
                        }
                    }
                    Ok(())
                })();
                let _ = send.try_send(result);
            })?;
            receive.recv().await.ok_or("窗口已关闭。")?
        }
        .await;
        if !exit || result.is_err() {
            for (label, client) in state.clients.lock().expect("flush clients").iter() {
                if exit || label == "settings" {
                    if let Err(err) = client.channel.send(None) {
                        report(&app, err.to_string());
                    }
                }
            }
        }
        if let Err(err) = result {
            report(&app, err.to_string());
        }
    });
}

pub fn show_preferences(app: &AppHandle) -> Result<()> {
    open_settings(
        app,
        SettingsView::Preferences {
            tab: PreferencesTab::Behavior,
        },
    )
}

#[tauri::command]
fn snapshot(state: Managed<'_, State>) -> Snapshot {
    state.snapshot.read().expect("configuration lock").clone()
}

#[tauri::command]
fn settings_view(state: Managed<'_, State>) -> SettingsView {
    *state.view.read().expect("settings view lock")
}

#[tauri::command]
fn monitors() -> Reply<Vec<positioning::Monitor>> {
    reply(positioning::monitors())
}

#[tauri::command]
fn launch_item(app: AppHandle, state: Managed<'_, State>, id: Uuid) -> Reply<()> {
    let shortcut = reply(
        state
            .snapshot
            .read()
            .expect("configuration lock")
            .config
            .shortcut(id)
            .cloned(),
    )?;
    tauri::async_runtime::spawn_blocking(move || {
        if let Err(err) = launch::launch(&shortcut) {
            report(&app, err.to_string());
        }
    });
    Ok(())
}

#[tauri::command]
fn show_editor(app: AppHandle, id: Option<Uuid>) -> Reply<()> {
    reply(open_settings(
        &app,
        SettingsView::Editor {
            id,
            relocate: false,
        },
    ))
}

#[tauri::command]
async fn drag_dock(app: AppHandle, state: Managed<'_, State>, window: WebviewWindow) -> Reply<()> {
    reply(move_dock(&app, &state, window).await)
}

async fn move_dock(app: &AppHandle, state: &State, window: WebviewWindow) -> Result<()> {
    if state.interaction.menu.load(Acquire) {
        return Ok(());
    }
    let _changes = state.changes.lock().await;
    let config = Config::read_saved(&state.dir)?;
    if config.settings.position_locked {
        return Ok(());
    }
    state.interaction.moving.store(true, Release);
    let _moving = InteractionGuard(&state.interaction.moving);
    let (send, mut receive) = channel(1);
    let settings = config.settings.clone();
    app.run_on_main_thread(move || {
        let result = (|| {
            if window.state::<State>().interaction.menu.load(Acquire) {
                return Ok(None);
            }
            group_drawer::update_dock(window.app_handle(), None)?;
            positioning::drag_window(HWND(window.hwnd()?.0), &settings)
        })();
        let _ = send.try_send(result);
    })?;
    let result = receive.recv().await.ok_or("Dock 拖动已结束。")?;
    state.interaction.position_dirty.store(true, Relaxed);
    if let Some(position) = result? {
        let mut config = Config::read_saved(&state.dir)?;
        if config.settings.position_locked {
            return Ok(());
        }
        config.settings.custom_pos = Some(position);
        state.commit(app, config)?;
    }
    Ok(())
}

fn item_icons(config: &Config, id: Uuid) -> Vec<Uuid> {
    match config.group(id) {
        Ok(group) => group
            .icon
            .into_iter()
            .chain(group.children.iter().map(Item::id))
            .collect(),
        Err(_) => vec![id],
    }
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum GroupEdit {
    Name {
        value: String,
    },
    Shape {
        value: Option<config::IconShape>,
    },
    Icon {
        path: Option<PathBuf>,
        pixels: Option<IconPixels>,
    },
}

#[tauri::command]
async fn edit_group(
    app: AppHandle,
    state: Managed<'_, State>,
    id: Uuid,
    edit: GroupEdit,
) -> Reply<Snapshot> {
    let _guard = state.changes.lock().await;
    let mut config = reply(Config::read_saved(&state.dir))?;
    let group = reply(config.group_mut(id))?;
    match edit {
        GroupEdit::Name { value } => {
            if value.trim().is_empty() {
                return Err("请输入分组名称。".into());
            }
            group.name = value.trim().to_string();
        }
        GroupEdit::Shape { value } => group.icon_shape = value,
        GroupEdit::Icon { path, pixels } => {
            let old = group.icon;
            if let Some(path) = path {
                let bytes = reply(
                    state
                        .worker
                        .import(reply(state.image_path(&path))?, pixels)
                        .await,
                )?;
                let key = Uuid::new_v4();
                group.icon = Some(key);
                reply(commit_with_icon(&app, &state, config, key, Some(&bytes)))?;
            } else {
                group.icon = None;
                reply(state.commit(&app, config))?;
            }
            if let Some(key) = old {
                if let Err(err) = fs::remove_file(state.icon_file(key)).or_else(ignore_missing) {
                    report(&app, err.to_string());
                }
            }
            return Ok(state.snapshot.read().expect("configuration lock").clone());
        }
    }
    reply(state.commit(&app, config))?;
    Ok(state.snapshot.read().expect("configuration lock").clone())
}

#[tauri::command]
async fn move_shortcut(
    window: WebviewWindow,
    source_group: Option<Uuid>,
    app: AppHandle,
    state: Managed<'_, State>,
    id: Uuid,
    group_id: Option<Uuid>,
    before: Option<Uuid>,
) -> Reply<Snapshot> {
    let _guard = state.changes.lock().await;
    let mut config = reply(Config::read_saved(&state.dir))?;
    if window.label() != "settings" {
        if (window.label() == "group-drawer") != source_group.is_some() {
            return Err("拖动的项目已更改。".into());
        }
        reply(config.move_dragged_shortcut(id, source_group, group_id, before))?;
    } else {
        reply(config.move_shortcut(id, group_id, before))?;
    }
    reply(state.commit(&app, config))?;
    Ok(state.snapshot.read().expect("configuration lock").clone())
}

#[tauri::command]
async fn pick_group_files(app: AppHandle, window: WebviewWindow, group_id: Uuid) -> Reply<()> {
    let drawer = app.state::<group_drawer::Drawer>();
    let in_drawer = window.label() == "group-drawer";
    if in_drawer {
        drawer.picking.store(true, Release);
    }
    let files = rfd::AsyncFileDialog::new()
        .set_parent(&window)
        .pick_files()
        .await;
    if in_drawer {
        drawer.picking.store(false, Release);
    }
    if let Some(files) = files {
        reply(
            add_dropped(
                &app,
                files.into_iter().map(|f| f.path().to_owned()).collect(),
                None,
                Some(group_id),
                false,
            )
            .await,
        )?;
    }
    Ok(())
}

#[tauri::command]
async fn manage_items(
    app: AppHandle,
    state: Managed<'_, State>,
    ids: Vec<Uuid>,
    action: config::ItemAction,
) -> Reply<Snapshot> {
    let _guard = state.changes.lock().await;
    let mut config = reply(Config::read_saved(&state.dir))?;
    let deleting = matches!(action, config::ItemAction::Delete);
    let icons: Vec<_> = if deleting {
        ids.iter().flat_map(|id| item_icons(&config, *id)).collect()
    } else {
        vec![]
    };
    reply(config.manage_items(&ids, action))?;
    reply(state.commit(&app, config))?;
    if deleting {
        for id in icons {
            if let Err(err) = fs::remove_file(state.icon_file(id)).or_else(ignore_missing) {
                report(&app, format!("清理已移除项目的图标失败：{err}"));
            }
        }
    }
    Ok(state.snapshot.read().expect("configuration lock").clone())
}

#[tauri::command]
async fn installed_apps(
    state: Managed<'_, State>,
    scan_dirs: Option<Vec<PathBuf>>,
) -> Reply<Vec<crate::icon_extract::LocalApp>> {
    let dirs = scan_dirs.unwrap_or_else(|| {
        state
            .snapshot
            .read()
            .expect("configuration lock")
            .config
            .settings
            .app_scan_dirs
            .clone()
    });
    reply(
        tauri::async_runtime::spawn_blocking(move || crate::icon_extract::installed_apps(&dirs))
            .await
            .map_err(|e| e.to_string())?,
    )
}

#[tauri::command]
async fn terminal_target() -> Reply<&'static str> {
    tauri::async_runtime::spawn_blocking(|| {
        if launch::resolve_command("wt.exe").is_some() {
            "wt.exe"
        } else {
            "cmd.exe"
        }
    })
    .await
    .map_err(|e| e.to_string())
}

fn picker_directory(initial_dir: Option<&str>) -> Option<&Path> {
    let target = initial_dir?.trim();
    if target.is_empty() || launch::is_url(target) || launch::is_shell_target(target) {
        return None;
    }
    Path::new(target).ancestors().find(|path| path.is_dir())
}

fn target_dialog(window: &WebviewWindow, initial_dir: Option<String>) -> rfd::AsyncFileDialog {
    let dialog = rfd::AsyncFileDialog::new().set_parent(window);
    match picker_directory(initial_dir.as_deref()) {
        Some(dir) => dialog.set_directory(dir),
        None => dialog,
    }
}

#[tauri::command]
async fn open_target_location(path: String) -> Reply<()> {
    reply(launch::open_target_location(path.trim()))
}

#[tauri::command]
async fn pick_target(
    app: AppHandle,
    window: WebviewWindow,
    state: Managed<'_, State>,
    folder: bool,
    initial_dir: Option<String>,
) -> Reply<Option<(PathBuf, String, Option<Vec<u8>>)>> {
    let dialog = target_dialog(&window, initial_dir);
    let picked = if folder {
        dialog.pick_folder().await
    } else {
        dialog.pick_file().await
    };
    let Some(file) = picked else { return Ok(None) };
    let path = file.path().to_owned();
    let icon = reply(state.worker.extract(path.clone()).await)?;
    let png = icon
        .png
        .map_err(|err| report(&app, format!("无法预览图标：{err}")))
        .ok();
    Ok(Some((path, icon.name, png)))
}

#[tauri::command]
async fn reorder_items(
    app: AppHandle,
    window: WebviewWindow,
    state: Managed<'_, State>,
    ids: Vec<Uuid>,
    expected: Option<Vec<Uuid>>,
    group_id: Option<Uuid>,
) -> Reply<u64> {
    let _guard = state.changes.lock().await;
    let mut config = reply(Config::read_saved(&state.dir))?;
    if window.label() == "group-drawer" {
        let group = group_id
            .filter(|id| group_drawer::active(&app) == Some(*id))
            .ok_or("分组抽屉已更改。")?;
        reply(config.reorder_group(group, expected.as_deref().ok_or("缺少原始顺序。")?, &ids))?;
    } else {
        if window.label() == "dock" && config.settings.position_locked {
            return Err("面板已锁定。".into());
        }
        if group_id.is_some()
            || expected.is_some_and(|order| !config.items.iter().map(Item::id).eq(order))
        {
            return Err("Dock 顺序已更改，请重试。".into());
        }
        reply(config.reorder(&ids))?;
    }
    reply(state.commit(&app, config))
}

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const STARTUP_ENTRY: &str = "RayDock";

fn startup_command(exe: &Path) -> String {
    format!("\"{}\"", exe.display())
}

fn set_autostart(enabled: bool) -> Result<impl FnOnce() -> io::Result<()>> {
    use winreg::{
        enums::{HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE},
        RegKey,
    };
    let exe = std::env::current_exe()?;
    let (run, _) = RegKey::predef(HKEY_CURRENT_USER)
        .create_subkey_with_flags(RUN, KEY_QUERY_VALUE | KEY_SET_VALUE)?;
    let previous: Option<String> = match run.get_value(STARTUP_ENTRY) {
        Ok(value) => Some(value),
        Err(err) if err.kind() == io::ErrorKind::NotFound => None,
        Err(err) => return Err(err.into()),
    };
    let command = startup_command(&exe);
    let changed = if enabled {
        run.set_value(STARTUP_ENTRY, &command)?;
        true
    } else {
        let directory = exe.parent().expect("portable directory").canonicalize()?;
        let owned = previous
            .as_ref()
            .is_some_and(|value| is_sibling_startup_exe(value, &directory));
        if owned {
            run.delete_value(STARTUP_ENTRY)?;
        }
        owned
    };
    // A failed save/restore must also preserve another portable copy's registration.
    Ok(move || {
        if changed {
            match previous {
                Some(value) => run.set_value(STARTUP_ENTRY, &value)?,
                None => run.delete_value(STARTUP_ENTRY)?,
            }
        }
        Ok(())
    })
}

fn remove_legacy_autostart(data: &Path) -> Result<()> {
    use winreg::{
        enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_QUERY_VALUE, KEY_SET_VALUE},
        RegKey,
    };

    let directory = data.parent().expect("portable directory").canonicalize()?;
    for (hive, name) in [
        (HKEY_CURRENT_USER, "AeroDock"),
        (HKEY_LOCAL_MACHINE, "AeroDock"),
        (HKEY_LOCAL_MACHINE, STARTUP_ENTRY),
    ] {
        let remove = || -> io::Result<()> {
            let root = RegKey::predef(hive);
            let command: String = root
                .open_subkey_with_flags(RUN, KEY_QUERY_VALUE)?
                .get_value(name)?;
            if is_sibling_startup_exe(&command, &directory) {
                root.open_subkey_with_flags(RUN, KEY_SET_VALUE)?
                    .delete_value(name)?;
            }
            Ok(())
        };
        match remove() {
            Ok(()) => (),
            Err(err) if err.kind() == io::ErrorKind::NotFound => continue,
            Err(err)
                if hive == HKEY_LOCAL_MACHINE && err.kind() == io::ErrorKind::PermissionDenied =>
            {
                continue
            }
            Err(err) => return Err(err.into()),
        }
    }
    Ok(())
}

fn is_sibling_startup_exe(command: &str, directory: &Path) -> bool {
    // The previous version registered the executable directly, without arguments.
    let target = Path::new(command.trim().trim_matches('"'));
    target.is_absolute()
        && target
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
        && target
            .parent()
            .and_then(|parent| parent.canonicalize().ok())
            .is_some_and(|parent| parent == directory)
}

#[tauri::command]
async fn save_settings(
    app: AppHandle,
    state: Managed<'_, State>,
    update: SettingsUpdate,
) -> Reply<Snapshot> {
    let _guard = state.changes.lock().await;
    let config = reply(Config::with_settings_update(&state.dir, update))?;
    reply(state.commit(&app, config))?;
    Ok(state.snapshot.read().expect("configuration lock").clone())
}

#[derive(Serialize)]
struct RestoreResult {
    snapshot: Snapshot,
    #[serde(flatten)]
    summary: BackupSummary,
}

#[tauri::command]
async fn export_backup(app: AppHandle, window: WebviewWindow) -> Reply<Option<BackupSummary>> {
    let today = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    let name = format!(
        "RayDock-backup-{:04}{:02}{:02}.zip",
        today.wYear, today.wMonth, today.wDay
    );
    let Some(destination) = rfd::AsyncFileDialog::new()
        .set_parent(&window)
        .add_filter("RayDock 备份", &["zip"])
        .set_file_name(name)
        .save_file()
        .await
    else {
        return Ok(None);
    };
    reply(
        tauri::async_runtime::spawn_blocking(move || -> Result<_> {
            let state = app.state::<State>();
            let _changes = state.changes.blocking_lock();
            flush_bounds(&state, true)?;
            let _assets = state.assets.write().expect("portable assets lock");
            backup::export(&state.dir, destination.path())
        })
        .await
        .map_err(Into::into)
        .and_then(|result| result),
    )
    .map(Some)
}

#[tauri::command]
async fn import_backup(app: AppHandle, window: WebviewWindow) -> Reply<Option<RestoreResult>> {
    let Some(source) = rfd::AsyncFileDialog::new()
        .set_parent(&window)
        .add_filter("RayDock 备份", &["zip"])
        .pick_file()
        .await
    else {
        return Ok(None);
    };
    let handle = app.clone();
    let restored = reply(
        tauri::async_runtime::spawn_blocking(move || -> Result<_> {
            let state = handle.state::<State>();
            let staged = StagedBackup::read(&state.dir, source.path())?;
            let _changes = state.changes.blocking_lock();
            let _assets = state.assets.write().expect("portable assets lock");
            let summary = staged.apply(&state.dir, |config, marker| {
                state
                    .apply_config(&handle, config, ConfigWrite::Restore(marker))
                    .map(|_| ())
            })?;
            let snapshot = state.snapshot.read().expect("configuration lock").clone();
            Ok(RestoreResult { snapshot, summary })
        })
        .await
        .map_err(Into::into)
        .and_then(|result| result),
    )?;
    tauri::async_runtime::spawn(repair_icons_in_background(app));
    Ok(Some(restored))
}

#[tauri::command]
async fn import_font(
    app: AppHandle,
    window: WebviewWindow,
    state: Managed<'_, State>,
) -> Reply<Option<Snapshot>> {
    let Some(picked) = rfd::AsyncFileDialog::new()
        .set_parent(&window)
        .add_filter("字体文件", &["ttf", "otf", "woff2", "woff"])
        .pick_file()
        .await
    else {
        return Ok(None);
    };
    let path = picked.path();
    let file = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or("字体文件名无效。")?;
    reply(fonts::mime(file))?;
    let bytes = reply(fonts::read(path))?;
    let _guard = state.changes.lock().await;
    reply(change_font(&app, &state, file, Some(&bytes))).map(Some)
}

#[tauri::command]
async fn delete_font(app: AppHandle, state: Managed<'_, State>, file: String) -> Reply<Snapshot> {
    reply(fonts::mime(&file))?;
    let _guard = state.changes.lock().await;
    reply(change_font(&app, &state, &file, None))
}

fn change_font(
    app: &AppHandle,
    state: &State,
    file: &str,
    bytes: Option<&[u8]>,
) -> Result<Snapshot> {
    let dir = fonts::directory(&state.dir)?;
    let path = dir.join(file);
    let mut config = Config::read_saved(&state.dir)?;
    // Stage the old file on the same volume until both the asset and config are committed.
    let backup = tempfile::tempdir_in(&state.dir)?;
    let original = backup.path().join("original");
    let existed = path.try_exists()?;
    if existed {
        if !fs::symlink_metadata(&path)?.is_file() {
            return Err("字体路径必须为普通文件。".into());
        }
        fs::rename(&path, &original)?;
    } else if bytes.is_none() {
        return Err("字体文件已不存在。".into());
    }
    let result = (|| -> Result<()> {
        if let Some(bytes) = bytes {
            config::atomic_write(&path, |out| Ok(out.write_all(bytes)?))?;
            config.settings.ui_font = config::UiFont::Custom;
            config.settings.custom_font = Some(file.to_owned());
        } else if config
            .settings
            .custom_font
            .as_deref()
            .is_some_and(|active| active.eq_ignore_ascii_case(file))
        {
            config.settings.ui_font = config::UiFont::Modern;
            config.settings.custom_font = None;
        }
        state.commit(app, config)?;
        Ok(())
    })();
    if let Err(err) = result {
        if existed {
            if let Err(rollback) = fs::rename(&original, &path) {
                return Err(format!(
                    "{err}；原字体保存在 {}：{rollback}",
                    backup.keep().display()
                )
                .into());
            }
        } else {
            fs::remove_file(&path).or_else(ignore_missing)?;
        }
        return Err(err);
    }
    if let Err(err) = backup.close() {
        report(app, format!("字体设置已保存，无法清理临时文件：{err}"));
    }
    Ok(state.snapshot.read().expect("configuration lock").clone())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Draft {
    group_id: Option<Uuid>,
    id: Option<Uuid>,
    expected: Option<Shortcut>,
    name: Option<String>,
    path: String,
    working_dir: String,
    args: String,
    #[serde(default)]
    run_as_admin: bool,
    icon_source: Option<PathBuf>,
    icon_path: Option<PathBuf>,
    icon_pixels: Option<IconPixels>,
    icon_shape: Option<config::IconShape>,
    #[serde(default, deserialize_with = "config::deserialize_icon_radius")]
    icon_radius: Option<u16>,
    reset_icon: bool,
    #[serde(default)]
    relocate: bool,
}

fn write_png(state: &State, id: Uuid, bytes: &[u8]) -> Result<()> {
    config::atomic_write(&state.icon_file(id), |file| {
        file.write_all(bytes)?;
        Ok(())
    })
}

async fn restore_icon(
    app: &AppHandle,
    state: &State,
    id: Uuid,
    shortcut: &Shortcut,
    asset_revision: u64,
) -> Result<()> {
    if shortcut.path.eq_ignore_ascii_case(launch::RECYCLE_BIN) {
        return Ok(());
    }
    let path = Path::new(&shortcut.path);
    let cached = state.icon_file(id);
    {
        let _assets = state.assets.read().expect("portable assets lock");
        if cached.try_exists()? {
            return Ok(());
        }
    }
    if !launch::is_shell_target(&shortcut.path) && (!path.is_absolute() || !path.try_exists()?) {
        return Ok(());
    }
    let png = state.worker.extract(path.to_owned()).await?.png?;

    let _guard = state.changes.lock().await;
    if state
        .snapshot
        .read()
        .expect("configuration lock")
        .asset_revision
        != asset_revision
    {
        return Ok(());
    }
    let mut config = Config::read_saved(&state.dir)?;
    if !restore_missing_icon(&mut config, id, shortcut, &cached)? {
        return Ok(());
    }
    commit_with_icon(app, state, config, id, Some(&png))
}

fn restore_missing_icon(
    config: &mut Config,
    id: Uuid,
    shortcut: &Shortcut,
    cached: &Path,
) -> Result<bool> {
    let Ok(mut current) = config.shortcut(id).cloned() else {
        return Ok(false);
    };
    if current.path != shortcut.path
        || current.icon_revision != shortcut.icon_revision
        || current.custom_icon != shortcut.custom_icon
        || cached.try_exists()?
    {
        return Ok(false);
    }

    current.icon_revision = current.icon_revision.checked_add(1).unwrap_or(1);
    current.custom_icon = false;
    config.upsert_shortcut(id, current);
    Ok(true)
}

fn config_for_draft(
    app: &AppHandle,
    state: &State,
    id: Option<Uuid>,
    expected: Option<&Shortcut>,
) -> Result<Config> {
    let config = Config::read_saved(&state.dir)?;
    if let Some(id) = id {
        if !config
            .shortcut(id)
            .ok()
            .zip(expected)
            .is_some_and(|(current, expected)| {
                let mut expected = expected.clone();
                if automatic_bin(current) && automatic_bin(&expected) {
                    expected.icon_revision = current.icon_revision;
                    expected.recycle_bin_full = current.recycle_bin_full;
                }
                current == &expected
            })
        {
            state.apply_config(app, config, ConfigWrite::Reload)?;
            return Err("快捷方式已更改，请重新打开编辑器后再保存。".into());
        }
    }
    Ok(config)
}

async fn prepare_shortcut(
    app: &AppHandle,
    state: &State,
    draft: Draft,
) -> Result<(Shortcut, Option<Vec<u8>>, bool)> {
    if draft.group_id.is_some() && draft.id.is_some() {
        return Err("移动现有快捷方式请使用移入分组。".into());
    }
    // Re-read a picked link in case its target changed since the catalog scan.
    if let Some(source) = draft
        .icon_source
        .filter(|p| draft.id.is_none() && p.is_file())
    {
        launch::validate(&source.to_string_lossy(), "", "")?;
        let icon = state.worker.extract(source.clone()).await?;
        let (shortcut, png) = dropped_shortcut(&source, icon);
        let png = png
            .map_err(|err| report(app, format!("{}: {err}", shortcut.name)))
            .ok();
        return Ok((shortcut, png, true));
    }
    let path = draft.path.trim().to_owned();
    let working_dir = draft.working_dir.trim().to_owned();
    launch::validate(&path, &working_dir, &draft.args)?;
    if draft.run_as_admin && !launch::can_elevate(&path) {
        return Err("仅可提升本地程序或快捷方式的权限。".into());
    }
    let old = draft.id.and(draft.expected);
    let custom_icon = draft.icon_path.is_some()
        || (!draft.reset_icon && old.as_ref().is_some_and(|item| item.custom_icon));
    let refresh =
        !custom_icon && (draft.reset_icon || old.as_ref().is_none_or(|item| item.path != path));
    let bin = !custom_icon && path.eq_ignore_ascii_case(launch::RECYCLE_BIN);
    let file = Path::new(&path);
    if draft.relocate && !launch::is_url(&path) && state.worker.broken(file.to_owned()).await? {
        return Err("请选择新位置中存在的目标。".into());
    }
    let extract = if refresh
        && !bin
        && !launch::is_url(&path)
        && (launch::is_shell_target(&path) || file.try_exists()?)
    {
        Some(state.worker.extract(file.to_owned()).await?)
    } else {
        None
    };
    let name = draft
        .name
        .filter(|name| !name.trim().is_empty())
        .map(|name| name.trim().to_owned())
        .or_else(|| extract.as_ref().map(|icon| icon.name.clone()))
        .or_else(|| {
            if launch::is_url(&path) {
                tauri::Url::parse(&path)
                    .ok()
                    .and_then(|url| url.host_str().map(str::to_owned))
            } else {
                file.file_name().map(|s| s.to_string_lossy().into_owned())
            }
        })
        .unwrap_or_else(|| path.clone());

    let old_revision = old.as_ref().map_or(0, |item| item.icon_revision);
    let mut recycle_bin_full = None;
    let png = if bin {
        if refresh {
            let full = state.worker.bin_has_items().await?;
            recycle_bin_full = Some(full);
            Some(state.recycle_icon(full).await?.to_vec())
        } else {
            recycle_bin_full = old.as_ref().and_then(|s| s.recycle_bin_full);
            None
        }
    } else if let Some(source) = draft.icon_path {
        Some(
            state
                .worker
                .import(state.image_path(&source)?, draft.icon_pixels)
                .await?,
        )
    } else {
        extract.and_then(|icon| match icon.png {
            Ok(png) => Some(png),
            Err(err) => {
                report(app, format!("{name}: {err}"));
                None
            }
        })
    };
    let icon_revision = match &png {
        Some(_) => old_revision.checked_add(1).unwrap_or(1),
        None if refresh => 0,
        None => old_revision,
    };
    let shortcut = Shortcut {
        name,
        path,
        working_dir,
        args: draft.args,
        run_as_admin: draft.run_as_admin,
        icon_revision,
        custom_icon,
        recycle_bin_full,
        icon_shape: draft.icon_shape,
        icon_radius: draft.icon_radius,
    };
    Ok((shortcut, png, refresh))
}

async fn store_item(app: &AppHandle, state: &State, draft: Draft) -> Result<Uuid> {
    let existing = draft.id;
    let group = draft.group_id;
    let importing_link = existing.is_none() && draft.icon_source.is_some();
    let expected = draft.expected.clone();
    let (mut shortcut, png, refresh) = prepare_shortcut(app, state, draft).await?;
    let mut config = config_for_draft(app, state, existing, expected.as_ref())?;
    // An open editor may predate a stock icon refresh. Base its write on the saved revision.
    if let Some(id) = existing.filter(|_| expected.as_ref().is_some_and(automatic_bin)) {
        let current = config.shortcut(id)?;
        if png.is_some() {
            shortcut.icon_revision = current.icon_revision.checked_add(1).unwrap_or(1);
        } else if !refresh {
            shortcut.icon_revision = current.icon_revision;
            shortcut.recycle_bin_full = current.recycle_bin_full;
        }
    }
    let id = existing.unwrap_or_else(Uuid::new_v4);
    if group.is_some() || importing_link {
        if !config.insert_import(group, None, id, shortcut)? {
            return Err("当前位置已存在此目标。".into());
        }
    } else {
        config.upsert_shortcut(id, shortcut);
    }
    if png.is_some() || refresh {
        commit_with_icon(app, state, config, id, png.as_deref())?;
    } else {
        state.commit(app, config)?;
    }
    Ok(id)
}

fn commit_with_icon(
    app: &AppHandle,
    state: &State,
    config: Config,
    id: Uuid,
    png: Option<&[u8]>,
) -> Result<()> {
    commit_with_icons(app, state, config, [(id, png)])
}

fn commit_with_icons<'a>(
    app: &AppHandle,
    state: &State,
    config: Config,
    icons: impl IntoIterator<Item = (Uuid, Option<&'a [u8]>)>,
) -> Result<()> {
    let mut backups = Vec::new();
    let result = (|| -> Result<()> {
        for (id, png) in icons {
            let path = state.icon_file(id);
            let backup = match fs::read(&path) {
                Ok(bytes) => Some(bytes),
                Err(err) if err.kind() == io::ErrorKind::NotFound => None,
                Err(err) => return Err(err.into()),
            };
            if let Some(png) = png {
                write_png(state, id, png)?;
            } else if backup.is_some() {
                fs::remove_file(&path)?;
            }
            backups.push((id, backup));
        }
        state.commit(app, config)?;
        Ok(())
    })();
    if result.is_err() {
        for (id, backup) in backups {
            let rollback = match backup {
                Some(bytes) => write_png(state, id, &bytes),
                None => fs::remove_file(state.icon_file(id))
                    .or_else(ignore_missing)
                    .map_err(Into::into),
            };
            if let Err(err) = rollback {
                report(app, format!("无法恢复原图标：{err}"));
            }
        }
    }
    result
}

fn automatic_bin(shortcut: &Shortcut) -> bool {
    !shortcut.custom_icon && shortcut.path.eq_ignore_ascii_case(launch::RECYCLE_BIN)
}

fn bin_shortcuts(config: &Config) -> impl Iterator<Item = (Uuid, &Shortcut)> {
    config
        .all_items()
        .filter_map(|item| Some((item.id(), item.shortcut().filter(|s| automatic_bin(s))?)))
}

fn bin_updates(config: &Config, full: bool) -> Vec<Uuid> {
    bin_shortcuts(config)
        .filter(|(_, s)| s.recycle_bin_full != Some(full) || s.icon_revision == 0)
        .map(|(id, _)| id)
        .collect()
}

async fn sync_recycle_bin(app: &AppHandle, state: &State, startup: bool) -> Result<()> {
    // Keep the poll and manual refresh ordered without holding up config edits.
    let _sync = state.recycle_sync.lock().await;
    if bin_shortcuts(&state.snapshot.read().expect("configuration lock").config)
        .next()
        .is_none()
    {
        return Ok(());
    }
    let full = state.worker.bin_has_items().await?;
    {
        let _assets = state.assets.read().expect("portable assets lock");
        let snapshot = state.snapshot.read().expect("configuration lock");
        if recycle_updates(state, &snapshot.config, full, startup)?.is_empty() {
            return Ok(());
        }
    }
    let png = state.recycle_icon(full).await?;
    let _guard = state.changes.lock().await;
    let mut config = Config::read_saved(&state.dir)?;
    let ids = recycle_updates(state, &config, full, startup)?;
    if ids.is_empty() {
        return Ok(());
    }
    for &id in &ids {
        let mut shortcut = config.shortcut(id)?.clone();
        shortcut.recycle_bin_full = Some(full);
        shortcut.icon_revision = shortcut.icon_revision.checked_add(1).unwrap_or(1);
        config.upsert_shortcut(id, shortcut);
    }
    commit_with_icons(
        app,
        state,
        config,
        ids.into_iter().map(|id| (id, Some(png))),
    )
}

fn recycle_updates(state: &State, config: &Config, full: bool, startup: bool) -> Result<Vec<Uuid>> {
    let mut ids = bin_updates(config, full);
    if startup {
        for (id, _) in bin_shortcuts(config) {
            if !ids.contains(&id) && !state.icon_file(id).try_exists()? {
                ids.push(id);
            }
        }
    }
    Ok(ids)
}

async fn refresh_item_icon(app: &AppHandle, state: &State, id: Uuid) -> Result<()> {
    let _guard = state.changes.lock().await;
    let original = Config::read_saved(&state.dir)?.shortcut(id)?.clone();
    let bin = original.path.eq_ignore_ascii_case(launch::RECYCLE_BIN);
    let full = if bin {
        Some(state.worker.bin_has_items().await?)
    } else {
        None
    };
    let png = match full {
        Some(full) => state.recycle_icon(full).await?.to_vec(),
        None => {
            state
                .worker
                .extract(PathBuf::from(&original.path))
                .await?
                .png?
        }
    };
    let mut config = Config::read_saved(&state.dir)?;
    let mut shortcut = config.shortcut(id)?.clone();
    if shortcut != original {
        return Err("提取图标期间快捷方式已更改，请重试。".into());
    }
    shortcut.icon_revision = shortcut.icon_revision.checked_add(1).unwrap_or(1);
    shortcut.custom_icon = false;
    shortcut.recycle_bin_full = full;
    config.upsert_shortcut(id, shortcut);
    commit_with_icon(app, state, config, id, Some(&png))
}

async fn repair_icons_in_background(app: AppHandle) {
    let state = app.state::<State>();
    let (config, asset_revision) = {
        let snapshot = state.snapshot.read().expect("configuration lock");
        (snapshot.config.clone(), snapshot.asset_revision)
    };
    for item in config.all_items() {
        if let Item::Shortcut { id, shortcut } = item {
            if let Err(err) = restore_icon(&app, &state, *id, shortcut, asset_revision).await {
                report(&app, format!("无法恢复 {} 的图标：{err}", shortcut.name));
            }
        }
    }
    if let Err(err) = sync_recycle_bin(&app, &state, true).await {
        report(&app, format!("无法同步回收站图标：{err}"));
    }
    if let Err(err) = repair_small_icons(&app).await {
        eprintln!("后台修复缩小图标失败：{err}");
    }
}

async fn repair_small_icons(app: &AppHandle) -> Result<()> {
    let state = app.state::<State>();
    let (original, asset_revision) = {
        let _changes = state.changes.lock().await;
        let config = Config::read_saved(&state.dir)?;
        let revision = state
            .snapshot
            .read()
            .expect("configuration lock")
            .asset_revision;
        (config, revision)
    };
    let shortcuts = original
        .all_items()
        .filter_map(|item| {
            let shortcut = item.shortcut()?;
            let id = item.id();
            Some((
                id,
                shortcut.custom_icon,
                state.icon_file(id),
                PathBuf::from(&shortcut.path),
            ))
        })
        .collect();
    let handle = app.clone();
    let mut repairs = tauri::async_runtime::spawn_blocking(move || {
        crate::icon_extract::repair_small_icons(shortcuts, &handle.state::<State>().assets)
    })
    .await??;
    if repairs.is_empty() {
        return Ok(());
    }

    // The scan can overlap edits and restores. Only write replacements for the
    // same cache generation and shortcuts that still match the original scan.
    let _changes = state.changes.lock().await;
    if state
        .snapshot
        .read()
        .expect("configuration lock")
        .asset_revision
        != asset_revision
    {
        return Ok(());
    }
    let mut config = Config::read_saved(&state.dir)?;
    repairs.retain(|(id, _)| {
        let Ok(mut shortcut) = config.shortcut(*id).cloned() else {
            return false;
        };
        if original.shortcut(*id).ok() != Some(&shortcut) {
            return false;
        }
        shortcut.icon_revision = shortcut.icon_revision.checked_add(1).unwrap_or(1);
        config.upsert_shortcut(*id, shortcut);
        true
    });
    if !repairs.is_empty() {
        commit_with_icons(
            app,
            &state,
            config,
            repairs.iter().map(|(id, png)| (*id, Some(png.as_slice()))),
        )?;
    }
    Ok(())
}

#[tauri::command]
async fn save_item(app: AppHandle, state: Managed<'_, State>, draft: Draft) -> Reply<Snapshot> {
    let _guard = state.changes.lock().await;
    reply(store_item(&app, &state, draft).await)?;
    Ok(state.snapshot.read().expect("configuration lock").clone())
}

fn ignore_missing(error: io::Error) -> io::Result<()> {
    if error.kind() == io::ErrorKind::NotFound {
        Ok(())
    } else {
        Err(error)
    }
}

#[tauri::command]
async fn pick_file(
    window: WebviewWindow,
    state: Managed<'_, State>,
    icon: bool,
) -> Reply<Option<PathBuf>> {
    let dialog = rfd::AsyncFileDialog::new().set_parent(&window);
    let dialog = if icon {
        dialog.add_filter(
            "图片文件",
            &[
                "png", "ico", "svg", "webp", "jpg", "jpeg", "bmp", "gif", "tif", "tiff",
            ],
        )
    } else {
        dialog
    };
    let path = dialog
        .pick_file()
        .await
        .map(|handle| handle.path().to_owned());
    if icon {
        if let Some(path) = &path {
            state
                .image_paths
                .write()
                .expect("image path lock")
                .insert(path.clone());
        }
    }
    Ok(path)
}

#[tauri::command]
async fn pick_folder(window: WebviewWindow, initial_dir: Option<String>) -> Reply<Option<PathBuf>> {
    Ok(target_dialog(&window, initial_dir)
        .pick_folder()
        .await
        .map(|handle| handle.path().to_owned()))
}

#[tauri::command]
async fn library_icons(state: Managed<'_, State>) -> Reply<Vec<icon_library::LibraryIcon>> {
    let path = state.current().settings.library_path;
    reply(
        tauri::async_runtime::spawn_blocking(move || icon_library::scan(&path))
            .await
            .map_err(Into::into)
            .and_then(|result| result),
    )
}

fn asset_path(uri: &tauri::http::Uri) -> Result<(std::borrow::Cow<'_, str>, &'static str)> {
    let path =
        percent_encoding::percent_decode_str(uri.path().trim_start_matches('/')).decode_utf8()?;
    let policy = if path.starts_with("library/") {
        "private, max-age=3600"
    } else {
        "no-store"
    };
    Ok((path, policy))
}

fn preview_png(
    dir: &Path,
    assets: &RwLock<()>,
    target: &str,
    extract: impl FnOnce() -> Result<Vec<u8>>,
) -> Result<Vec<u8>> {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut key = DefaultHasher::new();
    target.hash(&mut key);
    let root = dir.join("cache/preview");
    let cache = root.join(format!("{:016x}.png", key.finish()));
    {
        let _assets = assets.read().expect("portable assets lock");
        if cache.try_exists()? {
            return Ok(fs::read(cache)?);
        }
    }
    let png = extract()?;
    let _assets = assets.read().expect("portable assets lock");
    if cache.try_exists()? {
        return Ok(fs::read(cache)?);
    }
    fs::create_dir_all(root)?;
    config::atomic_write(&cache, |file| Ok(file.write_all(&png)?))?;
    Ok(png)
}

fn asset_response(state: &State, path: &str, settings: bool) -> Result<(&'static str, Vec<u8>)> {
    if let Some(file) = path.strip_prefix("fonts/") {
        let _assets = state.assets.read().expect("portable assets lock");
        let mime = fonts::mime(file)?;
        let path = fonts::directory(&state.dir)?.join(file);
        return Ok((mime, fonts::read(&path)?));
    }
    if let Ok(id) = Uuid::parse_str(path.strip_suffix(".png").unwrap_or(path)) {
        let _assets = state.assets.read().expect("portable assets lock");
        return Ok(("image/png", fs::read(state.icon_file(id))?));
    }
    if !settings {
        return Err("Image path is outside the dock icon cache and picker.".into());
    }
    if let Some(target) = path.strip_prefix("preview/") {
        launch::validate(target, "", "")?;
        let png = preview_png(&state.dir, &state.assets, target, || {
            crate::icon_extract::extract(Path::new(target))?.png
        })?;
        return Ok(("image/png", png));
    }
    let _assets = state.assets.read().expect("portable assets lock");
    let path = state.image_path(Path::new(path))?;
    let fallback_mime = if let Some(mime) = icon_library::mime(&path) {
        mime
    } else {
        let extension = path
            .extension()
            .and_then(|ext| ext.to_str())
            .map(str::to_ascii_lowercase);
        match extension.as_deref() {
            Some("bmp") => "image/bmp",
            Some("gif") => "image/gif",
            Some("tif" | "tiff") => "image/tiff",
            _ => return Err("Unsupported icon image format.".into()),
        }
    };
    let bytes = fs::read(path)?;
    Ok((icon_library::detect_mime(&bytes, fallback_mime), bytes))
}

#[tauri::command]
fn set_drop_hover(state: Managed<'_, State>, active: bool) {
    state.interaction.dropping.store(active, Relaxed);
}

fn dropped_name(path: &Path) -> Option<String> {
    let ext = path.extension().unwrap_or_default();
    let part = if !path.is_dir()
        && ["exe", "lnk", "url"]
            .iter()
            .any(|e| ext.eq_ignore_ascii_case(e))
    {
        path.file_stem()
    } else {
        path.file_name()
    };
    part.map(|name| name.to_string_lossy().into_owned())
}

fn dropped_shortcut(
    path: &Path,
    icon: crate::icon_extract::Extracted,
) -> (Shortcut, Result<Vec<u8>>) {
    let mut shortcut = Shortcut {
        name: dropped_name(path).unwrap_or(icon.name),
        path: path.to_string_lossy().into_owned(),
        working_dir: String::new(),
        args: String::new(),
        run_as_admin: false,
        icon_revision: u64::from(icon.png.is_ok()),
        custom_icon: false,
        recycle_bin_full: None,
        icon_shape: None,
        icon_radius: None,
    };
    if let Some(link) = icon.launch {
        shortcut.path = link.target;
        shortcut.args = link.args.unwrap_or_default();
        shortcut.working_dir = link.working_dir.unwrap_or_default();
        shortcut.custom_icon = link.custom_icon && icon.png.is_ok();
    }
    (shortcut, icon.png)
}

pub(crate) async fn add_dropped(
    app: &AppHandle,
    paths: Vec<PathBuf>,
    before: Option<Uuid>,
    group_id: Option<Uuid>,
    focus_import: bool,
) -> Result<()> {
    let state = app.state::<State>();
    let _guard = state.changes.lock().await;
    let config = Config::read_saved(&state.dir)?;
    let siblings = match group_id {
        Some(id) => &config.group(id)?.children,
        None => &config.items,
    };
    let mut seen: HashSet<_> = siblings
        .iter()
        .filter_map(Item::shortcut)
        .map(|s| config::target_key(&s.path, &s.args))
        .collect();
    let mut errors = Vec::new();
    let mut prepared = Vec::new();
    for path in paths {
        if !path.is_absolute() || !path.exists() {
            errors.push(format!("无法访问 {}", path.display()));
            continue;
        }
        if let Err(err) = launch::validate(&path.to_string_lossy(), "", "") {
            errors.push(format!("{}: {err}", path.display()));
            continue;
        }
        match state.worker.extract(path.clone()).await {
            Ok(icon) => {
                let (shortcut, png) = dropped_shortcut(&path, icon);
                if seen.insert(config::target_key(&shortcut.path, &shortcut.args)) {
                    let png = png
                        .map_err(|err| report(app, format!("{}: {err}", shortcut.name)))
                        .ok();
                    prepared.push((shortcut, png));
                }
            }
            Err(err) => errors.push(format!("{}: {err}", path.display())),
        }
    }
    // Re-read after icon extraction so portable edits made during a large drop survive.
    let mut config = Config::read_saved(&state.dir)?;
    let before = before.filter(|_| group_id.is_some() || !config.settings.position_locked);
    let mut icons = Vec::new();
    let mut imported = Vec::new();
    let commit = (|| -> Result<()> {
        for (shortcut, png) in prepared {
            let id = Uuid::new_v4();
            if config.insert_import(group_id, before, id, shortcut)? {
                if let Some(bytes) = png {
                    write_png(&state, id, &bytes)?;
                    icons.push(id);
                }
                imported.push(id);
            }
        }
        if !imported.is_empty() {
            state.commit(app, config)?;
        }
        Ok(())
    })();
    if let Err(err) = commit {
        for id in icons {
            if let Err(cleanup) = fs::remove_file(state.icon_file(id)) {
                report(app, format!("清理未保存的图标失败：{cleanup}"));
            }
        }
        return Err(err);
    }
    for id in &imported {
        if let Err(err) = app.emit("shortcut-imported", id) {
            errors.push(err.to_string());
        }
    }
    if let (true, Some(group), Some(id)) = (focus_import, group_id, imported.last()) {
        let revision = state.snapshot.read().expect("configuration lock").revision;
        app.emit("focus-group-import", (group, id, revision))?;
    }
    if !errors.is_empty() {
        return Err(errors.join("\n").into());
    }
    Ok(())
}

#[tauri::command]
async fn dock_menu(
    app: AppHandle,
    window: WebviewWindow,
    state: Managed<'_, State>,
    id: Option<Uuid>,
    position: Option<tauri::LogicalPosition<f64>>,
) -> Reply<()> {
    reply(handle_menu(&app, window, &state, id, position).await)
}

struct MenuGuard {
    app: AppHandle,
    hold: Option<group_drawer::MenuHold>,
}

impl MenuGuard {
    fn begin(app: AppHandle, parent: Option<Uuid>) -> Result<Option<Self>> {
        if !app.state::<State>().interaction.begin_menu() {
            return Ok(None);
        }
        let mut guard = Self { app, hold: None };
        if let Some(parent) = parent {
            guard.hold = Some(group_drawer::hold_menu(&guard.app, parent)?);
        }
        Ok(Some(guard))
    }
}

impl Drop for MenuGuard {
    fn drop(&mut self) {
        drop(self.hold.take());
        let state = self.app.state::<State>();
        state.interaction.position_dirty.store(true, Relaxed);
        state.interaction.menu.store(false, Release);
    }
}

async fn handle_menu(
    app: &AppHandle,
    window: WebviewWindow,
    state: &State,
    id: Option<Uuid>,
    position: Option<tauri::LogicalPosition<f64>>,
) -> Result<()> {
    let config = state.current();
    let drawer = window.label() == "group-drawer";
    let parent = if drawer {
        Some(
            id.and_then(|id| config.parent(id))
                .ok_or("快捷方式已移出分组。")?,
        )
    } else {
        None
    };
    // Serialize menu entry with placement ticks and native drawer hides.
    let (send, mut receive) = channel(1);
    let handle = app.clone();
    app.run_on_main_thread(move || {
        let _ = send.try_send(MenuGuard::begin(handle, parent));
    })?;
    let Some(pause) = receive.recv().await.ok_or("Dock 菜单已关闭。")?? else {
        return Ok(());
    };
    let items = if let Some(parent) = parent {
        &config.group(parent)?.children
    } else {
        &config.items
    };
    let item = id
        .map(|id| {
            items
                .iter()
                .find(|item| item.id() == id)
                .ok_or("此项目已不存在。")
        })
        .transpose()?;
    let broken = match item.and_then(Item::shortcut) {
        Some(shortcut) if !launch::is_url(&shortcut.path) => state
            .worker
            .broken(PathBuf::from(&shortcut.path))
            .await
            .unwrap_or_else(|err| {
                report(app, format!("无法访问快捷方式目标：{err}"));
                true
            }),
        _ => false,
    };
    let menu = menus::build(app, item, &config.settings, broken, drawer)?;
    let (send, mut receive) = channel(1);
    app.run_on_main_thread(move || {
        let result = (|| -> Result<()> {
            let hwnd = HWND(window.hwnd()?.0);
            let state = window.state::<State>();
            let popup = (|| -> Result<()> {
                if !drawer {
                    // TrackPopupMenu owns the UI thread until selection or dismissal.
                    state
                        .dock_hit
                        .lock()
                        .expect("Dock hit test")
                        .begin_menu(hwnd)?;
                    unsafe { SetCursor(Some(LoadCursorW(None, IDC_ARROW)?)) };
                }
                menu_owner::show(hwnd, &menu, position)
            })();
            drop(pause);
            let restored = (|| -> Result<()> {
                if !drawer {
                    let mut cursor = POINT::default();
                    unsafe { GetCursorPos(&mut cursor)? };
                    state.dock_hit.lock().expect("Dock hit test").refresh(
                        hwnd,
                        cursor,
                        state.interaction.active(),
                        false,
                    )?;
                }
                Ok(())
            })();
            popup.and(restored)
        })();
        let _ = send.try_send(result);
    })?;
    receive.recv().await.ok_or("Dock 菜单已关闭。")?
}

async fn menu_action(app: &AppHandle, action: Action) -> Result<()> {
    let state = app.state::<State>();
    if let Action::Edit(id) | Action::Admin(id) | Action::Location(id) = action {
        if let Some(parent) = state.current().parent(id) {
            group_drawer::dismiss_group(app, parent)?;
        }
    }
    match action {
        Action::System(action, drawer) => {
            let window = app
                .get_webview_window(if drawer { "group-drawer" } else { "dock" })
                .ok_or("窗口已关闭。")?;
            let hwnd = window.hwnd()?.0 as isize;
            tauri::async_runtime::spawn_blocking(move || match action.target() {
                Some(target) => launch::open_system_action(target),
                None => launch::empty_bin(hwnd),
            })
            .await??;
            if matches!(action, menus::SystemAction::EmptyBin) {
                sync_recycle_bin(app, &state, false).await?;
            }
        }
        Action::MoveOut(id) => {
            let _guard = state.changes.lock().await;
            let mut config = Config::read_saved(&state.dir)?;
            if config.parent(id).is_some() {
                config.move_shortcut(id, None, None)?;
                state.commit(app, config)?;
            }
        }
        Action::Edit(id) | Action::Relocate(id) => open_settings(
            app,
            SettingsView::Editor {
                id: Some(id),
                relocate: matches!(action, Action::Relocate(_)),
            },
        )?,
        Action::Add => open_settings(
            app,
            SettingsView::Editor {
                id: None,
                relocate: false,
            },
        )?,
        Action::Settings => show_preferences(app)?,
        Action::Skin => open_settings(
            app,
            SettingsView::Preferences {
                tab: PreferencesTab::Appearance,
            },
        )?,
        Action::Exit => request_close(app, true),
        Action::Open(id) | Action::Location(id) | Action::Admin(id) => {
            let shortcut = state.current().shortcut(id)?.clone();
            tauri::async_runtime::spawn_blocking(move || match action {
                Action::Open(_) => launch::launch(&shortcut),
                Action::Location(_) => launch::open_target_location(&shortcut.path),
                _ => launch::launch_item_as_admin(&shortcut),
            })
            .await??;
        }
        Action::Refresh(id) => refresh_item_icon(app, &state, id).await?,
        Action::AutoHide | Action::Lock => {
            let _guard = state.changes.lock().await;
            let mut config = Config::read_saved(&state.dir)?;
            let value = if matches!(action, Action::AutoHide) {
                &mut config.settings.auto_hide
            } else {
                &mut config.settings.position_locked
            };
            *value = !*value;
            state.commit(app, config)?;
        }
        Action::Delete(id) => {
            delete_item(app, &state, id, None).await?;
        }
        Action::Divider(id) => {
            let _guard = state.changes.lock().await;
            let mut config = Config::read_saved(&state.dir)?;
            let index = config
                .items
                .iter()
                .position(|item| item.id() == id)
                .ok_or("此项目已不存在。")?;
            config
                .items
                .insert(index + 1, Item::Separator { id: Uuid::new_v4() });
            state.commit(app, config)?;
        }
    }
    Ok(())
}

fn group_delete_prompt(name: &str, count: usize) -> Option<String> {
    (count > 0).then(|| format!("确定移除分组「{name}」及其中的 {count} 个快捷方式吗？"))
}

#[tauri::command]
async fn remove_dragged_item(
    app: AppHandle,
    window: WebviewWindow,
    state: Managed<'_, State>,
    id: Uuid,
    group_id: Option<Uuid>,
    token: Uuid,
) -> Reply<Option<u64>> {
    let Some(removal) = crate::drag_session::take_removal(&app, token, id, group_id) else {
        return Ok(None);
    };
    let result = if window.label() == "group-drawer" && group_id.is_none()
        || window.label() == "dock" && group_id.is_some()
    {
        Err("拖动的项目已更改。".into())
    } else {
        delete_item(&app, &state, id, Some((group_id, removal))).await
    };
    reply(removal.complete(&app, matches!(result, Ok(Some(_)))))?;
    reply(result)
}

fn check_group_deletion(config: &Config, id: Uuid, confirmed: &config::Group) -> Result<()> {
    if config.group(id)? != confirmed {
        return Err("分组已更改，请重新确认移除。".into());
    }
    Ok(())
}

// A drag is scoped to its original parent. Check the saved configuration under the write lock.
async fn delete_item(
    app: &AppHandle,
    state: &State,
    id: Uuid,
    drag: Option<(Option<Uuid>, crate::drag_session::Removal)>,
) -> Result<Option<u64>> {
    let mut _guard = state.changes.lock().await;
    let mut config = Config::read_saved(&state.dir)?;
    let stale_drag = |config: &Config| {
        drag.is_some_and(|(parent, _)| {
            config.settings.position_locked
                || match parent {
                    Some(group) => config.parent(id) != Some(group),
                    None => !config.items.iter().any(|item| item.id() == id),
                }
        })
    };
    if stale_drag(&config) {
        return Ok(None);
    }
    if let Ok(group) = config.group(id) {
        if let Some(prompt) = group_delete_prompt(&group.name, group.children.len()) {
            drop(_guard);
            if let Some((_, removal)) = drag {
                removal.before_dialog(app).await?;
            }
            if rfd::AsyncMessageDialog::new()
                .set_parent(&app.get_webview_window("dock").ok_or("Dock 已关闭。")?)
                .set_title("移除分组")
                .set_description(prompt)
                .set_buttons(rfd::MessageButtons::YesNo)
                .show()
                .await
                != rfd::MessageDialogResult::Yes
            {
                return Ok(None);
            }
            _guard = state.changes.lock().await;
            let latest = Config::read_saved(&state.dir)?;
            if stale_drag(&latest) {
                return Ok(None);
            }
            check_group_deletion(&latest, id, group)?;
            config = latest;
        }
    }
    let shortcut = config.shortcut(id).is_ok();
    let icons = item_icons(&config, id);
    config.manage_items(&[id], config::ItemAction::Delete)?;
    if shortcut {
        commit_with_icon(app, state, config, id, None)?;
        return Ok(Some(
            state.snapshot.read().expect("configuration lock").revision,
        ));
    }
    let revision = state.commit(app, config)?;
    for key in icons {
        if let Err(err) = fs::remove_file(state.icon_file(key)).or_else(ignore_missing) {
            report(app, format!("清理已移除项目的图标失败：{err}"));
        }
    }
    Ok(Some(revision))
}

pub fn run(startup_arguments: Option<StartupArguments>) {
    let builder = tauri::Builder::default()
        .register_asynchronous_uri_scheme_protocol("ray-icon", |context, request, responder| {
            let app = context.app_handle().clone();
            let settings = context.webview_label() == "settings";
            let drawer = context.webview_label() == "group-drawer";
            tauri::async_runtime::spawn_blocking(move || {
                let state = app.state::<State>();
                let response = tauri::http::Response::builder()
                    .header("X-Content-Type-Options", "nosniff")
                    .header(
                        "Content-Security-Policy",
                        "default-src 'none'; style-src 'unsafe-inline'; img-src data:",
                    );
                let asset = asset_path(request.uri()).and_then(|(path, policy)| {
                    let (mime, bytes) = match path.strip_prefix("drawer-backdrop/") {
                        Some(token) if drawer => {
                            group_drawer::backdrop(&app, token).map(|bmp| ("image/bmp", bmp))
                        }
                        Some(_) => Err("Drawer-only backdrop".into()),
                        None => asset_response(&state, &path, settings),
                    }?;
                    Ok((mime, bytes, policy))
                });
                let response = match asset {
                    Ok((mime, bytes, policy)) => response
                        .header("Cache-Control", policy)
                        .header(
                            "Access-Control-Allow-Origin",
                            if tauri::is_dev() {
                                app.config()
                                    .build
                                    .dev_url
                                    .as_ref()
                                    .expect("configured dev URL")
                                    .origin()
                                    .ascii_serialization()
                            } else {
                                "http://tauri.localhost".to_owned()
                            },
                        )
                        .header("Content-Type", mime)
                        .body(bytes),
                    Err(err) => {
                        eprintln!("Portable asset: {err}");
                        response
                            .status(404)
                            .header("Cache-Control", "no-store")
                            .body(Vec::new())
                    }
                };
                responder.respond(response.expect("asset response"));
            });
        })
        .plugin(tauri_plugin_single_instance::init(|app, _, _| {
            if let Some(state) = app.try_state::<State>() {
                state.reveal.store(true, Relaxed);
            }
        }))
        .setup(move |app| {
            // Tauri creates the configured WebView2 windows before invoking setup.
            if let Some(arguments) = startup_arguments {
                arguments.restore();
            }
            initialize(app).map_err(|error| error as Box<dyn std::error::Error>)
        })
        .on_menu_event(|app, event| {
            if let Some(action) = Action::from_id(event.id.as_ref()) {
                let app = app.clone();
                tauri::async_runtime::spawn(async move {
                    let result = match action {
                        Ok(action) => menu_action(&app, action).await,
                        Err(err) => Err(err),
                    };
                    if let Err(err) = result {
                        report(&app, err.to_string());
                    }
                });
            }
        })
        .on_window_event(|window, event| {
            if matches!(window.label(), "dock" | "group-drawer")
                && matches!(event, WindowEvent::Focused(false) | WindowEvent::Destroyed)
            {
                if let Err(err) =
                    crate::drag_session::cancel_owner(window.app_handle(), window.label())
                {
                    report(window.app_handle(), err.to_string());
                }
            }
            if window.label() == "drag-ghost" {
                return;
            }
            if window.label() == "group-drawer" {
                let app = window.app_handle();
                let result = match event {
                    WindowEvent::CloseRequested { api, .. } => {
                        api.prevent_close();
                        group_drawer::dismiss(app)
                    }
                    WindowEvent::Focused(false) => group_drawer::blur(app),
                    _ => Ok(()),
                };
                if let Err(err) = result {
                    report(app, err.to_string());
                }
                return;
            }
            if window.label() == "settings" {
                if let WindowEvent::Focused(true) = event {
                    if let Err(err) = group_drawer::dismiss(window.app_handle()) {
                        report(window.app_handle(), err.to_string());
                    }
                }
                if let WindowEvent::ThemeChanged(_) = event {
                    let theme = window.state::<State>().current().settings.settings_theme;
                    if theme == SettingsTheme::System {
                        if let Err(err) = sync_settings_background(window.app_handle(), theme) {
                            report(window.app_handle(), err.to_string());
                        }
                    }
                }
                if let WindowEvent::CloseRequested { api, .. } = event {
                    api.prevent_close();
                    request_close(window.app_handle(), false);
                }
                if matches!(event, WindowEvent::Resized(_) | WindowEvent::Moved(_)) {
                    if let Err(err) = window
                        .hwnd()
                        .map_err(Into::into)
                        .and_then(|hwnd| track_bounds(window.app_handle(), HWND(hwnd.0)))
                    {
                        report(window.app_handle(), err.to_string());
                    }
                }
                return;
            }
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                return;
            }
            if let WindowEvent::Focused(true) = event {
                // Explicit native activation (such as opening the context menu) can raise the dock.
                window
                    .state::<State>()
                    .interaction
                    .position_dirty
                    .store(true, Relaxed);
            }
        })
        .invoke_handler(tauri::generate_handler![
            crate::drag_session::drag_surface,
            crate::win32::dock_hit::dock_hit_regions,
            crate::drag_session::drag_session,
            edit_group,
            move_shortcut,
            pick_group_files,
            group_drawer::toggle_drawer,
            group_drawer::close_drawer,
            group_drawer::finish_drawer_close,
            group_drawer::drawer_view,
            group_drawer::drawer_activity,
            register_flush,
            finish_flush,
            snapshot,
            launch_item,
            reorder_items,
            manage_items,
            installed_apps,
            terminal_target,
            pick_target,
            open_target_location,
            dock_menu,
            remove_dragged_item,
            drag_dock,
            show_editor,
            settings_view,
            monitors,
            save_settings,
            export_backup,
            import_backup,
            save_item,
            set_drop_hover,
            pick_file,
            pick_folder,
            library_icons,
            import_font,
            delete_font,
        ]);
    let app = crate::win32::build_single_instance(builder, tauri::generate_context!())
        .expect("build RayDock");
    // The single-instance plugin has selected the primary. Run creates the webviews.
    app.manage(crate::drag_session::Drags::default());
    app.manage(group_drawer::Drawer::default());
    app.manage(State::load().expect("load RayDock state"));
    app.run(|_, _| {});
}

fn initialize(app: &mut tauri::App) -> Result<()> {
    let state = app.state::<State>();
    let mut config = Config::read_saved(&state.dir)?;
    sync_settings_background(app.handle(), config.settings.settings_theme)?;
    if let Err(err) = set_autostart(config.settings.autostart) {
        report(app.handle(), format!("无法同步随 Windows 启动设置：{err}"));
    } else if !tauri::is_dev() {
        // Retire the matching previous entry only after syncing RayDock's entry.
        if let Err(err) = remove_legacy_autostart(&state.dir) {
            report(app.handle(), format!("无法迁移旧版启动项：{err}"));
        }
    }
    if config
        .settings
        .custom_pos
        .is_some_and(|pos| pos.anchor == config::PositionAnchor::Window)
        && positioning::migrate_position(
            &mut config.settings,
            &config.items,
            &positioning::monitors()?,
        )
    {
        state.commit(app.handle(), config)?;
    }
    crate::drag_session::initialize(app.handle())?;
    for label in ["dock", "settings", "group-drawer"] {
        crate::win32::file_drop::install(
            app.get_webview_window(label)
                .ok_or("找不到拖放目标窗口。")?,
        )?;
    }
    tray::install(app.handle())?;
    autohide::start(app.handle().clone())?;
    let poll = app.handle().clone();
    std::thread::Builder::new()
        .name("recycle-bin".into())
        .spawn(move || {
            let mut startup = true;
            let mut last_error = None;
            loop {
                match tauri::async_runtime::block_on(sync_recycle_bin(
                    &poll,
                    &poll.state::<State>(),
                    startup,
                )) {
                    Ok(()) => {
                        startup = false;
                        last_error = None;
                    }
                    Err(err) => {
                        let message = format!("无法同步回收站图标：{err}");
                        if last_error.as_ref() != Some(&message) {
                            report(&poll, message.clone());
                            last_error = Some(message);
                        }
                    }
                }
                std::thread::sleep(Duration::from_millis(2500));
            }
        })?;
    let handle = app.handle().clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_secs(6)).await;
        repair_icons_in_background(handle).await;
    });
    Ok(())
}

#[cfg(test)]
mod drop_tests {
    use super::*;

    #[test]
    fn picker_directory_finds_nearest_existing_directory() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("target.exe");
        fs::write(&file, [])?;
        for path in [
            dir.path().to_owned(),
            file,
            dir.path().join("missing.exe"),
            dir.path().join("moved/subdir/target.exe"),
        ] {
            let input = format!("  {}  ", path.display());
            assert_eq!(picker_directory(Some(&input)), Some(dir.path()));
        }
        Ok(())
    }

    #[test]
    fn picker_directory_ignores_empty_and_non_file_targets() {
        assert_eq!(picker_directory(None), None);
        for target in ["", "   ", " https://example.com ", "shell:AppsFolder"] {
            assert_eq!(picker_directory(Some(target)), None);
        }
    }

    #[test]
    fn missing_child_icons_are_rebuilt_only_for_the_scanned_revision() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let id = Uuid::new_v4();
        let cache = dir.path().join(format!("{id}.png"));
        let mut config = Config::default();
        config.items = serde_json::from_value(serde_json::json!([{
            "kind":"group", "children":[{"kind":"shortcut", "id":id, "name":"A",
                "path":"cmd.exe", "args":"", "workingDir":"", "iconRevision":3, "customIcon":true}]
        }]))?;
        let scanned = config.shortcut(id)?.clone();
        fs::write(&cache, b"existing")?;
        assert!(!restore_missing_icon(&mut config, id, &scanned, &cache)?);
        fs::remove_file(&cache)?;
        assert!(restore_missing_icon(&mut config, id, &scanned, &cache)?);
        assert_eq!(config.shortcut(id)?.icon_revision, 4);
        assert!(!config.shortcut(id)?.custom_icon);
        assert!(!restore_missing_icon(&mut config, id, &scanned, &cache)?);
        Ok(())
    }

    #[test]
    fn failed_flush_blocks_settings_close_but_not_exit() {
        assert!(close_flush(false, "settings", Err("timeout".into())).is_err());
        for label in ["settings", "dock", "group-drawer", "settings bounds"] {
            assert!(close_flush(true, label, Err("timeout".into())).is_ok());
        }
    }

    #[test]
    fn deletion_confirmation_is_scoped_to_the_original_group() -> Result<()> {
        let mut config = Config::default();
        let id = Uuid::new_v4();
        config.items = serde_json::from_value(serde_json::json!([{
            "kind":"group", "id":id, "children":[{"kind":"shortcut", "id":Uuid::new_v4(),
                "name":"A", "path":"cmd.exe", "args":"", "workingDir":""}]
        }]))?;
        let original = config.group(id)?.clone();
        config.settings.custom_css = "updated".into();
        check_group_deletion(&config, id, &original)?;
        if let Item::Shortcut { id, .. } = &mut config.group_mut(id)?.children[0] {
            *id = Uuid::new_v4();
        }
        assert!(check_group_deletion(&config, id, &original).is_err());
        config.items.clear();
        assert!(check_group_deletion(&config, id, &original).is_err());
        Ok(())
    }

    #[test]
    fn library_policy_uses_decoded_paths_without_query_parameters() -> Result<()> {
        for uri in ["/library/a%20b.png?d=1", "/library%2Fa%20b.png?d=2"] {
            let uri = uri.parse()?;
            let (path, policy) = asset_path(&uri)?;
            assert_eq!(path, "library/a b.png");
            assert_eq!(policy, "private, max-age=3600");
        }
        assert_eq!(
            asset_path(&"/preview%2Fapp.exe?d=2".parse()?)?.1,
            "no-store"
        );
        Ok(())
    }

    #[test]
    fn previews_extract_unlocked_and_reuse_a_concurrent_cache_fill() -> Result<()> {
        let root = tempfile::tempdir()?;
        let assets = RwLock::new(());
        let result = preview_png(root.path(), &assets, "app", || {
            assert!(assets.try_write().is_ok());
            preview_png(root.path(), &assets, "app", || Ok(vec![1]))?;
            Ok(vec![2])
        })?;
        assert_eq!(result, [1]);
        assert_eq!(preview_png(root.path(), &assets, "app", || panic!())?, [1]);
        assert_eq!(fs::read_dir(root.path().join("cache/preview"))?.count(), 1);
        assert!(!root.path().join("icons").exists());
        Ok(())
    }

    #[test]
    fn startup_quotes_the_entire_executable_path() {
        assert_eq!(
            startup_command(Path::new(r"C:\Ray Dock\RayDock.exe")),
            r#""C:\Ray Dock\RayDock.exe""#
        );
    }

    #[test]
    fn startup_cleanup_only_matches_the_current_portable_directory() -> Result<()> {
        let root = tempfile::tempdir()?;
        let local = root.path().join("portable release");
        let other = root.path().join("other release");
        fs::create_dir(&local)?;
        fs::create_dir(&other)?;
        let target = local.join("previous-version.exe");
        let directory = local.canonicalize()?;
        assert!(is_sibling_startup_exe(
            &startup_command(&local.join("RayDock.exe")),
            &directory
        ));
        assert!(!is_sibling_startup_exe(
            &startup_command(&other.join("RayDock.exe")),
            &directory
        ));
        assert!(!is_sibling_startup_exe(r#""RayDock.exe""#, &directory));
        assert!(is_sibling_startup_exe(
            &format!("{} ", target.display()),
            &directory
        ));
        assert!(is_sibling_startup_exe(
            &format!("\"{}\"", target.display()),
            &directory
        ));
        assert!(!is_sibling_startup_exe(
            &other.join("previous-version.exe").display().to_string(),
            &directory,
        ));
        Ok(())
    }

    #[test]
    fn a_late_flush_ack_cannot_finish_the_next_request() {
        let (ack, _) = channel(1);
        let mut client = FlushClient {
            channel: Channel::new(|_| Ok(())),
            ack: Some((1, ack)),
        };
        assert!(client.take_ack(0).is_none());
        assert!(client.take_ack(1).is_some());
        assert!(client.take_ack(1).is_none());
    }

    #[test]
    fn recycle_sync_only_updates_stale_automatic_shortcuts_including_children() -> Result<()> {
        let new = Uuid::new_v4();
        let child = Uuid::new_v4();
        let ready = Uuid::new_v4();
        let bin = |id, path: &str, custom, full: Option<bool>| {
            serde_json::json!({
                "kind":"shortcut", "id": id, "name":"bin", "path":path, "args":"", "workingDir":"",
                "customIcon":custom, "iconRevision":7, "recycleBinFull":full
            })
        };
        let mut config = Config::default();
        config.items = serde_json::from_value(serde_json::json!([
            bin(new, launch::RECYCLE_BIN, false, None),
            bin(ready, launch::RECYCLE_BIN, false, Some(true)),
            bin(Uuid::new_v4(), launch::RECYCLE_BIN, true, None),
            bin(Uuid::new_v4(), "shell:Personal", false, None),
            { "kind":"group", "name":"group", "children":[
                bin(child, &launch::RECYCLE_BIN.to_lowercase(), false, Some(false))
            ] }
        ]))?;
        assert_eq!(bin_updates(&config, true), [new, child]);
        for id in [new, child] {
            let mut shortcut = config.shortcut(id)?.clone();
            shortcut.recycle_bin_full = Some(true);
            config.upsert_shortcut(id, shortcut);
        }
        assert!(bin_updates(&config, true).is_empty());
        assert_eq!(bin_updates(&config, false), [new, ready, child]);
        Ok(())
    }
    #[test]
    fn only_populated_groups_require_confirmation() {
        assert!(super::group_delete_prompt("工作", 0).is_none());
        assert!(super::group_delete_prompt("工作", 2)
            .unwrap()
            .contains("2 个快捷方式"));
    }
    #[test]
    fn dropped_link_retains_custom_icon_and_launch_after_deletion() -> Result<()> {
        use crate::icon_extract::{extract, tests::save_link};
        let root = tempfile::tempdir()?;
        let dir = root.path();
        let target = dir.join("host.exe");
        fs::write(&target, [])?;
        let link = dir.join("Work Profile.lnk");
        save_link(&link, &target, "--vm  2", dir, true)?;
        let (item, png) = dropped_shortcut(&link, extract(&link)?);
        fs::remove_file(link)?;
        assert_eq!(item.name, "Work Profile");
        assert_eq!(fs::canonicalize(&item.path)?, target.canonicalize()?);
        assert_eq!(item.args, "--vm  2");
        assert_eq!(fs::canonicalize(&item.working_dir)?, dir.canonicalize()?);
        launch::validate(&item.path, &item.working_dir, &item.args)?;
        assert!(item.custom_icon);
        assert_eq!(item.icon_revision, 1);
        let ico = Path::new(env!("CARGO_MANIFEST_DIR")).join("icons/icon.ico");
        assert_eq!(png?, extract(&ico)?.png?);
        Ok(())
    }

    #[test]
    fn dropped_folder_link_survives_deletion_without_a_custom_icon() -> Result<()> {
        use crate::icon_extract::{extract, tests::save_link};
        let root = tempfile::tempdir()?;
        let dir = root.path();
        let target = dir.join("Documents");
        fs::create_dir(&target)?;
        let link = dir.join("My Files.lnk");
        save_link(&link, &target, "", dir, false)?;
        let (item, png) = dropped_shortcut(&link, extract(&link)?);
        fs::remove_file(link)?;
        assert_eq!(item.name, "My Files");
        assert_eq!(fs::canonicalize(&item.path)?, target.canonicalize()?);
        launch::validate(&item.path, &item.working_dir, &item.args)?;
        assert!(png.is_ok());
        assert!(!item.custom_icon);
        Ok(())
    }

    #[test]
    fn unresolved_drop_keeps_link_without_forwarding_arguments() -> Result<()> {
        use crate::icon_extract::{extract, tests::save_link};
        let root = tempfile::tempdir()?;
        let dir = root.path();
        let link = dir.join("Missing.lnk");
        save_link(&link, &dir.join("missing.exe"), "--vm 2", dir, true)?;
        let (item, png) = dropped_shortcut(&link, extract(&link)?);
        assert_eq!(item.name, "Missing");
        assert_eq!(Path::new(&item.path), link);
        assert!(item.args.is_empty() && item.working_dir.is_empty());
        assert!(png.is_ok());
        Ok(())
    }

    #[test]
    fn duplicate_drop_paths_share_one_key_across_batches() {
        let mut seen = HashSet::from([config::target_key(r"C:\Tools\FineReader.exe", "")]);
        assert!(!seen.insert(config::target_key("c:/tools/FINEREADER.EXE", "")));
        assert!(seen.insert(config::target_key(r"C:\Other\FineReader.exe", "")));
        assert!(!seen.insert(config::target_key(r"c:\other\FineReader.exe", "")));
        assert!(seen.insert(config::target_key(r"C:\Other\FineReader.exe", "--vm 1")));
    }

    #[test]
    fn drop_names_keep_documents_and_dotted_folder_names() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let dir = temp.path().join("Tools.exe");
        fs::create_dir(&dir)?;
        for (path, expected) in [
            (dir.as_path(), "Tools.exe"),
            (Path::new("FineReader.EXE"), "FineReader"),
            (Path::new("Office link.lnk"), "Office link"),
            (Path::new("Docs.url"), "Docs"),
            (Path::new("notes.txt"), "notes.txt"),
        ] {
            assert_eq!(dropped_name(path).as_deref(), Some(expected));
        }
        Ok(())
    }

    #[test]
    fn multiple_drops_preserve_order_at_the_hit_slot_and_append_on_missing_anchor() -> Result<()> {
        let mut config = Config::default();
        let anchor = Uuid::new_v4();
        config.items = vec![Item::Separator { id: anchor }];
        let mut expected = Vec::new();
        for (name, before) in [
            ("first", Some(anchor)),
            ("second", Some(anchor)),
            ("edge", None),
            ("removed", Some(Uuid::new_v4())),
        ] {
            let id = Uuid::new_v4();
            let shortcut = serde_json::from_value(serde_json::json!({
                "name":name,"path":name,"args":"","workingDir":""
            }))?;
            assert!(config.insert_import(None, before, id, shortcut)?);
            expected.push(id);
        }
        expected.insert(2, anchor);
        assert_eq!(
            config.items.iter().map(Item::id).collect::<Vec<_>>(),
            expected
        );
        Ok(())
    }
    #[test]
    fn menu_excludes_shelf_moves_duplicate_menus_and_hover() {
        let interaction = Interaction::default();
        interaction.moving.store(true, Release);
        assert!(!interaction.begin_menu());
        interaction.moving.store(false, Release);
        assert!(interaction.begin_menu());
        assert!(!interaction.begin_menu());
        assert!(!interaction.allows_drawer_hover(false));
        interaction.menu.store(false, Release);
        assert!(interaction.allows_drawer_hover(false));
    }

    #[test]
    fn spring_open_requires_a_file_drag_and_yields_to_other_dock_interactions() {
        let interaction = Interaction::default();
        assert!(interaction.allows_drawer_hover(false));
        assert!(!interaction.allows_drawer_hover(true));
        interaction.dropping.store(true, Relaxed);
        assert!(interaction.allows_drawer_hover(true));
        assert!(!interaction.allows_drawer_hover(false));
        for blocked in [
            &interaction.menu,
            &interaction.moving,
            &interaction.reordering,
        ] {
            blocked.store(true, Relaxed);
            assert!(!interaction.allows_drawer_hover(true));
            blocked.store(false, Relaxed);
        }
    }
}
