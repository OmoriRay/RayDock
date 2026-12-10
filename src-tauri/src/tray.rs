use crate::{app, config::Result};
use tauri::{
    menu::{Menu, MenuItem},
    tray::TrayIconBuilder,
    AppHandle,
};

pub fn install(app: &AppHandle) -> Result<()> {
    let preferences = MenuItem::with_id(app, "settings", "打开设置", true, None::<&str>)?;
    let exit = MenuItem::with_id(app, "exit", "退出 RayDock", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&preferences, &exit])?;
    TrayIconBuilder::with_id("raydock")
        .icon(app.default_window_icon().expect("application icon").clone())
        .tooltip("RayDock")
        .menu(&menu)
        .show_menu_on_left_click(true)
        .on_menu_event(|app, event| match event.id.as_ref() {
            "settings" => {
                if let Err(err) = app::show_preferences(app) {
                    app::report(app, err.to_string());
                }
            }
            "exit" => app::request_close(app, true),
            _ => {}
        })
        .build(app)?;
    Ok(())
}
