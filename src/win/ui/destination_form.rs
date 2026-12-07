//! Pure form state and layout for adding or editing a custom destination.

use std::path::PathBuf;

use windows_sys::Win32::Graphics::Gdi::{DT_CENTER, DT_END_ELLIPSIS, DT_PATH_ELLIPSIS, DT_RIGHT, DT_SINGLELINE, DT_VCENTER};
use windows_sys::Win32::UI::WindowsAndMessaging::{IDCANCEL, IDOK};

use super::control::{Deco, Item, Kind, Look, Surface};
use super::page::ASK_W;
use super::paint::{Font, Rect, glyph};
use super::theme::{self, Role};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Form {
    pub name: String,
    /// Skills, agents, instructions, in that order.
    pub folders: [Option<PathBuf>; 3],
    /// Whether each of those types syncs by default when this destination is selected.
    pub kind_on: [bool; 3],
    pub use_by_default: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Add,
    Edit,
}

#[derive(Debug)]
pub struct Request {
    pub mode: Mode,
    pub initial: Form,
    /// In edit mode this may include the current name. The other names are reserved.
    pub existing_names: Vec<String>,
    /// A refusal from a previous save, shown until a field changes.
    pub error: Option<String>,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub enum Outcome {
    Saved(Form),
    #[default]
    Cancelled,
}

const TYPES: [(&str, char); 4] = [("Skills", glyph::SKILL), ("Agents", glyph::AGENT), ("Instructions", glyph::INSTRUCTION), ("Plugins", glyph::PLUGIN)];
const FILE_TYPES: usize = 3;

pub(super) mod id {
    use super::{FILE_TYPES, IDCANCEL, IDOK};

    pub const HEADING: i32 = 600;
    pub const DESCRIPTION: i32 = 601;
    pub const NAME_LABEL: i32 = 602;
    pub const NAME: i32 = 603;
    pub const TYPE_HEADER: i32 = 604;
    pub const FOLDER_HEADER: i32 = 605;
    pub const SYNC_HEADER: i32 = 606;
    pub const DEFAULT_LABEL: i32 = 630;
    pub const USE_DEFAULT: i32 = 631;
    pub const DEFAULT_CAPTION: i32 = 632;
    pub const STATUS: i32 = 633;
    pub const OK: i32 = IDOK;
    pub const CANCEL: i32 = IDCANCEL;

    // Text and a switch need different ids so that the control layer creates a new Tab stop.
    pub const fn row(index: usize) -> [i32; 5] {
        let first = 610 + 5 * index as i32;
        [first, first + 1, first + 2, first + 3, first + 4]
    }

    pub fn pick(id: i32) -> Option<usize> {
        (0..FILE_TYPES).find(|&i| row(i)[2] == id)
    }

