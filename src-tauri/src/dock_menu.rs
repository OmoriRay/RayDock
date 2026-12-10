use crate::{
    config::{Item, Result, Settings},
    launch,
    menu_icons::Icon,
};
use serde::{Deserialize, Serialize};
use tauri::{
    menu::{CheckMenuItem, IconMenuItem, IconMenuItemBuilder, Menu, PredefinedMenuItem, Submenu},
    AppHandle, Wry,
};
use uuid::Uuid;

#[derive(Clone, Copy, Serialize, Deserialize)]
pub enum Action {
    System(SystemAction, bool),
    MoveOut(Uuid),
    Edit(Uuid),
    Open(Uuid),
    Location(Uuid),
    Admin(Uuid),
    Delete(Uuid),
    Divider(Uuid),
    Refresh(Uuid),
    Relocate(Uuid),
    Add,
    AutoHide,
    Lock,
    Settings,
    Skin,
    Exit,
}

impl Action {
    fn menu_id(self) -> Result<String> {
        Ok(format!("dock/{}", serde_json::to_string(&self)?))
    }

    pub fn from_id(id: &str) -> Option<Result<Self>> {
        id.strip_prefix("dock/")
            .map(|s| Ok(serde_json::from_str(s)?))
    }

    fn item(
        self,
        app: &AppHandle,
        label: &str,
        icon: Icon,
        enabled: bool,
    ) -> Result<IconMenuItem<Wry>> {
        Ok(IconMenuItemBuilder::with_id(self.menu_id()?, label)
            .icon(icon.image())
            .enabled(enabled)
            .build(app)?)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum SystemAction {
    EmptyBin,
    About,
    Devices,
    Disks,
    Computer,
    Network,
    Programs,
}

impl SystemAction {
    fn for_target(path: &str) -> &'static [Self] {
        use SystemAction::*;
        const ENTRIES: &[(&str, &[SystemAction])] = &[
            (launch::RECYCLE_BIN, &[EmptyBin]),
            (
                "shell:::{20D04FE0-3AEA-1069-A2D8-08002B30309D}",
                &[About, Devices, Disks, Computer],
            ),
            ("shell:::{F02C1A0D-BE21-4350-88B0-7367FC96EF3C}", &[Network]),
            (
                "shell:::{26EE0668-A00A-44D7-9371-BEB064C98683}",
                &[Programs],
            ),
        ];
        ENTRIES
            .iter()
            .find(|(key, _)| path.trim().eq_ignore_ascii_case(key))
            .map_or(&[], |(_, actions)| *actions)
    }

    pub fn target(self) -> Option<&'static str> {
        Some(match self {
            Self::EmptyBin => return None,
            Self::About => "ms-settings:about",
            Self::Devices => "devmgmt.msc",
            Self::Disks => "diskmgmt.msc",
            Self::Computer => "compmgmt.msc",
            Self::Network => "ms-settings:network",
            Self::Programs => "appwiz.cpl",
        })
    }

    fn presentation(self) -> (&'static str, Icon) {
        match self {
            Self::EmptyBin => ("清空回收站", Icon::Trash),
            Self::About => ("系统属性", Icon::Gear),
            Self::Devices => ("设备管理器", Icon::PanelControl),
            Self::Disks => ("磁盘管理", Icon::Folder),
            Self::Computer => ("计算机管理", Icon::Shield),
            Self::Network => ("网络设置", Icon::Gear),
            Self::Programs => ("卸载或更改程序", Icon::MoreActions),
        }
    }
}

// None represents the separator between target-specific and management actions.
fn shortcut_entries(
    id: Uuid,
    path: &str,
    drawer: bool,
    broken: bool,
) -> Vec<Option<(Action, &'static str, Icon, bool)>> {
    let mut entries = Vec::new();
    for &action in SystemAction::for_target(path) {
        let (label, icon) = action.presentation();
        entries.push(Some((Action::System(action, drawer), label, icon, true)));
    }
    if drawer
        && (std::path::Path::new(path).is_absolute() || launch::resolve_command(path).is_some())
    {
        entries.push(Some((
            Action::Admin(id),
            "以管理员身份运行",
            Icon::Shield,
            !broken && launch::can_elevate(path),
        )));
        entries.push(Some((
            Action::Location(id),
            "打开目标所在位置",
            Icon::Folder,
            !broken,
        )));
    }
    if !entries.is_empty() {
        entries.push(None);
    }
    if drawer {
        entries.extend([
            Some((Action::Edit(id), "编辑快捷方式", Icon::Edit, true)),
            Some((Action::MoveOut(id), "移出分组", Icon::Folder, true)),
            Some((Action::Delete(id), "移除快捷方式", Icon::Trash, true)),
        ]);
    }
    entries
}

