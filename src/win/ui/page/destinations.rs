//! Destination defaults and source overrides as shown in the main window.

use super::*;
use crate::app::SourceRouteEdit;
use crate::destination::{DestKind, DestinationInfo, Route, RouteFrom, TypeInfo};
use crate::sources::Types;
use crate::win::ui::control::destination_caption_width;

pub const MAX_DESTINATIONS: usize = 100;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceDestinationView<'a> {
    pub dest: &'a DestinationInfo,
    routes: [Route; 4],
    types_on: Types,
    override_count: usize,
}

impl<'a> SourceDestinationView<'a> {
    pub fn saved(dest: &'a DestinationInfo, cfg: &Config, source: &SourceConfig) -> Self {
        Self::new(dest, cfg, source, KINDS.map(|kind| cfg.route(&source.id, &dest.id, kind)))
    }

    pub fn draft(dest: &'a DestinationInfo, cfg: &Config, source: &SourceConfig) -> Self {
        Self::new(dest, cfg, source, KINDS.map(|kind| cfg.destinations.route(&source.destinations, &dest.id, kind)))
    }

    fn new(dest: &'a DestinationInfo, cfg: &Config, source: &SourceConfig, routes: [Route; 4]) -> Self {
        let override_count = source.destinations.get(&dest.id).map_or(0, |r| KINDS.into_iter().filter(|&k| r.get(k).is_some()).count());
        Self { dest, routes, types_on: source.effective_types(cfg.global()), override_count }
    }

    pub fn uses_kind(&self, kind: SourceKind) -> bool {
        self.types_on.enabled(kind) && self.route(kind).on
    }

    fn route(&self, kind: SourceKind) -> Route {
        self.routes[kind_index(kind)]
    }

    fn is_used(&self) -> bool {
        KINDS.into_iter().any(|kind| self.uses_kind(kind))
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct SourceDestinations<'a> {
    pub catalogue: &'a [SourceDestinationView<'a>],
    pub open_destination: Option<&'a str>,
    /// The selected destination ID per item, keyed by the same lane and item key as row disclosure.
    pub selected_copies: Option<&'a HashMap<String, String>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DestinationDefaultEdit {
    dest: String,
    kind: SourceKind,
    on: bool,
}

impl DestinationDefaultEdit {
    pub fn apply(self, cfg: &mut Config) -> Result<String, String> {
        cfg.set_destination_default(&self.dest, self.kind, Some(self.on)).map(|()| self.dest)
    }
}

fn kind_for(n: i32, base: i32) -> Option<SourceKind> {
    KINDS.get(usize::try_from(n.checked_sub(base)?).ok()?).copied()
}

fn supported_type(dest: &DestinationInfo, kind: SourceKind) -> Option<&TypeInfo> {
    dest.types.iter().find(|t| t.kind == kind && t.supported)
}

/// Interpret the switch using the displayed destination, not its name or list position.
pub fn destination_default_edit(n: i32, on: bool, dest: &DestinationInfo) -> Option<DestinationDefaultEdit> {
    if dest.kind == DestKind::Copilot {
        return None;
    }
    let kind = kind_for(n, id::DEST_KIND)?;
    supported_type(dest, kind)?;
    Some(DestinationDefaultEdit { dest: dest.id.clone(), kind, on })
}

/// `value` is the chosen list entry, or `None` for the Reset button.
pub fn source_destination_edit(n: i32, value: Option<&str>, view: &SourceDestinationView) -> Option<SourceRouteEdit> {
    if view.dest.kind == DestKind::Copilot {
        return None;
    }
    if n == id::SOURCE_DEST_RESET {
        return (value.is_none() && view.override_count > 0).then_some(SourceRouteEdit::Reset);
    }
    let kind = kind_for(n, id::SOURCE_DEST_KIND)?;
    let ty = supported_type(view.dest, kind)?;
    let choice = match value? {
        "On" => Some(true),
        "Off" => Some(false),
        "Default (On)" if ty.default.on => None,
        "Default (Off)" if !ty.default.on => None,
        _ => return None,
    };
    Some(SourceRouteEdit::Set(kind, choice))
}

