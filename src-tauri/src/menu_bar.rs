//! The menu bar item on macOS, the tray icon on Windows and Linux (#3098): a
//! thin adapter that draws the icon and menu the frontend sends. What is
//! listed, and what a choice does, are the frontend's. A choice goes back to
//! the window that drew the menu last, except `quit`, which is the app's own
//! durable Quit.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Mutex, MutexGuard, PoisonError};

use base64::Engine as _;
use serde::{Deserialize, Serialize};
use tauri::image::Image;
use tauri::menu::{IconMenuItem, IsMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tauri::tray::{TrayIcon, TrayIconBuilder};
use tauri::{AppHandle, Emitter, Manager, Runtime, WebviewWindow};

use crate::full_window::MAIN_WINDOW_LABEL;

const TRAY_ID: &str = "dure-menu-bar";
/// Every menu's clicks reach every menu listener in Tauri, the app menu's
/// included, so the tray's own items carry this before the frontend's id.
const ITEM_ID_PREFIX: &str = "dure-menu-bar:";
/// The same for an item whose choice leaves the app's window where it is
/// (`MenuBarEntry::Item::reveal`).
const QUIET_ITEM_ID_PREFIX: &str = "dure-menu-bar-quiet:";
/// The one choice answered here rather than by the frontend.
const QUIT_ID: &str = "quit";
const CHOSEN_EVENT: &str = "menu-bar:chosen";

/// What the frontend asks the menu bar item to show.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MenuBarModel {
    /// A key of `pictures`.
    icon: String,
    /// macOS draws the icon as a template image; the others ignore it.
    icon_template: bool,
    /// The text beside the icon, which only the macOS menu bar draws.
    title: Option<String>,
    /// Windows and macOS show it; Linux has none.
    tooltip: String,
    /// Top to bottom.
    items: Vec<MenuBarEntry>,
    pictures: BTreeMap<String, MenuBarPicture>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
enum MenuBarEntry {
    Item {
        id: String,
        text: String,
        /// A key of `pictures`.
        picture: Option<String>,
        /// Enabled unless it says otherwise.
        enabled: Option<bool>,
        /// The keys that do the same from anywhere, shown beside the text
        /// (`Control+Space`). The system only shows them: nothing is held
        /// here, and text that names no keys shows none.
        accelerator: Option<String>,
        /// Whether choosing it brings the window that hears the choice
        /// forward first. It does unless this says otherwise: a row that
        /// opens something of its own over the app in front leaves the
        /// app's window where it is.
        reveal: Option<bool>,
    },
    Separator,
}

impl MenuBarEntry {
    /// Whether `next` is the same row with other words.
    fn says_other_words_only(&self, next: &Self) -> bool {
        match (self, next) {
            (Self::Item { .. }, Self::Item { text, .. }) => {
                let mut same = self.clone();
                if let Self::Item { text: words, .. } = &mut same {
                    words.clone_from(text);
                }
                same == *next
            }
            _ => false,
        }
    }
}

/// Raw pixels: the app decodes no image formats (Tauri's `image-png` is off).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
struct MenuBarPicture {
    width: u32,
    height: u32,
    /// Standard base64 of `width * height` RGBA8 pixels.
    rgba: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum MenuBarShown {
    Shown,
    /// This desktop has no tray to draw in: Linux without libappindicator.
    Unavailable,
}

/// Draws the menu bar item, adding it on the first call. The calling window
/// hears the choices from now on.
#[tauri::command]
pub(crate) fn menu_bar_show<R: Runtime>(
    window: WebviewWindow<R>,
    model: MenuBarModel,
) -> Result<MenuBarShown, String> {
    if !tray_available() {
        return Ok(MenuBarShown::Unavailable);
    }
    let app = window.app_handle();
    if app.try_state::<MenuBarState<R>>().is_none() {
        app.manage(MenuBarState::<R>::default());
    }
    let state = app.state::<MenuBarState<R>>();
    *lock(&state.owner) = Some(window.label().to_string());
    let mut slot = lock(&state.drawn);
    if slot.as_ref().and_then(|drawn| drawn.model.as_ref()) == Some(&model) {
        return Ok(MenuBarShown::Shown);
    }
    let plan = plan(&model)?;
    let mut drawn = match slot.take() {
        Some(drawn) => drawn,
        None => Drawn::build(app)?,
    };
    let result = drawn.draw(app, &plan, model);
    *slot = Some(drawn);
    result.map(|()| MenuBarShown::Shown)
}

struct MenuBarState<R: Runtime> {
    /// The label of the window that drew the menu last.
    owner: Mutex<Option<String>>,
    drawn: Mutex<Option<Drawn<R>>>,
}

impl<R: Runtime> Default for MenuBarState<R> {
    fn default() -> Self {
        Self {
            owner: Mutex::new(None),
            drawn: Mutex::new(None),
        }
    }
}

struct Drawn<R: Runtime> {
    tray: TrayIcon<R>,
    /// The tray's one menu for its whole life, changed in place: Linux's
    /// AppIndicator can neither replace nor remove a menu once set, and a menu
    /// replaced while it is open misbehaves elsewhere.
    menu: Menu<R>,
    /// What is drawn now; `None` after a draw that failed part way, so the
    /// next one draws everything again.
    model: Option<MenuBarModel>,
}

impl<R: Runtime> Drawn<R> {
    fn build(app: &AppHandle<R>) -> Result<Self, String> {
        rows_carry_pictures();
        let menu = Menu::new(app).map_err(failed("make its menu"))?;
        let tray = TrayIconBuilder::with_id(TRAY_ID)
            .menu(&menu)
            .show_menu_on_left_click(true)
            .on_menu_event(menu_event::<R>)
            .build(app)
            .map_err(failed("be added"))?;
        Ok(Self {
            tray,
            menu,
            model: None,
        })
    }

    fn draw(&mut self, app: &AppHandle<R>, plan: &Plan, model: MenuBarModel) -> Result<(), String> {
        let changes = Changes::between(self.model.take().as_ref(), &model);
        if changes.icon {
            self.tray
                .set_icon_with_as_template(Some(plan.icon.image()), model.icon_template)
                .map_err(failed("set its icon"))?;
        }
        if changes.title {
            show_title(&self.tray, model.title.as_deref()).map_err(failed("set its title"))?;
        }
        if changes.tooltip {
            self.tray
                .set_tooltip(Some(&model.tooltip))
                .map_err(failed("set its tooltip"))?;
        }
        match changes.rows {
            Rows::Same => {}
            // Linux's first row counts what waits: it changes with a message,
            // which may come while the menu is open.
            Rows::Words(which) if cfg!(target_os = "linux") => {
                replace_rows(app, &self.menu, &plan.entries, &which)
                    .map_err(failed("set its menu's words"))?;
            }
            Rows::Words(_) | Rows::Others => {
                replace_entries(app, &self.menu, &plan.entries).map_err(failed("set its menu"))?;
            }
        }
        self.model = Some(model);
        Ok(())
    }
}

#[cfg(target_os = "macos")]
fn show_title<R: Runtime>(tray: &TrayIcon<R>, title: Option<&str>) -> tauri::Result<()> {
    tray.set_title(title)
}

/// Windows draws no title, and Linux's AppIndicator label is left alone: the
/// contract shows the title in the macOS menu bar only.
#[cfg(not(target_os = "macos"))]
fn show_title<R: Runtime>(_tray: &TrayIcon<R>, _title: Option<&str>) -> tauri::Result<()> {
    Ok(())
}

fn replace_entries<R: Runtime>(
    app: &AppHandle<R>,
    menu: &Menu<R>,
    entries: &[PlannedEntry],
) -> tauri::Result<()> {
    for item in menu.items()? {
        menu.remove(&item)?;
    }
    for entry in entries {
        add_entry(app, entry, |row| menu.append(row))?;
    }
    Ok(())
}

/// Makes the row for `entry` and has `add` put it in the menu.
fn add_entry<R: Runtime>(
    app: &AppHandle<R>,
    entry: &PlannedEntry,
    add: impl Fn(&dyn IsMenuItem<R>) -> tauri::Result<()>,
) -> tauri::Result<()> {
    let PlannedEntry::Item {
        menu_id,
        text,
        enabled,
        picture,
        accelerator,
    } = entry
    else {
        return add(&PredefinedMenuItem::separator(app)?);
    };
    let row = |keys: Option<&str>| match picture {
        None => add(&MenuItem::with_id(app, menu_id, text, *enabled, keys)?),
        Some(picture) => add(&IconMenuItem::with_id(
            app,
            menu_id,
            text,
            *enabled,
            Some(picture.image()),
            keys,
        )?),
    };
    match accelerator.as_deref() {
        // The keys are only shown. A menu that cannot draw them (Windows
        // refuses the Windows key) draws the row without them, so no row
        // after it is lost.
        Some(keys) if row(Some(keys)).is_ok() => Ok(()),
        _ => row(None),
    }
}

/// Makes the rows at `which` again in their places and leaves the others as
/// they are. The menu holds one row for each entry, in order. A row's words
/// are not set on the row itself: GTK leaves those of a row with a picture as
/// they were, and says nothing of it.
fn replace_rows<R: Runtime>(
    app: &AppHandle<R>,
    menu: &Menu<R>,
    entries: &[PlannedEntry],
    which: &[usize],
) -> tauri::Result<()> {
    for &at in which {
        if let Some(entry) = entries.get(at) {
            menu.remove_at(at)?;
            add_entry(app, entry, |row| menu.insert(row, at))?;
        }
    }
    Ok(())
}

fn failed(what: &'static str) -> impl FnOnce(tauri::Error) -> String {
    move |error| format!("the menu bar item could not {what}: {error}")
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A model checked and decoded, ready to draw.
#[derive(Debug, PartialEq, Eq)]
struct Plan {
    icon: Picture,
    entries: Vec<PlannedEntry>,
}

#[derive(Debug, PartialEq, Eq)]
enum PlannedEntry {
    Item {
        menu_id: String,
        text: String,
        enabled: bool,
        picture: Option<Picture>,
        accelerator: Option<String>,
    },
    Separator,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Picture {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

impl Picture {
    fn image(&self) -> Image<'_> {
        Image::new(&self.rgba, self.width, self.height)
    }
}

/// Checks the whole model before anything is drawn: every picture decodes to
/// its size, every key names a picture, and no id is listed twice.
fn plan(model: &MenuBarModel) -> Result<Plan, String> {
    let mut pictures = BTreeMap::new();
    for (key, picture) in &model.pictures {
        pictures.insert(key.as_str(), decode(key, picture)?);
    }
    let picture = |key: &str| {
        pictures
            .get(key)
            .cloned()
            .ok_or_else(|| format!("the menu bar has no picture {key:?}"))
    };
    let icon = picture(&model.icon)?;
    let mut ids = BTreeSet::new();
    let mut entries = Vec::with_capacity(model.items.len());
    for entry in &model.items {
        entries.push(match entry {
            MenuBarEntry::Separator => PlannedEntry::Separator,
            MenuBarEntry::Item {
                id,
                text,
                picture: key,
                enabled,
                accelerator,
                reveal,
            } => {
                if !ids.insert(id.as_str()) {
                    return Err(format!("the menu bar lists {id:?} twice"));
                }
                PlannedEntry::Item {
                    menu_id: if reveal.unwrap_or(true) {
                        format!("{ITEM_ID_PREFIX}{id}")
                    } else {
                        format!("{QUIET_ITEM_ID_PREFIX}{id}")
                    },
                    // A lone `&` would mark the next letter as the mnemonic.
                    text: text.replace('&', "&&"),
                    enabled: enabled.unwrap_or(true),
                    picture: key.as_deref().map(picture).transpose()?,
                    accelerator: accelerator.clone(),
                }
            }
        });
    }
    Ok(Plan { icon, entries })
}

fn decode(key: &str, picture: &MenuBarPicture) -> Result<Picture, String> {
    let rgba = base64::engine::general_purpose::STANDARD
        .decode(&picture.rgba)
        .map_err(|error| format!("menu bar picture {key:?} is not base64: {error}"))?;
    let pixels = u64::from(picture.width) * u64::from(picture.height);
    if pixels == 0 || pixels.checked_mul(4) != Some(rgba.len() as u64) {
        return Err(format!(
            "menu bar picture {key:?} has {} bytes, not the {} of {}x{} RGBA pixels",
            rgba.len(),
            pixels.saturating_mul(4),
            picture.width,
            picture.height
        ));
    }
    Ok(Picture {
        width: picture.width,
        height: picture.height,
        rgba,
    })
}

/// Which parts of the item a new model changes. A title that counts
/// something can change often; the menu is left alone then, even while open.
#[derive(Debug, PartialEq, Eq)]
struct Changes {
    icon: bool,
    title: bool,
    tooltip: bool,
    rows: Rows,
}

/// What a new model changes in the menu.
#[derive(Debug, PartialEq, Eq)]
enum Rows {
    Same,
    /// Only the words of the rows at these places, as when one of them says
    /// a number: the others can stay the rows they are.
    Words(Vec<usize>),
    /// Something else, so every row is made again.
    Others,
}

impl Rows {
    fn between(drawn: &MenuBarModel, next: &MenuBarModel) -> Self {
        let (drawn, next) = (entries_of(drawn), entries_of(next));
        if drawn.len() != next.len() {
            return Self::Others;
        }
        let mut words = Vec::new();
        for (at, (drawn, next)) in drawn.iter().zip(&next).enumerate() {
            if drawn == next {
                continue;
            }
            if drawn.1 != next.1 || !drawn.0.says_other_words_only(next.0) {
                return Self::Others;
            }
            words.push(at);
        }
        if words.is_empty() {
            Self::Same
        } else {
            Self::Words(words)
        }
    }
}

impl Changes {
    fn between(drawn: Option<&MenuBarModel>, next: &MenuBarModel) -> Self {
        let Some(drawn) = drawn else {
            return Self {
                icon: true,
                title: true,
                tooltip: true,
                rows: Rows::Others,
            };
        };
        Self {
            icon: icon_of(drawn) != icon_of(next),
            title: drawn.title != next.title,
            tooltip: drawn.tooltip != next.tooltip,
            rows: Rows::between(drawn, next),
        }
    }
}

fn icon_of(model: &MenuBarModel) -> (Option<&MenuBarPicture>, bool) {
    (model.pictures.get(&model.icon), model.icon_template)
}

fn entries_of(model: &MenuBarModel) -> Vec<(&MenuBarEntry, Option<&MenuBarPicture>)> {
    model
        .items
        .iter()
        .map(|entry| {
            let picture = match entry {
                MenuBarEntry::Item {
                    picture: Some(key), ..
                } => model.pictures.get(key),
                _ => None,
            };
            (entry, picture)
        })
        .collect()
}

#[derive(Debug, PartialEq, Eq)]
enum Choice<'a> {
    Quit,
    Item {
        id: &'a str,
        /// The window that hears it comes forward first.
        reveal: bool,
    },
}

/// What a click on `menu_id` asks for; `None` for another menu's item.
fn chosen(menu_id: &str) -> Option<Choice<'_>> {
    let (id, reveal) = match menu_id.strip_prefix(QUIET_ITEM_ID_PREFIX) {
        Some(id) => (id, false),
        None => (menu_id.strip_prefix(ITEM_ID_PREFIX)?, true),
    };
    Some(match id {
        QUIT_ID => Choice::Quit,
        id => Choice::Item { id, reveal },
    })
}

fn menu_event<R: Runtime>(app: &AppHandle<R>, event: MenuEvent) {
    match chosen(&event.id().0) {
        Some(Choice::Quit) => quit(app),
        Some(Choice::Item { id, reveal }) => tell_owner(app, id, reveal),
        None => {}
    }
}

/// The app's own Quit, never a bare process exit: macOS asks first, as its
/// app menu's Quit does, and `exit` then closes every window durably
/// (`DurableWindowExitCoordinator`) before the process ends.
fn quit<R: Runtime>(app: &AppHandle<R>) {
    #[cfg(target_os = "macos")]
    {
        // Chosen in the menu bar, the app may be behind another one: its
        // prompt opens in front only once one of its windows is.
        if let Some(window) = owner_window(app) {
            crate::durable_window_exit::reveal_window(&window);
        }
        crate::durable_window_exit::confirm_quit(app);
    }
    #[cfg(not(target_os = "macos"))]
    app.exit(0);
}

#[derive(Clone, Serialize)]
struct Chosen<'a> {
    id: &'a str,
}

fn tell_owner<R: Runtime>(app: &AppHandle<R>, id: &str, reveal: bool) {
    let Some(window) = owner_window(app) else {
        return;
    };
    if reveal {
        crate::durable_window_exit::reveal_window(&window);
    }
    let label = window.label();
    if let Err(error) = app.emit_to(label, CHOSEN_EVENT, Chosen { id }) {
        eprintln!("[menu-bar] choice not delivered: label={label} error={error}");
    }
}

/// The open window that hears the menu's choices (`recipient`).
fn owner_window<R: Runtime>(app: &AppHandle<R>) -> Option<WebviewWindow<R>> {
    let owner = app
        .try_state::<MenuBarState<R>>()
        .and_then(|state| lock(&state.owner).clone());
    let label = recipient(owner.as_deref(), |label| {
        app.get_webview_window(label).is_some()
    })?;
    app.get_webview_window(label)
}

/// The window that hears a choice: the one that drew the menu last, or the
/// main window once that one is gone.
fn recipient(owner: Option<&str>, open: impl Fn(&str) -> bool) -> Option<&str> {
    owner
        .into_iter()
        .chain([MAIN_WINDOW_LABEL])
        .find(|label| open(label))
}

/// Linux: a tray menu's rows reach the desktop with their pictures only while
/// the app's own GTK is set to show pictures in menus, which most desktops
/// leave off. A row's avatar, with the mark of one that waits, is half of
/// what the row says, so the app sets it for itself. Main thread, where GTK
/// runs.
#[cfg(all(target_os = "linux", not(test)))]
fn rows_carry_pictures() {
    use gtk::prelude::*;

    const MENU_PICTURES: &str = "gtk-menu-images";
    let Some(settings) = gtk::Settings::default() else {
        return;
    };
    // An old setting: a GTK that has dropped it is left as it is.
    let known = settings
        .find_property(MENU_PICTURES)
        .is_some_and(|setting| setting.value_type() == gtk::glib::Type::BOOL);
    if known {
        settings.set_property(MENU_PICTURES, true);
    }
}

#[cfg(not(all(target_os = "linux", not(test))))]
fn rows_carry_pictures() {}

/// Whether this desktop can draw the tray. Linux draws it through
/// libappindicator, whose loader panics when the library is missing, so it is
/// looked for first; macOS and Windows always have one.
fn tray_available() -> bool {
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        static AVAILABLE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *AVAILABLE.get_or_init(|| {
            let found = tray_library(library_loads);
            if found.is_none() {
                eprintln!(
                    "[menu-bar] no tray: neither libayatana-appindicator3 nor libappindicator3 loads"
                );
            }
            found.is_some()
        })
    }
    #[cfg(not(all(unix, not(target_os = "macos"))))]
    {
        true
    }
}

