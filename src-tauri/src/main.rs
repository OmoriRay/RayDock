#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod backup;
mod config;
mod dock_menu;
mod drag_session;
mod drawer_backdrop;
mod fonts;
mod group_drawer;
mod icon_extract;
mod icon_library;
mod launch;
mod menu_icons;
mod settings_window;
mod tray;
mod win32;

fn main() {
    app::run(win32::webview::configure_startup());
}