pub fn destination_row_id(index: usize) -> Option<i32> {
    (index < MAX_DESTINATIONS).then(|| id::DEST_ROW + index as i32)
}

pub fn source_destination_row_id(index: usize) -> Option<i32> {
    (index < MAX_DESTINATIONS).then(|| id::SOURCE_DEST_ROW + index as i32)
}

#[derive(Debug, PartialEq, Eq)]
pub enum DestinationBack {
    ToSettings(String),
    ToSource(String),
}

impl DestinationBack {
    pub fn from_page(page: Option<&Page>, source_destination: Option<&str>) -> Option<Self> {
        match page? {
            Page::Destination(id) => Some(Self::ToSettings(id.clone())),
            Page::Repo(_) | Page::Add => source_destination.map(|id| Self::ToSource(id.to_owned())),
            _ => None,
        }
    }

    /// Look up the origin again after returning to the list; it may have moved or been removed.
    pub fn row_id(&self, catalogue: &[DestinationInfo]) -> Option<i32> {
        let (id, row) = match self {
            Self::ToSettings(id) => (id, destination_row_id as fn(usize) -> Option<i32>),
            Self::ToSource(id) => (id, source_destination_row_id as fn(usize) -> Option<i32>),
        };
        row(catalogue.iter().position(|dest| &dest.id == id)?)
    }
}

fn types_taken(dest: &DestinationInfo) -> String {
    let kinds = dest.types.iter().filter(|t| t.supported).map(|t| t.kind).collect::<Vec<_>>();
    if kinds.is_empty() { "No folders chosen".into() } else { kind_list(&kinds) }
}

fn kind_list(kinds: &[SourceKind]) -> String {
    let mut names = kinds.iter().map(|k| k.heading());
    let mut result = names.next().unwrap_or_default().to_string();
    for (i, name) in names.enumerate() {
        result.push_str(if i == kinds.len() - 2 { " and " } else { ", " });
        result.push_str(&name.to_ascii_lowercase());
    }
    result
}

fn route_note(ty: &TypeInfo, route: Route) -> String {
    let state = |on| if on { "on" } else { "off" };
    if route.from == RouteFrom::Source && ty.default.on != route.on {
        format!("{} in Settings, {} for this source", on_off(ty.default.on), state(route.on))
    } else {
        format!("Settings default: {}", on_off(ty.default.on))
    }
}

fn source_line(view: &SourceDestinationView) -> (String, String) {
    if view.dest.kind == DestKind::Copilot {
        return (types_taken(view.dest), String::new());
    }
    let changed = view.dest.types.iter().filter(|ty| ty.supported && view.route(ty.kind).from == RouteFrom::Source).collect::<Vec<_>>();
    let state = |on| if on { "on" } else { "off" };
    let description = if changed.is_empty() {
        let kinds = KINDS.into_iter().filter(|&kind| view.uses_kind(kind)).collect::<Vec<_>>();
        if kinds.is_empty() { "Not used for this source".into() } else { kind_list(&kinds) }
    } else {
        changed
            .iter()
            .map(|ty| {
                let route = view.route(ty.kind);
                if ty.default.on == route.on {
                    format!("{} are set to {} for this source.", ty.kind.heading(), state(route.on))
                } else {
                    format!("{} are {} in Settings, {} for this source.", ty.kind.heading(), state(ty.default.on), state(route.on))
                }
            })
            .collect::<Vec<_>>()
            .join(" ")
    };
    let status = match (view.override_count, changed.as_slice()) {
        (0, _) => "Follows Settings".into(),
        (1, [ty]) => format!("{} {} here", ty.kind.heading(), state(view.route(ty.kind).on)),
        (n, _) => plural(n, "override", "overrides"),
    };
    (description, status)
}

struct ListRow<'a> {
    dest: &'a DestinationInfo,
    description: String,
    status: String,
    overridden: bool,
    interactive: bool,
}

