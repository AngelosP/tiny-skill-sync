//! What the main window shows, built as [`Surface`]s from what the app knows. Nothing here calls Windows: text is
//! measured through a [`Fit`] the window passes in, so every layout and every sentence is tested without a screen.
//!
//! Text that came from a repository (names, paths, messages) is shown through `printable`, so it cannot reorder or
//! hide what is around it. Which repository, skill or file a control is for is said by its id (see [`hit`]), never by
//! its text.

pub mod destinations;

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

use destinations::{MAX_DESTINATIONS, SourceDestinations};

use windows_sys::Win32::Graphics::Gdi::{DT_CENTER, DT_EDITCONTROL, DT_END_ELLIPSIS, DT_PATH_ELLIPSIS, DT_RIGHT, DT_SINGLELINE, DT_VCENTER, DT_WORDBREAK};

use super::control::{CopyChoice, Deco, Item, Kind, Look, Mark, RowBand, RowCmd, Surface, radio_detail_parts, section_summary_fits, two_lines};
use super::paint::{BandArt, Font, Rect, Tone, glyph};
use super::sentence;
use super::theme::{self, Role};
use crate::app::{DraftStage, SourceDraft, duplicate_source_message, preview_syncs_for_settings};
use crate::autostart::{Startup, Via};
use crate::board::{self, Action, Board, CopyRow, KindView, Level, Row, SourceView, ago, repo_name};
use crate::config::{Config, RepoConfig, UpdateInterval, UpdatePrefs, UpdateTiming};
use crate::destination::DestinationInfo;
use crate::diff::{Body, FileChange, Presence, Row as Line, TextDiff};
use crate::engine::DiffReport;
use crate::interval::{Interval, UnixSecs};
use crate::location::{Location, Target};
use crate::pathsafe::{printable, printable_lines};
use crate::signin::{Opened, Way};
use crate::source::SourceKind;
use crate::sources::{GlobalSettings, SourceConfig, validate_ignore_names};
use crate::updater::Action as AppAction;

/// Measures text in DIPs: (width, height), on one line when the width given is 0, else wrapped at it.
pub type Fit<'a> = &'a dyn Fn(&str, Font, i32) -> (i32, i32);

pub const NAV_W: i32 = 248;
pub const MIN_LIST_W: i32 = 160;
const MIN_PAGE_W: i32 = 360;
const SPLITTER_W: i32 = 12;
pub const HERO_H: i32 = 90;
pub const SYNC_NOW: &str = "Sync now";
pub const SYNC_TIP: &str = "Checks every enabled source now. Items you edited or deleted are never replaced without asking.";
pub const SYNC_SOURCE_TIP: &str = "Checks only this source now. Items you edited or deleted are never replaced without asking.";
pub const CUSTOM: &str = "Custom…";
pub const SYNC_EVERY: &str = "Sync every";
pub const PRESETS: &[&str] = &["30 minutes", "1 hour", "6 hours", "12 hours", "1 day", "1 week", "1 month"];
const PAD_X: i32 = 24;
const PAD_TOP: i32 = 18;
const GAP: i32 = 12;
const CARD_ROW_H: i32 = 56;
const ONE_LINE: u32 = DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS;
pub(super) const WRAP: u32 = DT_WORDBREAK | DT_EDITCONTROL;
const COMBO_W: i32 = 180;
const TOGGLE_W: i32 = 92;
/// A row of a list, the height between the lines that separate it from its neighbours: what it shows is centred in it.
const ROW_H: i32 = 44;
const LINE_H: i32 = 20;
/// More lines of one file than this are not shown: the diff is for deciding, not for reading a whole file.
const MAX_LINES: usize = 2_000;
/// A line is cut after this many characters; the window is never wider.
const MAX_LINE_CHARS: usize = 400;

/// The ids of the controls. Ranges hold one id per repository, skill, note, file or folded run of lines.
pub mod id {
    pub const SYNC: i32 = 200;
    pub const HERO_TITLE: i32 = 201;
    pub const HERO_SUB: i32 = 202;
    pub const NAV_ADD: i32 = 300;
    pub const NAV_ACTIVITY: i32 = 301;
    pub const NAV_SETTINGS: i32 = 302;
    pub const SPLITTER: i32 = 304;
    pub const WELCOME_ADD: i32 = 305;
    /// Sync now, for the source shown.
    pub const SYNC_SOURCE: i32 = 306;
    /// Open the sign-in wizard for a draft whose preview failed with a sign-in need.
    pub const SIGN_IN_PREVIEW: i32 = 307;
    /// Open the sign-in wizard for the saved source shown in the failure box.
    pub const SIGN_IN_SOURCE: i32 = 308;
    /// Open the sign-in wizard from Settings, whether or not an app token is saved.
    pub const SIGN_IN_SETTINGS: i32 = 309;
    pub const MORE: i32 = 310;
    pub const EVERY: i32 = 311;
    pub const ENABLED: i32 = 312;
    pub const RETRY: i32 = 313;
    pub const OPEN_SETTINGS: i32 = 314;
    pub const CONFIRM_SOURCE: i32 = 315;
    pub const CANCEL_SOURCE: i32 = 316;
    pub const RETRY_SOURCE: i32 = 317;
    pub const EDIT_SOURCE: i32 = 318;
    pub const APPROVE_SOURCE: i32 = 319;
    pub const DEFAULT_EVERY: i32 = 320;
    pub const OPEN_SKILLS: i32 = 321;
    pub const OPEN_BACKUPS: i32 = 322;
    pub const DELETE_TOKEN: i32 = 324;
    pub const STARTUP: i32 = 325;
    /// Plus the index of the type (skills, agents, instructions, plugins): a source's "What to sync" choice.
    pub const SOURCE_TYPE: i32 = 326;
    pub const BACK: i32 = 330;
    /// Plus the index of the action in the skill's row.
    pub const DIFF_ACTION: i32 = 333;
    pub const TITLE: i32 = 400;
    pub const PRIVATE: i32 = 401;
    pub const SUB: i32 = 402;
    pub const INFO_LEAD: i32 = 403;
    pub const INFO_TEXT: i32 = 404;
    pub const REPO_ITEMS: i32 = 405;
    pub const FOLDER_RULES: i32 = 406;
    pub const FOLDER_RULES_TEXT: i32 = 407;
    pub const SKILLS_DIR: i32 = 410;
    pub const TOKEN_TEXT: i32 = 411;
    pub const EMPTY: i32 = 412;
    pub const STARTUP_TEXT: i32 = 413;
    /// Plus the index of the type: whether it syncs by default, in Settings.
    pub const GLOBAL_TYPE: i32 = 414;
    pub const GLOBAL_REPO_ITEMS: i32 = 418;
    pub const IGNORED_EDIT: i32 = 419;
    pub const IGNORED_TEXT: i32 = 429;
    pub const SOURCES_HEADING: i32 = 430;
    pub const APP_HEADING: i32 = 420;
    pub const APP_STATUS: i32 = 421;
    pub const APP_CHECK: i32 = 422;
    pub const APP_INSTALL: i32 = 423;
    pub const APP_AUTO: i32 = 424;
    pub const APP_EVERY: i32 = 425;
    pub const APP_WHEN: i32 = 426;
    pub const APP_TIMING_TEXT: i32 = 427;
    pub const APP_STATUS_HELP: i32 = 428;
    pub const PREVIEW_NOTE_TEXT: i32 = 429;
    pub const DESTINATIONS_HEADING: i32 = 431;
    pub const ADD_DESTINATION: i32 = 432;
    pub const DESTINATIONS_TEXT: i32 = 433;
    pub const DESTINATIONS_FOOTER: i32 = 434;
    pub const DEST_BACK: i32 = 435;
    pub const DEST_HEADING: i32 = 436;
    pub const DEST_TEXT: i32 = 437;
    // 438 reserved: removed the destination-wide default switch.
    /// Plus the type index, in destination Settings.
    pub const DEST_KIND: i32 = 439;
    pub const DEST_FOLDERS_HEADING: i32 = 443;
    pub const DEST_FOLDERS_TEXT: i32 = 444;
    pub const DEST_FOLDERS: i32 = 445;
    pub const DESTINATIONS_CARD: i32 = 446;
    pub const SOURCE_DEST_BACK: i32 = 447;
    pub const SOURCE_DEST_HEADING: i32 = 448;
    pub const SOURCE_DEST_RESET: i32 = 449;
    pub const SOURCE_DEST_TEXT: i32 = 450;
    // 451 reserved: removed the destination-wide source choice.
    /// Plus the type index, in a source's destination detail card.
    pub const SOURCE_DEST_KIND: i32 = 452;
    pub const DESTINATIONS_COUNT: i32 = 456;
    pub const REMOVE_DESTINATION: i32 = 457;
    /// Why a destination cannot be used, on its page.
    pub const DEST_PROBLEM: i32 = 458;
    pub const SECTION_WHAT: i32 = 470;
    pub const SECTION_KIND: i32 = 471;
    pub const SECTION_NEVER: i32 = 475;
    /// Plus the index of the type: the on/off switch in its section's header, which does what its "What to sync"
    /// list does.
    pub const KIND_SWITCH: i32 = 480;
    pub const DEST_ROW: i32 = 600;
    pub const SOURCE_DEST_ROW: i32 = 700;
    /// Plus the index of the repository in the settings.
    pub const NAV_REPO: i32 = 1_000;
    pub const NOTE: i32 = 100_000;
    pub const FILE: i32 = 200_000;
    pub const GAP: i32 = 300_000;
    /// Plus [`STRIDE`] per skill. Child controls: 0 row; in an open repair card, 2 Show
    /// changes and 4 to 7 choices. Open folder (3), Preview (9), Copy path (10), Copy GitHub link (11) and Open
    /// on GitHub (12) retain their part numbers but are inline commands, not separate child windows. Part 13 is the
    /// copy chooser when more than one destination needs attention.
    pub const SKILL: i32 = 1_000_000;
    pub const STRIDE: i32 = 16;
    pub const COPY_PART: i32 = 13;
}

/// A part of a skill's row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Row,
    Compare,
    Open,
    Action(usize),
    Preview,
    CopyPath,
    CopyLink,
    OnGitHub,
    Copy,
}

/// What a control's id stands for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    Repo(usize),
    Destination(usize),
    SourceDestination(usize),
    Skill(usize, Part),
    File(usize),
    Gap(usize),
    DiffAction(usize),
    AppUpdate(AppAction),
    Other(i32),
}

pub fn hit(n: i32) -> Hit {
    let index = |base: i32| (n - base) as usize;
    match n {
        id::SKILL.. => {
            let part = match (n - id::SKILL) % id::STRIDE {
                0 => Part::Row,
                2 => Part::Compare,
                3 => Part::Open,
                k @ 4..=7 => Part::Action(k as usize - 4),
                9 => Part::Preview,
                10 => Part::CopyPath,
                11 => Part::CopyLink,
                12 => Part::OnGitHub,
                id::COPY_PART => Part::Copy,
                _ => return Hit::Other(n),
            };
            Hit::Skill(index(id::SKILL) / id::STRIDE as usize, part)
        }
        id::GAP.. => Hit::Gap(index(id::GAP)),
        id::FILE.. => Hit::File(index(id::FILE)),
        id::NOTE.. => Hit::Other(n),
        id::NAV_REPO.. => Hit::Repo(index(id::NAV_REPO)),
        n if (id::DEST_ROW..id::DEST_ROW + MAX_DESTINATIONS as i32).contains(&n) => Hit::Destination(index(id::DEST_ROW)),
        n if (id::SOURCE_DEST_ROW..id::SOURCE_DEST_ROW + MAX_DESTINATIONS as i32).contains(&n) => Hit::SourceDestination(index(id::SOURCE_DEST_ROW)),
        id::DIFF_ACTION..id::TITLE => Hit::DiffAction(index(id::DIFF_ACTION)),
        id::APP_CHECK => Hit::AppUpdate(AppAction::Check),
        id::APP_INSTALL => Hit::AppUpdate(AppAction::Install),
        _ => Hit::Other(n),
    }
}

/// The id of part `k` of the skill at `index` (see [`id::SKILL`]).
pub fn skill_id(index: usize, k: i32) -> i32 {
    id::SKILL + id::STRIDE * index as i32 + k
}

/// Which page the right side shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Page {
    Repo(String),
    Add,
    Activity,
    Settings,
    Destination(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SectionKey {
    WhatToSync,
    Kind(SourceKind),
    NeverSynced,
}

impl SectionKey {
    pub fn is_open(self, choices: &HashMap<Self, bool>, preview: bool) -> bool {
        let default = match self {
            Self::WhatToSync => preview,
            Self::Kind(_) | Self::NeverSynced => !preview,
        };
        choices.get(&self).copied().unwrap_or(default)
    }
}

/// The page to show now: the one shown while it is still there, else the first source that needs the user, else the
/// first source. `None` is the welcome page, for when there are none. A lane ID (from a check, the tray or a source
/// just added) shows its source.
pub fn settle(shown: Option<Page>, sources: &[SourceView], cfg: &Config) -> Option<Page> {
    let source_of = |id: &str| cfg.find_source(id).map(|s| s.id.as_str()).filter(|sid| sources.iter().any(|v| v.id == *sid));
    match shown {
        Some(Page::Repo(id)) if source_of(&id).is_some() => source_of(&id).map(|sid| Page::Repo(sid.to_string())),
        Some(Page::Destination(id)) if cfg.destinations.name_of(&id).is_some() => Some(Page::Destination(id)),
        Some(Page::Destination(_)) => Some(Page::Settings),
        Some(page @ (Page::Activity | Page::Settings | Page::Add)) => Some(page),
        _ => sources.iter().find(|v| v.enabled && v.level >= Level::Attention).or(sources.first()).map(|v| Page::Repo(v.id.clone())),
    }
}

fn line_height(font: Font) -> i32 {
    match font {
        Font::Title => 28,
        Font::Caption | Font::CaptionStrong => 16,
        _ => LINE_H,
    }
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// "Next check in 5 minutes" reads as "next check in 5 minutes" after a "·".
fn lower_first(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map(|first| first.to_lowercase().chain(chars).collect()).unwrap_or_default()
}

struct Btn {
    id: i32,
    text: String,
    kind: Kind,
    glyph: Option<char>,
    enabled: bool,
}

fn btn(id: i32, text: &str, kind: Kind, glyph: Option<char>) -> Btn {
    Btn { id, text: text.to_string(), kind, glyph, enabled: true }
}

/// Builds a surface: controls and what is drawn behind them.
struct Out<'a> {
    s: Surface,
    fit: Fit<'a>,
}

impl<'a> Out<'a> {
    fn new(fit: Fit<'a>) -> Self {
        Out { s: Surface::default(), fit }
    }

    fn item(&mut self, id: i32, at: Rect, text: impl Into<String>, look: Look, enabled: bool) {
        self.s.items.push(Item { id, at, text: text.into(), look, enabled });
    }

    /// One line that ends in "…" when it does not fit.
    fn label(&mut self, id: i32, at: Rect, text: impl Into<String>, font: Font, ink: Role) {
        self.item(id, at, text, Look::Text { font, ink, flags: ONE_LINE }, true);
    }

    /// Wrapped text at x, y, w wide. Returns its height.
    fn para(&mut self, id: i32, [x, y, w]: [i32; 3], text: impl Into<String>, font: Font, ink: Role) -> i32 {
        let text = text.into();
        let h = (self.fit)(&text, font, w.max(1)).1.max(line_height(font));
        self.item(id, [x, y, w, h], text, Look::Text { font, ink, flags: WRAP }, true);
        h
    }

    fn text(&mut self, at: Rect, text: impl Into<String>, font: Font, ink: Role, flags: u32) {
        self.s.decos.push(Deco::Text { at, text: text.into(), font, ink, flags });
    }

    fn fill(&mut self, at: Rect, radius: i32, fill: Role, border: Role) {
        self.s.decos.push(Deco::Fill { at, radius, fill, border });
    }

    fn glyph(&mut self, at: Rect, ch: char, size: u8, ink: Role) {
        self.s.decos.push(Deco::Glyph { at, ch, size, ink });
    }

    /// A card behind what was added since `mark`.
    fn card(&mut self, mark: usize, at: Rect) {
        self.s.decos.insert(mark, Deco::Fill { at, radius: 6, fill: Role::Card, border: Role::CardBorder });
    }

    fn width(&self, text: &str, font: Font) -> i32 {
        (self.fit)(text, font, 0).0
    }

    fn button_width(&self, text: &str, glyph: Option<char>) -> i32 {
        self.width(text, Font::Body) + 24 + if glyph.is_some() { 22 } else { 0 }
    }

    fn button(&mut self, b: Btn, x: i32, y: i32, h: i32) -> i32 {
        let w = self.button_width(&b.text, b.glyph);
        self.item(b.id, [x, y, w, h], b.text, Look::Button { kind: b.kind, glyph: b.glyph }, b.enabled);
        w
    }

    /// Buttons in a row from `x`, `h` high, 8 apart, going on a new row at `right`. Returns the bottom.
    fn flow(&mut self, x: i32, y: i32, right: i32, h: i32, buttons: Vec<Btn>) -> i32 {
        let (mut cx, mut cy) = (x, y);
        for b in buttons {
            let w = self.button_width(&b.text, b.glyph);
            if cx > x && cx + w > right {
                (cx, cy) = (x, cy + h + 8);
            }
            cx += self.button(b, cx, cy, h) + 8;
        }
        cy + h
    }

    /// A page title with a line under it. Returns where what follows starts.
    fn head(&mut self, w: i32, title: &str, sub: &str) -> i32 {
        let width = w - 2 * PAD_X;
        self.label(id::TITLE, [PAD_X, PAD_TOP, width, 28], title, Font::Title, Role::Text);
        let h = self.para(id::SUB, [PAD_X, PAD_TOP + 28, width], sub, Font::Caption, Role::Text2);
        PAD_TOP + 28 + h + GAP + 4
    }

    fn done(mut self, bottom: i32) -> Surface {
        self.s.height = bottom;
        self.s
    }
}

/// The band across the top: how everything is, in one sentence, and Sync now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hero {
    pub tone: Tone,
    pub glyph: char,
    pub title: String,
    pub sub: String,
}

/// `status` is what the app is doing or will do next; `news` says it is worth more than the summary (the app is busy,
/// or the user was just told something), so it replaces it. Everything is counted by source: a source's level is its
/// own, and its items are those of its types that sync.
pub fn hero_of(sources: &[SourceView], problem: Option<&str>, status: &str, news: bool, now: UnixSecs) -> Hero {
    fn kinds(v: &SourceView) -> Vec<&KindView> {
        v.kinds.iter().filter(|k| k.on).collect()
    }
    let none = sources.is_empty();
    let on: Vec<&SourceView> = sources.iter().filter(|v| v.enabled).collect();
    let checked = on.iter().filter_map(|v| v.last_check).max().map(|at| format!("checked {}", ago(now, at)));
    let sub = |head: String| -> String {
        if news {
            return status.to_string();
        }
        let next = (!status.is_empty()).then(|| lower_first(status));
        [Some(head), checked.clone(), next].into_iter().flatten().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ")
    };
    let calm = |text: &str| if news { status.to_string() } else { text.to_string() };
    let hero = |tone, glyph, title: String, sub: String| Hero { tone, glyph, title, sub };
    let sources = |n| plural(n, "source", "sources");
    let place = |views: &[&SourceView]| match views {
        [one] => format!("In {}", printable(repo_name(&one.label))),
        many => format!("In {}", sources(many.len())),
    };
    if let Some(problem) = problem {
        return hero(Tone::Err, glyph::ERR, "Tiny Skill Sync has a problem".to_string(), calm(&sentence(&printable(problem))));
    }
    if none {
        return hero(Tone::Off, glyph::INFO, "Add a source to start".to_string(), calm("Preview skills, agents, instructions or plugins from GitHub."));
    }
    if on.is_empty() {
        return hero(Tone::Off, glyph::PAUSE, "Every repository is paused".to_string(), calm("Turn on Keep in sync for one to check it again."));
    }
    let unreadable: Vec<&SourceView> = on.iter().copied().filter(|v| v.level == Level::Error && v.detail.is_some()).collect();
    if !unreadable.is_empty() {
        let title = format!("{} can’t be read", sources(unreadable.len()));
        return hero(Tone::Err, glyph::ERR, title, sub(place(&unreadable)));
    }
    let needs = |row: &Row| row_level(row) >= Level::Attention;
    let needy: Vec<&KindView> = on.iter().flat_map(|v| kinds(v)).filter(|k| k.rows.iter().any(needs)).collect();
    let count: usize = needy.iter().map(|k| k.rows.iter().filter(|r| needs(r)).count()).sum();
    if count > 0 {
        let with: Vec<&SourceView> = on.iter().copied().filter(|v| kinds(v).iter().any(|k| k.rows.iter().any(needs))).collect();
        let failed = needy.iter().any(|k| k.rows.iter().any(|r| row_level(r) == Level::Error));
        let (one, many) = board::item_nouns(needy.iter().map(|k| k.kind));
        let title = if count == 1 { format!("1 {one} needs your attention") } else { format!("{count} {many} need your attention") };
        let (tone, mark) = if failed { (Tone::Err, glyph::ERR) } else { (Tone::Warn, glyph::WARN) };
        if needy.iter().any(|k| k.rows.iter().any(|r| !r.copies.is_empty())) {
            let rows = on.iter().flat_map(|v| v.kinds.iter()).filter(|k| k.on).flat_map(|k| k.rows.iter().map(|r| (k.kind, r)));
            if let Some((grouped_title, detail)) = board::grouped_hero_text(rows) {
                return hero(tone, mark, grouped_title, calm(&detail));
            }
        }
        return hero(tone, mark, title, sub(place(&with)));
    }
    let empty: Vec<&SourceView> = on.iter().copied().filter(|v| v.level >= Level::Attention).collect();
    if !empty.is_empty() {
        let title = match empty.len() {
            1 => "1 source needs your attention".to_string(),
            n => format!("{n} sources need your attention"),
        };
        return hero(Tone::Warn, glyph::WARN, title, sub(place(&empty)));
    }
    let pending = on.iter().filter(|v| v.last_check.is_none()).count();
    if pending > 0 {
        let title = if pending == on.len() { "Waiting for the first check".to_string() } else { format!("Waiting to check {}", sources(pending)) };
        return hero(Tone::Off, glyph::SYNC, title, sub(String::new()));
    }
    let present: Vec<&KindView> = on.iter().flat_map(|v| kinds(v)).collect();
    if present.is_empty() && on.iter().any(|v| !v.kinds.is_empty()) {
        return hero(Tone::Off, glyph::PAUSE, "Nothing is being synced".to_string(), sub("Sync is off for every type found".to_string()));
    }
    let skills: usize = present.iter().map(|k| k.rows.len()).sum();
    let (one, many) = board::item_nouns(present.iter().map(|k| k.kind));
    let head = format!("{} from {}", plural(skills, one, many), sources(on.len()));
    hero(Tone::Ok, glyph::OK, format!("All {many} are up to date"), sub(head))
}

/// The top of something `h` high, centred in the band.
fn in_band(h: i32) -> i32 {
    (HERO_H - h) / 2
}

pub fn hero(h: &Hero, health: board::Health, can_sync: bool, w: i32, fit: Fit) -> Surface {
    let mut o = Out::new(fit);
    let mark = [24, in_band(40), 40, 40];
    o.s.decos.push(Deco::Logo { at: mark, look: super::tray::look(health) });
    let bw = o.button_width(SYNC_NOW, Some(glyph::SYNC));
    let bx = w - PAD_X - bw;
    o.button(Btn { enabled: can_sync, ..btn(id::SYNC, SYNC_NOW, Kind::BandSync, Some(glyph::SYNC)) }, bx, in_band(32), 32);
    // The four types sit in a row just left of Sync, but only where the words keep their whole length and a gap.
    let tiles_x = bx - 16 - KIND_TILES_W;
    let words = o.width(&h.title, Font::Title).max(o.width(&h.sub, Font::Caption));
    let tiles = 78 + words + 16 <= tiles_x;
    let (tw, top) = (((if tiles { tiles_x } else { bx }) - 16 - 78).max(0), in_band(28 + 16));
    let (title, sub) = ([78, top, tw, 28], [78, top + 28, tw, 16]);
    if tiles {
        for (i, kind) in KINDS.into_iter().enumerate() {
            let at = [tiles_x + i as i32 * (KIND_TILE + KIND_TILE_GAP), in_band(KIND_TILE), KIND_TILE, KIND_TILE];
            o.fill(at, 7, Role::Band, Role::BandEdge);
            o.glyph([at[0], at[1], KIND_TILE, KIND_TILE], kind_glyph(kind), 16, Role::AccentText);
        }
    }
    o.label(id::HERO_TITLE, title, &h.title, Font::Title, Role::BandText);
    o.label(id::HERO_SUB, sub, &h.sub, Font::Caption, Role::BandCaption);
    o.done(HERO_H)
}

const KIND_TILE: i32 = 32;
const KIND_TILE_GAP: i32 = 8;
const KIND_TILES_W: i32 = 4 * KIND_TILE + 3 * KIND_TILE_GAP;

fn source_mark(v: &SourceView) -> Mark {
    match v.level {
        _ if !v.enabled => Mark::Dot(Tone::Off),
        Level::Error => Mark::Dot(Tone::Err),
        Level::Attention => Mark::Dot(Tone::Warn),
        Level::Ok if v.last_check.is_none() => Mark::Glyph(glyph::SYNC, Role::Text2),
        Level::Ok => Mark::Dot(Tone::Ok),
    }
}

/// The icon of a type, in the list and on a source's page.
pub fn kind_glyph(kind: SourceKind) -> char {
    match kind {
        SourceKind::Skills => glyph::SKILL,
        SourceKind::Agents => glyph::AGENT,
        SourceKind::Instructions => glyph::INSTRUCTION,
        SourceKind::Plugins => glyph::PLUGIN,
    }
}

/// The branch the last listing read, else the one set, else "default branch".
fn branch_text(v: &SourceView) -> String {
    let branch = v.seen_branch.as_deref().filter(|b| !b.is_empty()).unwrap_or(&v.branch);
    if branch.is_empty() { "default branch".to_string() } else { printable(branch).into_owned() }
}

fn folder_text(v: &SourceView) -> String {
    if v.folder.is_empty() { "whole repository".to_string() } else { printable(&v.folder).into_owned() }
}

/// What the list shows beside a type's icon ("3", or "off" when it does not sync), and whether it needs the user.
pub fn kind_badge(k: &KindView) -> (String, bool) {
    if !k.on {
        return ("off".to_string(), false);
    }
    let n = k.found.map_or(k.rows.len(), |n| n as usize);
    let warn = k.rows.iter().any(|r| r.level >= Level::Attention || r.actions.contains(&Action::ApprovePlugin));
    (n.to_string(), warn)
}

/// The window text of a source's entry, which a screen reader reads: "owner/repo, default branch, whole repository.
/// Skills 3, Instructions: Sync off. Up to date".
pub fn nav_name(v: &SourceView) -> String {
    let mut text = format!("{}, {}, {}.", printable(&v.repo), branch_text(v), folder_text(v));
    if !v.kinds.is_empty() {
        text.push(' ');
        text.push_str(&v.kinds.iter().map(KindView::summary).collect::<Vec<_>>().join(", "));
        text.push('.');
    }
    text.push(' ');
    text.push_str(&printable(&v.status));
    text
}

/// Where the text of a source's entry starts, from its left edge, and how far from the right edge it stops.
const ENTRY_LEFT: i32 = 48;
const ENTRY_RIGHT: i32 = 16;
const ENTRY_H: i32 = 36;
const ENTRY_LINE_H: i32 = 20;
const ENTRY_TOP: i32 = (ENTRY_H - ENTRY_LINE_H) / 2;
const CHIP_GAP: i32 = 4;
const CHIP_PAD: i32 = 6;
const CHIP_ICON: i32 = 12;
/// The least room, with the space after it, that a shortened owner has; with less the owner goes and the repository
/// gets the room.
const MIN_OWNER: i32 = 48;

/// How a type's chip looks beside the repository name.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ChipLook {
    On,
    /// Something in this type needs the user.
    Warn,
    /// The type does not sync: no fill, and fainter.
    Off,
}

/// One type: its icon and count, or the "+2" that stands for the ones with no room.
struct Chip {
    icon: Option<char>,
    label: String,
    label_w: i32,
    look: ChipLook,
    width: i32,
}

impl Chip {
    fn new(icon: Option<char>, label: String, look: ChipLook, fit: Fit) -> Self {
        let label_w = fit(&label, Font::Caption, 0).0 + 2;
        let width = 2 * CHIP_PAD + icon.map_or(0, |_| CHIP_ICON + 3) + label_w + if look == ChipLook::Warn { 3 + CHIP_ICON } else { 0 };
        Self { icon, label, label_w, look, width }
    }

    fn draw(self, x: i32, parts: &mut Vec<Deco>) {
        let (fill, border, icon_ink, ink) = match self.look {
            ChipLook::On => (Role::Ctl, Role::CtlBorder, Role::Text2, Role::Text),
            ChipLook::Warn => (Role::WarnBg, Role::CtlBorder, Role::Warn, Role::Warn),
            ChipLook::Off => (Role::None, Role::None, Role::Text3, Role::Text3),
        };
        if fill != Role::None {
            parts.push(Deco::Fill { at: [x, ENTRY_TOP, self.width, ENTRY_LINE_H], radius: ENTRY_LINE_H / 2, fill, border });
        }
        let mut left = x + CHIP_PAD;
        if let Some(ch) = self.icon {
            parts.push(Deco::Glyph { at: [left, ENTRY_TOP, CHIP_ICON, ENTRY_LINE_H], ch, size: 12, ink: icon_ink });
            left += CHIP_ICON + 3;
        }
        parts.push(Deco::Text { at: [left, ENTRY_TOP, self.label_w, ENTRY_LINE_H], text: self.label, font: Font::Caption, ink, flags: ONE_LINE });
        if self.look == ChipLook::Warn {
            parts.push(Deco::Glyph { at: [left + self.label_w + 3, ENTRY_TOP, CHIP_ICON, ENTRY_LINE_H], ch: glyph::WARN, size: 12, ink });
        }
    }
}

/// The repository in strong type, and in front of it its owner, dimmed. The owner gives way
/// first: it is cut to the start of it that leaves the repository its room and one space, and ends in an ellipsis, then
/// it goes; the repository is cut last. The owner is cut here, not by the painter, so the space after the letters that
/// are drawn is the only gap there is.
fn entry_title(parts: &mut Vec<Deco>, owner: Option<&str>, name: &str, name_w: i32, room: i32, fit: Fit) {
    let line = |x, width, text: &str, font, ink| Deco::Text {
        at: [ENTRY_LEFT + x, ENTRY_TOP, width, ENTRY_LINE_H],
        text: text.to_string(),
        font,
        ink,
        flags: ONE_LINE,
    };
    let Some(owner) = owner.filter(|_| room > name_w) else {
        parts.push(line(0, room, name, Font::Strong, Role::Text));
        return;
    };
    let slashed = format!("{owner}/");
    let slashed_w = fit(&slashed, Font::Body, 0).0 + 1;
    if slashed_w + name_w <= room {
        parts.push(line(0, slashed_w, &slashed, Font::Body, Role::Text2));
        parts.push(line(slashed_w, room - slashed_w, name, Font::Strong, Role::Text));
        return;
    }
    let space = fit(" ", Font::Body, 0).0;
    let owner_room = room - name_w;
    let cut = if owner_room >= MIN_OWNER { shortened(owner, owner_room - space, fit) } else { None };
    match cut {
        Some((cut, cut_w)) => {
            parts.push(line(0, cut_w + 1, &cut, Font::Body, Role::Text2));
            parts.push(line(cut_w + space, room - cut_w - space, name, Font::Strong, Role::Text));
        }
        None => parts.push(line(0, room, name, Font::Strong, Role::Text)),
    }
}

/// The longest start of an owner's name that, with an ellipsis after it, is at most `width` wide, and how wide that is.
/// None when no start of it fits.
fn shortened(owner: &str, width: i32, fit: Fit) -> Option<(String, i32)> {
    let starts: Vec<&str> = owner.char_indices().skip(1).map(|(end, _)| &owner[..end]).collect();
    let dotted = |start: &str| format!("{start}…");
    let fitting = starts.partition_point(|&start| fit(&dotted(start), Font::Body, 0).0 <= width);
    let cut = dotted(starts[fitting.checked_sub(1)?]);
    let cut_w = fit(&cut, Font::Body, 0).0;
    Some((cut, cut_w))
}

/// The name and type counts share one line. Keep room for a readable name and a warning-bearing overflow chip
/// before showing a status word; the status mark and the full window text remain at every width.
pub fn source_entry(v: &SourceView, w: i32, fit: Fit) -> (i32, Vec<Deco>) {
    let room = (w - ENTRY_LEFT - ENTRY_RIGHT).max(0);
    let repo = printable(&v.repo);
    let chips: Vec<Chip> = v
        .kinds
        .iter()
        .map(|k| {
            let (label, warn) = kind_badge(k);
            let look = match (k.on, warn) {
                (false, _) => ChipLook::Off,
                (true, true) => ChipLook::Warn,
                (true, false) => ChipLook::On,
            };
            Chip::new(Some(kind_glyph(k.kind)), label, look, fit)
        })
        .collect();
    let mut order: Vec<usize> = (0..chips.len()).collect();
    order.sort_by_key(|&i| match chips[i].look {
        ChipLook::Warn => 0,
        ChipLook::On => 1,
        ChipLook::Off => 2,
    });
    let more = |kept: usize| {
        let look = if order[kept..].iter().any(|&i| chips[i].look == ChipLook::Warn) { ChipLook::Warn } else { ChipLook::On };
        Chip::new(None, format!("+{}", order.len() - kept), look, fit)
    };
    let width = |kept: usize| {
        let shown = order[..kept].iter().map(|&i| chips[i].width).sum::<i32>() + CHIP_GAP * (kept as i32 - 1).max(0);
        match kept {
            0 => more(0).width,
            k if k == order.len() => shown,
            _ => shown + CHIP_GAP + more(kept).width,
        }
    };
    let spaced = |w: i32| if w > 0 { w + CHIP_GAP } else { 0 };
    let min_chip = if chips.is_empty() { 0 } else { width(0).min(width(chips.len())) };
    let (owner, name) = repo.split_once('/').filter(|(o, n)| !o.is_empty() && !n.is_empty()).map_or((None, repo.as_ref()), |(o, n)| (Some(o), n));
    let name_w = fit(name, Font::Strong, 0).0 + 1;
    let min_name = name_w.min(80).min(room / 2);
    // At the narrow limit (especially with a scrollbar), trade more of the name for the overflow count.
    let available = (room - CHIP_GAP - min_name).max(min_chip.min((room - ENTRY_LINE_H - CHIP_GAP).max(0)));
    let kept = if chips.is_empty() { None } else { (0..=chips.len()).rev().map(|k| (k, width(k))).find(|&(_, w)| w <= available) };
    let chips_w = kept.map_or(0, |(_, w)| w);
    let status = (v.status != board::UP_TO_DATE_TAG).then(|| printable(&v.status));
    let status_w = status.as_ref().map_or(0, |s| fit(s, Font::Caption, 0).0 + 2);
    let status_w = if status_w + spaced(chips_w) <= available { status_w } else { 0 };
    let name_room = room - spaced(chips_w) - spaced(status_w);
    let mut parts = Vec::new();
    entry_title(&mut parts, owner, name, name_w, name_room, fit);
    if let Some((kept, _)) = kept {
        let rest = (kept < chips.len()).then(|| more(kept));
        let shown = &order[..kept];
        let mut x = ENTRY_LEFT + name_room + CHIP_GAP;
        for chip in chips.into_iter().enumerate().filter(|(i, _)| shown.contains(i)).map(|(_, chip)| chip).chain(rest) {
            let next = x + chip.width + CHIP_GAP;
            chip.draw(x, &mut parts);
            x = next;
        }
    }
    if let Some(text) = status.filter(|_| status_w > 0) {
        let ink = match v.level {
            Level::Ok => Role::Text2,
            Level::Attention => Role::Warn,
            Level::Error => Role::Err,
        };
        let at = [ENTRY_LEFT + room - status_w, ENTRY_TOP, status_w, ENTRY_LINE_H];
        parts.push(Deco::Text { at, text: text.into_owned(), font: Font::Caption, ink, flags: ONE_LINE });
    }
    (ENTRY_H, parts)
}

/// The list on the left: the sources, Add source, and at the bottom Activity and Settings.
pub fn nav(sources: &[SourceView], page: &Page, w: i32, h: i32, fit: Fit) -> Surface {
    let mut o = Out::new(fit);
    let mut y = 5;
    for (i, v) in sources.iter().enumerate() {
        let selected = *page == Page::Repo(v.id.clone());
        let (eh, parts) = source_entry(v, w, fit);
        let look = Look::Source { mark: source_mark(v), selected, parts };
        o.item(id::NAV_REPO + i as i32, [0, y, w, eh], nav_name(v), look, true);
        y += eh;
    }
    let plain = |ch, ink, selected| Look::Nav { mark: Mark::Glyph(ch, ink), ink, selected };
    o.item(id::NAV_ADD, [0, y, w, ENTRY_H], "Add source", plain(glyph::ADD, Role::AccentText, *page == Page::Add), true);
    let bottom = (y + ENTRY_H + 12).max(h - 2 * ENTRY_H - 8);
    o.item(id::NAV_ACTIVITY, [0, bottom, w, ENTRY_H], "Activity", plain(glyph::HISTORY, Role::Text, *page == Page::Activity), true);
    o.item(
        id::NAV_SETTINGS,
        [0, bottom + ENTRY_H, w, ENTRY_H],
        "Settings",
        plain(glyph::SETTINGS, Role::Text, matches!(page, Page::Settings | Page::Destination(_))),
        true,
    );
    o.done(bottom + 2 * ENTRY_H + 8)
}

/// The page when no source is set up yet.
pub fn welcome(w: i32, fit: Fit) -> Surface {
    let mut o = Out::new(fit);
    let sub =
        "Give a GitHub repository, branch or folder. The app finds the skills, agents, instructions and plugins in it and shows you before anything is saved.";
    let y = o.head(w, "Add your first source", sub);
    let bottom = o.flow(PAD_X, y, w - PAD_X, 32, vec![btn(id::WELCOME_ADD, "Add source", Kind::Accent, Some(glyph::ADD))]);
    o.done(bottom + 16)
}

/// "Public · the skills folder on main · checked 2 minutes ago".
pub fn source_sub(view: &SourceView, now: UnixSecs) -> String {
    let folder = if view.folder.is_empty() { "the whole repository".to_string() } else { format!("the {} folder", printable(&view.folder)) };
    let branch = match branch_text(view) {
        b if b == "default branch" => "the default branch".to_string(),
        b => b,
    };
    let checked = match view.last_check {
        Some(at) => format!("checked {}", ago(now, at)),
        None if view.level == Level::Error => "not checked successfully yet".to_string(),
        None => "not checked yet".to_string(),
    };
    if view.private {
        format!("{} on {branch} · read with your GitHub sign-in · {checked}", sentence(&folder))
    } else if view.last_check.is_some() {
        format!("Public · {folder} on {branch} · {checked}")
    } else {
        format!("{} on {branch} · {checked}", sentence(&folder))
    }
}

fn preview_sub(view: &SourceView, source: &SourceConfig) -> String {
    let folder = if source.path.is_empty() { "the whole repository".to_string() } else { format!("the {} folder", printable(&source.path)) };
    let branch = match branch_text(view) {
        b if b == "default branch" => "the default branch".to_string(),
        b => b,
    };
    if source.use_token {
        format!("{} on {branch} · read with your GitHub sign-in · not checked yet", sentence(&folder))
    } else {
        format!("{} on {branch} · not checked yet", sentence(&folder))
    }
}

/// The forms of location the Add source question takes.
pub const LOCATION_FORMS: &str = "Enter owner/name, the GitHub address of a repository, or the address of a branch or folder in it (…/tree/branch/folder). The app finds the skills, agents, instruction files and plugins in it.";

/// What the typed location means, or why it cannot be used.
pub fn location_hint(text: &str) -> Result<String, String> {
    let location = Location::parse(text).map_err(|e| sentence(&printable(&e)))?;
    let repo = printable(&format!("{}/{}", location.owner, location.name)).into_owned();
    Ok(match location.target {
        Target::Bare => format!("{repo} · the whole repository on the default branch"),
        Target::Tree(parts) => format!("{repo} · {} (GitHub tells where the branch name ends)", printable(&parts.join("/"))),
    })
}

/// Inputs for rendering an unsaved location in the same page as saved sources.
pub struct PreviewPage<'a> {
    pub draft: &'a SourceDraft,
    pub global: &'a GlobalSettings,
    pub default: Interval,
    pub now: UnixSecs,
    pub toggled: &'a HashSet<String>,
    pub sections: &'a HashMap<SectionKey, bool>,
}

/// Render an unsaved location. The draft's settings are authoritative; its preview contributes only remote facts and GitHub paths.
#[cfg(test)]
pub fn source_preview(p: &PreviewPage, w: i32, fit: Fit) -> Surface {
    source_preview_with_destinations(p, &SourceDestinations::default(), w, fit)
}

pub fn source_preview_with_destinations(p: &PreviewPage, destinations: &SourceDestinations, w: i32, fit: Fit) -> Surface {
    let draft = p.draft;
    let source = &draft.settings;
    let snapshot = match &draft.stage {
        DraftStage::Reviewed(preview) => Some(preview),
        _ => draft.previous_preview.as_ref(),
    };
    let empty_view = SourceView {
        id: source.id.clone(),
        label: String::new(),
        repo: String::new(),
        branch: source.branch.clone(),
        seen_branch: None,
        folder: String::new(),
        enabled: source.enabled,
        status: String::new(),
        detail: None,
        level: Level::Ok,
        last_check: None,
        private: source.use_token,
        need: None,
        detected: None,
        kinds: Vec::new(),
        notes: Vec::new(),
        more_notes: 0,
    };
    let view = snapshot.map_or(&empty_view, |snapshot| snapshot.view());
    source_page_with_destinations(
        &SourcePage { view, source, global: p.global, default: p.default, now: p.now, toggled: p.toggled, draft: Some(draft), sections: p.sections },
        destinations,
        w,
        fit,
    )
}

const KINDS: [SourceKind; 4] = [SourceKind::Skills, SourceKind::Agents, SourceKind::Instructions, SourceKind::Plugins];

/// The entries of a Sync every list, and the one shown. With a `default`, the first entry is "Default (…)" and stands
/// for no interval of its own.
pub fn every_choices(current: Option<Interval>, default: Option<Interval>) -> (Vec<String>, String) {
    let mut items: Vec<String> = default.map(|d| format!("Default ({})", d.describe())).into_iter().collect();
    items.extend(PRESETS.iter().map(|s| s.to_string()));
    let shown = current.map_or_else(|| items[0].clone(), Interval::describe);
    if !items.contains(&shown) {
        items.push(shown.clone());
    }
    items.push(CUSTOM.to_string());
    (items, shown)
}

/// What a Sync every entry means: `None` is the default.
pub fn parse_every(text: &str) -> Result<Option<Interval>, String> {
    let text = text.trim();
    if text.is_empty() || text.to_ascii_lowercase().starts_with("default") {
        return Ok(None);
    }
    Interval::parse(text)?.validate_poll().map(Some)
}

fn row_level(row: &Row) -> Level {
    if row.copies.is_empty() {
        return row.level;
    }
    row.copies.iter().map(row_level_for_copy).max().unwrap_or(Level::Ok)
}

/// Resolve against the rendered row. A dispatched choice must carry this copy's destination, lane and witness.
/// The chosen copy counts while it still needs attention or has a choice to offer (such as Manage again); otherwise
/// the first copy that needs attention, then the first with a choice, in catalogue order.
pub fn copy_target<'a>(row: &'a Row, selected: Option<&str>) -> Option<&'a CopyRow> {
    let mut repairable = row.copies.iter().filter(|c| repairable(c));
    selected
        .and_then(|id| repairable.clone().find(|c| c.destination_id == id))
        .or_else(|| row.copies.iter().find(|c| c.needs_attention))
        .or_else(|| repairable.next())
}

fn repairable(copy: &CopyRow) -> bool {
    copy.needs_attention || !copy.actions.is_empty()
}

/// The copy a grouped row's Open folder, Copy path and Preview read: the one chosen in "Copy to repair", else the first
/// that needs attention, else the first, of those whose folder should be there.
pub fn folder_copy<'a>(row: &'a Row, selected: Option<&str>) -> Option<&'a CopyRow> {
    let mut folders = row.copies.iter().filter(|c| c.has_folder);
    selected.and_then(|id| folders.clone().find(|c| c.destination_id == id)).or_else(|| folders.clone().find(|c| c.needs_attention)).or_else(|| folders.next())
}

/// The printable name of the copy a grouped row's folder commands read, which their labels name.
pub fn folder_name(row: &Row, selected: Option<&str>) -> Option<String> {
    folder_copy(row, selected).map(|c| printable(&c.destination_name).into_owned())
}

/// The colour and mark of a skill's label.
pub fn pill_of(row: &Row) -> (Tone, Option<char>) {
    if !row.copies.is_empty() {
        return match row_level(row) {
            Level::Ok => (Tone::Ok, None),
            Level::Attention => (Tone::Warn, Some(glyph::WARN)),
            Level::Error => (Tone::Err, Some(glyph::ERR)),
        };
    }
    match (row.level, row.tag) {
        (_, board::EDITED_TAG) => (Tone::Warn, Some(glyph::EDIT)),
        (_, board::DELETED_TAG) => (Tone::Warn, Some(glyph::DELETE)),
        (Level::Ok, board::UP_TO_DATE_TAG | board::INSTALLED_TAG) => (Tone::Ok, Some(glyph::OK)),
        (Level::Ok, _) => (Tone::Off, None),
        (Level::Attention, _) => (Tone::Warn, Some(glyph::WARN)),
        (Level::Error, _) => (Tone::Err, Some(glyph::ERR)),
    }
}

/// Plugin choices such as Reinstall are available even when the row only reports what the user did.
pub fn expandable(row: &Row) -> bool {
    if !row.copies.is_empty() {
        return copy_target(row, None).is_some();
    }
    (row.plugin.is_some() || row.level >= Level::Attention) && row.actions.iter().any(|a| *a != Action::ManageAgain)
}

/// Open unless the user closed it. A grouped row in which no copy needs attention opens only when the user asks, for a
/// choice such as Manage again.
pub fn is_open(row: &Row, lane: &str, toggled: &HashSet<String>) -> bool {
    expandable(row) && opens_by_default(row) != toggled.contains(&open_key(row, lane))
}

fn opens_by_default(row: &Row) -> bool {
    row.copies.is_empty() || row.copies.iter().any(|c| c.needs_attention)
}

/// What remembers that the user opened or closed a row. It names the default the user changed, so a row whose default
/// changes shows its new default and a row the user closed is not reopened by it.
pub fn open_key(row: &Row, lane: &str) -> String {
    let mut key = toggle_key(lane, &row.name);
    if !opens_by_default(row) {
        key.push('\n');
    }
    key
}

/// Commands shared by the inline icons and the row's menu, in display order. `selected` is the copy chosen in a grouped
/// row's "Copy to repair".
pub fn row_commands(row: &Row, kind: SourceKind, linkable: bool, selected: Option<&str>) -> Vec<RowCmd> {
    // A grouped row reads the folder of one copy. Only a skill has a folder of its own to open or copy.
    let grouped = kind == SourceKind::Plugins || !row.copies.is_empty();
    let folder = if grouped { folder_copy(row, selected).map(|c| c.can_preview) } else { row.has_folder().then_some(row.facts.is_some()) };
    let mut commands = Vec::new();
    if let Some(preview) = folder {
        let skill = kind == SourceKind::Skills;
        if skill {
            commands.push(RowCmd::Open);
        }
        if preview {
            commands.push(RowCmd::Preview);
        }
        if skill {
            commands.push(RowCmd::CopyPath);
        }
    }
    if matches!(kind, SourceKind::Skills | SourceKind::Plugins) && row.listed && linkable {
        commands.extend([RowCmd::CopyLink, RowCmd::OnGitHub]);
    }
    if grouped {
        return commands;
    }
    if !expandable(row) {
        if row.can_compare() {
            commands.push(RowCmd::Compare);
        }
        if row.actions.contains(&Action::ManageAgain) {
            commands.push(RowCmd::ManageAgain);
        }
    }
    commands
}

fn action_glyph(action: Action) -> Option<char> {
    match action {
        Action::Restore => Some(glyph::UNDO),
        Action::RemoveThem => Some(glyph::DELETE),
        _ => None,
    }
}

/// The settings of one lane of a source, as the engine runs it (the same whether its type is on or off).
pub fn lane_config(source: &SourceConfig, kind: SourceKind, lane: &str) -> RepoConfig {
    RepoConfig {
        id: lane.to_string(),
        repo: source.repo.clone(),
        branch: source.branch.clone(),
        path: source.path.clone(),
        interval: source.interval,
        use_token: source.use_token,
        enabled: source.enabled,
        kind,
        source: source.id.clone(),
    }
}

/// The type and row a source's page shows at `index`: rows are numbered across its sections, in order.
pub fn row_at(view: &SourceView, index: usize) -> Option<(&KindView, &Row)> {
    view.kinds.iter().flat_map(|k| k.rows.iter().map(move |r| (k, r))).nth(index)
}

/// The index on its source's page of the row named `name` of `lane`.
pub fn row_index(view: &SourceView, lane: &str, name: &str) -> Option<usize> {
    view.kinds.iter().flat_map(|k| k.rows.iter().map(move |r| (k, r))).position(|(k, r)| k.lane == lane && r.name == name)
}

/// What remembers that a row was opened or closed: its lane and name, so rows of two types never share it.
pub fn toggle_key(lane: &str, name: &str) -> String {
    format!("{lane}\n{name}")
}

/// The commands of a row of a type. A type that is off only offers what reads the files already there.
pub fn kind_commands(row: &Row, k: &KindView, linkable: bool, selected: Option<&str>) -> Vec<RowCmd> {
    let mut commands = row_commands(row, k.kind, linkable, selected);
    if !k.on {
        commands.retain(|c| matches!(c, RowCmd::Open | RowCmd::CopyPath | RowCmd::CopyLink | RowCmd::OnGitHub));
    }
    commands
}

fn on_off(on: bool) -> &'static str {
    if on { "On" } else { "Off" }
}

/// The entries of a type's "What to sync" list, and the one shown.
pub fn type_choices(value: Option<bool>, global: bool) -> (Vec<String>, String) {
    let items = vec![format!("Default ({})", on_off(global)), "On".to_string(), "Off".to_string()];
    let shown = match value {
        None => items[0].clone(),
        Some(on) => on_off(on).to_string(),
    };
    (items, shown)
}

/// The entries of the repository-specific items list, and the one shown.
pub fn repo_items_choices(value: Option<bool>, global: bool) -> (Vec<String>, String) {
    let items = vec![format!("Default ({})", if global { "include" } else { "skip" }), "Include".to_string(), "Skip".to_string()];
    let shown = match value {
        None => items[0].clone(),
        Some(true) => items[1].clone(),
        Some(false) => items[2].clone(),
    };
    (items, shown)
}

/// A change to one source's settings, chosen on its page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SourceEdit {
    /// `None` follows the global setting again.
    Type(SourceKind, Option<bool>),
    RepoItems(Option<bool>),
    FolderRules {
        add: Vec<String>,
        allow: Vec<String>,
    },
}

impl SourceEdit {
    pub fn apply(self, s: &mut SourceConfig) {
        match self {
            SourceEdit::Type(kind, value) => s.set_type(kind, value),
            SourceEdit::RepoItems(value) => s.set_repo_items(value),
            SourceEdit::FolderRules { add, allow } => {
                s.ignore_add = add;
                s.ignore_allow = allow;
            }
        }
    }
}

/// What choosing `value` in the "What to sync" list with id `n` changes.
pub fn source_choice(n: i32, value: &str) -> Option<SourceEdit> {
    let choice = match value {
        "On" | "Include" => Some(true),
        "Off" | "Skip" => Some(false),
        v if v.starts_with("Default") => None,
        _ => return None,
    };
    match n {
        id::REPO_ITEMS => Some(SourceEdit::RepoItems(choice)),
        _ => {
            let kind = *KINDS.get(usize::try_from(n - id::SOURCE_TYPE).ok()?)?;
            value.starts_with(['O', 'D']).then_some(SourceEdit::Type(kind, choice))
        }
    }
}

/// What switching the switch in a type's header, with id `n`, to `on` changes: what choosing On or Off in its "What to
/// sync" list does.
pub fn type_switch(n: i32, on: bool) -> Option<SourceEdit> {
    KINDS.get(usize::try_from(n - id::KIND_SWITCH).ok()?).map(|&kind| SourceEdit::Type(kind, Some(on)))
}

/// Folder names typed with commas between them, checked the way the settings are.
pub fn parse_folders(text: &str) -> Result<Vec<String>, String> {
    let names: Vec<String> = text.split(',').map(str::trim).filter(|n| !n.is_empty()).map(str::to_string).collect();
    validate_ignore_names(&names).map_err(|why| sentence(&why))?;
    Ok(names)
}

/// A source's folder rules from what was typed: the names it also skips and the ones it never skips.
pub fn folder_rules(add: &str, allow: &str) -> Result<SourceEdit, String> {
    let (add, allow) = (parse_folders(add)?, parse_folders(allow)?);
    if let Some(both) = add.iter().find(|a| allow.iter().any(|b| crate::pathsafe::fold(a) == crate::pathsafe::fold(b))) {
        return Err(format!("Folder '{}' cannot be both skipped and never skipped.", printable(both)));
    }
    Ok(SourceEdit::FolderRules { add, allow })
}

/// A change to the settings every source follows, chosen in Settings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GlobalEdit {
    Type(SourceKind, bool),
    RepoItems(bool),
    Ignore(Vec<String>),
}

impl GlobalEdit {
    pub fn apply(self, g: &mut GlobalSettings) {
        match self {
            GlobalEdit::Type(kind, on) => {
                g.set_type(kind, on);
            }
            GlobalEdit::RepoItems(on) => g.set_repo_items(on),
            GlobalEdit::Ignore(names) => g.ignore_folders = names,
        }
    }
}

/// What switching the Settings switch with id `n` to `on` changes.
pub fn global_switch(n: i32, on: bool) -> Option<GlobalEdit> {
    match n {
        id::GLOBAL_REPO_ITEMS => Some(GlobalEdit::RepoItems(on)),
        _ => KINDS.get(usize::try_from(n - id::GLOBAL_TYPE).ok()?).map(|&kind| GlobalEdit::Type(kind, on)),
    }
}

/// "Also skips: a, b. Never skips: c." for a source's folder rules.
pub fn folder_rules_text(source: &SourceConfig) -> String {
    let list = |names: &[String]| printable(&names.join(", ")).into_owned();
    match (source.ignore_add.is_empty(), source.ignore_allow.is_empty()) {
        (true, true) => "Skips the ignored folders set in Settings.".to_string(),
        (false, true) => format!("Also skips: {}.", list(&source.ignore_add)),
        (true, false) => format!("Never skips: {}.", list(&source.ignore_allow)),
        (false, false) => format!("Also skips: {}. Never skips: {}.", list(&source.ignore_add), list(&source.ignore_allow)),
    }
}

pub struct SourcePage<'a> {
    pub view: &'a SourceView,
    pub source: &'a SourceConfig,
    pub global: &'a GlobalSettings,
    pub default: Interval,
    pub now: UnixSecs,
    /// The rows the user opened or closed, by [`toggle_key`].
    pub toggled: &'a HashSet<String>,
    /// An unsaved draft uses this page's shared renderer and has only GitHub-safe row commands.
    pub draft: Option<&'a SourceDraft>,
    /// Manual expansion choices, stored separately from source settings.
    pub sections: &'a HashMap<SectionKey, bool>,
}

pub(super) fn can_check(source: &SourceConfig, global: &GlobalSettings) -> bool {
    let types = source.effective_types(global);
    source.enabled && KINDS.iter().any(|&kind| source.lanes.id(kind).is_some() && types.enabled(kind))
}

#[cfg(test)]
pub fn source_page(p: &SourcePage, w: i32, fit: Fit) -> Surface {
    source_page_with_destinations(p, &SourceDestinations::default(), w, fit)
}

pub fn source_page_with_destinations(p: &SourcePage, destinations: &SourceDestinations, w: i32, fit: Fit) -> Surface {
    let mut o = Out::new(fit);
    let (x, cw) = (PAD_X, w - 2 * PAD_X);
    let right = x + cw;
    let mut y = PAD_TOP;
    let preview = p.draft.is_some();
    let room = cw - if preview { 0 } else { 40 };
    let title =
        p.draft.map_or_else(|| p.view.repo.clone(), |draft| if p.source.repo.is_empty() { draft_repo(&draft.input.text) } else { p.source.repo.clone() });
    let private = p.draft.map_or(p.view.private, |_| p.source.use_token);
    let pill_w = o.width("Private", Font::CaptionStrong) + 18 + 16;
    let title = printable(&title).into_owned();
    let title_w = (o.width(&title, Font::Title) + 2).min(room - if private { pill_w + 10 } else { 0 }).max(0);
    o.label(id::TITLE, [x, y, title_w, 28], title, Font::Title, Role::Text);
    if private {
        o.item(id::PRIVATE, [x + title_w + 10, y, pill_w, 28], "Private", Look::Pill { tone: Tone::Off, glyph: Some(glyph::LOCK) }, true);
    }
    let subtitle = p.draft.map_or_else(|| source_sub(p.view, p.now), |_| preview_sub(p.view, p.source));
    let h = o.para(id::SUB, [x, y + 28, room], subtitle, Font::Caption, Role::Text2);
    if !preview {
        o.s.source_id = Some(p.source.id.clone());
        o.item(id::MORE, [right - 32, y, 32, 32], "More", Look::Button { kind: Kind::Icon, glyph: Some(glyph::MORE) }, true);
    }
    y = (y + 28 + h).max(y + 32) + GAP + 4;
    if let Some(draft) = p.draft {
        y = preview_banner(&mut o, draft, p.global, x, y, cw) + GAP;
        if matches!(draft.stage, DraftStage::AlreadySetUp(_)) {
            return o.done(y + 16);
        }
    }
    if let Some(detail) = &p.view.detail {
        y = if preview { preview_detail(&mut o, detail, x, y, cw) } else { infobar(&mut o, p.view, detail, x, y, cw) } + GAP;
    }
    y = interval_card(&mut o, p, x, y, cw) + GAP;
    y = what_to_sync(&mut o, p, destinations, x, y, cw) + GAP;
    y = sections(&mut o, p, destinations, x, y, cw);
    y = never_synced(&mut o, p, x, y, cw);
    o.done(y + 16)
}

fn draft_repo(text: &str) -> String {
    crate::location::Location::parse(text)
        .map(|location| format!("{}/{}", location.owner, location.name))
        .unwrap_or_else(|_| printable(text.trim()).into_owned())
}

/// Why a source can't be read, or why it lists nothing, with what can be done about it.
fn infobar(o: &mut Out, view: &SourceView, detail: &str, x: i32, y: i32, cw: i32) -> i32 {
    let error = view.level == Level::Error;
    let (tone, mark, lead) = if error {
        let mut failed = view.kinds.iter().filter(|k| k.level == Level::Error).peekable();
        let plugins = failed.peek().is_some() && failed.all(|k| k.kind == SourceKind::Plugins);
        let lead = if plugins { "Could not check this plugin source." } else { "Can’t read this repository." };
        (Tone::Err, glyph::ERROR_BADGE, lead.to_string())
    } else {
        (Tone::Warn, glyph::WARN, format!("{}.", printable(&view.status)))
    };
    let mark_at = o.s.decos.len();
    o.glyph([x + 16, y + 12, 16, 20], mark, 16, tone.ink());
    let (tx, tw) = (x + 44, cw - 44 - 16);
    o.label(id::INFO_LEAD, [tx, y + 12, tw, 20], lead, Font::Strong, Role::Text);
    let h = o.para(id::INFO_TEXT, [tx, y + 32, tw], printable_lines(detail), Font::Body, Role::Text);
    let mut buttons = Vec::new();
    if view.need.is_some() {
        buttons.push(btn(id::SIGN_IN_SOURCE, "Sign in…", Kind::Standard, None));
    } else if error {
        buttons.push(btn(id::OPEN_SETTINGS, "Open Settings", Kind::Standard, Some(glyph::SETTINGS)));
    }
    buttons.push(btn(id::RETRY, "Try again", Kind::Standard, Some(glyph::REFRESH)));
    let bottom = o.flow(tx, y + 32 + h + 10, tx + tw, 28, buttons) + 12;
    o.s.decos.insert(mark_at, Deco::Fill { at: [x, y, cw, bottom - y], radius: 6, fill: tone.bg(), border: Role::CardBorder });
    bottom
}

fn preview_detail(o: &mut Out, detail: &str, x: i32, y: i32, cw: i32) -> i32 {
    let mark = o.s.decos.len();
    o.glyph([x + 16, y + 12, 16, 20], glyph::WARN, 16, Role::Warn);
    let (tx, tw) = (x + 44, cw - 44 - 16);
    o.label(id::INFO_LEAD, [tx, y + 12, tw, 20], "Preview note", Font::Strong, Role::Text);
    let h = o.para(id::PREVIEW_NOTE_TEXT, [tx, y + 32, tw], printable_lines(detail), Font::Body, Role::Text);
    let bottom = y + 32 + h + 12;
    o.s.decos.insert(mark, Deco::Fill { at: [x, y, cw, bottom - y], radius: 6, fill: Role::WarnBg, border: Role::CardBorder });
    bottom
}

/// Sync every and Keep in sync, for the whole source, and Sync now for a saved one: on one row when they fit, else on
/// two or three, with the list under its label when a long default leaves them no room side by side.
fn interval_card(o: &mut Out, p: &SourcePage, x: i32, y: i32, cw: i32) -> i32 {
    let editable = is_editable(p);
    let (items, shown) = every_choices(p.source.interval, Some(p.default));
    let every = SYNC_EVERY;
    let keep_label = "Keep in sync";
    let keep_text = if p.source.enabled { "Keep in sync: On" } else { "Keep in sync: Off" };
    let shown_text = format!("{every}\n{shown}");
    let labels = o.width(every, Font::Body).max(o.width(keep_label, Font::Body));
    // A preview has nothing to sync yet.
    let mut sync = p.draft.is_none().then(|| Btn { enabled: can_check(p.source, p.global), ..btn(id::SYNC_SOURCE, SYNC_NOW, Kind::Standard, None) });
    let sync_w = sync.as_ref().map_or(0, |b| o.button_width(&b.text, b.glyph));
    // What the button takes at the right: itself and the space before it.
    let taken = if sync.is_some() { sync_w + 16 } else { 0 };
    let fixed = 16 + 20 + 16 + 16 + COMBO_W + 16 + 1 + 16 + 16 + TOGGLE_W + 16 + taken;
    let mark = o.s.decos.len();
    let toggle = Look::Toggle { on: p.source.enabled };
    let cy = y + (CARD_ROW_H - 32) / 2;
    let h = if (cw - fixed) / 2 >= labels {
        let flex = (cw - fixed) / 2;
        o.glyph([x + 16, y, 20, CARD_ROW_H], glyph::TIMER, 16, Role::Text);
        o.text([x + 52, y, flex, CARD_ROW_H], every, Font::Body, Role::Text, ONE_LINE);
        let cx = x + 52 + flex + 16;
        o.item(id::EVERY, [cx, cy, COMBO_W, 32], shown_text, Look::Combo { items }, editable);
        let sx = cx + COMBO_W + 16;
        o.fill([sx, cy, 1, 32], 0, Role::Divider, Role::None);
        o.text([sx + 17, y, flex, CARD_ROW_H], keep_label, Font::Body, Role::Text, ONE_LINE);
        o.item(id::ENABLED, [x + cw - 16 - taken - TOGGLE_W, cy, TOGGLE_W, 32], keep_text, toggle, editable);
        if let Some(b) = sync {
            o.button(b, x + cw - 16 - sync_w, cy, 32);
        }
        CARD_ROW_H
    } else {
        // Sync now goes beside the interval when that leaves it room for its longest choice, else on a row of its own.
        let least = items.iter().map(|c| o.width(c, Font::Body) + 44).max().unwrap_or(0).min(COMBO_W);
        let own_row = sync.is_some() && cw < 52 + labels + 8 + least + 8 + taken;
        let beside = if own_row { None } else { sync.take() };
        let right = x + cw - 16 - beside.as_ref().map_or(0, |_| sync_w + 8);
        // Neither the label nor the list may be cut. Where they cannot share the row (never with Sync now beside
        // them, which needs more room than that), the list goes under the label, as in the settings.
        let stacked = right - least - 8 - (x + 52) < o.width(every, Font::Body);
        let top = if stacked { 12 + 20 + 10 + 32 + 12 } else { CARD_ROW_H };
        if stacked {
            o.glyph([x + 16, y + 12, 20, 20], glyph::TIMER, 16, Role::Text);
            o.text([x + 52, y + 12, right - (x + 52), 20], every, Font::Body, Role::Text, ONE_LINE);
            let combo = COMBO_W.min(right - (x + 52)).max(least);
            o.item(id::EVERY, [x + 52, y + 12 + 20 + 10, combo, 32], shown_text, Look::Combo { items }, editable);
        } else {
            let combo = COMBO_W.min(right - (x + 52 + labels + 8)).max(least);
            o.glyph([x + 16, y, 20, CARD_ROW_H], glyph::TIMER, 16, Role::Text);
            o.text([x + 52, y, right - combo - 8 - (x + 52), CARD_ROW_H], every, Font::Body, Role::Text, ONE_LINE);
            o.item(id::EVERY, [right - combo, cy, combo, 32], shown_text, Look::Combo { items }, editable);
        }
        if let Some(b) = beside {
            o.button(b, x + cw - 16 - sync_w, cy, 32);
        }
        o.fill([x + 1, y + top, cw - 2, 1], 0, Role::Divider, Role::None);
        let keep_y = y + top + 1;
        o.text([x + 52, keep_y, cw - 52 - 16 - TOGGLE_W - 8, CARD_ROW_H], keep_label, Font::Body, Role::Text, ONE_LINE);
        o.item(id::ENABLED, [x + cw - 16 - TOGGLE_W, keep_y + (CARD_ROW_H - 32) / 2, TOGGLE_W, 32], keep_text, toggle, editable);
        let mut h = top + 1 + CARD_ROW_H;
        if let Some(b) = sync {
            o.fill([x + 1, y + h, cw - 2, 1], 0, Role::Divider, Role::None);
            o.button(b, x + cw - 16 - sync_w, y + h + 1 + (CARD_ROW_H - 32) / 2, 32);
            h += CARD_ROW_H + 1;
        }
        h
    };
    o.card(mark, [x, y, cw, h]);
    y + h
}

fn preview_banner(o: &mut Out, draft: &SourceDraft, global: &GlobalSettings, x: i32, y: i32, cw: i32) -> i32 {
    let (heading, detail, actions) = match &draft.stage {
        DraftStage::Loading => {
            let refreshing = draft.previous_preview.is_some();
            (
                if refreshing { "Refreshing preview" } else { "Preview" },
                if refreshing {
                    "The previous preview stays visible while the updated folder rules are checked. Nothing has been saved or installed.".to_string()
                } else {
                    "Reading the source. Nothing has been saved or installed.".to_string()
                },
                vec![btn(id::CANCEL_SOURCE, "Cancel", Kind::Standard, None)],
            )
        }
        DraftStage::AlreadySetUp(id) => (
            "Already added",
            duplicate_source_message(id),
            vec![btn(id::EDIT_SOURCE, "Edit location", Kind::Accent, None), btn(id::CANCEL_SOURCE, "Cancel", Kind::Standard, None)],
        ),
        DraftStage::Failed { message: why, need } => {
            let detail = if draft.previous_preview.is_some() {
                format!("The previous preview is shown below. The updated source could not be read: {}", printable(why))
            } else {
                format!("The source could not be read: {}", printable(why))
            };
            let mut actions = vec![btn(id::RETRY_SOURCE, "Retry", Kind::Accent, None)];
            if need.is_some() {
                actions.push(btn(id::SIGN_IN_PREVIEW, "Sign in…", Kind::Standard, None));
            }
            actions.extend([btn(id::EDIT_SOURCE, "Edit location", Kind::Standard, None), btn(id::CANCEL_SOURCE, "Cancel", Kind::Standard, None)]);
            ("Preview unavailable", detail, actions)
        }
        DraftStage::Saving => ("Adding source", "Checking the preview again and saving the source…".to_string(), Vec::new()),
        DraftStage::Reviewed(preview) => {
            let syncs = KINDS.iter().any(|&kind| preview_syncs_for_settings(preview, &draft.settings, global, kind));
            let plugins = preview_syncs_for_settings(preview, &draft.settings, global, SourceKind::Plugins);
            let any_type_on = KINDS.iter().any(|&kind| type_enabled_settings(&draft.settings, global, kind));
            let detail = if !syncs {
                if any_type_on {
                    "No syncable items were found. Change the location or folder rules before adding this source.".to_string()
                } else {
                    "All item types are turned off. Turn on a type before adding this source.".to_string()
                }
            } else if plugins {
                "Preview only. Nothing has been saved or installed. Plugin installation requires the separate approval action.".to_string()
            } else {
                "Preview only. Nothing has been saved or installed. Add this source to save it and start its first check.".to_string()
            };
            let actions = if syncs {
                let mut actions = vec![btn(id::CONFIRM_SOURCE, "Add and keep in sync", Kind::Accent, None)];
                if plugins {
                    actions.push(btn(id::APPROVE_SOURCE, "Add and approve plugins", Kind::Standard, None));
                }
                actions.push(btn(id::CANCEL_SOURCE, "Cancel", Kind::Standard, None));
                actions
            } else {
                vec![
                    btn(id::EDIT_SOURCE, "Edit location", Kind::Accent, None),
                    btn(id::RETRY_SOURCE, "Retry", Kind::Standard, None),
                    btn(id::CANCEL_SOURCE, "Cancel", Kind::Standard, None),
                ]
            };
            ("Preview", detail, actions)
        }
    };
    let mark = o.s.decos.len();
    o.text([x + 16, y + 12, cw - 32, 24], heading, Font::Strong, Role::Text, ONE_LINE);
    let buttons_y = y + 12 + 24 + 6;
    let bottom = o.flow(x + 16, buttons_y, x + cw - 16, 32, actions);
    let body_y = bottom + 8;
    let body_h = o.para(id::INFO_TEXT, [x + 16, body_y, cw - 32], printable(&detail).into_owned(), Font::Caption, Role::Text2);
    let bottom = body_y + body_h + 12;
    o.card(mark, [x, y, cw, bottom - y]);
    bottom
}

/// Which types the source syncs, whether it takes repository-specific items, and its folder rules.
fn what_to_sync(o: &mut Out, p: &SourcePage, destinations: &SourceDestinations, x: i32, y: i32, cw: i32) -> i32 {
    let open = SectionKey::WhatToSync.is_open(p.sections, p.draft.is_some());
    let marks = KINDS.into_iter().map(|kind| (kind_glyph(kind), if type_enabled(p, kind) { Role::Text } else { Role::Text3 })).collect::<Vec<_>>();
    let states =
        KINDS.into_iter().map(|kind| format!("{} {}", kind.heading(), if type_enabled(p, kind) { "on" } else { "off" })).collect::<Vec<_>>().join("; ");
    let summary = if open { None } else { destinations::collapsed_summary(destinations.catalogue) };
    let mut text = format!("What to sync, {}. {states}", expanded_text(open));
    if let Some(s) = &summary {
        text.push_str(" · ");
        text.push_str(s);
    }
    let look = Look::Section { title: "What to sync".to_string(), icon: glyph::SYNC, open, marks, warn: false, summary };
    let mut bottom = section_header(o, [x, y, cw], Header { id: id::SECTION_WHAT, text, look, switch: None });
    if !open {
        return bottom;
    }
    if !destinations.catalogue.is_empty() {
        bottom = destinations::source_card(o, destinations, [x, bottom + 4, cw], is_editable(p)) + 8;
    }
    let (mark, top) = (o.s.decos.len(), bottom + 4);
    let mut ly = top + 8;
    let mut rows = KINDS
        .into_iter()
        .enumerate()
        .map(|(i, kind)| {
            let choices = type_choices(p.source.types.get(kind), p.global.types.enabled(kind));
            (kind_glyph(kind), kind.heading(), id::SOURCE_TYPE + i as i32, choices, format!("Sync {}", kind.nouns().1))
        })
        .collect::<Vec<_>>();
    let title = "Repository-specific skills and agents";
    rows.push((glyph::FOLDER, title, id::REPO_ITEMS, repo_items_choices(p.source.include_repo_items, p.global.include_repo_items), title.to_string()));
    // One layout for every list: wide enough for its longest choice (a combo paints its value in its width less 44),
    // beside the titles when all of them fit, else under each title.
    let room = cw - 52 - 16;
    let longest = rows.iter().flat_map(|r| r.3.0.iter()).map(|c| o.width(c, Font::Body) + 44).max().unwrap_or(0);
    let combo = longest.max(COMBO_W).min(room).max(0);
    let titles = rows.iter().map(|r| o.width(r.1, Font::Body) + 2).max().unwrap_or(0);
    let beside = room - combo - 8 >= titles;
    let editable = is_editable(p);
    for (kind_mark, title, n, (items, shown), purpose) in rows {
        let text = two_lines(&purpose, &shown);
        if beside {
            o.glyph([x + 16, ly, 20, 44], kind_mark, 16, Role::Text);
            o.text([x + 52, ly, room - combo - 8, 44], title, Font::Body, Role::Text, ONE_LINE);
            o.item(n, [x + cw - 16 - combo, ly + 6, combo, 32], text, Look::Combo { items }, editable);
            ly += 44;
        } else {
            let one = o.width(title, Font::Body) + 2 <= room;
            let th = if one { line_height(Font::Body) } else { (o.fit)(title, Font::Body, room.max(1)).1.max(line_height(Font::Body)) };
            o.glyph([x + 16, ly + 8, 20, line_height(Font::Body)], kind_mark, 16, Role::Text);
            o.text([x + 52, ly + 8, room, th], title, Font::Body, Role::Text, if one { ONE_LINE } else { WRAP });
            o.item(n, [x + 52, ly + 8 + th + 4, combo, 32], text, Look::Combo { items }, editable);
            ly += 8 + th + 4 + 32 + 4;
        }
    }
    if !beside {
        ly += 4;
    }
    let b = btn(id::FOLDER_RULES, "Folder rules…", Kind::Standard, None);
    let bw = o.button_width(&b.text, b.glyph);
    let beside = cw - 52 - 16 - bw - 8;
    let tw = if beside >= 120 { beside } else { cw - 52 - 16 };
    o.glyph([x + 16, ly + 8, 20, 20], glyph::FILE, 16, Role::Text);
    o.text([x + 52, ly + 8, tw, 20], "Folder rules", Font::Body, Role::Text, ONE_LINE);
    let dh = o.para(id::FOLDER_RULES_TEXT, [x + 52, ly + 28, tw], folder_rules_text(p.source), Font::Caption, Role::Text2);
    let bottom = if beside >= 120 {
        o.button(b, x + cw - 16 - bw, ly + 8, 32);
        (ly + 28 + dh).max(ly + 40) + 12
    } else {
        o.button(b, x + 52, ly + 28 + dh + 8, 32);
        ly + 28 + dh + 8 + 32 + 12
    };
    o.card(mark, [x, top, cw, bottom - top]);
    bottom
}

/// The items of a source, by type in the order skills, agents, instructions, plugins: each with its icon, count and
/// rows, then what its folder rules skipped and what is never synced, with the reason.
fn sections(o: &mut Out, p: &SourcePage, destinations: &SourceDestinations, x: i32, mut y: i32, cw: i32) -> i32 {
    let v = p.view;
    if v.kinds.is_empty() {
        if p.draft.is_some() {
            return y - GAP;
        }
        let text = if !v.enabled {
            "Nothing from this source is kept up to date while Keep in sync is off."
        } else if v.detail.is_some() {
            return y - GAP;
        } else if v.last_check.is_none() {
            "What it holds is listed here after the first check."
        } else {
            "Nothing to sync was found here."
        };
        return y + o.para(id::EMPTY, [x, y, cw], text, Font::Body, Role::Text2);
    }
    let mut index = 0;
    for k in &v.kinds {
        let open = SectionKey::Kind(k.kind).is_open(p.sections, p.draft.is_some());
        let detected = v.detected.map(|found| found[kind_index(k.kind)]).unwrap_or(k.found.unwrap_or(k.rows.len() as u32));
        let on = kind_is_on(p, k);
        let count = if on { detected.to_string() } else { format!("{detected} · Sync off") };
        let heading = format!("{} ({count})", k.kind.heading());
        let warn = !open && on && kind_badge(k).1;
        let mut text = if warn { format!("{heading}, collapsed. Needs your attention.") } else { format!("{heading}, {}.", expanded_text(open)) };
        let summary = if on && k.kind != SourceKind::Plugins {
            let n = if destinations.catalogue.is_empty() {
                k.rows.iter().flat_map(|r| &r.copies).map(|c| c.destination_id.as_str()).collect::<HashSet<_>>().len()
            } else {
                destinations.catalogue.iter().filter(|d| d.uses_kind(k.kind)).count()
            };
            (n > 1).then(|| format!("Syncs to {n} destinations"))
        } else {
            None
        };
        if let Some(s) = &summary {
            text.push(' ');
            text.push_str(s);
            text.push('.');
        }
        let look = Look::Section { title: heading, icon: kind_glyph(k.kind), open, marks: Vec::new(), warn, summary };
        let switch = HeaderSwitch {
            id: id::KIND_SWITCH + kind_index(k.kind) as i32,
            text: format!("Sync {}: {}", k.kind.nouns().1, on_off(on)),
            on,
            enabled: is_editable(p),
        };
        let header = Header { id: id::SECTION_KIND + kind_index(k.kind) as i32, text, look, switch: Some(switch) };
        y = section_header(o, [x, y, cw], header);
        let first = index;
        index += k.rows.len();
        if !open {
            y += GAP;
            continue;
        }
        y += 4;
        if !k.rows.is_empty() {
            y = rows_card(o, p, k, destinations, first, [x, y, cw]) + 8;
        } else if on && k.notes.is_empty() && k.filtered == 0 {
            let text = format!("Its {} are listed here after the next check.", k.kind.nouns().1);
            y += o.para(0, [x, y, cw], text, Font::Caption, Role::Text2) + 8;
        }
        if k.filtered > 0 {
            y += o.para(0, [x, y, cw], format!("{} skipped by folder rules", k.filtered), Font::Caption, Role::Text2) + 4;
        }
        for note in &k.notes {
            let text = format!("Not synced: {}: {}", printable(&note.path), printable(&note.reason));
            y += o.para(0, [x, y, cw], wrap_report(text, cw, Font::Caption, o.fit), Font::Caption, Role::Text2) + 4;
        }
        y += GAP;
    }
    y - GAP
}

/// Files the listing had that are never synced, such as AGENTS.md.
fn never_synced(o: &mut Out, p: &SourcePage, x: i32, mut y: i32, cw: i32) -> i32 {
    let v = p.view;
    if v.notes.is_empty() {
        return y;
    }
    y += GAP;
    let open = SectionKey::NeverSynced.is_open(p.sections, p.draft.is_some());
    let count = v.notes.len() + v.more_notes as usize;
    let heading = format!("Never synced ({count})");
    let text = format!("{heading}, {}.", expanded_text(open));
    let look = Look::Section { title: heading, icon: glyph::INFO, open, marks: Vec::new(), warn: false, summary: None };
    y = section_header(o, [x, y, cw], Header { id: id::SECTION_NEVER, text, look, switch: None });
    if !open {
        return y;
    }
    y += 4;
    for note in &v.notes {
        let text = format!("Never synced: {}: {}", printable(&note.path), printable(&note.reason));
        y += o.para(0, [x, y, cw], wrap_report(text, cw, Font::Caption, o.fit), Font::Caption, Role::Text2) + 4;
    }
    if v.more_notes > 0 {
        y += o.para(0, [x, y, cw], format!("and {} more", v.more_notes), Font::Caption, Role::Text2) + 4;
    }
    y
}

fn expanded_text(open: bool) -> &'static str {
    if open { "expanded" } else { "collapsed" }
}

fn section_height(open: bool) -> i32 {
    if open { 28 } else { CARD_ROW_H }
}

/// Whether the settings of a source can be changed now: not while its preview is being read or saved.
fn is_editable(p: &SourcePage) -> bool {
    p.draft.is_none_or(|draft| !matches!(draft.stage, DraftStage::Loading | DraftStage::Saving | DraftStage::AlreadySetUp(_)))
}

/// The on/off switch at the right of a section's header.
struct HeaderSwitch {
    id: i32,
    /// What it is for and how it is set: its name for a screen reader.
    text: String,
    on: bool,
    enabled: bool,
}

struct Header {
    id: i32,
    text: String,
    look: Look,
    switch: Option<HeaderSwitch>,
}

/// A section's header, which has a card of its own while the section is closed and none while it is open. Whichever
/// part of it the pointer is over, all of it lights up. Returns its bottom.
fn section_header(o: &mut Out, [x, y, cw]: [i32; 3], header: Header) -> i32 {
    let open = matches!(header.look, Look::Section { open: true, .. });
    let room = if header.switch.is_some() { cw - 16 - TOGGLE_W - 8 } else { cw };
    let stacked = match &header.look {
        Look::Section { title, summary: Some(s), warn, marks, .. } if open => {
            !section_summary_fits(room, o.width(title, Font::Strong), o.width(s, Font::Caption) + 2, *warn, marks.len())
        }
        _ => false,
    };
    let hh = section_height(open) + if stacked { 16 } else { 0 };
    let at = if open { [x, y, cw, hh] } else { [x + 1, y + 1, cw - 2, hh - 2] };
    let radius = if open { 4 } else { 5 };
    o.s.row_bands.push(RowBand { at, round: (radius, radius) });
    let mark = o.s.decos.len();
    o.item(header.id, [x, y, room, hh], header.text, header.look, true);
    if let Some(switch) = header.switch {
        let look = Look::Toggle { on: switch.on };
        o.item(switch.id, [x + cw - 16 - TOGGLE_W, y + (hh - 32) / 2, TOGGLE_W, 32], switch.text, look, switch.enabled);
    }
    if !open {
        o.card(mark, [x, y, cw, hh]);
    }
    y + hh
}

fn type_enabled(p: &SourcePage, kind: SourceKind) -> bool {
    type_enabled_settings(p.source, p.global, kind)
}

/// Whether a type is on, as its header switch shows it. A saved source's board holds the answer. A preview's was read
/// with the settings of that moment, so the switch reads the settings being edited, as the "What to sync" list does.
fn kind_is_on(p: &SourcePage, kind: &KindView) -> bool {
    p.draft.map_or(kind.on, |_| type_enabled(p, kind.kind))
}

fn type_enabled_settings(source: &SourceConfig, global: &GlobalSettings, kind: SourceKind) -> bool {
    source.types.get(kind).unwrap_or_else(|| global.types.enabled(kind))
}

fn kind_index(kind: SourceKind) -> usize {
    KINDS.iter().position(|&item| item == kind).expect("all source kinds are listed in KINDS")
}

/// The rows of one type, each with its status and, once opened, what can be done about it. `first` is the index of
/// its first row on the page. A row's own part is `ROW_H` high between the lines around it, so what it shows is
/// centred in the area that lights up under the pointer.
fn rows_card(o: &mut Out, p: &SourcePage, k: &KindView, destinations: &SourceDestinations, first: usize, [x, mut y, cw]: [i32; 3]) -> i32 {
    let (mark, top) = (o.s.decos.len(), y);
    // The card's border takes the first line.
    y += 1;
    for (j, row) in k.rows.iter().enumerate() {
        if j > 0 {
            o.fill([x + 1, y, cw - 2, 1], 0, Role::Divider, Role::None);
            y += 1;
        }
        let start = y;
        let base = skill_id(first + j, 0);
        let grouped = p.draft.is_none() && !row.copies.is_empty();
        let can_open = p.draft.is_none() && (!grouped || k.on) && expandable(row);
        let open = can_open && is_open(row, &k.lane, p.toggled);
        let (tone, pill) = if p.draft.is_some() && !row.copies.is_empty() { (Tone::Off, None) } else { pill_of(row) };
        let key = grouped.then(|| toggle_key(&k.lane, &row.name));
        let selected = key.as_ref().and_then(|key| destinations.selected_copies?.get(key)).map(String::as_str);
        let copy = if grouped { folder_name(row, selected) } else { None };
        let look = Look::Row { tone, glyph: pill, commands: source_row_commands(p, k, row, selected), disclosure: can_open.then_some(open), copy };
        let facts = match &row.plugin {
            Some(plugin) => printable(&plugin.facts()).into_owned(),
            None => row.facts.as_ref().map(|f| printable(&board::facts_text(f, p.now)).into_owned()).unwrap_or_default(),
        };
        let (tag, explanation) = if grouped {
            let detail = row.copies.iter().map(CopyRow::line).collect::<Vec<_>>().join("\n");
            (Cow::Owned(grouped_tag(row)), Cow::Owned(detail))
        } else {
            let explanation = if !row.plain() || row.facts.is_none() { printable_lines(&row.text) } else { "".into() };
            (Cow::Borrowed(row.tag), explanation)
        };
        let text = format!("{}\n{tag}\n{facts}\n{explanation}", printable(&row.name));
        o.item(base, [x + 1, start, cw - 2, ROW_H], text, look, true);
        y += ROW_H;
        let (tx, tw) = (x + 44, cw - 44 - 16);
        if !grouped && row.plugin.is_some() {
            let mut details = facts;
            if row.tag != row.text {
                details.push('\n');
                details.push_str(&explanation);
            }
            y += o.para(base + 8, [tx, y, tw], wrap_report(details, tw, Font::Caption, o.fit), Font::Caption, Role::Text2) + 6;
        }
        if open {
            y = if let Some(key) = key {
                grouped_skill_card(o, row, key, selected, base, [tx, y, tw])
            } else {
                skill_card(o, &row.actions, row.can_compare(), None, base, [tx, y, tw])
            } + 6;
        }
        if y > start + ROW_H {
            y += 4;
        }
        // The first and the last row reach the card's corners; the band lies inside the border, so its corners are 1 smaller.
        let round = (if j == 0 { 5 } else { 0 }, if j + 1 == k.rows.len() { 5 } else { 0 });
        o.s.row_bands.push(RowBand { at: [x + 1, start, cw - 2, y - start], round });
    }
    // And the last one is the card's bottom border.
    y += 1;
    o.card(mark, [x, top, cw, y - top]);
    y
}

fn source_row_commands(p: &SourcePage, k: &KindView, row: &Row, selected: Option<&str>) -> Vec<RowCmd> {
    let lane = lane_config(p.source, k.kind, &k.lane);
    if p.draft.is_some() {
        return row
            .remote_path
            .as_deref()
            .filter(|path| crate::github::web_url_path(&lane, path).is_some())
            .map(|_| vec![RowCmd::CopyLink, RowCmd::OnGitHub])
            .unwrap_or_default();
    }
    kind_commands(row, k, crate::github::web_url(&lane, None).is_some(), selected)
}

/// "Codex · update held": the copy and what is held there, or its short status.
fn copy_tag(copy: &CopyRow) -> String {
    format!("{} · {}", printable(&copy.destination_name), copy.hold().map_or_else(|| lower_first(&printable(&copy.tag)), Into::into))
}

fn grouped_tag(row: &Row) -> String {
    let mut needy = row.copies.iter().filter(|c| c.needs_attention);
    match needy.next() {
        Some(first) => match needy.count() {
            0 => copy_tag(first),
            others => format!("{} destinations need attention", others + 1),
        },
        None => {
            if let Some(first) = row.copies.iter().find(|c| !c.actions.is_empty()) {
                return copy_tag(first);
            }
            let off: Vec<_> = row.copies.iter().filter(|c| c.tag == board::DESTINATION_OFF_TAG).map(|c| printable(&c.destination_name)).collect();
            // When every copy is in a destination that is off, none of them is kept up to date.
            let lead = if off.len() == row.copies.len() { "" } else { "Up to date; " };
            match off.as_slice() {
                [] => format!("All {} up to date", row.copies.len()),
                [one] => format!("{lead}{one} is off for this source"),
                many => format!("{lead}{} destinations are off for this source", many.len()),
            }
        }
    }
}

fn grouped_skill_card(o: &mut Out, row: &Row, key: String, selected: Option<&str>, base: i32, [x, mut y, w]: [i32; 3]) -> i32 {
    let Some(copy) = copy_target(row, selected) else { return y };
    for c in &row.copies {
        let (mark, ink) = match row_level_for_copy(c) {
            Level::Ok => (glyph::OK, Role::Ok),
            Level::Attention => (glyph::WARN, Role::Warn),
            Level::Error => (glyph::ERR, Role::Err),
        };
        let text = c.line();
        let h = (o.fit)(&text, Font::Body, (w - 28).max(1)).1.max(20);
        o.glyph([x, y, 16, 20], mark, 14, ink);
        o.text([x + 28, y, w - 28, h], text, Font::Body, if c.needs_attention { ink } else { Role::Text2 }, WRAP);
        y += h + 6;
    }
    let choices: Vec<_> = row
        .copies
        .iter()
        .filter(|c| repairable(c))
        .map(|c| CopyChoice {
            label: format!("{} copy", printable(&c.destination_name)),
            destination_id: c.destination_id.clone(),
            lane: c.lane.clone(),
            witness: c.witness.clone(),
        })
        .collect();
    if choices.len() > 1 {
        let selected = choices.iter().position(|c| c.destination_id == copy.destination_id).expect("the chosen copy is one of the choices");
        let text = two_lines(COPY_TO_REPAIR, &choices[selected].label);
        // A label above the chooser, apart from it: page controls do not clip each other.
        o.text([x, y, w, 16], COPY_TO_REPAIR, Font::Caption, Role::Text2, ONE_LINE);
        o.item(base + id::COPY_PART, [x, y + 20, COMBO_W.min(w), 32], text, Look::CopyCombo { row_key: key, choices, selected }, true);
        y += 20 + 38;
    }
    if !copy.can_compare && copy.actions.is_empty() {
        return y;
    }
    let name = printable(&copy.destination_name);
    let about = if copy.text != copy.tag { printable_lines(&copy.text) + "\n" } else { "".into() };
    let scope = format!("{about}These choices affect only the {name} copy of {}.", printable(&row.name));
    let h = (o.fit)(&scope, Font::Caption, w.max(1)).1.max(16);
    o.text([x, y, w, h], scope, Font::Caption, Role::Text2, WRAP);
    let named = (copy.destination_id != crate::destination::COPILOT).then_some(&*name);
    skill_card(o, &copy.actions[..copy.actions.len().min(4)], copy.can_compare, named, base, [x, y + h + 8, w])
}

const COPY_TO_REPAIR: &str = "Copy to repair";

fn row_level_for_copy(copy: &CopyRow) -> Level {
    if copy.needs_attention { copy.level.max(Level::Attention) } else { Level::Ok }
}

/// A choice's label, naming the copy it affects when that is not Copilot's.
fn action_label(action: Action, destination: Option<&str>) -> Cow<'static, str> {
    match (action, destination) {
        (Action::KeepMine, Some(name)) => Cow::Owned(format!("Keep {name} copy")),
        (Action::Overwrite, Some(name)) => Cow::Owned(format!("Use GitHub for {name}")),
        _ => Cow::Borrowed(action.label()),
    }
}

/// An open card contains just the comparison and repair choices. Returns the bottom.
fn skill_card(o: &mut Out, actions: &[Action], can_compare: bool, destination: Option<&str>, base: i32, [x, y, w]: [i32; 3]) -> i32 {
    let mut choices = Vec::new();
    if can_compare {
        let kind = if actions.contains(&Action::Overwrite) { Kind::Accent } else { Kind::Standard };
        choices.push(btn(base + 2, "Show changes", kind, Some(glyph::FILE)));
    }
    for (k, action) in actions.iter().enumerate() {
        choices.push(btn(base + 4 + k as i32, &action_label(*action, destination), Kind::Standard, action_glyph(*action)));
    }
    o.flow(x, y, x + w, 28, choices)
}

pub struct SettingsPage<'a> {
    pub default: Interval,
    pub skills_dir: &'a str,
    pub token_saved: bool,
    /// Whether Windows starts this copy when the user signs in, or why that can't be told.
    pub startup: Result<&'a Startup, &'a str>,
    pub running_version: &'a str,
    pub app_update: UpdatePrefs,
    pub app_update_status: &'a str,
    pub global: &'a GlobalSettings,
}

pub const APP_INTERVALS: &[(&str, UpdateInterval)] =
    &[("Daily", UpdateInterval::Daily), ("Every 7 days", UpdateInterval::Weekly), ("Every 30 days", UpdateInterval::Monthly)];
pub const APP_TIMINGS: &[(&str, UpdateTiming)] = &[("Immediate", UpdateTiming::Immediate), ("On Quit", UpdateTiming::OnQuit)];

pub fn selection<T: Copy>(choices: &[(&str, T)], text: &str) -> Option<T> {
    choices.iter().find(|(label, _)| *label == text).map(|&(_, value)| value)
}

enum Ctl {
    Button(Btn),
    Combo {
        id: i32,
        items: Vec<String>,
        shown: String,
    },
    /// An on/off switch; `text` is what it is for.
    Toggle {
        id: i32,
        text: String,
        on: bool,
        enabled: bool,
    },
}

fn app_combo<T: PartialEq>(id: i32, purpose: &str, choices: &[(&str, T)], current: T) -> Ctl {
    let shown = choices.iter().find(|(_, value)| *value == current).expect("all app update preferences have a choice").0;
    Ctl::Combo { id, items: choices.iter().map(|(label, _)| (*label).to_string()).collect(), shown: two_lines(purpose, shown) }
}

enum Desc {
    Text(i32, String),
    Path(i32, String),
}

/// One setting: an icon, what it is, and its controls at the right, or under it when the window is narrow.
#[allow(clippy::too_many_arguments)]
fn setting(o: &mut Out, x: i32, y: i32, cw: i32, mark: char, title: &str, desc: Desc, ctls: Vec<Ctl>) -> i32 {
    let widths: Vec<i32> = ctls
        .iter()
        .map(|c| match c {
            Ctl::Button(b) => o.button_width(&b.text, b.glyph),
            Ctl::Combo { .. } => COMBO_W,
            Ctl::Toggle { .. } => TOGGLE_W,
        })
        .collect();
    let all = widths.iter().sum::<i32>() + 8 * (widths.len() as i32 - 1).max(0);
    let tx = x + 52;
    let beside = cw - 52 - 16 - if all > 0 { all + 16 } else { 0 };
    let stacked = all > 0 && beside < 160;
    let tw = if stacked { cw - 52 - 16 } else { beside };
    let desc_h = match &desc {
        Desc::Text(_, text) => (o.fit)(text, Font::Caption, tw.max(1)).1.max(16),
        Desc::Path(..) => 18,
    };
    let text_h = 20 + desc_h;
    let h = if stacked { 12 + text_h + 10 + 32 + 12 } else { (text_h + 24).max(CARD_ROW_H) };
    let ty = if stacked { y + 12 } else { y + (h - text_h) / 2 };
    let deco_at = o.s.decos.len();
    o.glyph([x + 16, ty, 20, 20], mark, 16, Role::Text);
    o.text([tx, ty, tw, 20], title, Font::Body, Role::Text, ONE_LINE);
    match desc {
        Desc::Text(n, text) => {
            o.para(n, [tx, ty + 20, tw], text, Font::Caption, Role::Text2);
        }
        Desc::Path(n, path) => {
            let flags = DT_SINGLELINE | DT_VCENTER | DT_PATH_ELLIPSIS;
            o.item(n, [tx, ty + 20, tw, 18], path, Look::Text { font: Font::Mono, ink: Role::Text2, flags }, true);
        }
    }
    let (mut cx, cy) = if stacked { (tx, y + 12 + text_h + 10) } else { (x + cw - 16 - all, y + (h - 32) / 2) };
    for (ctl, w) in ctls.into_iter().zip(widths) {
        match ctl {
            Ctl::Button(b) => {
                o.button(b, cx, cy, 32);
            }
            Ctl::Combo { id, items, shown } => o.item(id, [cx, cy, w, 32], shown, Look::Combo { items }, true),
            Ctl::Toggle { id, text, on, enabled } => o.item(id, [cx, cy, w, 32], text, Look::Toggle { on }, enabled),
        }
        cx += w + 8;
    }
    o.card(deco_at, [x, y, cw, h]);
    y + h
}

pub fn token_text(saved: bool) -> &'static str {
    if saved {
        "Used automatically when a repository can’t be read without it, or when GitHub limits app update checks. \
         Your token is saved in Windows Credential Manager on this PC."
    } else {
        "Used automatically when a repository can’t be read without it, or when GitHub limits app update checks. \
         No token is saved, so your GitHub CLI sign-in is used if you have one."
    }
}

#[cfg(test)]
pub fn settings_page(p: &SettingsPage, w: i32, fit: Fit) -> Surface {
    settings_page_with_destinations(p, &[], w, fit)
}

pub fn settings_page_with_destinations(p: &SettingsPage, catalogue: &[DestinationInfo], w: i32, fit: Fit) -> Surface {
    let mut o = Out::new(fit);
    let (x, cw) = (PAD_X, w - 2 * PAD_X);
    let mut y = o.head(w, "Settings", "Changes are saved as soon as you make them.");
    let (items, shown) = every_choices(Some(p.default), None);
    let every = Ctl::Combo { id: id::DEFAULT_EVERY, items, shown: two_lines(SYNC_EVERY, &shown) };
    let desc = Desc::Text(0, "Used by every source set to Default".to_string());
    y = setting(&mut o, x, y, cw, glyph::TIMER, SYNC_EVERY, desc, vec![every]) + GAP;
    y = sources_settings(&mut o, p.global, catalogue, x, y, cw);
    let (on, enabled, note) = match p.startup {
        Ok(state) => (state.is_on(), state.can_change(), state.note(Via::Window)),
        Err(e) => (false, false, format!("Whether Windows starts it can’t be read: {e}")),
    };
    let switch = Ctl::Toggle { id: id::STARTUP, text: "Start with Windows".to_string(), on, enabled };
    y = setting(&mut o, x, y, cw, glyph::POWER, "Start with Windows", Desc::Text(id::STARTUP_TEXT, note), vec![switch]) + GAP;
    let open = |n| Ctl::Button(btn(n, "Open", Kind::Standard, Some(glyph::OPEN)));
    let desc = Desc::Path(id::SKILLS_DIR, printable(p.skills_dir).into_owned());
    y = setting(&mut o, x, y, cw, glyph::FOLDER, "Skills folder", desc, vec![open(id::OPEN_SKILLS)]) + GAP;
    let desc = Desc::Text(0, "Copies the app set aside instead of deleting them. The app never deletes them.".to_string());
    y = setting(&mut o, x, y, cw, glyph::HISTORY, "Backups", desc, vec![open(id::OPEN_BACKUPS)]) + GAP;
    let mut tokens = vec![Ctl::Button(btn(id::SIGN_IN_SETTINGS, "Sign in…", Kind::Standard, None))];
    if p.token_saved {
        tokens.push(Ctl::Button(btn(id::DELETE_TOKEN, "Delete token", Kind::Standard, None)));
    }
    let desc = Desc::Text(id::TOKEN_TEXT, token_text(p.token_saved).to_string());
    y = setting(&mut o, x, y, cw, glyph::KEY, "GitHub sign-in for private repositories", desc, tokens) + GAP;
    let about = format!("Tiny Skill Sync {} is running in the notification area. tss.exe is the command line.", p.running_version);
    y = setting(&mut o, x, y, cw, glyph::INFO, "About", Desc::Text(0, about), Vec::new()) + GAP;
    y = app_updates(&mut o, p, x, y, cw);
    o.done(y + 16)
}

/// What each type is, in Settings.
fn kind_text(kind: SourceKind) -> &'static str {
    match kind {
        SourceKind::Skills => "Folders with a SKILL.md, copied to your skills folder.",
        SourceKind::Agents => "Custom agents (.agent.md files), copied to your agents folder.",
        SourceKind::Instructions => "Instructions (.instructions.md files), copied to your instructions folder.",
        SourceKind::Plugins => "Copilot plugins, installed with GitHub Copilot CLI after you approve them.",
    }
}

/// The ignored folders as Settings lists them.
pub fn ignored_text(names: &[String]) -> String {
    if names.is_empty() {
        "No folder is skipped. Every folder in a source is searched.".to_string()
    } else {
        format!("Folders with these names are skipped in every source: {}.", printable(&names.join(", ")))
    }
}

/// What every source syncs unless it says otherwise: the four types, repository-specific items and ignored folders.
fn sources_settings(o: &mut Out, g: &GlobalSettings, catalogue: &[DestinationInfo], x: i32, mut y: i32, cw: i32) -> i32 {
    o.label(id::SOURCES_HEADING, [x, y, cw, 28], "Sources", Font::Title, Role::Text);
    y += 28 + 8;
    for (i, kind) in KINDS.into_iter().enumerate() {
        let text = format!("Sync {} by default", kind.nouns().1);
        let switch = Ctl::Toggle { id: id::GLOBAL_TYPE + i as i32, text: text.clone(), on: g.types.enabled(kind), enabled: true };
        let desc = Desc::Text(0, format!("{} A source can turn this on or off for itself.", kind_text(kind)));
        y = setting(o, x, y, cw, kind_glyph(kind), &text, desc, vec![switch]) + GAP;
    }
    if !catalogue.is_empty() {
        y = destinations::settings_list(o, catalogue, [x, y, cw]) + GAP;
    }
    let title = "Include repo-specific skills and agents";
    let switch = Ctl::Toggle { id: id::GLOBAL_REPO_ITEMS, text: title.to_string(), on: g.include_repo_items, enabled: true };
    let desc =
        "Also sync skills and agents kept for one repository's own tools, in its .github, .agents, .claude, .copilot, .codex, .cursor and .gemini folders.";
    y = setting(o, x, y, cw, glyph::FOLDER, title, Desc::Text(0, desc.to_string()), vec![switch]) + GAP;
    let edit = Ctl::Button(btn(id::IGNORED_EDIT, "Edit…", Kind::Standard, None));
    let desc = Desc::Text(id::IGNORED_TEXT, ignored_text(&g.ignore_folders));
    setting(o, x, y, cw, glyph::FILE, "Ignored folders", desc, vec![edit]) + GAP
}

fn app_updates(o: &mut Out, p: &SettingsPage, x: i32, mut y: i32, cw: i32) -> i32 {
    o.label(id::APP_HEADING, [x, y, cw, 28], "App updates", Font::Title, Role::Text);
    y = app_report(o, p, x, y + 28 + 8, cw) + GAP;
    let auto = Ctl::Toggle { id: id::APP_AUTO, text: "Automatic app updates".into(), on: p.app_update.enabled, enabled: true };
    let desc = "Let the tray check for and install new versions. Even when off, Check only looks without installing, and Install now installs at once and restarts the tray.";
    y = setting(o, x, y, cw, glyph::REFRESH, "Automatic app updates", Desc::Text(0, desc.into()), vec![auto]) + GAP;
    let purpose = "App update check interval";
    let every = app_combo(id::APP_EVERY, purpose, APP_INTERVALS, p.app_update.interval);
    let desc = Desc::Text(0, "How often the tray checks for an app release when automatic updates are on. Skill checks have their own schedule.".into());
    y = setting(o, x, y, cw, glyph::TIMER, purpose, desc, vec![every]) + GAP;
    let purpose = "When to install app updates";
    let when = app_combo(id::APP_WHEN, purpose, APP_TIMINGS, p.app_update.timing);
    let timing = match p.app_update.timing {
        UpdateTiming::Immediate => {
            "Install as soon as an update is found, then restart the tray into it. If the tray cannot restart, it keeps running its current build and says why."
        }
        UpdateTiming::OnQuit => {
            "Install a pending update when you choose Quit from the tray menu, not when you close this window. The tray stays closed: open it again yourself to use the update."
        }
    };
    setting(o, x, y, cw, glyph::POWER, purpose, Desc::Text(id::APP_TIMING_TEXT, timing.into()), vec![when])
}

fn app_report(o: &mut Out, p: &SettingsPage, x: i32, top: i32, cw: i32) -> i32 {
    let (mark, tx, width) = (o.s.decos.len(), x + 16, (cw - 32).max(1));
    let status = format!("Running tray build: {}.\n{}", p.running_version, printable_lines(p.app_update_status));
    let status = wrap_report(status, width, Font::Caption, o.fit);
    let mut y = top + 12;
    y += o.para(id::APP_STATUS, [tx, y, width], status, Font::Caption, Role::Text) + 8;
    let help = "The last result describes a past check or install. An offered release may differ from the version on disk. Only a pending update is ready to install on Quit.";
    y += o.para(id::APP_STATUS_HELP, [tx, y, width], help, Font::Caption, Role::Text2) + 10;
    let buttons = vec![btn(id::APP_CHECK, "Check only", Kind::Standard, None), btn(id::APP_INSTALL, "Install now", Kind::Standard, None)];
    y = o.flow(tx, y, tx + width, 32, buttons) + 12;
    o.card(mark, [x, top, cw, y - top]);
    y
}

/// DrawText with word wrapping can ask for more width than the card if, for example, an error names a long path.
/// Only break such words; keep the worker's line breaks and every character of its message.
pub(super) fn wrap_report(text: String, width: i32, font: Font, fit: Fit) -> String {
    if fit(&text, font, width).0 <= width {
        return text;
    }
    fn push_word(out: &mut String, word: &str, width: i32, font: Font, fit: Fit) {
        match word.char_indices().nth(word.chars().count() / 2) {
            Some((cut, _)) if cut > 0 && fit(word, font, 0).0 > width => {
                push_word(out, &word[..cut], width, font, fit);
                out.push('\n');
                push_word(out, &word[cut..], width, font, fit);
            }
            _ => out.push_str(word),
        }
    }
    let mut out = String::with_capacity(text.len());
    for part in text.split_inclusive(char::is_whitespace) {
        let word = part.trim_end_matches(char::is_whitespace);
        push_word(&mut out, word, width, font, fit);
        out.push_str(&part[word.len()..]);
    }
    out
}

/// One entry of the Activity page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Note {
    pub glyph: char,
    pub ink: Role,
    pub at: Option<UnixSecs>,
    pub text: String,
}

/// What the Activity page lists: a problem first, then the newest message first. Text that came from a repository is
/// escaped (see `printable_lines`), so a skill or file name cannot reorder or hide what is shown.
pub fn activity_of(board: &Board) -> Vec<Note> {
    let mut notes = Vec::new();
    for problem in board.problem().into_iter().chain(board.failure()) {
        notes.push(Note { glyph: glyph::ERROR_BADGE, ink: Role::Err, at: None, text: sentence(&printable(problem)) });
    }
    if !board.orphans().is_empty() {
        let text = format!(
            "Items recorded for sources that are no longer in the settings are left alone: {}. To stop tracking them, run: tss remove ID",
            printable(&board.orphans().join(", "))
        );
        notes.push(Note { glyph: glyph::INFO, ink: Role::Text2, at: None, text });
    }
    let messages: Vec<_> = board.messages().collect();
    for message in messages.iter().rev() {
        let (glyph, ink) = match message.level {
            Level::Ok => (glyph::OK, Role::Ok),
            Level::Attention => (glyph::WARN, Role::Warn),
            Level::Error => (glyph::ERR, Role::Err),
        };
        notes.push(Note { glyph, ink, at: Some(message.at), text: printable_lines(&message.text).into_owned() });
    }
    notes
}

/// `when` writes a time the way the user reads it.
pub fn activity_page(notes: &[Note], when: &dyn Fn(UnixSecs) -> String, w: i32, fit: Fit) -> Surface {
    let mut o = Out::new(fit);
    let (x, cw) = (PAD_X, w - 2 * PAD_X);
    let mut y = o.head(w, "Activity", "What the app did recently, newest first.");
    let (mark, top) = (o.s.decos.len(), y);
    if notes.is_empty() {
        y += 10 + o.para(id::EMPTY, [x + 16, y + 10, cw - 32], "Nothing to show yet.", Font::Body, Role::Text2) + 10;
    }
    for (k, note) in notes.iter().enumerate() {
        if k > 0 {
            o.fill([x + 1, y, cw - 2, 1], 0, Role::Divider, Role::None);
        }
        let time = note.at.map(when).unwrap_or_default();
        let time_w = if time.is_empty() { 0 } else { o.width(&time, Font::Caption) + 2 };
        let tw = cw - 48 - 16 - if time_w > 0 { time_w + 14 } else { 0 };
        o.glyph([x + 16, y + 10, 18, 20], note.glyph, 14, note.ink);
        let h = o.para(id::NOTE + k as i32, [x + 48, y + 10, tw], &note.text, Font::Body, Role::Text);
        if time_w > 0 {
            o.text([x + cw - 16 - time_w, y + 10, time_w, 20], time, Font::Caption, Role::Text2, ONE_LINE | DT_RIGHT);
        }
        y += 10 + h + 10;
    }
    o.card(mark, [x, top, cw, y - top]);
    o.done(y + 16)
}

/// The displayed list width is bounded, but the caller retains the preferred width.
pub fn list_width(window_w: i32, preferred: i32) -> i32 {
    preferred.clamp(MIN_LIST_W, (window_w.saturating_sub(SPLITTER_W + MIN_PAGE_W)).max(MIN_LIST_W))
}

#[derive(Clone, Copy)]
pub enum SplitKey {
    Left,
    Right,
    Home,
    End,
}

pub fn width_after_key(window_w: i32, preferred: i32, key: SplitKey, shift: bool) -> i32 {
    let shown = list_width(window_w, preferred);
    let step = if shift { 32 } else { 8 };
    let wanted = match key {
        SplitKey::Left => shown - step,
        SplitKey::Right => shown + step,
        SplitKey::Home => MIN_LIST_W,
        SplitKey::End => i32::MAX,
    };
    list_width(window_w, wanted)
}

pub struct SplitLayout {
    pub list: Rect,
    pub splitter: Rect,
    pub page: Rect,
}

/// The same partition is used below either header, with a strip of its own for the splitter.
pub fn split_layout(w: i32, top: i32, height: i32, preferred: i32) -> SplitLayout {
    let list = list_width(w, preferred);
    let strip = (w - list).clamp(0, SPLITTER_W);
    let right = list + strip;
    SplitLayout { list: [0, top, list, height], splitter: [list, top, strip, height], page: [right, top, (w - right).max(0), height] }
}

pub fn splitter(w: i32, h: i32) -> Surface {
    // The strip is fixed, not a scrolling surface.
    let item = Item { id: id::SPLITTER, at: [0, 0, w, h], text: "Resize list".into(), look: Look::Splitter, enabled: true };
    Surface { items: vec![item], ..Surface::default() }
}

/// The sky, the hills in front of it and the line under the band.
pub fn band(w: i32) -> [Deco; 3] {
    [
        Deco::Fill { at: [0, 0, w, HERO_H], radius: 0, fill: Role::Band, border: Role::None },
        Deco::BandPrint { at: [0, 0, w, HERO_H], art: BandArt::Hills },
        Deco::Fill { at: [0, HERO_H - 1, w, 1], radius: 0, fill: Role::BandEdge, border: Role::None },
    ]
}

const LAYER_RADIUS: i32 = 8;

/// The raised layer to the right of the splitter, then the band. The layer starts under the band, so the band hides
/// its rounded top corner and its top border.
pub fn backdrop(page_x: i32, w: i32, h: i32) -> Vec<Deco> {
    let top = HERO_H - 2 * LAYER_RADIUS;
    let layer = Deco::Fill { at: [page_x, top, w - page_x + 20, h - top + 20], radius: LAYER_RADIUS, fill: Role::Layer, border: Role::LayerBorder };
    let mut out = vec![layer];
    out.extend(band(w));
    out
}

/// The diff header and the list and comparison below it, each with a card that starts in the header.
pub struct DiffLayout {
    pub head: Rect,
    pub files_card: Rect,
    pub code_card: Rect,
    pub split: SplitLayout,
}

const DIFF_TOP: i32 = HERO_H + 12;
const CARD_HEAD: i32 = 41;

pub fn diff_layout(w: i32, h: i32, preferred: i32) -> DiffLayout {
    let top = DIFF_TOP + CARD_HEAD;
    let body = (h - top - 17).max(0);
    let split = split_layout(w, top, body, preferred);
    let card = |[x, _, width, _]: Rect| [x, DIFF_TOP, width, CARD_HEAD + body + 1];
    DiffLayout { head: [0, 0, w, top], files_card: card(split.list), code_card: card(split.page), split }
}

pub fn diff_backdrop(l: &DiffLayout, w: i32, h: i32) -> Vec<Deco> {
    let mut out = vec![Deco::Fill { at: [-20, 0, w + 40, h + 20], radius: 0, fill: Role::Layer, border: Role::None }];
    out.extend(band(w));
    for card in [l.files_card, l.code_card] {
        out.push(Deco::Fill { at: card, radius: 6, fill: Role::Card, border: Role::CardBorder });
        out.push(Deco::Fill { at: [card[0] + 1, DIFF_TOP + CARD_HEAD - 1, card[2] - 2, 1], radius: 0, fill: Role::Divider, border: Role::None });
    }
    out
}

/// What "Show changes" or "Preview" found, or that it is still looking.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Report {
    Loading,
    Failed(String),
    Ready(DiffReport),
}

/// The diff view of one skill, which also shows a Preview: the files GitHub put there, whole, as they are on this PC.
#[derive(Clone, Debug, PartialEq)]
pub struct DiffView {
    pub source: RepoConfig,
    pub skill: String,
    /// The displayed destination name for a grouped copy, or None for the legacy comparison.
    pub destination_name: Option<String>,
    /// The copy this compares: its choices act on that copy alone.
    pub copy: crate::app::CopyRef,
    /// A Preview rather than a comparison: no choices, no legend, and one column of line numbers.
    pub preview: bool,
    /// The skill's choices when it was opened.
    pub actions: Vec<Action>,
    pub report: Report,
    /// The file shown.
    pub file: usize,
    /// The folded runs of lines the user opened, by row.
    pub gaps: Vec<usize>,
}

impl DiffView {
    pub fn files(&self) -> &[FileChange] {
        match &self.report {
            Report::Ready(report) => &report.files,
            _ => &[],
        }
    }

    fn shown(&self) -> Option<&FileChange> {
        self.files().get(self.file)
    }

    /// The mark, its colour and the second line of a file in the list.
    pub fn summary(&self, change: &FileChange) -> (char, Role, String) {
        if !self.preview {
            return if change.presence == Presence::OnlyHere { (glyph::REMOVE, Role::Err, self.only_here().into_owned()) } else { file_summary(change) };
        }
        match &change.body {
            Body::Text(t) if t.new.is_empty() => (glyph::FILE, Role::Text2, "Empty".to_string()),
            Body::Text(t) if t.new.len() == 1 => (glyph::FILE, Role::Text2, "1 line".to_string()),
            Body::Text(t) => (glyph::FILE, Role::Text2, format!("{} lines", t.new.len())),
            Body::NotText => (glyph::BINARY, Role::Text2, "Not text".to_string()),
            Body::Hidden(_) => (glyph::INFO, Role::Text2, "Not shown".to_string()),
        }
    }

    fn only_here(&self) -> Cow<'static, str> {
        self.destination_name.as_deref().map_or(Cow::Borrowed("Only on this PC"), |name| Cow::Owned(format!("Only in {}", printable(name))))
    }

    fn reading(&self) -> &'static str {
        if self.preview { "Reading the files…" } else { "Reading both copies…" }
    }
}

/// The sentence under the skill's name.
pub fn diff_sub(v: &DiffView) -> String {
    if let (Some(name), Report::Loading, false) = (&v.destination_name, &v.report, v.preview) {
        return format!("Reading the {} copy and GitHub's version…", printable(name));
    }
    if let (Some(name), Report::Ready(r)) = (&v.destination_name, &v.report) {
        let name = printable(name);
        return if v.preview {
            if v.source.kind == SourceKind::Skills {
                format!("The files GitHub put in the {name} copy. Files you added are not shown.")
            } else {
                format!("The installed file in {name}. Nothing is changed.")
            }
        } else if r.files.is_empty() {
            format!("Your {name} copy is the same as GitHub.")
        } else if !r.here {
            format!("The {name} copy is missing, so every file shows as only on GitHub.")
        } else if !r.on_github {
            format!("GitHub no longer lists it, so every file shows as only in {name}.")
        } else {
            format!("Comparing GitHub with your {name} copy. Nothing changes until you choose.")
        };
    }
    match &v.report {
        Report::Loading => v.reading().to_string(),
        Report::Failed(why) => sentence(&printable(why)),
        Report::Ready(_) if v.preview && v.source.kind != SourceKind::Skills => "The installed file, as it is on this PC. Nothing is changed.".to_string(),
        Report::Ready(_) if v.preview => "The files GitHub put in this skill, as they are on this PC. Files you added are not shown.".to_string(),
        Report::Ready(r) if r.files.is_empty() => "The copy on this PC is the same as GitHub.".to_string(),
        Report::Ready(r) if !r.here && v.source.kind != SourceKind::Skills => "The file is missing on this PC.".to_string(),
        Report::Ready(r) if !r.here => "Its folder is not on this PC, so every file shows as only on GitHub.".to_string(),
        Report::Ready(r) if !r.on_github => "GitHub no longer lists it, so every file shows as only on this PC.".to_string(),
        Report::Ready(_) => "How the copy on this PC would change to match GitHub. Nothing changes until you choose.".to_string(),
    }
}

/// The header: Back, which skill, its choices, and the headers of the two cards.
pub fn diff_head(v: &DiffView, l: &DiffLayout, fit: Fit) -> Surface {
    let w = l.head[2];
    let mut o = Out::new(fit);
    // From the right: the first choice, which takes GitHub's version, ends the row. A Preview changes nothing, so it
    // offers none.
    let actions: &[Action] = if !v.preview && matches!(v.report, Report::Ready(_)) { &v.actions } else { &[] };
    let mut right = w - 20;
    let destination = v.destination_name.as_deref().map(printable);
    let label_limit = if destination.is_some() {
        let n = actions.iter().filter(|&&a| a != Action::RemoveThem).count().max(1) as i32;
        (right - 56 - 120 - 8 * (n - 1)) / n
    } else {
        i32::MAX
    };
    let mut choices = Vec::new();
    for (k, action) in actions.iter().enumerate() {
        if *action == Action::RemoveThem {
            continue;
        }
        let kind = if matches!(action, Action::Overwrite | Action::Restore) { Kind::BandAccent } else { Kind::Standard };
        let label = action_label(*action, destination.as_deref());
        let b = btn(id::DIFF_ACTION + k as i32, &label, kind, action_glyph(*action));
        let bw = o.button_width(&b.text, b.glyph).min(label_limit);
        if right - bw < 56 + 120 {
            break;
        }
        right -= bw;
        choices.push((b, right, bw));
        right -= 8;
    }
    let room = (right - 8 - 56).max(0);
    let sub = diff_sub(v);
    // The title and the sentence under it sit centred together beside the buttons. A sentence too long for that space
    // goes under the buttons instead, across the band, and the row above it moves up.
    let (row, top, sub_at) = if o.width(&sub, Font::Caption) <= room {
        let top = in_band(28 + 16);
        (in_band(32), top, [56, top + 28, room, 16])
    } else {
        let row = in_band(32 + 4 + 16);
        (row, row + 2, [56, row + 32 + 4, (w - 80).max(0), 16])
    };
    o.item(id::BACK, [12, row, 32, 32], "Back", Look::Button { kind: Kind::Icon, glyph: Some(glyph::BACK) }, true);
    for (b, x, bw) in choices {
        o.item(b.id, [x, row, bw, 32], b.text, Look::Button { kind: b.kind, glyph: b.glyph }, b.enabled);
    }
    let skill = printable(&v.skill);
    if let Some(name) = destination {
        let breadcrumbs = format!("{} › {skill} › {name}", v.source.kind.heading());
        o.label(id::TITLE, [56, top, room, 28], breadcrumbs, Font::Title, Role::BandText);
    } else {
        let repo = format!("{}: {} [{}]", v.source.kind.heading(), printable(&v.source.label()), printable(&v.source.id));
        let repo_w = (o.width(&repo, Font::Title) + 2).min(room / 2);
        o.text([56, top, repo_w, 28], repo, Font::Title, Role::BandCaption, ONE_LINE);
        o.glyph([56 + repo_w + 8, top, 12, 28], glyph::CHEVRON_RIGHT, 12, Role::BandCaption);
        let sx = 56 + repo_w + 28;
        let title_w = (right - 8 - sx).max(0);
        o.label(id::TITLE, [sx, top, title_w, 28], skill, Font::Title, Role::BandText);
    }
    o.label(id::SUB, sub_at, sub, Font::Caption, Role::BandCaption);
    let files = v.files();
    if !files.is_empty() {
        let count = match (v.preview, files.len()) {
            (true, 1) => "1 file".to_string(),
            (true, n) => format!("{n} files"),
            (false, 1) => "1 file is different".to_string(),
            (false, n) => format!("{n} files are different"),
        };
        o.text([l.files_card[0] + 12, DIFF_TOP, l.files_card[2] - 24, CARD_HEAD - 1], count, Font::Caption, Role::Text2, ONE_LINE);
    }
    if let Some(change) = v.shown() {
        let [cx, _, cw, _] = l.code_card;
        let mut lx = cx + cw - 14;
        if !v.preview && matches!(change.body, Body::Text(_)) {
            let only_here = v.only_here();
            for (sign, ink, text, bg) in [("+", Role::Ok, "Only on GitHub", Role::AddBg), ("−", Role::Err, only_here.as_ref(), Role::DelBg)] {
                let lw = 8 + 8 + 6 + o.width(text, Font::Caption) + 2 + 8;
                if lx - lw < cx + 14 {
                    break;
                }
                lx -= lw;
                o.fill([lx, DIFF_TOP + 9, lw, 22], 4, bg, Role::None);
                o.text([lx + 8, DIFF_TOP + 9, 8, 22], sign, Font::CaptionStrong, ink, ONE_LINE);
                o.text([lx + 22, DIFF_TOP + 9, lw - 30, 22], text, Font::Caption, Role::Text, ONE_LINE);
                lx -= 10;
            }
        }
        o.text([cx + 14, DIFF_TOP, (lx - cx - 14 - 8).max(0), CARD_HEAD - 1], printable(&change.path), Font::Strong, Role::Text, ONE_LINE);
    }
    o.done(DIFF_TOP + CARD_HEAD)
}

/// The mark, its colour and the second line of a file in the list of differences.
pub fn file_summary(change: &FileChange) -> (char, Role, String) {
    match (change.presence, &change.body) {
        (Presence::OnlyHere, _) => (glyph::REMOVE, Role::Err, "Only on this PC".to_string()),
        (Presence::OnlyOnGitHub, _) => (glyph::ADD, Role::Ok, "Only on GitHub".to_string()),
        (Presence::Both, Body::Text(t)) if t.only_invisible() => (glyph::EDIT, Role::Warn, "Only invisible changes".to_string()),
        (Presence::Both, Body::Text(t)) => (glyph::EDIT, Role::Warn, format!("Changed · {} added, {} removed", t.added, t.removed)),
        (Presence::Both, Body::NotText) => (glyph::BINARY, Role::Text2, "Different (not text)".to_string()),
        (Presence::Both, Body::Hidden(_)) => (glyph::INFO, Role::Text2, "Not shown".to_string()),
    }
}

/// The files that are different, or a Preview's files, in the left card.
pub fn diff_files(v: &DiffView, w: i32, fit: Fit) -> Surface {
    let mut o = Out::new(fit);
    let mut y = 0;
    for (i, change) in v.files().iter().enumerate() {
        let (mark, ink, sub) = v.summary(change);
        let look = Look::Nav { mark: Mark::Glyph(mark, ink), ink: Role::Text, selected: i == v.file };
        o.item(id::FILE + i as i32, [1, y, w - 2, 48], two_lines(&printable(&change.path), &sub), look, true);
        y += 48;
    }
    o.done(y + 4)
}

/// A line of a file as it is shown: tabs as four spaces, anything that could hide or reorder text written out, and
/// cut when it is longer than any window.
fn code_line(text: &str) -> String {
    let text = text.replace('\t', "    ");
    let text = printable(&text);
    match text.char_indices().nth(MAX_LINE_CHARS) {
        Some((at, _)) => format!("{}…", &text[..at]),
        None => text.into_owned(),
    }
}

/// The lines of the file shown, in the right card.
pub fn diff_code(v: &DiffView, w: i32, fit: Fit) -> Surface {
    let mut o = Out::new(fit);
    let message = |o: &mut Out, text: &str| 12 + o.para(id::EMPTY, [16, 12, (w - 32).max(1)], text, Font::Body, Role::Text2) + 12;
    let bottom = match (&v.report, v.shown()) {
        (Report::Loading, _) => message(&mut o, v.reading()),
        (Report::Ready(_), None) | (Report::Failed(_), _) => 0,
        // A Preview's file is whole, so it has no change to describe.
        (Report::Ready(_), Some(change)) if v.preview => match &change.body {
            Body::NotText => message(&mut o, "This file is not text, so it is not shown."),
            Body::Hidden(why) => message(&mut o, &format!("This file is not shown: {}.", printable(why))),
            Body::Text(t) if t.new.is_empty() => message(&mut o, "This file is empty."),
            Body::Text(t) => lines(&mut o, t, &[], w, true),
        },
        (Report::Ready(_), Some(change)) => match &change.body {
            Body::NotText => message(&mut o, "This file is not text, so only the fact that it is different is shown."),
            Body::Hidden(why) => message(&mut o, &format!("This file is not shown: {}.", printable(why))),
            Body::Text(t) if t.only_invisible() && change.presence != Presence::Both => message(&mut o, "This file is empty, or holds only blank lines."),
            Body::Text(t) if t.only_invisible() => message(
                &mut o,
                "Every line is the same. Only a mark that can't be seen at the start of the file (a byte order mark) is \
                 different. Line breaks and blank lines don't count.",
            ),
            Body::Text(t) => lines(&mut o, t, &v.gaps, w, false),
        },
    };
    o.done(bottom)
}

/// Draws the rows of `t`. `one` shows a single column of numbers, the line's own, and leaves room for no sign: a
/// Preview's lines are all the same.
fn lines(o: &mut Out, t: &TextDiff, open: &[usize], w: i32, one: bool) -> i32 {
    let most = t.old.len().max(t.new.len()).max(1);
    let gw = 38.max(o.width(&"0".repeat(most.to_string().len()), Font::Mono) + 16);
    let sx = if one { gw } else { 2 * gw };
    let tx = if one { sx + 8 } else { sx + 18 };
    let mut y = 4;
    let mut shown = 0;
    let line = |o: &mut Out, y: i32, old: Option<usize>, new: Option<usize>| {
        let (sign, ink, text, bg, gut) = match (old, new) {
            (Some(n), None) => ("−", Role::Err, t.old.get(n.wrapping_sub(1)), Role::DelBg, Role::DelGut),
            (None, Some(n)) => ("+", Role::Ok, t.new.get(n.wrapping_sub(1)), Role::AddBg, Role::AddGut),
            (Some(_), Some(n)) => ("", Role::Text2, t.new.get(n.wrapping_sub(1)), Role::None, Role::None),
            (None, None) => return,
        };
        let Some(text) = text else { return };
        if bg != Role::None {
            o.fill([0, y, w, LINE_H], 0, bg, Role::None);
            o.fill([0, y, sx, LINE_H], 0, gut, Role::None);
        }
        let numbers = if one { [new, None] } else { [old, new] };
        for (k, number) in numbers.into_iter().enumerate() {
            if let Some(n) = number {
                o.text([k as i32 * gw, y, gw - 8, LINE_H], n.to_string(), Font::Mono, Role::Text3, ONE_LINE | DT_RIGHT);
            }
        }
        if !sign.is_empty() {
            o.text([sx, y, 18, LINE_H], sign, Font::Mono, ink, ONE_LINE | DT_CENTER);
        }
        o.text([tx, y, (w - tx - 8).max(0), LINE_H], code_line(text), Font::Mono, Role::Text, ONE_LINE);
    };
    for (r, row) in t.rows.iter().enumerate() {
        if shown >= MAX_LINES {
            break;
        }
        match *row {
            Line::Same { old, new } => line(o, y, Some(old), Some(new)),
            Line::Removed { old } => line(o, y, Some(old), None),
            Line::Added { new } => line(o, y, None, Some(new)),
            Line::Folded { old, new, count } if open.contains(&r) => {
                for (old, new) in t.folded(old, new, count).take(MAX_LINES - shown) {
                    line(o, y, Some(old), Some(new));
                    y += LINE_H;
                    shown += 1;
                }
                continue;
            }
            Line::Folded { count, .. } => {
                o.fill([0, y, w, LINE_H], 0, Role::GapBg, Role::None);
                let text = if count == 1 { "1 line is the same".to_string() } else { format!("{count} lines are the same") };
                let bw = o.width(&text, Font::Caption) + 2 + 12 + 8 + 16;
                let look = Look::Button { kind: Kind::Link, glyph: Some(glyph::CHEVRON_DOWN) };
                o.item(id::GAP + r as i32, [tx - 8, y, bw, LINE_H], text, look, true);
            }
        }
        y += LINE_H;
        shown += 1;
    }
    if shown >= MAX_LINES {
        y += 8 + o.para(id::EMPTY, [tx, y + 8, (w - tx - 16).max(1)], "The rest of this file is not shown.", Font::Body, Role::Text2) + 8;
    }
    y + 4
}

/// The controls of a question. OK and Cancel have the ids Enter and Escape send (`IDOK`, `IDCANCEL`).
pub mod ask_id {
    pub const OK: i32 = 1;
    pub const CANCEL: i32 = 2;
    pub const EDIT: i32 = 10;
    pub const HEADING: i32 = 11;
    pub const TEXT: i32 = 12;
    pub const LABEL: i32 = 13;
    pub const HINT: i32 = 14;
    pub const COMBO_LABEL: i32 = 15;
    pub const COMBO: i32 = 16;
    pub const NOTE: i32 = 17;
    /// One each, from here.
    pub const CHOICE: i32 = 20;
}

/// Wizard controls occupy 500 through 524, inclusive. The native edits are also in this range.
pub mod wizard_id {
    use super::Way;

    pub const STEP: i32 = 500;
    pub const HEADING: i32 = 501;
    pub const TEXT: i32 = 502;
    pub const WAYS_LABEL: i32 = 503;
    pub const CHECK_AGAIN: i32 = 504;
    pub const WAY_GH: i32 = 505;
    pub const WAY_GIT: i32 = 506;
    pub const WAY_ENV: i32 = 507;
    pub const WAY_PASTE: i32 = 508;
    pub const ENV_CAPTION: i32 = 509;
    pub const ENV_LINK: i32 = 510;
    pub const CAPTION: i32 = 511;
    pub const CODE: i32 = 512;
    pub const TOKEN_LINK: i32 = 513;
    pub const TOKEN_LINK_CAPTION: i32 = 514;
    pub const TOKEN_REPOSITORY: i32 = 515;
    pub const TOKEN_PASTE: i32 = 516;
    pub const FIELD_LABEL: i32 = 517;
    pub const NAME: i32 = 518;
    pub const TOKEN: i32 = 519;
    pub const STATUS: i32 = 520;
    pub const NOTE: i32 = 521;
    pub const PRIMARY: i32 = 522;
    pub const BACK: i32 = 523;
    pub const CANCEL: i32 = 524;

    pub(super) const ROWS: [(Way, i32); 4] = [(Way::GitHubCli, WAY_GH), (Way::Git, WAY_GIT), (Way::Environment, WAY_ENV), (Way::Paste, WAY_PASTE)];

    /// What a click on one of the four rows means. The renderer does not choose a way for the caller.
    pub fn way(id: i32) -> Option<Way> {
        ROWS.iter().find_map(|&(way, row)| (row == id).then_some(way))
    }
}

/// The width of a question, in DIPs.
pub const ASK_W: i32 = 468;
const FOOT_H: i32 = 72;

/// The line under a text box.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Hint {
    Plain(String),
    /// What the text was read as.
    Ok(String),
    /// What is wrong with it.
    Err(String),
}

/// A question: a heading, some text, and optionally a text box, a list, choices and a note.
///
/// For the sign-in wizard, set `heading`, `text`, and optional `note` (glyph and caption; usually `LOCK` or `INFO`).
/// Pass the typed page to [`Self::wizard`] and give its surface to [`super::control::set`]. The other fields are for
/// ordinary questions, except `ok` (the details page's primary label) and `focused` (whether its native edit has focus).
///
/// - [`WizardPage::Ways`]: four `WizardRadio`s in `Way` order, and a separate selected way. `enabled` controls both
///   the dim look and keyboard/click access; leave the environment row enabled but unselected if its variable is unset.
///   `CHECK_AGAIN` is an accent link, `way(id)` identifies a row, and `PRIMARY` is Next. `CANCEL` says Not now or Cancel
///   according to `Opened`. An optional `status` goes under the rows. `alternate_env_link`, when offered, opens the
///   name editor directly from a disabled environment row.
/// - [`WizardPage::Details`]: the optional path caption, one-time code, numbered token instructions (`TOKEN_LINK`),
///   native `NAME` or `TOKEN` edit, and glyph/status line go in that order. The footer is 204/100/100 DIPs: `PRIMARY`,
///   `BACK`, `CANCEL`. `NAME` takes its initial value only when made; a refresh keeps the user's text. `TOKEN` is
///   always made empty and masked. Set `edit_enabled` from the view's `editable` field. Never put a credential in
///   this question or surface; read it only on the primary action using `dialogs::take_secret`. The code box is
///   for the short GitHub approval code, not a credential.
/// - [`WizardPage::Finish`]: optional status and the note, then a single full-width `PRIMARY` (Finish).
///
/// Map status tones Hint, Busy, Good and Error to `WizardStatus::Plain`, `Waiting`, `Ok` and `Err`, respectively.
/// Use `Info` for instructions such as manual device approval; a lock or information note uses `note` instead.
///
/// IDs are in [`wizard_id`]; the three entry buttons are `id::SIGN_IN_PREVIEW`, `id::SIGN_IN_SOURCE` and
/// `id::SIGN_IN_SETTINGS`. Use `dialogs::make_frame`, `fit_frame`, `fit_panel` and `edit_color` for the common frame
/// and the native edit brush (`WM_CTLCOLOREDIT`, or `WM_CTLCOLORSTATIC` when disabled). The modal owner handles
/// Enter/Escape (`IDOK`/`IDCANCEL`), focus and all actions. Use `dialogs::set_active` to register the HWND with
/// the message pump; clear it and call `release_edit_brush` after closing.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Question {
    pub heading: String,
    pub text: String,
    /// A text box's label and the line under it. The box itself is a native edit control at the returned rect.
    pub field: Option<(String, Hint)>,
    /// Whether the text box has the keyboard focus.
    pub focused: bool,
    /// A list's label, its entries and the one shown.
    pub combo: Option<(String, Vec<String>, String)>,
    pub choices: Vec<String>,
    pub choice: usize,
    pub note: Option<(char, String)>,
    pub ok: String,
    /// The Cancel button's label; "Cancel" when empty.
    pub cancel: String,
}

pub struct WizardRadio {
    pub title: String,
    pub caption: String,
    pub enabled: bool,
}

pub enum WizardPage {
    Ways {
        opened: Opened,
        rows: [WizardRadio; 4],
        selected: Option<Way>,
        check_again_enabled: bool,
        next_enabled: bool,
        alternate_env_link: bool,
        status: Option<WizardStatus>,
    },
    Details(WizardDetails),
    Finish {
        status: Option<WizardStatus>,
    },
}

#[derive(Default)]
pub struct WizardDetails {
    pub caption: Option<String>,
    pub code: Option<String>,
    pub steps: Option<WizardSteps>,
    pub field: Option<WizardField>,
    pub edit_enabled: bool,
    pub status: Option<WizardStatus>,
    pub primary_enabled: bool,
}

/// Step 1 is the link and its caption; the rest are numbered in the order shown here.
pub struct WizardSteps {
    pub link: String,
    pub caption: String,
    pub repository: Option<String>,
    pub paste: String,
}

pub enum WizardField {
    Name { initial: String },
    Token,
}

pub enum WizardStatus {
    Plain(String),
    Ok(String),
    Err(String),
    Waiting(String),
    Info(String),
}

impl Question {
    /// Lays out a wizard page on the same frame as an ordinary question, including its native edit when present.
    pub fn wizard(&self, page: &WizardPage, fit: Fit) -> Surface {
        use wizard_id as w;

        let mut o = Out::new(fit);
        let (x, cw) = (PAD_X, ASK_W - 2 * PAD_X);
        let step = if matches!(page, WizardPage::Ways { .. }) { "Step 1 of 2" } else { "Step 2 of 2" };
        o.label(w::STEP, [x, PAD_X, cw, 16], step, Font::Caption, Role::Text2);
        let mut y = PAD_X + 18;
        y += o.para(w::HEADING, [x, y, cw], printable(&self.heading), Font::Title, Role::Text);
        if !self.text.is_empty() {
            y += 4 + o.para(w::TEXT, [x, y + 4, cw], printable_lines(&self.text), Font::Body, Role::Text2);
        }
        let mut footer_gap = 20;
        let (primary, enabled) = match page {
            WizardPage::Ways { rows, selected, check_again_enabled, next_enabled, alternate_env_link, status, .. } => {
                y = wizard_ways(&mut o, [x, y, cw], rows, *selected, *check_again_enabled, *alternate_env_link);
                if let Some(status) = status {
                    y = wizard_status(&mut o, [x, y + 4, cw], status);
                    footer_gap = 8;
                }
                let ready = wizard_id::ROWS.iter().zip(rows).any(|(&(way, _), row)| row.enabled && Some(way) == *selected);
                ("Next", ready && *next_enabled)
            }
            WizardPage::Details(d) => {
                y = wizard_details(&mut o, [x, y, cw], d, self.focused);
                (self.ok.as_str(), d.primary_enabled)
            }
            WizardPage::Finish { status } => {
                if let Some(status) = status {
                    y = wizard_status(&mut o, [x, y + 8, cw], status);
                }
                ("Finish", true)
            }
        };
        if let Some((ch, text)) = &self.note {
            y = question_note(&mut o, w::NOTE, [x, y, cw], *ch, &printable_lines(text));
        }
        y += footer_gap;
        question_footer(&mut o, y);
        let button_y = y + 20;
        let cancel = |o: &mut Out, x, width, text| question_button(o, w::CANCEL, [x, button_y, width, 32], text, Kind::Standard, true);
        let bw = match page {
            WizardPage::Ways { .. } => (cw - 8) / 2,
            WizardPage::Details(_) => 204,
            WizardPage::Finish { .. } => cw,
        };
        question_button(&mut o, w::PRIMARY, [x, button_y, bw, 32], &printable(primary), Kind::Accent, enabled);
        match page {
            WizardPage::Ways { opened, .. } => {
                cancel(&mut o, x + bw + 8, bw, if *opened == Opened::ByItself { "Not now" } else { "Cancel" });
            }
            WizardPage::Details(_) => {
                question_button(&mut o, w::BACK, [x + bw + 8, button_y, 100, 32], "Back", Kind::Standard, true);
                cancel(&mut o, x + bw + 8 + 100 + 8, 100, "Cancel");
            }
            WizardPage::Finish { .. } => {}
        }
        o.done(y + FOOT_H)
    }
}

fn wizard_ways(o: &mut Out, [x, mut y, cw]: [i32; 3], rows: &[WizardRadio; 4], selected: Option<Way>, check_again: bool, alternate: bool) -> i32 {
    use wizard_id as w;

    y += 16;
    let check = "Check again";
    let check_w = o.width(check, Font::Caption) + 8;
    o.label(w::WAYS_LABEL, [x, y, cw - check_w - 8, LINE_H], "How do you want to sign in?", Font::Body, Role::Text);
    o.item(w::CHECK_AGAIN, [x + cw - check_w, y, check_w, LINE_H], check, Look::Button { kind: Kind::Link, glyph: None }, check_again);
    y += LINE_H + 6;
    for (&(way, id), row) in w::ROWS.iter().zip(rows) {
        let title = printable(&row.title);
        let caption = printable(&row.caption);
        let mut at = [x - 6, y, cw + 12, 32];
        let (_, _, [cx, cy, width, _]) = radio_detail_parts(at);
        let look = Look::RadioDetail { on: row.enabled && Some(way) == selected };
        if alternate && way == Way::Environment && !row.enabled {
            at[3] = cy - y;
            o.item(id, at, title, look, false);
            let link = "Use another environment variable";
            let lw = o.width(link, Font::Caption) + 8;
            let tw = o.width(&caption, Font::Caption).min(width - lw).max(0);
            o.label(w::ENV_CAPTION, [cx, cy, tw, 16], caption, Font::Caption, Role::Text2);
            o.item(w::ENV_LINK, [cx + tw, cy, lw, 16], link, Look::Button { kind: Kind::Link, glyph: None }, true);
            y += 48 + 4;
        } else {
            at[3] += (o.fit)(&caption, Font::Caption, width).1.max(16);
            o.item(id, at, two_lines(&title, &caption), look, row.enabled);
            y += at[3] + 4;
        }
    }
    y - 4
}

fn wizard_details(o: &mut Out, [x, mut y, cw]: [i32; 3], d: &WizardDetails, focused: bool) -> i32 {
    use wizard_id as w;

    if let Some(caption) = &d.caption {
        y += 4 + o.para(w::CAPTION, [x, y + 4, cw], printable(caption), Font::Caption, Role::Text2);
    }
    if let Some(code) = &d.code {
        o.item(w::CODE, [x, y + 12, cw, 40], printable(code), Look::Code, true);
        y += 12 + 40;
    }
    if let Some(steps) = &d.steps {
        y = wizard_steps(o, [x, y + 12, cw], steps);
    }
    if let Some(field) = &d.field {
        let (id, label, initial, secret) = match field {
            WizardField::Name { initial } => (w::NAME, "Variable name", initial.as_str(), false),
            WizardField::Token => (w::TOKEN, "Token", "", true),
        };
        o.label(w::FIELD_LABEL, [x, y + 16, cw, LINE_H], label, Font::Body, Role::Text);
        y += 16 + LINE_H + 6;
        let edit = question_edit(o, [x, y, cw], focused && d.edit_enabled);
        o.item(id, edit, initial, Look::Edit { secret }, d.edit_enabled);
        y += 32;
    }
    if let Some(status) = &d.status {
        y = wizard_status(o, [x, y + 8, cw], status);
    }
    y
}

fn wizard_steps(o: &mut Out, [x, mut y, cw]: [i32; 3], s: &WizardSteps) -> i32 {
    use wizard_id as w;

    let (tx, tw) = (x + 30, cw - 30);
    let number = |o: &mut Out, y, n| o.text([x, y, 20, LINE_H], n, Font::Body, Role::Text2, ONE_LINE | DT_CENTER);
    number(o, y, "1");
    let link = printable(&s.link);
    let lw = o.width(&link, Font::Caption) + 20 + 8;
    o.item(w::TOKEN_LINK, [tx - 4, y, lw, LINE_H], link, Look::Button { kind: Kind::Link, glyph: Some(glyph::OPEN) }, true);
    y += LINE_H;
    if !s.caption.is_empty() {
        y += o.para(w::TOKEN_LINK_CAPTION, [tx, y, tw], printable(&s.caption), Font::Caption, Role::Text2);
    }
    let mut last = "2";
    if let Some(repo) = &s.repository {
        y += 8;
        number(o, y, "2");
        y += o.para(w::TOKEN_REPOSITORY, [tx, y, tw], printable(repo), Font::Body, Role::Text);
        last = "3";
    }
    y += 8;
    number(o, y, last);
    y + o.para(w::TOKEN_PASTE, [tx, y, tw], printable(&s.paste), Font::Body, Role::Text)
}

fn wizard_status(o: &mut Out, at: [i32; 3], status: &WizardStatus) -> i32 {
    let (text, glyph, ink) = match status {
        WizardStatus::Plain(t) => (t, None, Role::Text2),
        WizardStatus::Ok(t) => (t, Some((glyph::OK, Role::Ok)), Role::Text2),
        WizardStatus::Err(t) => (t, Some((glyph::ERROR_BADGE, Role::Err)), Role::Err),
        WizardStatus::Waiting(t) => (t, Some((glyph::SYNC, Role::AccentText)), Role::Text2),
        WizardStatus::Info(t) => (t, Some((glyph::INFO, Role::Text2)), Role::Text2),
    };
    at[1] + question_status(o, wizard_id::STATUS, at, &printable_lines(text), glyph, ink)
}

/// Lays out a question [`ASK_W`] wide. Also returns where the text box's edit control goes.
pub fn ask(q: &Question, fit: Fit) -> (Surface, Option<Rect>) {
    let mut o = Out::new(fit);
    let (x, cw) = (PAD_X, ASK_W - 2 * PAD_X);
    let mut y = PAD_X;
    y += o.para(ask_id::HEADING, [x, y, cw], q.heading.as_str(), Font::Title, Role::Text);
    if !q.text.is_empty() {
        y += 4 + o.para(ask_id::TEXT, [x, y + 4, cw], q.text.as_str(), Font::Body, Role::Text2);
    }
    let mut edit = None;
    if let Some((label, hint)) = &q.field {
        o.label(ask_id::LABEL, [x, y + 16, cw, LINE_H], label.as_str(), Font::Body, Role::Text);
        y += 16 + LINE_H + 6;
        edit = Some(question_edit(&mut o, [x, y, cw], q.focused));
        y += 32 + 8;
        let (mark, text, ink) = match hint {
            Hint::Plain(t) => (None, t, Role::Text2),
            Hint::Ok(t) => (Some((glyph::OK, Role::Ok)), t, Role::Text2),
            Hint::Err(t) => (Some((glyph::ERROR_BADGE, Role::Err)), t, Role::Err),
        };
        y += question_status(&mut o, ask_id::HINT, [x, y, cw], text, mark, ink);
    }
    if let Some((label, items, shown)) = &q.combo {
        o.label(ask_id::COMBO_LABEL, [x, y + 16, cw, LINE_H], label.as_str(), Font::Body, Role::Text);
        y += 16 + LINE_H + 6;
        o.item(ask_id::COMBO, [x, y, 200, 32], two_lines(label, shown), Look::Combo { items: items.clone() }, true);
        y += 32;
    }
    if !q.choices.is_empty() {
        y += 12;
        for (i, choice) in q.choices.iter().enumerate() {
            o.item(ask_id::CHOICE + i as i32, [x - 6, y, cw + 12, 32], choice.as_str(), Look::Radio { on: i == q.choice }, true);
            y += 36;
        }
        y -= 4;
    }
    if let Some((ch, text)) = &q.note {
        y = question_note(&mut o, ask_id::NOTE, [x, y, cw], *ch, text);
    }
    y += 20;
    question_footer(&mut o, y);
    let bw = (cw - 8) / 2;
    question_button(&mut o, ask_id::OK, [x, y + 20, bw, 32], &q.ok, Kind::Accent, true);
    let cancel = if q.cancel.is_empty() { "Cancel" } else { q.cancel.as_str() };
    question_button(&mut o, ask_id::CANCEL, [x + bw + 8, y + 20, cw - bw - 8, 32], cancel, Kind::Standard, true);
    (o.done(y + FOOT_H), edit)
}

fn question_edit(o: &mut Out, [x, y, cw]: [i32; 3], focused: bool) -> Rect {
    o.fill([x, y, cw, 32], 4, theme::edit_fill(focused), Role::CtlBorder);
    if focused {
        o.fill([x + 1, y + 30, cw - 2, 2], 0, Role::Accent, Role::None);
    } else {
        o.fill([x + 3, y + 31, cw - 6, 1], 0, Role::CtlBottom, Role::None);
    }
    [x + 11, y + 6, cw - 22, 20]
}

fn question_status(o: &mut Out, id: i32, [x, y, cw]: [i32; 3], text: &str, mark: Option<(char, Role)>, ink: Role) -> i32 {
    let inset = if let Some((ch, ink)) = mark {
        o.glyph([x, y, 12, 16], ch, 12, ink);
        20
    } else {
        0
    };
    o.para(id, [x + inset, y, cw - inset], text, Font::Caption, ink)
}

fn question_note(o: &mut Out, id: i32, [x, y, cw]: [i32; 3], ch: char, text: &str) -> i32 {
    let y = y + 18;
    let tw = cw - 36 - 12;
    let h = (o.fit)(text, Font::Caption, tw).1.max(line_height(Font::Caption));
    o.fill([x, y, cw, h + 20], 6, Role::OffBg, Role::None);
    o.glyph([x + 12, y + 10, 14, 16], ch, 14, Role::Text);
    o.para(id, [x + 36, y + 10, tw], text, Font::Caption, Role::Text2);
    y + h + 20
}

fn question_footer(o: &mut Out, y: i32) {
    o.fill([0, y, ASK_W, FOOT_H], 0, Role::DialogFoot, Role::None);
    o.fill([0, y, ASK_W, 1], 0, Role::Divider, Role::None);
}

fn question_button(o: &mut Out, id: i32, at: Rect, text: &str, kind: Kind, enabled: bool) {
    o.item(id, at, text, Look::Button { kind, glyph: None }, enabled);
}

#[cfg(test)]
pub(super) mod tests {
    use super::destinations::*;
    use super::*;
    use crate::config::DEFAULT_INTERVAL;
    use crate::diff::{Content, compare, text_diff, whole};
    use crate::engine::SkillFacts;
    use crate::interval::Unit;

    const NOW: UnixSecs = 1_700_000_000;

    /// 7 DIPs a character, wrapped by characters.
    pub(in crate::win::ui) fn fit(text: &str, font: Font, width: i32) -> (i32, i32) {
        fit_by(7, text, font, width)
    }

    /// Like `fit`, but a caption is 6 DIPs a character. Measured in its real font (Segoe UI Variable Text at 12 px),
    /// the longest sentence under the diff view's title is 497 DIPs for 87 characters, under 5.8 a character; 7 would
    /// make every such sentence look too long for the window.
    fn caption_fit(text: &str, font: Font, width: i32) -> (i32, i32) {
        fit_by(if font == Font::Caption { 6 } else { 7 }, text, font, width)
    }

    fn fit_by(per: i32, text: &str, font: Font, width: i32) -> (i32, i32) {
        let w = text.chars().count() as i32 * per;
        let lh = line_height(font);
        if width <= 0 { (w, lh) } else { (w.min(width), ((w + width - 1) / width).max(1) * lh) }
    }

    fn row(name: &str, level: Level, tag: &'static str, actions: Vec<Action>) -> Row {
        Row {
            name: name.to_string(),
            text: format!("about {name}"),
            tag,
            level,
            actions,
            facts: None,
            listed: true,
            remote_path: None,
            folder_missing: false,
            plugin: None,
            copies: Vec::new(),
        }
    }

    fn ok(name: &str) -> Row {
        row(name, Level::Ok, board::UP_TO_DATE_TAG, Vec::new())
    }

    fn edited(name: &str) -> Row {
        row(name, Level::Attention, board::EDITED_TAG, vec![Action::Overwrite, Action::KeepMine])
    }

    fn repo(name: &str) -> RepoConfig {
        RepoConfig { id: name.to_string(), repo: name.to_string(), path: "skills".to_string(), branch: "main".to_string(), ..RepoConfig::default() }
    }

    fn kind_view(kind: SourceKind, lane: &str, rows: Vec<Row>) -> KindView {
        let level = rows.iter().map(|r| r.level).max().unwrap_or(Level::Ok);
        KindView { kind, lane: lane.to_string(), on: true, found: None, filtered: 0, notes: Vec::new(), rows, status: "Up to date".to_string(), level }
    }

    fn source_view(name: &str, kinds: Vec<KindView>) -> SourceView {
        let level = kinds.iter().map(|k| k.level).max().unwrap_or(Level::Ok);
        SourceView {
            id: name.to_string(),
            label: name.to_string(),
            repo: name.to_string(),
            branch: "main".to_string(),
            seen_branch: None,
            folder: "skills".to_string(),
            enabled: true,
            status: "Up to date".to_string(),
            detail: None,
            level,
            last_check: Some(NOW - 120),
            private: false,
            need: None,
            detected: None,
            kinds,
            notes: Vec::new(),
            more_notes: 0,
        }
    }

    /// A source with only skills, whose skills lane has the source's ID.
    fn skills_view(name: &str, rows: Vec<Row>) -> SourceView {
        source_view(name, vec![kind_view(SourceKind::Skills, name, rows)])
    }

    fn unreadable_source(name: &str) -> SourceView {
        let failed = KindView { level: Level::Error, status: "Not found".to_string(), ..kind_view(SourceKind::Skills, name, Vec::new()) };
        SourceView {
            level: Level::Error,
            status: "Not found".to_string(),
            detail: Some("GitHub answered not found.".to_string()),
            ..source_view(name, vec![failed])
        }
    }

    fn source_cfg(name: &str) -> SourceConfig {
        let lanes = crate::sources::Lanes::default().with(SourceKind::Skills, name.to_string());
        SourceConfig { id: name.to_string(), repo: name.to_string(), path: "skills".to_string(), branch: "main".to_string(), lanes, ..SourceConfig::default() }
    }

    pub(in crate::win::ui) fn sync_button_page(source_id: &str) -> Surface {
        let source = SourceConfig { id: source_id.into(), ..source_cfg("owner/repo") };
        page_of(&skills_view("owner/repo", vec![]), &source, &HashSet::new(), 700)
    }

    pub(in crate::win::ui) fn hover_fixture() -> Surface {
        let view = skills_view("o/a", vec![edited("alpha"), ok("beta")]);
        page_of(&view, &source_cfg("o/a"), &HashSet::new(), 550)
    }

    fn page_of(v: &SourceView, s: &SourceConfig, toggled: &HashSet<String>, w: i32) -> Surface {
        let sections = [
            (SectionKey::WhatToSync, true),
            (SectionKey::Kind(SourceKind::Skills), true),
            (SectionKey::Kind(SourceKind::Agents), true),
            (SectionKey::Kind(SourceKind::Instructions), true),
            (SectionKey::Kind(SourceKind::Plugins), true),
            (SectionKey::NeverSynced, true),
        ]
        .into();
        page_with(v, s, toggled, &sections, w)
    }

    /// A source's page with only the sections in `sections` opened or closed; the others keep their defaults.
    fn page_with(v: &SourceView, s: &SourceConfig, toggled: &HashSet<String>, sections: &HashMap<SectionKey, bool>, w: i32) -> Surface {
        page_under(v, s, &GlobalSettings::default(), toggled, sections, w)
    }

    /// Like `page_with`, with the global settings `global`.
    fn page_under(
        v: &SourceView,
        s: &SourceConfig,
        global: &GlobalSettings,
        toggled: &HashSet<String>,
        sections: &HashMap<SectionKey, bool>,
        w: i32,
    ) -> Surface {
        source_page(&SourcePage { view: v, source: s, global, default: DEFAULT_INTERVAL, now: NOW, toggled, draft: None, sections }, w, &fit)
    }

    fn preview_page(draft: &SourceDraft, w: i32, measure: Fit) -> Surface {
        preview_page_under(draft, &GlobalSettings::default(), w, measure)
    }

    /// Like `preview_page`, with the global settings `global`.
    fn preview_page_under(draft: &SourceDraft, global: &GlobalSettings, w: i32, measure: Fit) -> Surface {
        let toggled = HashSet::new();
        let sections = HashMap::new();
        source_preview(&PreviewPage { draft, global, default: DEFAULT_INTERVAL, now: NOW, toggled: &toggled, sections: &sections }, w, measure)
    }

    fn settings<'a>(startup: Result<&'a Startup, &'a str>) -> SettingsPage<'a> {
        SettingsPage {
            default: DEFAULT_INTERVAL,
            skills_dir: r"C:\skills",
            token_saved: false,
            startup,
            running_version: "0.2.0",
            app_update: UpdatePrefs::default(),
            app_update_status: "Not checked in this session.",
            global: Box::leak(Box::new(GlobalSettings::default())),
        }
    }

    fn texts(s: &Surface) -> Vec<(i32, String)> {
        s.items.iter().map(|i| (i.id, i.text.clone())).collect()
    }

    fn item(s: &Surface, n: i32) -> &Item {
        s.items.iter().find(|i| i.id == n).unwrap_or_else(|| panic!("no control {n} in {:?}", texts(s)))
    }

    /// Every control is inside 0..w from left to right, and none is over another: controls are sibling windows that do
    /// not clip each other, so one that paints again by itself draws over any part of another that it covers.
    fn fits_in(s: &Surface, w: i32) {
        let mut over = Vec::new();
        for (k, i) in s.items.iter().enumerate() {
            let [x, y, iw, ih] = i.at;
            assert!(x >= 0 && iw >= 0 && x + iw <= w, "{} ({:?}) is outside 0..{w}: {:?}", i.id, i.text, i.at);
            for j in &s.items[k + 1..] {
                let [jx, jy, jw, jh] = j.at;
                let empty = iw <= 0 || ih <= 0 || jw <= 0 || jh <= 0;
                if !empty && x < jx + jw && jx < x + iw && y < jy + jh && jy < y + ih {
                    over.push(format!("{} ({:?}) at {:?} is over {} ({:?}) at {:?}", i.id, i.text, i.at, j.id, j.text, j.at));
                }
            }
        }
        assert!(over.is_empty(), "controls overlap:\n{}", over.join("\n"));
    }

    fn destination_fixture() -> Config {
        let mut cfg = Config::from_lanes(vec![RepoConfig { id: "a".into(), repo: "o/a".into(), ..RepoConfig::default() }]);
        let id = cfg.add_custom_destination("Team library").unwrap();
        cfg.set_custom_folder(&id, SourceKind::Skills, Some(r"D:\team\skills")).unwrap();
        cfg.add_custom_destination("Lab").unwrap();
        cfg
    }

    fn source_destination_fixture<'a>(cfg: &Config, catalogue: &'a [DestinationInfo]) -> Vec<SourceDestinationView<'a>> {
        let source = cfg.find_source("a").unwrap();
        catalogue.iter().map(|dest| SourceDestinationView::saved(dest, cfg, source)).collect()
    }

    fn assert_unique_ids(s: &Surface) {
        let mut seen = HashSet::new();
        for i in s.items.iter().filter(|i| i.id != 0) {
            assert!(seen.insert(i.id), "duplicate id in {i:?}");
            match hit(i.id) {
                Hit::Destination(n) => assert_eq!(destination_row_id(n), Some(i.id)),
                Hit::SourceDestination(n) => assert_eq!(source_destination_row_id(n), Some(i.id)),
                Hit::Skill(n, Part::Copy) => assert_eq!(skill_id(n, id::COPY_PART), i.id),
                Hit::Other(n) if (id::DESTINATIONS_HEADING..=id::REMOVE_DESTINATION).contains(&i.id) => assert_eq!(n, i.id),
                other => assert!(!(id::DESTINATIONS_HEADING..=id::REMOVE_DESTINATION).contains(&i.id), "misdecoded as {other:?}"),
            }
        }
    }

    #[test]
    fn settings_destination_rows_use_the_real_catalogue_order() {
        let catalogue = destination_fixture().destination_list();
        let input = settings(Ok(&Startup::Off));
        for w in [344, 900] {
            let s = settings_page_with_destinations(&input, &catalogue, w, &fit);
            fits_in(&s, w);
            assert_unique_ids(&s);
            let expected = [
                "Copilot\nSkills, agents, instructions and plugins\nFollows type switches",
                "Claude Code\nSkills\nOff by default",
                "Codex\nSkills\nOff by default",
                "Team library (Custom)\nSkills\nOff by default",
                "Lab (Custom)\nNo folders chosen\nOff by default",
            ];
            for (n, text) in expected.into_iter().enumerate() {
                let row = item(&s, destination_row_id(n).unwrap());
                assert_eq!(row.text, text);
                assert!(row.focusable());
                assert!(matches!(&row.look, Look::DestinationRow { destination_id, .. } if destination_id == &catalogue[n].id));
            }
            let add = item(&s, id::ADD_DESTINATION);
            assert_eq!(add.text, "Add custom destination…");
            assert!(item(&s, id::DESTINATIONS_HEADING).at[1] > item(&s, id::GLOBAL_TYPE + 3).at[1]);
            assert_eq!(item(&settings_page(&input, w, &fit), id::GLOBAL_TYPE + 3), item(&s, id::GLOBAL_TYPE + 3));
        }
    }

    #[test]
    fn a_settings_row_says_on_by_default_once_every_type_it_takes_is_on() {
        use crate::destination::CLAUDE;
        let mut cfg = destination_fixture();
        let team = cfg.destination_list()[3].id.clone();
        cfg.set_destination_default(CLAUDE, SourceKind::Skills, Some(true)).unwrap();
        cfg.set_custom_folder(&team, SourceKind::Agents, Some(r"D:\team\agents")).unwrap();
        cfg.set_destination_default(&team, SourceKind::Agents, Some(true)).unwrap();
        let input = settings(Ok(&Startup::Off));
        let status = |cfg: &Config, n: usize| {
            let s = settings_page_with_destinations(&input, &cfg.destination_list(), 900, &fit);
            item(&s, destination_row_id(n).unwrap()).text.rsplit('\n').next().unwrap().to_owned()
        };
        assert_eq!(status(&cfg, 1), "On by default", "Claude Code takes only Skills");
        assert_eq!(status(&cfg, 3), "1 type on by default");
        cfg.set_destination_default(&team, SourceKind::Skills, Some(true)).unwrap();
        assert_eq!(status(&cfg, 3), "On by default");
        assert_eq!(status(&cfg, 4), "Off by default", "a destination without folders takes nothing");
    }

    #[test]
    fn destination_settings_only_offers_controls_for_supported_types() {
        let cfg = destination_fixture();
        let catalogue = cfg.destination_list();
        let (copilot, codex, custom) = (&catalogue[0], &catalogue[2], &catalogue[3]);
        for w in [344, 900] {
            let s = destination_page(copilot, w, &fit);
            assert!(item(&s, id::DEST_TEXT).text.contains("receives every type turned on under What to sync"));
            assert!(s.items.iter().all(|i| !i.focusable() || i.id == id::DEST_BACK));
            assert_eq!(destination_default_edit(id::DEST_KIND, true, copilot), None);
            let s = destination_page(codex, w, &fit);
            fits_in(&s, w);
            assert_unique_ids(&s);
            assert!(s.items.iter().all(|i| ![438, id::DEST_FOLDERS, id::REMOVE_DESTINATION].contains(&i.id)));
            assert!(matches!(item(&s, id::DEST_KIND).look, Look::Toggle { on: false }));
            assert_eq!(item(&s, id::DEST_KIND).text, "Default sync for Skills: Off");
            for (i, name) in ["Agents", "Instructions", "Plugins"].into_iter().enumerate() {
                let plain = item(&s, id::DEST_KIND + 1 + i as i32);
                assert_eq!(plain.text, format!("{name} — not available"));
                assert!(!plain.focusable());
                assert_eq!(destination_default_edit(plain.id, true, codex), None);
            }
            let s = destination_page(custom, w, &fit);
            fits_in(&s, w);
            assert_unique_ids(&s);
            assert!(item(&s, id::DEST_KIND).focusable());
            assert!(!item(&s, id::DEST_KIND + 1).focusable());
            assert!(!item(&s, id::DEST_KIND + 2).focusable());
            assert_eq!(item(&s, id::DEST_FOLDERS).text, "Folders…");
            assert_eq!(item(&s, id::REMOVE_DESTINATION).text, "Remove destination");
            let plugin = item(&s, id::DEST_KIND + 3);
            assert_eq!(plugin.text, "Plugins — requires an app installer");
            assert!(!plugin.focusable());
            assert_eq!(destination_default_edit(plugin.id, true, custom), None);
        }
        let page = Page::Destination(codex.id.clone());
        assert_eq!(settle(Some(page.clone()), &[], &cfg), Some(page.clone()));
        let s = nav(&[], &page, 250, 500, &fit);
        assert!(matches!(item(&s, id::NAV_SETTINGS).look, Look::Nav { selected: true, .. }));
    }

    #[test]
    fn changing_codex_skills_queues_only_that_settings_default() {
        use crate::app::App;
        let cfg = destination_fixture();
        let catalogue = cfg.destination_list();
        let codex = &catalogue[2];
        let mut expected = cfg.clone();
        expected.set_destination_default("codex", SourceKind::Skills, Some(true)).unwrap();
        let mut app = App::new(cfg.clone(), "unused".into());
        let edit = destination_default_edit(id::DEST_KIND, true, codex).unwrap();
        assert_eq!(app.edit_destination(|cfg| edit.apply(cfg)), Ok(true));
        let order = app.next_order().unwrap();
        let [saved] = order.config_saves.as_slice() else { panic!("one settings edit") };
        assert_eq!(saved.before, cfg);
        assert_eq!(saved.after, expected);
    }

    #[test]
    fn a_destination_problem_takes_the_second_line_of_its_row_and_heads_its_page() {
        use crate::config::Paths;
        let base = std::env::var_os("TSS_TEST_ROOT").map_or_else(std::env::temp_dir, std::path::PathBuf::from);
        let base = base.join(format!("tss-page-problem-{}", crate::fsx::unique_suffix()));
        let skills = base.join("skills");
        for dir in [base.join("home"), skills.join("codex"), base.join("claude"), base.join("agents"), base.join("instructions")] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let paths = Paths::new(base.join("home"), skills.clone())
            .with_file_roots(base.join("agents"), base.join("instructions"))
            .with_skill_roots(base.join("claude"), skills.join("codex"));
        let cfg = Config::default();
        let found = crate::engine::destination_list(&paths, &cfg);
        std::fs::remove_dir_all(&base).unwrap();
        let n = found.iter().position(|d| d.id == crate::destination::CODEX).unwrap();
        let why = found[n].problem.clone().expect("a Codex folder inside the Copilot skills folder is a problem");
        assert!(why.starts_with("The ") && why.contains("overlaps"), "{why}");
        assert_eq!(found.iter().filter(|d| d.problem.is_some()).count(), 1, "{found:?}");
        let claude = found.iter().find(|d| d.id == crate::destination::CLAUDE).unwrap();
        let claude_folder = base.join("claude").display().to_string();
        assert_eq!(claude.types[0].folder.as_deref(), Some(claude_folder.as_str()));

        let input = settings(Ok(&Startup::Off));
        for w in [344, 900] {
            let plain = settings_page_with_destinations(&input, &cfg.destination_list(), w, &fit);
            let s = settings_page_with_destinations(&input, &found, w, &fit);
            fits_in(&s, w);
            let (row, before) = (item(&s, destination_row_id(n).unwrap()), item(&plain, destination_row_id(n).unwrap()));
            assert_eq!(row.text, format!("Codex\n{why}\nOff by default"));
            assert!(matches!(row.look, Look::DestinationRow { problem: true, .. }));
            assert_eq!(row.at, before.at, "the problem keeps the row's place and height");
            assert_eq!(s.height, plain.height);
            assert!(matches!(item(&s, destination_row_id(0).unwrap()).look, Look::DestinationRow { problem: false, .. }));

            let page = destination_page(&found[n], w, &fit);
            fits_in(&page, w);
            assert_unique_ids(&page);
            assert_eq!(item(&page, id::DEST_PROBLEM).text, why);
            assert!(item(&page, id::DEST_PROBLEM).at[1] < item(&page, id::DEST_TEXT).at[1]);
            let page = destination_page(claude, w, &fit);
            fits_in(&page, w);
            assert!(page.items.iter().all(|i| i.id != id::DEST_PROBLEM));
            assert!(item(&page, id::DEST_FOLDERS_TEXT).text.replace('\n', "").contains(&format!("Skills: {claude_folder}")));
        }
    }

    #[test]
    fn destination_back_restores_the_same_row_after_reordering() {
        let mut cfg = destination_fixture();
        let page = Page::Destination("custom-2".into());
        let settings_back = DestinationBack::from_page(Some(&page), None).unwrap();
        let preview_back = DestinationBack::from_page(Some(&Page::Add), Some("custom-2")).unwrap();
        assert_eq!(settings_back.row_id(&cfg.destination_list()), destination_row_id(4));
        assert_eq!(preview_back.row_id(&cfg.destination_list()), source_destination_row_id(4));
        cfg.remove_custom_destination("custom-1").unwrap();
        assert_eq!(settings_back.row_id(&cfg.destination_list()), destination_row_id(3));
        assert_eq!(preview_back.row_id(&cfg.destination_list()), source_destination_row_id(3));
        assert!(matches!(preview_back, DestinationBack::ToSource(_)));
        assert_eq!(DestinationBack::from_page(Some(&Page::Add), None), None);
        cfg.remove_custom_destination("custom-2").unwrap();
        assert_eq!(settle(Some(page), &[], &cfg), Some(Page::Settings));
        assert_eq!(settings_back.row_id(&cfg.destination_list()), None);
        assert_eq!(preview_back.row_id(&cfg.destination_list()), None);
    }

    fn source_with_destination_fixture(destinations: &SourceDestinations, open: bool, rows: Vec<Row>, w: i32) -> Surface {
        let view = skills_view("o/a", rows);
        let source = source_cfg("o/a");
        let global = GlobalSettings::default();
        let toggled = HashSet::new();
        let sections = [(SectionKey::WhatToSync, open)].into();
        let p = SourcePage {
            view: &view,
            source: &source,
            global: &global,
            default: DEFAULT_INTERVAL,
            now: NOW,
            toggled: &toggled,
            draft: None,
            sections: &sections,
        };
        source_page_with_destinations(&p, destinations, w, &fit)
    }

    #[test]
    fn source_destination_card_explains_inheritance_and_counts_overrides() {
        let mut cfg = destination_fixture();
        cfg.set_source_route("a", "custom-1", SourceKind::Skills, Some(true)).unwrap();
        let catalogue = cfg.destination_list();
        let views = source_destination_fixture(&cfg, &catalogue);
        let data = SourceDestinations { catalogue: &views, ..SourceDestinations::default() };
        for w in [344, 900] {
            let closed = source_with_destination_fixture(&data, false, vec![], w);
            let header = item(&closed, id::SECTION_WHAT);
            assert!(header.text.ends_with("2 destinations · 1 override"));
            let open = source_with_destination_fixture(&data, true, vec![], w);
            fits_in(&open, w);
            assert_unique_ids(&open);
            assert_eq!(item(&open, id::DESTINATIONS_COUNT).text, "2 destinations in use");
            let copilot = item(&open, id::SOURCE_DEST_ROW);
            let intro = item(&open, id::DESTINATIONS_TEXT);
            assert_eq!(intro.text, "Copilot follows the type switches below.");
            assert!(intro.at[1] + intro.at[3] < copilot.at[1]);
            let heading_y = item(&open, id::DESTINATIONS_CARD).at[1];
            let row_end = copilot.at[1] + copilot.at[3];
            assert!(
                open.decos.iter().any(|deco| matches!(deco,
                    Deco::Fill { at: [_, top, _, h], border: Role::CardBorder, .. } if *top <= heading_y && *top + *h >= row_end
                )),
                "the intro and rows share one card"
            );
            assert!(!copilot.text.contains("Follows the type switches"));
            assert!(!copilot.focusable());
            let codex = item(&open, id::SOURCE_DEST_ROW + 2);
            assert_eq!(codex.text, "Codex\nNot used for this source\nFollows Settings");
            let row = item(&open, id::SOURCE_DEST_ROW + 3);
            assert_eq!(row.text, "Team library (Custom)\nSkills are off in Settings, on for this source.\nSkills on here");
            assert!(matches!(row.look, Look::DestinationRow { overridden: true, .. }));
            let old = source_with_destination_fixture(&SourceDestinations::default(), true, vec![], w);
            for n in [id::SOURCE_TYPE, id::REPO_ITEMS, id::FOLDER_RULES, id::KIND_SWITCH] {
                assert_eq!(item(&open, n).text, item(&old, n).text, "existing control {n}");
            }
        }
        cfg.edit(|sources, _| sources[0].set_type(SourceKind::Skills, Some(false)));
        let gated = source_destination_fixture(&cfg, &catalogue);
        assert!(!gated[0].uses_kind(SourceKind::Skills) && !gated[3].uses_kind(SourceKind::Skills), "type switches gate every destination");
    }

    #[test]
    fn source_destination_detail_limits_edits_to_the_open_destination() {
        use crate::app::SourceRouteEdit;
        let mut cfg = destination_fixture();
        let catalogue = cfg.destination_list();
        let render = |views: &[SourceDestinationView]| {
            let view = SourceDestinations { catalogue: views, open_destination: Some("codex"), ..SourceDestinations::default() };
            source_with_destination_fixture(&view, true, vec![], 344)
        };
        let views = source_destination_fixture(&cfg, &catalogue);
        let off = render(&views);
        fits_in(&off, 344);
        assert_unique_ids(&off);
        assert_eq!(item(&off, id::SOURCE_DEST_HEADING).text, "Codex");
        assert!(off.items.iter().all(|i| i.id != 451));
        let intro = item(&off, id::SOURCE_DEST_TEXT);
        let last = item(&off, id::SOURCE_DEST_KIND + 3);
        let rows = intro.at[1] + intro.at[3]..last.at[1] + last.at[3];
        let icons = off
            .decos
            .iter()
            .filter_map(|deco| match deco {
                Deco::Glyph { at, ch, .. } if rows.contains(&at[1]) => Some(*ch),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(icons, KINDS.map(kind_glyph));
        assert!(item(&off, id::SOURCE_DEST_KIND).enabled, "no master switch gates the choice");
        let n = id::SOURCE_DEST_RESET;
        assert!(!item(&off, n).enabled);
        assert_eq!(source_destination_edit(n, None, &views[2]), None);
        assert_eq!(source_destination_edit(id::SOURCE_DEST_KIND, Some("On"), &views[2]), Some(SourceRouteEdit::Set(SourceKind::Skills, Some(true))));
        assert_eq!(source_destination_edit(id::SOURCE_DEST_KIND, Some("On"), &views[0]), None);

        cfg.set_source_route("a", "codex", SourceKind::Skills, Some(true)).unwrap();
        let views = source_destination_fixture(&cfg, &catalogue);
        let on = render(&views);
        assert!(item(&on, n).enabled);
        assert_eq!(source_destination_edit(n, None, &views[2]), Some(SourceRouteEdit::Reset));
        let skills = item(&on, id::SOURCE_DEST_KIND);
        assert_eq!(skills.text, "Skills. Off in Settings, on for this source\nOn");
        assert!(matches!(&skills.look, Look::Combo { items } if items == &["Default (Off)", "On", "Off"]));
        assert_eq!(source_destination_edit(skills.id, Some("Default (Off)"), &views[2]), Some(SourceRouteEdit::Set(SourceKind::Skills, None)));
        assert_eq!(source_destination_edit(skills.id, Some("Off"), &views[2]), Some(SourceRouteEdit::Set(SourceKind::Skills, Some(false))));
        let agents = item(&on, id::SOURCE_DEST_KIND + 1);
        assert!(!agents.focusable());
        assert_eq!(source_destination_edit(agents.id, Some("On"), &views[2]), None);
    }

    #[test]
    fn overfull_destination_catalogues_do_not_allocate_ids_in_another_range() {
        let cfg = destination_fixture();
        let sample = cfg.destination_list().pop().unwrap();
        let catalogue: Vec<_> = (0..101).map(|n| DestinationInfo { name: format!("Custom {n}"), id: format!("id-{n}"), ..sample.clone() }).collect();
        let source = source_destination_fixture(&cfg, &catalogue);
        let settings = settings_page_with_destinations(&settings(Ok(&Startup::Off)), &catalogue, 550, &fit);
        let data = SourceDestinations { catalogue: &source, open_destination: Some("id-100"), selected_copies: None };
        let saved = source_with_destination_fixture(&data, true, vec![], 550);
        for (s, row) in [(&settings, destination_row_id as fn(usize) -> Option<i32>), (&saved, source_destination_row_id)] {
            assert_unique_ids(s);
            assert!(item(s, row(99).unwrap()).text.starts_with("Custom 99 (Custom)\n"));
            assert!(s.items.iter().all(|i| !i.text.contains("Custom 100 (Custom)")));
            assert_eq!(row(100), None);
            assert_eq!(row(usize::MAX), None);
        }
        assert!(!item(&settings, id::ADD_DESTINATION).enabled);
        assert_eq!(hit(800), Hit::Other(800));
        assert_eq!(hit(300_000), Hit::Gap(0));
        assert_eq!(hit(1_000_000), Hit::Skill(0, Part::Row));
        assert_eq!(hit(399), Hit::DiffAction(66));
        assert_eq!(hit(400), Hit::Other(400));
    }

    fn copy_fixture(id: &str, name: &str, held: bool) -> CopyRow {
        CopyRow {
            destination_id: id.into(),
            destination_name: name.into(),
            lane: format!("lane-{id}"),
            text: if held { "Update held: edited locally (SKILL.md)" } else { "Up to date" }.into(),
            tag: if held { "Edited on this PC" } else { "Up to date" }.into(),
            level: if held { Level::Attention } else { Level::Ok },
            needs_attention: held,
            edited_locally: held,
            has_folder: true,
            can_preview: false,
            witness: format!("witness-{id}").into(),
            can_compare: held,
            actions: if held { vec![Action::Overwrite, Action::KeepMine] } else { vec![] },
        }
    }

    #[test]
    fn grouped_skill_shows_one_codex_hold_without_a_copy_chooser() {
        let copies = [copy_fixture("app-1", "Copilot", false), copy_fixture("app-2", "Claude Code", false), copy_fixture("app-3", "Codex", true)];
        let alpha = Row { copies: copies.to_vec(), ..ok("alpha") };
        let beta = Row { copies: copies.iter().map(|c| copy_fixture(&c.destination_id, &c.destination_name, false)).collect(), ..ok("beta") };
        assert_eq!(copy_target(&alpha, None), Some(&copies[2]));
        assert_eq!(copy_target(&alpha, Some("app-2")), Some(&copies[2]), "a healthy selection does not get repair controls");
        assert_eq!(copy_target(&beta, None), None);
        for w in [344, 900] {
            let s = source_with_destination_fixture(&SourceDestinations::default(), false, vec![alpha.clone(), beta.clone()], w);
            fits_in(&s, w);
            assert_unique_ids(&s);
            assert_eq!(
                item(&s, id::SKILL).text,
                "alpha\nCodex · update held\n\nCopilot: Up to date\nClaude Code: Up to date\nCodex: Edited on this PC · update held"
            );
            assert!(item(&s, skill_id(1, 0)).text.starts_with("beta\nAll 3 up to date\n"));
            assert_eq!(item(&s, id::SKILL + 2).text, "Show changes");
            assert_eq!(item(&s, id::SKILL + 4).text, "Use GitHub for Codex");
            assert_eq!(item(&s, id::SKILL + 5).text, "Keep Codex copy");
            assert!(s.items.iter().all(|i| i.id != id::SKILL + id::COPY_PART));
            let explained = "Update held: edited locally (SKILL.md)\nThese choices affect only the Codex copy of alpha.";
            assert!(s.decos.iter().any(|d| deco_text(d) == explained));
            assert!(matches!(&item(&s, id::SECTION_KIND).look, Look::Section { summary: Some(s), .. } if s == "Syncs to 3 destinations"));
            assert!(matches!(&item(&s, id::SKILL).look, Look::Row { copy: Some(c), .. } if c == "Codex"), "the folder icons name the copy they read");
            assert!(matches!(&item(&s, skill_id(1, 0)).look, Look::Row { copy: Some(c), .. } if c == "Copilot"));
        }
        let off = |id: &str, name: &str| CopyRow { tag: board::DESTINATION_OFF_TAG.into(), ..copy_fixture(id, name, false) };
        let one_off = Row { copies: vec![copies[0].clone(), off("app-3", "Codex")], ..ok("gamma") };
        assert_eq!(grouped_tag(&one_off), "Up to date; Codex is off for this source");
        let two_off = Row { copies: vec![copies[0].clone(), off("app-2", "Claude Code"), off("app-3", "Codex")], ..ok("gamma") };
        assert_eq!(grouped_tag(&two_off), "Up to date; 2 destinations are off for this source");
        // Left only where it is off: no copy that is on holds it, so nothing is up to date.
        let only_off = Row { copies: vec![off("app-3", "Codex")], ..ok("gamma") };
        assert_eq!(grouped_tag(&only_off), "Codex is off for this source");
        let all_off = Row { copies: vec![off("app-2", "Claude Code"), off("app-3", "Codex")], ..ok("gamma") };
        assert_eq!(grouped_tag(&all_off), "2 destinations are off for this source");
        let h = hero_of(&[skills_view("o/a", vec![alpha, beta])], None, "", false, NOW);
        assert_eq!(h.title, "1 skill needs your attention");
        assert_eq!(h.sub, "Codex: alpha was edited locally. The other destinations are up to date.");
    }

    #[test]
    fn a_grouped_row_the_user_closed_stays_closed_when_its_default_changes() {
        let copilot = copy_fixture("app-1", "Copilot", false);
        let needy = Row { copies: vec![copilot.clone(), copy_fixture("app-3", "Codex", true)], ..ok("alpha") };
        let toggled: HashSet<String> = [open_key(&needy, "o/a")].into();
        assert!(!is_open(&needy, "o/a", &toggled));
        let kept = CopyRow { level: Level::Ok, needs_attention: false, can_compare: false, actions: vec![Action::ManageAgain], ..needy.copies[1].clone() };
        let settled = Row { copies: vec![copilot, kept], ..needy };
        assert!(expandable(&settled) && !is_open(&settled, "o/a", &toggled));
    }

    #[test]
    fn copy_chooser_keeps_ids_and_shows_only_the_selected_copys_choices() {
        let claude = copy_fixture("app-2", "Claude Code", true);
        let codex = CopyRow { can_compare: false, actions: vec![Action::Restore, Action::LeaveRemoved], ..copy_fixture("app-3", "Codex", true) };
        let row = Row { copies: vec![claude.clone(), codex.clone()], ..edited("alpha") };
        assert_eq!(copy_target(&row, Some("unknown")), Some(&claude));
        let selected_copies = [(toggle_key("o/a", "alpha"), codex.destination_id.clone())].into();
        let data = SourceDestinations { selected_copies: Some(&selected_copies), ..SourceDestinations::default() };
        let s = source_with_destination_fixture(&data, false, vec![row], 344);
        fits_in(&s, 344);
        assert_unique_ids(&s);
        let chooser = item(&s, id::SKILL + id::COPY_PART);
        assert_eq!(hit(chooser.id), Hit::Skill(0, Part::Copy));
        assert_eq!(chooser.text, "Copy to repair\nCodex copy");
        let label = s.decos.iter().find(|d| deco_text(d) == "Copy to repair").map(deco_at).expect("a visible label");
        assert!(label[1] + label[3] <= chooser.at[1], "the label {label:?} sits above the chooser {:?}", chooser.at);
        let Look::CopyCombo { choices, selected, .. } = &chooser.look else { panic!("no copy chooser") };
        assert_eq!(choices.iter().map(|c| c.label.as_str()).collect::<Vec<_>>(), ["Claude Code copy", "Codex copy"]);
        assert_eq!(choices[*selected].destination_id, codex.destination_id);
        assert_eq!(choices[*selected].lane, codex.lane);
        assert_eq!(choices[*selected].witness, codex.witness);
        assert!(item(&s, id::SKILL).text.starts_with("alpha\n2 destinations need attention\n"));
        assert!(s.items.iter().all(|i| i.id != id::SKILL + 2));
        assert_eq!(item(&s, id::SKILL + 4).text, "Restore");
        assert_eq!(item(&s, id::SKILL + 5).text, "Leave it deleted");
    }

    #[test]
    fn draft_destination_view_keeps_the_preview_banner_and_never_offers_repairs() {
        let preview = location_preview(false);
        let settings = preview.source.clone();
        let input = std::sync::Arc::new(crate::app::DraftInput { ticket: 1, request: 1, text: "team/tools".into(), settings: settings.clone() });
        let mut draft = SourceDraft { input, settings, previous_preview: None, stage: DraftStage::Reviewed(preview_snapshot(preview)) };
        let sections = [(SectionKey::Kind(SourceKind::Skills), true)].into();
        let cfg = destination_fixture();
        let catalogue = cfg.destination_list();
        let make = |draft: &SourceDraft, open_destination| {
            let views = catalogue.iter().map(|d| SourceDestinationView::draft(d, &cfg, &draft.settings)).collect::<Vec<_>>();
            let p =
                PreviewPage { draft, global: &GlobalSettings::default(), default: DEFAULT_INTERVAL, now: NOW, toggled: &HashSet::new(), sections: &sections };
            source_preview_with_destinations(&p, &SourceDestinations { catalogue: &views, open_destination, selected_copies: None }, 344, &fit)
        };
        for which in [None, Some("codex")] {
            let s = make(&draft, which);
            fits_in(&s, 344);
            assert_unique_ids(&s);
            assert!(s.items.iter().any(|i| i.text.starts_with("Preview only. Nothing has been saved or installed")));
            assert!(s.items.iter().all(|i| !matches!(hit(i.id), Hit::Skill(_, Part::Action(_) | Part::Compare | Part::Copy))));
            assert!(matches!(&item(&s, id::SKILL).look, Look::Row { commands, disclosure: None, .. } if commands == &[RowCmd::CopyLink, RowCmd::OnGitHub]));
        }
        assert!(item(&make(&draft, Some("codex")), id::SOURCE_DEST_KIND).enabled);
        draft.stage = DraftStage::Loading;
        assert!(!item(&make(&draft, Some("codex")), id::SOURCE_DEST_KIND).enabled);
    }

    #[test]
    fn comparison_names_the_copy_only_when_a_destination_was_supplied() {
        let mut v = diff_of("a\n", "b\n");
        v.skill = "alpha".into();
        let Report::Ready(report) = &mut v.report else { unreachable!() };
        report.files[0].presence = Presence::OnlyHere;
        for w in [640, 900] {
            let l = diff_layout(w, 600, NAV_W);
            let s = diff_head(&v, &l, &fit);
            assert_eq!(item(&s, id::TITLE).text, "alpha");
            assert_eq!(item(&s, id::DIFF_ACTION).text, "Use the GitHub version");
            assert_eq!(item(&s, id::DIFF_ACTION + 1).text, "Keep my version");
            assert!(s.decos.iter().any(|d| deco_text(d) == "Only on this PC"));
            assert_eq!(item(&diff_files(&v, 200, &fit), id::FILE).text, "SKILL.md\nOnly on this PC");

            let named = DiffView { destination_name: Some("Codex".into()), ..v.clone() };
            let head = diff_head(&named, &l, &fit);
            fits_in(&head, w);
            assert_unique_ids(&head);
            assert_eq!(item(&head, id::TITLE).text, "Skills › alpha › Codex");
            assert_eq!(item(&head, id::DIFF_ACTION).text, "Use GitHub for Codex");
            assert_eq!(item(&head, id::DIFF_ACTION + 1).text, "Keep Codex copy");
            assert!(head.decos.iter().any(|d| deco_text(d) == "Only in Codex"));
            assert_eq!(item(&diff_files(&named, 200, &fit), id::FILE).text, "SKILL.md\nOnly in Codex");
            assert_eq!(diff_sub(&DiffView { report: Report::Loading, ..named.clone() }), "Reading the Codex copy and GitHub's version…");
            assert_eq!(diff_sub(&DiffView { report: Report::Loading, ..v.clone() }), "Reading both copies…");
        }
    }

    #[test]
    fn copilot_only_source_keeps_its_original_section_and_row_text() {
        let view = skills_view("o/a", vec![edited("alpha"), ok("beta")]);
        let legacy = page_with(&view, &source_cfg("o/a"), &HashSet::new(), &HashMap::new(), 550);
        let cfg = destination_fixture();
        let catalogue = cfg.destination_list();
        let views = source_destination_fixture(&cfg, &catalogue);
        let destinations = SourceDestinations { catalogue: &views, ..SourceDestinations::default() };
        let s = source_with_destination_fixture(&destinations, false, view.kinds[0].rows.clone(), 550);
        assert_eq!(s, legacy);
        let text = |id| item(&s, id).text.as_str();
        assert_eq!(text(id::SECTION_WHAT), "What to sync, collapsed. Skills on; Agents on; Instructions on; Plugins on");
        assert_eq!(text(id::SECTION_KIND), "Skills (2), expanded.");
        assert_eq!(text(id::SKILL), "alpha\nEdited on this PC\n\nabout alpha");
        assert_eq!(text(skill_id(1, 0)), "beta\nUp to date\n\nabout beta");
        assert_eq!(text(id::SKILL + 2), "Show changes");
        assert_eq!(text(id::SKILL + 4), "Use the GitHub version");
        assert_eq!(text(id::SKILL + 5), "Keep my version");
    }

    #[test]
    fn the_hero_says_the_most_important_thing_first() {
        let status = "Next check in 1 hour";
        let hero = |views: &[SourceView], problem: Option<&str>| hero_of(views, problem, status, false, NOW);
        let fine = skills_view("o/a", vec![ok("x"), ok("y")]);
        let other = skills_view("o/b", vec![ok("z")]);

        let got = hero(&[fine.clone(), other.clone()], None);
        assert_eq!((got.tone, got.title.as_str()), (Tone::Ok, "All skills are up to date"));
        assert_eq!(got.sub, "3 skills from 2 sources · checked 2 minutes ago · next check in 1 hour");

        let needy = skills_view("o/\u{202e}b@main : skills", vec![edited("e"), ok("z")]);
        let got = hero(&[fine.clone(), needy.clone()], None);
        assert_eq!((got.tone, got.title.as_str()), (Tone::Warn, "1 skill needs your attention"));
        assert_eq!(got.sub, "In o/\\u{202e}b · checked 2 minutes ago · next check in 1 hour", "a name from the settings is escaped");

        let got = hero(&[needy.clone(), unreadable_source("o/c"), unreadable_source("o/d")], None);
        assert_eq!(
            (got.tone, got.title.as_str(), got.sub.as_str()),
            (Tone::Err, "2 sources can’t be read", "In 2 sources · checked 2 minutes ago · next check in 1 hour")
        );

        let got = hero(std::slice::from_ref(&fine), Some("the skills folder is a file"));
        assert_eq!((got.title.as_str(), got.sub.as_str()), ("Tiny Skill Sync has a problem", "The skills folder is a file"));

        assert_eq!(hero(&[], None).title, "Add a source to start");
        assert_eq!(hero(&[SourceView { enabled: false, ..fine.clone() }], None).title, "Every repository is paused");
        let empty =
            SourceView { level: Level::Attention, status: "No skills found".to_string(), detail: Some("…".to_string()), ..skills_view("o/e", Vec::new()) };
        assert_eq!(hero(&[fine.clone(), empty], None).title, "1 source needs your attention");
        let fresh = SourceView { last_check: None, ..skills_view("o/f", Vec::new()) };
        assert_eq!(
            hero(&[fresh], None),
            Hero { tone: Tone::Off, glyph: glyph::SYNC, title: "Waiting for the first check".to_string(), sub: "next check in 1 hour".to_string() }
        );

        let busy = hero_of(&[fine, needy], None, "Checking for updates…", true, NOW);
        assert_eq!(
            (busy.title.as_str(), busy.sub.as_str()),
            ("1 skill needs your attention", "Checking for updates…"),
            "news replaces the summary, not the title"
        );
    }

    #[test]
    fn issue7_dashboard_waits_for_both_same_repo_sources() {
        let mut sources = [
            source_view("team/tools@main : agents", vec![kind_view(SourceKind::Agents, "agents", vec![ok("review.agent.md")])]),
            source_view("team/tools@main : rules", vec![kind_view(SourceKind::Instructions, "rules", vec![ok("style.instructions.md")])]),
        ];
        let complete = hero_of(&sources, None, "", false, NOW);
        assert_eq!(complete.tone, Tone::Ok, "both sources checked: {complete:?}");

        sources[1].last_check = None;
        sources[1].status = "Not checked yet".into();
        sources[1].kinds[0].rows.clear();
        let partial = hero_of(&sources, None, "", false, NOW);
        assert!(partial.tone != Tone::Ok && partial.title != complete.title, "one source checked: {partial:?}; both checked: {complete:?}");
    }

    /// Source `o/fixtures` with a lane for every type, all on.
    fn fixtures_cfg() -> Config {
        let mut cfg = Config::default();
        let (id, lanes) = crate::sources::allocate_source_ids("fixtures", &mut cfg.taken_ids());
        cfg.add_source_config(SourceConfig { id, repo: "o/fixtures".into(), path: String::new(), branch: "main".into(), lanes, ..SourceConfig::default() })
            .unwrap();
        cfg
    }

    /// A board after one check of every lane of `o/fixtures` that ended with `outcome`. A check that got an answer read
    /// a listing with these skills and agents in it, all up to date, and nothing else.
    fn fixtures_board(cfg: &Config, outcome: crate::engine::Outcome, skills: &[&str], agents: &[&str]) -> Board {
        use crate::engine::{ApplyResult, Outcome, RepoReport, SkillReport, SyncReport};
        let answered = !matches!(outcome, Outcome::Failed(_));
        let lane = |id: &str, names: &[&str]| RepoReport {
            repo_id: id.to_string(),
            label: "o/fixtures@main".to_string(),
            outcome: outcome.clone(),
            skills: names
                .iter()
                .map(|n| SkillReport { name: n.to_string(), verdict: crate::reconcile::Verdict::InSync, result: ApplyResult::NotApplicable })
                .collect(),
            plugins: Vec::new(),
            rejected: Vec::new(),
            stats: crate::verify::Stats::default(),
            downloaded: 0,
            finished_at: NOW - 120,
            lists_nothing: answered && names.is_empty(),
            copies: Vec::new(),
        };
        let repos = vec![lane("fixtures", skills), lane("fixtures-agents", agents), lane("fixtures-instructions", &[]), lane("fixtures-plugins", &[])];
        let found = [skills.len() as u32, agents.len() as u32, 0, 0];
        let summary = crate::inventory::Summary { found, installable: found, ..Default::default() };
        let seen = if answered { vec![("fixtures".to_string(), crate::seen::Seen { summary, ..Default::default() })] } else { Vec::new() };
        let mut board = Board::new();
        board.note_source_sync(&SyncReport { repos, notes: Vec::new(), warnings: Vec::new(), seen }, NOW, cfg);
        board
    }

    #[test]
    fn issue8_the_hero_counts_one_skills_only_source_as_one_source() {
        let cfg = fixtures_cfg();
        let board = fixtures_board(&cfg, crate::engine::Outcome::Unchanged, &["alpha", "beta", "gamma"], &[]);
        let got = hero_of(&board.source_views(&cfg, NOW), None, "Next check in 1 hour", false, NOW);
        assert_eq!((got.tone, got.title.as_str()), (Tone::Ok, "All skills are up to date"), "{got:?}");
        assert_eq!(got.sub.split(" · ").next(), Some("3 skills from 1 source"), "{got:?}");
    }

    #[test]
    fn issue8_the_hero_counts_one_mixed_source_as_one_source_with_all_its_items() {
        let cfg = fixtures_cfg();
        let board = fixtures_board(&cfg, crate::engine::Outcome::Unchanged, &["alpha", "beta", "gamma"], &["review.agent.md"]);
        let got = hero_of(&board.source_views(&cfg, NOW), None, "Next check in 1 hour", false, NOW);
        assert_eq!((got.tone, got.title.as_str()), (Tone::Ok, "All items are up to date"), "types that list nothing need no attention: {got:?}");
        assert_eq!(got.sub.split(" · ").next(), Some("4 items from 1 source"), "{got:?}");
    }

    #[test]
    fn issue8_the_hero_counts_one_source_that_cannot_be_read_as_one_source() {
        let cfg = fixtures_cfg();
        let failure = crate::engine::Failure { kind: crate::github::FailureKind::Network, message: "no network".to_string(), retry_at: None, need: None };
        let board = fixtures_board(&cfg, crate::engine::Outcome::Failed(failure), &[], &[]);
        let got = hero_of(&board.source_views(&cfg, NOW), None, "Next check in 1 hour", false, NOW);
        assert_eq!((got.tone, got.title.as_str()), (Tone::Err, "1 source can’t be read"), "{got:?}");
    }

    #[test]
    fn issue8_the_hero_does_not_call_types_that_are_off_up_to_date() {
        let status = "Next check in 1 hour";
        let off = |v: SourceView| SourceView { kinds: v.kinds.into_iter().map(|k| KindView { on: false, ..k }).collect(), ..v };
        let skills_off = off(skills_view("o/a", vec![ok("x"), ok("y"), ok("z")]));
        let got = hero_of(std::slice::from_ref(&skills_off), None, status, false, NOW);
        assert_eq!((got.tone, got.glyph, got.title.as_str()), (Tone::Off, glyph::PAUSE, "Nothing is being synced"), "{got:?}");
        assert_eq!(got.sub, "Sync is off for every type found · checked 2 minutes ago · next check in 1 hour");
        let busy = hero_of(std::slice::from_ref(&skills_off), None, "Checking for updates…", true, NOW);
        assert_eq!((busy.title.as_str(), busy.sub.as_str()), ("Nothing is being synced", "Checking for updates…"));

        let agents = source_view("o/b", vec![kind_view(SourceKind::Agents, "o/b", vec![ok("review.agent.md")])]);
        let got = hero_of(&[skills_off, agents], None, status, false, NOW);
        assert_eq!((got.tone, got.title.as_str()), (Tone::Ok, "All agents are up to date"), "only what syncs is counted: {got:?}");
    }

    #[test]
    fn the_top_mark_uses_the_tray_icon_even_when_the_heading_describes_a_different_state() {
        let mark = [24, 25, 40, 40];
        use board::Health;
        for health in [Health::Ok, Health::Working, Health::Waiting, Health::NotConfigured, Health::Attention, Health::Error] {
            for tone in [Tone::Ok, Tone::Off, Tone::Warn, Tone::Err] {
                let h = Hero { tone, glyph: glyph::OK, title: "Title".to_string(), sub: "Details".to_string() };
                let s = hero(&h, health, true, 800, &fit);
                assert!(s.decos.contains(&Deco::Logo { at: mark, look: super::super::tray::look(health) }), "{health:?}: {:?}", s.decos);
                assert_eq!(s.decos.iter().filter(|d| deco_at(d) == mark).count(), 1, "no old disc or glyph remains");
                assert_eq!(item(&s, id::HERO_TITLE).text, h.title);
                assert_eq!(item(&s, id::HERO_SUB).text, h.sub);
            }
        }
    }

    #[test]
    fn the_band_covers_the_top_of_both_views_with_one_line_under_it() {
        for w in [640, 980, 1400] {
            let main = backdrop(split_layout(w, HERO_H, 480 - HERO_H, NAV_W).page[0], w, 480);
            let diff = diff_backdrop(&diff_layout(w, 480, NAV_W), w, 480);
            for (view, decos) in [("main", &main), ("diff", &diff)] {
                let find = |wanted: &Deco| decos.iter().position(|d| d == wanted);
                let paper = find(&Deco::Fill { at: [0, 0, w, HERO_H], radius: 0, fill: Role::Band, border: Role::None });
                let print = find(&Deco::BandPrint { at: [0, 0, w, HERO_H], art: BandArt::Hills });
                let line = find(&Deco::Fill { at: [0, HERO_H - 1, w, 1], radius: 0, fill: Role::BandEdge, border: Role::None });
                let layer = decos.iter().position(|d| matches!(d, Deco::Fill { fill: Role::Layer, .. }));
                let (Some(layer), Some(paper), Some(print), Some(line)) = (layer, paper, print, line) else { panic!("{view} at {w}: no band in {decos:?}") };
                assert!(layer < paper && paper < print && print < line, "{view} at {w}: the layer, paper, print and line: {decos:?}");
                assert_eq!(decos.iter().filter(|d| matches!(d, Deco::Fill { fill: Role::BandEdge, .. })).count(), 1, "{view} at {w}");
                for (k, d) in decos.iter().enumerate() {
                    let Deco::Fill { at, radius, border, .. } = d else { continue };
                    if k < paper && (*border != Role::None || *radius > 0) {
                        assert!(at[1] + radius < HERO_H - 1, "{view} at {w}: the band hides the top edge and corners of {d:?}");
                    }
                    if k > line {
                        assert!(at[1] > HERO_H, "{view} at {w}: {d:?} is drawn on the band or against its line");
                    }
                }
            }
        }
    }

    #[test]
    fn the_hero_and_the_diff_header_sit_centred_in_the_band() {
        assert_eq!(HERO_H, 90);
        let in_the_band = |s: &Surface, w: i32, what: &str| {
            fits_in(s, w);
            for i in &s.items {
                assert!(i.at[1] >= 0 && i.at[1] + i.at[3] < HERO_H, "{what} at {w}: {} ({:?}) at {:?} is not in the band", i.id, i.text, i.at);
            }
        };
        let centred = |top: i32, bottom: i32| top == HERO_H - bottom;
        let check_labels = |title: &Item, sub: &Item| {
            assert_eq!(title.look, Look::Text { font: Font::Title, ink: Role::BandText, flags: ONE_LINE });
            assert_eq!(sub.look, Look::Text { font: Font::Caption, ink: Role::BandCaption, flags: ONE_LINE });
        };
        let h = Hero {
            tone: Tone::Warn,
            glyph: glyph::WARN,
            title: "3 skills need your attention".to_string(),
            sub: "In o/a · checked 2 minutes ago · next check in 1 hour".to_string(),
        };
        for w in [640, 980, 1400] {
            let s = hero(&h, board::Health::Attention, true, w, &fit);
            in_the_band(&s, w, "the hero");
            let (title, sub, sync) = (item(&s, id::HERO_TITLE), item(&s, id::HERO_SUB), item(&s, id::SYNC));
            check_labels(title, sub);
            assert_eq!(sync.look, Look::Button { kind: Kind::BandSync, glyph: Some(glyph::SYNC) });
            assert_eq!(sync.at[2], 102, "the measured Sync now button keeps its width");
            assert_eq!([title.at[1], sub.at[1], title.at[3], sub.at[3], sync.at[1], sync.at[3]], [23, 51, 28, 16, 29, 32], "at {w}");
            assert!(centred(title.at[1], sub.at[1] + sub.at[3]) && centred(sync.at[1], sync.at[1] + sync.at[3]), "at {w}");
            let mark = [24, 25, 40, 40];
            assert!(s.decos.iter().any(|d| matches!(d, Deco::Logo { at, .. } if *at == mark)) && centred(mark[1], mark[1] + mark[3]));

            let l = diff_layout(w, 480, NAV_W);
            assert!(l.files_card[1] > HERO_H && l.code_card[1] > HERO_H, "at {w}: the cards start below the band");
            let choices = diff_of("a\n", "b\n");
            let preview = DiffView { preview: true, ..choices.clone() };
            for (what, v) in [("the diff header", &choices), ("the preview header", &preview)] {
                let s = diff_head(v, &l, &caption_fit);
                in_the_band(&s, w, what);
                let row: Vec<&Item> = s.items.iter().filter(|i| i.id == id::BACK || matches!(hit(i.id), Hit::DiffAction(_))).collect();
                assert_eq!(row.len(), if v.preview { 1 } else { 3 }, "{what} at {w}: Back and the choices");
                let (title, sub) = (item(&s, id::TITLE), item(&s, id::SUB));
                check_labels(title, sub);
                assert_eq!(item(&s, id::BACK).at[2..], [32, 32], "{what}: unchanged Back target");
                if !v.preview && w == 640 {
                    // The sentence is too long to go beside two choices, so it goes under them.
                    assert!(row.iter().all(|i| [i.at[1], i.at[3]] == [19, 32]), "{what} at {w}: not on one row at the top: {row:?}");
                    assert_eq!((title.at[1], sub.at), (21, [56, 55, w - 80, 16]), "{what} at {w}");
                } else {
                    let on_row = |i: &&Item| [i.at[1], i.at[3]] == [29, 32] && centred(i.at[1], i.at[1] + i.at[3]);
                    assert!(row.iter().all(on_row), "{what} at {w}: not on one centred row: {row:?}");
                    assert_eq!([title.at[1], sub.at[1], sub.at[1] + sub.at[3]], [23, 51, 67], "{what} at {w}");
                    assert!(centred(title.at[1], sub.at[1] + sub.at[3]), "{what} at {w}");
                }
                for d in &s.decos {
                    let [_, y, _, dh] = deco_at(d);
                    assert!(y == title.at[1] && dh == title.at[3] || y >= DIFF_TOP, "{what} at {w}: {d:?} is beside the title or in a card's header");
                }
            }
        }
    }

    #[test]
    fn the_hero_shows_the_four_types_left_of_sync_and_drops_them_before_they_touch_the_words() {
        let short = hero_of(&[], None, "", false, NOW);
        let long = Hero { sub: "a long sentence ".repeat(12), ..short.clone() };
        for w in [980, 1400] {
            let s = hero(&short, board::Health::Ok, true, w, &caption_fit);
            let tiles: Vec<&Deco> = s.decos.iter().filter(|d| matches!(d, Deco::Glyph { ch, .. } if KINDS.iter().any(|k| kind_glyph(*k) == *ch))).collect();
            let glyphs: Vec<char> = tiles.iter().map(|d| if let Deco::Glyph { ch, .. } = d { *ch } else { unreachable!() }).collect();
            assert_eq!(glyphs, KINDS.map(kind_glyph), "the types in order at {w}");
            let boxes: Vec<Rect> = tiles.iter().map(|d| deco_at(d)).collect();
            let (sync, sub) = (item(&s, id::SYNC).at, item(&s, id::HERO_SUB));
            let end = boxes[3][0] + boxes[3][2];
            assert!(end + 16 <= sync[0], "at {w}: the types are at least 16 DIPs from Sync");
            assert!(sub.at[0] + caption_fit(&sub.text, Font::Caption, 0).0 + 16 <= boxes[0][0], "at {w}: the sentence stops before the types");
            assert!(boxes.iter().all(|b| b[1] == in_band(32) && b[1] + b[3] < HERO_H), "at {w}: centred in the band");
        }
        let s = hero(&long, board::Health::Ok, true, 980, &caption_fit);
        assert!(!s.decos.iter().any(|d| matches!(d, Deco::Glyph { ch, .. } if *ch == glyph::SKILL)), "no types when the words would touch them");
        assert!(item(&s, id::HERO_SUB).at[2] >= 600, "the words get the room instead");
    }

    // At 640 wide the sentence beside two choices had room for about half of itself, so "Nothing changes until you
    // choose" was cut off.
    #[test]
    fn the_diff_header_shows_its_whole_sentence_beside_or_under_the_choices() {
        let base = diff_of("a\n", "b\n");
        let Report::Ready(found) = &base.report else { unreachable!() };
        let ready = |on_github, here, files: &[FileChange]| Report::Ready(DiffReport { on_github, here, files: files.to_vec() });
        let reports = [
            Report::Loading,
            Report::Failed("GitHub could not be reached".to_string()),
            ready(true, true, &[]),
            ready(true, false, &found.files),
            ready(false, true, &found.files),
            ready(true, true, &found.files),
        ];
        let agents = RepoConfig { kind: SourceKind::Agents, ..base.source.clone() };
        let (mut sentences, mut tops) = (std::collections::BTreeSet::new(), std::collections::BTreeSet::new());
        for report in &reports {
            for source in [&base.source, &agents] {
                for preview in [false, true] {
                    let v = DiffView { source: source.clone(), preview, report: report.clone(), ..base.clone() };
                    for w in [640, 980, 1400] {
                        let s = diff_head(&v, &diff_layout(w, 480, NAV_W), &caption_fit);
                        fits_in(&s, w);
                        for i in &s.items {
                            assert!(i.at[1] >= 0 && i.at[1] + i.at[3] < HERO_H, "{} ({:?}) at {:?} is not in the band at {w}", i.id, i.text, i.at);
                        }
                        let sub = item(&s, id::SUB);
                        let needed = caption_fit(&sub.text, Font::Caption, 0).0;
                        assert!(needed <= sub.at[2], "at {w}, {:?} needs {needed} but has {:?}", sub.text, sub.at);
                        sentences.insert(sub.text.clone());
                        tops.insert(sub.at[1]);
                    }
                }
            }
        }
        assert_eq!(sentences.len(), 10, "every sentence the header can show: {sentences:?}");
        assert_eq!(tops.into_iter().collect::<Vec<_>>(), [51, 55], "both the centred and the stacked header");
    }

    /// A source with all four types: three skills, an agent, instructions that do not sync and a plugin to approve.
    fn four_types() -> SourceView {
        let approve = Row { plugin: Some(board::PluginDetails::default()), ..row("p", Level::Attention, "Needs your approval", vec![Action::ApprovePlugin]) };
        source_view(
            "o/a",
            vec![
                KindView { found: Some(3), ..kind_view(SourceKind::Skills, "o/a", vec![ok("x")]) },
                KindView { found: Some(1), ..kind_view(SourceKind::Agents, "o/a-agents", vec![ok("r.agent.md")]) },
                KindView { on: false, ..kind_view(SourceKind::Instructions, "o/a-instructions", vec![ok("s.instructions.md")]) },
                kind_view(SourceKind::Plugins, "o/a-plugins", vec![approve]),
            ],
        )
    }

    /// A list of one source at width `w`, as `caption_fit` measures it: that source's entry, and what it draws.
    fn entry_in_list(v: &SourceView, w: i32) -> (Item, Vec<Deco>) {
        let s = nav(std::slice::from_ref(v), &Page::Activity, w, 600, &caption_fit);
        let entry = item(&s, id::NAV_REPO).clone();
        let Look::Source { parts, .. } = &entry.look else { panic!("{:?}", entry.look) };
        let parts = parts.clone();
        (entry, parts)
    }

    /// What an entry draws is inside it. The only things that share a place are a chip and what is written on it; no
    /// text or icon touches another, and no chip another chip.
    fn assert_entry_is_tidy(entry: &Item, parts: &[Deco], at: &str) {
        let [_, _, w, h] = entry.at;
        let apart = |a: Rect, b: Rect| a[0] + a[2] <= b[0] || b[0] + b[2] <= a[0] || a[1] + a[3] <= b[1] || b[1] + b[3] <= a[1];
        let within = |a: Rect, b: Rect| a[0] >= b[0] && a[1] >= b[1] && a[0] + a[2] <= b[0] + b[2] && a[1] + a[3] <= b[1] + b[3];
        for (k, d) in parts.iter().enumerate() {
            let a = deco_at(d);
            assert!(a[2] > 0 && a[3] > 0 && within(a, [0, 0, w, h]), "{d:?} is outside the {w}x{h} entry at {at}");
            for e in &parts[k + 1..] {
                let b = deco_at(e);
                let fine = match (d, e) {
                    (Deco::Fill { .. }, Deco::Fill { .. }) => apart(a, b),
                    (Deco::Fill { .. }, _) => apart(a, b) || within(b, a),
                    (_, Deco::Fill { .. }) => apart(a, b) || within(a, b),
                    _ => apart(a, b),
                };
                assert!(fine, "{d:?} and {e:?} collide at {at}");
            }
        }
    }

    /// The first line of an entry: the owner's text when it is shown, and the repository's.
    fn title_of(parts: &[Deco]) -> (Option<&Deco>, &Deco) {
        let find = |font: Font| parts.iter().find(|d| matches!(d, Deco::Text { font: f, .. } if *f == font));
        (find(Font::Body), find(Font::Strong).expect("the repository"))
    }

    #[test]
    fn the_list_has_one_entry_per_source_with_a_chip_per_type() {
        let v = four_types();
        assert_eq!(nav_name(&v), "o/a, main, skills. Skills 3, Agents 1, Instructions: Sync off, Plugins 1 (needs approval). Up to date");
        let page = Page::Repo("o/a".to_string());
        for w in [300, 400] {
            let s = nav(std::slice::from_ref(&v), &page, w, 600, &caption_fit);
            fits_in(&s, w);
            let entry = item(&s, id::NAV_REPO);
            assert_eq!(entry.at[3], item(&s, id::NAV_ADD).at[3], "a source is one navigation row");
            assert_eq!(entry.at[1], 5, "no heading or reserved heading space");
            assert!(!s.items.iter().any(|i| i.text == "Sources"));
            assert_eq!(entry.text, nav_name(&v), "the window text spells out what the chips show");
            let Look::Source { selected: true, parts, .. } = &entry.look else { panic!("{:?}", entry.look) };
            let icons: Vec<(char, Rect)> = parts
                .iter()
                .filter_map(|d| match d {
                    Deco::Glyph { ch, at, .. } if *ch != glyph::WARN => Some((*ch, *at)),
                    _ => None,
                })
                .collect();
            assert_eq!(icons.iter().map(|i| i.0).collect::<Vec<_>>(), [glyph::SKILL, glyph::AGENT, glyph::INSTRUCTION, glyph::PLUGIN]);
            let labels: Vec<&str> = parts
                .iter()
                .filter_map(|d| match d {
                    Deco::Text { text, font: Font::Caption, .. } => Some(text.as_str()),
                    _ => None,
                })
                .collect();
            assert_eq!(labels, ["3", "1", "off", "1"], "a source that is up to date needs no status word");
            assert_eq!(parts.iter().filter(|d| matches!(d, Deco::Glyph { ch: glyph::WARN, .. })).count(), 1, "the plugin to approve is marked");
            assert_entry_is_tidy(entry, parts, &w.to_string());
            let lines: HashSet<i32> = parts.iter().map(|d| deco_at(d)[1]).collect();
            assert_eq!(lines.len(), 1, "name and chips share a single line ({w})");
            assert!(!parts.iter().any(|d| matches!(d, Deco::Text { text, .. } if text.contains("main") || text.contains("skills"))));
            assert_eq!(item(&s, id::NAV_ADD).at[1], entry.at[1] + entry.at[3], "rows meet without a dead strip");
        }

        let fresh = SourceView {
            last_check: None,
            status: "Not checked yet".to_string(),
            branch: String::new(),
            folder: String::new(),
            ..source_view("o/b", Vec::new())
        };
        assert_eq!(nav_name(&fresh), "o/b, default branch, whole repository. Not checked yet");
        let s = nav(std::slice::from_ref(&fresh), &Page::Activity, NAV_W, 600, &fit);
        let Look::Source { parts, selected: false, .. } = &item(&s, id::NAV_REPO).look else { panic!() };
        assert!(!parts.iter().any(|d| matches!(d, Deco::Glyph { .. } | Deco::Fill { .. })), "no chips before the first listing");
        assert!(parts.iter().any(|d| matches!(d, Deco::Text { text, .. } if text == "Not checked yet")));
        assert_eq!(item(&s, id::NAV_ADD).text, "Add source");
    }

    #[test]
    fn narrow_source_entries_shorten_the_name_and_keep_counts_warnings_and_the_full_label() {
        for wide_counts in [false, true] {
            for status in ["Disabled", "Needs attention (2)"] {
                let mut v = SourceView { status: status.into(), repo: "owner/a-very-long-repository-name".into(), ..four_types() };
                if wide_counts {
                    for k in &mut v.kinds {
                        k.found = Some(u32::MAX);
                    }
                }
                let needed = caption_fit(status, Font::Caption, 0).0;
                for w in MIN_LIST_W - 17..=400 {
                    let (entry, parts) = entry_in_list(&v, w);
                    assert_eq!(entry.at[3], ENTRY_H);
                    assert_eq!(entry.text, nav_name(&v), "no information is lost from the tooltip or accessible name");
                    assert_entry_is_tidy(&entry, &parts, &format!("{w} wide with {status:?}"));
                    let (_, name) = title_of(&parts);
                    assert!(parts.iter().all(|d| deco_at(d)[1] == deco_at(name)[1]));
                    assert!(parts.iter().any(|d| matches!(d, Deco::Glyph { ch: glyph::WARN, .. })), "overflow never hides a warning at {w}");
                    let said = parts.iter().find(|d| matches!(d, Deco::Text { text, .. } if text == status));
                    if let Some(said) = said {
                        assert!(deco_at(said)[2] >= needed, "the visible status fits at {w}: {said:?}");
                    }
                    if w == MIN_LIST_W {
                        assert!(deco_at(name)[2] < caption_fit("a-very-long-repository-name", Font::Strong, 0).0);
                        assert!(matches!(name, Deco::Text { flags, .. } if flags & DT_END_ELLIPSIS != 0));
                        assert!(parts.iter().any(|d| matches!(d, Deco::Text { text, .. } if text.starts_with('+'))), "hidden types are signposted");
                    }
                }
            }
        }
    }

    #[test]
    fn optional_status_never_displaces_a_type_count() {
        let plain = four_types();
        let busy = SourceView { status: "Needs attention (2)".into(), ..plain.clone() };
        for w in MIN_LIST_W..=400 {
            let icons = |v| entry_in_list(v, w).1.into_iter().filter(|d| matches!(d, Deco::Glyph { .. })).count();
            assert_eq!(icons(&plain), icons(&busy), "count chips at {w} DIPs");
        }
    }

    #[test]
    fn an_entry_names_the_repository_in_strong_type_and_its_owner_gives_way_first() {
        let named = |repo: &str| source_view(repo, Vec::new());
        let (_, parts) = entry_in_list(&named("owner/repository"), 400);
        let (owner, name) = title_of(&parts);
        let owner = owner.expect("an owner");
        assert_eq!((deco_text(owner).as_str(), deco_text(name).as_str()), ("owner/", "repository"));
        assert!(matches!(owner, Deco::Text { ink: Role::Text2, .. }), "the owner is dimmed");
        assert!(matches!(name, Deco::Text { ink: Role::Text, .. }), "the repository has the full ink");
        assert_eq!(deco_at(owner)[0] + deco_at(owner)[2], deco_at(name)[0], "the repository follows its owner");
        assert_eq!(deco_at(owner)[1], deco_at(name)[1]);

        // The room is for the repository first: the owner shortens, then goes, and only then is the repository cut.
        let long = named("organization/a-long-repository-name");
        let name_w = caption_fit("a-long-repository-name", Font::Strong, 0).0;
        let owner_w = caption_fit("organization/", Font::Body, 0).0;
        let mut owners = Vec::new();
        for w in MIN_LIST_W..=400 {
            let (_, parts) = entry_in_list(&long, w);
            let (owner, name) = title_of(&parts);
            let shown = owner.map_or(0, |o| deco_at(o)[2]);
            if owner.is_some() {
                assert!(deco_at(name)[2] >= name_w, "at {w} the repository is cut while its owner is shown");
                assert!(shown >= owner_w || w - ENTRY_LEFT - ENTRY_RIGHT - name_w >= MIN_OWNER, "at {w} the owner has too little room to be shown");
            } else {
                assert_eq!(deco_text(name), "a-long-repository-name");
                assert_eq!(deco_at(name), [ENTRY_LEFT, ENTRY_TOP, w - ENTRY_LEFT - ENTRY_RIGHT, ENTRY_LINE_H], "the repository has the whole line");
            }
            owners.push(shown);
        }
        assert!(owners.windows(2).all(|pair| pair[0] <= pair[1]), "a wider list never shows less of the owner: {owners:?}");
        assert_eq!(owners[0], 0, "the narrowest list shows the repository alone");
        assert!(owners.iter().any(|&shown| shown > 0 && shown < owner_w), "the owner shortens before it goes");
        assert!(owners.last().is_some_and(|&shown| shown >= owner_w), "and a wide list shows all of it");

        for plain in ["monorepo", "/x", "o/"] {
            let (_, parts) = entry_in_list(&named(plain), 400);
            let (owner, name) = title_of(&parts);
            assert!(owner.is_none(), "{plain:?} has no owner to show");
            assert_eq!(deco_text(name), plain);
            assert!(matches!(name, Deco::Text { font: Font::Strong, ink: Role::Text, .. }));
        }
        let (_, parts) = entry_in_list(&named("ow\u{202e}ner/re\u{202e}po"), 400);
        assert!(parts.iter().all(|d| !deco_text(d).contains('\u{202e}')), "the text is made printable");
    }

    /// The owner's text is cut here, not by the painter, which would leave a gap of its own size after the letters.
    #[test]
    fn a_shortened_owner_is_cut_by_the_page_and_the_repository_follows_it_by_one_space() {
        let repo = source_view("organization/a-long-repository-name", Vec::new());
        for per in [5, 7, 9] {
            // As in a real font, a space is narrower than a letter and a bold letter is wider, so measuring the wrong
            // one shows.
            let by = |text: &str, font: Font, width: i32| {
                let letter = if font == Font::Strong { per + 2 } else { per };
                let w: i32 = text.chars().map(|c| if c == ' ' { per / 2 } else { letter }).sum();
                let lh = line_height(font);
                if width <= 0 { (w, lh) } else { (w.min(width), ((w + width - 1) / width).max(1) * lh) }
            };
            let (space, name_w) = (by(" ", Font::Body, 0).0, by("a-long-repository-name", Font::Strong, 0).0 + 1);
            let (mut whole, mut cut, mut dropped) = (0, 0, 0);
            for w in MIN_LIST_W..=520 {
                let room = w - ENTRY_LEFT - ENTRY_RIGHT;
                let s = nav(std::slice::from_ref(&repo), &Page::Activity, w, 600, &by);
                let Look::Source { parts, .. } = &item(&s, id::NAV_REPO).look else { panic!() };
                let (owner, name) = title_of(parts);
                let case = format!("{per} DIPs a letter, {w} wide");
                let want = {
                    let width = |text: &str| by(text, Font::Body, 0).0;
                    let owner_room = room - name_w;
                    let fits_whole = width("organization/") + 1 + name_w <= room;
                    let shortened = (1..12).rev().map(|kept| format!("{}…", &"organization"[..kept])).find(|cut| width(cut) <= owner_room - space);
                    if fits_whole {
                        Some("organization/".to_string())
                    } else if owner_room >= MIN_OWNER {
                        shortened
                    } else {
                        None
                    }
                };
                let Some(owner) = owner else {
                    assert_eq!(want, None, "an owner that fits is shown: {case}");
                    assert_eq!(deco_at(name), [ENTRY_LEFT, ENTRY_TOP, room, ENTRY_LINE_H], "the repository has the whole line: {case}");
                    dropped += 1;
                    continue;
                };
                let (text, [x, _, box_w, _]) = (deco_text(owner), deco_at(owner));
                let drawn = by(&text, Font::Body, 0).0;
                assert_eq!(box_w, drawn + 1, "{text:?} needs {drawn} and its box is {box_w}, so the painter cuts it, or leaves a gap, at {case}");
                assert_eq!(Some(&text), want.as_ref(), "{case}");
                let [name_x, _, name_room, _] = deco_at(name);
                assert_eq!(name_x + name_room, ENTRY_LEFT + room, "the repository has what is left of the line: {case}");
                assert!(name_room >= name_w, "the repository is whole: {case}");
                assert!([owner, name].iter().all(|d| matches!(d, Deco::Text { flags, .. } if *flags == ONE_LINE)), "the title is one line: {case}");
                if text.ends_with('/') {
                    whole += 1;
                    assert_eq!(name_x, x + box_w, "the slash is what separates the repository from its owner: {case}");
                } else {
                    cut += 1;
                    assert_eq!(name_x, x + drawn + space, "the repository starts one space after the letters that are drawn: {case}");
                }
            }
            assert!(whole > 0 && cut > 0 && dropped > 0, "every case is met ({per} DIPs a letter): {whole} whole, {cut} cut, {dropped} dropped");
        }
    }

    #[test]
    fn every_source_entry_has_one_height_whatever_it_shows() {
        let fresh = SourceView { last_check: None, status: "Not checked yet".to_string(), ..source_view("o/fresh", Vec::new()) };
        let paused = SourceView { enabled: false, status: "Disabled".to_string(), ..four_types() };
        let long = skills_view("AngelosP/tiny-skill-sync-fixtures-with-a-long-name", vec![ok("x")]);
        let sources = [four_types(), fresh, unreadable_source("o/broken"), paused, skills_view("monorepo", vec![ok("x")]), long];
        for w in [MIN_LIST_W, NAV_W, 400] {
            let s = nav(&sources, &Page::Activity, w, 600, &caption_fit);
            fits_in(&s, w);
            let entries: Vec<&Item> = s.items.iter().filter(|i| matches!(i.look, Look::Source { .. })).collect();
            assert_eq!(entries.len(), sources.len());
            assert!(entries.iter().all(|e| e.at[3] == ENTRY_H), "at {w}: {:?}", entries.iter().map(|e| e.at[3]).collect::<Vec<_>>());
            for (pair, v) in entries.windows(2).zip(&sources) {
                assert_eq!(pair[1].at[1], pair[0].at[1] + ENTRY_H, "{} is followed by the next entry", v.repo);
            }
            let last = entries.last().expect("entries");
            assert!(item(&s, id::NAV_ADD).at[1] >= last.at[1] + last.at[3], "Add source is under the last entry");
        }
    }

    #[test]
    fn a_type_that_needs_the_user_has_a_warm_chip_that_is_kept_before_the_calm_ones() {
        let (_, parts) = entry_in_list(&four_types(), 400);
        let fills: Vec<(Role, Role)> = parts
            .iter()
            .filter_map(|d| match d {
                Deco::Fill { fill, border, .. } => Some((*fill, *border)),
                _ => None,
            })
            .collect();
        assert_eq!(
            fills,
            [(Role::Ctl, Role::CtlBorder), (Role::Ctl, Role::CtlBorder), (Role::WarnBg, Role::CtlBorder)],
            "skills and agents, then the plugin to approve; instructions that are off have no chip"
        );
        let warm: Vec<char> = parts
            .iter()
            .filter_map(|d| match d {
                Deco::Glyph { ch, ink: Role::Warn, .. } => Some(*ch),
                _ => None,
            })
            .collect();
        assert_eq!(warm, [glyph::PLUGIN, glyph::WARN], "the plugin's icon and the sign share the warm ink");
        assert!(parts.iter().any(|d| matches!(d, Deco::Text { text, ink: Role::Warn, .. } if text == "1")));
        assert!(parts.iter().any(|d| matches!(d, Deco::Text { text, ink: Role::Text3, .. } if text == "off")), "a type that is off is muted");
        assert!(parts.iter().any(|d| matches!(d, Deco::Glyph { ch, ink: Role::Text3, .. } if *ch == glyph::INSTRUCTION)));

        // With little room the types that need the user stay, and the others are counted in a chip of their own.
        let v = SourceView { repo: "owner/a-long-repository-name".into(), status: "Disabled".to_string(), ..four_types() };
        let mut hidden = 0;
        for w in MIN_LIST_W..=400 {
            let (entry, parts) = entry_in_list(&v, w);
            assert_entry_is_tidy(&entry, &parts, &w.to_string());
            let warm_chip = parts.iter().any(|d| matches!(d, Deco::Glyph { ch, ink: Role::Warn, .. } if *ch == glyph::PLUGIN));
            if warm_chip {
                continue;
            }
            hidden += 1;
            let fills: Vec<Role> = parts.iter().filter_map(|d| if let Deco::Fill { fill, .. } = d { Some(*fill) } else { None }).collect();
            assert_eq!(fills, [Role::WarnBg], "at {w} no calm chip is kept in front of the warning, which the count carries");
            assert!(parts.iter().any(|d| matches!(d, Deco::Text { text, .. } if text == "+4")));
            assert!(parts.iter().any(|d| matches!(d, Deco::Glyph { ch: glyph::WARN, .. })));
        }
        assert!(hidden > 0, "the narrowest list has no room for the plugin's chip beside the name");
    }

    #[test]
    fn a_source_that_is_up_to_date_has_no_status_text_and_every_other_state_says_so() {
        let healthy = skills_view("o/a", vec![ok("x")]);
        for w in [MIN_LIST_W, NAV_W, 400] {
            let (_, parts) = entry_in_list(&healthy, w);
            let words: Vec<String> = parts.iter().map(deco_text).filter(|t| !t.is_empty()).collect();
            assert_eq!(words, ["o/", "a", "1"], "only the repository and the count are written, the dot says the rest ({w})");
        }
        for (status, level, ink) in [
            ("Needs attention (2)", Level::Attention, Role::Warn),
            ("Not found", Level::Error, Role::Err),
            ("Not checked yet", Level::Ok, Role::Text2),
            ("Disabled", Level::Ok, Role::Text2),
            ("Changes pending", Level::Ok, Role::Text2),
        ] {
            let v = SourceView { status: status.to_string(), level, ..healthy.clone() };
            let (_, parts) = entry_in_list(&v, 400);
            let said = parts.iter().find(|d| deco_text(d) == status).unwrap_or_else(|| panic!("{status:?} is not said"));
            assert!(matches!(said, Deco::Text { font: Font::Caption, ink: i, .. } if *i == ink), "{status:?}: {said:?}");
        }
    }

    #[test]
    fn source_marks_use_the_soft_check_dot_only_when_synced() {
        let synced = skills_view("o/a", vec![ok("x")]);
        let mark_of = |v: &SourceView| {
            let (entry, _) = entry_in_list(v, NAV_W);
            let Look::Source { mark, .. } = &entry.look else { panic!("{:?}", entry.look) };
            *mark
        };
        let enabled = [
            ("checked and fine", synced.clone(), Mark::Dot(Tone::Ok)),
            ("asking for attention", SourceView { level: Level::Attention, ..synced.clone() }, Mark::Dot(Tone::Warn)),
            ("in error", SourceView { level: Level::Error, ..synced.clone() }, Mark::Dot(Tone::Err)),
            ("not checked yet", SourceView { last_check: None, ..synced.clone() }, Mark::Glyph(glyph::SYNC, Role::Text2)),
            ("in error on its first check", SourceView { level: Level::Error, last_check: None, ..synced.clone() }, Mark::Dot(Tone::Err)),
        ];
        for (state, v, want) in enabled {
            assert_eq!(mark_of(&v), want, "an enabled source that is {state}");
        }
        for level in [Level::Ok, Level::Attention, Level::Error] {
            for last_check in [Some(NOW - 120), None] {
                let paused = SourceView { enabled: false, level, last_check, ..synced.clone() };
                assert_eq!(mark_of(&paused), Mark::Dot(Tone::Off), "a paused source at {level:?}, last checked {last_check:?}, has the calm dot");
            }
        }
    }

    /// Every text a surface shows, in its controls and drawn on it.
    fn all_text(s: &Surface) -> Vec<String> {
        let drawn = s.decos.iter().filter_map(|d| match d {
            Deco::Text { text, .. } => Some(text.clone()),
            _ => None,
        });
        s.items.iter().map(|i| i.text.clone()).chain(drawn).collect()
    }

    #[test]
    fn a_sources_page_groups_its_items_by_type_and_each_row_leads_to_its_lane() {
        let mut v = four_types();
        v.kinds[0].rows.push(edited("y"));
        v.kinds[0].filtered = 2;
        v.kinds[1].notes.push(crate::inventory::SummaryNote {
            kind: Some(SourceKind::Agents),
            path: "x/b.agent.md".into(),
            reason: "the name is taken".into(),
        });
        v.notes.push(crate::inventory::SummaryNote { kind: None, path: "AGENTS.md".into(), reason: "it is never synced".into() });
        v.more_notes = 3;
        let mut cfg = source_cfg("o/a");
        cfg.lanes = cfg
            .lanes
            .with(SourceKind::Agents, "o/a-agents".into())
            .with(SourceKind::Instructions, "o/a-instructions".into())
            .with(SourceKind::Plugins, "o/a-plugins".into());
        for w in [344, 900] {
            let s = page_of(&v, &cfg, &HashSet::new(), w);
            fits_in(&s, w);
            let heads: Vec<(i32, &str)> = s
                .items
                .iter()
                .filter_map(|item| match &item.look {
                    Look::Section { title, .. } => {
                        let name = title.split_once(" (")?.0;
                        ["Skills", "Agents", "Instructions", "Plugins"].contains(&name).then_some((item.at[1], name))
                    }
                    _ => None,
                })
                .collect();
            assert_eq!(heads.iter().map(|h| h.1).collect::<Vec<_>>(), ["Skills", "Agents", "Instructions", "Plugins"]);
            assert!(heads.windows(2).all(|p| p[0].0 < p[1].0), "in that order down the page");
            let text = all_text(&s);
            assert!(text.iter().any(|t| t.contains("Skills (3)")));
            assert!(text.iter().any(|t| t.contains("Instructions (1 · Sync off)")));
            for expected in
                ["2 skipped by folder rules", "Not synced: x/b.agent.md: the name is taken", "Never synced: AGENTS.md: it is never synced", "and 3 more"]
            {
                assert!(text.iter().any(|t| t == expected), "{expected:?} is not in {text:?}");
            }
            assert!(!text.iter().any(|t| t.contains("Skills [")), "the sub line does not name a lane");
            // Rows are numbered across the sections.
            assert!(item(&s, skill_id(2, 0)).text.starts_with("r.agent.md\n"));
            assert!(item(&s, skill_id(3, 0)).text.starts_with("s.instructions.md\nUp to date"));
            assert!(matches!(&item(&s, skill_id(3, 0)).look, Look::Row { commands, .. } if commands.is_empty()), "a type that is off offers no comparison");
            assert_eq!(item(&s, skill_id(4, 4)).text, "Approve");
        }
        let (k, r) = row_at(&v, 2).unwrap();
        assert_eq!((k.lane.as_str(), r.name.as_str()), ("o/a-agents", "r.agent.md"));
        let (k, r) = row_at(&v, 4).unwrap();
        assert_eq!((k.kind, r.name.as_str()), (SourceKind::Plugins, "p"));
        assert!(row_at(&v, 5).is_none());
        assert_eq!(row_index(&v, "o/a-plugins", "p"), Some(4));
        assert_eq!(row_index(&v, "o/a", "r.agent.md"), None, "a name is looked for in its own lane");
        let lane = lane_config(&cfg, SourceKind::Agents, "o/a-agents");
        assert_eq!((lane.id.as_str(), lane.kind, lane.source.as_str(), lane.path.as_str()), ("o/a-agents", SourceKind::Agents, "o/a", "skills"));
    }

    #[test]
    fn what_to_sync_offers_the_default_on_and_off_for_every_type() {
        let v = skills_view("o/a", vec![ok("x")]);
        let mut cfg = source_cfg("o/a");
        cfg.types.set(SourceKind::Agents, false);
        for w in [344, 900] {
            let s = page_of(&v, &cfg, &HashSet::new(), w);
            fits_in(&s, w);
            assert_eq!(item(&s, id::SOURCE_TYPE).text, "Sync skills\nDefault (On)");
            assert_eq!(item(&s, id::SOURCE_TYPE + 1).text, "Sync agents\nOff");
            assert_eq!(item(&s, id::SOURCE_TYPE + 3).look, Look::Combo { items: vec!["Default (On)".into(), "On".into(), "Off".into()] });
            assert_eq!(item(&s, id::REPO_ITEMS).look, Look::Combo { items: vec!["Default (skip)".into(), "Include".into(), "Skip".into()] });
            assert_eq!(item(&s, id::FOLDER_RULES).text, "Folder rules…");
            assert_eq!(item(&s, id::FOLDER_RULES_TEXT).text, "Skips the ignored folders set in Settings.");
        }
        assert_eq!(source_choice(id::SOURCE_TYPE + 2, "Off"), Some(SourceEdit::Type(SourceKind::Instructions, Some(false))));
        assert_eq!(source_choice(id::SOURCE_TYPE + 1, "Default (On)"), Some(SourceEdit::Type(SourceKind::Agents, None)));
        assert_eq!(source_choice(id::REPO_ITEMS, "Include"), Some(SourceEdit::RepoItems(Some(true))));
        assert_eq!(source_choice(id::SOURCE_TYPE + 4, "On"), None);
        source_choice(id::SOURCE_TYPE + 2, "Off").unwrap().apply(&mut cfg);
        source_choice(id::SOURCE_TYPE + 1, "Default (Off)").unwrap().apply(&mut cfg);
        source_choice(id::REPO_ITEMS, "Skip").unwrap().apply(&mut cfg);
        let expected = crate::sources::TypeOverrides { instructions: Some(false), ..Default::default() };
        assert_eq!((cfg.types, cfg.include_repo_items), (expected, Some(false)));

        assert_eq!(folder_rules(" a,, b ", "c"), Ok(SourceEdit::FolderRules { add: vec!["a".into(), "b".into()], allow: vec!["c".into()] }));
        assert!(folder_rules("a", "A").is_err(), "a name cannot be skipped and never skipped");
        assert!(folder_rules("a/b", "").is_err());
        assert!(parse_folders("x, x").is_err());
        folder_rules("tests", "examples").unwrap().apply(&mut cfg);
        assert_eq!(folder_rules_text(&cfg), "Also skips: tests. Never skips: examples.");
    }

    #[test]
    fn a_section_header_is_a_card_only_while_closed_and_the_type_headers_have_their_icons() {
        let mut v = four_types();
        v.notes.push(crate::inventory::SummaryNote { kind: None, path: "AGENTS.md".into(), reason: "it is never synced".into() });
        let mut cfg = source_cfg("o/a");
        cfg.types.set(SourceKind::Agents, false);
        let marks = vec![(glyph::SKILL, Role::Text), (glyph::AGENT, Role::Text3), (glyph::INSTRUCTION, Role::Text), (glyph::PLUGIN, Role::Text)];
        for w in [344, 900] {
            for open in [false, true] {
                let s = page_with(&v, &cfg, &HashSet::new(), &HashMap::from([(SectionKey::WhatToSync, open)]), w);
                fits_in(&s, w);
                let (head, skills) = (item(&s, id::SECTION_WHAT), item(&s, id::SECTION_KIND));
                let [x, y, hw, hh] = head.at;
                assert_eq!([x, hw, hh], [PAD_X, w - 2 * PAD_X, if open { 28 } else { 56 }]);
                assert_eq!((skills.at[0], skills.at[2], skills.at[3]), (x, hw - 16 - TOGGLE_W - 8, 28), "a type's header leaves room for its switch");
                let state = if open { "expanded" } else { "collapsed" };
                assert_eq!(head.text, format!("What to sync, {state}. Skills on; Agents off; Instructions on; Plugins on"));
                assert_eq!(
                    head.look,
                    Look::Section { title: "What to sync".into(), icon: glyph::SYNC, open, marks: marks.clone(), warn: false, summary: None }
                );
                for (i, kind) in KINDS.into_iter().enumerate() {
                    let look = &item(&s, id::SECTION_KIND + i as i32).look;
                    assert!(matches!(look, Look::Section { icon, .. } if *icon == kind_glyph(kind)), "{kind:?} has no icon: {look:?}");
                }
                assert!(matches!(item(&s, id::SECTION_NEVER).look, Look::Section { icon: glyph::INFO, warn: false, .. }));
                let cards: Vec<Rect> = s
                    .decos
                    .iter()
                    .filter_map(|d| match d {
                        Deco::Fill { at, fill: Role::Card, .. } => Some(*at),
                        _ => None,
                    })
                    .collect();
                let on_header = |[cx, cy, cw, ch]: Rect| cx < x + hw && x < cx + cw && cy < y + hh && y < cy + ch;
                if open {
                    assert!(!cards.iter().any(|&c| on_header(c)), "at {w}: an open header is drawn on a card: {cards:?}");
                } else {
                    assert_eq!(cards.iter().filter(|&&c| on_header(c)).collect::<Vec<_>>(), [&[x, y, hw, hh]], "at {w}: a closed header is a card of its own");
                }
                if !open {
                    assert_eq!(skills.at[1], y + hh + GAP, "at {w}: a closed What to sync is spaced like a type section");
                    assert!(!s.items.iter().any(|i| [id::SOURCE_TYPE, id::REPO_ITEMS, id::FOLDER_RULES].contains(&i.id)));
                    continue;
                }
                let card = [x, y + 32, hw, skills.at[1] - GAP - (y + 32)];
                assert!(cards.contains(&card), "at {w}: no card {card:?} under the header in {cards:?}");
                let drawn = s.decos.iter().filter_map(|d| match d {
                    Deco::Glyph { at, .. } | Deco::Text { at, .. } => Some(at[1]),
                    Deco::Fill { .. } | Deco::BandPrint { .. } | Deco::Logo { .. } => None,
                });
                let first = s.items.iter().map(|i| i.at[1]).chain(drawn).filter(|&t| t > y && t < card[1] + card[3]).min();
                assert_eq!(first, Some(y + if w == 900 { 40 } else { 48 }), "at {w}: the card's contents start 8 below its top");
            }
        }
    }

    #[test]
    fn saved_source_starts_with_its_contents_visible_and_what_to_sync_closed() {
        let mut v = four_types();
        v.notes.push(crate::inventory::SummaryNote { kind: None, path: "AGENTS.md".into(), reason: "it is never synced".into() });
        let s = page_with(&v, &source_cfg("o/a"), &HashSet::new(), &HashMap::new(), 720);
        assert!(matches!(item(&s, id::SECTION_WHAT).look, Look::Section { open: false, .. }));
        assert!(!s.items.iter().any(|i| i.id == id::SOURCE_TYPE));
        for n in [id::SECTION_KIND, id::SECTION_KIND + 1, id::SECTION_KIND + 2, id::SECTION_KIND + 3, id::SECTION_NEVER] {
            assert!(matches!(item(&s, n).look, Look::Section { open: true, .. }));
        }
        assert!(s.items.iter().any(|i| i.id == id::SKILL));
    }

    #[test]
    fn a_closed_type_that_needs_attention_warns_after_its_title() {
        let mut v = four_types();
        v.kinds[0].rows.push(edited("y"));
        v.kinds[2].rows.push(edited("z"));
        v.notes.push(crate::inventory::SummaryNote { kind: None, path: "AGENTS.md".into(), reason: "it is never synced".into() });
        let cfg = source_cfg("o/a");
        let heads = |sections: HashMap<SectionKey, bool>| {
            let s = page_with(&v, &cfg, &HashSet::new(), &sections, 720);
            fits_in(&s, 720);
            [id::SECTION_WHAT, id::SECTION_KIND, id::SECTION_KIND + 1, id::SECTION_KIND + 2, id::SECTION_KIND + 3, id::SECTION_NEVER].map(|n| {
                let i = item(&s, n);
                let Look::Section { warn, .. } = i.look else { panic!("{n} is not a section header") };
                (i.text.clone(), warn)
            })
        };
        let plugins_open = heads(HashMap::from([(SectionKey::Kind(SourceKind::Skills), false), (SectionKey::Kind(SourceKind::Instructions), false)]));
        let expected = [
            ("What to sync, collapsed. Skills on; Agents on; Instructions on; Plugins on", false),
            ("Skills (3), collapsed. Needs your attention.", true),
            ("Agents (1), expanded.", false),
            ("Instructions (2 · Sync off), collapsed.", false),
            ("Plugins (1), expanded.", false),
            ("Never synced (1), expanded.", false),
        ];
        assert_eq!(plugins_open, expected.map(|(t, w)| (t.to_string(), w)), "only a closed type that is on and needs you warns");
        let skills_open = heads(HashMap::from([(SectionKey::Kind(SourceKind::Plugins), false)]));
        assert_eq!((skills_open[1].0.as_str(), skills_open[1].1), ("Skills (3), expanded.", false));
        assert_eq!((skills_open[4].0.as_str(), skills_open[4].1), ("Plugins (1), collapsed. Needs your attention.", true));
    }

    /// The four types of a source whose "What to sync" settings are `cfg` under `global`, as the board would show them.
    fn types_following(cfg: &SourceConfig, global: &GlobalSettings) -> SourceView {
        let mut v = four_types();
        for k in &mut v.kinds {
            k.on = cfg.effective_types(global).enabled(k.kind);
        }
        v
    }

    /// What a "What to sync" list shows as a plain on or off.
    fn list_says_on(s: &Surface, kind: usize) -> bool {
        let text = &item(s, id::SOURCE_TYPE + kind as i32).text;
        matches!(text.rsplit('\n').next(), Some("On" | "Default (On)"))
    }

    #[test]
    fn each_type_header_has_a_switch_on_the_right_and_the_other_headers_have_none() {
        let mut v = four_types();
        v.notes.push(crate::inventory::SummaryNote { kind: None, path: "AGENTS.md".into(), reason: "it is never synced".into() });
        let cfg = source_cfg("o/a");
        for w in [344, 900] {
            for open in [false, true] {
                let mut sections: HashMap<SectionKey, bool> = KINDS.into_iter().map(|kind| (SectionKey::Kind(kind), open)).collect();
                sections.insert(SectionKey::NeverSynced, open);
                let s = page_with(&v, &cfg, &HashSet::new(), &sections, w);
                fits_in(&s, w);
                let right = PAD_X + w - 2 * PAD_X;
                for (i, kind) in KINDS.into_iter().enumerate() {
                    let (head, switch) = (item(&s, id::SECTION_KIND + i as i32), item(&s, id::KIND_SWITCH + i as i32));
                    let on = kind != SourceKind::Instructions;
                    assert_eq!(switch.look, Look::Toggle { on }, "{kind:?} at {w}");
                    assert_eq!(switch.text, format!("Sync {}: {}", kind.nouns().1, if on { "On" } else { "Off" }));
                    assert!(switch.enabled);
                    assert_eq!(switch.at[0] + switch.at[2], right - 16, "at {w}: {kind:?}'s switch is at the right end of its header");
                    assert_eq!(switch.at[1] + switch.at[3] / 2, head.at[1] + head.at[3] / 2, "at {w}: {kind:?}'s switch is centred in its header");
                    assert!(head.at[0] + head.at[2] <= switch.at[0], "at {w}: the header's own part stops before its switch");
                }
                let switches = s.items.iter().filter(|i| (id::KIND_SWITCH..id::KIND_SWITCH + 4).contains(&i.id)).count();
                assert_eq!(switches, 4);
                for n in [id::SECTION_WHAT, id::SECTION_NEVER] {
                    assert_eq!(item(&s, n).at[2], w - 2 * PAD_X, "at {w}: {n} has no switch to leave room for");
                }
            }
        }
    }

    #[test]
    fn a_type_switch_and_its_what_to_sync_list_always_show_and_set_the_same_thing() {
        // A list's "Default" is what the global settings say, so it is not the same as "On" when they say Off.
        for default_on in [true, false] {
            let mut global = GlobalSettings::default();
            for kind in KINDS {
                global.set_type(kind, default_on);
            }
            let sections = HashMap::from([(SectionKey::WhatToSync, true)]);
            let page = |cfg: &SourceConfig| page_under(&types_following(cfg, &global), cfg, &global, &HashSet::new(), &sections, 700);
            // From the list to the switch, from every state of the list.
            for (i, kind) in KINDS.into_iter().enumerate() {
                for (choice, on) in [(format!("Default ({})", on_off(default_on)), default_on), ("On".to_string(), true), ("Off".to_string(), false)] {
                    let mut cfg = source_cfg("o/a");
                    source_choice(id::SOURCE_TYPE + i as i32, &choice).expect("a choice of the list").apply(&mut cfg);
                    let s = page(&cfg);
                    let at = format!("{kind:?} is {choice:?} in its list, and every type is {} by default", on_off(default_on));
                    assert_eq!(item(&s, id::SOURCE_TYPE + i as i32).text, format!("Sync {}\n{choice}", kind.nouns().1), "{at}");
                    assert_eq!(item(&s, id::KIND_SWITCH + i as i32).look, Look::Toggle { on }, "{at}");
                    assert_eq!(list_says_on(&s, i), on, "{at}");
                }
            }
            // From the switch to the list: it sets On or Off itself, whatever the list had, and nothing else changes.
            for (i, kind) in KINDS.into_iter().enumerate() {
                for start in [None, Some(true), Some(false)] {
                    for on in [true, false] {
                        let mut cfg = source_cfg("o/a");
                        cfg.set_type(kind, start);
                        let before = cfg.clone();
                        type_switch(id::KIND_SWITCH + i as i32, on).expect("a type's switch").apply(&mut cfg);
                        let at = format!("{kind:?} switched {} from {start:?}, and every type is {} by default", on_off(on), on_off(default_on));
                        assert_eq!(cfg.types.get(kind), Some(on), "{at}");
                        for other in KINDS.into_iter().filter(|&other| other != kind) {
                            assert_eq!(cfg.types.get(other), before.types.get(other), "{other:?} is left as it was: {at}");
                        }
                        let s = page(&cfg);
                        assert_eq!(item(&s, id::SOURCE_TYPE + i as i32).text, format!("Sync {}\n{}", kind.nouns().1, on_off(on)), "{at}");
                        assert_eq!(item(&s, id::KIND_SWITCH + i as i32).look, Look::Toggle { on }, "{at}");
                    }
                }
            }
        }
        assert_eq!(type_switch(id::KIND_SWITCH + 4, true), None);
        assert_eq!(type_switch(id::KIND_SWITCH - 1, true), None);
        assert_eq!(type_switch(id::SECTION_KIND, true), None);
    }

    #[test]
    fn a_preview_header_switch_follows_the_settings_and_waits_with_its_list() {
        use crate::app::DraftInput;
        let settings = SourceConfig { enabled: false, ..SourceConfig::default() };
        let input = std::sync::Arc::new(DraftInput { ticket: 1, request: 1, text: "team/tools".into(), settings: settings.clone() });
        let preview = preview_snapshot(location_preview(false));
        for default_on in [true, false] {
            let mut global = GlobalSettings::default();
            global.set_type(SourceKind::Skills, default_on);
            for (stage, editable) in [(DraftStage::Reviewed(preview.clone()), true), (DraftStage::Loading, false), (DraftStage::Saving, false)] {
                let mut draft = SourceDraft { input: input.clone(), settings: settings.clone(), previous_preview: Some(preview.clone()), stage };
                for choice in [Some(false), Some(true), None] {
                    draft.settings.set_type(SourceKind::Skills, choice);
                    let s = preview_page_under(&draft, &global, 720, &fit);
                    fits_in(&s, 720);
                    let (list, switch) = (item(&s, id::SOURCE_TYPE), item(&s, id::KIND_SWITCH));
                    assert_eq!((list.enabled, switch.enabled), (editable, editable), "{:?}: the switch is as editable as the list", draft.stage);
                    let at = format!("{:?}: with the list on {choice:?} and skills {} by default", draft.stage, on_off(default_on));
                    assert_eq!(switch.look, Look::Toggle { on: list_says_on(&s, 0) }, "{at}");
                    assert_eq!(list_says_on(&s, 0), choice.unwrap_or(default_on), "{at}");
                }
            }
        }
    }

    /// The card of the interval, where Sync every is.
    fn strip_of(s: &Surface) -> Rect {
        let every = item(s, id::EVERY).at;
        let card = s.decos.iter().find_map(|d| match d {
            Deco::Fill { at, fill: Role::Card, .. } if at[1] <= every[1] && every[1] + every[3] <= at[1] + at[3] => Some(*at),
            _ => None,
        });
        card.expect("the card of the interval")
    }

    /// A default such as "Default (12 hours)" is longer than any other entry of the Sync every list. Neither it nor the
    /// label may be cut, down to the narrowest page: where they cannot share a row, the list goes under the label.
    #[test]
    fn a_long_default_interval_keeps_sync_every_and_its_longest_choice_whole() {
        let (v, cfg, global) = (skills_view("o/a", vec![ok("x")]), source_cfg("o/a"), GlobalSettings::default());
        let (sections, toggled) = (HashMap::from([(SectionKey::WhatToSync, false)]), HashSet::new());
        let mut heights = HashSet::new();
        for default in [Interval::new(1, Unit::Day), Interval::new(12, Unit::Hour)] {
            for w in [344, 380, 420, 480, 560, 684, 900] {
                let page = SourcePage { view: &v, source: &cfg, global: &global, default, now: NOW, toggled: &toggled, draft: None, sections: &sections };
                let s = source_page(&page, w, &fit);
                fits_in(&s, w);
                let at = format!("at {w} with a default of {}", default.describe());
                let (list, card) = (item(&s, id::EVERY), strip_of(&s));
                let Look::Combo { items } = &list.look else { panic!("Sync every is not a list") };
                let longest = items.iter().map(|i| fit(i, Font::Body, 0).0).max().unwrap();
                assert!(list.at[2] - 44 >= longest, "{at}: the list is {} wide, too narrow for its longest choice ({longest} + 44)", list.at[2]);
                let label = text_at(&s, SYNC_EVERY, (card[1], card[1] + card[3])).0;
                assert!(label[2] >= fit(SYNC_EVERY, Font::Body, 0).0, "{at}: the label is cut off: {label:?}");
                let [lx, ly, lw, lh] = label;
                let [cx, cy, cw, ch] = list.at;
                assert!(lx + lw <= cx || cx + cw <= lx || ly + lh <= cy || cy + ch <= ly, "{at}: the label {label:?} and the list {:?} overlap", list.at);
                // A line may lie under the list, with some room between them.
                let lines = s.decos.iter().filter_map(|d| match d {
                    Deco::Fill { at, fill: Role::Divider, .. } if card[1] < at[1] && at[1] < card[1] + card[3] && at[1] > cy => Some(at[1]),
                    _ => None,
                });
                assert!(lines.min().is_none_or(|line| line >= cy + ch + 8), "{at}: the list touches the line under it");
                assert!(
                    [id::EVERY, id::ENABLED, id::SYNC_SOURCE]
                        .iter()
                        .map(|&n| item(&s, n).at)
                        .all(|[x, y, pw, ph]| { x >= card[0] + 16 && x + pw <= card[0] + card[2] - 16 && y >= card[1] && y + ph <= card[1] + card[3] }),
                    "{at}: a control is outside the card {card:?}"
                );
                let tabbed: Vec<[i32; 2]> =
                    s.items.iter().filter(|i| [id::EVERY, id::ENABLED, id::SYNC_SOURCE].contains(&i.id)).map(|i| [i.at[1], i.at[0]]).collect();
                assert_eq!(tabbed.len(), 3, "{at}");
                assert!(tabbed.windows(2).all(|pair| pair[0] < pair[1]), "{at}: Tab goes the way the eye does: {tabbed:?}");
                heights.insert((default.describe(), card[3]));
            }
        }
        let tallest = |default: &str| heights.iter().filter(|(d, _)| d == default).map(|&(_, h)| h).max();
        assert!(tallest("12 hours") > tallest("1 day"), "only the long default needs the list under the label: {heights:?}");
    }

    #[test]
    fn a_saved_source_gets_sync_now_in_its_interval_card_and_a_preview_does_not() {
        use crate::app::DraftInput;
        let (v, cfg) = (skills_view("o/a", vec![ok("x")]), source_cfg("o/a"));
        let mut heights = HashSet::new();
        for w in [300, 344, 380, 420, 480, 560, 612, 684, 760, 900] {
            let s = page_of(&v, &cfg, &HashSet::new(), w);
            fits_in(&s, w);
            let card = strip_of(&s);
            let parts = [item(&s, id::EVERY), item(&s, id::ENABLED), item(&s, id::SYNC_SOURCE)];
            for part in parts {
                let [x, y, pw, ph] = part.at;
                assert!(
                    x >= card[0] + 16 && x + pw <= card[0] + card[2] - 16 && y >= card[1] && y + ph <= card[1] + card[3],
                    "at {w}: {} is not inside {card:?}: {:?}",
                    part.id,
                    part.at
                );
            }
            let sync = parts[2];
            assert_eq!((sync.text.as_str(), sync.enabled, sync.at[3]), ("Sync now", true, 32), "at {w}");
            let Look::Combo { items } = &parts[0].look else { panic!("Sync every is not a list") };
            let longest = items.iter().map(|i| fit(i, Font::Body, 0).0).max().unwrap();
            assert!(parts[0].at[2] - 44 >= longest, "at {w}: Sync every is {} wide, too narrow for its longest choice ({longest} + 44)", parts[0].at[2]);
            assert_eq!(sync.at[0] + sync.at[2], card[0] + card[2] - 16, "at {w}: the button is at the right end of the card");
            assert!(!s.items.iter().any(|i| i.text == "Check now"), "at {w}: one name for syncing now");
            // The controls are made, and so tabbed through, in the order the page lists them.
            let tabbed: Vec<&Item> = s.items.iter().filter(|i| parts.iter().any(|part| part.id == i.id)).collect();
            assert_eq!(tabbed.len(), 3, "at {w}");
            let reads_on = |pair: &[&Item]| (pair[0].at[1], pair[0].at[0]) < (pair[1].at[1], pair[1].at[0]);
            assert!(tabbed.windows(2).all(reads_on), "at {w}: Tab goes the way the eye does: {:?}", tabbed.iter().map(|i| (i.id, i.at)).collect::<Vec<_>>());
            // Narrower than the narrowest page there is, the list may go under the label.
            if w >= 344 {
                heights.insert(card[3]);
            }
        }
        assert_eq!(heights.len(), 3, "one row, two rows, and a row of its own for the button: {heights:?}");
        let (narrow, wide) = (page_of(&v, &cfg, &HashSet::new(), 344), page_of(&v, &cfg, &HashSet::new(), 900));
        assert!(item(&narrow, id::SYNC_SOURCE).at[1] > item(&narrow, id::ENABLED).at[1], "a narrow card puts the button last");
        assert_eq!(item(&wide, id::SYNC_SOURCE).at[1], item(&wide, id::EVERY).at[1], "a wide card has everything in one row");

        let settings = SourceConfig { enabled: false, ..SourceConfig::default() };
        let input = std::sync::Arc::new(DraftInput { ticket: 1, request: 1, text: "team/tools".into(), settings: settings.clone() });
        let draft = SourceDraft { input, settings, previous_preview: None, stage: DraftStage::Reviewed(preview_snapshot(location_preview(false))) };
        for w in [344, 900] {
            let s = preview_page(&draft, w, &fit);
            assert!(!s.items.iter().any(|i| i.id == id::SYNC_SOURCE), "an unsaved source has nothing to sync yet");
            let card = strip_of(&s);
            assert_eq!(card[3], if w == 900 { 56 } else { 113 }, "at {w}: a preview keeps the interval card it had");
        }
    }

    #[test]
    fn every_row_and_header_lights_up_the_area_it_is_centred_in() {
        let mut v = four_types();
        v.kinds[0].rows.push(edited("y"));
        v.kinds[0].rows.push(ok("w"));
        v.kinds[1].rows.push(edited("z"));
        v.notes.push(crate::inventory::SummaryNote { kind: None, path: "AGENTS.md".into(), reason: "it is never synced".into() });
        let cfg = source_cfg("o/a");
        for w in [344, 900] {
            for closed in [false, true] {
                let mut sections: HashMap<SectionKey, bool> = [(SectionKey::WhatToSync, true), (SectionKey::NeverSynced, !closed)].into();
                sections.extend(KINDS.into_iter().map(|kind| (SectionKey::Kind(kind), !closed)));
                let s = page_with(&v, &cfg, &HashSet::new(), &sections, w);
                // `row_pointer` looks a band up by its bottom edge.
                assert!(s.row_bands.windows(2).all(|pair| pair[0].at[1] + pair[0].at[3] <= pair[1].at[1]), "at {w}: bands in order, apart: {:?}", s.row_bands);
                // Where a band touches the corner of its card it is round like the card, and nowhere else. A band
                // that is in no card is an open header's, which is round on its own.
                let cards: Vec<Rect> = s.decos.iter().filter_map(|d| if let Deco::Fill { at, fill: Role::Card, .. } = d { Some(*at) } else { None }).collect();
                let (mut in_cards, mut open_headers) = (0, 0);
                for band in &s.row_bands {
                    let [bx, by, bw, bh] = band.at;
                    let Some(card) = cards.iter().find(|c| c[0] <= bx && bx + bw <= c[0] + c[2] && c[1] <= by && by + bh <= c[1] + c[3]) else {
                        assert_eq!((band.round, bh), ((4, 4), section_height(true)), "at {w}: the band {:?} is in no card, so it is an open header's", band.at);
                        open_headers += 1;
                        continue;
                    };
                    let want = (if by == card[1] + 1 { 5 } else { 0 }, if by + bh == card[1] + card[3] - 1 { 5 } else { 0 });
                    assert_eq!(band.round, want, "at {w}: the corners of the band {:?} in its card {card:?}", band.at);
                    in_cards += 1;
                }
                assert!(in_cards > 0 && open_headers > 0, "at {w}: bands in cards: {in_cards}, open headers: {open_headers}; both kinds are on this page");
                let band_of = |i: &Item| s.row_bands.iter().find(|b| b.at[1] <= i.at[1] + i.at[3] / 2 && i.at[1] + i.at[3] / 2 < b.at[1] + b.at[3]).copied();
                for i in s.items.iter().filter(|i| matches!(i.look, Look::Section { .. } | Look::Row { .. })) {
                    let band = band_of(i).unwrap_or_else(|| panic!("at {w}: {} ({:?}) lights nothing up", i.id, i.text)).at;
                    let section = matches!(i.look, Look::Section { .. });
                    let (above, below) = (i.at[1] - band[1], band[1] + band[3] - (i.at[1] + i.at[3]));
                    if section {
                        assert_eq!(above, below, "at {w}: {:?} is centred in its band {band:?} vs {:?}", i.text, i.at);
                        // A closed header's card has a border of one line, which the band leaves alone.
                        let at_right = band[0] + band[2] + 1 >= i.at[0] + i.at[2];
                        assert!(band[0] <= i.at[0] + 1 && at_right, "at {w}: the band of {:?} spans all of the header", i.text);
                    } else {
                        assert_eq!((band[0], band[1], band[2]), (i.at[0], i.at[1], i.at[2]), "at {w}: a row lights up from its own top, edge to edge");
                        assert!(band[3] >= i.at[3], "at {w}: and at least all of it");
                        if band[3] == i.at[3] {
                            assert_eq!(i.at[3], ROW_H);
                        }
                    }
                }
                for (n, switch) in s.items.iter().filter(|i| (id::KIND_SWITCH..id::KIND_SWITCH + 4).contains(&i.id)).enumerate() {
                    let band = band_of(switch).unwrap_or_else(|| panic!("at {w}: the switch {n} is outside every band")).at;
                    assert_eq!(switch.at[1] + switch.at[3] / 2, band[1] + band[3] / 2, "at {w}: switch {n} is centred in the band of its header");
                }
            }
        }
    }

    /// Where a text between two heights is, whether it wraps, and its font, from the decorations or the controls.
    fn text_at(s: &Surface, text: &str, (top, bottom): (i32, i32)) -> (Rect, u32, Font) {
        let same = |t: &str| t.split_whitespace().collect::<String>() == text.split_whitespace().collect::<String>();
        let decos = s.decos.iter().filter_map(|d| match d {
            Deco::Text { at, text: t, font, flags, .. } if same(t) => Some((*at, *flags, *font)),
            _ => None,
        });
        let items = s.items.iter().filter_map(|i| match &i.look {
            Look::Text { font, flags, .. } if same(&i.text) => Some((i.at, *flags, *font)),
            Look::Section { title, .. } if same(title) => Some((i.at, ONE_LINE, Font::Strong)),
            _ => None,
        });
        decos.chain(items).find(|(at, ..)| top <= at[1] && at[1] < bottom).unwrap_or_else(|| panic!("no text {text:?}"))
    }

    #[test]
    fn issue8_what_to_sync_shows_every_title_and_value_whole_with_the_lists_lined_up() {
        let v = skills_view("o/a", vec![ok("x")]);
        let cfg = source_cfg("o/a");
        let ids = [id::SOURCE_TYPE, id::SOURCE_TYPE + 1, id::SOURCE_TYPE + 2, id::SOURCE_TYPE + 3, id::REPO_ITEMS];
        let titles = ["Skills", "Agents", "Instructions", "Plugins", "Repository-specific skills and agents"];
        for w in [344, 420, 560, 900] {
            let s = page_of(&v, &cfg, &HashSet::new(), w);
            fits_in(&s, w);
            let combos: Vec<Rect> = ids.iter().map(|&n| item(&s, n).at).collect();
            for (&n, at) in ids.iter().zip(&combos) {
                let Look::Combo { items } = &item(&s, n).look else { panic!("{n} is not a list") };
                let longest = items.iter().map(|i| fit(i, Font::Body, 0).0).max().unwrap();
                assert!(at[2] - 44 >= longest, "at {w}: list {n} is {} wide, too narrow for its longest choice ({longest} + 44)", at[2]);
            }
            assert!(combos.iter().all(|c| c[0] == combos[0][0] && c[2] == combos[0][2]), "at {w}: the lists do not line up: {combos:?}");
            let card = (text_at(&s, "What to sync", (0, i32::MAX)).0[1] + 1, text_at(&s, "Folder rules", (0, i32::MAX)).0[1]);
            for (title, combo) in titles.iter().zip(&combos) {
                let (at, flags, font) = text_at(&s, title, card);
                if flags & WRAP != 0 {
                    assert!(at[3] >= fit(title, font, at[2]).1, "at {w}: {title:?} is cut off: {at:?}");
                } else {
                    assert!(at[2] >= fit(title, font, 0).0, "at {w}: {title:?} is cut off: {at:?}");
                }
                let [x, y, tw, th] = at;
                let [cx, cy, cw, ch] = *combo;
                let over = x < cx + cw && cx < x + tw && y < cy + ch && cy < y + th;
                assert!(!over, "at {w}: {title:?} at {at:?} is under its list at {combo:?}");
                if w == 900 {
                    assert!(cy < y + th && y < cy + ch, "at {w}: {title:?} at {at:?} and its list at {combo:?} are not on one line");
                }
            }
        }
    }

    #[test]
    fn the_settings_sources_switches_change_the_global_settings() {
        let mut g = GlobalSettings::default();
        assert_eq!(global_switch(id::GLOBAL_TYPE + 3, false), Some(GlobalEdit::Type(SourceKind::Plugins, false)));
        assert_eq!(global_switch(id::GLOBAL_REPO_ITEMS, true), Some(GlobalEdit::RepoItems(true)));
        assert_eq!(global_switch(id::GLOBAL_TYPE - 1, true), None);
        global_switch(id::GLOBAL_TYPE + 3, false).unwrap().apply(&mut g);
        global_switch(id::GLOBAL_REPO_ITEMS, true).unwrap().apply(&mut g);
        GlobalEdit::Ignore(vec!["node_modules".into()]).apply(&mut g);
        assert!(!g.types.enabled(SourceKind::Plugins) && g.types.enabled(SourceKind::Skills));
        assert!(g.include_repo_items);
        assert_eq!(g.ignore_folders, ["node_modules"]);
        let page = SettingsPage { global: Box::leak(Box::new(g)), ..settings(Ok(&Startup::Off)) };
        for w in [344, 900] {
            let s = settings_page(&page, w, &fit);
            fits_in(&s, w);
            assert_eq!(item(&s, id::GLOBAL_TYPE).text, "Sync skills by default");
            assert_eq!(item(&s, id::GLOBAL_TYPE + 3).look, Look::Toggle { on: false });
            assert_eq!(item(&s, id::GLOBAL_REPO_ITEMS).look, Look::Toggle { on: true });
            assert_eq!(item(&s, id::IGNORED_EDIT).text, "Edit…");
            assert_eq!(item(&s, id::IGNORED_TEXT).text, "Folders with these names are skipped in every source: node_modules.");
        }
    }

    #[test]
    fn the_splitter_clamps_both_views_without_changing_the_preference() {
        for (window, list, page) in [(400, 160, 228), (520, 160, 348), (532, 160, 360), (640, 268, 360), (980, 520, 448), (1400, 520, 868)] {
            let main = split_layout(window, HERO_H, 520, 520);
            let diff = diff_layout(window, 600, 520);
            for layout in [&main, &diff.split] {
                assert_eq!((layout.list[2], layout.page[2]), (list, page), "window of {window} DIP");
                assert_eq!(layout.list[0] + layout.list[2], layout.splitter[0]);
                assert_eq!(layout.splitter[0] + layout.splitter[2], layout.page[0]);
                assert_eq!(layout.page[0] + layout.page[2], window);
            }
            assert_eq!(list_width(window, 1), 160);
            assert_eq!(diff.head[3], diff.split.splitter[1]);
        }
        let surface = splitter(SPLITTER_W, 520);
        assert_eq!(surface.items.len(), 1);
        let handle = item(&surface, id::SPLITTER);
        assert_eq!((handle.text.as_str(), &handle.look, handle.enabled), ("Resize list", &Look::Splitter, true));
        fits_in(&surface, SPLITTER_W);
    }

    #[test]
    fn splitter_keys_step_from_the_displayed_width_and_stop_at_the_bounds() {
        use SplitKey::{End, Home, Left, Right};
        assert_eq!(width_after_key(980, 248, Left, false), 240);
        assert_eq!(width_after_key(980, 248, Right, false), 256);
        assert_eq!(width_after_key(980, 248, Left, true), 216);
        assert_eq!(width_after_key(980, 248, Right, true), 280);
        assert_eq!(width_after_key(980, 248, Home, false), 160);
        assert_eq!(width_after_key(980, 248, End, false), 608);
        assert_eq!(width_after_key(640, 500, Left, false), 260, "start at the displayed width, not the saved width");
        assert_eq!(width_after_key(640, 265, Right, true), 268);
        assert_eq!(width_after_key(640, 161, Left, true), 160);
        assert_eq!(width_after_key(400, 248, End, false), 160);
    }

    #[test]
    fn a_source_says_where_its_items_come_from_and_how_it_is_read() {
        let v = skills_view("o/a", Vec::new());
        assert_eq!(source_sub(&v, NOW), "Public · the skills folder on main · checked 2 minutes ago");
        let private = SourceView { private: true, ..v.clone() };
        assert_eq!(source_sub(&private, NOW), "The skills folder on main · read with your GitHub sign-in · checked 2 minutes ago");
        let top = SourceView { folder: String::new(), branch: String::new(), last_check: None, ..v.clone() };
        assert_eq!(source_sub(&top, NOW), "The whole repository on the default branch · not checked yet");
        let seen = SourceView { seen_branch: Some("trunk".to_string()), ..top.clone() };
        assert_eq!(source_sub(&seen, NOW), "The whole repository on trunk · not checked yet", "the branch the listing read");
        assert_eq!(source_sub(&SourceView { level: Level::Error, ..top }, NOW), "The whole repository on the default branch · not checked successfully yet");
    }

    #[test]
    fn check_every_offers_the_default_the_presets_the_current_value_and_custom() {
        let (items, shown) = every_choices(None, Some(Interval::new(1, Unit::Hour)));
        assert_eq!(shown, "Default (1 hour)");
        assert_eq!(items.first().map(String::as_str), Some("Default (1 hour)"));
        assert_eq!(items.last().map(String::as_str), Some(CUSTOM));
        assert_eq!(items.len(), PRESETS.len() + 2);
        let (items, shown) = every_choices(Some(Interval::new(2, Unit::Hour)), Some(DEFAULT_INTERVAL));
        assert_eq!(shown, "2 hours");
        assert_eq!(items[items.len() - 2], "2 hours", "a value of its own is offered, so it shows as chosen");
        let (items, shown) = every_choices(Some(Interval::new(1, Unit::Day)), None);
        assert_eq!((shown.as_str(), items.len()), ("1 day", PRESETS.len() + 1), "no default to offer, and 1 day is a preset");
        for item in &items[..items.len() - 1] {
            assert!(parse_every(item).is_ok_and(|i| i.is_some()), "{item} must mean an interval");
        }
    }

    #[test]
    fn check_every_is_the_default_unless_it_names_an_interval_that_may_be_polled() {
        assert_eq!(parse_every(""), Ok(None));
        assert_eq!(parse_every("  Default (1 day)"), Ok(None));
        assert_eq!(parse_every("6 hours"), Ok(Some(Interval::new(6, Unit::Hour))));
        assert_eq!(parse_every(" 2h "), Ok(Some(Interval::new(2, Unit::Hour))));
        assert!(parse_every("1 minute").is_err());
        assert!(parse_every("often").is_err());
    }

    #[test]
    fn the_activity_never_shows_a_control_character_from_a_repository() {
        let mut board = Board::new();
        board.say(NOW, Level::Attention, "fx: a\u{1b}[2K\rb\u{202e}exe.pdf\nsecond line".to_string());
        board.say(NOW + 1, Level::Ok, "fx: plain".to_string());
        let notes = activity_of(&board);
        assert_eq!(notes.iter().map(|n| n.at).collect::<Vec<_>>(), [Some(NOW + 1), Some(NOW)], "newest first");
        assert_eq!(notes[0].text, "fx: plain");
        assert_eq!(notes[1].text, "fx: a\\u{1b}[2K\\u{d}b\\u{202e}exe.pdf\nsecond line");
        assert_eq!((notes[1].glyph, notes[1].ink), (glyph::WARN, Role::Warn));
        let page = activity_page(&notes, &|t| format!("t{t}"), 600, &fit);
        assert_eq!(item(&page, id::NOTE + 1).text, notes[1].text);
        fits_in(&page, 600);
    }

    #[test]
    fn skill_rows_show_names_written_out_and_their_ids_lead_to_the_real_rows() {
        let r = source_cfg("o/a");
        let v = skills_view("o/a", vec![edited("rlo-\u{202e}gpj"), ok("alpha")]);
        let none = HashSet::new();
        let page = |toggled: &HashSet<String>| page_of(&v, &r, toggled, 600);

        let s = page(&none);
        // The status is in the window text too, after a line break, so a screen reader reads it with the name.
        assert_eq!(item(&s, id::SKILL).text, "rlo-\\u{202e}gpj\nEdited on this PC\n\nabout rlo-\\u{202e}gpj");
        assert_eq!(hit(id::SKILL), Hit::Skill(0, Part::Row));
        assert_eq!(item(&s, id::SKILL + id::STRIDE).text, "alpha\nUp to date\n\nabout alpha");
        assert_eq!(hit(id::SKILL + id::STRIDE), Hit::Skill(1, Part::Row));
        // The skill that needs the user is open: its choices are there, Show changes first and accented.
        assert_eq!(item(&s, id::SKILL + 2).look, Look::Button { kind: Kind::Accent, glyph: Some(glyph::FILE) });
        assert_eq!(item(&s, id::SKILL + 4).text, "Use the GitHub version");
        assert_eq!(hit(id::SKILL + 5), Hit::Skill(0, Part::Action(1)));
        assert_eq!(hit(id::SKILL + 3), Hit::Skill(0, Part::Open));
        fits_in(&s, 600);

        let toggled: HashSet<String> = [toggle_key("o/a", "rlo-\u{202e}gpj"), toggle_key("o/a", "alpha")].into();
        let s = page(&toggled);
        assert!(!s.items.iter().any(|i| i.id == id::SKILL + 2), "closed by the user");
        assert!(item(&s, id::SKILL).text.ends_with("about rlo-\\u{202e}gpj"));
        assert!(!is_open(&v.kinds[0].rows[1], "o/a", &toggled), "a stale toggle cannot open a healthy skill");
        let other: HashSet<String> = [toggle_key("o/a-agents", "rlo-\u{202e}gpj")].into();
        assert!(page(&other).items.iter().any(|i| i.id == id::SKILL + 2), "closing a row of another type leaves this one open");
    }

    #[test]
    fn plugin_rows_show_facts_and_choices_but_no_file_commands() {
        use RowCmd::{CopyLink, OnGitHub};
        let r = SourceConfig { path: "pack".into(), lanes: crate::sources::Lanes::default().with(SourceKind::Plugins, "o/a".into()), ..source_cfg("o/a") };
        let details = board::PluginDetails {
            version: Some("1.2.3".into()),
            publisher: Some("Review Team".into()),
            path: Some("pack/plugin-folder".into()),
            capabilities: None,
        };
        let explanation =
            "Needs your approval. Plugins can run programs on this PC. Approve installs it now and its new versions from this branch automatically.";
        let plugin =
            Row { text: explanation.into(), plugin: Some(details), ..row("alpha", Level::Attention, "Needs your approval", vec![Action::ApprovePlugin]) };
        let rows = vec![
            plugin,
            Row {
                plugin: Some(board::PluginDetails::default()),
                listed: false,
                ..row("beta", Level::Attention, "Removed from GitHub", vec![Action::UninstallPlugin, Action::ForgetPlugin])
            },
        ];
        let v = source_view("o/a", vec![kind_view(SourceKind::Plugins, "o/a", rows)]);
        for w in [360, 700] {
            let s = page_of(&v, &r, &HashSet::new(), w);
            let a = skill_id(0, 0);
            let b = skill_id(1, 0);
            assert!(matches!(&item(&s, a).look, Look::Row { commands, .. } if commands == &[CopyLink, OnGitHub]));
            assert!(matches!(&item(&s, b).look, Look::Row { commands, .. } if commands.is_empty()));
            assert!(item(&s, a + 8).text.contains("Version: 1.2.3. Publisher: Review Team."));
            assert!(item(&s, a).text.ends_with(explanation));
            assert_eq!(item(&s, a + 8).text.matches("Plugins can run programs").count(), 1);
            assert_eq!(item(&s, a + 4).text, "Approve");
            assert_eq!(item(&s, b + 4).text, "Uninstall");
            assert_eq!(item(&s, b + 5).text, "Forget");
            assert!(s.items.iter().all(|item| item.id != a + 2 && item.id != a + 9));
            fits_in(&s, w);
        }
        assert_eq!(
            crate::github::web_url(&lane_config(&r, SourceKind::Plugins, "o/a"), Some("pack/plugin-folder")).as_deref(),
            Some("https://github.com/o/a/tree/main/pack/plugin-folder")
        );
    }

    #[test]
    fn plugin_choice_failure_is_shown_in_the_repo_infobar() {
        let r = source_cfg("o/a");
        let mut v = unreadable_source("o/a");
        v.kinds[0].kind = SourceKind::Plugins;
        let s = page_of(&v, &r, &HashSet::new(), 600);
        assert_eq!(item(&s, id::INFO_LEAD).text, "Could not check this plugin source.");
        assert_eq!(item(&s, id::INFO_TEXT).text, v.detail.clone().unwrap());
        assert_eq!(item(&s, id::RETRY).text, "Try again");
        v.kinds.insert(0, KindView { level: Level::Error, ..kind_view(SourceKind::Skills, "o/a", Vec::new()) });
        assert_eq!(item(&page_of(&v, &r, &HashSet::new(), 600), id::INFO_LEAD).text, "Can’t read this repository.");
    }

    #[test]
    fn plugin_reinstall_is_visible_on_an_informational_row() {
        let r = source_cfg("o/a");
        let missing = Row { plugin: Some(board::PluginDetails::default()), ..row("alpha", Level::Ok, "Removed in Copilot", vec![Action::ReinstallPlugin]) };
        let v = source_view("o/a", vec![kind_view(SourceKind::Plugins, "o/a-plugins", vec![missing])]);
        let s = page_of(&v, &r, &HashSet::new(), 360);
        assert_eq!(item(&s, skill_id(0, 4)).text, "Reinstall");
    }

    #[test]
    fn each_skill_has_sixteen_ids_and_each_part_is_told_apart() {
        let at = |j: i32, k: i32| id::SKILL + id::STRIDE * j + k;
        for j in [0, 1, 7, 5_000] {
            let skill = |part| Hit::Skill(j as usize, part);
            assert_eq!(hit(at(j, 0)), skill(Part::Row));
            assert_eq!(hit(at(j, 2)), skill(Part::Compare));
            assert_eq!(hit(at(j, 3)), skill(Part::Open));
            for k in 0..4 {
                assert_eq!(hit(at(j, 4 + k)), skill(Part::Action(k as usize)));
            }
            assert_eq!(hit(at(j, 9)), skill(Part::Preview));
            assert_eq!(hit(at(j, 10)), skill(Part::CopyPath));
            assert_eq!(hit(at(j, 11)), skill(Part::CopyLink));
            assert_eq!(hit(at(j, 12)), skill(Part::OnGitHub));
            assert_eq!(hit(at(j, 13)), skill(Part::Copy));
            for k in [1, 8, 14, 15] {
                assert_eq!(hit(at(j, k)), Hit::Other(at(j, k)), "part {k} is text or unused");
            }
            for k in 0..id::STRIDE {
                assert_eq!(skill_id(j as usize, k), at(j, k));
            }
        }
    }

    fn facts(name: &str) -> SkillFacts {
        SkillFacts { name: name.to_string(), commit: "1a2b3c4d5e6f".to_string(), files: 3, bytes: 12 * 1024, updated: Some(NOW - 2 * 86_400) }
    }

    #[test]
    fn everyday_commands_and_disclosure_follow_the_current_row() {
        use RowCmd::*;
        let kept = row("mine", Level::Ok, "Kept as yours", vec![Action::ManageAgain]);
        let failed = row("busy", Level::Error, "Failed", vec![]);
        let deleted = Row { facts: Some(facts("gone")), ..row("gone", Level::Attention, board::DELETED_TAG, vec![Action::Restore, Action::LeaveRemoved]) };
        assert!(!expandable(&kept));
        assert!(!expandable(&failed));
        assert!(expandable(&deleted));
        assert_eq!(row_commands(&kept, SourceKind::Skills, false, None), [Open, CopyPath, Compare, ManageAgain]);
        assert_eq!(row_commands(&failed, SourceKind::Skills, false, None), [Open, CopyPath, Compare]);
        assert_eq!(row_commands(&deleted, SourceKind::Skills, true, None), [CopyLink, OnGitHub], "a record alone cannot be previewed");
        assert!(row_commands(&deleted, SourceKind::Skills, false, None).is_empty());
        assert_eq!(row_commands(&kept, SourceKind::Agents, true, None), [Compare, ManageAgain], "file actions must not use a skills folder or a guessed URL");
        let absent = Row { folder_missing: true, facts: Some(facts("busy")), ..failed };
        assert_eq!(
            row_commands(&absent, SourceKind::Skills, true, None),
            [CopyLink, OnGitHub],
            "neither the failure tag nor an install record proves the folder exists"
        );
        // A grouped row's folder commands read the chosen copy, else the first needing attention, else the first, of
        // those with a folder; their labels name it.
        let codex = CopyRow { can_preview: true, ..copy_fixture("codex", "Codex", true) };
        let copilot = copy_fixture("copilot", "Copilot", false);
        let grouped = Row { copies: vec![copilot.clone(), codex.clone()], listed: true, ..row("alpha", Level::Attention, "", vec![]) };
        assert_eq!(folder_copy(&grouped, None), Some(&codex));
        assert_eq!(folder_copy(&grouped, Some("copilot")), Some(&copilot), "the copy chosen in Copy to repair, even when it is healthy");
        assert_eq!(row_commands(&grouped, SourceKind::Skills, true, None), [Open, Preview, CopyPath, CopyLink, OnGitHub]);
        assert_eq!(row_commands(&grouped, SourceKind::Skills, true, Some("copilot")), [Open, CopyPath, CopyLink, OnGitHub]);
        assert_eq!(row_commands(&grouped, SourceKind::Agents, true, None), [Preview], "a grouped file row offers what a plain one does");
        let labels = |selected| {
            let name = folder_name(&grouped, selected);
            row_commands(&grouped, SourceKind::Skills, false, selected).into_iter().map(|c| c.label_for(name.as_deref()).into_owned()).collect::<Vec<_>>()
        };
        assert_eq!(labels(None), ["Open Codex folder", "Preview Codex copy", "Copy Codex path"]);
        assert_eq!(labels(Some("copilot")), ["Open Copilot folder", "Copy Copilot path"]);
        assert_eq!(Open.label_for(folder_name(&kept, None).as_deref()), "Open folder", "a plain row keeps its wording");
        let codex_unread = CopyRow { has_folder: false, ..codex };
        let unreadable = Row { copies: vec![copilot.clone(), codex_unread.clone()], ..grouped };
        assert_eq!(folder_copy(&unreadable, Some("codex")), Some(&copilot), "a copy without a folder falls back to one with a folder");
        assert_eq!(folder_name(&unreadable, Some("codex")).as_deref(), Some("Copilot"));
        let claude = CopyRow { has_folder: false, ..copy_fixture("claude", "Claude Code", false) };
        let none = Row { copies: vec![claude, codex_unread], ..unreadable };
        assert!(row_commands(&none, SourceKind::Skills, false, None).is_empty(), "no copy has a folder to open");
    }

    #[test]
    fn skill_rows_are_one_line_with_details_for_the_tooltip_and_only_repairs_expand() {
        use RowCmd::*;
        let known = |row: Row| Row { facts: Some(facts(&row.name)), ..row };
        let explanation = "This skill could not be updated. ".repeat(5);
        let v = skills_view(
            "o/a",
            vec![
                known(ok("alpha")),
                Row { text: explanation.clone(), ..known(edited("beta")) },
                row("gamma", Level::Ok, "New", Vec::new()),
                Row { listed: false, ..known(row("delta", Level::Attention, "Removed on GitHub", vec![Action::KeepMine])) },
                ok("epsilon"),
            ],
        );
        let toggled: HashSet<String> = ["beta", "alpha"].map(|n| toggle_key("o/a", n)).into();
        let at = |j: i32, k: i32| id::SKILL + id::STRIDE * j + k;
        let has = |s: &Surface, n: i32| s.items.iter().any(|i| i.id == n);
        for w in [344, 600, 900] {
            let s = page_of(&v, &source_cfg("o/a"), &toggled, w);
            fits_in(&s, w);
            let look = |j, tone, glyph, commands, disclosure| {
                assert_eq!(item(&s, at(j, 0)).look, Look::Row { tone, glyph, commands, disclosure, copy: None });
            };
            let facts = "Version 1a2b3c4 · 3 files, 12 KB · Updated 2 days ago";
            assert_eq!(item(&s, at(0, 0)).text, format!("alpha\nUp to date\n{facts}\n"));
            let everyday = vec![Open, Preview, CopyPath, CopyLink, OnGitHub];
            look(0, Tone::Ok, Some(glyph::OK), everyday.clone(), None);
            look(1, Tone::Warn, Some(glyph::EDIT), everyday, Some(false));
            assert!(!has(&s, at(1, 2)) && !has(&s, at(1, 4)));
            assert_eq!(item(&s, at(1, 0)).text, format!("beta\nEdited on this PC\n{facts}\n{explanation}"));
            assert_eq!(item(&s, at(2, 0)).at[1] - item(&s, at(1, 0)).at[1], ROW_H + 1, "a plain row's pitch is its height and the line under it");
            look(2, Tone::Off, None, vec![CopyLink, OnGitHub], None);
            look(3, Tone::Warn, Some(glyph::WARN), vec![Open, Preview, CopyPath], Some(true));
            assert_eq!(item(&s, at(3, 4)).text, "Keep my version");
            assert!(item(&s, at(3, 4)).at[1] >= item(&s, at(3, 0)).at[1] + ROW_H);
            assert!(item(&s, at(4, 0)).text.ends_with("\n\nabout epsilon"));
            for j in 0..5 {
                assert!(!has(&s, at(j, 1)) && !has(&s, at(j, 8)), "no extra lines below the header");
                assert!([3, 9, 10, 11, 12].iter().all(|&k| !has(&s, at(j, k))), "no duplicate everyday buttons");
            }
        }

        // No link is made to a repository whose name can't be put in one as it is.
        let odd = SourceConfig { repo: "o/\u{202e}a".to_string(), ..source_cfg("o/a") };
        let s = page_of(&v, &odd, &toggled, 600);
        assert!(matches!(&item(&s, at(0, 0)).look, Look::Row { commands, .. } if commands == &[Open, Preview, CopyPath]));
    }

    #[test]
    fn every_page_fits_a_narrow_and_a_wide_window() {
        let r = SourceConfig { interval: Some(Interval::new(2, Unit::Hour)), ..source_cfg("o/a") };
        let v = SourceView { private: true, detail: Some("GitHub answered not found.".to_string()), ..four_types() };
        let needy = SourceView { private: true, ..skills_view("o/a", vec![edited("e"), ok("x")]) };
        let none = HashSet::new();
        // The longest note there is, with a path that has no spaces to break at.
        let other = Startup::OtherCopy(format!(r"D:\{}\tiny-skill-sync.exe", "d".repeat(200)));
        let settings = SettingsPage { skills_dir: r"C:\Users\someone\.copilot\skills", token_saved: true, ..settings(Ok(&other)) };
        for w in [344, 900] {
            let s = page_of(&v, &r, &none, w);
            fits_in(&s, w);
            assert_eq!(item(&s, id::EVERY).text, "Sync every\n2 hours");
            assert_eq!(item(&s, id::SYNC_SOURCE).text, "Sync now");
            assert!(item(&s, id::SYNC_SOURCE).enabled);
            let actions: Vec<_> = s.items.iter().filter(|i| matches!(i.id, id::MORE | id::EVERY | id::ENABLED | id::SYNC_SOURCE)).collect();
            let reading_order = |i: &Item| (i.at[1], i.at[0]);
            assert!(actions.windows(2).all(|pair| reading_order(pair[0]) < reading_order(pair[1])), "source actions must tab in reading order at {w}");
            assert!(item(&s, id::PRIVATE).at[0] > 24);
            let mut tops: Vec<i32> = s.items.iter().map(|i| i.at[1]).collect();
            tops.dedup();
            assert!(s.height > *tops.iter().max().unwrap_or(&0));
            fits_in(&settings_page(&settings, w, &fit), w);
            fits_in(&welcome(w, &fit), w);
            fits_in(&nav(std::slice::from_ref(&v), &Page::Settings, NAV_W, 480, &fit), NAV_W);
            fits_in(&hero(&hero_of(std::slice::from_ref(&needy), None, "", false, NOW), board::Health::Attention, true, w + NAV_W, &fit), w + NAV_W);
        }
    }

    #[test]
    fn sync_now_needs_an_enabled_source_and_an_active_lane() {
        let v = skills_view("o/a", vec![]);
        let mut source = source_cfg("o/a");
        source.types.set(SourceKind::Skills, false);
        assert!(!item(&page_of(&v, &source, &HashSet::new(), 700), id::SYNC_SOURCE).enabled);
        source.types.set(SourceKind::Skills, true);
        source.enabled = false;
        assert!(!item(&page_of(&v, &source, &HashSet::new(), 700), id::SYNC_SOURCE).enabled);
    }

    #[test]
    fn wizard_sign_in_is_always_offered_in_settings_and_delete_token_stays_conditional() {
        let p = |token_saved| SettingsPage { token_saved, ..settings(Ok(&Startup::Off)) };
        let saved = settings_page(&p(true), 700, &fit);
        assert_eq!(item(&saved, id::SIGN_IN_SETTINGS).text, "Sign in…");
        assert_eq!(item(&saved, id::DELETE_TOKEN).text, "Delete token");
        assert_eq!(item(&saved, id::DEFAULT_EVERY).text, "Sync every\n1 day");
        let none = settings_page(&p(false), 700, &fit);
        assert_eq!(item(&none, id::SIGN_IN_SETTINGS).text, "Sign in…");
        assert!(!none.items.iter().any(|i| i.id == id::DELETE_TOKEN));
        for surface in [saved, none] {
            assert!(item(&surface, id::SIGN_IN_SETTINGS).focusable());
            no_overlaps(&surface);
        }
    }

    #[test]
    fn wizard_sign_in_on_failures_uses_typed_needs_not_the_error_text() {
        use crate::app::DraftInput;
        use crate::signin::{Need, NeedKind};

        let settings = source_cfg("o/a");
        let input = std::sync::Arc::new(DraftInput { ticket: 1, request: 1, text: "o/a".into(), settings: settings.clone() });
        let message = "GitHub could not find o/a.".to_string();
        for kind in [
            None,
            Some(NeedKind::NotFoundWithoutToken),
            Some(NeedKind::NotFoundWithToken),
            Some(NeedKind::TokenRefused),
            Some(NeedKind::AccessDenied),
            Some(NeedKind::RateLimited { authenticated: false }),
            Some(NeedKind::RateLimited { authenticated: true }),
        ] {
            let need = kind.map(|kind| Need { kind, repo: Some("o/a".into()) });
            let draft = SourceDraft {
                input: input.clone(),
                settings: settings.clone(),
                previous_preview: None,
                stage: DraftStage::Failed { message: message.clone(), need: need.clone() },
            };
            let view = SourceView { detail: Some(message.clone()), need, level: Level::Error, ..skills_view("o/a", vec![]) };
            for w in [360, 700] {
                let preview = preview_page(&draft, w, &fit);
                assert_eq!(item(&preview, id::RETRY_SOURCE).text, "Retry");
                no_overlaps(&preview);
                let saved = page_of(&view, &settings, &HashSet::new(), w);
                assert_eq!(item(&saved, id::RETRY).text, "Try again");
                assert_eq!(saved.items.iter().any(|i| i.id == id::OPEN_SETTINGS), kind.is_none());
                no_overlaps(&saved);
                for (s, id) in [(&preview, id::SIGN_IN_PREVIEW), (&saved, id::SIGN_IN_SOURCE)] {
                    let sign_in = s.items.iter().filter(|i| i.text == "Sign in…").collect::<Vec<_>>();
                    assert_eq!(sign_in.len(), usize::from(kind.is_some()), "{id}: {kind:?}");
                    if let Some(button) = sign_in.first() {
                        assert_eq!(button.id, id);
                        assert!(button.focusable());
                        assert_eq!(hit(button.id), Hit::Other(id));
                    }
                }
            }
        }
        let draft = SourceDraft { input, settings, previous_preview: None, stage: DraftStage::Loading };
        assert!(!preview_page(&draft, 700, &fit).items.iter().any(|i| i.id == id::SIGN_IN_PREVIEW));
    }

    #[test]
    fn app_updates_are_separate_from_skill_checks_and_manual_actions_stay_available() {
        let report = "Installed on disk: 0.3.0. Available: 0.4.0. Verified for Quit.";
        let p = SettingsPage {
            app_update: UpdatePrefs { enabled: false, interval: UpdateInterval::Monthly, timing: UpdateTiming::OnQuit },
            app_update_status: report,
            ..settings(Ok(&Startup::Off))
        };
        for w in [344, 900] {
            let s = settings_page(&p, w, &fit);
            fits_in(&s, w);
            assert_eq!(item(&s, id::APP_HEADING).text, "App updates");
            assert_eq!(item(&s, id::APP_STATUS).text, format!("Running tray build: 0.2.0.\n{report}"));
            assert_eq!(item(&s, id::APP_AUTO).look, Look::Toggle { on: false });
            assert!(item(&s, id::APP_AUTO).enabled);
            assert_eq!(item(&s, id::APP_EVERY).text, "App update check interval\nEvery 30 days");
            assert_eq!(item(&s, id::DEFAULT_EVERY).text, "Sync every\n1 day", "skill polling is a separate setting");
            assert_eq!(item(&s, id::APP_WHEN).text, "When to install app updates\nOn Quit");
            assert!(item(&s, id::APP_TIMING_TEXT).text.contains("Quit from the tray menu, not when you close this window. The tray stays closed"));
            for (id, label, action) in [(id::APP_CHECK, "Check only", AppAction::Check), (id::APP_INSTALL, "Install now", AppAction::Install)] {
                assert!(item(&s, id).enabled);
                assert_eq!(item(&s, id).text, label);
                assert_eq!(hit(id), Hit::AppUpdate(action));
            }
            assert_eq!(hit(id::SYNC), Hit::Other(id::SYNC));
        }

        let failed = SettingsPage { app_update_status: "Check failed: bad\u{202e}name", ..settings(Ok(&Startup::Off)) };
        let s = settings_page(&failed, 700, &fit);
        assert!(item(&s, id::APP_STATUS).text.ends_with("Check failed: bad\\u{202e}name"));
        assert_eq!(item(&s, id::APP_AUTO).look, Look::Toggle { on: true });
        assert_eq!(item(&s, id::APP_EVERY).text, "App update check interval\nDaily");
        assert_eq!(item(&s, id::APP_WHEN).text, "When to install app updates\nImmediate", "the default installs at once");
        assert!(item(&s, id::APP_TIMING_TEXT).text.contains("then restart the tray into it"));
        let Look::Combo { items } = &item(&s, id::APP_EVERY).look else { panic!("no app interval menu") };
        assert_eq!(items, &["Daily", "Every 7 days", "Every 30 days"]);
        assert_eq!(
            items.iter().map(|label| selection(APP_INTERVALS, label)).collect::<Vec<_>>(),
            [Some(UpdateInterval::Daily), Some(UpdateInterval::Weekly), Some(UpdateInterval::Monthly)]
        );
        let Look::Combo { items } = &item(&s, id::APP_WHEN).look else { panic!("no install timing menu") };
        assert_eq!(items.iter().map(|label| selection(APP_TIMINGS, label)).collect::<Vec<_>>(), [Some(UpdateTiming::Immediate), Some(UpdateTiming::OnQuit)]);
    }

    #[test]
    fn the_whole_app_report_fits_above_its_actions_even_with_a_long_unbroken_path() {
        // Like DrawText(DT_CALCRECT), a word wider than the offered space can demand a wider rectangle.
        let measure = |text: &str, font, width| {
            if width == 0 {
                return fit(text, font, 0);
            }
            let widest = text.split_whitespace().map(|word| fit(word, font, 0).0).max().unwrap_or(0);
            (widest.max(fit(text, font, width).0), text.split('\n').map(|line| fit(line, font, width).1).sum())
        };
        let report = format!("Installed on disk: 0.3.0\nPending for Quit: none\nLast app result: check failed in C:\\{}", "測abcdefgh".repeat(32));
        let p = SettingsPage { app_update_status: &report, ..settings(Ok(&Startup::Off)) };
        for w in [303, 344, 900] {
            let s = settings_page(&p, w, &measure);
            fits_in(&s, w);
            let status = item(&s, id::APP_STATUS);
            let [_, y, width, height] = status.at;
            let expected = format!("Running tray build: 0.2.0.\n{report}");
            assert_eq!(status.text.replace('\n', ""), expected.replace('\n', ""), "wrapping must not discard part of a status or a file name");
            let (needed_w, needed_h) = measure(&status.text, Font::Caption, width);
            assert!(needed_w <= width && needed_h <= height);
            for id in [id::APP_INSTALL, id::APP_CHECK] {
                assert!(item(&s, id).at[1] >= y + height, "the report gets the full card width; actions go underneath");
            }
        }
    }

    #[test]
    fn start_with_windows_is_a_switch_that_says_how_it_is_and_is_greyed_out_when_it_cant_be_changed() {
        let page = |startup: Result<&Startup, &str>| settings_page(&settings(startup), 700, &fit);
        let switch = |s: &Surface| {
            let i = item(s, id::STARTUP);
            (i.look.clone(), i.enabled)
        };
        let s = page(Ok(&Startup::On));
        assert_eq!(item(&s, id::STARTUP).text, "Start with Windows", "what a screen reader says it is for");
        assert_eq!(switch(&s), (Look::Toggle { on: true }, true));
        assert_eq!(item(&s, id::STARTUP_TEXT).text, Startup::On.note(Via::Window));
        assert_eq!(hit(id::STARTUP), Hit::Other(id::STARTUP));
        for state in [Startup::Off, Startup::OffInWindows, Startup::OtherCopy(r"D:\old\tiny-skill-sync.exe".to_string())] {
            let s = page(Ok(&state));
            assert_eq!(switch(&s), (Look::Toggle { on: false }, true), "{state:?} can be turned on");
            assert_eq!(item(&s, id::STARTUP_TEXT).text, state.note(Via::Window));
        }
        let s = page(Ok(&Startup::TooLong));
        assert_eq!(switch(&s), (Look::Toggle { on: false }, false), "greyed out");
        assert_eq!(item(&s, id::STARTUP_TEXT).text, Startup::TooLong.note(Via::Window));
        let s = page(Err("Access is denied. (os error 5)"));
        assert_eq!(switch(&s), (Look::Toggle { on: false }, false), "not changed blind");
        assert_eq!(item(&s, id::STARTUP_TEXT).text, "Whether Windows starts it can’t be read: Access is denied. (os error 5)");
        fits_in(&s, 700);
    }

    #[test]
    fn each_kind_of_difference_is_summed_up_in_the_list_of_files() {
        let bytes = |s: &str| Content::Bytes(s.as_bytes().to_vec());
        let github = vec![
            ("SKILL.md".to_string(), bytes("a\nb\n")),
            ("gone.md".to_string(), bytes("x\n")),
            ("bom.md".to_string(), bytes("l\n")),
            ("crlf.md".to_string(), bytes("l\n\nm\n")),
            ("logo.png".to_string(), bytes("\0png")),
        ];
        let here = vec![
            ("SKILL.md".to_string(), bytes("a\nc\nd\n")),
            ("new.md".to_string(), bytes("n\n")),
            ("bom.md".to_string(), bytes("\u{feff}l\r\n")),
            ("crlf.md".to_string(), bytes("l\r\nm\r\n\r\n")),
            ("logo.png".to_string(), bytes("\0gif")),
        ];
        let changes = compare(github, here);
        let summary = |p: &str| changes.iter().find(|c| c.path == p).map(file_summary);
        let find = |p: &str| summary(p).map(|(_, _, s)| s);
        assert_eq!(find("SKILL.md").as_deref(), Some("Changed · 1 added, 2 removed"), "GitHub's line comes in, this PC's two go");
        assert_eq!(summary("new.md"), Some((glyph::REMOVE, Role::Err, "Only on this PC".to_string())));
        assert_eq!(summary("gone.md"), Some((glyph::ADD, Role::Ok, "Only on GitHub".to_string())));
        assert_eq!(find("bom.md").as_deref(), Some("Only invisible changes"));
        assert_eq!(find("crlf.md"), None, "line breaks and blank lines don't count");
        assert_eq!(find("logo.png").as_deref(), Some("Different (not text)"));
        let hidden = FileChange { path: "big".to_string(), presence: Presence::Both, body: Body::Hidden("it is too big to show".to_string()) };
        assert_eq!(file_summary(&hidden).2, "Not shown");
    }

    pub(in crate::win::ui) fn diff_of(old: &str, new: &str) -> DiffView {
        let change = FileChange { path: "SKILL.md".to_string(), presence: Presence::Both, body: Body::Text(text_diff(old, new)) };
        DiffView {
            source: RepoConfig { repo: "o/a".into(), id: "o-a".into(), ..Default::default() },
            skill: "beta".to_string(),
            destination_name: None,
            copy: crate::app::CopyRef::copilot(),
            preview: false,
            actions: vec![Action::Overwrite, Action::KeepMine],
            report: Report::Ready(DiffReport { on_github: true, here: true, files: vec![change] }),
            file: 0,
            gaps: Vec::new(),
        }
    }

    #[test]
    fn a_preview_shows_each_file_whole_with_one_column_of_numbers_and_offers_no_choices() {
        let file = |path: &str, content: Content| FileChange { path: path.to_string(), presence: Presence::Both, body: whole(content) };
        let files = vec![
            file("SKILL.md", Content::Bytes(b"# A\n\ntext\n".to_vec())),
            file("one.md", Content::Bytes(b"x".to_vec())),
            file("empty.md", Content::Bytes(Vec::new())),
            file("logo.png", Content::Bytes(b"a\0b".to_vec())),
            file("big.bin", Content::Hidden("it is too big to show".to_string())),
        ];
        let mut v = DiffView { preview: true, report: Report::Ready(DiffReport { on_github: true, here: true, files }), ..diff_of("a\n", "b\n") };
        assert_eq!(diff_sub(&v), "The files GitHub put in this skill, as they are on this PC. Files you added are not shown.");
        let summaries: Vec<String> = v.files().iter().map(|f| v.summary(f).2).collect();
        assert_eq!(summaries, ["3 lines", "1 line", "Empty", "Not text", "Not shown"]);
        assert_eq!(v.summary(&v.files()[0]).0, glyph::FILE);

        for w in [640, 900, 1400] {
            let l = diff_layout(w, 600, NAV_W);
            let head = diff_head(&v, &l, &fit);
            assert!(head.items.iter().all(|i| !matches!(hit(i.id), Hit::DiffAction(_))), "Preview changes nothing, so it offers no choice");
            assert!(head.decos.iter().any(|d| deco_text(d) == "5 files"));
            assert!(!head.decos.iter().any(|d| deco_text(d).starts_with("Only on")), "and has nothing to tell apart");
            fits_in(&head, w);
            fits_in(&diff_files(&v, l.split.list[2] - 17, &fit), l.split.list[2] - 17);
        }

        let s = diff_code(&v, 500, &fit);
        let numbers_beside = |text: &str| -> Vec<String> {
            let y = s.decos.iter().find_map(|d| matches!(d, Deco::Text { text: t, .. } if t == text).then(|| deco_at(d)[1])).unwrap();
            s.decos.iter().filter(|d| matches!(d, Deco::Text { text: t, .. } if t != text && deco_at(d)[1] == y)).map(deco_text).collect()
        };
        assert_eq!(numbers_beside("# A"), ["1"]);
        assert_eq!(numbers_beside("text"), ["3"], "a blank line is a line too");
        assert!(s.decos.iter().any(|d| deco_text(d) == "2"));
        assert!(!s.decos.iter().any(|d| matches!(d, Deco::Fill { .. })), "no line is marked as added or removed");
        fits_in(&s, 500);

        let message = |v: &DiffView| diff_code(v, 500, &fit).items.iter().find(|i| i.id == id::EMPTY).map(|i| i.text.clone());
        v.file = 2;
        assert_eq!(message(&v).as_deref(), Some("This file is empty."));
        v.file = 3;
        assert_eq!(message(&v).as_deref(), Some("This file is not text, so it is not shown."));
        v.file = 4;
        assert_eq!(message(&v).as_deref(), Some("This file is not shown: it is too big to show."));
        let one = DiffView { report: Report::Ready(DiffReport { on_github: true, here: true, files: v.files()[..1].to_vec() }), ..v.clone() };
        let head = diff_head(&one, &diff_layout(900, 600, NAV_W), &fit);
        assert!(head.decos.iter().any(|d| deco_text(d) == "1 file"));
        let loading = DiffView { report: Report::Loading, ..v };
        assert_eq!(diff_sub(&loading), "Reading the files…");
        assert_eq!(message(&loading).as_deref(), Some("Reading the files…"));
    }

    #[test]
    fn hovering_over_long_list_labels_does_not_change_the_width() {
        let long = "team/a-repository-with-a-very-long-name";
        let named = [SourceView { folder: "a/folder/with/a/long/path".to_string(), ..skills_view(long, vec![ok("x")]) }];
        let main = split_layout(980, HERO_H, 600, NAV_W);
        let source = nav(&named, &Page::Activity, main.list[2], 600, &fit);
        let entry = item(&source, id::NAV_REPO);
        assert!(fit(&printable(long), Font::Body, 0).0 > entry.at[2] - 48, "a long name is clipped, not given more space");
        fits_in(&source, NAV_W);

        let mut v = diff_of("old\n", "new\n");
        let Report::Ready(r) = &mut v.report else { unreachable!() };
        let path = "references/library/component-with-a-long-name\u{202e}.md";
        r.files[0].path = path.to_string();
        let diff = diff_layout(980, 600, NAV_W);
        assert_eq!(diff.split.list[2], main.list[2]);
        let files = diff_files(&v, diff.split.list[2], &fit);
        let entry = item(&files, id::FILE);
        assert!(fit(&printable(path), Font::Body, 0).0 > entry.at[2] - 48, "a long path is clipped, not given more space");
        fits_in(&files, NAV_W);
    }

    #[test]
    fn navigation_rows_span_the_list_up_to_its_edge_or_card_border() {
        for w in [MIN_LIST_W, NAV_W, 420] {
            let nav = nav(&[four_types()], &Page::Activity, w, 600, &fit);
            for entry in &nav.items {
                assert_eq!((entry.at[0], entry.at[2]), (0, w), "sidebar: {}", entry.text);
            }
            let files = diff_files(&diff_of("old", "new"), w, &fit);
            assert_eq!((files.items[0].at[0], files.items[0].at[2]), (1, w - 2), "leave only the card border");
        }
    }

    #[test]
    fn the_diff_cards_headers_and_contents_move_together_without_losing_the_selected_file_or_open_lines() {
        let old: String = (1..=30).map(|n| format!("line {n}\n")).collect();
        let mut v = diff_of(&old, &old.replace("line 15\n", "line fifteen\n"));
        let Report::Ready(r) = &mut v.report else { unreachable!() };
        r.files.push(FileChange { path: "references/library/long-component-name.md".to_string(), ..r.files[0].clone() });
        v.file = 1;
        v.gaps.push(0);
        for w in [640, 980, 1400] {
            let narrow = diff_layout(w, 680, NAV_W);
            let wide = diff_layout(w, 680, NAV_W + 20);
            let delta = wide.split.list[2] - narrow.split.list[2];
            assert!(delta > 0);
            assert_eq!(wide.split.page[2], narrow.split.page[2] - delta);
            assert_eq!(wide.split.page[0], narrow.split.page[0] + delta);
            assert_eq!(wide.code_card[0] + wide.code_card[2], w);
            for l in [&narrow, &wide, &narrow] {
                for (card, content) in [(l.files_card, l.split.list), (l.code_card, l.split.page)] {
                    assert_eq!((content[0], content[2]), (card[0], card[2]));
                }
                let head = diff_head(&v, l, &fit);
                let path = head.decos.iter().find(|d| deco_text(d) == v.files()[1].path).unwrap();
                assert_eq!(deco_at(path)[0], l.code_card[0] + 14);
                for d in head.decos.iter().filter(|d| deco_at(d)[1] >= DIFF_TOP) {
                    let [x, _, width, _] = deco_at(d);
                    let card = if deco_text(d).ends_with("files are different") { l.files_card } else { l.code_card };
                    assert!(x >= card[0] && x + width <= card[0] + card[2], "{d:?}");
                }
                let files = diff_files(&v, l.split.list[2] - 17, &fit);
                assert!(matches!(item(&files, id::FILE + 1).look, Look::Nav { selected: true, .. }));
                let code = diff_code(&v, l.split.page[2], &fit);
                assert!(code.decos.iter().any(|d| deco_text(d) == "line 2"), "the opened unchanged lines stay open");
            }
        }
    }

    #[test]
    fn the_same_lines_fold_away_until_opened_and_changed_lines_are_marked() {
        let old: String = (1..=30).map(|n| format!("line {n}\n")).collect();
        let new = old.replace("line 15\n", "line fifteen\n");
        let mut v = diff_of(&old, &new);
        let s = diff_code(&v, 500, &fit);
        let gaps: Vec<&Item> = s.items.iter().filter(|i| matches!(hit(i.id), Hit::Gap(_))).collect();
        assert_eq!(gaps.iter().map(|i| i.text.as_str()).collect::<Vec<_>>(), ["11 lines are the same", "12 lines are the same"]);
        let shows = |s: &Surface, text: &str| s.decos.iter().any(|d| matches!(d, Deco::Text { text: t, .. } if t == text));
        assert!(shows(&s, "line fifteen") && shows(&s, "line 15") && shows(&s, "−") && shows(&s, "+"));
        assert!(!shows(&s, "line 2"));
        let Hit::Gap(first) = hit(gaps[0].id) else { unreachable!() };
        v.gaps.push(first);
        let s = diff_code(&v, 500, &fit);
        assert!(shows(&s, "line 2"), "an opened run shows its lines");
        assert_eq!(s.items.iter().filter(|i| matches!(hit(i.id), Hit::Gap(_))).count(), 1);
    }

    #[test]
    fn an_opened_run_shows_each_line_with_its_numbers_in_the_files_and_no_blank_lines() {
        let old: String = (1..=30).map(|n| format!("line {n}\n\n")).collect();
        let new: String = (1..=30).map(|n| if n == 15 { "line fifteen\n".to_string() } else { format!("line {n}\n") }).collect();
        let mut v = diff_of(&old, &new);
        let first = diff_code(&v, 500, &fit).items.iter().find_map(|i| if let Hit::Gap(r) = hit(i.id) { Some(r) } else { None }).unwrap();
        v.gaps.push(first);
        let s = diff_code(&v, 500, &fit);
        let numbers_beside = |text: &str| -> Vec<String> {
            let y = s.decos.iter().find_map(|d| matches!(d, Deco::Text { text: t, .. } if t == text).then(|| deco_at(d)[1])).unwrap();
            s.decos.iter().filter(|d| matches!(d, Deco::Text { text: t, .. } if t != text && deco_at(d)[1] == y)).map(deco_text).collect()
        };
        assert_eq!(numbers_beside("line 2"), ["3", "2"]);
        assert_eq!(numbers_beside("line 11"), ["21", "11"]);
        let texts = s.decos.iter().filter(|d| matches!(d, Deco::Text { font: Font::Mono, .. })).count();
        assert_eq!(texts, 3 * 17 + 3 * 2, "17 unchanged lines with two numbers each, and the two changed lines with a number and a sign");
    }

    fn overlaps([x, y, w, h]: Rect, [ox, oy, ow, oh]: Rect) -> bool {
        x < ox + ow && ox < x + w && y < oy + oh && oy < y + h
    }

    fn deco_at(d: &Deco) -> Rect {
        match d {
            Deco::Fill { at, .. } | Deco::BandPrint { at, .. } | Deco::Logo { at, .. } | Deco::Glyph { at, .. } | Deco::Text { at, .. } => *at,
        }
    }

    fn deco_text(d: &Deco) -> String {
        if let Deco::Text { text, .. } = d { text.clone() } else { String::new() }
    }

    #[test]
    fn the_diff_header_offers_the_skills_choices_with_the_github_version_accented() {
        let v = diff_of("a\n", "b\n");
        let s = diff_head(&v, &diff_layout(900, 600, NAV_W), &fit);
        assert_eq!(item(&s, id::DIFF_ACTION).look, Look::Button { kind: Kind::BandAccent, glyph: None });
        assert!(matches!(item(&s, id::DIFF_ACTION + 1).look, Look::Button { kind: Kind::Standard, .. }));
        assert_eq!(item(&s, id::DIFF_ACTION + 1).text, "Keep my version");
        assert!(item(&s, id::DIFF_ACTION).at[0] > item(&s, id::DIFF_ACTION + 1).at[0], "the accented choice is last");
        assert_eq!(hit(id::DIFF_ACTION + 1), Hit::DiffAction(1));
        assert_eq!(item(&s, id::TITLE).text, "beta");
        fits_in(&s, 900);
        // The legend reads from this PC to GitHub, each sign beside its words.
        let x_of = |text: &str| s.decos.iter().find(|d| deco_text(d) == text).map(|d| deco_at(d)[0]).unwrap();
        assert_eq!(x_of("−") + 14, x_of("Only on this PC"));
        assert_eq!(x_of("+") + 14, x_of("Only on GitHub"));
        assert!(x_of("Only on this PC") < x_of("+"));
        assert!(diff_sub(&v).starts_with("How the copy on this PC would change to match GitHub."), "{}", diff_sub(&v));
        let gone = DiffView { report: Report::Ready(DiffReport { on_github: true, here: true, files: Vec::new() }), ..v };
        assert_eq!(diff_sub(&gone), "The copy on this PC is the same as GitHub.");
    }

    #[test]
    fn a_long_line_is_cut_and_a_tab_is_spaces() {
        assert_eq!(code_line("\tx\u{202e}"), "    x\\u{202e}");
        let long = "y".repeat(MAX_LINE_CHARS + 50);
        assert_eq!(code_line(&long).chars().count(), MAX_LINE_CHARS + 1);
    }

    #[test]
    fn the_page_shown_stays_while_it_is_there_and_otherwise_the_repository_that_needs_the_user_comes_first() {
        let shown = |id: &str| Some(Page::Repo(id.to_string()));
        let mut cfg = Config::default();
        cfg.edit(|s, _| {
            s.extend(["o/a", "o/b", "o/c"].map(source_cfg));
            s[0].lanes = s[0].lanes.clone().with(SourceKind::Agents, "o/a-agents".to_string());
        });
        let views = vec![skills_view("o/a", vec![ok("x")]), skills_view("o/b", vec![edited("e")]), unreadable_source("o/c")];
        assert_eq!(settle(shown("o/a"), &views, &cfg), shown("o/a"));
        assert_eq!(settle(shown("o/a-agents"), &views, &cfg), shown("o/a"), "a lane ID leads to its source");
        assert_eq!(settle(Some(Page::Settings), &views, &cfg), Some(Page::Settings));
        assert_eq!(settle(Some(Page::Activity), &[], &cfg), Some(Page::Activity));
        assert_eq!(settle(shown("o/removed"), &views, &cfg), shown("o/b"));
        assert_eq!(settle(None, &views, &cfg), shown("o/b"));
        let paused = vec![skills_view("o/a", vec![ok("x")]), SourceView { enabled: false, ..skills_view("o/b", vec![edited("e")]) }];
        assert_eq!(settle(None, &paused, &cfg), shown("o/a"), "a paused repository does not ask for the user");
        assert_eq!(settle(shown("o/a"), &[], &cfg), None, "the welcome page, when there is nothing else");
        let a = cfg.find_source("o/a").unwrap();
        assert_eq!(cfg.find("o/a-agents"), Some(&lane_config(a, SourceKind::Agents, "o/a-agents")), "a row's lane equals the one the settings build");
    }

    #[test]
    fn add_says_how_it_reads_the_location() {
        assert_eq!(location_hint(" owner/other "), Ok("owner/other · the whole repository on the default branch".to_string()));
        assert_eq!(location_hint("https://github.com/o/r/tree/dev/x"), Ok("o/r · dev/x (GitHub tells where the branch name ends)".to_string()));
        assert_eq!(location_hint(""), Err("Enter a repository like owner/name or paste its GitHub address.".to_string()));
        assert!(location_hint("https://github.com/o/r/blob/main/a.md").is_err());
    }

    fn location_preview(plugin: bool) -> crate::engine::LocationPreview {
        use crate::inventory::{Inventory, Item, PluginDetails, Status};
        use crate::sources::{Lanes, SourceConfig, Types};
        let lanes = Lanes::default().with(SourceKind::Skills, "tools".into()).with(SourceKind::Plugins, "tools-plugins".into());
        let source = SourceConfig { id: "tools".into(), repo: "team/tools".into(), branch: "main".into(), lanes, ..SourceConfig::default() };
        let mut inventory = Inventory::default();
        inventory.skills.push(Item { path: "skills/alpha".into(), install_name: "alpha".into(), status: Status::Installable, data: vec![] });
        let status = if plugin { Status::Installable } else { Status::Standalone };
        let data = PluginDetails { publisher: Some("Team".into()), version: Some("1.0.0".into()), ..PluginDetails::default() };
        inventory.plugins.push(Item { path: "plugins/x".into(), install_name: "x".into(), status, data });
        crate::engine::LocationPreview { source, branch: "main".into(), follows_default: true, types: Types::default(), inventory, destinations: vec![] }
    }

    fn preview_snapshot(preview: crate::engine::LocationPreview) -> std::sync::Arc<crate::app::PreviewSnapshot> {
        std::sync::Arc::new(crate::app::PreviewSnapshot::new(preview))
    }

    #[test]
    fn add_source_duplicate_refusal_wraps_and_is_replaced_by_the_next_preview() {
        use crate::app::App;
        use crate::config::Config;

        let id = format!("saved-{}", "w".repeat(120));
        let source = RepoConfig { id: id.clone(), path: String::new(), branch: String::new(), ..repo("Team/Tools") };
        let mut app = App::new(Config::from_lanes(vec![source]), "not used".into());
        let queued = app.queued().len();
        let refused = app.preview_location("team/tools", None).expect("the refusal belongs on the Add source page");
        assert_eq!(app.queued().len(), queued, "a duplicate needs no worker job");
        assert!(app.confirm_source(refused, false).is_err());

        // Like DrawText, report a too-wide word even when asked to wrap the paragraph.
        let measure = |text: &str, font, width| {
            let (w, h) = fit(text, font, width);
            let longest = if width > 0 { text.split_whitespace().map(|word| fit(word, font, 0).0).max().unwrap_or(0) } else { w };
            (w.max(longest), h)
        };
        let width = 980 - NAV_W;
        let refusal = preview_page(app.draft().unwrap(), width, &measure);
        assert_eq!(item(&refusal, id::INFO_TEXT).text, format!("This source is already set up. Its ID is '{id}'."));
        assert_eq!(item(&refusal, id::EDIT_SOURCE).text, "Edit location");
        assert_eq!(item(&refusal, id::CANCEL_SOURCE).text, "Cancel");
        assert!(!refusal.items.iter().any(|i| i.id == id::CONFIRM_SOURCE));
        assert!(refusal.height <= 680 - HERO_H);
        assert_eq!(item(&refusal, id::TITLE).text, "team/tools");
        fits_in(&refusal, width);

        app.preview_location("team/other", None).unwrap();
        let next = preview_page(app.draft().unwrap(), width, &measure);
        assert!(next.items.iter().all(|i| !i.text.contains("already set up") && !i.text.contains(&id)));
    }

    #[test]
    fn source_preview_asks_for_plugin_consent_only_when_plugins_would_sync() {
        use crate::app::DraftInput;
        let settings = SourceConfig { enabled: false, ..SourceConfig::default() };
        let input = std::sync::Arc::new(DraftInput { ticket: 1, request: 1, text: "team/tools".into(), settings: settings.clone() });
        let mut nothing = location_preview(false);
        nothing.inventory.skills.clear();
        for (stage, can_add, can_approve, cancel) in [
            (DraftStage::Loading, false, false, true),
            (DraftStage::Failed { message: "Cannot read the listing.".into(), need: None }, false, false, true),
            (DraftStage::Reviewed(preview_snapshot(nothing)), false, false, true),
            (DraftStage::Reviewed(preview_snapshot(location_preview(false))), true, false, true),
            (DraftStage::Reviewed(preview_snapshot(location_preview(true))), true, true, true),
            (DraftStage::Saving, false, false, false),
        ] {
            for width in [360, 980 - NAV_W] {
                let surface =
                    preview_page(&SourceDraft { input: input.clone(), settings: settings.clone(), previous_preview: None, stage: stage.clone() }, width, &fit);
                let text = |id| surface.items.iter().find(|i| i.id == id).map(|i| i.text.as_str());
                assert_eq!(text(id::CONFIRM_SOURCE) == Some("Add and keep in sync"), can_add, "{stage:?}");
                assert_eq!(text(id::APPROVE_SOURCE) == Some("Add and approve plugins"), can_approve, "{stage:?}");
                assert_eq!(text(id::CANCEL_SOURCE).is_some(), cancel);
                if can_add {
                    assert!(text(id::INFO_TEXT).unwrap().contains("Preview only"), "{stage:?}");
                }
                fits_in(&surface, width);
                no_overlaps(&surface);
            }
        }
    }

    #[test]
    fn source_preview_distinguishes_empty_inventory_from_types_turned_off() {
        use crate::app::DraftInput;
        let global = GlobalSettings::default();
        let mut settings = SourceConfig { enabled: false, ..SourceConfig::default() };
        settings.types.skills = Some(true);
        let input = std::sync::Arc::new(DraftInput { ticket: 1, request: 1, text: "team/tools".into(), settings: settings.clone() });
        let mut empty = location_preview(false);
        empty.inventory.skills.clear();
        empty.inventory.plugins.clear();
        let empty_draft =
            SourceDraft { input: input.clone(), settings: settings.clone(), previous_preview: None, stage: DraftStage::Reviewed(preview_snapshot(empty)) };
        let empty_surface = source_preview(
            &PreviewPage { draft: &empty_draft, global: &global, default: DEFAULT_INTERVAL, now: NOW, toggled: &HashSet::new(), sections: &HashMap::new() },
            720,
            &fit,
        );
        let empty_message = item(&empty_surface, id::INFO_TEXT).text.as_str();
        assert_eq!(empty_message, "No syncable items were found. Change the location or folder rules before adding this source.");

        let mut off = settings.clone();
        off.types.skills = Some(false);
        off.types.agents = Some(false);
        off.types.instructions = Some(false);
        off.types.plugins = Some(false);
        let off_input = std::sync::Arc::new(DraftInput { settings: off.clone(), ..(*input).clone() });
        let off_draft =
            SourceDraft { input: off_input, settings: off, previous_preview: None, stage: DraftStage::Reviewed(preview_snapshot(location_preview(false))) };
        let off_surface = preview_page(&off_draft, 720, &fit);
        assert_eq!(item(&off_surface, id::INFO_TEXT).text, "All item types are turned off. Turn on a type before adding this source.");
        assert!(!off_surface.items.iter().any(|item| item.id == id::CONFIRM_SOURCE));

        let mut plugin_off = settings.clone();
        plugin_off.types.plugins = Some(false);
        let plugin_input = std::sync::Arc::new(DraftInput { settings: plugin_off.clone(), ..(*input).clone() });
        let plugin_draft = SourceDraft {
            input: plugin_input,
            settings: plugin_off,
            previous_preview: None,
            stage: DraftStage::Reviewed(preview_snapshot(location_preview(true))),
        };
        let plugin_surface = preview_page(&plugin_draft, 720, &fit);
        assert!(plugin_surface.items.iter().any(|item| item.id == id::CONFIRM_SOURCE));
        assert!(!plugin_surface.items.iter().any(|item| item.id == id::APPROVE_SOURCE));

        let failed =
            SourceDraft { input, settings, previous_preview: None, stage: DraftStage::Failed { message: "Cannot read the listing.".into(), need: None } };
        let failed_surface = preview_page(&failed, 720, &fit);
        assert!(item(&failed_surface, id::INFO_TEXT).text.contains("The source could not be read"));
        assert!(!item(&failed_surface, id::INFO_TEXT).text.contains("No syncable items"));
    }

    #[test]
    fn source_preview_controls_name_their_purpose_and_current_state() {
        use crate::app::DraftInput;
        let global = GlobalSettings::default();
        let settings = SourceConfig { enabled: false, ..SourceConfig::default() };
        let input = std::sync::Arc::new(DraftInput { ticket: 1, request: 1, text: "team/tools".into(), settings: settings.clone() });
        let draft = SourceDraft {
            input: input.clone(),
            settings: settings.clone(),
            previous_preview: None,
            stage: DraftStage::Reviewed(preview_snapshot(location_preview(false))),
        };
        let render = |draft: &SourceDraft| {
            source_preview(
                &PreviewPage { draft, global: &global, default: DEFAULT_INTERVAL, now: NOW, toggled: &HashSet::new(), sections: &HashMap::new() },
                720,
                &fit,
            )
        };

        let off = render(&draft);
        assert_eq!(item(&off, id::EVERY).text, "Sync every\nDefault (1 day)");
        assert!(!off.items.iter().any(|i| i.id == id::SYNC_SOURCE), "an unsaved source has nothing to sync yet");
        assert_eq!(item(&off, id::ENABLED).text, "Keep in sync: Off");
        assert!(matches!(item(&off, id::ENABLED).look, Look::Toggle { on: false }));

        let mut enabled = draft.clone();
        enabled.settings.enabled = true;
        let on = render(&enabled);
        assert_eq!(item(&on, id::ENABLED).text, "Keep in sync: On");
        assert!(matches!(item(&on, id::ENABLED).look, Look::Toggle { on: true }));
    }

    #[test]
    fn preview_uses_shared_editable_source_sections_with_detected_zero_counts() {
        use crate::inventory::{Item, Status};
        let mut preview = location_preview(false);
        preview.inventory.agents.push(Item {
            path: ".github/agents/review.agent.md".into(),
            install_name: "review.agent.md".into(),
            status: Status::Installable,
            data: None,
        });
        preview.inventory.instructions.push(Item {
            path: ".github/instructions/style.instructions.md".into(),
            install_name: "style.instructions.md".into(),
            status: Status::Installable,
            data: None,
        });
        preview.inventory.plugins.clear();
        let settings = SourceConfig { enabled: false, ..preview.source.clone() };
        let input = std::sync::Arc::new(crate::app::DraftInput { ticket: 1, request: 1, text: "team/tools".into(), settings: settings.clone() });
        let draft = SourceDraft { input, settings, previous_preview: None, stage: DraftStage::Reviewed(preview_snapshot(preview)) };
        let surface = preview_page(&draft, 720, &fit);
        assert!(matches!(item(&surface, id::SECTION_WHAT).look, Look::Section { open: true, .. }));
        assert!(item(&surface, id::SECTION_WHAT).text.contains("Skills on; Agents on; Instructions on; Plugins on"));
        assert_eq!(item(&surface, id::SECTION_KIND).text, "Skills (1), collapsed.");
        assert_eq!(item(&surface, id::SECTION_KIND).at[3], 56);
        assert_eq!(item(&surface, id::SECTION_KIND + 1).text, "Agents (1), collapsed.");
        assert_eq!(item(&surface, id::SECTION_KIND + 2).text, "Instructions (1), collapsed.");
        assert_eq!(item(&surface, id::SECTION_KIND + 3).text, "Plugins (0), collapsed.");
        assert!(matches!(item(&surface, id::SECTION_KIND).look, Look::Section { open: false, .. }));
        assert!(!surface.items.iter().any(|item| item.id == id::SKILL), "item rows start collapsed");
        assert!(matches!(item(&surface, id::ENABLED).look, Look::Toggle { on: false }));
        assert_eq!(item(&surface, id::ENABLED).text, "Keep in sync: Off");
        let mut sections = HashMap::new();
        sections.insert(SectionKey::Kind(SourceKind::Skills), true);
        sections.insert(SectionKey::Kind(SourceKind::Agents), true);
        sections.insert(SectionKey::Kind(SourceKind::Instructions), true);
        let global = GlobalSettings::default();
        let toggled = HashSet::new();
        let open = source_preview(
            &PreviewPage { draft: &draft, global: &global, default: DEFAULT_INTERVAL, now: NOW, toggled: &toggled, sections: &sections },
            720,
            &fit,
        );
        assert!(matches!(item(&open, id::SECTION_KIND).look, Look::Section { open: true, .. }));
        assert!(matches!(&item(&open, id::SKILL).look, Look::Row { commands, .. } if commands == &[RowCmd::CopyLink, RowCmd::OnGitHub]));
        assert!(matches!(&item(&open, skill_id(1, 0)).look, Look::Row { commands, .. } if commands == &[RowCmd::CopyLink, RowCmd::OnGitHub]));
        assert!(matches!(&item(&open, skill_id(2, 0)).look, Look::Row { commands, .. } if commands == &[RowCmd::CopyLink, RowCmd::OnGitHub]));
        fits_in(&surface, 720);
        no_overlaps(&surface);
        fits_in(&open, 720);
        no_overlaps(&open);
    }

    fn no_overlaps(surface: &Surface) {
        for (n, a) in surface.items.iter().enumerate() {
            for b in &surface.items[n + 1..] {
                let apart = a.at[0] + a.at[2] <= b.at[0] || b.at[0] + b.at[2] <= a.at[0] || a.at[1] + a.at[3] <= b.at[1] || b.at[1] + b.at[3] <= a.at[1];
                assert!(apart, "{} and {} overlap: {:?} {:?}", a.id, b.id, a.at, b.at);
            }
        }
    }

    #[test]
    fn continuation_failed_and_empty_previews_offer_both_retry_and_edit() {
        use crate::app::DraftInput;
        let mut nothing = location_preview(false);
        nothing.inventory.skills.clear();
        for stage in [DraftStage::Reviewed(preview_snapshot(nothing)), DraftStage::Failed { message: "No such branch.".into(), need: None }] {
            let settings = SourceConfig { enabled: false, ..SourceConfig::default() };
            let draft = SourceDraft {
                input: std::sync::Arc::new(DraftInput { ticket: 1, request: 1, text: "team/tools".into(), settings: settings.clone() }),
                settings,
                previous_preview: None,
                stage,
            };
            let surface = preview_page(&draft, 360, &fit);
            assert!(surface.items.iter().any(|i| i.text == "Retry"), "a preview that could not be added needs Retry");
            assert!(surface.items.iter().any(|i| i.text == "Edit location"), "a preview that could not be added needs Edit");
            assert!(!surface.items.iter().any(|i| i.id == id::CONFIRM_SOURCE || i.id == id::APPROVE_SOURCE));
            fits_in(&surface, 360);
        }

        let settings = SourceConfig { enabled: false, ..SourceConfig::default() };
        let input = std::sync::Arc::new(DraftInput { ticket: 1, request: 2, text: "team/tools".into(), settings: settings.clone() });
        let previous_preview = preview_snapshot(location_preview(false));
        for stage in [DraftStage::Loading, DraftStage::Failed { message: "No network.".into(), need: None }] {
            let draft = SourceDraft { input: input.clone(), settings: settings.clone(), previous_preview: Some(previous_preview.clone()), stage };
            let surface = preview_page(&draft, 360, &fit);
            assert!(surface.items.iter().any(|i| i.id == id::SECTION_KIND && i.text == "Skills (1), collapsed."));
            assert!(!surface.items.iter().any(|i| i.id == id::CONFIRM_SOURCE || i.id == id::APPROVE_SOURCE));
            if matches!(draft.stage, DraftStage::Loading) {
                assert!(surface.decos.iter().any(|deco| matches!(deco, Deco::Text { text, .. } if text == "Refreshing preview")));
                assert!(item(&surface, id::INFO_TEXT).text.contains("previous preview stays visible"));
            } else {
                assert!(item(&surface, id::INFO_TEXT).text.contains("previous preview is shown below"));
            }
        }
    }

    #[test]
    fn issue8_a_preview_that_finds_nothing_to_sync_leads_with_edit() {
        use crate::app::DraftInput;
        let mut nothing = location_preview(false);
        nothing.inventory.skills.clear();
        let settings = SourceConfig { enabled: false, ..SourceConfig::default() };
        let input = std::sync::Arc::new(DraftInput { ticket: 1, request: 1, text: "team/tools".into(), settings: settings.clone() });
        let (accent, standard) = (Look::Button { kind: Kind::Accent, glyph: None }, Look::Button { kind: Kind::Standard, glyph: None });
        let cases = [
            (DraftStage::Reviewed(preview_snapshot(nothing)), id::EDIT_SOURCE, id::RETRY_SOURCE),
            (DraftStage::Failed { message: "No network.".into(), need: None }, id::RETRY_SOURCE, id::EDIT_SOURCE),
        ];
        for (stage, lead, other) in cases {
            let draft = SourceDraft { input: input.clone(), settings: settings.clone(), previous_preview: None, stage };
            let s = preview_page(&draft, 360, &fit);
            let (first, second) = (item(&s, lead), item(&s, other));
            assert_eq!((&first.look, &second.look), (&accent, &standard), "{:?} leads with {:?}", draft.stage, first.text);
            assert!((first.at[1], first.at[0]) < (second.at[1], second.at[0]), "{:?}: the leading button comes first", draft.stage);
        }
    }
    #[test]
    fn a_question_has_a_text_box_only_with_a_field_and_its_buttons_below_everything() {
        let q = Question {
            heading: "Remove o/a?".to_string(),
            text: "Its skills are no longer kept up to date.".to_string(),
            field: None,
            focused: false,
            combo: None,
            choices: vec!["Leave them".to_string(), "Delete them".to_string()],
            choice: 1,
            note: Some((glyph::LOCK, "A note".to_string())),
            ok: "Remove".to_string(),
            cancel: String::new(),
        };
        let (s, edit) = ask(&q, &fit);
        assert_eq!(edit, None);
        let on: Vec<i32> = s.items.iter().filter(|i| i.look == Look::Radio { on: true }).map(|i| i.id).collect();
        assert_eq!(on, vec![ask_id::CHOICE + 1]);
        let lowest = s.items.iter().filter(|i| ![ask_id::OK, ask_id::CANCEL].contains(&i.id)).map(|i| i.at[1] + i.at[3]).max().unwrap_or(0);
        assert_eq!(item(&s, ask_id::OK).text, "Remove");
        assert_eq!(item(&s, ask_id::CANCEL).text, "Cancel");
        assert!(item(&s, ask_id::OK).at[1] > lowest);
        assert!(s.height >= item(&s, ask_id::OK).at[1] + 32);
        fits_in(&s, ASK_W);

        let typed = Question {
            field: Some(("Repository".to_string(), Hint::Err("Not a repository".to_string()))),
            combo: Some(("Sync every".into(), vec!["6 hours".into()], "6 hours".into())),
            choices: Vec::new(),
            ..q
        };
        let (s, edit) = ask(&typed, &fit);
        let [ex, ey, ew, eh] = edit.expect("a text box");
        assert!(ex >= 0 && ex + ew <= ASK_W);
        assert!(item(&s, ask_id::LABEL).at[1] + LINE_H <= ey && ey + eh <= item(&s, ask_id::HINT).at[1]);
        assert_eq!(item(&s, ask_id::HINT).text, "Not a repository");
        assert_eq!(item(&s, ask_id::COMBO).text, "Sync every\n6 hours");
        assert_eq!(item(&s, ask_id::HINT).look, Look::Text { font: Font::Caption, ink: Role::Err, flags: WRAP });

        let offer = Question { ok: "Turn on".to_string(), cancel: "Not now".to_string(), ..typed };
        assert_eq!(item(&ask(&offer, &fit).0, ask_id::CANCEL).text, "Not now");
    }

    fn wizard_fits(s: &Surface, step: &str, fit: Fit) {
        use wizard_id as w;

        fits_in(s, ASK_W);
        no_overlaps(s);
        let mut ids = HashSet::new();
        for i in &s.items {
            assert!(ids.insert(i.id) && (500..=524).contains(&i.id), "duplicate or unreserved id: {}", i.id);
            assert_eq!(hit(i.id), Hit::Other(i.id), "wizard id clashes with a main-window range");
            assert!(![id::SIGN_IN_PREVIEW, id::SIGN_IN_SOURCE, id::SIGN_IN_SETTINGS, ask_id::OK, ask_id::CANCEL, ask_id::EDIT].contains(&i.id));
            assert!(i.at[1] >= 0 && i.at[2] > 0 && i.at[3] > 0 && i.at[1] + i.at[3] <= s.height, "{} is out of bounds", i.id);
            if let Look::Button { kind, glyph } = i.look {
                let font = if kind == Kind::Link { Font::Caption } else { Font::Body };
                assert!(fit(&i.text, font, 0).0 + glyph.map_or(0, |_| 20) < i.at[2], "button doesn't fit: {}", i.text);
            }
        }
        for d in &s.decos {
            if let Deco::Glyph { at, .. } = d {
                assert!(s.items.iter().all(|i| !overlaps(*at, i.at)), "a leading glyph overlaps a child control");
            }
        }
        let caption = item(s, w::STEP);
        assert_eq!(caption.text, step);
        assert_eq!(caption.look, Look::Text { font: Font::Caption, ink: Role::Text2, flags: ONE_LINE });
        assert!(caption.at[1] + caption.at[3] <= item(s, w::HEADING).at[1]);
        assert!(!caption.focusable());
        assert!(s.decos.iter().any(|d| matches!(d, Deco::Fill { at, fill: Role::DialogFoot, .. } if *at == [0, s.height - FOOT_H, ASK_W, FOOT_H])));
    }

    #[test]
    fn wizard_choose_page_supports_dim_rows_and_lit_unselected_rows() {
        use wizard_id as w;

        let gh_found = "Found on this PC. You approve on GitHub with a code.";
        let gh_signed_in = "Found on this PC. Already signed in.";
        let git_found = "Git Credential Manager found. It keeps GitHub sign-ins for Git.";
        let env_found = "Found on this PC. The app checks it with GitHub first.";
        let env_unset = "Not set on this PC. You can use another environment variable.";
        let rate_limit = "GitHub is limiting how often this PC can check. Signing in raises the limit.";
        let choices = |gh, git, name: &str, env, enabled: [bool; 4]| {
            [
                WizardRadio { title: "Sign in with the GitHub CLI".into(), caption: gh, enabled: enabled[0] },
                WizardRadio { title: "Sign in through Git".into(), caption: git, enabled: enabled[1] },
                WizardRadio { title: format!("Use the token in {name}"), caption: env, enabled: enabled[2] },
                WizardRadio { title: "Paste a token".into(), caption: "Create one on GitHub and paste it here.".into(), enabled: enabled[3] },
            ]
        };
        let unavailable = |env, enabled| choices("Not found on this PC.".into(), "Git is not installed on this PC.".into(), "GITHUB_TOKEN", env, enabled);
        let pages = [
            (
                "GitHub could not find octocat/private-skills. If it is private, sign in so the app can read it.",
                choices(gh_found.into(), git_found.into(), "GITHUB_TOKEN", env_found.into(), [true; 4]),
                Way::GitHubCli,
                Opened::ByItself,
                false,
            ),
            (rate_limit, unavailable(env_unset.into(), [false, false, true, true]), Way::Paste, Opened::ByButton, false),
            (
                "GitHub no longer accepts the token saved on this PC. It may have expired or been revoked.",
                choices(gh_signed_in.into(), git_found.into(), "MY_PAT", env_found.into(), [true; 4]),
                Way::GitHubCli,
                Opened::ByItself,
                false,
            ),
            (rate_limit, unavailable("Not set on this PC.".into(), [false, false, false, true]), Way::Paste, Opened::ByButton, true),
        ];
        for (text, rows, selected, opened, alternate_env_link) in pages {
            let q = Question { heading: "Sign in to GitHub".into(), text: text.into(), ..Question::default() };
            let p =
                WizardPage::Ways { opened, rows, selected: Some(selected), check_again_enabled: true, next_enabled: true, alternate_env_link, status: None };
            for dpi in [96, 120, 144, 192] {
                let fit = |t: &str, f, width| super::super::paint::measure(t, f, width, dpi);
                let s = q.wizard(&p, &fit);
                wizard_fits(&s, "Step 1 of 2", &fit);
                let WizardPage::Ways { rows, .. } = &p else { unreachable!() };
                for ((way, id), row) in w::ROWS.into_iter().zip(rows) {
                    let i = item(&s, id);
                    assert_eq!(w::way(id), Some(way));
                    assert_eq!(i.look, Look::RadioDetail { on: way == selected });
                    assert_eq!(i.focusable(), row.enabled);
                    let (ring, title, caption) = radio_detail_parts(i.at);
                    assert!(!overlaps(ring, title) && !overlaps(ring, caption) && !overlaps(title, caption));
                    if !alternate_env_link || way != Way::Environment {
                        assert_eq!(i.text, two_lines(&row.title, &row.caption));
                        assert!(fit(&row.caption, Font::Caption, caption[2]).1 <= caption[3]);
                    }
                }
                let check = item(&s, w::CHECK_AGAIN);
                assert_eq!(check.text, "Check again");
                assert_eq!(check.look, Look::Button { kind: Kind::Link, glyph: None });
                assert!(check.focusable());
                assert_eq!(s.items.iter().any(|i| i.id == w::ENV_LINK), alternate_env_link);
                if alternate_env_link {
                    assert!(matches!(item(&s, w::ENV_CAPTION).look, Look::Text { ink: Role::Text2, .. }));
                }
                assert_eq!(w::way(w::CHECK_AGAIN), None);
                let next = item(&s, w::PRIMARY);
                let cancel = item(&s, w::CANCEL);
                assert_eq!(next.text, "Next");
                assert!(next.focusable());
                assert_eq!(cancel.text, if opened == Opened::ByItself { "Not now" } else { "Cancel" });
                assert_eq!(next.at[2], cancel.at[2]);
                assert!(!s.items.iter().any(|i| i.id == w::BACK));
                assert!(s.height < 480, "step one at {dpi} DPI: {} DIP", s.height);
            }
        }

        let q = Question { heading: "Sign in to GitHub".into(), ..Question::default() };
        let p = WizardPage::Ways {
            opened: Opened::ByButton,
            rows: unavailable(env_unset.into(), [false, false, true, true]),
            selected: Some(Way::GitHubCli),
            check_again_enabled: false,
            next_enabled: true,
            alternate_env_link: false,
            status: Some(WizardStatus::Waiting("Checking this PC…".into())),
        };
        let s = q.wizard(&p, &fit);
        assert_eq!(item(&s, w::WAY_GH).look, Look::RadioDetail { on: false });
        assert_eq!(item(&s, w::WAY_ENV).look, Look::RadioDetail { on: false });
        assert!(item(&s, w::WAY_ENV).focusable());
        assert!(!item(&s, w::CHECK_AGAIN).focusable() && !item(&s, w::PRIMARY).focusable());
        assert_eq!(item(&s, w::STATUS).text, "Checking this PC…");
        wizard_fits(&s, "Step 1 of 2", &fit);
    }

    #[test]
    fn wizard_a_wrapped_radio_caption_stays_inside_its_click_target() {
        use wizard_id as w;

        let caption = "The app checks the selected environment variable with GitHub first. An accepted token is saved in Windows Credential Manager.";
        let rows = std::array::from_fn(|i| WizardRadio {
            title: format!("Choice {}", i + 1),
            caption: if i == 2 { caption } else { "A description." }.into(),
            enabled: true,
        });
        let p = WizardPage::Ways {
            opened: Opened::ByButton,
            rows,
            selected: Some(Way::Environment),
            check_again_enabled: true,
            next_enabled: false,
            alternate_env_link: false,
            status: None,
        };
        let s = Question { heading: "Sign in to GitHub".into(), ..Question::default() }.wizard(&p, &caption_fit);
        let row = item(&s, w::WAY_ENV);
        let (_, _, caption_at) = radio_detail_parts(row.at);
        assert_eq!(caption_at[3], 32);
        assert!(caption_at[1] + caption_at[3] < item(&s, w::WAY_PASTE).at[1]);
        assert_eq!(row.text, two_lines("Choice 3", caption));
        assert!(row.focusable() && !item(&s, w::PRIMARY).focusable());
        wizard_fits(&s, "Step 1 of 2", &caption_fit);
    }

    #[test]
    fn wizard_details_and_finish_pages_fit_with_edits_status_links_and_notes() {
        use wizard_id as w;

        let owned_copy = |text: &str| Some((glyph::LOCK, text.into()));
        let note_info = |text: &str| Some((glyph::INFO, text.into()));
        let question = |heading: &str, text: &str, ok: &str, note, focused| Question {
            heading: heading.into(),
            text: text.into(),
            ok: ok.into(),
            note,
            focused,
            ..Question::default()
        };
        let git = |status, primary: &str, primary_enabled| {
            (
                question(
                    "Sign in through Git",
                    "Git Credential Manager keeps your GitHub sign-in for Git. If it has none yet, it opens its own window so you can sign in.",
                    primary,
                    owned_copy("The app saves its own copy in Windows Credential Manager. Git's copy is not changed."),
                    false,
                ),
                WizardPage::Details(WizardDetails { status, primary_enabled, ..WizardDetails::default() }),
            )
        };
        let env = |name: &str, status, primary_enabled| {
            (
                question(
                    "Use an environment variable",
                    "Name the variable that holds your token. The app checks it with GitHub and uses it if GitHub accepts it. The token is never shown.",
                    "Check and use it",
                    owned_copy("The app saves its own copy in Windows Credential Manager and remembers the name. The variable itself is not changed."),
                    true,
                ),
                WizardPage::Details(WizardDetails {
                    field: Some(WizardField::Name { initial: name.into() }),
                    edit_enabled: true,
                    status,
                    primary_enabled,
                    ..WizardDetails::default()
                }),
            )
        };
        let paste = |status, primary_enabled| {
            (
                question(
                    "Paste a token",
                    "It is kept in Windows Credential Manager and used automatically when a repository can't be read without it, or when GitHub limits app update checks. Read access to contents is enough.",
                    "Save and check",
                    None,
                    true,
                ),
                WizardPage::Details(WizardDetails {
                    steps: Some(WizardSteps {
                        link: "Open the token page on GitHub".into(),
                        caption: "Name, owner and read-only access are filled in for you.".into(),
                        repository: Some("Under Repository access, choose octocat/private-skills.".into()),
                        paste: "Choose Generate token, copy it, and paste it below.".into(),
                    }),
                    field: Some(WizardField::Token),
                    edit_enabled: true,
                    status,
                    primary_enabled,
                    ..WizardDetails::default()
                }),
            )
        };
        let cases = [
            (
                question(
                    "Sign in with the GitHub CLI",
                    "Approve the sign-in on GitHub with this code. The GitHub CLI keeps the sign-in; this app saves nothing.",
                    "Copy code and open GitHub",
                    note_info(
                        "GitHub will say the GitHub CLI wants access to your repositories and organizations. That is the GitHub CLI's own request; this app only reads.",
                    ),
                    false,
                ),
                WizardPage::Details(WizardDetails {
                    caption: Some(r"Using C:\Program Files\GitHub CLI\gh.exe".into()),
                    code: Some("A1B2-C3D4".into()),
                    status: Some(WizardStatus::Waiting("Waiting for you to approve on GitHub…".into())),
                    primary_enabled: true,
                    ..WizardDetails::default()
                }),
            ),
            (
                question(
                    "Use the GitHub CLI's sign-in",
                    "The GitHub CLI on this PC is signed in as octocat. The app can use that sign-in whenever it needs one.",
                    "Use octocat's sign-in",
                    note_info("GitHub no longer accepts the token saved on this PC, so it will be removed. The GitHub CLI keeps its own sign-in."),
                    false,
                ),
                WizardPage::Details(WizardDetails { primary_enabled: true, ..WizardDetails::default() }),
            ),
            git(Some(WizardStatus::Waiting("Waiting for you to sign in in the Git Credential Manager window…".into())), "Use Git's sign-in", false),
            env("GITHUB_TOKEN", Some(WizardStatus::Ok("Found a token in GITHUB_TOKEN on this PC.".into())), true),
            env("GH_TOKEN", Some(WizardStatus::Plain("Nothing in GH_TOKEN on this PC.".into())), false),
            env("BUILD_KEY", Some(WizardStatus::Err("Found BUILD_KEY, but it does not look like a GitHub token. Nothing was sent to GitHub.".into())), false),
            paste(Some(WizardStatus::Plain("Paste a personal access token. It is hidden as you type.".into())), false),
            (
                question(
                    "Signed in as octocat",
                    "Tiny Skill Sync is checking octocat/private-skills again now.",
                    "",
                    owned_copy("The GitHub CLI keeps this sign-in. Tiny Skill Sync saved nothing."),
                    false,
                ),
                WizardPage::Finish { status: Some(WizardStatus::Ok("GitHub confirmed this sign-in can read octocat/private-skills.".into())) },
            ),
            paste(Some(WizardStatus::Err("GitHub did not accept that token. Check that you copied all of it and that it has not expired.".into())), true),
            paste(
                Some(WizardStatus::Err(
                    "This token works, but octocat can't see octocat/private-skills. Give the token access to it, or ask the organization to approve it."
                        .into(),
                )),
                true,
            ),
            git(Some(WizardStatus::Err("Git Credential Manager closed before a sign-in finished.".into())), "Try again", true),
            (
                question("Use the GitHub CLI's sign-in", "", "Use sign-in", None, false),
                WizardPage::Details(WizardDetails {
                    status: Some(WizardStatus::Info("Checking the GitHub CLI's sign-in…".into())),
                    ..WizardDetails::default()
                }),
            ),
            (
                question("Sign in with the GitHub CLI", "Approve the sign-in on GitHub with this code.", "Try again", None, false),
                WizardPage::Details(WizardDetails {
                    status: Some(WizardStatus::Err("The code expired.".into())),
                    primary_enabled: true,
                    ..WizardDetails::default()
                }),
            ),
        ];
        let mut max_height = 0;
        for dpi in [96, 120, 144, 192] {
            let fit = |t: &str, f, width| super::super::paint::measure(t, f, width, dpi);
            for (q, p) in &cases {
                let s = q.wizard(p, &fit);
                wizard_fits(&s, "Step 2 of 2", &fit);
                let primary = item(&s, w::PRIMARY);
                assert_eq!(primary.at[1], s.height - FOOT_H + 20);
                max_height = max_height.max(s.height);
                let status = match p {
                    WizardPage::Details(d) => {
                        let back = item(&s, w::BACK);
                        let cancel = item(&s, w::CANCEL);
                        assert_eq!((primary.at[2], back.at[2], cancel.at[2]), (204, 100, 100));
                        assert_eq!((primary.text.as_str(), back.text.as_str(), cancel.text.as_str()), (q.ok.as_str(), "Back", "Cancel"));
                        assert_eq!((back.at[0], cancel.at[0]), (primary.at[0] + 204 + 8, back.at[0] + 100 + 8));
                        assert!(back.focusable() && cancel.focusable());
                        assert_eq!(primary.focusable(), d.primary_enabled);
                        if let Some(field) = &d.field {
                            let (id, secret, initial) = match field {
                                WizardField::Name { initial } => (w::NAME, false, initial.as_str()),
                                WizardField::Token => (w::TOKEN, true, ""),
                            };
                            let edit = item(&s, id);
                            assert_eq!((&edit.look, edit.text.as_str()), (&Look::Edit { secret }, initial));
                            assert!(edit.focusable());
                            assert!(item(&s, w::FIELD_LABEL).at[1] + LINE_H <= edit.at[1]);
                        }
                        if d.code.is_some() {
                            let code = item(&s, w::CODE);
                            assert!(matches!(code.look, Look::Code) && !code.focusable());
                            assert_eq!(code.text, "A1B2-C3D4");
                        }
                        if d.steps.is_some() {
                            assert_eq!(item(&s, w::TOKEN_LINK).look, Look::Button { kind: Kind::Link, glyph: Some(glyph::OPEN) });
                            assert!(item(&s, w::TOKEN_LINK).focusable());
                        }
                        d.status.as_ref()
                    }
                    WizardPage::Finish { status } => {
                        assert_eq!(primary.text, "Finish");
                        assert_eq!(primary.at[2], ASK_W - 2 * PAD_X);
                        assert_eq!(s.items.iter().filter(|i| i.focusable()).map(|i| i.id).collect::<Vec<_>>(), [w::PRIMARY]);
                        status.as_ref()
                    }
                    WizardPage::Ways { .. } => unreachable!(),
                };
                if let Some(status) = status {
                    let (text, mark, ink) = match status {
                        WizardStatus::Plain(t) => (t, None, Role::Text2),
                        WizardStatus::Ok(t) => (t, Some((glyph::OK, Role::Ok)), Role::Text2),
                        WizardStatus::Err(t) => (t, Some((glyph::ERROR_BADGE, Role::Err)), Role::Err),
                        WizardStatus::Waiting(t) => (t, Some((glyph::SYNC, Role::AccentText)), Role::Text2),
                        WizardStatus::Info(t) => (t, Some((glyph::INFO, Role::Text2)), Role::Text2),
                    };
                    let line = item(&s, w::STATUS);
                    assert_eq!(&line.text, text);
                    assert_eq!(line.look, Look::Text { font: Font::Caption, ink, flags: WRAP });
                    let expected = mark.map(|(ch, ink)| (ch, ink, [PAD_X, line.at[1], 12, 16]));
                    let actual = s.decos.iter().find_map(|d| match d {
                        Deco::Glyph { ch, ink, at, .. } if at[1] == line.at[1] => Some((*ch, *ink, *at)),
                        _ => None,
                    });
                    assert_eq!(actual, expected);
                }
                if let Some((ch, text)) = &q.note {
                    let note = item(&s, w::NOTE);
                    assert_eq!(&note.text, text);
                    assert!(s.decos.iter().any(|d| matches!(d, Deco::Glyph { ch: c, at, ink: Role::Text, .. } if c == ch && at[1] == note.at[1])));
                }
            }
        }
        println!("Tallest step-two or finish client: {max_height} DIP");
        assert!((400..=472).contains(&max_height), "not close to a 480 px dialog: {max_height} DIP before the frame");
    }
}
