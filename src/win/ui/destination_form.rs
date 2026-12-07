//! Pure form state and layout for adding or editing a custom destination.

use std::path::PathBuf;

use windows_sys::Win32::Graphics::Gdi::{DT_CENTER, DT_END_ELLIPSIS, DT_PATH_ELLIPSIS, DT_RIGHT, DT_SINGLELINE, DT_VCENTER};
use windows_sys::Win32::UI::WindowsAndMessaging::{IDCANCEL, IDOK};

use super::control::{Deco, Item, Kind, Look, Surface};
use super::page::{ASK_W, Fit, WRAP, wrap_report};
use super::paint::{Font, Rect, glyph};
use super::theme::{self, Role};
use crate::config::Config;
use crate::destination::{DestKind, DestinationInfo, ROUTED};
use crate::pathsafe::printable;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Form {
    pub name: String,
    /// Skills, agents, instructions, in that order.
    pub folders: [Option<PathBuf>; 3],
    /// Whether sources that follow Settings sync to these folders.
    pub kind_on: [bool; 3],
}

impl Form {
    pub(super) fn from_destination(dest: &DestinationInfo) -> Self {
        let mut form = Self { name: dest.name.clone(), ..Self::default() };
        for ty in &dest.types {
            if let Some(i) = ROUTED.iter().position(|&kind| kind == ty.kind) {
                form.folders[i] = ty.folder.as_ref().map(PathBuf::from);
                form.kind_on[i] = ty.supported && ty.default.on;
            }
        }
        form
    }

    pub(super) fn apply(&self, cfg: &mut Config, dest: Option<&DestinationInfo>) -> Result<String, String> {
        let id = match dest {
            Some(dest) => {
                check_original(cfg, dest)?;
                cfg.rename_custom_destination(&dest.id, &self.name)?;
                dest.id.clone()
            }
            None => cfg.add_custom_destination(&self.name)?,
        };
        for (i, kind) in ROUTED.into_iter().enumerate() {
            let folder = self.folders[i].as_ref().map(|path| path.to_str().ok_or("This folder name cannot be saved.")).transpose()?;
            cfg.set_custom_folder(&id, kind, folder)?;
            if folder.is_some() {
                let was_on = dest.and_then(|d| d.types.iter().find(|ty| ty.kind == kind)).is_some_and(|ty| ty.default.on);
                if self.kind_on[i] != was_on {
                    cfg.set_destination_default(&id, kind, Some(self.kind_on[i]))?;
                }
            }
        }
        Ok(id)
    }
}