fn list_rows<'a>(o: &mut Out, [x, mut y, cw]: [i32; 3], rows: impl Iterator<Item = ListRow<'a>>, row_id: fn(usize) -> Option<i32>, round_top: bool) -> i32 {
    let mut rows = rows.enumerate().peekable();
    while let Some((i, row)) = rows.next() {
        let Some(n) = row_id(i) else { break };
        if i > 0 {
            o.fill([x + 12, y, cw - 24, 1], 0, Role::Divider, Role::None);
            y += 1;
        }
        let status_w = o.width(&row.status, Font::Caption);
        let caption_w = destination_caption_width(cw - 2, status_w);
        let caption_h = (o.fit)(&row.description, Font::Caption, caption_w.max(1)).1.max(16);
        let h = 16 + 20 + caption_h;
        let at = [x + 1, y, cw - 2, h];
        let name = printable(&row.dest.name);
        let custom = row.dest.kind == DestKind::Custom;
        let chip = if custom { " (Custom)" } else { "" };
        // A problem takes the caption's place; the row keeps the height of the caption it replaces.
        let caption = row.dest.problem.as_deref().map_or(Cow::Borrowed(row.description.as_str()), printable);
        let text = format!("{name}{chip}\n{caption}\n{}", row.status);
        let look = Look::DestinationRow { destination_id: row.dest.id.clone(), custom, overridden: row.overridden, problem: row.dest.problem.is_some() };
        o.item(n, at, text, look, row.interactive);
        if row.interactive {
            o.s.row_bands.push(RowBand { at, round: (if i == 0 && round_top { 5 } else { 0 }, if rows.peek().is_none() { 5 } else { 0 }) });
        }
        y += h;
    }
    y
}

pub(super) fn settings_list(o: &mut Out, catalogue: &[DestinationInfo], [x, mut y, cw]: [i32; 3]) -> i32 {
    let full = catalogue.len() >= MAX_DESTINATIONS;
    let b = Btn { enabled: !full, ..btn(id::ADD_DESTINATION, "Add custom destination…", Kind::Standard, None) };
    let bw = o.button_width(&b.text, b.glyph);
    let beside = o.width("Destinations", Font::Title) + bw + 10 <= cw;
    o.label(id::DESTINATIONS_HEADING, [x, y, if beside { cw - bw - 8 } else { cw }, 32], "Destinations", Font::Title, Role::Text);
    o.button(b, if beside { x + cw - bw } else { x }, if beside { y } else { y + 36 }, 32);
    y += if beside { 32 } else { 72 };
    y += o.para(id::DESTINATIONS_TEXT, [x, y, cw], "Choose where sources sync and what each destination receives.", Font::Caption, Role::Text2) + GAP;
    let mark = o.s.decos.len();
    let rows = catalogue.iter().take(MAX_DESTINATIONS).map(|dest| {
        let taken = dest.types.iter().filter(|t| t.supported).count();
        let on = dest.types.iter().filter(|t| t.supported && t.default.on).count();
        let status = match (dest.kind, on) {
            (DestKind::Copilot, _) => "Follows type switches".into(),
            (_, 0) => "Off by default".into(),
            (_, n) if n == taken => "On by default".into(),
            (_, 1) => "1 type on by default".into(),
            (_, n) => format!("{n} types on by default"),
        };
        ListRow { dest, description: types_taken(dest), status, overridden: false, interactive: true }
    });
    let end = list_rows(o, [x, y + 1, cw], rows, destination_row_id, true) + 1;
    o.card(mark, [x, y, cw, end - y]);
    y = end + GAP;
    let footer =
        if full { "Settings can show up to 100 destinations. Remove one before adding another." } else { "Select a destination to see what it receives." };
    y + o.para(id::DESTINATIONS_FOOTER, [x, y, cw], footer, Font::Caption, Role::Text2)
}

fn back(n: i32) -> Btn {
    btn(n, "‹ Destinations", Kind::Link, None)
}