pub fn build(
    app: &AppHandle,
    item: Option<&Item>,
    settings: &Settings,
    broken: bool,
    drawer: bool,
) -> Result<Menu<Wry>> {
    let menu = Menu::new(app)?;
    let separator = || PredefinedMenuItem::separator(app);
    match item {
        Some(Item::Shortcut { id, shortcut }) => {
            let id = *id;
            for entry in shortcut_entries(id, &shortcut.path, drawer, broken) {
                if let Some((action, label, icon, enabled)) = entry {
                    let enabled = enabled
                        && (!matches!(action, Action::System(SystemAction::EmptyBin, _))
                            || launch::bin_has_items().unwrap_or_else(|err| {
                                eprintln!("Recycle Bin query: {err}");
                                false
                            }));
                    menu.append(&action.item(app, label, icon, enabled)?)?;
                } else {
                    menu.append(&separator()?)?;
                }
            }
            if drawer {
                return Ok(menu);
            }
            let local = !launch::is_url(&shortcut.path);
            menu.append(&Action::Edit(id).item(app, "编辑快捷方式(&M)", Icon::Edit, true)?)?;
            let more = Submenu::new_with_icon(
                app,
                "更多快捷方式操作",
                true,
                Some(Icon::MoreActions.image()),
            )?;
            more.append_items(&[
                &Action::Open(id).item(app, "打开(&O)", Icon::Play, true)?,
                &Action::Location(id).item(
                    app,
                    "打开目标所在位置(&L)",
                    Icon::Folder,
                    std::path::Path::new(&shortcut.path).is_absolute(),
                )?,
                &Action::Admin(id).item(
                    app,
                    "以管理员身份运行(&A)",
                    Icon::Shield,
                    !broken && launch::can_elevate(&shortcut.path),
                )?,
                &Action::Delete(id).item(app, "从 Dock 移除(&D)", Icon::Trash, true)?,
                &separator()?,
                &Action::Divider(id).item(app, "添加分隔符", Icon::Divider, true)?,
                &Action::Refresh(id).item(
                    app,
                    "刷新当前图标(&R)",
                    Icon::Refresh,
                    local && !broken,
                )?,
            ])?;
            if broken {
                more.append(&Action::Relocate(id).item(
                    app,
                    "重新定位目标…",
                    Icon::Folder,
                    true,
                )?)?;
            }
            menu.append_items(&[&more, &separator()?])?;
        }
        Some(Item::Group { id, .. }) => {
            menu.append(&Action::Edit(*id).item(app, "编辑分组", Icon::Edit, true)?)?;
            menu.append(&Action::Delete(*id).item(app, "移除分组", Icon::Trash, true)?)?;
        }
        Some(Item::Separator { id }) => {
            menu.append(&Action::Delete(*id).item(app, "移除分隔符(&D)", Icon::Trash, true)?)?
        }
        None => menu.append(&Action::Add.item(app, "添加快捷方式(&M)", Icon::Add, true)?)?,
    }
    let controls = Submenu::with_items(
        app,
        "Dock 显示设置",
        true,
        &[
            &CheckMenuItem::with_id(
                app,
                Action::AutoHide.menu_id()?,
                "自动隐藏(&H)",
                true,
                settings.auto_hide,
                None::<&str>,
            )?,
            &CheckMenuItem::with_id(
                app,
                Action::Lock.menu_id()?,
                "锁定面板(&L)",
                true,
                settings.position_locked,
                None::<&str>,
            )?,
        ],
    )?;
    controls.set_icon(Some(Icon::PanelControl.image()))?;
    menu.append_items(&[
        &controls,
        &separator()?,
        &Action::Settings.item(app, "设置(&S)", Icon::Gear, true)?,
        &Action::Skin.item(app, "外观(&T)", Icon::Shirt, true)?,
        &separator()?,
        &Action::Exit.item(app, "退出(&X)", Icon::Power, true)?,
    ])?;
    Ok(menu)
}

#[cfg(test)]
mod tests {
    use super::SystemAction;
    use super::SystemAction::*;
    #[test]
    fn drawer_menu_has_only_applicable_actions_and_one_section_boundary() {
        for (target, prefix) in [
            (
                "shell:::{645FF040-5081-101B-9F08-00AA002F954E}",
                vec!["清空回收站", "|"],
            ),
            (
                r"C:\Windows\notepad.exe",
                vec!["以管理员身份运行", "打开目标所在位置", "|"],
            ),
            ("ms-settings:", vec![]),
            ("shell:Desktop", vec![]),
        ] {
            let mut expected = prefix;
            expected.extend(["编辑快捷方式", "移出分组", "移除快捷方式"]);
            let entries = super::shortcut_entries(uuid::Uuid::nil(), target, true, false);
            let labels: Vec<_> = entries
                .into_iter()
                .map(|entry| {
                    entry.map_or("|", |(action, label, _, _)| {
                        assert!(!matches!(action, super::Action::Open(_)));
                        label
                    })
                })
                .collect();
            assert_eq!(labels, expected, "{target}");
        }
    }

    #[test]
    fn shell_menu_targets_are_exact_and_case_insensitive() {
        for (clsid, expected) in [
            ("645ff040-5081-101b-9f08-00aa002f954e", &[EmptyBin][..]),
            (
                "20d04fe0-3aea-1069-a2d8-08002b30309d",
                &[About, Devices, Disks, Computer],
            ),
            ("f02c1a0d-be21-4350-88b0-7367fc96ef3c", &[Network]),
            ("26ee0668-a00a-44d7-9371-beb064c98683", &[Programs]),
        ] {
            assert_eq!(
                SystemAction::for_target(&format!("ShElL:::{{{clsid}}}")),
                expected
            );
        }
        assert!(SystemAction::for_target("Explorer.EXE").is_empty());
    }
}