    pub fn kind_switch(id: i32) -> Option<usize> {
        (0..FILE_TYPES).find(|&i| row(i)[4] == id)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Pick {
    generation: u64,
    row: usize,
}

pub(super) struct Editor {
    mode: Mode,
    form: Form,
    reserved: Vec<String>,
    request_error: Option<String>,
    picker_error: Option<String>,
    generation: u64,
    pick: Option<Pick>,
    cancelled: bool,
}

impl Editor {
    pub(super) fn new(Request { mode, mut initial, existing_names, error }: Request) -> Self {
        let mut reserved: Vec<_> = existing_names.iter().map(|name| name_key(name)).collect();
        if mode == Mode::Edit {
            let own_name = name_key(&initial.name);
            if let Some(index) = reserved.iter().position(|name| *name == own_name) {
                reserved.swap_remove(index);
            }
        }
        for (folder, on) in initial.folders.iter().zip(&mut initial.kind_on) {
            *on &= folder.is_some();
        }
        Self { mode, form: initial, reserved, request_error: error, picker_error: None, generation: 0, pick: None, cancelled: false }
    }

    fn validation(&self) -> Option<&'static str> {
        let key = name_key(&self.form.name);
        if key.is_empty() {
            Some("Enter a name for this destination.")
        } else if self.reserved.contains(&key) {
            Some("That destination name is already in use.")
        } else if self.form.folders.iter().all(Option::is_none) {
            Some("Choose at least one destination folder.")
        } else {
            None
        }
    }

    fn notice(&self) -> Option<&str> {
        self.request_error.as_deref().or(self.picker_error.as_deref()).or_else(|| self.validation())
    }

    fn changed(&mut self) {
        self.request_error = None;
        self.picker_error = None;
    }

    pub(super) fn set_name(&mut self, name: String) -> bool {
        if !self.editable() || self.form.name == name {
            return false;
        }
        self.form.name = name;
        self.changed();
        true
    }

    pub(super) fn toggle_kind(&mut self, row: usize) -> bool {
        if !self.editable() || self.form.folders.get(row).is_none_or(Option::is_none) {
            return false;
        }
        self.form.kind_on[row] = !self.form.kind_on[row];
        self.changed();
        true
    }

    pub(super) fn toggle_default(&mut self) -> bool {
        if !self.editable() {
            return false;
        }
        self.form.use_by_default = !self.form.use_by_default;
        self.changed();
        true
    }

    pub(super) fn editable(&self) -> bool {
        !self.cancelled && self.pick.is_none()
    }

    pub(super) fn begin_pick(&mut self, row: usize) -> Option<(Pick, String)> {
        let folder = self.form.folders.get(row)?;
        if self.cancelled {
            return None;
        }
        self.generation = self.generation.wrapping_add(1);
        let pick = Pick { generation: self.generation, row };
        self.pick = Some(pick);
        Some((pick, folder_action(row, folder.is_some())))
    }

    pub(super) fn wants_pick(&self, pick: Pick) -> bool {
        !self.cancelled && self.pick == Some(pick)
    }

    pub(super) fn complete_pick(&mut self, pick: Pick, outcome: Result<Option<PathBuf>, String>) -> bool {
        if self.pick != Some(pick) {
            return false;
        }
        self.pick = None;
        if self.cancelled {
            return false;
        }
        match outcome {
            Ok(None) => false,
            Ok(Some(path)) => {
                if self.form.folders[pick.row].as_ref() != Some(&path) || !self.form.kind_on[pick.row] {
                    self.form.folders[pick.row] = Some(path);
                    self.form.kind_on[pick.row] = true;
                    self.changed();
                    true
                } else {
                    self.picker_error.take().is_some()
                }
            }
            Err(error) => {
                self.picker_error = Some(error);
                true
            }
        }
    }

    /// Ask to close a running picker; the dialog itself waits for the picker to return.
    pub(super) fn cancel(&mut self) -> bool {
        self.cancelled = true;
        self.pick.is_some()
    }

    pub(super) fn cancelled(&self) -> bool {
        self.cancelled && self.pick.is_none()
    }

    pub(super) fn saved(&self) -> Option<Form> {
        if !self.editable() || self.validation().is_some() {
            return None;
        }
        let mut form = self.form.clone();
        form.name = form.name.trim().into();
        Some(form)
    }

    pub(super) fn surface(&self, name_focused: bool) -> Surface {
        surface(self, name_focused)
    }
}

fn name_key(name: &str) -> String {
    name.trim().to_lowercase()
}

fn folder_action(row: usize, change: bool) -> String {
    format!("{} folder for {}", if change { "Change" } else { "Choose" }, TYPES[row].0)
}

const PAD: i32 = 24;
const WIDTH: i32 = ASK_W - 2 * PAD;
const RIGHT: i32 = ASK_W - PAD;
const CARD_INSET: i32 = 12;
const INNER: i32 = PAD + CARD_INSET;
const INNER_RIGHT: i32 = RIGHT - CARD_INSET;
const FOLDER_X: i32 = INNER + 116;
const SYNC_W: i32 = 86;
const SYNC_X: i32 = INNER_RIGHT - SYNC_W;
const FOLDER_W: i32 = SYNC_X - FOLDER_X - 12;
const HEAD_H: i32 = 34;
const ROW_H: i32 = 48;
const LINE: u32 = DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS;

fn text(surface: &mut Surface, id: i32, at: Rect, words: impl Into<String>, font: Font, ink: Role, flags: u32) {
    item(surface, id, at, words, Look::Text { font, ink, flags }, true);
}

fn item(surface: &mut Surface, id: i32, at: Rect, text: impl Into<String>, look: Look, enabled: bool) {
    surface.items.push(Item { id, at, text: text.into(), look, enabled });
}

fn fill(surface: &mut Surface, at: Rect, radius: i32, fill: Role, border: Role) {
    surface.decos.push(Deco::Fill { at, radius, fill, border });
}

fn surface(editor: &Editor, name_focused: bool) -> Surface {
    let mut s = Surface::default();
    let form = &editor.form;
    let (heading, ok) = match editor.mode {
        Mode::Add => ("Add custom destination", "Add destination"),
        Mode::Edit => ("Edit custom destination", "Save"),
    };
    text(&mut s, id::HEADING, [PAD, 18, WIDTH, 28], heading, Font::Title, Role::Text, LINE);
    text(
        &mut s,
        id::DESCRIPTION,
        [PAD, 50, WIDTH, 20],
        "Choose a name and folders for the file types this destination accepts.",
        Font::Caption,
        Role::Text2,
        LINE,
    );
    text(&mut s, id::NAME_LABEL, [PAD, 80, WIDTH, 20], "Name", Font::Body, Role::Text, LINE);
    let edit_y = 104;
    fill(&mut s, [PAD, edit_y, WIDTH, 32], 4, theme::edit_fill(name_focused), Role::CtlBorder);
    if name_focused {
        fill(&mut s, [PAD + 1, edit_y + 30, WIDTH - 2, 2], 0, Role::Accent, Role::None);
    } else {
        fill(&mut s, [PAD + 3, edit_y + 31, WIDTH - 6, 1], 0, Role::CtlBottom, Role::None);
    }
    item(&mut s, id::NAME, [PAD + 11, edit_y + 6, WIDTH - 22, 20], &form.name, Look::Edit { secret: false }, true);

    let card_y = edit_y + 52;
    let card_h = HEAD_H + TYPES.len() as i32 * ROW_H;
    fill(&mut s, [PAD, card_y, WIDTH, card_h], 6, Role::Card, Role::CardBorder);
    text(&mut s, id::TYPE_HEADER, [INNER, card_y, 110, HEAD_H], "Content type", Font::Caption, Role::Text2, LINE);
    text(&mut s, id::FOLDER_HEADER, [FOLDER_X, card_y, FOLDER_W, HEAD_H], "Destination folder", Font::Caption, Role::Text2, LINE);
    text(&mut s, id::SYNC_HEADER, [SYNC_X, card_y, SYNC_W, HEAD_H], "Default sync", Font::Caption, Role::Text2, LINE | DT_RIGHT);
    for (index, (kind, icon)) in TYPES.into_iter().enumerate() {
        let y = card_y + HEAD_H + index as i32 * ROW_H;
        let ids = id::row(index);
        fill(&mut s, [INNER, y, INNER_RIGHT - INNER, 1], 0, Role::Divider, Role::None);
        s.decos.push(Deco::Glyph { at: [INNER, y, 16, ROW_H], ch: icon, size: 16, ink: Role::Text });
        text(&mut s, ids[0], [INNER + 24, y, FOLDER_X - INNER - 30, ROW_H], kind, Font::Body, Role::Text, LINE);
        match form.folders.get(index) {
            Some(Some(path)) => {
                let path_w = FOLDER_W - 42;
                text(
                    &mut s,
                    ids[1],
                    [FOLDER_X, y, path_w, ROW_H],
                    path.to_string_lossy(),
                    Font::Body,
                    Role::Text,
                    DT_SINGLELINE | DT_VCENTER | DT_PATH_ELLIPSIS,
                );
                picker_button(&mut s, ids[2], [FOLDER_X + path_w + 8, y + (ROW_H - 32) / 2, 34, 32], index, true);
                let on = form.kind_on[index];
                let state = if on { "On" } else { "Off" };
                item(&mut s, ids[4], [SYNC_X, y + (ROW_H - 32) / 2, SYNC_W, 32], format!("Default sync for {kind}: {state}"), Look::Toggle { on }, true);
                continue;
            }
            Some(None) => picker_button(&mut s, ids[2], [FOLDER_X, y + (ROW_H - 32) / 2, 126, 32], index, false),
            None => text(&mut s, ids[1], [FOLDER_X, y, FOLDER_W, ROW_H], "Requires an app installer", Font::Body, Role::Text2, LINE),
        }
        text(&mut s, ids[3], [INNER_RIGHT - 40, y, 40, ROW_H], "–", Font::Body, Role::Text2, LINE | DT_CENTER);
    }

    let y = card_y + card_h + 16;
    let default = form.use_by_default;
    let (state, caption) =
        if default { ("On", "On: used for sources that follow Settings.") } else { ("Off", "Off: available in Preview, but not selected automatically.") };
    let label = "Use this destination by default";
    text(&mut s, id::DEFAULT_LABEL, [PAD, y, WIDTH - SYNC_W - 8, 32], label, Font::Strong, Role::Text, LINE);
    item(&mut s, id::USE_DEFAULT, [RIGHT - SYNC_W, y, SYNC_W, 32], format!("{label}: {state}"), Look::Toggle { on: default }, true);
    text(&mut s, id::DEFAULT_CAPTION, [PAD, y + 32, WIDTH, 20], caption, Font::Caption, Role::Text2, LINE);
    if let Some(error) = editor.notice() {
        text(&mut s, id::STATUS, [PAD, y + 56, WIDTH, 20], error, Font::Caption, Role::Err, LINE);
    }
    let foot = y + 84;
    s.height = foot + 56;
    s.decos.insert(0, Deco::Fill { at: [0, 0, ASK_W, foot], radius: 0, fill: Role::Bg, border: Role::None });
    fill(&mut s, [0, foot, ASK_W, 56], 0, Role::DialogFoot, Role::None);
    fill(&mut s, [0, foot, ASK_W, 1], 0, Role::Divider, Role::None);
    item(&mut s, id::OK, [RIGHT - 230, foot + 12, 142, 32], ok, Look::Button { kind: Kind::Accent, glyph: None }, editor.validation().is_none());
    item(&mut s, id::CANCEL, [RIGHT - 80, foot + 12, 80, 32], "Cancel", Look::Button { kind: Kind::Standard, glyph: None }, true);
    s
}

fn picker_button(surface: &mut Surface, id: i32, at: Rect, row: usize, change: bool) {
    // The existing icon button does not paint its window text, so it can keep the full accessible name.
    fill(surface, at, 4, Role::Ctl, Role::CtlBorder);
    if !change {
        surface.decos.push(Deco::Text { at, text: "Choose folder…".into(), font: Font::Body, ink: Role::Text, flags: LINE | DT_CENTER });
    }
    item(surface, id, at, folder_action(row, change), Look::Button { kind: Kind::Icon, glyph: change.then_some(glyph::MORE) }, true);
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::super::scale;
    use super::*;

    fn add() -> Editor {
        Editor::new(Request { mode: Mode::Add, initial: Form::default(), existing_names: vec!["Research tools".into(), "Café".into()], error: None })
    }

    fn item_of(surface: &Surface, id: i32) -> &Item {
        surface.items.iter().find(|item| item.id == id).unwrap_or_else(|| panic!("control {id} is missing"))
    }

    fn choose(editor: &mut Editor, row: usize, path: &str) {
        let (pick, _) = editor.begin_pick(row).unwrap();
        assert!(editor.complete_pick(pick, Ok(Some(path.into()))));
    }

    #[test]
    fn rows_are_compact_and_all_cells_center_at_both_dpis() {
        let mut editor = add();
        choose(&mut editor, 0, r"C:\chosen\skills");
        let surface = editor.surface(false);
        let [_, top, _, height] = surface
            .decos
            .iter()
            .find_map(|deco| match deco {
                Deco::Fill { at, border: Role::CardBorder, .. } => Some(*at),
                _ => None,
            })
            .expect("content card");
        let cuts: Vec<_> = surface
            .decos
            .iter()
            .filter_map(|deco| match deco {
                Deco::Fill { at: [_, y, _, 1], fill: Role::Divider, .. } if (top..top + height).contains(y) => Some(*y),
                _ => None,
            })
            .chain([top + height])
            .collect();
        assert_eq!(cuts.len(), 5);
        for dpi in [96, 144] {
            for row in cuts.windows(2) {
                let (top, bottom) = (scale(row[0], dpi), scale(row[1], dpi));
                let dips = (bottom - top) * 96 / dpi as i32;
                assert!((46..=50).contains(&dips) && dips < 58, "{dpi} DPI row was {dips} DIPs");
                let centered = |[_, y, _, h]: Rect| {
                    assert!((scale(y, dpi) + scale(y + h, dpi) - top - bottom).abs() <= 1, "{dpi} DPI: y={y}, h={h}, row={row:?}");
                };
                let cells: Vec<_> = surface.items.iter().filter(|cell| (row[0]..row[1]).contains(&cell.at[1])).collect();
                assert!((3..=4).contains(&cells.len()));
                for cell in cells {
                    centered(cell.at);
                }
                for deco in &surface.decos {
                    match *deco {
                        Deco::Glyph { at, .. } | Deco::Text { at, .. } if (row[0]..row[1]).contains(&at[1]) => centered(at),
                        _ => {}
                    }
                }
            }
        }
    }

    #[test]
    fn name_label_sits_above_the_native_edit() {
        let surface = add().surface(true);
        let label = item_of(&surface, id::NAME_LABEL);
        let edit = item_of(&surface, id::NAME);
        assert_eq!(label.text, "Name");
        assert!(label.at[1] + label.at[3] < edit.at[1] && label.at[0] <= edit.at[0]);
        assert_eq!(edit.look, Look::Edit { secret: false });
    }

    #[test]
    fn picking_replaces_the_button_label_with_a_path_and_a_named_ellipsis() {
        let mut editor = add();
        let [_, path, pick, dash, toggle] = id::row(0);
        let empty = editor.surface(false);
        let button = item_of(&empty, pick);
        assert_eq!(button.text, "Choose folder for Skills");
        assert!(matches!(button.look, Look::Button { glyph: None, .. }));
        assert!(empty.decos.iter().any(|d| matches!(d, Deco::Text { at, text, .. } if *at == button.at && text == "Choose folder…")));
        assert_eq!(item_of(&empty, dash).text, "–");
        assert!(!empty.items.iter().any(|i| i.id == path || i.id == toggle));

        choose(&mut editor, 0, r"C:\chosen\a very long directory name\skills");
        let chosen = editor.surface(false);
        let path = item_of(&chosen, path);
        let button = item_of(&chosen, pick);
        assert_eq!(path.text, r"C:\chosen\a very long directory name\skills");
        assert!(matches!(path.look, Look::Text { flags, .. } if flags & DT_PATH_ELLIPSIS != 0));
        assert_eq!(button.text, "Change folder for Skills");
        assert!(matches!(button.look, Look::Button { glyph: Some(glyph::MORE), .. }));
        assert!(!chosen.decos.iter().any(|d| matches!(d, Deco::Text { at, text, .. } if at[1] == button.at[1] && text == "Choose folder…")));
        assert!(!chosen.items.iter().any(|i| i.id == dash));
        assert!(item_of(&chosen, toggle).focusable());
    }

    #[test]
    fn plugins_never_get_a_folder_button_or_a_switch() {
        let mut editor = add();
        choose(&mut editor, 0, r"C:\chosen\skills");
        choose(&mut editor, 1, r"C:\chosen\agents");
        choose(&mut editor, 2, r"C:\chosen\instructions");
        let surface = editor.surface(false);
        let [kind, path, pick, dash, toggle] = id::row(3);
        let label = item_of(&surface, kind);
        assert_eq!(label.text, "Plugins");
        assert_eq!(item_of(&surface, path).text, "Requires an app installer");
        assert_eq!(item_of(&surface, dash).text, "–");
        assert!(surface.items.iter().filter(|item| item.at[1] >= label.at[1] && item.at[1] < label.at[1] + label.at[3]).all(|item| !item.focusable()));
        assert!(id::pick(pick).is_none() && id::kind_switch(toggle).is_none());
        assert!(editor.begin_pick(3).is_none());
    }

    #[test]
    fn invalid_fields_explain_what_to_do_and_disable_add() {
        let mut editor = add();
        for (name, reason) in [
            ("  ", "Enter a name for this destination."),
            ("research TOOLS", "That destination name is already in use."),
            ("CAFÉ", "That destination name is already in use."),
            ("  A new destination  ", "Choose at least one destination folder."),
        ] {
            editor.set_name(name.into());
            let s = editor.surface(false);
            assert_eq!(item_of(&s, id::HEADING).text, "Add custom destination");
            assert_eq!(item_of(&s, id::STATUS).text, reason);
            assert!(!item_of(&s, id::OK).enabled);
            assert!(editor.saved().is_none());
        }
        choose(&mut editor, 2, r"C:\chosen\instructions");
        let s = editor.surface(false);
        let ok = item_of(&s, id::OK);
        assert_eq!(ok.text, "Add destination");
        assert!(ok.enabled && matches!(ok.look, Look::Button { kind: Kind::Accent, .. }));
        assert!(!s.items.iter().any(|item| item.id == id::STATUS));
        assert_eq!(editor.saved().unwrap().name, "A new destination");
    }

    #[test]
    fn edit_can_keep_its_initial_name_but_not_another_destinations_name() {
        let initial = Form { name: "Research tools".into(), folders: [Some(r"C:\chosen\skills".into()), None, None], ..Form::default() };
        let mut editor = Editor::new(Request { mode: Mode::Edit, initial, existing_names: vec!["Research tools".into(), "Copilot".into()], error: None });
        editor.set_name("Research Tools".into());
        let s = editor.surface(false);
        assert_eq!(item_of(&s, id::HEADING).text, "Edit custom destination");
        assert_eq!(item_of(&s, id::OK).text, "Save");
        assert!(item_of(&s, id::OK).enabled);
        assert_eq!(editor.saved().unwrap().name, "Research Tools");
        editor.set_name("COPILOT".into());
        assert!(!item_of(&editor.surface(false), id::OK).enabled);
        assert!(editor.saved().is_none());
    }

    #[test]
    fn picking_enables_default_sync_for_that_type_only() {
        let mut editor = add();
        editor.set_name("Tools".into());
        assert!(!editor.toggle_kind(1));
        let s = editor.surface(false);
        assert_eq!(item_of(&s, id::USE_DEFAULT).look, Look::Toggle { on: false });
        assert_eq!(item_of(&s, id::DEFAULT_CAPTION).text, "Off: available in Preview, but not selected automatically.");
        choose(&mut editor, 1, r"C:\chosen\agents");
        let saved = editor.saved().unwrap();
        assert_eq!(saved.kind_on, [false, true, false]);
        assert!(!saved.use_by_default);
        assert!(editor.toggle_kind(1));
        assert_eq!(editor.saved().unwrap().kind_on, [false; 3]);
        choose(&mut editor, 1, r"C:\chosen\agents");
        assert!(editor.toggle_default());
        let s = editor.surface(false);
        assert_eq!(item_of(&s, id::USE_DEFAULT).look, Look::Toggle { on: true });
        assert_eq!(item_of(&s, id::DEFAULT_CAPTION).text, "On: used for sources that follow Settings.");
        let saved = editor.saved().unwrap();
        assert!(saved.use_by_default && saved.kind_on[1]);
    }

    #[test]
    fn closing_waits_for_the_picker_and_discards_its_reply() {
        let mut editor = add();
        editor.set_name("Tools".into());
        choose(&mut editor, 0, r"C:\chosen\skills");
        let before = editor.saved().unwrap();
        let (pick, _) = editor.begin_pick(0).unwrap();
        assert!(editor.wants_pick(pick));
        assert!(editor.cancel(), "the picker must close first");
        assert!(!editor.cancelled(), "the dialog cannot close inside Show");
        assert!(!editor.wants_pick(pick), "do not enter Show if COM pumped Cancel during setup");
        assert!(editor.cancel(), "a repeated Quit can retry closing a picker that is still running");
        assert!(!editor.complete_pick(pick, Ok(Some(r"C:\stale\skills".into()))));
        assert!(editor.cancelled());
        assert!(!editor.cancel(), "no picker remains to close");
        assert_eq!(editor.form, before);
        assert!(editor.saved().is_none());
    }

    #[test]
    fn a_new_pick_ignores_the_previous_generation_even_for_the_same_type() {
        let mut editor = add();
        let (first, _) = editor.begin_pick(0).unwrap();
        let (second, _) = editor.begin_pick(0).unwrap();
        assert!(!editor.wants_pick(first));
        assert!(!editor.complete_pick(first, Ok(Some(r"C:\stale\skills".into()))));
        assert!(editor.form.folders[0].is_none());
        assert!(editor.wants_pick(second));
        assert!(editor.complete_pick(second, Ok(Some(r"C:\chosen\skills".into()))));
        assert!(!editor.complete_pick(first, Err("old failure".into())));
        assert_eq!(editor.form.folders[0], Some(r"C:\chosen\skills".into()));
    }

    #[test]
    fn a_refusal_survives_a_cancelled_picker_until_a_field_changes() {
        let refusal = "That folder is already a destination.";
        let initial = Form { name: "Tools".into(), folders: [Some(r"C:\chosen\skills".into()), None, None], ..Form::default() };
        let mut editor = Editor::new(Request { mode: Mode::Add, initial, existing_names: vec![], error: Some(refusal.into()) });
        let (pick, _) = editor.begin_pick(0).unwrap();
        assert!(!editor.complete_pick(pick, Ok(None)));
        assert!(!editor.set_name("Tools".into()));
        assert_eq!(item_of(&editor.surface(false), id::STATUS).text, refusal);
        assert!(editor.set_name("My tools".into()));
        assert!(!editor.surface(false).items.iter().any(|item| item.id == id::STATUS));
    }

    #[test]
    fn a_picker_failure_is_visible_without_losing_an_existing_folder() {
        let mut editor = add();
        editor.set_name("Tools".into());
        choose(&mut editor, 0, r"C:\chosen\skills");
        let before = editor.saved().unwrap();
        let (pick, _) = editor.begin_pick(0).unwrap();
        let failure = "Windows could not open the folder picker.";
        assert!(editor.complete_pick(pick, Err(failure.into())));
        assert_eq!(item_of(&editor.surface(false), id::STATUS).text, failure);
        assert_eq!(editor.saved(), Some(before));
    }

    #[test]
    fn ids_are_unique_and_tab_order_preserves_row_order_when_a_switch_appears() {
        let mut editor = add();
        editor.set_name("Tools".into());
        for chosen in [false, true] {
            if chosen {
                choose(&mut editor, 0, r"C:\chosen\skills");
            }
            let s = editor.surface(false);
            let ids: HashSet<_> = s.items.iter().map(|item| item.id).collect();
            assert_eq!(ids.len(), s.items.len());
            let tabs: Vec<_> = s.items.iter().filter(|item| item.focusable()).collect();
            assert!(tabs.windows(2).all(|pair| (pair[0].at[1], pair[0].at[0]) <= (pair[1].at[1], pair[1].at[0])));
            let [_, _, skills, _, skill_switch] = id::row(0);
            let mut expected = vec![id::NAME, skills];
            if chosen {
                expected.push(skill_switch);
            }
            expected.extend([id::row(1)[2], id::row(2)[2], id::USE_DEFAULT]);
            if chosen {
                expected.push(id::OK);
            }
            expected.push(id::CANCEL);
            assert_eq!(tabs.iter().map(|item| item.id).collect::<Vec<_>>(), expected);
        }
    }
}