fn destination_toggle(o: &mut Out, n: i32, [x, y, cw]: [i32; 3], title: &str, on: bool) -> i32 {
    let tw = cw - TOGGLE_W - 12;
    let th = (o.fit)(title, Font::Body, tw.max(1)).1.max(20);
    let h = (th + 16).max(44);
    o.text([x, y + (h - th) / 2, tw, th], title, Font::Body, Role::Text, WRAP);
    o.item(n, [x + cw - TOGGLE_W, y + (h - 32) / 2, TOGGLE_W, 32], format!("Default sync for {title}: {}", on_off(on)), Look::Toggle { on }, true);
    h
}

fn unavailable(o: &mut Out, n: i32, [x, y, w]: [i32; 3], dest: &DestinationInfo, kind: SourceKind) -> i32 {
    let reason = if dest.kind == DestKind::Custom && kind == SourceKind::Plugins { "requires an app installer" } else { "not available" };
    let text = format!("{} — {reason}", kind.heading());
    12 + o.para(n, [x, y + 12, w], text, Font::Body, Role::Text2) + 12
}

/// Settings detail for exactly one rendered destination.
pub fn destination_page(dest: &DestinationInfo, w: i32, fit: Fit) -> Surface {
    let mut o = Out::new(fit);
    let (x, cw) = (PAD_X, w - 2 * PAD_X);
    let y = PAD_TOP;
    o.button(back(id::DEST_BACK), x, y, 28);
    let y = y + 32;
    o.label(id::DEST_HEADING, [x, y, cw, 28], printable(&dest.name), Font::Title, Role::Text);
    let mut y = y + 28;
    if let Some(why) = &dest.problem {
        let mark = o.s.decos.len();
        o.glyph([x + 16, y + 12, 16, 20], glyph::WARN, 16, Role::Warn);
        let bottom = y + 12 + o.para(id::DEST_PROBLEM, [x + 44, y + 12, cw - 60], printable(why), Font::Body, Role::Text) + 12;
        o.s.decos.insert(mark, Deco::Fill { at: [x, y, cw, bottom - y], radius: 6, fill: Role::WarnBg, border: Role::CardBorder });
        y = bottom + GAP;
    }
    if dest.kind == DestKind::Copilot {
        let h = o.para(id::DEST_TEXT, [x, y, cw], "Copilot receives every type turned on under What to sync.", Font::Body, Role::Text2);
        return o.done(y + h + 16);
    }
    let intro = "These defaults apply to sources that follow Settings. A source can override each choice. The type must also be on under What to sync.";
    let y = y + o.para(id::DEST_TEXT, [x, y, cw], intro, Font::Caption, Role::Text2) + GAP;
    let (mark, top) = (o.s.decos.len(), y);
    let (tx, tw) = (x + 16, cw - 32);
    let mut y = y + 4;
    for (i, kind) in KINDS.into_iter().enumerate() {
        let n = id::DEST_KIND + i as i32;
        y += match supported_type(dest, kind) {
            Some(ty) => destination_toggle(&mut o, n, [tx, y, tw], kind.heading(), ty.default.on),
            None => unavailable(&mut o, n, [tx, y, tw], dest, kind),
        };
    }
    if dest.kind != DestKind::Custom {
        // Claude Code and Codex take skills only: show the one folder they resolve to.
        if let Some(ty) = dest.types.iter().find(|ty| ty.supported && ty.folder.is_some()) {
            o.fill([tx, y, tw, 1], 0, Role::Divider, Role::None);
            let folder = wrap_report(format!("{}: {}", ty.kind.heading(), printable(ty.folder.as_deref().unwrap_or_default())), tw, Font::Caption, o.fit);
            y += 12 + o.para(id::DEST_FOLDERS_TEXT, [tx, y + 12, tw], folder, Font::Caption, Role::Text2) + 4;
        }
        o.card(mark, [x, top, cw, y + 8 - top]);
        return o.done(y + 24);
    }
    o.fill([tx, y, tw, 1], 0, Role::Divider, Role::None);
    y += 8;
    let heading = "Destination folders on this PC";
    let b = btn(id::DEST_FOLDERS, "Folders…", Kind::Standard, None);
    let bw = o.button_width(&b.text, b.glyph);
    let beside = o.width(heading, Font::Body) + 2 <= tw - bw - 8;
    o.label(id::DEST_FOLDERS_HEADING, [tx, y, if beside { tw - bw - 8 } else { tw }, 32], heading, Font::Body, Role::Text);
    if beside {
        o.button(b, tx + tw - bw, y, 32);
    }
    y += 32;
    let folders = dest.types.iter().filter_map(|ty| Some(format!("{}: {}", ty.kind.heading(), printable(ty.folder.as_deref()?)))).collect::<Vec<_>>();
    let folders = if folders.is_empty() { "No folders chosen".to_string() } else { folders.join("\n") };
    let folders = wrap_report(folders, tw, Font::Caption, o.fit);
    y += o.para(id::DEST_FOLDERS_TEXT, [tx, y, tw], folders, Font::Caption, Role::Text2) + 12;
    if !beside {
        o.button(btn(id::DEST_FOLDERS, "Folders…", Kind::Standard, None), tx, y, 32);
        y += 44;
    }
    o.card(mark, [x, top, cw, y - top]);
    o.button(btn(id::REMOVE_DESTINATION, "Remove destination", Kind::Standard, None), x, y + GAP, 32);
    o.done(y + GAP + 48)
}