/// The names libappindicator-sys opens, in its order, before it panics: the
/// versioned ones, then the unversioned ones of its default `backcompat`
/// feature, which tray-icon keeps.
#[cfg(any(all(unix, not(target_os = "macos")), test))]
const APPINDICATOR_LIBRARIES: [&str; 4] = [
    "libayatana-appindicator3.so.1",
    "libappindicator3.so.1",
    "libayatana-appindicator3.so",
    "libappindicator3.so",
];

/// The first tray library `loads` opens, if any.
#[cfg(any(all(unix, not(target_os = "macos")), test))]
fn tray_library(mut loads: impl FnMut(&str) -> bool) -> Option<&'static str> {
    APPINDICATOR_LIBRARIES.into_iter().find(|name| loads(name))
}

#[cfg(all(unix, not(target_os = "macos")))]
fn library_loads(name: &str) -> bool {
    let Ok(name) = std::ffi::CString::new(name) else {
        return false;
    };
    // SAFETY: `name` is NUL-terminated and outlives the call. A library that
    // loads stays loaded: the tray opens it next, and a GTK library is not
    // safe to unload.
    let library = unsafe { libc::dlopen(name.as_ptr(), libc::RTLD_LAZY | libc::RTLD_LOCAL) };
    !library.is_null()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn rgba(bytes: &[u8]) -> String {
        base64::engine::general_purpose::STANDARD.encode(bytes)
    }

    fn model(value: serde_json::Value) -> MenuBarModel {
        serde_json::from_value(value).unwrap()
    }

    fn sample() -> serde_json::Value {
        json!({
            "icon": "tray",
            "iconTemplate": true,
            "title": "2",
            "tooltip": "Dure",
            "items": [
                { "kind": "item", "id": "agent:a", "text": "Fix & ship", "picture": "dot" },
                { "kind": "separator" },
                { "kind": "item", "id": "agent:b", "text": "Waiting", "enabled": false, "accelerator": "Control+Space", "reveal": false },
                { "kind": "item", "id": "quit", "text": "Quit Dure", "picture": null, "enabled": true },
            ],
            "pictures": {
                "tray": { "width": 1, "height": 1, "rgba": rgba(&[0, 0, 0, 255]) },
                "dot": { "width": 2, "height": 1, "rgba": rgba(&[255, 0, 0, 255, 0, 255, 0, 255]) },
            },
        })
    }

    #[test]
    fn the_frontend_model_parses_as_the_contract_spells_it() {
        let parsed = model(sample());

        assert_eq!(parsed.icon, "tray");
        assert!(parsed.icon_template);
        assert_eq!(parsed.title.as_deref(), Some("2"));
        assert_eq!(parsed.tooltip, "Dure");
        assert_eq!(
            parsed.items,
            vec![
                MenuBarEntry::Item {
                    id: "agent:a".into(),
                    text: "Fix & ship".into(),
                    picture: Some("dot".into()),
                    enabled: None,
                    accelerator: None,
                    reveal: None,
                },
                MenuBarEntry::Separator,
                MenuBarEntry::Item {
                    id: "agent:b".into(),
                    text: "Waiting".into(),
                    picture: None,
                    enabled: Some(false),
                    accelerator: Some("Control+Space".into()),
                    reveal: Some(false),
                },
                MenuBarEntry::Item {
                    id: "quit".into(),
                    text: "Quit Dure".into(),
                    picture: None,
                    enabled: Some(true),
                    accelerator: None,
                    reveal: None,
                },
            ]
        );
        assert_eq!(
            parsed.pictures["tray"],
            MenuBarPicture {
                width: 1,
                height: 1,
                rgba: "AAAA/w==".into(),
            }
        );
    }

    #[test]
    fn a_missing_or_null_title_clears_it() {
        let mut value = sample();
        value["title"] = serde_json::Value::Null;
        assert_eq!(model(value.clone()).title, None);
        value.as_object_mut().unwrap().remove("title");
        assert_eq!(model(value).title, None);
    }

    #[test]
    fn an_entry_of_another_kind_is_refused() {
        let mut value = sample();
        value["items"] = json!([{ "kind": "submenu", "id": "x", "text": "X" }]);
        assert!(serde_json::from_value::<MenuBarModel>(value).is_err());
    }

    #[test]
    fn the_answer_is_one_of_two_words() {
        assert_eq!(
            serde_json::to_value(MenuBarShown::Shown).unwrap(),
            json!("shown")
        );
        assert_eq!(
            serde_json::to_value(MenuBarShown::Unavailable).unwrap(),
            json!("unavailable")
        );
    }

    #[test]
    fn the_plan_lists_each_entry_under_an_id_of_the_tray() {
        let plan = plan(&model(sample())).unwrap();

        assert_eq!(
            plan.icon,
            Picture {
                width: 1,
                height: 1,
                rgba: vec![0, 0, 0, 255],
            }
        );
        assert_eq!(
            plan.entries,
            vec![
                PlannedEntry::Item {
                    menu_id: "dure-menu-bar:agent:a".into(),
                    text: "Fix && ship".into(),
                    enabled: true,
                    picture: Some(Picture {
                        width: 2,
                        height: 1,
                        rgba: vec![255, 0, 0, 255, 0, 255, 0, 255],
                    }),
                    accelerator: None,
                },
                PlannedEntry::Separator,
                PlannedEntry::Item {
                    menu_id: "dure-menu-bar-quiet:agent:b".into(),
                    text: "Waiting".into(),
                    enabled: false,
                    picture: None,
                    accelerator: Some("Control+Space".into()),
                },
                PlannedEntry::Item {
                    menu_id: "dure-menu-bar:quit".into(),
                    text: "Quit Dure".into(),
                    enabled: true,
                    picture: None,
                    accelerator: None,
                },
            ]
        );
    }

    fn refusal(change: impl FnOnce(&mut serde_json::Value)) -> String {
        let mut value = sample();
        change(&mut value);
        plan(&model(value)).unwrap_err()
    }

    #[test]
    fn a_picture_whose_bytes_do_not_fill_its_size_is_refused() {
        let short = refusal(|value| value["pictures"]["dot"]["rgba"] = json!(rgba(&[1, 2, 3, 4])));
        assert!(short.contains("\"dot\" has 4 bytes, not the 8"), "{short}");

        let zero_wide = refusal(|value| value["pictures"]["tray"]["width"] = json!(0));
        assert!(zero_wide.contains("\"tray\" has 4 bytes"), "{zero_wide}");

        let empty = refusal(|value| {
            value["pictures"]["tray"] = json!({ "width": 0, "height": 0, "rgba": "" });
        });
        assert!(empty.contains("\"tray\" has 0 bytes"), "{empty}");

        let huge = refusal(|value| {
            value["pictures"]["tray"]["width"] = json!(u32::MAX);
            value["pictures"]["tray"]["height"] = json!(u32::MAX);
        });
        assert!(huge.contains("\"tray\" has 4 bytes"), "{huge}");
    }

    #[test]
    fn an_unused_picture_is_checked_too() {
        let refused = refusal(|value| {
            value["pictures"]["spare"] = json!({ "width": 1, "height": 1, "rgba": "%%%%" });
        });
        assert!(refused.contains("\"spare\" is not base64"), "{refused}");
    }

    #[test]
    fn a_key_that_names_no_picture_is_refused() {
        let icon = refusal(|value| value["icon"] = json!("gone"));
        assert_eq!(icon, "the menu bar has no picture \"gone\"");

        let item = refusal(|value| value["items"][0]["picture"] = json!("gone"));
        assert_eq!(item, "the menu bar has no picture \"gone\"");
    }

    #[test]
    fn an_id_listed_twice_is_refused() {
        let refused = refusal(|value| value["items"][2]["id"] = json!("agent:a"));
        assert_eq!(refused, "the menu bar lists \"agent:a\" twice");
    }

    #[test]
    fn the_first_draw_sets_every_part() {
        assert_eq!(
            Changes::between(None, &model(sample())),
            Changes {
                icon: true,
                title: true,
                tooltip: true,
                rows: Rows::Others,
            }
        );
    }

    #[test]
    fn only_the_rows_that_say_something_else_are_told_from_other_rows() {
        let drawn = model(sample());
        let rows = |change: fn(&mut serde_json::Value)| {
            let mut value = sample();
            change(&mut value);
            Changes::between(Some(&drawn), &model(value)).rows
        };

        assert_eq!(
            rows(|value| value["items"][2]["text"] = json!("3 waiting for you")),
            Rows::Words(vec![2])
        );
        assert_eq!(
            rows(|value| {
                value["items"][0]["text"] = json!("Ship");
                value["items"][3]["text"] = json!("Quit");
            }),
            Rows::Words(vec![0, 3])
        );
        // Anything else about a row makes the rows again.
        let others: [fn(&mut serde_json::Value); 6] = [
            |value| value["items"][2]["id"] = json!("agent:c"),
            |value| value["items"][2]["enabled"] = json!(true),
            |value| value["items"][2]["accelerator"] = json!("Control+K"),
            |value| value["items"][2]["reveal"] = json!(true),
            |value| value["items"][2]["picture"] = json!("dot"),
            |value| drop(value["items"].as_array_mut().unwrap().pop()),
        ];
        for change in others {
            assert_eq!(rows(change), Rows::Others);
        }
        assert_eq!(
            rows(|value| {
                value["items"][0]["text"] = json!("Ship");
                value["items"][1] = json!({ "kind": "item", "id": "x", "text": "X" });
            }),
            Rows::Others
        );
    }

    #[test]
    fn a_new_model_changes_only_the_parts_it_changes() {
        let drawn = model(sample());
        let changed = |change: fn(&mut serde_json::Value)| {
            let mut value = sample();
            change(&mut value);
            Changes::between(Some(&drawn), &model(value))
        };
        let none = || Changes {
            icon: false,
            title: false,
            tooltip: false,
            rows: Rows::Same,
        };

        assert_eq!(changed(|_| {}), none());
        assert_eq!(
            changed(|value| value["title"] = json!("3")),
            Changes {
                title: true,
                ..none()
            }
        );
        assert_eq!(
            changed(|value| value["tooltip"] = json!("Dure: 3")),
            Changes {
                tooltip: true,
                ..none()
            }
        );
        assert_eq!(
            changed(|value| value["iconTemplate"] = json!(false)),
            Changes {
                icon: true,
                ..none()
            }
        );
        assert_eq!(
            changed(|value| value["pictures"]["tray"]["rgba"] = json!(rgba(&[9, 9, 9, 255]))),
            Changes {
                icon: true,
                ..none()
            }
        );
        assert_eq!(
            changed(|value| value["items"][1] = json!({ "kind": "item", "id": "x", "text": "X" })),
            Changes {
                rows: Rows::Others,
                ..none()
            }
        );
        assert_eq!(
            changed(|value| value["pictures"]["dot"]["rgba"] = json!(rgba(&[0; 8]))),
            Changes {
                rows: Rows::Others,
                ..none()
            }
        );
        // A picture nothing draws changes nothing drawn.
        assert_eq!(
            changed(|value| {
                value["pictures"]["spare"] =
                    json!({ "width": 1, "height": 1, "rgba": rgba(&[0; 4]) });
            }),
            none()
        );
    }

    #[test]
    fn quit_is_answered_here_and_every_other_item_is_told_to_the_frontend() {
        assert_eq!(chosen("dure-menu-bar:quit"), Some(Choice::Quit));
        assert_eq!(
            chosen("dure-menu-bar:agent:a"),
            Some(Choice::Item {
                id: "agent:a",
                reveal: true
            })
        );
        assert_eq!(
            chosen("dure-menu-bar:"),
            Some(Choice::Item {
                id: "",
                reveal: true
            })
        );
        // A row that says so leaves the app's window where it is; Quit asks
        // first either way.
        assert_eq!(
            chosen("dure-menu-bar-quiet:quick-message"),
            Some(Choice::Item {
                id: "quick-message",
                reveal: false
            })
        );
        assert_eq!(chosen("dure-menu-bar-quiet:quit"), Some(Choice::Quit));
        // The app menu's items, its own durable Quit among them, are not the tray's.
        assert_eq!(chosen("quit"), None);
        assert_eq!(chosen("dure.durable-quit"), None);
        assert_eq!(chosen("7"), None);
    }

    #[test]
    fn a_choice_goes_to_the_window_that_drew_the_menu_while_it_is_open() {
        let open = |labels: &'static [&'static str]| move |label: &str| labels.contains(&label);

        assert_eq!(
            recipient(Some("win-9-9"), open(&["main", "win-9-9"])),
            Some("win-9-9")
        );
        assert_eq!(recipient(Some("win-9-9"), open(&["main"])), Some("main"));
        assert_eq!(recipient(None, open(&["main"])), Some("main"));
        assert_eq!(recipient(Some("win-9-9"), open(&[])), None);
    }

    #[test]
    fn the_tray_is_unavailable_only_when_no_name_the_library_tries_loads() {
        let mut tried = Vec::new();
        assert_eq!(
            tray_library(|name| {
                tried.push(name.to_string());
                false
            }),
            None
        );
        assert_eq!(tried, APPINDICATOR_LIBRARIES);

        assert_eq!(
            tray_library(|name| name == "libappindicator3.so.1"),
            Some("libappindicator3.so.1")
        );
        assert_eq!(
            tray_library(|name| name.ends_with(".so")),
            Some("libayatana-appindicator3.so")
        );
        assert_eq!(
            tray_library(|_| true),
            Some("libayatana-appindicator3.so.1")
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_loader_opens_a_library_that_exists_and_no_other() {
        assert!(library_loads("libc.so.6"));
        assert!(!library_loads("libdure-no-such-library.so.1"));
    }
}