pub(super) fn check_original(cfg: &Config, dest: &DestinationInfo) -> Result<(), String> {
    // The page shows the worker's list, which adds what it found on the disk; only a change of the settings counts.
    let shown = DestinationInfo { problem: None, ..dest.clone() };
    if cfg.destination_list().iter().any(|current| *current == shown && current.kind == DestKind::Custom) {
        Ok(())
    } else {
        Err("This destination changed. Close this window and open it again.".into())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Add,
    Edit,
}

#[derive(Clone, Debug)]
pub struct Request {
    pub mode: Mode,
    pub initial: Form,
    /// Names of the other destinations, not the one being edited.
    pub existing_names: Vec<String>,
    /// A refusal from a previous save, or the destination's problem when the window opens. Shown until a field changes.
    pub error: Option<String>,
}

impl Request {
    /// Adds a destination, or edits `original` as the page showed it.
    pub(super) fn open(original: Option<&DestinationInfo>, existing_names: Vec<String>) -> Self {
        match original {
            Some(dest) => Self { mode: Mode::Edit, initial: Form::from_destination(dest), existing_names, error: dest.problem.clone() },
            None => Self { mode: Mode::Add, initial: Form::default(), existing_names, error: None },
        }
    }

    pub(super) fn retry(mut self, outcome: Outcome, save: impl FnOnce(&Form) -> Result<(), String>) -> Option<Self> {
        let Outcome::Saved(form) = outcome else { return None };
        self.error = Some(save(&form).err().map(|why| super::sentence(&why))?);
        self.initial = form;
        Some(self)
    }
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
    pub const STATUS: i32 = 607;
    // 630–633 retired with the destination-wide default switch.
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
        let reserved = existing_names.iter().map(|name| name_key(name)).collect();
        for (folder, on) in initial.folders.iter().zip(&mut initial.kind_on) {
            *on &= folder.is_some();
        }
        Self { mode, form: initial, reserved, request_error: error, picker_error: None, generation: 0, pick: None, cancelled: false }
    }

    /// What still stops a save: a missing field reads as a hint, a name clash as an error.
    fn validation(&self) -> Option<(&'static str, Role)> {
        let key = name_key(&self.form.name);
        if key.is_empty() {
            Some(("Enter a name for this destination.", Role::Text2))
        } else if self.reserved.contains(&key) {
            Some(("That destination name is already in use.", Role::Err))
        } else if self.form.folders.iter().all(Option::is_none) {
            Some(("Choose at least one destination folder.", Role::Text2))
        } else {
            None
        }
    }

    fn notice(&self) -> Option<(&str, Role)> {
        match self.request_error.as_deref().or(self.picker_error.as_deref()) {
            Some(error) => Some((error, Role::Err)),
            None => self.validation(),
        }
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
                if self.form.folders[pick.row].as_ref() != Some(&path) {
                    self.form.folders[pick.row] = Some(path);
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

    pub(super) fn surface(&self, name_focused: bool, fit: Fit) -> Surface {
        surface(self, name_focused, fit)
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

fn surface(editor: &Editor, name_focused: bool, fit: Fit) -> Surface {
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
    item(&mut s, id::NAME_LABEL, [PAD, 80, WIDTH, 20], "Name", Look::EditLabel, true);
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
                    printable(&path.to_string_lossy()),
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
    let status_h = if let Some((notice, ink)) = editor.notice() {
        // A problem or refusal can quote a folder name, so odd characters in it are shown escaped, as on the page.
        let notice = wrap_report(printable(notice).into_owned(), WIDTH, Font::Caption, fit);
        let h = fit(&notice, Font::Caption, WIDTH).1.max(20);
        text(&mut s, id::STATUS, [PAD, y, WIDTH, h], notice, Font::Caption, ink, WRAP);
        h
    } else {
        20
    };
    let foot = y + status_h + 8;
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

    use super::super::page::tests::fit;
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
        let surface = editor.surface(false, &fit);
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
        let surface = add().surface(true, &fit);
        let label = item_of(&surface, id::NAME_LABEL);
        let edit = item_of(&surface, id::NAME);
        assert_eq!(label.text, "Name");
        assert_eq!(label.look, Look::EditLabel);
        assert!(label.at[1] + label.at[3] < edit.at[1] && label.at[0] <= edit.at[0]);
        assert_eq!(edit.look, Look::Edit { secret: false });
    }

    #[test]
    fn picking_replaces_the_button_label_with_a_path_and_a_named_ellipsis() {
        let mut editor = add();
        let [_, path, pick, dash, toggle] = id::row(0);
        let empty = editor.surface(false, &fit);
        let button = item_of(&empty, pick);
        assert_eq!(button.text, "Choose folder for Skills");
        assert!(matches!(button.look, Look::Button { glyph: None, .. }));
        assert!(empty.decos.iter().any(|d| matches!(d, Deco::Text { at, text, .. } if *at == button.at && text == "Choose folder…")));
        assert_eq!(item_of(&empty, dash).text, "–");
        assert!(!empty.items.iter().any(|i| i.id == path || i.id == toggle));

        choose(&mut editor, 0, r"C:\chosen\a very long directory name\skills");
        let chosen = editor.surface(false, &fit);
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
    fn custom_destination_escapes_direction_controls_in_displayed_paths_only() {
        let mut editor = add();
        editor.set_name("Tools".into());
        let original = "C:\\chosen\\folder\u{202e}name";
        choose(&mut editor, 0, original);
        let s = editor.surface(false, &fit);
        assert_eq!(item_of(&s, id::row(0)[1]).text, r"C:\chosen\folder\u{202e}name");
        assert_eq!(editor.saved().unwrap().folders[0], Some(original.into()));
    }

    #[test]
    fn custom_destination_wraps_long_errors_without_truncating_them() {
        let mut editor = add();
        let short = editor.surface(false, &fit);
        let failure = "The selected destination folder overlaps another folder. ".repeat(5);
        let (pick, _) = editor.begin_pick(0).unwrap();
        assert!(editor.complete_pick(pick, Err(failure.clone())));
        let long = editor.surface(false, &fit);
        let status = item_of(&long, id::STATUS);
        assert_eq!(status.text, failure);
        assert!(status.at[3] > item_of(&short, id::STATUS).at[3], "the error must have room for more than one line");
        assert!(status.at[3] >= fit(&failure, Font::Caption, status.at[2]).1);
        assert!(matches!(status.look, Look::Text { flags, .. } if flags & (DT_SINGLELINE | DT_END_ELLIPSIS) == 0));
        assert!(long.height > short.height);
        assert!(item_of(&long, id::OK).at[1] >= status.at[1] + status.at[3]);
    }

    #[test]
    fn plugins_never_get_a_folder_button_or_a_switch() {
        let mut editor = add();
        choose(&mut editor, 0, r"C:\chosen\skills");
        choose(&mut editor, 1, r"C:\chosen\agents");
        choose(&mut editor, 2, r"C:\chosen\instructions");
        let surface = editor.surface(false, &fit);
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
        for (name, reason, ink) in [
            ("  ", "Enter a name for this destination.", Role::Text2),
            ("research TOOLS", "That destination name is already in use.", Role::Err),
            ("CAFÉ", "That destination name is already in use.", Role::Err),
            ("  A new destination  ", "Choose at least one destination folder.", Role::Text2),
        ] {
            editor.set_name(name.into());
            let s = editor.surface(false, &fit);
            assert_eq!(item_of(&s, id::HEADING).text, "Add custom destination");
            let status = item_of(&s, id::STATUS);
            assert_eq!(status.text, reason);
            assert!(matches!(status.look, Look::Text { ink: shown, .. } if shown == ink), "{reason} is shown as {:?}", status.look);
            assert!(!item_of(&s, id::OK).enabled);
            assert!(editor.saved().is_none());
        }
        choose(&mut editor, 2, r"C:\chosen\instructions");
        let s = editor.surface(false, &fit);
        let ok = item_of(&s, id::OK);
        assert_eq!(ok.text, "Add destination");
        assert!(ok.enabled && matches!(ok.look, Look::Button { kind: Kind::Accent, .. }));
        assert!(!s.items.iter().any(|item| item.id == id::STATUS));
        assert_eq!(editor.saved().unwrap().name, "A new destination");
    }

    #[test]
    fn edit_can_keep_its_initial_name_but_not_another_destinations_name() {
        let initial = Form { name: "Research tools".into(), folders: [Some(r"C:\chosen\skills".into()), None, None], ..Form::default() };
        let mut editor = Editor::new(Request { mode: Mode::Edit, initial, existing_names: vec!["Copilot".into()], error: None });
        editor.set_name("Research Tools".into());
        let s = editor.surface(false, &fit);
        assert_eq!(item_of(&s, id::HEADING).text, "Edit custom destination");
        assert_eq!(item_of(&s, id::OK).text, "Save");
        assert!(item_of(&s, id::OK).enabled);
        assert_eq!(editor.saved().unwrap().name, "Research Tools");
        editor.set_name("COPILOT".into());
        assert!(!item_of(&editor.surface(false, &fit), id::OK).enabled);
        assert!(editor.saved().is_none());
    }

    #[test]
    fn a_folder_starts_off_and_only_the_type_switch_opts_it_in() {
        let mut editor = add();
        editor.set_name("Tools".into());
        assert!(!editor.toggle_kind(1));
        choose(&mut editor, 1, r"C:\chosen\agents");
        let s = editor.surface(false, &fit);
        assert!(s.items.iter().all(|item| !(630..=633).contains(&item.id)));
        assert_eq!(item_of(&s, id::row(1)[4]).look, Look::Toggle { on: false });
        assert_eq!(editor.saved().unwrap().kind_on, [false; 3], "choosing a folder must not opt in");
        assert!(editor.toggle_kind(1));
        assert_eq!(editor.saved().unwrap().kind_on, [false, true, false]);
        choose(&mut editor, 1, r"C:\another\agents");
        assert_eq!(editor.saved().unwrap().kind_on, [false, true, false], "changing a folder preserves the user's choice");
    }

    #[test]
    fn closing_waits_for_the_picker_and_discards_its_reply() {
        let mut editor = add();
        editor.set_name("Tools".into());
        choose(&mut editor, 0, r"C:\chosen\skills");
        let before = editor.saved().unwrap();
        let (pick, _) = editor.begin_pick(0).unwrap();
        assert!(editor.cancel(), "the picker must close first");
        assert!(!editor.cancelled(), "the dialog waits for the picker's process to end");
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
        assert!(!editor.complete_pick(first, Ok(Some(r"C:\stale\skills".into()))));
        assert!(editor.form.folders[0].is_none());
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
        assert_eq!(item_of(&editor.surface(false, &fit), id::STATUS).text, refusal);
        assert!(editor.set_name("My tools".into()));
        assert!(!editor.surface(false, &fit).items.iter().any(|item| item.id == id::STATUS));
    }

    #[test]
    fn modal_add_saves_once_cancel_saves_nothing_and_refusals_reopen_the_form() {
        use crate::app::App;
        use crate::source::SourceKind::{Agents, Skills};

        let cfg = Config::default();
        let mut app = App::new(cfg.clone(), "unused".into());
        let request = Request { mode: Mode::Add, initial: Form::default(), existing_names: vec!["Copilot".into()], error: None };
        assert!(request.clone().retry(Outcome::Cancelled, |_| panic!("cancel must not write")).is_none());
        let form =
            Form { name: "Tool share".into(), folders: [Some(r"D:\chosen\skills".into()), Some("not-absolute".into()), None], kind_on: [true, false, false] };
        let mut saved_id = None;
        let mut save_form = |app: &mut App, request: Request, form: Form| {
            request.retry(Outcome::Saved(form), |form| {
                app.edit_destination(|cfg| {
                    let id = form.apply(cfg, None)?;
                    saved_id = Some(id.clone());
                    Ok(id)
                })
                .map(drop)
            })
        };
        let retry = save_form(&mut app, request, form.clone()).expect("reopen after a refused folder");
        assert_eq!(retry.mode, Mode::Add);
        assert_eq!(retry.initial, form);
        assert!(retry.error.as_deref().unwrap().contains("full drive or network share path"));
        assert_eq!(app.cfg(), &cfg, "the add and first folder must also roll back");

        let mut fixed = form;
        fixed.folders[1] = Some(r"D:\chosen\agents".into());
        assert!(save_form(&mut app, retry, fixed.clone()).is_none());
        let order = app.next_order().unwrap();
        let [save] = order.config_saves.as_slice() else { panic!("one edit for the whole form") };
        assert_eq!(save.before, cfg);
        let custom = save.after.destinations.custom(&saved_id.unwrap()).unwrap();
        assert_eq!(custom.name, fixed.name);
        assert_eq!(custom.folder(Skills), Some(r"D:\chosen\skills"));
        assert_eq!(custom.folder(Agents), Some(r"D:\chosen\agents"));
        assert_eq!(save.after.destinations.defaults[&custom.id].skills, Some(true));
        assert_eq!(save.after.destinations.defaults[&custom.id].agents, None, "an off switch never opts in");
    }

    #[test]
    fn modal_edit_keeps_the_destination_id_and_switches_only_what_changed() {
        use crate::source::SourceKind::{Agents, Skills};
        let mut cfg = Config::default();
        let id = cfg.add_custom_destination("Old name").unwrap();
        cfg.set_custom_folder(&id, Skills, Some(r"D:\old\skills")).unwrap();
        cfg.set_destination_default(&id, Skills, Some(true)).unwrap();
        let original = cfg.destination_list().pop().unwrap();
        let mut form = Form::from_destination(&original);
        assert_eq!((form.name.as_str(), form.kind_on), ("Old name", [true, false, false]));
        form.name = "New name".into();
        form.folders[0] = Some(r"D:\new\skills".into());
        form.folders[1] = Some(r"D:\new\agents".into());
        form.kind_on[0] = false;
        assert_eq!(form.apply(&mut cfg, Some(&original)), Ok(id.clone()));
        let changed = cfg.destinations.custom(&id).unwrap();
        assert_eq!(changed.name, "New name");
        assert_eq!(changed.folder(Skills), Some(r"D:\new\skills"));
        assert_eq!(changed.folder(Agents), Some(r"D:\new\agents"));
        assert_eq!(cfg.destinations.defaults[&id].skills, Some(false));
        assert_eq!(cfg.destinations.defaults[&id].agents, None);
        assert!(form.apply(&mut cfg, Some(&original)).is_err(), "an older modal must not overwrite a newer edit");
    }

    #[test]
    fn a_destination_with_a_problem_can_still_be_edited_and_removed() {
        use crate::source::SourceKind::Skills;
        let mut cfg = Config::default();
        let id = cfg.add_custom_destination("Team library").unwrap();
        cfg.set_custom_folder(&id, Skills, Some(r"Z:\gone\skills")).unwrap();
        // As the worker lists it for the page: the same settings, and why the folder cannot be used today.
        let mut shown = cfg.destination_list().pop().unwrap();
        shown.problem = Some(r"The Skills folder (Z:\gone\skills) cannot be checked: the drive is not connected.".into());
        assert_eq!(check_original(&cfg, &shown), Ok(()), "a problem found on the disk is not a change of the settings");
        let mut removed = cfg.clone();
        let remove = check_original(&removed, &shown).and_then(|()| removed.remove_custom_destination(&id));
        assert_eq!(remove, Ok(()), "Remove checks the destination as the page showed it, then removes it");
        let mut form = Form::from_destination(&shown);
        form.folders[0] = Some(r"D:\team\skills".into());
        assert_eq!(form.apply(&mut cfg, Some(&shown)), Ok(id.clone()));
        assert_eq!(cfg.destinations.custom(&id).unwrap().folder(Skills), Some(r"D:\team\skills"));
        assert!(check_original(&cfg, &shown).is_err(), "a window opened before that edit is still refused");
    }

    #[test]
    fn a_destination_with_a_problem_opens_showing_it_until_a_field_changes() {
        use crate::source::SourceKind::Skills;
        let mut cfg = Config::default();
        let id = cfg.add_custom_destination("Team library").unwrap();
        cfg.set_custom_folder(&id, Skills, Some("Z:\\gone\u{202e}\\skills")).unwrap();
        let mut shown = cfg.destination_list().pop().unwrap();
        shown.problem = Some("The Skills folder (Z:\\gone\u{202e}\\skills) cannot be checked: the drive is not connected.".into());
        let request = Request::open(Some(&shown), vec!["Copilot".into()]);
        assert_eq!((request.mode, &request.initial), (Mode::Edit, &Form::from_destination(&shown)));
        let mut editor = Editor::new(request);
        let s = editor.surface(false, &fit);
        let status = item_of(&s, id::STATUS);
        assert_eq!(status.text, r"The Skills folder (Z:\gone\u{202e}\skills) cannot be checked: the drive is not connected.");
        assert!(matches!(status.look, Look::Text { ink: Role::Err, .. }));
        assert!(item_of(&s, id::OK).enabled, "the problem must not stop the fix from being saved");
        let (pick, _) = editor.begin_pick(0).unwrap();
        assert!(editor.complete_pick(pick, Ok(Some(r"D:\team\skills".into()))));
        assert!(!editor.surface(false, &fit).items.iter().any(|item| item.id == id::STATUS));

        let add = Request::open(None, vec!["Copilot".into()]);
        assert_eq!((add.mode, add.initial, add.error), (Mode::Add, Form::default(), None));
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
        assert_eq!(item_of(&editor.surface(false, &fit), id::STATUS).text, failure);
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
            let s = editor.surface(false, &fit);
            let ids: HashSet<_> = s.items.iter().map(|item| item.id).collect();
            assert_eq!(ids.len(), s.items.len());
            let tabs: Vec<_> = s.items.iter().filter(|item| item.focusable()).collect();
            assert!(tabs.windows(2).all(|pair| (pair[0].at[1], pair[0].at[0]) <= (pair[1].at[1], pair[1].at[0])));
            let [_, _, skills, _, skill_switch] = id::row(0);
            let mut expected = vec![id::NAME, skills];
            if chosen {
                expected.push(skill_switch);
            }
            expected.extend([id::row(1)[2], id::row(2)[2]]);
            if chosen {
                expected.push(id::OK);
            }
            expected.push(id::CANCEL);
            assert_eq!(tabs.iter().map(|item| item.id).collect::<Vec<_>>(), expected);
        }
    }
}