pub(super) fn collapsed_summary(catalogue: &[SourceDestinationView]) -> Option<String> {
    let destinations = catalogue.iter().take(MAX_DESTINATIONS);
    let used = destinations.clone().filter(|d| d.is_used()).count();
    let overrides = destinations.map(|d| d.override_count).sum::<usize>();
    (used > 1 || overrides > 0).then(|| format!("{} · {}", plural(used, "destination", "destinations"), plural(overrides, "override", "overrides")))
}

pub(super) fn source_card(o: &mut Out, view: &SourceDestinations, [x, y, cw]: [i32; 3], editable: bool) -> i32 {
    let mut catalogue = view.catalogue.iter().take(MAX_DESTINATIONS);
    if let Some(details) = view.open_destination.and_then(|id| catalogue.find(|d| d.dest.id == id && d.dest.kind != DestKind::Copilot)) {
        return source_detail(o, details, [x, y, cw], editable);
    }
    let mark = o.s.decos.len();
    let used = view.catalogue.iter().take(MAX_DESTINATIONS).filter(|d| d.is_used()).count();
    let count = format!("{} in use", plural(used, "destination", "destinations"));
    let count_w = o.width(&count, Font::Caption) + 2;
    o.label(id::DESTINATIONS_CARD, [x + 16, y + 4, cw - 32 - count_w - 8, 32], "Destinations", Font::Strong, Role::Text);
    o.label(id::DESTINATIONS_COUNT, [x + cw - 16 - count_w, y + 4, count_w, 32], count, Font::Caption, Role::Text2);
    let intro_y = y + 36;
    let intro = "Copilot follows the type switches below.";
    let divider_y = intro_y + o.para(id::DESTINATIONS_TEXT, [x + 16, intro_y, cw - 32], intro, Font::Caption, Role::Text2) + 8;
    o.fill([x + 12, divider_y, cw - 24, 1], 0, Role::Divider, Role::None);
    let rows = view.catalogue.iter().take(MAX_DESTINATIONS).map(|view| {
        let (description, status) = source_line(view);
        ListRow { dest: view.dest, description, status, overridden: view.override_count > 0, interactive: view.dest.kind != DestKind::Copilot }
    });
    let end = list_rows(o, [x, divider_y + 1, cw], rows, source_destination_row_id, false) + 1;
    o.card(mark, [x, y, cw, end - y]);
    end
}

const TYPE_LABEL_INSET: i32 = 36;

