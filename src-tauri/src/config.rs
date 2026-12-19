use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::{
    fs, io,
    path::{Path, PathBuf},
};
use uuid::Uuid;

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "kebab-case")]
pub enum Skin {
    #[default]
    PerspectiveGlass,
    MacosFrosted,
    LiquidGlass,
    FloatingMinimal,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ShelfShape {
    #[default]
    Perspective,
    Capsule,
    None,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ShelfMaterial {
    #[default]
    Crystal,
    Frosted,
    Liquid,
}

impl Skin {
    fn axes(self) -> (ShelfShape, ShelfMaterial) {
        match self {
            Self::PerspectiveGlass => (ShelfShape::Perspective, ShelfMaterial::Crystal),
            Self::MacosFrosted => (ShelfShape::Capsule, ShelfMaterial::Frosted),
            Self::LiquidGlass => (ShelfShape::Capsule, ShelfMaterial::Liquid),
            Self::FloatingMinimal => (ShelfShape::None, ShelfMaterial::Crystal),
        }
    }

    fn from_axes(shape: ShelfShape, material: ShelfMaterial) -> Self {
        match (shape, material) {
            (ShelfShape::Perspective, _) => Self::PerspectiveGlass,
            (ShelfShape::None, _) => Self::FloatingMinimal,
            (ShelfShape::Capsule, ShelfMaterial::Liquid) => Self::LiquidGlass,
            (ShelfShape::Capsule, _) => Self::MacosFrosted,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Edge {
    #[default]
    Bottom,
    Top,
    Left,
    Right,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum IconShape {
    Default,
    Rounded,
    Circle,
}

fn default_icon_shape() -> IconShape {
    IconShape::Default
}

pub fn deserialize_icon_radius<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<Option<u16>, D::Error> {
    Ok(Option::<u16>::deserialize(deserializer)?.map(|radius| radius.min(32)))
}

impl Edge {
    pub fn vertical(self) -> bool {
        matches!(self, Self::Left | Self::Right)
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum ZOrder {
    #[default]
    AlwaysOnTop,
    SmartAvoid,
    DesktopOnly,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(remote = "Self", default, rename_all = "camelCase")]
pub struct Settings {
    pub settings_theme: SettingsTheme,
    #[serde(alias = "ui_font")]
    pub ui_font: UiFont,
    #[serde(default)]
    pub custom_font: Option<String>,
    #[serde(default)]
    pub custom_css: String,
    pub skin: Skin,
    #[serde(default)]
    pub shelf_shape: ShelfShape,
    #[serde(default)]
    pub shelf_material: ShelfMaterial,
    pub icon_size: u32,
    pub gap: u32,
    pub opacity: f64,
    pub icon_opacity: f64,
    #[serde(default = "default_icon_shape")]
    pub icon_shape: IconShape,
    pub icon_radius: u32,
    pub dock_radius: u32,
    pub magnification_enabled: bool,
    pub magnification_scale: f64,
    pub magnification_range: f64,
    pub magnification_lift: u32,
    pub edge: Edge,
    #[serde(default = "default_edge_offset")]
    pub edge_offset: f64,
    pub monitor: Option<String>,
    pub position_locked: bool,
    pub custom_pos: Option<ScreenPosition>,
    pub z_order: ZOrder,
    pub auto_hide: bool,
    pub trigger_delay: u32,
    pub leave_debounce: u32,
    pub fullscreen_suppress: bool,
    pub autostart: bool,
    pub library_path: PathBuf,
    #[serde(default)]
    pub app_scan_dirs: Vec<PathBuf>,
}

impl<'de> Deserialize<'de> for Settings {
    fn deserialize<D: serde::Deserializer<'de>>(de: D) -> std::result::Result<Self, D::Error> {
        let fields = Map::<String, Value>::deserialize(de)?;
        let has_shape = fields.contains_key("shelfShape");
        let has_material = fields.contains_key("shelfMaterial");
        let mut settings =
            Self::deserialize(Value::Object(fields)).map_err(serde::de::Error::custom)?;
        let (shape, material) = settings.skin.axes();
        if !has_shape {
            settings.shelf_shape = shape;
        }
        if !has_material {
            settings.shelf_material = material;
        }
        settings.skin = Skin::from_axes(settings.shelf_shape, settings.shelf_material);
        Ok(settings)
    }
}

impl Serialize for Settings {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        let skin = Skin::from_axes(self.shelf_shape, self.shelf_material);
        Self::serialize(
            &Self {
                skin,
                ..self.clone()
            },
            serializer,
        )
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum UiFont {
    #[default]
    Modern,
    System,
    Rounded,
    Serif,
    Mono,
    Custom,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum SettingsTheme {
    #[default]
    Light,
    Dark,
    System,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum SettingsUpdate {
    Patch { patch: Map<String, Value> },
    Reset {},
}

impl SettingsUpdate {
    fn apply(self, current: &Settings) -> Result<Settings> {
        let settings = match self {
            Self::Patch { patch } => {
                let reposition = ["edgeOffset", "edge", "monitor"]
                    .iter()
                    .any(|key| patch.contains_key(*key));
                let mut fields = serde_json::to_value(current)?;
                let fields_map = fields.as_object_mut().expect("settings object");
                if patch.contains_key("skin") {
                    for axis in ["shelfShape", "shelfMaterial"] {
                        if !patch.contains_key(axis) {
                            fields_map.remove(axis);
                        }
                    }
                }
                for (key, value) in patch {
                    let field = fields_map
                        .get_mut(&key)
                        .ok_or_else(|| format!("未知的 Dock 设置：{key}"))?;
                    *field = value;
                }
                let mut next: Settings = serde_json::from_value(fields)?;
                if reposition {
                    next.custom_pos = None;
                }
                next
            }
            Self::Reset {} => Settings::default(),
        };
        settings.validate()?;
        Ok(settings)
    }
}

#[derive(Clone, Copy, Deserialize, Serialize)]
pub struct ScreenPosition {
    pub x: i32,
    pub y: i32,
    #[serde(default)]
    pub anchor: PositionAnchor,
}

#[derive(Clone, Copy, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PositionAnchor {
    #[default]
    Window,
    Rail,
}

fn default_edge_offset() -> f64 {
    2.0
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            settings_theme: SettingsTheme::Light,
            ui_font: UiFont::Modern,
            custom_font: None,
            custom_css: String::new(),
            skin: Skin::default(),
            shelf_shape: ShelfShape::default(),
            shelf_material: ShelfMaterial::default(),
            icon_size: 52,
            gap: 10,
            opacity: 0.82,
            icon_opacity: 1.0,
            icon_shape: default_icon_shape(),
            icon_radius: 12,
            dock_radius: 18,
            magnification_enabled: true,
            magnification_scale: 1.45,
            magnification_range: 2.4,
            magnification_lift: 10,
            edge: Edge::default(),
            edge_offset: default_edge_offset(),
            monitor: None,
            position_locked: true,
            custom_pos: None,
            z_order: ZOrder::default(),
            auto_hide: false,
            trigger_delay: 180,
            leave_debounce: 420,
            fullscreen_suppress: true,
            autostart: false,
            library_path: PathBuf::new(),
            app_scan_dirs: Vec::new(),
        }
    }
}

impl Settings {
    pub fn validate(&self) -> Result<()> {
        if self.custom_css.len() > 65_536 {
            return Err("自定义 CSS 不能超过 64 KB（65,536 字节）。".into());
        }
        if !(32..=96).contains(&self.icon_size)
            || self.gap > 28
            || !(0.0..=1.0).contains(&self.opacity)
            || !(0.2..=1.0).contains(&self.icon_opacity)
            || self.icon_radius > 32
            || self.dock_radius > 32
            || !(1.0..=1.85).contains(&self.magnification_scale)
            || !(1.0..=4.5).contains(&self.magnification_range)
            || self.magnification_lift > 24
            || !(0.0..=30.0).contains(&self.edge_offset)
            || self.trigger_delay > 2000
            || self.leave_debounce > 3000
        {
            return Err("有一项 Dock 设置超出了允许范围。".into());
        }
        if let Some(file) = &self.custom_font {
            crate::fonts::mime(file)?;
        }
        if !self.library_path.as_os_str().is_empty() && !self.library_path.is_absolute() {
            return Err("图标库须使用文件夹的绝对路径。".into());
        }
        if self
            .app_scan_dirs
            .iter()
            .any(|dir| dir.as_os_str().is_empty() || !dir.is_absolute())
        {
            return Err("应用扫描目录须使用文件夹的绝对路径。".into());
        }
        Ok(())
    }
}

#[derive(Clone, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Shortcut {
    pub name: String,
    pub path: String,
    pub working_dir: String,
    pub args: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub run_as_admin: bool,
    #[serde(default)]
    pub icon_revision: u64,
    #[serde(default)]
    pub custom_icon: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recycle_bin_full: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon_shape: Option<IconShape>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_icon_radius"
    )]
    pub icon_radius: Option<u16>,
}

#[derive(Clone, Deserialize, Serialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Item {
    Shortcut {
        id: Uuid,
        #[serde(flatten)]
        shortcut: Shortcut,
    },
    Group {
        #[serde(default = "Uuid::new_v4")]
        id: Uuid,
        #[serde(flatten)]
        group: Group,
    },
    Separator {
        id: Uuid,
    },
}

#[derive(Clone, Default, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Group {
    #[serde(default)]
    pub name: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "icon_filename"
    )]
    pub icon: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon_shape: Option<IconShape>,
    #[serde(default, deserialize_with = "read_children")]
    pub children: Vec<Item>,
}

