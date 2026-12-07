//! Destination defaults and source overrides as shown in the main window.

use super::*;
use crate::win::ui::control::destination_caption_width;

pub const MAX_DESTINATIONS: usize = 100;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KindCap {
    Available { default_on: bool, folder: String },
    Unavailable { reason: String },
}

/// The catalogue supplies capabilities and defaults, not the state of any one source.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DestinationView {
    pub id: String,
    pub name: String,
    pub custom: bool,
    pub default_on: bool,
    /// Skills, agents, instructions, plugins, in that order.
    pub kinds: [KindCap; 4],
    pub folders_editable: bool,
}

impl DestinationView {
    fn capability(&self, kind: SourceKind) -> Result<(bool, &str), &str> {
        if self.custom && kind == SourceKind::Plugins {
            return Err("Requires an app installer");
        }
        match &self.kinds[kind_index(kind)] {
            KindCap::Available { folder, .. } if self.custom && folder.is_empty() => Err("No folder chosen"),
            KindCap::Available { default_on, folder } => Ok((*default_on, folder)),
            KindCap::Unavailable { reason } => Err(reason),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceDestinationView {
    pub dest: DestinationView,
    pub use_override: Option<bool>,
    pub kind_override: [Option<bool>; 4],
}

impl SourceDestinationView {
    pub fn is_used(&self) -> bool {
        self.use_override.unwrap_or(self.dest.default_on)
    }

    pub fn uses_kind(&self, kind: SourceKind) -> bool {
        self.is_used() && self.dest.capability(kind).is_ok_and(|(on, _)| self.kind_override[kind_index(kind)].unwrap_or(on))
    }

    fn override_count(&self) -> usize {
        usize::from(self.use_override.is_some()) + self.kind_override.iter().flatten().count()
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct SourceDestinations<'a> {
    pub catalogue: &'a [SourceDestinationView],
    pub open_destination: Option<&'a str>,
    /// The selected destination ID per item, keyed by the same lane and item key as row disclosure.
    pub selected_copies: Option<&'a HashMap<String, String>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DestinationDefaultEdit {
    Use(String, bool),
    Kind(String, SourceKind, bool),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SourceDestinationEdit {
    Use(String, Option<bool>),
    Kind(String, SourceKind, Option<bool>),
    Reset(String),
}

fn kind_for(n: i32, base: i32) -> Option<SourceKind> {
    KINDS.get(usize::try_from(n.checked_sub(base)?).ok()?).copied()
}

/// Interpret the switch using the destination the surface showed, not its name or catalogue position.
pub fn destination_default_edit(n: i32, on: bool, dest: &DestinationView) -> Option<DestinationDefaultEdit> {
    if n == id::DEST_DEFAULT {
        return Some(DestinationDefaultEdit::Use(dest.id.clone(), on));
    }
    let kind = kind_for(n, id::DEST_KIND)?;
    dest.capability(kind).ok()?;
    Some(DestinationDefaultEdit::Kind(dest.id.clone(), kind, on))
}

/// `value` is the chosen combo entry, or `None` for the Reset button.
pub fn source_destination_edit(n: i32, value: Option<&str>, view: &SourceDestinationView) -> Option<SourceDestinationEdit> {
    let dest = &view.dest;
    if n == id::SOURCE_DEST_RESET {
        return (value.is_none() && view.override_count() > 0).then(|| SourceDestinationEdit::Reset(dest.id.clone()));
    }
    let choose = |default_on| match value? {
        "On" => Some(Some(true)),
        "Off" => Some(Some(false)),
        "Default (On)" if default_on => Some(None),
        "Default (Off)" if !default_on => Some(None),
        _ => None,
    };
    if n == id::SOURCE_DEST_SYNC {
        return Some(SourceDestinationEdit::Use(dest.id.clone(), choose(dest.default_on)?));
    }
    let kind = kind_for(n, id::SOURCE_DEST_KIND)?;
    let (default_on, _) = dest.capability(kind).ok()?;
    if !view.is_used() {
        return None;
    }
    Some(SourceDestinationEdit::Kind(dest.id.clone(), kind, choose(default_on)?))
}

pub fn destination_row_id(index: usize) -> Option<i32> {
    (index < MAX_DESTINATIONS).then(|| id::DEST_ROW + index as i32)
}

pub fn source_destination_row_id(index: usize) -> Option<i32> {
    (index < MAX_DESTINATIONS).then(|| id::SOURCE_DEST_ROW + index as i32)
}

fn ordered<T>(catalogue: &[T], custom: impl Fn(&T) -> bool + Copy) -> impl Iterator<Item = &T> {
    catalogue.iter().filter(move |d| !custom(d)).chain(catalogue.iter().filter(move |d| custom(d))).take(MAX_DESTINATIONS)
}

pub fn destination_at(catalogue: &[DestinationView], index: usize) -> Option<&DestinationView> {
    ordered(catalogue, |d| d.custom).nth(index)
}

pub fn source_destination_at(catalogue: &[SourceDestinationView], index: usize) -> Option<&SourceDestinationView> {
    ordered(catalogue, |d| d.dest.custom).nth(index)
}

fn types_taken(dest: &DestinationView) -> String {
    let kinds: Vec<_> = KINDS.into_iter().filter(|&k| dest.capability(k).is_ok()).collect();
    if kinds.is_empty() { "No folders chosen".to_string() } else { kind_list(&kinds, if dest.custom { " and " } else { ", " }) }
}

fn kind_list(kinds: &[SourceKind], last: &str) -> String {
    let mut names = kinds.iter().map(|k| k.heading());
    let mut result = names.next().unwrap_or_default().to_string();
    for (i, name) in names.enumerate() {
        result.push_str(if i == kinds.len() - 2 { last } else { ", " });
        result.push_str(&name.to_ascii_lowercase());
    }
    result
}

fn source_line(view: &SourceDestinationView) -> (String, String) {
    let pairs = KINDS.into_iter().filter_map(|k| Some((k, view.dest.capability(k).ok()?.0, view.kind_override[kind_index(k)])));
    let changed: Vec<_> = pairs.clone().filter_map(|(kind, default, choice)| Some((kind, default, choice?))).collect();
    let description = if !view.is_used() {
        "Not used for this source".to_string()
    } else if changed.is_empty() {
        types_taken(&view.dest)
    } else {
        let state = |on| if on { "on" } else { "off" };
        let mut prose: Vec<_> = changed
            .iter()
            .map(|&(kind, default, on)| {
                if default == on {
                    format!("{} are set to {} for this source.", kind.heading(), state(on))
                } else {
                    format!("{} are {} in Settings, {} for this source.", kind.heading(), state(default), state(on))
                }
            })
            .collect();
        let follow: Vec<_> = pairs.filter_map(|(k, _, choice)| choice.is_none().then_some(k)).collect();
        if !follow.is_empty() {
            prose.push(format!("{} follow Settings.", kind_list(&follow, " and ")));
        }
        prose.join(" ")
    };
    let status = match (view.use_override, changed.as_slice(), view.is_used()) {
        (Some(on), _, _) => format!("{} here", on_off(on)),
        (None, [(kind, _, on)], true) => format!("{} {} here", kind.heading(), if *on { "on" } else { "off" }),
        (None, _, _) if view.override_count() > 0 => plural(view.override_count(), "type override", "type overrides"),
        _ => type_choices(None, view.dest.default_on).1,
    };
    (description, status)
}

struct ListRow<'a> {
    dest: &'a DestinationView,
    description: String,
    status: String,
    overridden: bool,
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
        let chip = if row.dest.custom { " (Custom)" } else { "" };
        let text = format!("{name}{chip}\n{}\n{}", row.description, row.status);
        let look = Look::DestinationRow { destination_id: row.dest.id.clone(), custom: row.dest.custom, overridden: row.overridden };
        o.item(n, at, text, look, true);
        o.s.row_bands.push(RowBand { at, round: (if i == 0 && round_top { 5 } else { 0 }, if rows.peek().is_none() { 5 } else { 0 }) });
        y += h;
    }
    y
}

pub(super) fn settings_list(o: &mut Out, catalogue: &[DestinationView], [x, mut y, cw]: [i32; 3]) -> i32 {
    let b = btn(id::ADD_DESTINATION, "+ Add destination", Kind::Standard, None);
    let bw = o.button_width(&b.text, b.glyph);
    o.label(id::DESTINATIONS_HEADING, [x, y, cw - bw - 8, 32], "Destinations", Font::Title, Role::Text);
    o.button(b, x + cw - bw, y, 32);
    y += 32;
    y += o.para(id::DESTINATIONS_TEXT, [x, y, cw], "Choose where sources sync and what each destination receives.", Font::Caption, Role::Text2) + GAP;
    if !catalogue.is_empty() {
        let mark = o.s.decos.len();
        let rows = ordered(catalogue, |d| d.custom).map(|dest| ListRow {
            dest,
            description: types_taken(dest),
            status: format!("{} by default", on_off(dest.default_on)),
            overridden: false,
        });
        let end = list_rows(o, [x, y + 1, cw], rows, destination_row_id, true) + 1;
        o.card(mark, [x, y, cw, end - y]);
        y = end + GAP;
    }
    y + o.para(id::DESTINATIONS_FOOTER, [x, y, cw], "Select a destination to edit its defaults and folders.", Font::Caption, Role::Text2)
}

fn back(n: i32) -> Btn {
    btn(n, "‹ Destinations", Kind::Link, None)
}

fn destination_toggle(o: &mut Out, n: i32, [x, y, cw]: [i32; 3], title: &str, on: bool) -> i32 {
    let tw = cw - TOGGLE_W - 12;
    let th = (o.fit)(title, Font::Body, tw.max(1)).1.max(20);
    let h = (th + 16).max(44);
    o.text([x, y + (h - th) / 2, tw, th], title, Font::Body, Role::Text, WRAP);
    o.item(n, [x + cw - TOGGLE_W, y + (h - 32) / 2, TOGGLE_W, 32], format!("{title}: {}", on_off(on)), Look::Toggle { on }, true);
    h
}

fn unavailable(o: &mut Out, n: i32, [x, y, w]: [i32; 3], kind: SourceKind, reason: &str) -> i32 {
    let text = format!("{} — {}", kind.heading(), printable(reason));
    12 + o.para(n, [x, y + 12, w], text, Font::Body, Role::Text2) + 12
}

/// Settings detail for exactly one rendered destination.
pub fn destination_page(dest: &DestinationView, w: i32, fit: Fit) -> Surface {
    let mut o = Out::new(fit);
    let (x, cw) = (PAD_X, w - 2 * PAD_X);
    let y = PAD_TOP;
    o.button(back(id::DEST_BACK), x, y, 28);
    let y = y + 32;
    let name = printable(&dest.name);
    o.label(id::DEST_HEADING, [x, y, cw, 28], name.as_ref(), Font::Title, Role::Text);
    let y = y + 28;
    let y = y
        + o.para(id::DEST_TEXT, [x, y, cw], "Defaults for sources that follow Settings. A source can override each choice.", Font::Caption, Role::Text2)
        + GAP;
    let (mark, top) = (o.s.decos.len(), y);
    let (tx, tw) = (x + 16, cw - 32);
    let mut y = y + 4;
    y += destination_toggle(&mut o, id::DEST_DEFAULT, [tx, y, tw], &format!("Use {name} by default"), dest.default_on);
    o.fill([tx, y, tw, 1], 0, Role::Divider, Role::None);
    for (i, kind) in KINDS.into_iter().enumerate() {
        let n = id::DEST_KIND + i as i32;
        y += match dest.capability(kind) {
            Ok((on, _)) => destination_toggle(&mut o, n, [tx, y, tw], kind.heading(), on),
            Err(reason) => unavailable(&mut o, n, [tx, y, tw], kind, reason),
        };
    }
    o.fill([tx, y, tw, 1], 0, Role::Divider, Role::None);
    y += 8;
    let heading = "Destination folders on this PC";
    let b = btn(id::DEST_FOLDERS, "Folders…", Kind::Standard, None);
    let bw = o.button_width(&b.text, b.glyph);
    let beside = dest.folders_editable && o.width(heading, Font::Body) + 2 <= tw - bw - 8;
    o.label(id::DEST_FOLDERS_HEADING, [tx, y, if beside { tw - bw - 8 } else { tw }, 32], heading, Font::Body, Role::Text);
    if beside {
        o.button(b, tx + tw - bw, y, 32);
    }
    y += 32;
    let folders = KINDS
        .into_iter()
        .filter_map(|k| {
            let (_, folder) = dest.capability(k).ok()?;
            (!folder.is_empty()).then(|| format!("{}: {}", k.heading(), printable(folder)))
        })
        .collect::<Vec<_>>();
    let folders = if folders.is_empty() { "No folders chosen".to_string() } else { folders.join("\n") };
    let folders = wrap_report(folders, tw, Font::Caption, o.fit);
    y += o.para(id::DEST_FOLDERS_TEXT, [tx, y, tw], folders, Font::Caption, Role::Text2) + 12;
    if dest.folders_editable && !beside {
        o.button(btn(id::DEST_FOLDERS, "Folders…", Kind::Standard, None), tx, y, 32);
        y += 44;
    }
    o.card(mark, [x, top, cw, y - top]);
    o.done(y + 16)
}

pub(super) fn collapsed_summary(catalogue: &[SourceDestinationView]) -> Option<String> {
    let used = catalogue.iter().filter(|d| d.is_used()).count();
    let overrides = catalogue.iter().map(SourceDestinationView::override_count).sum::<usize>();
    (used > 1 || overrides > 0).then(|| format!("{} · {}", plural(used, "destination", "destinations"), plural(overrides, "override", "overrides")))
}

pub(super) fn source_card(o: &mut Out, view: &SourceDestinations, [x, y, cw]: [i32; 3], editable: bool) -> i32 {
    let mut catalogue = ordered(view.catalogue, |d| d.dest.custom);
    if let Some(details) = view.open_destination.and_then(|id| catalogue.find(|d| d.dest.id == id)) {
        return source_detail(o, details, [x, y, cw], editable);
    }
    let mark = o.s.decos.len();
    let count = format!("{} in use", plural(view.catalogue.iter().filter(|d| d.is_used()).count(), "destination", "destinations"));
    let count_w = o.width(&count, Font::Caption) + 2;
    o.label(id::DESTINATIONS_CARD, [x + 16, y + 4, cw - 32 - count_w - 8, 32], "Destinations", Font::Strong, Role::Text);
    o.label(id::DESTINATIONS_COUNT, [x + cw - 16 - count_w, y + 4, count_w, 32], count, Font::Caption, Role::Text2);
    o.fill([x + 12, y + 36, cw - 24, 1], 0, Role::Divider, Role::None);
    let rows = ordered(view.catalogue, |d| d.dest.custom).map(|view| {
        let (description, status) = source_line(view);
        ListRow { dest: &view.dest, description, status, overridden: view.override_count() > 0 }
    });
    let end = list_rows(o, [x, y + 37, cw], rows, source_destination_row_id, false) + 1;
    o.card(mark, [x, y, cw, end - y]);
    end
}

fn source_detail(o: &mut Out, view: &SourceDestinationView, [x, top, cw]: [i32; 3], editable: bool) -> i32 {
    let mark = o.s.decos.len();
    let (x1, tw) = (x + 16, cw - 32);
    let y = top + 8;
    let name = printable(&view.dest.name);
    let back_w = o.button(back(id::SOURCE_DEST_BACK), x1, y, 32);
    let reset = Btn { enabled: editable && view.override_count() > 0, ..btn(id::SOURCE_DEST_RESET, "Reset to defaults", Kind::Standard, None) };
    let reset_w = o.button_width(&reset.text, reset.glyph);
    let reset_x = (x1 + tw - reset_w).max(x1);
    let reset_y = if reset_x >= x1 + back_w + 8 { y } else { y + 36 };
    o.button(reset, reset_x, reset_y, 32);
    let name_w = reset_x - x1 - back_w - 16;
    let (nx, ny, nw) = if reset_y == y && name_w >= o.width(&name, Font::Strong) + 2 { (x1 + back_w + 8, y, name_w) } else { (x1, reset_y + 36, tw) };
    o.label(id::SOURCE_DEST_HEADING, [nx, ny, nw, 32], name, Font::Strong, Role::Text);
    let y = ny + 36;
    let y =
        y + o.para(id::SOURCE_DEST_TEXT, [x1, y, tw], "Only this source. Default follows Settings; On and Off override it.", Font::Caption, Role::Text2) + 8;
    o.fill([x1, y, tw, 1], 0, Role::Divider, Role::None);
    let mut y = y + 4;
    y += source_combo(o, [x1, y, tw], id::SOURCE_DEST_SYNC, "Sync to this destination", None, (view.use_override, view.dest.default_on), editable);
    for (i, kind) in KINDS.into_iter().enumerate() {
        let n = id::SOURCE_DEST_KIND + i as i32;
        y += match view.dest.capability(kind) {
            Ok((on, _)) => source_combo(o, [x1, y, tw], n, kind.heading(), Some(on), (view.kind_override[i], on), editable && view.is_used()),
            Err(reason) => unavailable(o, n, [x1, y, tw], kind, reason),
        };
    }
    let end = y + 8;
    o.card(mark, [x, top, cw, end - top]);
    end
}

fn source_combo(o: &mut Out, [x, y, w]: [i32; 3], n: i32, label: &str, hint: Option<bool>, (current, default): (Option<bool>, bool), enabled: bool) -> i32 {
    let cw = 160.min(w);
    let side = w - cw - 12;
    let stacked = side < 86;
    let tw = if stacked { w } else { side };
    let note = hint.map(|on| format!("Settings default: {}", on_off(on)));
    let title_h = (o.fit)(label, Font::Body, tw.max(1)).1.max(20);
    let note_h = note.as_ref().map_or(0, |text| (o.fit)(text, Font::Caption, tw.max(1)).1.max(16));
    let th = title_h + note_h;
    let h = if stacked { th + 48 } else { th.max(32) + 12 };
    let ty = if stacked { y + 4 } else { y + (h - th) / 2 };
    o.text([x, ty, tw, title_h], label, Font::Body, Role::Text, WRAP);
    if let Some(note) = &note {
        o.text([x, ty + title_h, tw, note_h], note, Font::Caption, Role::Text2, WRAP);
    }
    let (items, shown) = type_choices(current, default);
    let text = note.map_or_else(|| label.to_string(), |note| format!("{label}. {note}"));
    let at = if stacked { [x, ty + th + 4, cw, 32] } else { [x + w - cw, y + (h - 32) / 2, cw, 32] };
    o.item(n, at, two_lines(&text, &shown), Look::Combo { items }, enabled);
    h
}