fn source_detail(o: &mut Out, view: &SourceDestinationView, [x, top, cw]: [i32; 3], editable: bool) -> i32 {
    let mark = o.s.decos.len();
    let (x1, tw) = (x + 16, cw - 32);
    let y = top + 8;
    let name = printable(&view.dest.name);
    let back_w = o.button(back(id::SOURCE_DEST_BACK), x1, y, 32);
    let reset = Btn { enabled: editable && view.override_count > 0, ..btn(id::SOURCE_DEST_RESET, "Reset to defaults", Kind::Standard, None) };
    let reset_w = o.button_width(&reset.text, reset.glyph);
    let reset_x = (x1 + tw - reset_w).max(x1);
    let reset_y = if reset_x >= x1 + back_w + 8 { y } else { y + 36 };
    o.button(reset, reset_x, reset_y, 32);
    let name_w = reset_x - x1 - back_w - 16;
    let (nx, ny, nw) = if reset_y == y && name_w >= o.width(&name, Font::Strong) + 2 { (x1 + back_w + 8, y, name_w) } else { (x1, reset_y + 36, tw) };
    o.label(id::SOURCE_DEST_HEADING, [nx, ny, nw, 32], name, Font::Strong, Role::Text);
    let y = ny + 36;
    let intro = "Default follows Settings. On and Off apply only to this source. The type must also be on under What to sync.";
    let y = y + o.para(id::SOURCE_DEST_TEXT, [x1, y, tw], intro, Font::Caption, Role::Text2) + 8;
    o.fill([x1, y, tw, 1], 0, Role::Divider, Role::None);
    let mut y = y + 4;
    for (i, kind) in KINDS.into_iter().enumerate() {
        let n = id::SOURCE_DEST_KIND + i as i32;
        y += match supported_type(view.dest, kind) {
            Some(ty) => {
                let route = view.route(kind);
                let current = (route.from == RouteFrom::Source).then_some(route.on);
                source_combo(o, [x1, y, tw], n, kind, &route_note(ty, route), (current, ty.default.on), editable)
            }
            None => {
                o.glyph([x1, y + 12, 20, line_height(Font::Body)], kind_glyph(kind), 16, Role::Text);
                unavailable(o, n, [x1 + TYPE_LABEL_INSET, y, tw - TYPE_LABEL_INSET], view.dest, kind)
            }
        };
    }
    let end = y + 8;
    o.card(mark, [x, top, cw, end - top]);
    end
}

fn source_combo(o: &mut Out, [x, y, w]: [i32; 3], n: i32, kind: SourceKind, note: &str, (current, default): (Option<bool>, bool), enabled: bool) -> i32 {
    let label = kind.heading();
    let tx = x + TYPE_LABEL_INSET;
    let room = w - TYPE_LABEL_INSET;
    let cw = 160.min(room);
    let side = room - cw - 12;
    let stacked = side < 86;
    let tw = if stacked { room } else { side };
    let title_h = (o.fit)(label, Font::Body, tw.max(1)).1.max(20);
    let note_h = (o.fit)(note, Font::Caption, tw.max(1)).1.max(16);
    let th = title_h + note_h;
    let h = if stacked { th + 48 } else { th.max(32) + 12 };
    let ty = if stacked { y + 4 } else { y + (h - th) / 2 };
    o.glyph([x, ty, 20, line_height(Font::Body)], kind_glyph(kind), 16, Role::Text);
    o.text([tx, ty, tw, title_h], label, Font::Body, Role::Text, WRAP);
    o.text([tx, ty + title_h, tw, note_h], note, Font::Caption, Role::Text2, WRAP);
    let (items, shown) = type_choices(current, default);
    let text = format!("{label}. {note}");
    let at = if stacked { [tx, ty + th + 4, cw, 32] } else { [x + w - cw, y + (h - 32) / 2, cw, 32] };
    o.item(n, at, two_lines(&text, &shown), Look::Combo { items }, enabled);
    h
}