// The portable format stores a cache filename. Keep filesystem operations typed by UUID.
mod icon_filename {
    use super::*;
    pub fn serialize<S: serde::Serializer>(
        id: &Option<Uuid>,
        s: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        id.map(|id| format!("{id}.png")).serialize(s)
    }
    pub fn deserialize<'de, D: serde::Deserializer<'de>>(
        d: D,
    ) -> std::result::Result<Option<Uuid>, D::Error> {
        Option::<String>::deserialize(d)?
            .filter(|name| !name.is_empty())
            .map(|name| {
                let stem = name
                    .strip_suffix(".png")
                    .ok_or_else(|| serde::de::Error::custom("无效的分组图标文件名。"))?;
                Uuid::parse_str(stem).map_err(serde::de::Error::custom)
            })
            .transpose()
    }
}

fn read_children<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> std::result::Result<Vec<Item>, D::Error> {
    let items = Vec::<Item>::deserialize(d)?;
    if items.iter().any(|i| i.shortcut().is_none()) {
        return Err(serde::de::Error::custom("分组仅可包含快捷方式。"));
    }
    Ok(items)
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ItemAction {
    AddGroup,
    AddSeparator,
    Move {
        group: Option<Uuid>,
        before: Option<Uuid>,
    },
    Delete,
    Shape {
        shape: Option<IconShape>,
    },
    Admin {
        enabled: bool,
    },
}

impl Item {
    pub fn id(&self) -> Uuid {
        match self {
            Self::Shortcut { id, .. } | Self::Separator { id } | Self::Group { id, .. } => *id,
        }
    }

    pub fn shortcut(&self) -> Option<&Shortcut> {
        match self {
            Self::Shortcut { shortcut, .. } => Some(shortcut),
            _ => None,
        }
    }
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Config {
    pub schema_version: u32,
    pub settings: Settings,
    pub items: Vec<Item>,
    #[serde(
        default,
        deserialize_with = "read_window_state",
        skip_serializing_if = "Option::is_none"
    )]
    pub settings_window: Option<SettingsWindowState>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct SettingsWindowState {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub maximized: bool,
}

fn read_window_state<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<Option<SettingsWindowState>, D::Error> {
    Ok(
        Option::<Value>::deserialize(deserializer)?.and_then(|value| {
            serde_json::from_value(value)
                .map_err(|err| eprintln!("忽略无效的设置窗口位置：{err}"))
                .ok()
        }),
    )
}

impl Default for Config {
    fn default() -> Self {
        Self {
            schema_version: 1,
            settings: Settings::default(),
            items: Vec::new(),
            settings_window: None,
        }
    }
}

impl Config {
    pub fn load(dir: &Path) -> Result<Self> {
        fs::create_dir_all(dir.join("icons"))?;
        fs::create_dir_all(dir.join("fonts"))?;
        let file = dir.join("config.json");
        let bytes = match fs::read(&file) {
            Ok(bytes) => Some(bytes),
            Err(err) if err.kind() == io::ErrorKind::NotFound => None,
            Err(err) => return Err(err.into()),
        };
        if let Some(bytes) = bytes {
            match Self::parse(&bytes) {
                Ok(config) => {
                    // Serde assigns UUIDs to legacy groups. Persist them before any disk reread.
                    if config
                        .items
                        .iter()
                        .any(|item| matches!(item, Item::Group { .. }))
                        && serde_json::from_slice::<Value>(&bytes)?["items"]
                            .as_array()
                            .is_some_and(|items| items.iter().any(|item| item.get("id").is_none()))
                    {
                        config.save(dir)?;
                    }
                    return Ok(config);
                }
                Err(err) => {
                    atomic_write(&dir.join("config.json.bak"), |file| {
                        io::Write::write_all(file, &bytes)?;
                        Ok(())
                    })?;
                    eprintln!("配置无效，已备份为 config.json.bak：{err}");
                }
            }
        }
        let config = Self::default();
        config.save(dir)?;
        Ok(config)
    }

    fn parse(bytes: &[u8]) -> Result<Self> {
        let config: Self = serde_json::from_slice(bytes)?;
        config.validate()?;
        Ok(config)
    }

    fn validate(&self) -> Result<()> {
        if self.schema_version != 1 {
            return Err(format!("不支持配置文件版本 {}。", self.schema_version).into());
        }
        self.settings.validate()?;
        let mut ids = std::collections::HashSet::new();
        if self.all_items().any(|item| !ids.insert(item.id())) {
            return Err("配置包含重复的项目 ID。".into());
        }
        Ok(())
    }

    // Portable settings can also be edited on disk while the app is running.
    pub fn read_saved(dir: &Path) -> Result<Self> {
        Self::parse(&fs::read(dir.join("config.json"))?)
    }

    pub fn with_settings_update(dir: &Path, update: SettingsUpdate) -> Result<Self> {
        let mut config = Self::read_saved(dir)?;
        config.settings = update.apply(&config.settings)?;
        Ok(config)
    }

    pub fn save(&self, dir: &Path) -> Result<()> {
        self.validate()?;
        atomic_write(&dir.join("config.json"), |file| {
            serde_json::to_writer_pretty(file, self)?;
            Ok(())
        })
    }

    pub fn group(&self, id: Uuid) -> Result<&Group> {
        self.items
            .iter()
            .find_map(|i| match i {
                Item::Group { id: key, group } if *key == id => Some(group),
                _ => None,
            })
            .ok_or_else(|| "分组已不存在。".into())
    }

    pub fn group_mut(&mut self, id: Uuid) -> Result<&mut Group> {
        self.items
            .iter_mut()
            .find_map(|i| match i {
                Item::Group { id: key, group } if *key == id => Some(group),
                _ => None,
            })
            .ok_or_else(|| "分组已不存在。".into())
    }

    pub fn all_items(&self) -> impl Iterator<Item = &Item> {
        self.items.iter().flat_map(|item| {
            std::iter::once(item).chain(match item {
                Item::Group { group, .. } => group.children.as_slice(),
                _ => &[],
            })
        })
    }

    pub fn parent(&self, id: Uuid) -> Option<Uuid> {
        self.items.iter().find_map(|i| match i {
            Item::Group { id: key, group } if group.children.iter().any(|c| c.id() == id) => {
                Some(*key)
            }
            _ => None,
        })
    }

    pub fn siblings(&mut self, group: Option<Uuid>) -> Result<&mut Vec<Item>> {
        match group {
            Some(id) => Ok(&mut self.group_mut(id)?.children),
            None => Ok(&mut self.items),
        }
    }

    pub fn move_dragged_shortcut(
        &mut self,
        id: Uuid,
        source: Option<Uuid>,
        dest: Option<Uuid>,
        before: Option<Uuid>,
    ) -> Result<()> {
        if self.settings.position_locked || self.parent(id) != source {
            return Err("拖动的项目已更改。".into());
        }
        self.move_shortcut(id, dest, before)
    }

    pub fn move_shortcut(
        &mut self,
        id: Uuid,
        dest: Option<Uuid>,
        before: Option<Uuid>,
    ) -> Result<()> {
        self.shortcut(id)?;
        let parent = self.parent(id);
        if before == Some(id) && parent == dest {
            return Ok(());
        }
        let target = self.siblings(dest)?;
        if before.is_some_and(|anchor| !target.iter().any(|i| i.id() == anchor)) {
            return Err("目标位置已更改。".into());
        }
        let source = self.siblings(parent)?;
        let index = source
            .iter()
            .position(|i| i.id() == id)
            .ok_or("快捷方式已不存在。")?;
        let item = source.remove(index);
        let target = self.siblings(dest)?;
        let index = before
            .and_then(|a| target.iter().position(|i| i.id() == a))
            .unwrap_or(target.len());
        target.insert(index, item);
        Ok(())
    }

    pub fn shortcut(&self, id: Uuid) -> Result<&Shortcut> {
        self.all_items()
            .find(|item| item.id() == id)
            .and_then(Item::shortcut)
            .ok_or_else(|| "此快捷方式已不存在。".into())
    }

    pub fn upsert_shortcut(&mut self, id: Uuid, shortcut: Shortcut) {
        let item = Item::Shortcut { id, shortcut };
        let parent = self.parent(id);
        let siblings = self.siblings(parent).expect("existing parent");
        if let Some(slot) = siblings.iter_mut().find(|existing| existing.id() == id) {
            *slot = item;
        } else {
            siblings.push(item);
        }
    }

    pub fn insert_import(
        &mut self,
        group: Option<Uuid>,
        before: Option<Uuid>,
        id: Uuid,
        shortcut: Shortcut,
    ) -> Result<bool> {
        let siblings = self.siblings(group)?;
        let key = target_key(&shortcut.path, &shortcut.args);
        if siblings
            .iter()
            .filter_map(Item::shortcut)
            .any(|s| target_key(&s.path, &s.args) == key)
        {
            return Ok(false);
        }
        let index = match before {
            Some(anchor) => match siblings.iter().position(|item| item.id() == anchor) {
                Some(index) => index,
                None if group.is_some() => return Err("分组内的投放位置已更改。".into()),
                None => siblings.len(),
            },
            None => siblings.len(),
        };
        siblings.insert(index, Item::Shortcut { id, shortcut });
        Ok(true)
    }

    fn move_selection(
        &mut self,
        selected: &std::collections::HashSet<Uuid>,
        group: Option<Uuid>,
        before: Option<Uuid>,
    ) -> Result<()> {
        let target = self.siblings(group)?;
        if before.is_some_and(|id| selected.contains(&id) || !target.iter().any(|i| i.id() == id)) {
            return Err("目标位置已更改。".into());
        }
        // Extract in tree order. Selected children move independently of a selected parent.
        let mut moving = Vec::new();
        for mut item in std::mem::take(&mut self.items) {
            let children = match &mut item {
                Item::Group { group, .. } => group
                    .children
                    .extract_if(.., |child| selected.contains(&child.id()))
                    .collect(),
                _ => Vec::new(),
            };
            if selected.contains(&item.id()) && (group.is_none() || item.shortcut().is_some()) {
                moving.push(item);
            } else {
                self.items.push(item);
            }
            moving.extend(children);
        }
        let target = self.siblings(group)?;
        let index = before
            .and_then(|id| target.iter().position(|i| i.id() == id))
            .unwrap_or(target.len());
        target.splice(index..index, moving);
        Ok(())
    }

    pub fn manage_items(&mut self, ids: &[Uuid], action: ItemAction) -> Result<()> {
        if matches!(action, ItemAction::AddGroup) {
            self.items.push(Item::Group {
                id: Uuid::new_v4(),
                group: Group {
                    name: "新建分组".into(),
                    ..Group::default()
                },
            });
            return Ok(());
        }
        if matches!(action, ItemAction::AddSeparator) {
            self.items.push(Item::Separator { id: Uuid::new_v4() });
            return Ok(());
        }
        let selected: std::collections::HashSet<_> = ids.iter().copied().collect();
        if selected.is_empty()
            || self
                .all_items()
                .filter(|item| selected.contains(&item.id()))
                .count()
                != selected.len()
        {
            return Err("所选项目已更改，请重新选择。".into());
        }
        if let ItemAction::Move { group, before } = action {
            return self.move_selection(&selected, group, before);
        }
        if matches!(action, ItemAction::Delete) {
            for item in &mut self.items {
                if let Item::Group { group, .. } = item {
                    group.children.retain(|i| !selected.contains(&i.id()));
                }
            }
            self.items.retain(|item| !selected.contains(&item.id()));
            return Ok(());
        }
        if matches!(action, ItemAction::Admin { enabled: true })
            && self
                .all_items()
                .filter(|item| selected.contains(&item.id()))
                .filter_map(Item::shortcut)
                .any(|shortcut| !crate::launch::can_elevate(&shortcut.path))
        {
            return Err("仅可提升本地程序或快捷方式的权限。".into());
        }
        for item in self.items.iter_mut().flat_map(|item| match item {
            Item::Group { group, .. } => group.children.as_mut_slice(),
            _ => std::slice::from_mut(item),
        }) {
            if let Item::Shortcut { id, shortcut } = item {
                if selected.contains(id) {
                    match action {
                        ItemAction::Shape { shape } => shortcut.icon_shape = shape,
                        ItemAction::Admin { enabled } => shortcut.run_as_admin = enabled,
                        _ => unreachable!(),
                    }
                }
            }
        }
        Ok(())
    }

    pub fn reorder(&mut self, ids: &[Uuid]) -> Result<()> {
        Self::reorder_siblings(&mut self.items, ids)
    }

    pub fn reorder_group(&mut self, group: Uuid, expected: &[Uuid], ids: &[Uuid]) -> Result<()> {
        if self.settings.position_locked {
            return Err("面板已锁定。".into());
        }
        let children = &mut self.group_mut(group)?.children;
        if !children.iter().map(Item::id).eq(expected.iter().copied()) {
            return Err("分组顺序已更改，请重试。".into());
        }
        Self::reorder_siblings(children, ids)
    }

    fn reorder_siblings(siblings: &mut Vec<Item>, ids: &[Uuid]) -> Result<()> {
        let mut current: std::collections::HashMap<_, _> = siblings
            .iter()
            .cloned()
            .map(|item| (item.id(), item))
            .collect();
        if ids.len() != siblings.len() {
            return Err("拖动期间 Dock 内容已更改，请重试。".into());
        }
        let items = ids
            .iter()
            .map(|id| {
                current
                    .remove(id)
                    .ok_or("拖动期间 Dock 内容已更改，请重试。")
            })
            .collect::<std::result::Result<_, _>>()?;
        *siblings = items;
        Ok(())
    }
}

pub fn target_key(path: &str, args: &str) -> (String, String) {
    (
        path.trim().replace('/', "\\").to_lowercase(),
        args.split_whitespace().collect::<Vec<_>>().join(" "),
    )
}

pub fn data_dir() -> Result<PathBuf> {
    if tauri::is_dev() {
        Ok(Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("project directory")
            .join("data"))
    } else {
        Ok(std::env::current_exe()?
            .parent()
            .expect("executable parent")
            .join("data"))
    }
}

pub fn atomic_write(path: &Path, write: impl FnOnce(&mut fs::File) -> Result<()>) -> Result<()> {
    let mut temp = tempfile::NamedTempFile::new_in(path.parent().expect("destination parent"))?;
    write(temp.as_file_mut())?;
    temp.as_file().sync_all()?;
    temp.persist(path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn custom_css_defaults_and_resets_to_empty() -> Result<()> {
        let mut legacy = serde_json::to_value(Settings::default())?;
        legacy.as_object_mut().unwrap().remove("customCss");
        let mut settings: Settings = serde_json::from_value(legacy)?;
        assert!(settings.custom_css.is_empty());
        settings.custom_css = ".shelf { opacity: .8; }".into();
        assert!(SettingsUpdate::Reset {}
            .apply(&settings)?
            .custom_css
            .is_empty());
        Ok(())
    }

    #[test]
    fn custom_css_limit_counts_utf8_bytes() -> Result<()> {
        let mut settings = Settings {
            custom_css: "样".repeat(21_845) + " ",
            ..Settings::default()
        };
        assert_eq!(settings.custom_css.len(), 65_536);
        settings.validate()?;
        settings.custom_css.push(' ');
        assert!(settings
            .validate()
            .unwrap_err()
            .to_string()
            .contains("64 KB"));
        Ok(())
    }

    #[test]
    fn every_preference_and_shortcut_field_survives_a_disk_round_trip() -> Result<()> {
        let root = tempfile::tempdir()?;
        let preferences = json!({
            "settingsTheme":"dark", "uiFont":"custom", "customFont":"自选.woff2", "customCss":".shelf { outline: 1px solid cyan; }",
            "skin":"liquid-glass", "shelfShape":"capsule", "shelfMaterial":"liquid", "iconSize":61, "gap":7, "opacity":0.67,
            "iconOpacity":0.71, "iconShape":"rounded", "iconRadius":23, "dockRadius":9,
            "magnificationEnabled":false, "magnificationScale":1.73, "magnificationRange":3.2,
            "magnificationLift":16, "edge":"left", "edgeOffset":4.75, "monitor":"DISPLAY2",
            "positionLocked":false, "customPos":{"x":-750,"y":84,"anchor":"rail"},
            "zOrder":"desktop_only", "autoHide":true, "triggerDelay":379, "leaveDebounce":811,
            "fullscreenSuppress":false, "autostart":true, "libraryPath":root.path().join("图库"),
            "appScanDirs":[root.path().join("绿色应用")]
        });
        let defaults = serde_json::to_value(Settings::default())?;
        assert_eq!(
            defaults.as_object().unwrap().len(),
            preferences.as_object().unwrap().len()
        );
        for (key, default) in defaults.as_object().unwrap() {
            assert_ne!(preferences.get(key).unwrap(), default, "{key}");
        }
        let item = json!({"kind":"shortcut","id":Uuid::new_v4(),"name":"编辑器",
            "path":r"C:\Tools\Edit.exe","workingDir":r"C:\Projects","args":"--open 文件",
            "runAsAdmin":true,"iconRevision":19,"customIcon":true,"iconShape":"circle","iconRadius":31});
        let bounds = json!({"x":-1520,"y":74,"width":1110,"height":813,"maximized":true});
        let mut config = Config::load(root.path())?;
        config.items = vec![serde_json::from_value(item.clone())?];
        config.settings_window = Some(serde_json::from_value(bounds.clone())?);
        config.save(root.path())?;
        // edgeOffset deliberately clears the old Dock anchor. A later drag sets customPos.
        let mut patch = preferences.clone();
        let pos = patch.as_object_mut().unwrap().remove("customPos").unwrap();
        for patch in [patch, json!({"customPos":pos})] {
            let update = serde_json::from_value(json!({"kind":"patch","patch":patch}))?;
            Config::with_settings_update(root.path(), update)?.save(root.path())?;
        }
        let expected = json!({"schemaVersion":1,"settings":preferences,"items":[item],"settingsWindow":bounds});
        assert_eq!(serde_json::to_value(Config::load(root.path())?)?, expected);
        Config::with_settings_update(root.path(), SettingsUpdate::Reset {})?.save(root.path())?;
        let reset = serde_json::to_value(Config::read_saved(root.path())?)?;
        assert_eq!(reset["settings"], defaults);
        assert_eq!(reset["settingsWindow"], bounds);
        assert_eq!(reset["items"], expected["items"]);
        Ok(())
    }

    #[test]
    fn absent_or_unreadable_window_bounds_preserve_portable_preferences() -> Result<()> {
        let root = tempfile::tempdir()?;
        let mut portable = json!({"schemaVersion":1,"settings":{"gap":19},"items":[]});
        for bounds in [None, Some(Value::Null), Some(json!({"x":0,"width":-1}))] {
            if let Some(bounds) = bounds {
                portable["settingsWindow"] = bounds;
            }
            fs::write(
                root.path().join("config.json"),
                serde_json::to_vec(&portable)?,
            )?;
            let loaded = Config::load(root.path())?;
            assert!(loaded.settings_window.is_none());
            assert_eq!(loaded.settings.gap, 19);
            assert!(serde_json::to_value(loaded)?
                .get("settingsWindow")
                .is_none());
            assert!(!root.path().join("config.json.bak").exists());
        }
        Ok(())
    }

    #[test]
    fn font_and_elevation_are_backward_compatible() -> Result<()> {
        let legacy = json!({"name":"App", "path":"app.exe", "workingDir":"", "args":""});
        let mut item: Shortcut = serde_json::from_value(legacy)?;
        assert!(!item.run_as_admin);
        item.run_as_admin = true;
        let saved = serde_json::to_value(item)?;
        assert_eq!(saved["runAsAdmin"], true);
        assert!(serde_json::from_value::<Shortcut>(saved)?.run_as_admin);

        let settings: Settings = serde_json::from_value(json!({}))?;
        assert_eq!(settings.ui_font, UiFont::Modern);
        for font in ["modern", "system", "rounded", "serif", "mono"] {
            let patch = serde_json::from_value(json!({"kind":"patch", "patch":{"uiFont":font}}))?;
            let updated = SettingsUpdate::apply(patch, &settings)?;
            assert_eq!(serde_json::to_value(updated)?["uiFont"], font);
        }
        let alias: Settings = serde_json::from_value(json!({"ui_font":"mono"}))?;
        assert_eq!(alias.ui_font, UiFont::Mono);
        Ok(())
    }

    #[test]
    fn explicit_dock_placement_clears_only_the_dragged_position() -> Result<()> {
        let current: Settings = serde_json::from_value(json!({"customPos":{"x":10,"y":20}}))?;
        for patch in [
            json!({"edge":"top"}),
            json!({"monitor":"DISPLAY2"}),
            json!({"monitor":null}),
        ] {
            let update = serde_json::from_value(json!({"kind":"patch","patch":patch}))?;
            assert!(SettingsUpdate::apply(update, &current)?
                .custom_pos
                .is_none());
        }
        let update = serde_json::from_value(json!({"kind":"patch","patch":{"gap":8}}))?;
        assert!(SettingsUpdate::apply(update, &current)?
            .custom_pos
            .is_some());
        Ok(())
    }

    #[test]
    fn edge_offset_migrates_validates_reanchors_and_resets() -> Result<()> {
        let root = tempfile::tempdir()?;
        let mut legacy = serde_json::to_value(Config::default())?;
        legacy["settings"]
            .as_object_mut()
            .unwrap()
            .remove("edgeOffset");
        legacy["settings"]["customPos"] = json!({"x":10, "y":20});
        fs::write(
            root.path().join("config.json"),
            serde_json::to_vec(&legacy)?,
        )?;
        let current = Config::load(root.path())?.settings;
        assert_eq!(current.edge_offset, 2.0);
        assert!(current.custom_pos.is_some());
        for offset in [-0.5, 30.5] {
            let update =
                serde_json::from_value(json!({"kind":"patch","patch":{"edgeOffset":offset}}))?;
            assert!(Config::with_settings_update(root.path(), update).is_err());
        }
        for offset in [0.8, 1.25] {
            let update =
                serde_json::from_value(json!({"kind":"patch","patch":{"edgeOffset":offset}}))?;
            Config::with_settings_update(root.path(), update)?.save(root.path())?;
            let saved = Config::read_saved(root.path())?.settings;
            assert_eq!(saved.edge_offset, offset);
            assert!(saved.custom_pos.is_none());
        }
        Config::with_settings_update(root.path(), SettingsUpdate::Reset {})?.save(root.path())?;
        assert_eq!(Config::read_saved(root.path())?.settings.edge_offset, 2.0);
        Ok(())
    }

    #[test]
    fn custom_font_migrates_persists_and_resets() -> Result<()> {
        let settings: Settings = serde_json::from_value(json!({"uiFont":"serif"}))?;
        assert_eq!(settings.custom_font, None);
        let patch = serde_json::from_value(json!({"kind":"patch", "patch":{
            "uiFont":"custom", "customFont":"文楷.ttf"
        }}))?;
        let saved = serde_json::to_value(SettingsUpdate::apply(patch, &settings)?)?;
        assert_eq!(saved["uiFont"], "custom");
        assert_eq!(saved["customFont"], "文楷.ttf");
        let root = tempfile::tempdir()?;
        let mut config = Config::load(root.path())?;
        config.settings = serde_json::from_value(saved)?;
        config.save(root.path())?;
        let file = root.path().join("fonts").join("文楷.ttf");
        fs::write(&file, b"font")?;
        Config::with_settings_update(root.path(), SettingsUpdate::Reset {})?.save(root.path())?;
        let reset = Config::read_saved(root.path())?.settings;
        assert_eq!(reset.ui_font, UiFont::Modern);
        assert_eq!(reset.custom_font, None);
        assert_eq!(fs::read(file)?, b"font");
        Ok(())
    }

    #[test]
    fn settings_theme_migrates_persists_and_resets() -> Result<()> {
        let root = tempfile::tempdir()?;
        assert_eq!(Settings::default().settings_theme, SettingsTheme::Light);
        let file = root.path().join("config.json");
        fs::write(
            &file,
            br#"{"schemaVersion":1,"settings":{"gap":13},"items":[]}"#,
        )?;
        let legacy = Config::load(root.path())?;
        assert_eq!(legacy.settings.settings_theme, SettingsTheme::Light);
        assert_eq!(legacy.settings.gap, 13);
        for (request, expected) in [
            (
                json!({"kind":"patch","patch":{"settingsTheme":"dark"}}),
                SettingsTheme::Dark,
            ),
            (
                json!({"kind":"patch","patch":{"settingsTheme":"system"}}),
                SettingsTheme::System,
            ),
            (json!({"kind":"reset"}), SettingsTheme::Light),
        ] {
            Config::with_settings_update(root.path(), serde_json::from_value(request)?)?
                .save(root.path())?;
            assert_eq!(Config::load(root.path())?.settings.settings_theme, expected);
        }
        Ok(())
    }

    #[test]
    fn shortcut_shape_override_round_trips_and_clears() -> Result<()> {
        let id = Uuid::new_v4();
        let legacy = json!({"kind":"shortcut", "id":id, "name":"App", "path":"app.exe",
            "workingDir":"", "args":"", "iconRevision":0, "customIcon":false});
        let mut config = Config::default();
        config.items.push(serde_json::from_value(legacy.clone())?);
        for (shape, radius, expected) in [
            ("rounded", 99, 32),
            ("rounded", 0, 0),
            ("default", 10, 10),
            ("circle", 12, 12),
        ] {
            let mut value = legacy.clone();
            value["iconShape"] = json!(shape);
            value["iconRadius"] = json!(radius);
            config.upsert_shortcut(id, serde_json::from_value(value.clone())?);
            value["iconRadius"] = json!(expected);
            assert_eq!(serde_json::to_value(&config.items)?, json!([value]));
        }
        config.upsert_shortcut(id, serde_json::from_value(legacy.clone())?);
        assert_eq!(serde_json::to_value(&config.items)?, json!([legacy]));
        Ok(())
    }

    #[test]
    fn settings_patch_preserves_unrelated_disk_values_across_sequential_saves() -> Result<()> {
        let root = tempfile::tempdir()?;
        let mut config = Config::load(root.path())?;
        config.items.push(Item::Separator { id: Uuid::new_v4() });
        config.settings.custom_pos = Some(ScreenPosition {
            x: -120,
            y: 75,
            anchor: PositionAnchor::Rail,
        });
        config.settings.monitor = Some("DISPLAY2".into());
        config.settings.z_order = ZOrder::SmartAvoid;
        config.settings.gap = 17;
        config.settings.opacity = 0.59;
        config.save(root.path())?;
        let mut expected = serde_json::to_value(config)?;

        for patch in [
            json!({"iconShape": "rounded", "iconRadius": 28}),
            json!({"iconShape": "circle"}),
            json!({"iconSize": 32}),
            json!({"magnificationEnabled": false, "zOrder": "desktop_only"}),
            json!({"iconSize": 48}),
            json!({"iconSize": 32}),
            json!({"customPos": null, "monitor": null}),
        ] {
            let update = serde_json::from_value(json!({"kind": "patch", "patch": patch}))?;
            let next = Config::with_settings_update(root.path(), update)?;
            next.save(root.path())?;
            expected["settings"]
                .as_object_mut()
                .unwrap()
                .extend(patch.as_object().unwrap().clone());
            assert_eq!(serde_json::to_value(Config::load(root.path())?)?, expected);
        }
        assert!(!root.path().join("config.json.bak").exists());
        Ok(())
    }

    #[test]
    fn settings_reset_requires_explicit_request_and_invalid_patches_do_not_write() -> Result<()> {
        let root = tempfile::tempdir()?;
        let mut config = Config::load(root.path())?;
        config.settings.gap = 21;
        config.settings.icon_shape = IconShape::Rounded;
        config.settings.icon_radius = 28;
        config.save(root.path())?;
        let file = root.path().join("config.json");
        let original = fs::read(&file)?;
        for request in [
            Value::Null,
            json!({}),
            json!({"kind": "patch"}),
            json!({"kind": "patch", "patch": null}),
            json!({"kind": "reset", "patch": {"iconSize": 32}}),
        ] {
            assert!(serde_json::from_value::<SettingsUpdate>(request).is_err());
        }
        for patch in [json!({"iconSize": 31}), json!({"icon_size": 32})] {
            let update = serde_json::from_value(json!({"kind": "patch", "patch": patch}))?;
            assert!(Config::with_settings_update(root.path(), update).is_err());
        }
        assert_eq!(fs::read(&file)?, original);

        let reset = serde_json::from_value(json!({"kind": "reset"}))?;
        let next = Config::with_settings_update(root.path(), reset)?;
        assert_eq!(next.settings.gap, Settings::default().gap);
        assert_eq!(next.settings.icon_shape, IconShape::Default);
        assert_eq!(next.settings.icon_radius, 12);
        Ok(())
    }

    #[test]
    fn legacy_shelf_settings_migrate_and_round_trip() -> Result<()> {
        let root = tempfile::tempdir()?;
        let file = root.path().join("config.json");
        for (skin, shape, material) in [
            (
                "perspective-glass",
                ShelfShape::Perspective,
                ShelfMaterial::Crystal,
            ),
            ("macos-frosted", ShelfShape::Capsule, ShelfMaterial::Frosted),
            ("liquid-glass", ShelfShape::Capsule, ShelfMaterial::Liquid),
            ("floating-minimal", ShelfShape::None, ShelfMaterial::Crystal),
        ] {
            fs::write(
                &file,
                json!({"schemaVersion":1,"items":[],"settings":{"skin":skin}}).to_string(),
            )?;
            let config = Config::read_saved(root.path())?;
            assert_eq!(
                (config.settings.shelf_shape, config.settings.shelf_material),
                (shape, material)
            );
            config.save(root.path())?;
            let saved: Value = serde_json::from_slice(&fs::read(&file)?)?;
            assert_eq!(saved["settings"]["shelfShape"], json!(shape));
            assert_eq!(saved["settings"]["shelfMaterial"], json!(material));
            assert_eq!(saved["settings"]["skin"], skin);
        }
        Ok(())
    }

    #[test]
    fn shelf_patches_preserve_explicit_axes_and_reset() -> Result<()> {
        let root = tempfile::tempdir()?;
        Config::load(root.path())?;
        for (patch, shape, material, skin) in [
            (
                json!({"skin":"liquid-glass"}),
                "capsule",
                "liquid",
                "liquid-glass",
            ),
            (
                json!({"skin":"macos-frosted","shelfShape":"perspective"}),
                "perspective",
                "frosted",
                "perspective-glass",
            ),
            (
                json!({"skin":"floating-minimal","shelfMaterial":"liquid"}),
                "none",
                "liquid",
                "floating-minimal",
            ),
            (
                json!({"shelfShape":"perspective"}),
                "perspective",
                "liquid",
                "perspective-glass",
            ),
            (
                json!({"shelfMaterial":"crystal","shelfShape":"capsule"}),
                "capsule",
                "crystal",
                "macos-frosted",
            ),
        ] {
            let update = serde_json::from_value(json!({"kind":"patch","patch":patch}))?;
            Config::with_settings_update(root.path(), update)?.save(root.path())?;
            let settings = serde_json::to_value(Config::read_saved(root.path())?.settings)?;
            assert_eq!(settings["shelfShape"], shape);
            assert_eq!(settings["shelfMaterial"], material);
            assert_eq!(settings["skin"], skin);
        }
        Config::with_settings_update(root.path(), SettingsUpdate::Reset {})?.save(root.path())?;
        let reset = Config::read_saved(root.path())?.settings;
        assert_eq!(
            (reset.shelf_shape, reset.shelf_material),
            (ShelfShape::Perspective, ShelfMaterial::Crystal)
        );
        Ok(())
    }

    #[test]
    fn older_settings_load_with_customization_defaults() -> Result<()> {
        let mut settings: Settings = serde_json::from_str(r#"{"iconSize":64,"opacity":0.65}"#)?;
        assert_eq!(settings.icon_size, 64);
        assert_eq!(settings.opacity, 0.65);
        assert!(settings.position_locked);
        assert!(settings.custom_pos.is_none());
        assert_eq!(settings.icon_opacity, 1.0);
        assert_eq!(settings.magnification_range, 2.4);
        assert_eq!(settings.magnification_lift, 10);
        assert_eq!(settings.icon_radius, 12);
        assert_eq!(settings.icon_shape, IconShape::Default);
        assert_eq!(settings.dock_radius, 18);
        settings.opacity = 0.0;
        settings.validate()?;
        settings.icon_opacity = 0.0;
        assert!(settings.validate().is_err());
        Ok(())
    }

    #[test]
    fn saves_and_replaces_versioned_portable_config() -> Result<()> {
        let root = tempfile::tempdir()?;
        let mut config = Config::load(root.path())?;
        assert!(root.path().join("icons").is_dir());
        assert!(root.path().join("fonts").is_dir());
        config.settings.shelf_shape = ShelfShape::Capsule;
        config.settings.shelf_material = ShelfMaterial::Liquid;
        config.save(root.path())?;
        let loaded = Config::load(root.path())?;
        assert_eq!(loaded.schema_version, 1);
        assert_eq!(loaded.settings.skin, Skin::LiquidGlass);
        assert_eq!(fs::read_dir(root.path())?.count(), 3);
        Ok(())
    }

    #[test]
    fn backs_up_invalid_configs_and_replaces_them_with_defaults() -> Result<()> {
        let root = tempfile::tempdir()?;
        let file = root.path().join("config.json");
        let backup = root.path().join("config.json.bak");
        for bytes in [
            b"{".as_slice(),
            br#"{"schemaVersion":1,"settings":{"magnificationScale":1.86},"items":[]}"#,
            br#"{"schemaVersion":2,"settings":{},"items":[]}"#,
        ] {
            fs::write(&file, bytes)?;
            let loaded = Config::load(root.path())?;
            assert_eq!(fs::read(&backup)?, bytes);
            assert_eq!(loaded.settings.magnification_scale, 1.45);
            Config::parse(&fs::read(&file)?)?;
        }
        Ok(())
    }

    #[test]
    fn batch_edits_preserve_order_and_reject_partial_changes() -> Result<()> {
        let (a, b, c) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
        let mut config = Config::default();
        let shortcut: Shortcut = serde_json::from_value(serde_json::json!({
            "name": "Example", "path": "https://example.com", "args": "", "workingDir": ""
        }))?;
        let mut local = shortcut.clone();
        local.path = r"C:\Tools\Example.exe".into();
        config.upsert_shortcut(a, local);
        config.items.push(Item::Separator { id: b });
        config.upsert_shortcut(c, shortcut);
        config.manage_items(
            &[a, b],
            ItemAction::Shape {
                shape: Some(IconShape::Circle),
            },
        )?;
        assert_eq!(config.shortcut(a)?.icon_shape, Some(IconShape::Circle));
        assert_eq!(config.shortcut(c)?.icon_shape, None);
        config.manage_items(&[a], ItemAction::Shape { shape: None })?;
        assert_eq!(config.shortcut(a)?.icon_shape, None);
        config.manage_items(&[a, b], ItemAction::Admin { enabled: true })?;
        assert!(config.shortcut(a)?.run_as_admin);
        config.manage_items(&[a], ItemAction::Admin { enabled: false })?;
        assert!(config
            .manage_items(&[a, c], ItemAction::Admin { enabled: true })
            .is_err());
        assert!(!config.shortcut(a)?.run_as_admin);
        assert!(config
            .manage_items(&[a, Uuid::new_v4()], ItemAction::Delete)
            .is_err());
        assert_eq!(config.items.len(), 3);
        config.manage_items(&[a, b], ItemAction::Delete)?;
        assert_eq!(
            config.items.iter().map(Item::id).collect::<Vec<_>>(),
            vec![c]
        );
        Ok(())
    }

    #[test]
    fn group_drop_and_mixed_selection_preserve_order_and_validate_before_mutation() -> Result<()> {
        let mut cfg = Config::default();
        cfg.manage_items(&[], ItemAction::AddGroup)?;
        cfg.manage_items(&[], ItemAction::AddSeparator)?;
        let group = cfg.items[0].id();
        let separator = cfg.items[1].id();
        let [a, b, c] = std::array::from_fn(|_| Uuid::new_v4());
        let shortcut = |name| {
            serde_json::from_value::<Shortcut>(json!({
                "name":name, "path":name, "workingDir":"", "args":""
            }))
        };
        assert!(cfg.insert_import(Some(group), None, a, shortcut("a")?)?);
        assert!(!cfg.insert_import(Some(group), None, Uuid::new_v4(), shortcut("A")?)?);
        assert!(cfg.insert_import(None, Some(group), b, shortcut("b")?)?);
        assert!(cfg.insert_import(None, None, c, shortcut("c")?)?);
        let saved = serde_json::to_value(&cfg)?;
        assert!(cfg
            .manage_items(
                &[b, c],
                ItemAction::Move {
                    group: Some(group),
                    before: Some(separator)
                }
            )
            .is_err());
        assert_eq!(serde_json::to_value(&cfg)?, saved);
        cfg.manage_items(
            &[c, separator, group, b],
            ItemAction::Move {
                group: Some(group),
                before: None,
            },
        )?;
        assert_eq!(
            cfg.group(group)?
                .children
                .iter()
                .map(Item::id)
                .collect::<Vec<_>>(),
            [a, b, c]
        );
        assert_eq!(
            cfg.items.iter().map(Item::id).collect::<Vec<_>>(),
            [group, separator]
        );
        cfg.manage_items(
            &[c, a],
            ItemAction::Move {
                group: None,
                before: Some(separator),
            },
        )?;
        assert_eq!(
            cfg.items.iter().map(Item::id).collect::<Vec<_>>(),
            [group, a, c, separator]
        );
        cfg.manage_items(
            &[group, b],
            ItemAction::Move {
                group: None,
                before: None,
            },
        )?;
        assert!(cfg.group(group)?.children.is_empty());
        assert_eq!(
            cfg.items.iter().map(Item::id).collect::<Vec<_>>(),
            [a, c, separator, group, b]
        );
        Ok(())
    }

    #[test]
    fn drawer_reorder_requires_an_unlocked_group_and_current_child_order() -> Result<()> {
        let mut cfg = Config::default();
        cfg.manage_items(&[], ItemAction::AddGroup)?;
        let group = cfg.items[0].id();
        let [a, b, c] = std::array::from_fn(|_| Uuid::new_v4());
        for (id, name, before) in [(c, "c", None), (a, "a", Some(c)), (b, "b", Some(c))] {
            let shortcut =
                serde_json::from_value(json!({"name":name,"path":name,"args":"","workingDir":""}))?;
            assert!(cfg.insert_import(Some(group), before, id, shortcut)?);
        }
        let original = [a, b, c];
        let reordered = [c, a, b];
        let extra =
            serde_json::from_value(json!({"name":"d","path":"d","args":"","workingDir":""}))?;
        assert!(cfg
            .insert_import(Some(group), Some(group), Uuid::new_v4(), extra)
            .is_err());
        cfg.settings.position_locked = true;
        assert!(cfg.reorder_group(group, &original, &reordered).is_err());
        cfg.settings.position_locked = false;
        assert!(cfg.reorder_group(group, &reordered, &original).is_err());
        assert!(cfg.reorder_group(group, &original, &[a, c, c]).is_err());
        assert!(cfg.reorder_group(group, &original, &[a, group, b]).is_err());
        cfg.reorder_group(group, &original, &reordered)?;
        assert!(cfg
            .group(group)?
            .children
            .iter()
            .map(Item::id)
            .eq(reordered));
        assert_eq!(cfg.items.len(), 1);
        Ok(())
    }

    #[test]
    fn legacy_group_ids_are_saved_once_before_disk_rereads() -> Result<()> {
        let data = tempfile::tempdir()?;
        let file = data.path().join("config.json");
        fs::write(
            &file,
            br#"{"schemaVersion":1,"settings":{},"items":[{"kind":"group"},{"kind":"group"}]}"#,
        )?;
        let config = Config::load(data.path())?;
        assert_ne!(config.items[0].id(), config.items[1].id());
        assert!(config.items == Config::read_saved(data.path())?.items);
        assert!(config.items == Config::load(data.path())?.items);
        Ok(())
    }

    #[test]
    fn duplicate_uuids_are_rejected_across_the_whole_tree() -> Result<()> {
        let id = Uuid::new_v4();
        let shortcut =
            json!({"kind":"shortcut","id":id,"name":"A","path":"a.exe","workingDir":"","args":""});
        let group = || json!({"kind":"group","id":Uuid::new_v4(),"children":[shortcut]});
        for items in [
            json!([shortcut, {"kind":"separator","id":id}]),
            json!([shortcut, group()]),
            json!([group(), group()]),
            json!([{"kind":"group","id":id,"children":[shortcut]}]),
        ] {
            let bytes =
                serde_json::to_vec(&json!({"schemaVersion":1, "settings":{}, "items":items}))?;
            assert!(Config::parse(&bytes).is_err());
        }
        Ok(())
    }

    #[test]
    fn group_round_trip_and_one_level_tree_edits() -> Result<()> {
        let first = Uuid::new_v4();
        let second = Uuid::new_v4();
        let group = Uuid::new_v4();
        let mut legacy = json!({"schemaVersion":1,"settings":{},"items":[
            {"kind":"shortcut","id":first,"name":"终端","path":"cmd.exe","workingDir":"","args":""},
            {"kind":"shortcut","id":second,"name":"计算器","path":"calc.exe","workingDir":"","args":""}
        ]});
        let cfg = Config::parse(&serde_json::to_vec(&legacy)?)?;
        assert_eq!(cfg.shortcut(first)?.path, "cmd.exe");
        legacy["items"]
            .as_array_mut()
            .unwrap()
            .push(json!({"kind":"group","id":group}));
        let mut cfg = Config::parse(&serde_json::to_vec(&legacy)?)?;
        assert!(cfg.group(group)?.children.is_empty());
        cfg.move_shortcut(first, Some(group), None)?;
        cfg.move_shortcut(second, Some(group), Some(first))?;
        cfg.move_shortcut(first, Some(group), Some(second))?;
        let ids = |cfg: &Config| {
            cfg.group(group)
                .unwrap()
                .children
                .iter()
                .map(Item::id)
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(&cfg), [first, second]);
        let custom = Uuid::new_v4();
        let folder = cfg.group_mut(group)?;
        folder.icon = Some(custom);
        folder.name = "工具".into();
        folder.icon_shape = Some(IconShape::Circle);
        let saved = serde_json::to_value(&cfg)?;
        assert_eq!(saved["items"][0]["icon"], format!("{custom}.png"));
        let mut cfg = Config::parse(&serde_json::to_vec(&saved)?)?;
        assert_eq!(serde_json::to_value(&cfg)?, saved);
        assert!(cfg.move_shortcut(first, None, Some(second)).is_err());
        assert_eq!(ids(&cfg), [first, second]);
        cfg.move_shortcut(second, None, Some(group))?;
        assert_eq!(cfg.items[0].id(), second);
        let mut child = cfg.shortcut(first)?.clone();
        child.run_as_admin = true;
        cfg.upsert_shortcut(first, child);
        assert!(cfg.shortcut(first)?.run_as_admin);
        cfg.manage_items(&[first], ItemAction::Delete)?;
        assert!(ids(&cfg).is_empty());
        for invalid in [
            json!({"kind":"group","id":group}),
            json!({"kind":"separator","id":first}),
        ] {
            let mut invalid_config = saved.clone();
            invalid_config["items"][0]["children"] = json!([invalid]);
            assert!(Config::parse(&serde_json::to_vec(&invalid_config)?).is_err());
        }
        Ok(())
    }

    #[test]
    fn cross_window_moves_preserve_items_and_validate_source_and_destination_before_mutating(
    ) -> Result<()> {
        let [a, b, c, group, separator, missing] = std::array::from_fn(|_| Uuid::new_v4());
        let shortcut = |id| {
            json!({"kind":"shortcut", "id":id, "name":"Tool", "path":"tool.exe",
            "workingDir":"", "args":"--original"})
        };
        let mut cfg = Config::parse(&serde_json::to_vec(&json!({"schemaVersion":1,
            "settings":{"positionLocked":false}, "items":[shortcut(a), {"kind":"group","id":group,
            "children":[shortcut(b), shortcut(c)]}, {"kind":"separator","id":separator}]}))?)?;
        cfg.move_dragged_shortcut(a, None, Some(group), Some(c))?;
        assert!(cfg
            .group(group)?
            .children
            .iter()
            .map(Item::id)
            .eq([b, a, c]));
        let snapshot = serde_json::to_value(&cfg)?;
        for (id, parent, target, before) in [
            (a, None, None, None),
            (missing, None, Some(group), None),
            (a, Some(group), Some(missing), None),
            (a, Some(group), None, Some(c)),
            (group, None, Some(group), None),
            (separator, None, Some(group), None),
        ] {
            assert!(cfg
                .move_dragged_shortcut(id, parent, target, before)
                .is_err());
            assert_eq!(serde_json::to_value(&cfg)?, snapshot);
        }
        cfg.settings.position_locked = true;
        assert!(cfg
            .move_dragged_shortcut(a, Some(group), None, None)
            .is_err());
        cfg.settings.position_locked = false;
        assert_eq!(serde_json::to_value(&cfg)?, snapshot);
        cfg.move_dragged_shortcut(a, Some(group), None, Some(separator))?;
        cfg.move_dragged_shortcut(b, Some(group), None, Some(group))?;
        cfg.move_dragged_shortcut(c, Some(group), None, None)?;
        assert!(cfg
            .items
            .iter()
            .map(Item::id)
            .eq([b, group, a, separator, c]));
        assert!(cfg.group(group)?.children.is_empty());
        assert_eq!(cfg.shortcut(a)?.args, "--original");
        let dir = tempfile::tempdir()?;
        cfg.save(dir.path())?;
        assert_eq!(
            serde_json::to_value(Config::read_saved(dir.path())?)?,
            serde_json::to_value(cfg)?
        );
        Ok(())
    }

    #[test]
    fn reordering_requires_a_permutation_of_current_items() -> Result<()> {
        let (a, b) = (Uuid::new_v4(), Uuid::new_v4());
        let mut config = Config {
            items: vec![Item::Separator { id: a }, Item::Separator { id: b }],
            ..Config::default()
        };
        assert!(config.reorder(&[b, b]).is_err());
        assert_eq!(config.items[0].id(), a);
        config.reorder(&[b, a])?;
        assert_eq!(config.items[0].id(), b);
        Ok(())
    }

    #[test]
    fn app_scan_dirs_default_empty_roundtrip_and_reject_relative_paths() -> Result<()> {
        let legacy = Config::parse(&serde_json::to_vec(
            &json!({"schemaVersion": 1, "settings": {}, "items": []}),
        )?)?;
        assert!(legacy.settings.app_scan_dirs.is_empty());

        let updated = SettingsUpdate::Patch {
            patch: serde_json::from_value(json!({"appScanDirs": [r"D:\Apps", r"E:\Tools"]}))?,
        }
        .apply(&legacy.settings)?;
        assert_eq!(
            updated.app_scan_dirs,
            vec![PathBuf::from(r"D:\Apps"), PathBuf::from(r"E:\Tools")]
        );
        let serialized = serde_json::to_value(&updated)?;
        assert_eq!(serialized["appScanDirs"], json!([r"D:\Apps", r"E:\Tools"]));

        for invalid in [json!([""]), json!(["relative\\apps"])] {
            let err = SettingsUpdate::Patch {
                patch: serde_json::from_value(json!({"appScanDirs": invalid}))?,
            }
            .apply(&legacy.settings);
            assert!(err.is_err());
        }
        Ok(())
    }
}
