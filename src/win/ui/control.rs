//! The controls. One window class, [`CTL_CLASS`], draws every kind the app shows (its [`Look`]); a panel
//! ([`PANEL_CLASS`]) holds them, scrolls them and draws what is behind them: cards, dividers, icons and plain text.
//!
//! A page is described as a [`Surface`] and given to [`set`], which matches it against the controls already there by
//! id: a control that stays keeps its window, so the keyboard focus and the mouse hover survive a refresh. Each control
//! is a real child window with the id and the text of what it shows, so the tests (and screen readers) can find it.
//! A window costs about 0.15 ms to make, so only the controls near the part of the page shown are made ([`NEAR`]); the
//! others are made as the page scrolls to them, or when asked for by id ([`child`]).
//!
//! A control has no background of its own: it asks its parent to draw what is under it into the same bitmap first
//! ([`WM_PAINTBG`]), so rounded corners and tints blend with the card or page beneath.

use std::borrow::Cow;
use std::cell::{OnceCell, RefCell};
use std::collections::HashMap;
use std::mem::{size_of, zeroed};
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, DC_BRUSH, DT_CENTER, DT_EDITCONTROL, DT_END_ELLIPSIS, DT_RIGHT, DT_SINGLELINE, DT_VCENTER, DT_WORDBREAK, EndPaint, GetStockObject, HDC,
    MapWindowPoints, PAINTSTRUCT, RDW_ALLCHILDREN, RDW_INVALIDATE, RedrawWindow, SetBkColor, SetDCBrushColor, SetTextColor,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Controls::{
    EM_LIMITTEXT, SetScrollInfo, SetWindowTheme, TTF_IDISHWND, TTF_SUBCLASS, TTM_ADDTOOLW, TTM_DELTOOLW, TTM_RELAYEVENT, TTM_SETMAXTIPWIDTH, TTS_ALWAYSTIP,
    TTS_NOPREFIX, TTTOOLINFOW, WM_MOUSELEAVE,
};
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    EnableWindow, GetCapture, GetFocus, GetKeyState, IsWindowEnabled, ReleaseCapture, SetCapture, SetFocus, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent,
    VK_APPS, VK_END, VK_F10, VK_HOME, VK_LEFT, VK_RETURN, VK_RIGHT, VK_SHIFT, VK_SPACE,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, BM_CLICK, CREATESTRUCTW, CreatePopupMenu, CreateWindowExW, DLGC_WANTMESSAGE, DefWindowProcW, DestroyMenu, DestroyWindow, ES_AUTOHSCROLL,
    ES_PASSWORD, GA_ROOT, GWLP_USERDATA, GetAncestor, GetClientRect, GetCursorPos, GetDlgCtrlID, GetDlgItem, GetParent, GetScrollInfo, GetWindowLongPtrW,
    GetWindowRect, HMENU, HTCLIENT, HTTRANSPARENT, HWND_TOP, IDC_SIZEWE, IsChild, IsWindow, LoadCursorW, MF_CHECKED, MF_SEPARATOR, MF_STRING, MSG, SB_BOTTOM,
    SB_LINEDOWN, SB_LINEUP, SB_PAGEDOWN, SB_PAGEUP, SB_THUMBTRACK, SB_TOP, SB_VERT, SCROLLINFO, SIF_PAGE, SIF_POS, SIF_RANGE, SIF_TRACKPOS,
    SPI_GETWHEELSCROLLLINES, SW_INVALIDATE, SW_SCROLLCHILDREN, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOREDRAW, SWP_NOSIZE, SWP_NOZORDER, ScrollWindowEx,
    SendMessageW, SetCursor, SetWindowLongPtrW, SetWindowPos, SetWindowTextW, SystemParametersInfoW, TPM_RETURNCMD, TPM_RIGHTALIGN, TrackPopupMenuEx,
    UIS_INITIALIZE, UISF_HIDEACCEL, UISF_HIDEFOCUS, WM_APP, WM_CAPTURECHANGED, WM_CHANGEUISTATE, WM_COMMAND, WM_CTLCOLOREDIT, WM_CTLCOLORSTATIC, WM_ENABLE,
    WM_ERASEBKGND, WM_GETDLGCODE, WM_KEYDOWN, WM_KILLFOCUS, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCCREATE,
    WM_NCDESTROY, WM_NCHITTEST, WM_PAINT, WM_PRINTCLIENT, WM_QUERYUISTATE, WM_SETCURSOR, WM_SETFOCUS, WM_SETFONT, WM_SETTEXT, WM_SIZE, WM_SYSKEYDOWN,
    WM_UPDATEUISTATE, WM_VSCROLL, WS_CHILD, WS_CLIPCHILDREN, WS_CLIPSIBLINGS, WS_DISABLED, WS_EX_CONTROLPARENT, WS_EX_NOPARENTNOTIFY, WS_POPUP, WS_TABSTOP,
    WS_VISIBLE, WS_VSCROLL,
};

use super::page::{self, Hit, SplitKey};
use super::paint::{self, Font, Rect, Tone, glyph};
use super::theme::{self, Role};
use super::{register_class, scale, text_of};
use crate::board::CopyWitness;
use crate::win::wide;

pub const CTL_CLASS: &str = "TinySkillSyncCtl";
pub const PANEL_CLASS: &str = "TinySkillSyncPanel";
/// Sent to a window to draw what is under one of its children into the canvas, whose origin is already set.
pub const WM_PAINTBG: u32 = WM_APP + 5;
/// From a control that got the focus to its panel, which scrolls it into view.
const WM_REVEAL: u32 = WM_APP + 6;
/// To the top-level window: move to x (in its client pixels), or commit when capture ends (`wParam` is nonzero).
pub(super) const WM_SPLIT_DRAG: u32 = WM_APP + 7;
/// To the top-level window: a virtual key and whether Shift is down.
pub(super) const WM_SPLIT_KEY: u32 = WM_APP + 8;
const MK_LBUTTON: WPARAM = 1;
pub const BN_CLICKED: u32 = 0;
/// The code a combo sends after updating its window text; [`combo_value`] reads the chosen entry.
pub const CBN_SELENDOK: u32 = 9;
/// Ask the owner to show *all* currently available commands, including those shown inline.
pub const ROW_MENU: u32 = 0x110;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum RowCmd {
    Open = 0x100,
    Preview,
    CopyPath,
    CopyLink,
    OnGitHub,
    Compare,
    ManageAgain,
}

impl RowCmd {
    pub fn label(self) -> &'static str {
        match self {
            Self::Open => "Open folder",
            Self::Preview => "Preview",
            Self::CopyPath => "Copy path",
            Self::CopyLink => "Copy GitHub link",
            Self::OnGitHub => "Open on GitHub",
            Self::Compare => "Show changes",
            Self::ManageAgain => "Manage again",
        }
    }

    /// The label, naming the copy a grouped row's folder commands read ("Open Codex folder"); `copy` is its printable
    /// destination name, or None for a plain row.
    pub fn label_for(self, copy: Option<&str>) -> Cow<'static, str> {
        match (self, copy) {
            (Self::Open, Some(name)) => format!("Open {name} folder").into(),
            (Self::CopyPath, Some(name)) => format!("Copy {name} path").into(),
            (Self::Preview, Some(name)) => format!("Preview {name} copy").into(),
            _ => self.label().into(),
        }
    }

    pub fn code(self) -> u32 {
        self as u32
    }

    pub fn from_code(code: u32) -> Option<Self> {
        [Self::Open, Self::Preview, Self::CopyPath, Self::CopyLink, Self::OnGitHub, Self::Compare, Self::ManageAgain].into_iter().find(|c| c.code() == code)
    }

    fn draw_icon(self, zone: Rect) {
        let ch = match self {
            Self::Open => glyph::FOLDER,
            Self::Preview => glyph::VIEW,
            Self::CopyPath => glyph::COPY,
            Self::CopyLink => glyph::LINK,
            Self::OnGitHub => return paint::github_mark(zone, Role::Text),
            Self::Compare => glyph::FILE,
            Self::ManageAgain => glyph::UNDO,
        };
        paint::glyph(zone, ch, 16, Role::Text);
    }
}
const BM_GETCHECK: u32 = 0xF0;
const BM_SETCHECK: u32 = 0xF1;
/// How far above and below the part of a page shown its controls are made, in DIPs: about two screens, so the next
/// control the keyboard or the wheel goes to is always there, and a page of 500 skills opens as fast as one of 10.
const NEAR: i32 = 1200;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Standard,
    Accent,
    /// The neutral primary choice in Show changes.
    BandAccent,
    /// The Windows accent on the main header, with an edge against the mountains.
    BandSync,
    /// No fill until hovered, and only an icon.
    Icon,
    /// No fill until hovered, in the accent text colour: a quiet action inside content.
    Link,
}

impl Kind {
    /// Fill, border and lettering. Band buttons have opaque faces even on hover and press.
    pub(super) fn colors(self, enabled: bool, tint: Role) -> (Role, Role, Role) {
        match self {
            Self::Accent if enabled => (Role::Accent, Role::None, Role::OnAccent),
            Self::BandSync if enabled => {
                let fill = match tint {
                    Role::Hover => Role::SyncHover,
                    Role::Sel => Role::SyncDown,
                    _ => Role::Accent,
                };
                (fill, Role::OnAccent, Role::OnAccent)
            }
            Self::BandAccent if enabled => {
                let fill = match tint {
                    Role::Hover => Role::BandButtonHover,
                    Role::Sel => Role::BandButtonDown,
                    _ => Role::BandButton,
                };
                (fill, Role::BandButtonEdge, Role::BandButtonText)
            }
            Self::Standard | Self::Accent | Self::BandAccent | Self::BandSync => (Role::Ctl, Role::CtlBorder, if enabled { Role::Text } else { Role::Text3 }),
            Self::Icon => (Role::None, Role::None, if enabled { Role::Text } else { Role::Text3 }),
            Self::Link => (Role::None, Role::None, if enabled { Role::AccentText } else { Role::Text3 }),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mark {
    Dot(Tone),
    Glyph(char, Role),
}

/// A copy chooser entry. Labels may match; its destination, lane and witness identify the copy.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct CopyChoice {
    pub label: String,
    pub destination_id: String,
    pub lane: String,
    pub witness: CopyWitness,
}

/// What a control is and how it is drawn. Its text is the window text.
#[derive(Clone, PartialEq, Debug)]
pub enum Look {
    /// Text that cannot be clicked, with `DT_*` flags.
    Text {
        font: Font,
        ink: Role,
        flags: u32,
    },
    Button {
        kind: Kind,
        glyph: Option<char>,
    },
    /// An entry in a list to choose from: a mark, a line and an optional second line (see [`lines`]).
    Nav {
        mark: Mark,
        ink: Role,
        selected: bool,
    },
    /// A page section header: a chevron, an icon, the title, an optional warning after it, and marks at the right.
    /// Its window text names the section and its expanded state.
    Section {
        title: String,
        icon: char,
        open: bool,
        marks: Vec<(char, Role)>,
        warn: bool,
        summary: Option<String>,
    },
    /// A destination name and caption, with status at the right. The ID distinguishes reused row controls.
    DestinationRow {
        destination_id: String,
        custom: bool,
        overridden: bool,
        /// The caption is why the destination cannot be used, on one line in the warning ink.
        problem: bool,
    },
    /// A skill header. `disclosure` is its expanded state, or None for a flat row. `copy` names the copy a grouped row's
    /// folder commands read.
    Row {
        tone: Tone,
        glyph: Option<char>,
        commands: Vec<RowCmd>,
        disclosure: Option<bool>,
        copy: Option<String>,
    },
    Pill {
        tone: Tone,
        glyph: Option<char>,
    },
    /// An on/off switch; the text is what it is for, it shows "On" or "Off".
    Toggle {
        on: bool,
    },
    /// One of a set of choices; clicking it turns it on, and its owner turns the others off.
    Radio {
        on: bool,
    },
    /// A radio with a title and a wrapped caption in its window text (see [`two_lines`]).
    RadioDetail {
        on: bool,
    },
    /// A read-only box for a one-time sign-in code, not a credential edit.
    Code,
    /// Native Static immediately before an Edit so Windows associates its accessible name.
    EditLabel,
    /// A native edit. Its id stays with this field. Text is used only to initialize a plain edit;
    /// it is never read back into a surface and a secret edit always starts blank.
    Edit {
        secret: bool,
    },
    /// A button that offers a list. Its window text is the entry, optionally preceded by its purpose and a newline.
    Combo {
        items: Vec<String>,
    },
    CopyCombo {
        row_key: String,
        choices: Vec<CopyChoice>,
        selected: usize,
    },
    Splitter,
    /// A source in the list: a mark, then lines and type icons laid out by the page, at places relative to the
    /// control's top-left corner. Its window text says all of it, for a screen reader.
    Source {
        mark: Mark,
        selected: bool,
        parts: Vec<Deco>,
    },
}

impl Look {
    fn interactive(&self) -> bool {
        !matches!(self, Look::Text { .. } | Look::Pill { .. } | Look::Code | Look::EditLabel)
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct Item {
    pub id: i32,
    pub at: Rect,
    pub text: String,
    pub look: Look,
    pub enabled: bool,
}

impl Item {
    pub(super) fn focusable(&self) -> bool {
        self.enabled && self.look.interactive()
    }
}

/// What a panel draws itself, behind its controls.
#[derive(Clone, PartialEq, Debug)]
pub enum Deco {
    Fill { at: Rect, radius: i32, fill: Role, border: Role },
    BandPrint { at: Rect, art: paint::BandArt },
    Logo { at: Rect, look: crate::logo::Look },
    Glyph { at: Rect, ch: char, size: u8, ink: Role },
    Text { at: Rect, text: String, font: Font, ink: Role, flags: u32 },
}

/// The area that lights up while the pointer is anywhere over a row or a section header, whichever control is under it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct RowBand {
    pub at: Rect,
    /// The radius of the corners at the top and at the bottom: those of the card the area is in, and 0 where it
    /// meets the next row.
    pub round: (i32, i32),
}

impl RowBand {
    /// The corners of the area that a part of it, `at`, reaches: the ones at the edges that the two share.
    fn corners_of(self, [_, y, _, h]: Rect) -> (i32, i32) {
        let [_, top, _, height] = self.at;
        (if top == y { self.round.0 } else { 0 }, if top + height == y + h { self.round.1 } else { 0 })
    }
}

#[derive(Clone, PartialEq, Debug, Default)]
pub struct Surface {
    /// Saved source that owns the page's actions; its button HWND can outlive that source.
    pub source_id: Option<String>,
    pub items: Vec<Item>,
    pub decos: Vec<Deco>,
    /// Full item rows and section headers in page order, including any details and buttons below a row's heading.
    /// Sorted from the top and never overlapping.
    pub row_bands: Vec<RowBand>,
    /// Section ink is laid out with the closed hints even when those hints are not painted.
    pub(super) headers: [HeaderMetrics; (page::id::SECTION_NEVER - page::id::SECTION_WHAT + 1) as usize],
    /// The height of everything, in DIPs; more than the panel shows makes it scroll.
    pub height: i32,
}

struct Ctl {
    look: Look,
    at: Rect,
    hover: bool,
    down: bool,
    /// A splitter press keeps the grip under the same point on the pointer, in pixels from its left edge.
    drag_offset: Option<i32>,
    layout: OnceCell<RowParts>,
    hot: Option<RowTarget>,
    pressed: Option<RowTarget>,
    /// The panel's shared tooltip, while this row has registered tools with it.
    tools: Option<(HWND, Vec<Vec<u16>>)>,
}

struct Panel {
    surface: Surface,
    /// The window last under the pointer and the row painted behind it.
    hot_band: Option<(HWND, RowBand)>,
    /// One per item of the surface; null for an item not made yet (see [`NEAR`]).
    children: Vec<HWND>,
    bg: Role,
    scroll: i32,
    /// A visible header just collapsed. Keep only the trailing space needed at the current offset.
    hold_scroll: bool,
    dpi: u32,
    row_tip: HWND,
}

fn ctl_of(hwnd: HWND) -> Option<&'static RefCell<Ctl>> {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const RefCell<Ctl>;
    // Only ours: the pointer was put there in WM_NCCREATE and lives until WM_NCDESTROY.
    (!ptr.is_null() && class_is(hwnd, CTL_CLASS)).then(|| unsafe { &*ptr })
}

pub(super) fn destination_id(hwnd: HWND) -> Option<String> {
    let control = ctl_of(hwnd)?.try_borrow().ok()?;
    let Look::DestinationRow { destination_id, .. } = &control.look else { return None };
    Some(destination_id.clone())
}

fn panel_of(hwnd: HWND) -> Option<&'static RefCell<Panel>> {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const RefCell<Panel>;
    (!ptr.is_null() && class_is(hwnd, PANEL_CLASS)).then(|| unsafe { &*ptr })
}

fn class_is(hwnd: HWND, class: &str) -> bool {
    let mut buf = [0u16; 32];
    let got = unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
    got > 0 && buf[..got as usize].iter().copied().eq(class.encode_utf16())
}

pub fn register() -> bool {
    register_class(CTL_CLASS, Some(ctl_proc), null_mut()) && register_class(PANEL_CLASS, Some(panel_proc), null_mut())
}

fn dpi_of(hwnd: HWND) -> u32 {
    match unsafe { GetDpiForWindow(hwnd) } {
        0 => 96,
        dpi => dpi,
    }
}

/// Asks the parent of `hwnd` to draw what is under it into the canvas.
fn under(hwnd: HWND) {
    let parent = unsafe { GetParent(hwnd) };
    if parent.is_null() {
        return;
    }
    let mut pt = POINT { x: 0, y: 0 };
    unsafe { MapWindowPoints(hwnd, parent, &mut pt, 1) };
    let (x, y) = paint::origin();
    paint::set_origin(x + pt.x, y + pt.y);
    unsafe { SendMessageW(parent, WM_PAINTBG, 0, 0) };
    paint::set_origin(x, y);
}

/// Paints a window through the canvas: `draw` gets the canvas with its origin at the window's top-left pixel.
pub fn paint_with(hwnd: HWND, draw: &dyn Fn()) {
    let mut ps: PAINTSTRUCT = unsafe { zeroed() };
    let dc = unsafe { BeginPaint(hwnd, &mut ps) };
    let rc = ps.rcPaint;
    if paint::begin(dpi_of(hwnd), rc.right - rc.left, rc.bottom - rc.top, rc.left, rc.top) {
        draw();
        paint::end(dc, rc.left, rc.top);
    }
    unsafe { EndPaint(hwnd, &ps) };
}

fn notify(hwnd: HWND, code: u32) {
    let id = unsafe { GetDlgCtrlID(hwnd) } as u32;
    unsafe { SendMessageW(GetParent(hwnd), WM_COMMAND, ((code << 16) | (id & 0xFFFF)) as usize, hwnd as isize) };
}

fn track_hover(hwnd: HWND) {
    let mut track = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
    unsafe { TrackMouseEvent(&mut track) };
}

fn splitter_control(hwnd: HWND) -> bool {
    ctl_of(hwnd).is_some_and(|c| c.try_borrow().is_ok_and(|c| matches!(c.look, Look::Splitter)))
}

pub(super) fn split_key(key: WPARAM) -> Option<SplitKey> {
    Some(match u16::try_from(key).ok()? {
        VK_LEFT => SplitKey::Left,
        VK_RIGHT => SplitKey::Right,
        VK_HOME => SplitKey::Home,
        VK_END => SplitKey::End,
        _ => return None,
    })
}

fn move_splitter(hwnd: HWND, lp: LPARAM, offset: i32) {
    let mut point = POINT { x: i32::from(lp as i16) - offset, y: 0 };
    unsafe {
        let root = GetAncestor(hwnd, GA_ROOT);
        MapWindowPoints(hwnd, root, &mut point, 1);
        SendMessageW(root, WM_SPLIT_DRAG, 0, point.x as LPARAM);
    }
}

fn invalidate(hwnd: HWND) {
    unsafe { RedrawWindow(hwnd, null(), null_mut(), RDW_INVALIDATE) };
}

/// The keyboard focus is shown only once the keyboard was used, as Windows does.
fn focus_shown(hwnd: HWND) -> bool {
    unsafe { GetFocus() == hwnd && (SendMessageW(hwnd, WM_QUERYUISTATE, 0, 0) as u32 & UISF_HIDEFOCUS) == 0 }
}

/// Starts a top-level window with its focus ring hidden when it was opened with the mouse, as a dialog box does.
pub fn hide_cues(top: HWND) {
    let wp = UIS_INITIALIZE | (UISF_HIDEFOCUS | UISF_HIDEACCEL) << 16;
    unsafe { SendMessageW(top, WM_CHANGEUISTATE, wp as usize, 0) };
}

/// A list to choose from, under `anchor`. `items` are the entries ("-" is a separator); the chosen index, or `None`.
pub fn menu(anchor: HWND, items: &[&str], checked: Option<usize>, right: bool) -> Option<usize> {
    let mut rc: RECT = unsafe { zeroed() };
    unsafe { GetWindowRect(anchor, &mut rc) };
    let menu = unsafe { CreatePopupMenu() };
    if menu.is_null() {
        return None;
    }
    for (i, item) in items.iter().enumerate() {
        let flags = if *item == "-" { MF_SEPARATOR } else { MF_STRING | if checked == Some(i) { MF_CHECKED } else { 0 } };
        unsafe { AppendMenuW(menu, flags, i + 1, wide(item).as_ptr()) };
    }
    theme::menus();
    let x = if right { rc.right } else { rc.left };
    let flags = TPM_RETURNCMD | if right { TPM_RIGHTALIGN } else { 0 };
    let chosen = unsafe { TrackPopupMenuEx(menu, flags, x, rc.bottom + 2, anchor, null()) };
    unsafe { DestroyMenu(menu) };
    usize::try_from(chosen).ok().filter(|&c| c > 0).map(|c| c - 1)
}

/// Does what clicking the control does.
fn activate(hwnd: HWND) {
    if unsafe { IsWindowEnabled(hwnd) } == 0 {
        return;
    }
    let Some(cell) = ctl_of(hwnd) else { return };
    let look = match cell.try_borrow_mut() {
        Ok(mut c) => {
            match &mut c.look {
                Look::Toggle { on } => *on = !*on,
                Look::Radio { on } | Look::RadioDetail { on } => *on = true,
                _ => {}
            }
            c.look.clone()
        }
        Err(_) => return,
    };
    match &look {
        Look::Splitter | Look::Code | Look::EditLabel | Look::Edit { .. } => {}
        Look::Row { disclosure: None, commands, .. } => {
            if !commands.is_empty() {
                notify(hwnd, ROW_MENU);
            }
        }
        Look::Combo { items } => {
            let Some(text) = choose_combo(&text_of(hwnd), items, |entries, checked| menu(hwnd, entries, checked, false)) else { return };
            if unsafe { IsWindow(hwnd) } == 0 {
                return;
            }
            unsafe { SetWindowTextW(hwnd, wide(&text).as_ptr()) };
            notify(hwnd, CBN_SELENDOK);
        }
        Look::CopyCombo { choices, selected, .. } => {
            let labels: Vec<_> = choices.iter().map(|c| c.label.as_str()).collect();
            let Some(next) = menu(hwnd, &labels, Some(*selected), false) else { return };
            let Some(value) = labels.get(next) else { return };
            if unsafe { IsWindow(hwnd) } == 0 {
                return;
            }
            let Some(Ok(mut c)) = ctl_of(hwnd).map(RefCell::try_borrow_mut) else { return };
            // A refresh while the menu is open may replace the row or its copies.
            if c.look != look {
                return;
            }
            if let Look::CopyCombo { selected, .. } = &mut c.look {
                *selected = next;
            }
            drop(c);
            let text = two_lines("Copy to repair", value);
            unsafe { SetWindowTextW(hwnd, wide(&text).as_ptr()) };
            notify(hwnd, CBN_SELENDOK);
        }
        _ => {
            invalidate(hwnd);
            notify(hwnd, BN_CLICKED);
        }
    }
}

/// Read the choice by identity, not by the combo's window text.
pub fn selected_copy(hwnd: HWND) -> Option<CopyChoice> {
    let c = ctl_of(hwnd)?.try_borrow().ok()?;
    let Look::CopyCombo { choices, selected, .. } = &c.look else { return None };
    choices.get(*selected).cloned()
}

/// The two lines of a list entry: its window text is both, so a screen reader reads the status with the name.
/// A name never holds a line break: names pass `printable` first.
pub fn lines(text: &str) -> (&str, &str) {
    text.split_once('\n').unwrap_or((text, ""))
}

/// Named combos expose both purpose and value through WM_GETTEXT, but paint, check and dispatch the value alone.
pub fn combo_value(text: &str) -> &str {
    text.split_once('\n').map_or(text, |(_, value)| value)
}

fn choose_combo(before: &str, items: &[String], choose: impl FnOnce(&[&str], Option<usize>) -> Option<usize>) -> Option<String> {
    let entries: Vec<&str> = items.iter().map(String::as_str).collect();
    let current = combo_value(before);
    let checked = entries.iter().position(|&entry| entry == current);
    let &value = entries.get(choose(&entries, checked)?)?;
    Some(match before.split_once('\n') {
        Some((purpose, _)) => two_lines(purpose, value),
        None => value.to_string(),
    })
}

struct RowText<'a> {
    name: &'a str,
    tag: &'a str,
    facts: &'a str,
    explanation: &'a str,
}

impl<'a> RowText<'a> {
    fn parse(text: &'a str) -> Self {
        let mut fields = text.splitn(4, '\n');
        Self {
            name: fields.next().unwrap_or_default(),
            tag: fields.next().unwrap_or_default(),
            facts: fields.next().unwrap_or_default(),
            explanation: fields.next().unwrap_or_default(),
        }
    }

    /// What hovering over the row's body says. The check-dot has no word of its own, so when it is shown the tag leads.
    fn tip(&self, status: RowStatus) -> String {
        let details = match (self.explanation.trim(), self.facts.trim()) {
            ("", "") => return self.tag.into(),
            ("", facts) => facts.into(),
            (explanation, "") => explanation.into(),
            (explanation, facts) => format!("{explanation}\n{facts}"),
        };
        let said = details.lines().next() == Some(self.tag);
        if status == RowStatus::Check && !self.tag.is_empty() && !said { format!("{}\n{details}", self.tag) } else { details }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum RowTarget {
    Cmd(RowCmd),
    More,
    Disclosure,
}

impl RowTarget {
    fn code(self) -> u32 {
        match self {
            Self::Cmd(cmd) => cmd.code(),
            Self::More => ROW_MENU,
            Self::Disclosure => BN_CLICKED,
        }
    }

    fn tip(self, copy: Option<&str>) -> Cow<'static, str> {
        match self {
            Self::Cmd(RowCmd::Open) if copy.is_none() => "Open this skill’s folder in File Explorer.".into(),
            Self::Cmd(cmd) => cmd.label_for(copy),
            Self::More => "More actions".into(),
            Self::Disclosure => "Show or hide repair choices".into(),
        }
    }
}

struct RowParts {
    mark: Rect,
    name: Rect,
    icons: Vec<(RowTarget, Rect)>,
    pill: Rect,
    clipped_pill: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum RowStatus {
    Check,
    Pill,
}

/// Whatever is in sync, whether it was installed or only found up to date, shows the check-dot that marks a source in
/// the list; every other state keeps its word.
fn row_status(tag: &str, mark: Option<char>) -> RowStatus {
    if matches!(tag, crate::board::UP_TO_DATE_TAG | crate::board::INSTALLED_TAG) && mark == Some(glyph::OK) { RowStatus::Check } else { RowStatus::Pill }
}

fn row_status_width(tag: &str, mark: Option<char>, dpi: u32) -> i32 {
    match row_status(tag, mark) {
        RowStatus::Check => 16,
        RowStatus::Pill => paint::pill_width(tag, mark, dpi),
    }
}

fn row_parts([x, y, w, h]: Rect, name_w: i32, pill_w: i32, commands: &[RowCmd]) -> RowParts {
    const SLOT: i32 = 32;
    const GAP: i32 = 4;
    let left = x + 44;
    let right = x + w - 16;
    let reserve = if commands.is_empty() { 0 } else { SLOT + GAP };
    let pw = pill_w.min((right - left - 8 - reserve - 24).max(0));
    let pill = [right - pw, y + (h - paint::PILL_H) / 2, pw, paint::PILL_H];
    let room = (pill[0] - if pw > 0 { 8 } else { 0 } - left).max(0);
    // Keep a recognizable name before fitting commands. If necessary, trade the last slot for More.
    let min_slots = if commands.contains(&RowCmd::Open) && commands.len() > 1 && room >= name_w.min(24) + GAP + 2 * SLOT {
        2 // Shorten the name before hiding Open folder behind More.
    } else {
        i32::from(!commands.is_empty())
    };
    let slots = ((room - name_w.min(80) - GAP) / SLOT).max(min_slots) as usize;
    let count = slots.min(commands.len());
    let icon_w = SLOT.min((room - GAP).max(0));
    let name = [left, y, name_w.min((room - if count == 0 { 0 } else { GAP + icon_w * count as i32 }).max(0)), h];
    let ordered = commands.iter().filter(|&&c| c == RowCmd::Open).chain(commands.iter().filter(|&&c| c != RowCmd::Open));
    let icons = ordered
        .take(count)
        .enumerate()
        .map(|(i, &cmd)| {
            let target = if i + 1 == count && count < commands.len() { RowTarget::More } else { RowTarget::Cmd(cmd) };
            (target, [left + name[2] + GAP + icon_w * i as i32, y + (h - SLOT.min(h)) / 2, icon_w, SLOT.min(h)])
        })
        .collect();
    RowParts { mark: [x + 16, y, 16, h], name, icons, pill, clipped_pill: pw != pill_w }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct HeaderMetrics {
    pub title: i32,
    pub summary: i32,
    pub warn: bool,
}

struct SectionParts {
    chevron: Rect,
    icon: Rect,
    title: Rect,
    warn: Option<Rect>,
    marks: Vec<Rect>,
    summary: Option<Rect>,
}

fn section_marks_width(n_marks: usize) -> i32 {
    // A mark's ink starts 4 inside its cell; with 12 more it ends level with the other controls in the card.
    if n_marks > 0 { 12 + 22 * n_marks as i32 } else { 0 }
}

fn section_summary_fits(w: i32, title_w: i32, summary_w: i32, warn: bool, n_marks: usize) -> bool {
    w - section_marks_width(n_marks) - 52 - 8 >= title_w + 2 + if warn { 22 } else { 0 } + summary_w + 8
}

/// Where a section header draws its parts. The title is cut before the warning after it or the marks at the right
/// move; without a warning the title takes all the room there is. A warning that cannot fit is left out.
fn section_parts([x, y, w, h]: Rect, title_w: i32, warn: bool, n_marks: usize, summary_w: i32) -> SectionParts {
    const MARK: i32 = 22;
    const WARN: i32 = 16;
    const LEFT: i32 = 52;
    let marks_left = x + w - section_marks_width(n_marks);
    let inline = summary_w > 0 && section_summary_fits(w, title_w, summary_w, warn, n_marks);
    let stacked = summary_w > 0 && !inline;
    let row_h = if stacked { h - 16 } else { h };
    let summary = if inline {
        Some([marks_left - 8 - summary_w, y, summary_w, row_h])
    } else if stacked {
        Some([x + LEFT, y + row_h - 2, (w - LEFT - 8).max(0), 16])
    } else {
        None
    };
    let room = marks_left - 8 - (x + LEFT) - if inline { summary_w + 8 } else { 0 };
    let warn = warn && room >= 6 + WARN;
    let tw = if warn { (title_w + 2).min(room - 6 - WARN) } else { room.max(0) };
    let title = [x + LEFT, y, tw, row_h];
    SectionParts {
        chevron: [x + 4, y, 20, row_h],
        icon: [x + 28, y, 20, row_h],
        title,
        warn: warn.then_some([x + LEFT + tw + 6, y, WARN, row_h]),
        marks: (0..n_marks).map(|i| [marks_left + MARK * i as i32, y, MARK, row_h]).collect(),
        summary,
    }
}

impl Ctl {
    fn row(&self, hwnd: HWND, dpi: u32) -> Option<&RowParts> {
        let Look::Row { glyph, commands, .. } = &self.look else { return None };
        Some(self.layout.get_or_init(|| {
            let text = text_of(hwnd);
            let RowText { name, tag, .. } = RowText::parse(&text);
            row_parts(self.at, paint::measure(name, Font::Body, 0, dpi).0, if tag.is_empty() { 0 } else { row_status_width(tag, *glyph, dpi) }, commands)
        }))
    }

    fn target(&self, hwnd: HWND, lp: LPARAM) -> Option<RowTarget> {
        let Look::Row { disclosure, .. } = self.look else { return None };
        let dpi = dpi_of(hwnd);
        let hit = |rect| {
            let r = client_rect(self.at, rect, dpi);
            let (x, y) = (i32::from(lp as i16), i32::from((lp >> 16) as i16));
            x >= r.left && x < r.right && y >= r.top && y < r.bottom
        };
        self.row(hwnd, dpi)?
            .icons
            .iter()
            .find(|(_, r)| hit(*r))
            .map(|(t, _)| *t)
            .or_else(|| (disclosure.is_some() && hit(self.at)).then_some(RowTarget::Disclosure))
    }
}

/// Scale both edges exactly as paint and child placement do, including at fractional DPI.
fn client_rect(at: Rect, [x, y, w, h]: Rect, dpi: u32) -> RECT {
    let (ox, oy) = (scale(at[0], dpi), scale(at[1], dpi));
    RECT { left: scale(x, dpi) - ox, top: scale(y, dpi) - oy, right: scale(x + w, dpi) - ox, bottom: scale(y + h, dpi) - oy }
}

/// The window text of an entry with a second line.
pub fn two_lines(first: &str, second: &str) -> String {
    if second.is_empty() { first.to_string() } else { format!("{first}\n{second}") }
}

/// The ink of a focus ring: the lettering of the band's accent button, which reads on its fill, and the text colour
/// everywhere else.
fn focus_ink(look: &Look, enabled: bool) -> Role {
    match (enabled, look) {
        (true, Look::Button { kind: Kind::BandSync, .. }) => Role::OnAccent,
        (true, Look::Button { kind: Kind::BandAccent, .. }) => Role::BandButtonText,
        _ => Role::Text,
    }
}

/// What a list entry stands on: a light tint under the pointer, and when it is the page shown the selection's tint with
/// an accent bar at its edge. The sources and the rows under them share it.
fn draw_entry_back(at @ [x, y, _, h]: Rect, selected: bool, tint: Role) {
    if tint != Role::None {
        draw_row_tint(at, (0, 0), tint);
    } else if selected {
        paint::fill(at, 0, Role::Sel, Role::None);
    }
    if selected {
        let bar = (h * 2 / 5).max(16);
        paint::fill([x, y + (h - bar) / 2, 3, bar], 2, Role::Accent, Role::None);
    }
}

fn draw_row_tint(at: Rect, round: (i32, i32), tint: Role) {
    paint::fill_corners(at, round, tint, if theme::contrast() { Role::Text } else { Role::None });
}

/// The status mark at the left of a list entry, centred on its height.
fn draw_mark([x, y, _, h]: Rect, mark: &Mark) {
    match mark {
        Mark::Dot(tone) => paint::dot([x + 20, y + (h - 16) / 2, 16, 16], *tone),
        Mark::Glyph(ch, role) => paint::glyph([x + 20, y, 16, h], *ch, 16, *role),
    }
}

/// A source's entry in the list: the background the rows under it have, the mark, then what the page laid out
/// relative to the entry's corner.
fn draw_source(at: Rect, mark: &Mark, selected: bool, tint: Role, parts: &[Deco]) {
    let [x, y, ..] = at;
    draw_entry_back(at, selected, tint);
    draw_mark(at, mark);
    let shift = |[px, py, pw, ph]: Rect| [x + px, y + py, pw, ph];
    for part in parts {
        match part {
            Deco::Fill { at, radius, fill, border } => paint::fill(shift(*at), *radius, *fill, *border),
            Deco::BandPrint { at, art } => paint::band_print(shift(*at), *art),
            Deco::Logo { at, look } => paint::logo(shift(*at), *look),
            Deco::Glyph { at, ch, size, ink } => paint::glyph(shift(*at), *ch, *size, *ink),
            Deco::Text { at, text, font, ink, flags } => paint::text(shift(*at), text, *font, *ink, *flags),
        }
    }
}

/// A row of the navigation: the mark, its text and, when the text has two lines, the second one smaller.
fn draw_nav(at: Rect, mark: &Mark, ink: Role, selected: bool, tint: Role, text: &str) {
    let [x, y, w, h] = at;
    let (text, sub) = lines(text);
    draw_entry_back(at, selected, tint);
    draw_mark(at, mark);
    let left = x + 48;
    if sub.is_empty() {
        paint::line([left, y, w - left + x - 8, h], text, Font::Body, ink);
    } else {
        let top = y + (h - 36) / 2;
        paint::line([left, top, w - left + x - 8, 20], text, Font::Body, ink);
        paint::line([left, top + 20, w - left + x - 8, 16], sub, Font::Caption, Role::Text2);
    }
}

const DEST_TEXT_INSET: i32 = 16;
const DEST_STATUS_INSET: i32 = 36;

fn destination_status_width(w: i32, status_w: i32) -> i32 {
    (status_w + 4).min(w.saturating_sub(DEST_TEXT_INSET + DEST_STATUS_INSET).max(0) / 2)
}

pub(super) fn destination_caption_width(w: i32, status_w: i32) -> i32 {
    (w - DEST_TEXT_INSET - DEST_STATUS_INSET - destination_status_width(w, status_w) - 8).max(0)
}

fn draw_destination([x, y, w, h]: Rect, text: &str, [custom, overridden, problem, interactive]: [bool; 4], dpi: u32) {
    let mut fields = text.splitn(3, '\n');
    let title = fields.next().unwrap_or_default();
    let caption = fields.next().unwrap_or_default();
    let status = fields.next().unwrap_or_default();
    let left = x + DEST_TEXT_INSET;
    let status_w = paint::measure(status, Font::Caption, 0, dpi).0;
    let tw = destination_caption_width(w, status_w);
    let top = y + 8;
    if custom {
        let label = "Custom";
        let name = title.strip_suffix(" (Custom)").unwrap_or(title);
        let chip_w = paint::measure(label, Font::Caption, 0, dpi).0 + 12;
        let name_w = (paint::measure(name, Font::Body, 0, dpi).0 + 2).min((tw - chip_w - 8).max(0));
        paint::line([left, top, name_w, 20], name, Font::Body, Role::Text);
        let chip = [left + name_w + 8, top + 2, chip_w, 16];
        if chip[0] + chip_w <= left + tw {
            paint::fill(chip, 8, Role::Ctl, Role::CtlBorder);
            paint::text(chip, label, Font::Caption, Role::Text2, DT_CENTER | DT_SINGLELINE | DT_VCENTER);
        }
    } else {
        paint::line([left, top, tw, 20], title, Font::Body, Role::Text);
    }
    if problem {
        paint::text([left, top + 20, tw, 16], caption, Font::Caption, Role::Warn, DT_SINGLELINE | DT_END_ELLIPSIS);
    } else {
        paint::text([left, top + 20, tw, h - 36], caption, Font::Caption, Role::Text2, DT_WORDBREAK | DT_EDITCONTROL);
    }
    let sw = destination_status_width(w, status_w);
    let right = x + w - DEST_STATUS_INSET;
    let ink = if overridden { Role::AccentText } else { Role::Text2 };
    paint::text([right - sw, y, sw, h], status, Font::Caption, ink, DT_RIGHT | DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS);
    if interactive {
        paint::glyph([right + 6, y, 18, h], glyph::CHEVRON_RIGHT, 12, Role::Text2);
    }
    if overridden {
        paint::fill([x, y + 5, 3, h - 10], 2, Role::Accent, Role::None);
    }
}

pub(super) fn draw_splitter([x, y, w, h]: Rect, active: bool, focused: bool) {
    let stripe = |width: i32| {
        let width = width.min(w);
        [x + (w - width) / 2, y, width, h]
    };
    if active && !theme::contrast() {
        let glow = (theme::color(Role::Accent) & 0x00ff_ffff) | 0x3000_0000;
        paint::fill_argb(stripe(7), 0, glow, 0);
    }
    paint::fill(stripe(if active { 3 } else { 1 }), 0, if active { Role::Accent } else { Role::Splitter }, Role::None);
    if focused {
        paint::fill(stripe(9), 0, Role::None, Role::Text);
    }
}

/// A described radio puts the ring on the title line, not in the middle of its caption.
pub(super) fn radio_detail_parts([x, y, w, h]: Rect) -> (Rect, Rect, Rect) {
    let w = w - 42;
    ([x + 6, y + 6, 20, 20], [x + 36, y + 6, w, 20], [x + 36, y + 26, w, (h - 32).max(0)])
}

fn radio_text_inks(enabled: bool) -> (Role, Role) {
    (if enabled { Role::Text } else { Role::Text3 }, Role::Text2)
}

fn draw_ctl(hwnd: HWND) {
    let Some(cell) = ctl_of(hwnd) else { return };
    let Ok(c) = cell.try_borrow() else { return };
    let (bx, by) = paint::origin();
    under(hwnd);
    let dpi = dpi_of(hwnd);
    paint::set_origin(bx + scale(c.at[0], dpi), by + scale(c.at[1], dpi));
    let text = text_of(hwnd);
    let enabled = unsafe { IsWindowEnabled(hwnd) } != 0;
    let [x, y, w, h] = c.at;
    let tint = if c.down && c.hover && !matches!(c.pressed, Some(RowTarget::Cmd(_) | RowTarget::More)) {
        Role::Sel
    } else if c.hover {
        Role::Hover
    } else {
        Role::None
    };
    match &c.look {
        Look::Text { font, ink, flags } => paint::text(c.at, &text, *font, *ink, *flags),
        Look::Button { kind, glyph } => {
            let primary = matches!(kind, Kind::Accent | Kind::BandAccent | Kind::BandSync);
            let (fill, border, ink) = kind.colors(enabled, tint);
            paint::fill(c.at, 4, fill, border);
            let band_face = matches!(kind, Kind::BandAccent | Kind::BandSync) && enabled;
            if (*kind == Kind::Standard || primary) && !band_face && !theme::contrast() {
                // The darker bottom edge Windows 11 buttons have.
                let bottom = if primary && enabled { 0x40000000 } else { theme::color(Role::CtlBottom) };
                paint::fill_argb([x + 3, y + h - 1, w - 6, 1], 0, bottom, 0);
            }
            if enabled && tint != Role::None {
                if !band_face {
                    paint::fill(c.at, 4, tint, Role::None);
                } else if theme::contrast() {
                    paint::fill([x + 1, y + 1, w - 2, h - 2], 3, Role::None, ink);
                    if *kind == Kind::BandSync && tint == Role::Sel {
                        paint::fill([x + 2, y + 2, w - 4, h - 4], 2, Role::None, ink);
                    }
                }
            }
            let ink = if c.down && c.hover && !primary && *kind != Kind::Link { Role::Text2 } else { ink };
            let size = if *kind == Kind::Icon {
                16
            } else if *kind == Kind::Link {
                12
            } else {
                14
            };
            let font = if *kind == Kind::Link { Font::Caption } else { Font::Body };
            let tw = if text.is_empty() || *kind == Kind::Icon { 0 } else { paint::measure(&text, font, 0, dpi).0 };
            let gw = if glyph.is_some() { i32::from(size) + if tw > 0 { 8 } else { 0 } } else { 0 };
            // Fit a long GitHub login inside the fixed-width button.
            let tw = tw.min((w - gw - 2).max(0));
            let left = x + (w - tw - gw) / 2;
            let trailing = *kind == Kind::Link && *glyph == Some(glyph::OPEN);
            if let Some(ch) = glyph {
                let gx = if trailing { left + tw + gw - i32::from(size) } else { left };
                paint::glyph([gx, y, i32::from(size), h], *ch, size, ink);
            }
            if tw > 0 {
                paint::line([left + if trailing { 0 } else { gw }, y, tw + 2, h], &text, font, ink);
            }
        }
        Look::Source { mark, selected, parts } => draw_source(c.at, mark, *selected, tint, parts),
        Look::Nav { mark, ink, selected } => draw_nav(c.at, mark, *ink, *selected, tint, &text),
        Look::DestinationRow { custom, overridden, problem, .. } => {
            if tint == Role::Sel {
                let lit = panel_of(unsafe { GetParent(hwnd) }).and_then(|p| p.try_borrow().ok()?.hot_band);
                draw_row_tint(c.at, lit.map_or((0, 0), |(_, band)| band.corners_of(c.at)), tint);
            }
            draw_destination(c.at, &text, [*custom, *overridden, *problem, enabled], dpi);
        }
        Look::Section { title, icon, open, marks, warn, summary } => {
            // The panel lights the whole header under the pointer; only a press is drawn here.
            if tint == Role::Sel {
                paint::fill([x + 1, y + 1, w - 2, h - 2], 5, tint, Role::None);
            }
            let Some(Ok(panel)) = panel_of(unsafe { GetParent(hwnd) }).map(RefCell::try_borrow) else { return };
            let slot = (unsafe { GetDlgCtrlID(hwnd) } - page::id::SECTION_WHAT) as usize;
            let Some(m) = panel.surface.headers.get(slot) else { return };
            let parts = section_parts(c.at, m.title, m.warn, marks.len(), m.summary);
            if let (Some(at), Some(text)) = (parts.summary, summary) {
                paint::line(at, text, Font::Caption, Role::Text2);
            }
            paint::glyph(parts.chevron, if *open { glyph::CHEVRON_DOWN } else { glyph::CHEVRON_RIGHT }, 14, Role::Text2);
            paint::glyph(parts.icon, *icon, 16, Role::Text);
            paint::line(parts.title, title, Font::Strong, Role::Text);
            if let Some(at) = parts.warn.filter(|_| *warn) {
                paint::glyph(at, glyph::WARN, 14, Tone::Warn.ink());
            }
            for (&at, &(mark, ink)) in parts.marks.iter().zip(marks) {
                paint::glyph(at, mark, 14, ink);
            }
        }
        Look::Row { tone, glyph, disclosure, commands, .. } => {
            let RowText { name: text, tag, .. } = RowText::parse(&text);
            if tint == Role::Sel {
                // A pressed row is as round as a lit one.
                let lit = panel_of(unsafe { GetParent(hwnd) }).and_then(|p| Some(p.try_borrow().ok()?.hot_band?.1));
                draw_row_tint(c.at, lit.map_or((0, 0), |band| band.corners_of(c.at)), tint);
            }
            let mark = match disclosure {
                Some(true) => glyph::CHEVRON_DOWN,
                Some(false) => glyph::CHEVRON_RIGHT,
                None => glyph::FILE,
            };
            let parts = c.row(hwnd, dpi).expect("row");
            paint::glyph(parts.mark, mark, 14, Role::Text2);
            let pill = parts.pill;
            match row_status(tag, *glyph) {
                RowStatus::Check if pill[2] >= 16 => paint::dot([pill[0], y + (h - 16) / 2, 16, 16], Tone::Ok),
                RowStatus::Check => {}
                RowStatus::Pill if parts.clipped_pill && pill[2] > 4 => paint::line(pill, tag, Font::Caption, Role::Text2),
                RowStatus::Pill if !parts.clipped_pill && pill[2] > 0 => paint::pill(pill[0], pill[1], tag, *tone, *glyph, dpi),
                RowStatus::Pill => {}
            }
            let focus = unsafe { GetFocus() } == hwnd;
            let over_details = || {
                panel_of(unsafe { GetParent(hwnd) })
                    .and_then(|p| p.try_borrow().ok()?.hot_band)
                    .is_some_and(|(_, band)| (band.at[1]..band.at[1] + band.at[3]).contains(&(y + h / 2)))
            };
            if c.hover || focus || over_details() {
                for &(target, zone) in &parts.icons {
                    if c.hot == Some(target) {
                        paint::fill(zone, 4, if c.pressed == Some(target) { Role::Sel } else { Role::Hover }, Role::None);
                    }
                    match target {
                        RowTarget::Cmd(cmd) => cmd.draw_icon(zone),
                        _ => paint::glyph(zone, glyph::MORE, 16, Role::Text),
                    }
                }
                if focus && !commands.is_empty() {
                    let left = parts.icons.last().map_or(parts.name[0] + parts.name[2], |(_, r)| r[0] + r[2]) + 6;
                    let room = pill[0] - 6 - left;
                    let hint = "Shift+F10: actions";
                    if room >= paint::measure(hint, Font::Caption, 0, dpi).0 {
                        paint::line([left, y, room, h], hint, Font::Caption, Role::Text2);
                    }
                }
            }
            paint::line(parts.name, text, Font::Body, Role::Text);
        }
        Look::Pill { tone, glyph } => paint::pill(x, y + (h - paint::PILL_H) / 2, &text, *tone, *glyph, dpi),
        Look::Toggle { on } => {
            let track = [x + w - 40, y + (h - 20) / 2, 40, 20];
            let [tx, ty, ..] = track;
            let ink = if enabled { Role::Text2 } else { Role::Text3 };
            if *on {
                paint::fill(track, 10, if enabled { Role::Accent } else { Role::Text3 }, Role::None);
                paint::fill([tx + 24, ty + 4, 12, 12], 6, Role::OnAccent, Role::None);
            } else {
                paint::fill(track, 10, tint, ink);
                paint::fill([tx + 4, ty + 4, 12, 12], 6, ink, Role::None);
            }
            let state = if *on { "On" } else { "Off" };
            paint::text([x, y, w - 52, h], state, Font::Body, if enabled { Role::Text } else { Role::Text3 }, DT_SINGLELINE | DT_VCENTER | DT_RIGHT);
        }
        Look::Radio { on } | Look::RadioDetail { on } => {
            let detailed = matches!(c.look, Look::RadioDetail { .. });
            if tint != Role::None && (enabled || !detailed) {
                paint::fill(c.at, 4, tint, Role::None);
            }
            let (ring, title, caption) = radio_detail_parts(c.at);
            let ring = if detailed { ring } else { [x + 6, y + (h - 20) / 2, 20, 20] };
            let [rx, ry, ..] = ring;
            if *on && (enabled || !detailed) {
                paint::fill(ring, 10, if enabled { Role::Accent } else { Role::Text3 }, Role::None);
                paint::fill([rx + 6, ry + 6, 8, 8], 4, Role::OnAccent, Role::None);
            } else if detailed && !enabled {
                paint::fill(ring, 10, Role::None, Role::Text3);
            } else {
                paint::fill(ring, 10, Role::Ctl, Role::Text2);
            }
            let (ink, caption_ink) = radio_text_inks(enabled);
            if detailed {
                let (head, sub) = lines(&text);
                paint::line(title, head, Font::Strong, ink);
                paint::text(caption, sub, Font::Caption, caption_ink, DT_WORDBREAK | DT_EDITCONTROL);
            } else {
                paint::text([x + 36, y, w - 44, h], &text, Font::Body, ink, DT_VCENTER | DT_SINGLELINE);
            }
        }
        Look::Code => {
            paint::fill(c.at, 4, Role::Ctl, Role::CtlBorder);
            if !theme::contrast() {
                paint::fill([x + 3, y + h - 1, w - 6, 1], 0, Role::CtlBottom, Role::None);
            }
            paint::text([x + 11, y, w - 22, h], &text, Font::Mono, Role::Text, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
        }
        Look::EditLabel | Look::Edit { .. } => {} // Native controls paint their own text.
        Look::Combo { .. } | Look::CopyCombo { .. } => {
            paint::fill(c.at, 4, Role::Ctl, Role::CtlBorder);
            if !theme::contrast() {
                paint::fill_argb([x + 3, y + h - 1, w - 6, 1], 0, theme::color(Role::CtlBottom), 0);
            }
            if enabled && tint != Role::None {
                paint::fill(c.at, 4, tint, Role::None);
            }
            paint::line([x + 12, y, w - 12 - 32, h], combo_value(&text), Font::Body, if enabled { Role::Text } else { Role::Text3 });
            paint::glyph([x + w - 32, y, 22, h], glyph::CHEVRON_DOWN, 12, Role::Text2);
        }
        Look::Splitter => draw_splitter(c.at, c.hover || c.drag_offset.is_some(), focus_shown(hwnd)),
    }
    if enabled && c.look.interactive() && !matches!(c.look, Look::Splitter) && focus_shown(hwnd) {
        let radius = if matches!(c.look, Look::Toggle { .. } | Look::Row { .. }) { 4 } else { 5 };
        let ink = focus_ink(&c.look, enabled);
        // Separate keyboard focus from the band button's permanent contrast edge.
        let inset = if matches!(c.look, Look::Button { kind: Kind::BandAccent | Kind::BandSync, .. }) && enabled { 3 } else { 0 };
        for n in [inset, inset + 1] {
            paint::fill([x + n, y + n, w - 2 * n, h - 2 * n], radius - n, Role::None, ink);
        }
    }
}

unsafe extern "system" fn ctl_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_NCCREATE => {
            let cs = unsafe { &*(lp as *const CREATESTRUCTW) };
            unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize) };
        }
        WM_NCDESTROY => {
            let ptr = unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) } as *mut RefCell<Ctl>;
            if !ptr.is_null() {
                let mut c = unsafe { Box::from_raw(ptr) }.into_inner();
                remove_tools(hwnd, &mut c);
            }
        }
        WM_NCHITTEST => {
            if ctl_of(hwnd).and_then(|c| c.try_borrow().ok().map(|c| c.look.interactive())) == Some(false) {
                return HTTRANSPARENT as LRESULT;
            }
        }
        WM_ERASEBKGND => return 1,
        WM_PRINTCLIENT => {
            let mut r: RECT = unsafe { zeroed() };
            if wp != 0 && unsafe { GetClientRect(hwnd, &mut r) } != 0 && paint::begin(dpi_of(hwnd), r.right, r.bottom, 0, 0) {
                draw_ctl(hwnd);
                paint::end(wp as _, 0, 0);
            }
            return 0;
        }
        WM_PAINT => {
            paint_with(hwnd, &|| draw_ctl(hwnd));
            return 0;
        }
        WM_SETCURSOR if lp as u16 == HTCLIENT as u16 && splitter_control(hwnd) => {
            unsafe { SetCursor(LoadCursorW(null_mut(), IDC_SIZEWE)) };
            return 1;
        }
        WM_MOUSEMOVE => {
            row_pointer(unsafe { GetParent(hwnd) }, hwnd, Some(lp));
            if let Some(Ok(mut c)) = ctl_of(hwnd).map(RefCell::try_borrow_mut) {
                if let Some(offset) = c.drag_offset {
                    drop(c);
                    if wp & MK_LBUTTON != 0 && unsafe { GetCapture() } == hwnd {
                        move_splitter(hwnd, lp, offset);
                    }
                    return 0;
                }
                let target = c.target(hwnd, lp);
                let mut changed = c.hot != target;
                c.hot = target;
                if !c.hover {
                    c.hover = true;
                    changed = true;
                    track_hover(hwnd);
                }
                if matches!(c.look, Look::Row { .. }) && !c.down {
                    row_tool_move(hwnd, &mut c, wp, lp);
                } else if matches!(c.look, Look::Source { .. } | Look::DestinationRow { .. }) && !c.down {
                    source_tool_move(hwnd, &mut c, wp, lp);
                }
                if changed {
                    invalidate(hwnd);
                }
            }
            return 0;
        }
        WM_MOUSELEAVE => {
            row_pointer(unsafe { GetParent(hwnd) }, hwnd, None);
            if let Some(Ok(mut c)) = ctl_of(hwnd).map(RefCell::try_borrow_mut) {
                c.hover = false;
                c.hot = None;
                remove_tools(hwnd, &mut c);
                invalidate(hwnd);
            }
            return 0;
        }
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
            if let Some(Ok(mut c)) = ctl_of(hwnd).map(RefCell::try_borrow_mut) {
                if matches!(c.look, Look::Splitter) {
                    c.drag_offset = Some(i32::from(lp as i16));
                } else {
                    c.down = true;
                    c.hover = true;
                    c.hot = c.target(hwnd, lp);
                    c.pressed = c.hot;
                    remove_tools(hwnd, &mut c);
                }
            }
            unsafe { SetFocus(hwnd) };
            unsafe { SetCapture(hwnd) };
            if unsafe { GetCapture() } != hwnd {
                if let Some(Ok(mut c)) = ctl_of(hwnd).map(RefCell::try_borrow_mut) {
                    c.drag_offset = None;
                }
            }
            invalidate(hwnd);
            return 0;
        }
        WM_LBUTTONUP => {
            let Some(cell) = ctl_of(hwnd) else { return 0 };
            let Ok(c) = cell.try_borrow() else { return 0 };
            if matches!(c.look, Look::Splitter) {
                let offset = c.drag_offset;
                drop(c);
                if let Some(offset) = offset.filter(|_| unsafe { GetCapture() } == hwnd) {
                    move_splitter(hwnd, lp, offset);
                    if unsafe { GetCapture() } == hwnd {
                        // WM_CAPTURECHANGED commits, whether released here or taken by another window.
                        unsafe { ReleaseCapture() };
                    }
                }
                return 0;
            }
            let row = matches!(c.look, Look::Row { .. });
            let clicked = c.down && c.hover;
            let target = c.pressed.filter(|&t| c.down && c.target(hwnd, lp) == Some(t));
            drop(c);
            if row && unsafe { GetCapture() } != hwnd {
                return 0;
            }
            unsafe { ReleaseCapture() };
            if row {
                if let Some(t) = target {
                    notify(hwnd, t.code());
                }
            } else if clicked {
                activate(hwnd);
            }
            return 0;
        }
        WM_CAPTURECHANGED => {
            let mut split = false;
            if let Some(Ok(mut c)) = ctl_of(hwnd).map(RefCell::try_borrow_mut) {
                split = c.drag_offset.take().is_some();
                c.down = false;
                c.pressed = None;
                // Still under the mouse? Hover is checked again on the next move.
                let mut pt = POINT { x: 0, y: 0 };
                let mut rc: RECT = unsafe { zeroed() };
                unsafe {
                    GetCursorPos(&mut pt);
                    GetWindowRect(hwnd, &mut rc);
                }
                c.hover = pt.x >= rc.left && pt.x < rc.right && pt.y >= rc.top && pt.y < rc.bottom;
            }
            invalidate(hwnd);
            if split {
                unsafe { SendMessageW(GetAncestor(hwnd, GA_ROOT), WM_SPLIT_DRAG, 1, 0) };
            }
            return 0;
        }
        WM_GETDLGCODE => {
            let msg = lp as *const MSG;
            if !msg.is_null()
                && unsafe {
                    ((*msg).message == WM_KEYDOWN
                        && ((*msg).wParam == usize::from(VK_RETURN) || (split_key((*msg).wParam).is_some() && splitter_control(hwnd))))
                        || (matches!((*msg).message, WM_KEYDOWN | WM_SYSKEYDOWN) && row_menu_key(hwnd, (*msg).wParam))
                }
            {
                return DLGC_WANTMESSAGE as LRESULT;
            }
            return 0;
        }
        WM_KEYDOWN | WM_SYSKEYDOWN if row_menu_key(hwnd, wp) => {
            if lp & (1 << 30) == 0 && unsafe { IsWindowEnabled(hwnd) != 0 && GetFocus() == hwnd } {
                notify(hwnd, ROW_MENU);
            }
            return 0;
        }
        WM_KEYDOWN if split_key(wp).is_some() && splitter_control(hwnd) => {
            if unsafe { IsWindowEnabled(hwnd) != 0 && GetFocus() == hwnd } {
                unsafe { SendMessageW(GetAncestor(hwnd, GA_ROOT), WM_SPLIT_KEY, wp, (GetKeyState(i32::from(VK_SHIFT)) < 0).into()) };
            }
            return 0;
        }
        WM_KEYDOWN if wp == usize::from(VK_RETURN) || wp == usize::from(VK_SPACE) => {
            activate(hwnd);
            return 0;
        }
        BM_CLICK => {
            activate(hwnd);
            return 0;
        }
        BM_GETCHECK => {
            return ctl_of(hwnd)
                .and_then(|c| {
                    c.try_borrow().ok().map(|c| match c.look {
                        Look::Toggle { on } | Look::Radio { on } => on,
                        Look::RadioDetail { on } => on && unsafe { IsWindowEnabled(hwnd) != 0 },
                        _ => false,
                    })
                })
                .unwrap_or(false) as LRESULT;
        }
        BM_SETCHECK => {
            if let Some(Ok(mut c)) = ctl_of(hwnd).map(RefCell::try_borrow_mut) {
                match &mut c.look {
                    Look::Toggle { on } | Look::Radio { on } => *on = wp != 0,
                    Look::RadioDetail { on } => *on = wp != 0 && unsafe { IsWindowEnabled(hwnd) != 0 },
                    _ => {}
                }
            }
            invalidate(hwnd);
            return 0;
        }
        WM_SETFOCUS => {
            // Clicking the visible part of a clipped header must not scroll it out from under the pointer.
            let pointer_header = ctl_of(hwnd).is_some_and(|c| {
                c.try_borrow().is_ok_and(|c| {
                    let switch = page::id::KIND_SWITCH..page::id::KIND_SWITCH + 4;
                    c.down && (matches!(c.look, Look::Section { .. }) || switch.contains(&unsafe { GetDlgCtrlID(hwnd) }))
                })
            });
            if !pointer_header {
                unsafe { SendMessageW(GetParent(hwnd), WM_REVEAL, hwnd as usize, 0) };
            }
            invalidate(hwnd);
        }
        WM_KILLFOCUS | WM_ENABLE => {
            if msg == WM_ENABLE && wp == 0 {
                reset_row(hwnd);
            }
            invalidate(hwnd);
        }
        WM_UPDATEUISTATE | WM_SETTEXT => {
            if msg == WM_SETTEXT {
                reset_row(hwnd);
            }
            let r = unsafe { DefWindowProcW(hwnd, msg, wp, lp) };
            invalidate(hwnd);
            return r;
        }
        WM_MOUSEWHEEL => return unsafe { SendMessageW(GetParent(hwnd), msg, wp, lp) },
        _ => {}
    }
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

fn row_menu_key(hwnd: HWND, key: usize) -> bool {
    (key == usize::from(VK_APPS) || (key == usize::from(VK_F10) && unsafe { GetKeyState(i32::from(VK_SHIFT)) } < 0))
        && ctl_of(hwnd).is_some_and(|cell| cell.try_borrow().is_ok_and(|c| matches!(&c.look, Look::Row { commands, .. } if !commands.is_empty())))
}

fn reset_row(hwnd: HWND) {
    let Some(Ok(mut c)) = ctl_of(hwnd).map(RefCell::try_borrow_mut) else { return };
    if !matches!(c.look, Look::Row { .. }) {
        return;
    }
    remove_tools(hwnd, &mut c);
    c.layout.take();
    c.hot = None;
    c.pressed = None;
    c.down = false;
    drop(c);
    if unsafe { GetCapture() } == hwnd {
        unsafe { ReleaseCapture() };
    }
}

/// Makes an empty panel. `bg` is its colour; `Role::None` lets its parent draw behind it.
pub fn panel(parent: HWND, id: i32, bg: Role) -> HWND {
    let state = Box::into_raw(Box::new(RefCell::new(Panel {
        surface: Surface::default(),
        hot_band: None,
        children: Vec::new(),
        bg,
        scroll: 0,
        hold_scroll: false,
        dpi: dpi_of(parent),
        row_tip: null_mut(),
    })));
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_CONTROLPARENT | WS_EX_NOPARENTNOTIFY,
            wide(PANEL_CLASS).as_ptr(),
            null(),
            WS_CHILD | WS_VISIBLE | WS_CLIPCHILDREN | WS_CLIPSIBLINGS | WS_VSCROLL,
            0,
            0,
            0,
            0,
            parent,
            id as usize as HMENU,
            GetModuleHandleW(null()),
            state.cast(),
        )
    };
    if hwnd.is_null() {
        drop(unsafe { Box::from_raw(state) });
    } else {
        scrollbar_theme(hwnd);
        update_scrollbar(hwnd);
    }
    hwnd
}

/// Dark scroll bars in dark mode.
pub fn scrollbar_theme(hwnd: HWND) {
    let name = if theme::dark() && !theme::contrast() { "DarkMode_Explorer" } else { "Explorer" };
    unsafe { SetWindowTheme(hwnd, wide(name).as_ptr(), null()) };
}

fn pixels(at: Rect, scroll: i32, dpi: u32) -> (i32, i32, i32, i32) {
    let s = |v| scale(v, dpi);
    let (x, y) = (s(at[0]), s(at[1]));
    (x, y - scroll, s(at[0] + at[2]) - x, s(at[1] + at[3]) - y)
}

fn place_child(child: HWND, at: Rect, scroll: i32, dpi: u32, flags: u32) {
    let (x, y, w, h) = pixels(at, scroll, dpi);
    unsafe { SetWindowPos(child, null_mut(), x, y, w, h, flags | SWP_NOZORDER | SWP_NOACTIVATE) };
}

/// Is `at` (DIPs) within [`NEAR`] of the part of the panel shown: `page` pixels from `scroll`?
fn near(at: Rect, scroll: i32, page: i32, dpi: u32) -> bool {
    let dips = |px: i32| px * 96 / dpi.max(1) as i32;
    at[1] + at[3] > dips(scroll) - NEAR && at[1] < dips(scroll + page) + NEAR
}

/// Shows a surface: controls that stay are updated in place, those near the view made, the rest destroyed. A control is
/// compared with what it shows now, not with what it was last given, so a toggle or combo the user changed is put right
/// too.
pub fn set(panel: HWND, surface: Surface) {
    let Some(cell) = panel_of(panel) else { return };
    let page = client_height(panel);
    let Ok(mut p) = cell.try_borrow_mut() else { return };
    let dpi = dpi_of(panel);
    let moved_dpi = dpi != p.dpi;
    p.dpi = dpi;
    let same_page = !moved_dpi && p.surface.source_id == surface.source_id;
    let mut changed = moved_dpi || p.surface.decos != surface.decos || p.surface.headers != surface.headers || p.surface.height != surface.height;
    let mut keep_hover = false;
    let old_items = std::mem::take(&mut p.surface.items);
    let index: HashMap<i32, usize> = old_items.iter().enumerate().map(|(i, item)| (item.id, i)).collect();
    let captured = unsafe { GetCapture() };
    let focus = unsafe { GetFocus() };
    let mut lost_focus = false;
    let mut old: Vec<Option<(HWND, Item)>> = std::mem::take(&mut p.children).into_iter().zip(old_items).map(Some).collect();
    let mut children = Vec::with_capacity(surface.items.len());
    let (mut reorder, mut last, mut after) = (false, 0, HWND_TOP);
    for item in &surface.items {
        let kept = index.get(&item.id).and_then(|&i| old[i].take().map(|o| (i, o)));
        let hwnd = match kept {
            Some((pos, (hwnd, before))) if !hwnd.is_null() => {
                reorder |= pos < last;
                last = pos;
                if same_page
                    && before.at == item.at
                    && let (Look::Section { open: was, .. }, Look::Section { open, .. }) = (&before.look, &item.look)
                    && was != open
                {
                    let (_, top, _, h) = pixels(item.at, p.scroll, dpi);
                    p.hold_scroll |= !open && top < page && top + h > 0;
                    keep_hover |= p.hot_band.is_some_and(|(_, band)| band.at[1] == item.at[1] + 1);
                }
                // Row ids are positional. Even identical-looking items may be from different
                // repositories, so don't carry a captured press across a new surface.
                if matches!(before.look, Look::Row { .. }) && (hwnd == captured || moved_dpi || before != *item) {
                    reset_row(hwnd);
                } else if hwnd == captured
                    && (matches!(before.look, Look::DestinationRow { .. } | Look::CopyCombo { .. })
                        && (before != *item || p.surface.source_id != surface.source_id)
                        || matches!(before.look, Look::Button { .. })
                            && (matches!(page::hit(before.id), Hit::Skill(..) | Hit::DiffAction(_))
                                || p.surface.source_id != surface.source_id
                                || !item.enabled))
                {
                    // A reused button must not dispatch the previous target's press.
                    unsafe { ReleaseCapture() };
                }
                if before.at != item.at || moved_dpi {
                    place_child(hwnd, item.at, p.scroll, dpi, SWP_NOREDRAW);
                    changed = true;
                }
                if item.look == Look::EditLabel && moved_dpi {
                    unsafe { SendMessageW(hwnd, WM_SETFONT, paint::font(Font::Body, dpi) as usize, 1) };
                }
                if matches!(item.look, Look::Edit { .. }) {
                    if moved_dpi {
                        edit_font(hwnd, dpi);
                    }
                } else if text_of(hwnd) != item.text {
                    unsafe { SetWindowTextW(hwnd, wide(&item.text).as_ptr()) };
                    changed = true;
                }
                if let Some(Ok(mut c)) = ctl_of(hwnd).map(RefCell::try_borrow_mut) {
                    if c.look != item.look || c.at != item.at {
                        c.look = item.look.clone();
                        c.at = item.at;
                        changed = true;
                    }
                }
                if (unsafe { IsWindowEnabled(hwnd) } != 0) != item.enabled {
                    lost_focus |= hwnd == focus && !item.enabled;
                    unsafe { EnableWindow(hwnd, item.enabled.into()) };
                    changed = true;
                }
                hwnd
            }
            _ if near(item.at, p.scroll, page, dpi) => {
                changed = true;
                make_ctl(panel, item, p.scroll, dpi, after)
            }
            _ => null_mut(),
        };
        if !hwnd.is_null() {
            after = hwnd;
        }
        children.push(hwnd);
    }
    p.hold_scroll &= same_page && p.scroll > (scale(surface.height, dpi) - page).max(0);
    if (!same_page || !keep_hover && p.surface.row_bands != surface.row_bands) && p.hot_band.take().is_some() {
        changed = true;
    }
    p.children = children.clone();
    p.surface = surface;
    drop(p);
    for (hwnd, _) in old.into_iter().flatten().filter(|(hwnd, _)| !hwnd.is_null()) {
        lost_focus |= hwnd == focus;
        changed = true;
        unsafe { DestroyWindow(hwnd) };
    }
    if reorder {
        let mut after = HWND_TOP;
        for &child in children.iter().filter(|h| !h.is_null()) {
            unsafe { SetWindowPos(child, after, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOREDRAW) };
            after = child;
        }
    }
    if !changed {
        return;
    }
    update_scrollbar(panel);
    if lost_focus {
        // The control with the focus went away: the first one that can take it gets it, so the keyboard still works.
        if let Some(first) = first_tab_stop(panel) {
            unsafe { SetFocus(first) };
        }
    }
    unsafe { RedrawWindow(panel, null(), null_mut(), RDW_INVALIDATE | RDW_ALLCHILDREN) };
}

fn first_tab_stop(panel: HWND) -> Option<HWND> {
    let p = panel_of(panel)?.try_borrow().ok()?;
    p.children.iter().zip(&p.surface.items).find(|(h, i)| !h.is_null() && i.focusable()).map(|(h, _)| *h)
}

/// Old questions and wizard surfaces use the same native edit.
pub(super) fn make_edit(panel: HWND, id: i32, [x, y, w, h]: Rect, initial: &str, secret: bool, dpi: u32) -> HWND {
    let style = WS_CHILD | WS_VISIBLE | WS_TABSTOP | ES_AUTOHSCROLL as u32 | if secret { ES_PASSWORD as u32 } else { 0 };
    let edit = unsafe {
        CreateWindowExW(
            WS_EX_NOPARENTNOTIFY,
            wide("EDIT").as_ptr(),
            wide(if secret { "" } else { initial }).as_ptr(),
            style,
            x,
            y,
            w,
            h,
            panel,
            id as usize as HMENU,
            GetModuleHandleW(null()),
            null(),
        )
    };
    if !edit.is_null() {
        unsafe { SendMessageW(edit, EM_LIMITTEXT, 4096, 0) };
        edit_font(edit, dpi);
    }
    edit
}

pub(super) fn edit_font(edit: HWND, dpi: u32) {
    const EM_SETMARGINS: u32 = 0xD3;
    const EC_BOTH: usize = 3;
    unsafe {
        SendMessageW(edit, WM_SETFONT, paint::font(Font::Body, dpi) as usize, 1);
        SendMessageW(edit, EM_SETMARGINS, EC_BOTH, 0);
    }
}

pub(super) fn edit_label_color(dc: HDC) -> LRESULT {
    let bg = theme::colorref(theme::color(Role::Bg));
    unsafe {
        SetTextColor(dc, theme::colorref(theme::color(Role::Text)));
        SetBkColor(dc, bg);
        SetDCBrushColor(dc, bg);
        GetStockObject(DC_BRUSH) as LRESULT
    }
}

/// Makes the control for `item`, in the tab order just after `after` (first, given `HWND_TOP`).
fn make_ctl(panel: HWND, item: &Item, scroll: i32, dpi: u32, after: HWND) -> HWND {
    if matches!(item.look, Look::EditLabel | Look::Edit { .. }) {
        let (x, y, w, h) = pixels(item.at, scroll, dpi);
        let hwnd = match item.look {
            Look::Edit { secret } => make_edit(panel, item.id, [x, y, w, h], &item.text, secret, dpi),
            _ => unsafe {
                const SS_CENTERIMAGE: u32 = 0x200;
                const SS_NOPREFIX: u32 = 0x80;
                let label = CreateWindowExW(
                    WS_EX_NOPARENTNOTIFY,
                    wide("STATIC").as_ptr(),
                    wide(&item.text).as_ptr(),
                    WS_CHILD | WS_VISIBLE | SS_CENTERIMAGE | SS_NOPREFIX,
                    x,
                    y,
                    w,
                    h,
                    panel,
                    item.id as usize as HMENU,
                    GetModuleHandleW(null()),
                    null(),
                );
                if !label.is_null() {
                    SendMessageW(label, WM_SETFONT, paint::font(Font::Body, dpi) as usize, 1);
                }
                label
            },
        };
        if !hwnd.is_null() {
            unsafe {
                EnableWindow(hwnd, item.enabled.into());
                SetWindowPos(hwnd, after, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOREDRAW);
            }
        }
        return hwnd;
    }
    let state = Box::into_raw(Box::new(RefCell::new(Ctl {
        look: item.look.clone(),
        at: item.at,
        hover: false,
        down: false,
        drag_offset: None,
        layout: OnceCell::new(),
        hot: None,
        pressed: None,
        tools: None,
    })));
    let mut style = WS_CHILD | WS_VISIBLE;
    if item.look.interactive() {
        style |= WS_TABSTOP;
    }
    if !item.enabled {
        style |= WS_DISABLED;
    }
    let (x, y, w, h) = pixels(item.at, scroll, dpi);
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_NOPARENTNOTIFY,
            wide(CTL_CLASS).as_ptr(),
            wide(&item.text).as_ptr(),
            style,
            x,
            y,
            w,
            h,
            panel,
            item.id as usize as HMENU,
            GetModuleHandleW(null()),
            state.cast(),
        )
    };
    if hwnd.is_null() {
        drop(unsafe { Box::from_raw(state) });
        return hwnd;
    }
    unsafe { SetWindowPos(hwnd, after, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOREDRAW) };
    hwnd
}

/// Makes the controls the view has come near since [`set`], after a scroll or a resize.
fn fill(panel: HWND) {
    let Some(cell) = panel_of(panel) else { return };
    let page = client_height(panel);
    let Ok(mut p) = cell.try_borrow_mut() else { return };
    let (scroll, dpi) = (p.scroll, p.dpi);
    let Panel { surface, children, .. } = &mut *p;
    let mut after = HWND_TOP;
    for (child, item) in children.iter_mut().zip(&surface.items) {
        if child.is_null() && near(item.at, scroll, page, dpi) {
            *child = make_ctl(panel, item, scroll, dpi, after);
        }
        if !child.is_null() {
            after = *child;
        }
    }
}

/// A control of a panel, by id, made now if it is not near the view yet; null when the panel shows no such control.
pub fn child(panel: HWND, id: i32) -> HWND {
    let found = unsafe { GetDlgItem(panel, id) };
    if !found.is_null() {
        return found;
    }
    let Some(Ok(mut p)) = panel_of(panel).map(RefCell::try_borrow_mut) else { return found };
    let Some(i) = p.surface.items.iter().position(|item| item.id == id) else { return found };
    let after = p.children[..i].iter().rev().copied().find(|h| !h.is_null()).unwrap_or(HWND_TOP);
    let made = make_ctl(panel, &p.surface.items[i], p.scroll, p.dpi, after);
    p.children[i] = made;
    made
}

/// Scrolls back to the top, for a new page.
pub fn scroll_top(panel: HWND) {
    scroll_to(panel, 0);
}

fn client_height(hwnd: HWND) -> i32 {
    let mut rc: RECT = unsafe { zeroed() };
    unsafe { GetClientRect(hwnd, &mut rc) };
    rc.bottom
}

fn update_scrollbar(panel: HWND) {
    let page = client_height(panel);
    let Some((height, scroll)) = panel_of(panel).and_then(|c| c.try_borrow().ok().map(|p| (p.scroll_height(page), p.scroll))) else { return };
    let si = SCROLLINFO {
        cbSize: size_of::<SCROLLINFO>() as u32,
        fMask: SIF_RANGE | SIF_PAGE | SIF_POS,
        nMin: 0,
        nMax: height.max(1) - 1,
        nPage: page.max(0) as u32,
        nPos: scroll,
        nTrackPos: 0,
    };
    unsafe { SetScrollInfo(panel, SB_VERT, &si, 1) };
    // A page that got shorter, or a window that got taller, may leave it scrolled past the end.
    let max = (height - page).max(0);
    if scroll > max {
        scroll_to(panel, max);
    }
}

fn scroll_to(panel: HWND, to: i32) {
    let Some(cell) = panel_of(panel) else { return };
    let page = client_height(panel);
    let (delta, now, redraw, held) = {
        let Ok(mut p) = cell.try_borrow_mut() else { return };
        let max = (p.scroll_height(page) - page).max(0);
        let to = to.clamp(0, max);
        let delta = p.scroll - to;
        let held = p.hold_scroll;
        p.scroll = to;
        p.hold_scroll &= to > (scale(p.surface.height, p.dpi) - page).max(0);
        let had_hover = delta != 0 && p.hot_band.take().is_some();
        (delta, to, p.bg == Role::None || had_hover, held)
    };
    if delta == 0 {
        return;
    }
    let si = SCROLLINFO { cbSize: size_of::<SCROLLINFO>() as u32, fMask: SIF_POS, nMin: 0, nMax: 0, nPage: 0, nPos: now, nTrackPos: 0 };
    unsafe {
        ScrollWindowEx(panel, 0, delta, null(), null(), null_mut(), null_mut(), SW_SCROLLCHILDREN | SW_INVALIDATE);
        if held {
            // Drop the borrowed space as the user scrolls back; they cannot scroll down into it again.
            update_scrollbar(panel);
        } else {
            SetScrollInfo(panel, SB_VERT, &si, 1);
        }
        if redraw {
            // Neither the parent's background nor the pointer moves with the scrolled pixels.
            RedrawWindow(panel, null(), null_mut(), RDW_INVALIDATE | RDW_ALLCHILDREN);
        }
    }
    fill(panel);
}

/// The current scroll offset in pixels, also used to lay out a question's native edit control.
pub(super) fn scroll_offset(panel: HWND) -> i32 {
    panel_of(panel).and_then(|c| c.try_borrow().ok().map(|p| p.scroll)).unwrap_or(0)
}

fn scroll_by(panel: HWND, delta: i32) {
    scroll_to(panel, scroll_offset(panel) + delta);
}

impl Panel {
    fn scroll_height(&self, page: i32) -> i32 {
        let height = scale(self.surface.height, self.dpi);
        if self.hold_scroll { height.max(self.scroll + page) } else { height }
    }
}

/// Can it scroll at all?
fn scrolls(panel: HWND) -> bool {
    panel_of(panel).and_then(|c| c.try_borrow().ok().map(|p| p.hold_scroll || scale(p.surface.height, p.dpi) > client_height(panel))).unwrap_or(false)
}

fn on_vscroll(panel: HWND, code: i32) {
    let dpi = dpi_of(panel);
    let page = client_height(panel);
    let line = scale(48, dpi);
    match code {
        SB_LINEUP => scroll_by(panel, -line),
        SB_LINEDOWN => scroll_by(panel, line),
        SB_PAGEUP => scroll_by(panel, -page),
        SB_PAGEDOWN => scroll_by(panel, page),
        SB_TOP => scroll_to(panel, 0),
        SB_BOTTOM => scroll_to(panel, i32::MAX),
        SB_THUMBTRACK => {
            let mut si = SCROLLINFO { cbSize: size_of::<SCROLLINFO>() as u32, fMask: SIF_TRACKPOS, nMin: 0, nMax: 0, nPage: 0, nPos: 0, nTrackPos: 0 };
            unsafe { GetScrollInfo(panel, SB_VERT, &mut si) };
            scroll_to(panel, si.nTrackPos);
        }
        _ => {}
    }
}

/// Scrolls a child into view when the keyboard moved to it.
pub(super) fn reveal(panel: HWND, child: HWND) {
    if unsafe { IsChild(panel, child) } == 0 {
        return;
    }
    let mut rc: RECT = unsafe { zeroed() };
    unsafe { GetWindowRect(child, &mut rc) };
    let mut pt = [POINT { x: rc.left, y: rc.top }, POINT { x: rc.right, y: rc.bottom }];
    unsafe { MapWindowPoints(null_mut(), panel, pt.as_mut_ptr(), 2) };
    let page = client_height(panel);
    let pad = scale(12, dpi_of(panel));
    if pt[0].y < 0 {
        scroll_by(panel, pt[0].y - pad);
    } else if pt[1].y > page {
        scroll_by(panel, (pt[1].y - page + pad).min(pt[0].y));
    }
}

fn draw_panel(hwnd: HWND) {
    let Some(cell) = panel_of(hwnd) else { return };
    let Ok(p) = cell.try_borrow() else { return };
    let (bx, by) = paint::origin();
    if p.bg == Role::None {
        under(hwnd);
    } else {
        let mut rc: RECT = unsafe { zeroed() };
        unsafe { GetClientRect(hwnd, &mut rc) };
        let dips = |v: i32| (v * 96 + p.dpi as i32 - 1) / p.dpi as i32;
        paint::set_origin(bx, by);
        paint::fill([0, 0, dips(rc.right), dips(rc.bottom)], 0, p.bg, Role::None);
    }
    paint::set_origin(bx, by + p.scroll);
    draw(&p.surface.decos);
    if let Some((_, band)) = p.hot_band {
        draw_row_tint(band.at, band.round, Role::Hover);
    }
    paint::set_origin(bx, by);
}

/// Child controls paint the panel behind them, so a row can share one highlight without changing any click targets.
fn row_pointer(panel: HWND, from: HWND, pos: Option<LPARAM>) {
    let Some(Ok(mut p)) = panel_of(panel).map(RefCell::try_borrow_mut) else { return };
    if p.surface.row_bands.is_empty() || (pos.is_none() && p.hot_band.is_none_or(|(owner, _)| owner != from)) {
        return;
    }
    let next = pos.and_then(|lp| {
        let mut pt = POINT { x: i32::from(lp as i16), y: i32::from((lp >> 16) as i16) };
        if panel != from {
            unsafe { MapWindowPoints(from, panel, &mut pt, 1) };
        }
        let y = pt.y + p.scroll;
        let bands = &p.surface.row_bands;
        let i = bands.partition_point(|b| scale(b.at[1] + b.at[3], p.dpi) <= y);
        bands.get(i).copied().filter(|b| {
            let [x, top, w, _] = b.at;
            y >= scale(top, p.dpi) && pt.x >= scale(x, p.dpi) && pt.x < scale(x + w, p.dpi)
        })
    });
    let old = p.hot_band;
    p.hot_band = next.map(|band| (from, band));
    if from == panel && next.is_some() && old.is_none_or(|(owner, _)| owner != panel) {
        track_hover(panel);
    }
    let old = old.map(|(_, band)| band);
    if next != old {
        for band in old.into_iter().chain(next) {
            let (x, y, w, h) = pixels(band.at, p.scroll, p.dpi);
            let rect = RECT { left: x, top: y, right: x + w, bottom: y + h };
            unsafe { RedrawWindow(panel, &rect, null_mut(), RDW_INVALIDATE | RDW_ALLCHILDREN) };
        }
    }
}

/// Draws decorations into the canvas at its current origin, skipping those outside what is being painted.
pub fn draw(decos: &[Deco]) {
    for deco in decos {
        let (Deco::Fill { at, .. } | Deco::BandPrint { at, .. } | Deco::Logo { at, .. } | Deco::Glyph { at, .. } | Deco::Text { at, .. }) = deco;
        if !paint::visible(*at) {
            continue;
        }
        match deco {
            Deco::Fill { at, radius, fill, border } => paint::fill(*at, *radius, *fill, *border),
            Deco::BandPrint { at, art } => paint::band_print(*at, *art),
            Deco::Logo { at, look } => paint::logo(*at, *look),
            Deco::Glyph { at, ch, size, ink } => paint::glyph(*at, *ch, *size, *ink),
            Deco::Text { at, text, font, ink, flags } => paint::text(*at, text, *font, *ink, *flags),
        }
    }
}

unsafe extern "system" fn panel_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_NCCREATE => {
            let cs = unsafe { &*(lp as *const CREATESTRUCTW) };
            unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize) };
        }
        WM_NCDESTROY => {
            let ptr = unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) } as *mut RefCell<Panel>;
            if !ptr.is_null() {
                let p = unsafe { Box::from_raw(ptr) }.into_inner();
                if !p.row_tip.is_null() && unsafe { IsWindow(p.row_tip) } != 0 {
                    unsafe { DestroyWindow(p.row_tip) };
                }
            }
        }
        WM_ERASEBKGND => return 1,
        WM_PAINT => {
            paint_with(hwnd, &|| draw_panel(hwnd));
            return 0;
        }
        WM_PAINTBG => {
            draw_panel(hwnd);
            return 0;
        }
        WM_MOUSEMOVE | WM_MOUSELEAVE => {
            row_pointer(hwnd, hwnd, (msg == WM_MOUSEMOVE).then_some(lp));
            return 0;
        }
        // A native edit box inside a panel is coloured by the window that owns the panel.
        WM_COMMAND | WM_CTLCOLOREDIT | WM_CTLCOLORSTATIC => return unsafe { SendMessageW(GetParent(hwnd), msg, wp, lp) },
        WM_SIZE => {
            update_scrollbar(hwnd);
            fill(hwnd);
        }
        WM_VSCROLL => {
            on_vscroll(hwnd, (wp & 0xFFFF) as i32);
            return 0;
        }
        WM_MOUSEWHEEL => {
            if !scrolls(hwnd) {
                return unsafe { SendMessageW(GetParent(hwnd), msg, wp, lp) };
            }
            let notches = f32::from((wp >> 16) as u16 as i16) / 120.0;
            let mut lines = 3u32;
            unsafe { SystemParametersInfoW(SPI_GETWHEELSCROLLLINES, 0, (&raw mut lines).cast(), 0) };
            let step = scale(16, dpi_of(hwnd)) * lines.clamp(1, 10) as i32;
            scroll_by(hwnd, -(notches * step as f32) as i32);
            return 0;
        }
        WM_REVEAL => {
            reveal(hwnd, wp as HWND);
            return 0;
        }
        _ => {}
    }
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

fn make_tip(ctl: HWND) -> HWND {
    let tip = unsafe {
        CreateWindowExW(
            0,
            wide("tooltips_class32").as_ptr(),
            null(),
            WS_POPUP | TTS_ALWAYSTIP | TTS_NOPREFIX,
            0,
            0,
            0,
            0,
            ctl,
            null_mut(),
            GetModuleHandleW(null()),
            null(),
        )
    };
    if !tip.is_null() {
        unsafe { SendMessageW(tip, TTM_SETMAXTIPWIDTH, 0, scale(320, dpi_of(ctl)) as isize) };
        scrollbar_theme(tip);
    }
    tip
}

fn tool_info(hwnd: HWND, id: usize) -> TTTOOLINFOW {
    let mut info: TTTOOLINFOW = unsafe { zeroed() };
    // Nothing here uses the v6-only lpReserved tail. v5 (e.g. an unmanifested host)
    // rejects the entire tool if given a v6 size.
    info.cbSize = std::mem::offset_of!(TTTOOLINFOW, lpReserved) as u32;
    info.hwnd = hwnd;
    info.uId = id;
    info
}

/// Only a hovered row registers tools. Explicit relay includes the first mouse move, even
/// when the pointer entered directly over an icon and then stayed still.
fn row_tool_move(hwnd: HWND, c: &mut Ctl, wp: WPARAM, lp: LPARAM) {
    if c.tools.is_none() {
        let dpi = dpi_of(hwnd);
        let Some(parts) = c.row(hwnd, dpi) else { return };
        let disclosure = matches!(c.look, Look::Row { disclosure: Some(_), .. }).then_some((RowTarget::Disclosure, parts.mark));
        let parent = unsafe { GetParent(hwnd) };
        let Some(Ok(mut p)) = panel_of(parent).map(RefCell::try_borrow_mut) else { return };
        if p.row_tip.is_null() {
            p.row_tip = make_tip(parent);
        }
        let tip = p.row_tip;
        drop(p);
        if tip.is_null() {
            return;
        }
        let mut strings = Vec::new();
        let mut add = |rect: Rect, text: &str| {
            if rect[2] <= 0 || rect[3] <= 0 {
                return;
            }
            let mut s = wide(text);
            let mut info = tool_info(hwnd, strings.len() + 1);
            info.rect = client_rect(c.at, rect, dpi);
            info.lpszText = s.as_mut_ptr();
            unsafe { SendMessageW(tip, TTM_ADDTOOLW, 0, (&raw const info) as isize) };
            strings.push(s);
        };
        let copy = match &c.look {
            Look::Row { copy, .. } => copy.as_deref(),
            _ => None,
        };
        for (target, rect) in parts.icons.iter().copied().chain(disclosure) {
            add(rect, &target.tip(copy));
        }
        // Native tools must not overlap. The disclosure spans the row height; command
        // slots form one contiguous band, with body space above and below it.
        let text = text_of(hwnd);
        let row = RowText::parse(&text);
        let status = match &c.look {
            Look::Row { glyph, .. } => row_status(row.tag, *glyph),
            _ => RowStatus::Pill,
        };
        let body = row.tip(status);
        let [mut left, y, w, h] = c.at;
        let right = left + w;
        if let Some((_, [x, _, width, _])) = disclosure {
            add([left, y, x - left, h], &body);
            left = x + width;
        }
        if let (Some((_, [x, top, ..])), Some((_, [last, _, width, height]))) = (parts.icons.first().copied(), parts.icons.last().copied()) {
            add([left, y, x - left, h], &body);
            left = last + width;
            add([x, y, left - x, top - y], &body);
            add([x, top + height, left - x, y + h - top - height], &body);
        }
        add([left, y, right - left, h], &body);
        c.tools = Some((tip, strings));
    }
    relay_tip(hwnd, c, wp, lp);
}

/// A source entry's whole name as one tool over the entry, as it is often cut off when painted.
fn source_tool_move(hwnd: HWND, c: &mut Ctl, wp: WPARAM, lp: LPARAM) {
    let text = wide(&text_of(hwnd));
    if c.tools.as_ref().is_some_and(|(_, strings)| strings.first() != Some(&text)) {
        remove_tools(hwnd, c);
    }
    if c.tools.is_none() {
        let parent = unsafe { GetParent(hwnd) };
        let Some(Ok(mut p)) = panel_of(parent).map(RefCell::try_borrow_mut) else { return };
        if p.row_tip.is_null() {
            p.row_tip = make_tip(parent);
        }
        let tip = p.row_tip;
        drop(p);
        if tip.is_null() {
            return;
        }
        let mut text = text;
        let mut info = tool_info(hwnd, 1);
        info.rect = client_rect(c.at, c.at, dpi_of(hwnd));
        info.lpszText = text.as_mut_ptr();
        unsafe { SendMessageW(tip, TTM_ADDTOOLW, 0, (&raw const info) as isize) };
        c.tools = Some((tip, vec![text]));
    }
    relay_tip(hwnd, c, wp, lp);
}

/// Explicit relay includes the first mouse move, even when the pointer entered and then stayed still.
fn relay_tip(hwnd: HWND, c: &Ctl, wp: WPARAM, lp: LPARAM) {
    if let Some((tip, _)) = &c.tools {
        let mut msg: MSG = unsafe { zeroed() };
        msg.hwnd = hwnd;
        msg.message = WM_MOUSEMOVE;
        msg.wParam = wp;
        msg.lParam = lp;
        msg.pt = POINT { x: i32::from(lp as i16), y: i32::from((lp >> 16) as i16) };
        unsafe {
            MapWindowPoints(hwnd, null_mut(), &mut msg.pt, 1);
            SendMessageW(*tip, TTM_RELAYEVENT, 0, (&raw const msg) as isize);
        }
    }
}

fn remove_tools(hwnd: HWND, c: &mut Ctl) {
    if let Some((tip, strings)) = c.tools.take() {
        for i in 0..strings.len() {
            let info = tool_info(hwnd, i + 1);
            unsafe { SendMessageW(tip, TTM_DELTOOLW, 0, (&raw const info) as isize) };
        }
    }
}

/// A tooltip for a control.
pub fn tip(ctl: HWND, text: &str) {
    let tip = make_tip(ctl);
    if tip.is_null() {
        return;
    }
    let mut text = wide(text);
    let mut info = tool_info(ctl, ctl as usize);
    info.uFlags = TTF_IDISHWND | TTF_SUBCLASS;
    info.lpszText = text.as_mut_ptr();
    unsafe {
        SendMessageW(tip, TTM_ADDTOOLW, 0, (&raw const info) as isize);
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use windows_sys::Win32::UI::WindowsAndMessaging::{GW_CHILD, GW_HWNDNEXT, GetWindow, WS_OVERLAPPEDWINDOW};

    const ROWS: i32 = 463;
    const FIRST: i32 = 1000;

    #[test]
    fn wizard_disabled_radio_captions_remain_readable() {
        assert_eq!(radio_text_inks(false), (Role::Text3, Role::Text2));
        assert_eq!(radio_text_inks(true), (Role::Text, Role::Text2));
    }

    /// A page of skills as long as the longest repository measured (github/awesome-copilot).
    fn long_page() -> Surface {
        let row = |i: i32| Item {
            id: FIRST + i,
            at: [0, i * 48, 560, 44],
            text: format!("skill {i}"),
            look: Look::Row { tone: Tone::Ok, glyph: None, commands: vec![], disclosure: None, copy: None },
            enabled: true,
        };
        Surface { items: (0..ROWS).map(row).collect(), height: ROWS * 48, ..Surface::default() }
    }

    /// The ids of the controls a panel has, in tab order.
    fn made(panel: HWND) -> Vec<i32> {
        let mut ids = Vec::new();
        let mut child = unsafe { GetWindow(panel, GW_CHILD) };
        while !child.is_null() {
            ids.push(unsafe { GetDlgCtrlID(child) });
            child = unsafe { GetWindow(child, GW_HWNDNEXT) };
        }
        ids
    }

    fn in_order(ids: &[i32]) -> bool {
        ids.windows(2).all(|w| w[0] < w[1])
    }

    #[test]
    fn a_long_page_makes_only_the_controls_near_the_view() {
        register();
        let top = unsafe {
            CreateWindowExW(0, wide("STATIC").as_ptr(), null(), WS_OVERLAPPEDWINDOW, 0, 0, 800, 600, null_mut(), null_mut(), GetModuleHandleW(null()), null())
        };
        assert!(!top.is_null());
        let panel = panel(top, 1, Role::Bg);
        unsafe { SetWindowPos(panel, null_mut(), 0, 0, 600, 500, SWP_NOZORDER | SWP_NOACTIVATE) };

        set(panel, long_page());
        let opened = made(panel);
        assert!(opened.len() < 100, "{} controls made for a page that shows about 10", opened.len());
        assert_eq!(opened.first(), Some(&FIRST));
        assert!(in_order(&opened), "{opened:?}");

        scroll_to(panel, i32::MAX);
        let scrolled = made(panel);
        let (last, middle) = (FIRST + ROWS - 1, FIRST + ROWS / 2);
        assert!(scrolled.contains(&last) && !scrolled.contains(&middle), "{scrolled:?}");
        assert!(in_order(&scrolled), "{scrolled:?}");

        assert!(!child(panel, middle).is_null(), "a control asked for by id is made");
        let asked = made(panel);
        assert!(asked.contains(&middle) && in_order(&asked), "{asked:?}");

        set(panel, long_page());
        assert_eq!(made(panel), asked, "the same page again keeps what was made and makes nothing more");
        unsafe { DestroyWindow(top) };
    }

    #[test]
    fn source_loading_moves_keyboard_focus_off_disabled_retry_and_edit_actions() {
        let (top, panel) = test_panel();
        let source_controls = |retry_enabled, edit_enabled| Surface {
            items: vec![
                Item {
                    id: page::id::RETRY_SOURCE,
                    at: [0, 0, 120, 32],
                    text: "Retry".into(),
                    look: Look::Button { kind: Kind::Accent, glyph: None },
                    enabled: retry_enabled,
                },
                Item {
                    id: page::id::EDIT_SOURCE,
                    at: [128, 0, 120, 32],
                    text: "Edit".into(),
                    look: Look::Button { kind: Kind::Standard, glyph: None },
                    enabled: edit_enabled,
                },
                Item {
                    id: page::id::CANCEL_SOURCE,
                    at: [256, 0, 120, 32],
                    text: "Cancel".into(),
                    look: Look::Button { kind: Kind::Standard, glyph: None },
                    enabled: true,
                },
            ],
            height: 48,
            ..Surface::default()
        };
        let loading = source_controls(false, false);

        for id in [page::id::RETRY_SOURCE, page::id::EDIT_SOURCE] {
            set(panel, source_controls(true, true));
            let action = child(panel, id);
            unsafe { SetFocus(action) };
            assert_eq!(unsafe { GetFocus() }, action);

            set(panel, loading.clone());
            let focus = unsafe { GetFocus() };
            assert!(
                loading.items.iter().any(|item| item.enabled && item.look.interactive() && child(panel, item.id) == focus),
                "loading retained an invalid focus target {focus:?}"
            );
            assert_eq!(unsafe { IsWindowEnabled(focus) }, 1);
        }

        unsafe { DestroyWindow(top) };
    }

    #[test]
    fn synced_rows_use_the_check_dot_and_every_other_state_keeps_its_label() {
        let dpi = 96;
        for tag in [crate::board::UP_TO_DATE_TAG, crate::board::INSTALLED_TAG] {
            assert_eq!(row_status(tag, Some(glyph::OK)), RowStatus::Check, "{tag}");
            assert_eq!(row_status_width(tag, Some(glyph::OK), dpi), 16, "{tag}");
            assert_eq!(row_status(tag, None), RowStatus::Pill, "{tag} without its mark is a label");
        }
        for (tag, mark) in [
            ("Edited on this PC", glyph::EDIT),
            ("Deleted on this PC", glyph::DELETE),
            ("Update available", glyph::WARN),
            ("Needs your approval", glyph::WARN),
            ("Failed", glyph::ERR),
        ] {
            assert_eq!(row_status(tag, Some(mark)), RowStatus::Pill, "{tag}");
            assert_eq!(row_status_width(tag, Some(mark), dpi), paint::pill_width(tag, Some(mark), dpi), "{tag}");
        }
        assert_eq!(row_status("Sync off", None), RowStatus::Pill);

        let at = [0, 0, 500, 42];
        let parts = row_parts(at, paint::measure("alpha", Font::Body, 0, dpi).0, 16, &[RowCmd::Open, RowCmd::Preview]);
        assert_eq!(parts.pill[2], 16);
        assert!(client_rect(at, parts.icons.last().unwrap().1, dpi).right <= client_rect(at, parts.pill, dpi).left);
    }

    #[test]
    fn a_check_dot_row_says_its_tag_in_the_tip_and_a_label_row_does_not_repeat_it() {
        let tip = |text: &str, status| RowText::parse(text).tip(status);
        let facts = "alpha\nUp to date\nVersion 1a2b3c4 · 3 files, 12 KB\n";
        assert_eq!(tip(facts, RowStatus::Check), "Up to date\nVersion 1a2b3c4 · 3 files, 12 KB");
        assert_eq!(tip(facts, RowStatus::Pill), "Version 1a2b3c4 · 3 files, 12 KB", "a label is on the row already");
        let installed = "alpha\nInstalled\n\nInstalled";
        assert_eq!(tip(installed, RowStatus::Check), "Installed", "the sentence is the tag: nothing is said twice");
        let plugin = "alpha\nInstalled\nVersion 2\nInstalled in Copilot from this source.";
        assert_eq!(tip(plugin, RowStatus::Check), "Installed\nInstalled in Copilot from this source.\nVersion 2");
        assert_eq!(tip("alpha\nUp to date", RowStatus::Check), "Up to date");
        assert_eq!(tip("alpha\n\nVersion 2", RowStatus::Check), "Version 2", "no tag, nothing to lead with");
    }

    #[test]
    fn the_band_button_has_the_bands_own_colours_and_focus_ring() {
        let sync = Look::Button { kind: Kind::BandSync, glyph: Some(glyph::SYNC) };
        assert_eq!(focus_ink(&sync, true), Role::OnAccent, "the ring contrasts with the accent, not just with the page");
        assert_eq!(Kind::BandSync.colors(false, Role::Hover), Kind::Standard.colors(false, Role::Hover));
        let band = Look::Button { kind: Kind::BandAccent, glyph: None };
        assert_eq!(Kind::BandAccent.colors(true, Role::None), (Role::BandButton, Role::BandButtonEdge, Role::BandButtonText));
        assert_eq!(focus_ink(&band, true), Role::BandButtonText);
        assert_eq!(Kind::BandAccent.colors(false, Role::None), Kind::Standard.colors(false, Role::None), "disabled, it is a plain button");
        assert_eq!(focus_ink(&band, false), Role::Text);
        assert_eq!(Kind::Accent.colors(true, Role::None), (Role::Accent, Role::None, Role::OnAccent));
        assert_eq!(focus_ink(&Look::Button { kind: Kind::Accent, glyph: None }, true), Role::Text);
    }

    #[test]
    fn a_list_entry_centres_its_mark_whatever_its_height_and_dpi() {
        let paper = 0xFF00FF;
        for dpi in [96, 144, 192] {
            let s = |v| scale(v, dpi);
            for h in [36, 56] {
                let (w, mark_x) = (200, 20);
                assert!(paint::begin(dpi, s(w), s(h), 0, 0));
                paint::fill_argb([0, 0, w, h], 0, 0xFF00_0000 | paper, 0);
                draw_source([0, 0, w, h], &Mark::Dot(Tone::Err), false, Role::None, &[]);
                let pixels = paint::pixels();
                let drawn: Vec<i32> = (0..s(h)).filter(|&y| (s(mark_x)..s(mark_x + 16)).any(|x| pixels[(y * s(w) + x) as usize] != paper)).collect();
                paint::release();
                let (first, last) = (*drawn.first().expect("a mark"), *drawn.last().unwrap());
                assert!(first.abs_diff(s(h) - 1 - last) <= 1, "{first} px above and {} below, in {h} DIPs at {dpi} DPI", s(h) - 1 - last);
            }
        }
    }

    #[test]
    fn row_icons_follow_the_measured_name_and_overflow_before_the_badge() {
        let commands = [RowCmd::Preview, RowCmd::Open, RowCmd::CopyPath, RowCmd::CopyLink, RowCmd::OnGitHub];
        for dpi in [96, 120, 144, 192] {
            for name in ["a", "a long skill name".repeat(12).as_str()] {
                let nw = paint::measure(name, Font::Body, 0, dpi).0;
                for w in [214, 294, 850] {
                    let at = [3, 5, w, 42];
                    let parts = row_parts(at, nw, 102, &commands);
                    let (first, zone) = parts.icons[0];
                    assert_eq!(zone[0], parts.name[0] + parts.name[2] + 4);
                    assert!(parts.name[2] <= nw);
                    if name == "a" {
                        assert_eq!(parts.name[2], nw);
                    }
                    let last = parts.icons.last().unwrap();
                    assert!(client_rect(at, last.1, dpi).right <= client_rect(at, parts.pill, dpi).left);
                    assert_eq!(last.0 == RowTarget::More, parts.icons.len() < commands.len());
                    if parts.icons.len() > 1 {
                        assert_eq!(first, RowTarget::Cmd(RowCmd::Open));
                    }
                    if w == 850 {
                        assert_eq!(parts.icons.len(), commands.len());
                    } else if w == 294 && name != "a" {
                        assert_eq!(parts.icons.iter().map(|(target, _)| *target).collect::<Vec<_>>(), [RowTarget::Cmd(RowCmd::Open), RowTarget::More]);
                        assert!(parts.name[2] >= 24 && parts.name[2] < nw);
                        assert_eq!(parts.pill[2], 102);
                    } else if w == 214 {
                        assert_eq!(last.0, RowTarget::More);
                    }
                }
            }
        }
    }

    #[test]
    fn a_section_header_cuts_its_title_before_its_warning_or_its_marks() {
        let title_w = 200;
        for w in [600, 300, 200, 158, 120] {
            for n in [0, 4] {
                for warn in [false, true] {
                    let at = [10, 20, w, 28];
                    let p = section_parts(at, title_w, warn, n, 0);
                    let (right, case) = (10 + w, format!("{w} wide, {n} marks, warning {warn}"));
                    assert_eq!((p.chevron[0], p.icon[0], p.title[0]), (14, 38, 62), "{case}");
                    let marks_left = right - if n > 0 { 12 } else { 0 } - 22 * n as i32;
                    let expected: Vec<Rect> = (0..n as i32).map(|i| [marks_left + 22 * i, 20, 22, 28]).collect();
                    assert_eq!(p.marks, expected, "{case}: the marks are 22 wide, 12 inside the right edge, where a switch or a list ends");
                    let title_end = p.title[0] + p.title[2];
                    assert!(p.title[2] >= 0 && (p.title[2] == 0 || title_end <= marks_left - 8), "{case}: the title {:?} runs into the marks", p.title);
                    let room = marks_left - 8 - 62;
                    if !warn {
                        assert_eq!(p.warn, None, "{case}");
                        assert_eq!(p.title[2], room.max(0), "{case}: without a warning the title takes all the room");
                        continue;
                    }
                    if room < 22 {
                        assert_eq!(p.warn, None, "{case}: a warning that cannot fit is left out");
                        assert_eq!(p.title[2], room.max(0), "{case}: the title takes back the room of a warning left out");
                        continue;
                    }
                    let mark = p.warn.unwrap_or_else(|| panic!("{case}: no warning"));
                    assert_eq!(mark, [title_end + 6, 20, 16, 28], "{case}: the warning follows the title");
                    assert!(mark[0] + mark[2] <= marks_left - 8, "{case}: the warning {mark:?} runs into the marks");
                    assert!(mark[0] + mark[2] <= right, "{case}: the warning {mark:?} is outside the header");
                    if room - 22 >= title_w + 2 {
                        assert_eq!(p.title[2], title_w + 2, "{case}: a title that fits is whole");
                    } else {
                        assert_eq!(p.title[2], room - 22, "{case}: the title is cut first");
                    }
                }
            }
        }
        let wide = section_parts([0, 0, 600, 28], title_w, true, 4, 0);
        assert_eq!((wide.title[2], wide.warn.map(|r| r[0])), (202, Some(260)));
        let narrow = section_parts([0, 0, 200, 28], title_w, true, 4, 0);
        assert_eq!((narrow.title[2], narrow.warn), (18, Some([76, 0, 16, 28])), "cut to 200 - 52 - 8 - 12 - 88 - 22");
    }

    thread_local! {
        static COMMANDS: RefCell<Vec<(i32, u32)>> = const { RefCell::new(Vec::new()) };
        static SPLIT_INPUT: RefCell<Vec<(u32, WPARAM, LPARAM)>> = const { RefCell::new(Vec::new()) };
    }

    unsafe extern "system" fn record(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        if msg == WM_COMMAND {
            COMMANDS.with(|c| c.borrow_mut().push(((wp & 0xFFFF) as i32, ((wp >> 16) & 0xFFFF) as u32)));
            return 0;
        }
        if matches!(msg, WM_SPLIT_DRAG | WM_SPLIT_KEY) {
            SPLIT_INPUT.with(|c| c.borrow_mut().push((msg, wp, lp)));
            return 0;
        }
        unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
    }

    pub(in crate::win::ui) fn test_panel() -> (HWND, HWND) {
        register();
        assert!(register_class("TinySkillSyncTestTop", Some(record), null_mut()));
        let top = unsafe {
            CreateWindowExW(
                0,
                wide("TinySkillSyncTestTop").as_ptr(),
                null(),
                WS_OVERLAPPEDWINDOW,
                0,
                0,
                800,
                600,
                null_mut(),
                null_mut(),
                GetModuleHandleW(null()),
                null(),
            )
        };
        assert!(!top.is_null());
        let panel = panel(top, 1, Role::Bg);
        unsafe { SetWindowPos(panel, null_mut(), 0, 0, 600, 500, SWP_NOZORDER | SWP_NOACTIVATE) };
        (top, panel)
    }

    #[test]
    fn destination_row_is_a_tab_stop_with_hover_focus_and_keyboard_activation() {
        let (top, panel) = test_panel();
        let at = [0, 0, 500, 52];
        let n = page::destinations::destination_row_id(0).unwrap();
        let text = "Team library (Custom)\nSkills\nOff by default";
        let make = |id: &str| Surface {
            items: vec![Item {
                id: n,
                at,
                text: text.into(),
                look: Look::DestinationRow { destination_id: id.into(), custom: true, overridden: true, problem: false },
                enabled: true,
            }],
            row_bands: vec![RowBand { at, round: (5, 5) }],
            height: 52,
            ..Surface::default()
        };
        set(panel, make("one"));
        let row = child(panel, n);
        assert_eq!(text_of(row), text);
        assert_eq!(first_tab_stop(panel), Some(row));
        theme::with_test_theme(false, || {
            let points = [(1, 26), (8, 26)];
            let normal = printed_colors(row, &points);
            assert_eq!(normal[0], theme::colorref(theme::color(Role::Accent)), "override bar");
            unsafe { SendMessageW(row, WM_MOUSEMOVE, 0, 26 << 16 | 8) };
            assert_ne!(printed_colors(row, &points)[1], normal[1], "hover tints the row");
            unsafe { SetFocus(row) };
            assert!(focus_shown(row));
            assert_eq!(printed_colors(row, &[(0, 26)]), [theme::colorref(theme::color(Role::Text))], "focus ring");
        });
        COMMANDS.with(|c| c.borrow_mut().clear());
        for key in [VK_RETURN, VK_SPACE] {
            unsafe { SendMessageW(row, WM_KEYDOWN, usize::from(key), 0) };
        }
        COMMANDS.with(|c| assert_eq!(c.take(), [(n, BN_CLICKED), (n, BN_CLICKED)]));
        unsafe { SendMessageW(row, WM_LBUTTONDOWN, 1, 0) };
        set(panel, make("two"));
        assert_eq!(child(panel, n), row, "the row window was reused");
        unsafe { SendMessageW(row, WM_LBUTTONUP, 0, 0) };
        COMMANDS.with(|c| assert!(c.take().is_empty(), "do not transfer a press to another destination"));
        unsafe { DestroyWindow(top) };
    }

    #[test]
    fn the_copy_chooser_does_not_identify_copies_by_their_labels() {
        let (top, panel) = test_panel();
        let choices = ["one", "two"].map(|id| CopyChoice {
            label: "Team copy".into(),
            destination_id: id.into(),
            lane: format!("lane-{id}"),
            witness: id.to_string().into(),
        });
        let n = page::skill_id(0, page::id::COPY_PART);
        let text = "Copy to repair\nTeam copy";
        for selected in 0..2 {
            set(
                panel,
                Surface {
                    items: vec![Item {
                        id: n,
                        at: [0, 0, 180, 32],
                        text: text.into(),
                        enabled: true,
                        look: Look::CopyCombo { row_key: "row".into(), choices: choices.to_vec(), selected },
                    }],
                    height: 32,
                    ..Surface::default()
                },
            );
            let combo = child(panel, n);
            assert_eq!(text_of(combo), text);
            assert_eq!(selected_copy(combo).as_ref(), choices.get(selected));
        }
        unsafe { DestroyWindow(top) };
    }

    #[test]
    fn wizard_dim_radios_do_not_take_focus_or_clicks_in_either_theme() {
        use crate::signin::{Opened, Way};
        use page::{Question, WizardPage, WizardRadio, wizard_id as w};

        let (top, panel) = test_panel();
        let q = Question { heading: "Sign in to GitHub".into(), ..Question::default() };
        for dark in [false, true] {
            theme::with_test_theme(dark, || {
                let radio = |title: &str, enabled| WizardRadio { title: title.into(), caption: "A caption under the title.".into(), enabled };
                let p = WizardPage::Ways {
                    opened: Opened::ByButton,
                    rows: [
                        radio("Sign in with the GitHub CLI", false),
                        radio("Sign in through Git", false),
                        radio("Use the token in MY_PAT", true),
                        radio("Paste a token", true),
                    ],
                    selected: Some(Way::Paste),
                    check_again_enabled: true,
                    next_enabled: true,
                    alternate_env_link: false,
                    status: None,
                };
                set(panel, q.wizard(&p, &page::tests::fit));
                let (off, available, selected) = (child(panel, w::WAY_GH), child(panel, w::WAY_ENV), child(panel, w::WAY_PASTE));
                assert!(!off.is_null() && !available.is_null() && !selected.is_null());
                assert_eq!(printed_colors(off, &[(16, 16)]), [theme::colorref(theme::color(Role::Bg))]);
                assert_eq!(printed_colors(available, &[(16, 16)]), [theme::colorref(theme::color(Role::Ctl))]);
                assert_eq!(
                    printed_colors(selected, &[(16, 16), (16, 9)]),
                    [theme::colorref(theme::color(Role::OnAccent)), theme::colorref(theme::color(Role::Accent))]
                );

                COMMANDS.with(|c| c.borrow_mut().clear());
                unsafe {
                    assert_eq!(IsWindowEnabled(off), 0);
                    assert_eq!(IsWindowEnabled(available), 1);
                    SetFocus(available);
                    assert_eq!(GetFocus(), available);
                    SetFocus(off);
                    assert_eq!(GetFocus(), available, "a dim row cannot take keyboard focus");
                    SendMessageW(off, BM_SETCHECK, 1, 0);
                    SendMessageW(off, BM_CLICK, 0, 0);
                    assert_eq!(SendMessageW(off, BM_GETCHECK, 0, 0), 0);
                    assert_eq!(SendMessageW(available, BM_GETCHECK, 0, 0), 0, "available but not preselected");
                    SendMessageW(available, BM_CLICK, 0, 0);
                    assert_eq!(SendMessageW(available, BM_GETCHECK, 0, 0), 1);
                }
                COMMANDS.with(|c| assert_eq!(&*c.borrow(), &[(w::WAY_ENV, BN_CLICKED)]));
            });
        }
        unsafe { DestroyWindow(top) };
    }

    pub(in crate::win::ui) fn printed_colors(child: HWND, points: &[(i32, i32)]) -> Vec<u32> {
        use windows_sys::Win32::Graphics::Gdi::{CreateBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetPixel, SelectObject};

        let dpi = dpi_of(child);
        let mut r = RECT::default();
        unsafe {
            assert_ne!(GetClientRect(child, &mut r), 0);
            let dc = CreateCompatibleDC(null_mut());
            let bitmap = CreateBitmap(r.right, r.bottom, 1, 32, null());
            let old = SelectObject(dc, bitmap);
            SendMessageW(child, WM_PRINTCLIENT, dc as _, 0);
            let colors = points.iter().map(|&(x, y)| GetPixel(dc, scale(x, dpi), scale(y, dpi))).collect();
            SelectObject(dc, old);
            DeleteObject(bitmap);
            DeleteDC(dc);
            colors
        }
    }

    #[test]
    fn wizard_code_is_read_only_and_native_edits_preserve_user_input_on_refresh() {
        use page::{Question, WizardDetails, WizardField, WizardPage, WizardStatus, wizard_id as w};
        use windows_sys::Win32::UI::Controls::EM_GETPASSWORDCHAR;
        use windows_sys::Win32::UI::WindowsAndMessaging::{GWL_STYLE, GetWindowTextLengthW};

        let (top, panel) = test_panel();
        for dark in [false, true] {
            theme::with_test_theme(dark, || {
                let mut q = Question { heading: "Use an environment variable".into(), ..Question::default() };
                let draw = |q: &Question, d| set(panel, q.wizard(&WizardPage::Details(d), &page::tests::fit));
                let name_page = |status| WizardDetails {
                    field: Some(WizardField::Name { initial: "GITHUB_TOKEN".into() }),
                    edit_enabled: true,
                    status,
                    ..WizardDetails::default()
                };
                draw(&q, name_page(None));
                let name = child(panel, w::NAME);
                assert_eq!(text_of(name), "GITHUB_TOKEN");
                unsafe {
                    assert_eq!(SendMessageW(name, EM_GETPASSWORDCHAR, 0, 0), 0);
                    SetWindowTextW(name, wide("MY_PAT").as_ptr());
                    SetFocus(name);
                }
                q.focused = true;
                draw(&q, name_page(Some(WizardStatus::Plain("Nothing in MY_PAT on this PC.".into()))));
                assert_eq!(child(panel, w::NAME), name);
                assert_eq!(unsafe { GetFocus() }, name);
                assert_eq!(text_of(name), "MY_PAT");

                q.heading = "Paste a token".into();
                let token_page = |status, edit_enabled| WizardDetails { field: Some(WizardField::Token), status, edit_enabled, ..WizardDetails::default() };
                draw(&q, token_page(None, true));
                let password = child(panel, w::TOKEN);
                assert!(child(panel, w::NAME).is_null());
                unsafe {
                    assert_ne!(SendMessageW(password, EM_GETPASSWORDCHAR, 0, 0), 0);
                    assert_eq!(GetWindowTextLengthW(password), 0);
                    SetWindowTextW(password, wide("example input").as_ptr());
                    SetFocus(password);
                }
                draw(&q, token_page(Some(WizardStatus::Waiting("Checking the token with GitHub…".into())), false));
                assert_eq!(unsafe { IsWindowEnabled(password) }, 0);
                assert_eq!(unsafe { GetFocus() }, child(panel, w::BACK));
                draw(&q, token_page(Some(WizardStatus::Err("GitHub did not accept that token.".into())), true));
                assert_eq!(child(panel, w::TOKEN), password);
                assert_eq!(unsafe { IsWindowEnabled(password) }, 1);
                assert_eq!(unsafe { GetWindowTextLengthW(password) }, 13, "refresh must not replace the field's contents");

                q.heading = "Sign in with the GitHub CLI".into();
                draw(&q, WizardDetails { code: Some("A1B2-C3D4".into()), ..WizardDetails::default() });
                let code = child(panel, w::CODE);
                assert!(child(panel, w::TOKEN).is_null());
                assert_eq!(unsafe { GetWindowLongPtrW(code, GWL_STYLE) } & WS_TABSTOP as isize, 0);
                assert_eq!(printed_colors(code, &[(6, 6)]), [theme::colorref(theme::color(Role::Ctl))]);
                draw(&q, token_page(None, true));
                assert_eq!(unsafe { GetWindowTextLengthW(child(panel, w::TOKEN)) }, 0, "a fresh password field is blank");
            });
        }
        unsafe { DestroyWindow(top) };
    }

    #[test]
    fn a_splitter_prints_its_full_line_even_offscreen() {
        use windows_sys::Win32::Graphics::Gdi::{CreateBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetPixel, SelectObject};
        let (top, panel) = test_panel();
        set(panel, page::splitter(12, 64));
        let splitter = child(panel, page::id::SPLITTER);
        let dpi = dpi_of(splitter);
        let (w, h) = (scale(12, dpi), scale(64, dpi));
        unsafe {
            let dc = CreateCompatibleDC(null_mut());
            let bitmap = CreateBitmap(w, h, 1, 32, null());
            let old = SelectObject(dc, bitmap);
            SendMessageW(splitter, WM_PRINTCLIENT, dc as _, 0);
            let drawn = (0..h).all(|y| GetPixel(dc, scale(5, dpi), y) != GetPixel(dc, 0, y));
            SelectObject(dc, old);
            DeleteObject(bitmap);
            DeleteDC(dc);
            DestroyWindow(top);
            assert!(drawn, "all rows of the offscreen fixture control must show the centre line");
        }
    }

    #[test]
    fn a_part_of_a_lit_area_takes_only_the_corners_it_reaches() {
        let band = RowBand { at: [10, 100, 300, 80], round: (5, 5) };
        assert_eq!(band.corners_of([10, 100, 300, 80]), (5, 5), "all of it");
        assert_eq!(band.corners_of([10, 100, 300, 44]), (5, 0), "the head of a row with details below it");
        assert_eq!(band.corners_of([10, 136, 300, 44]), (0, 5), "the foot");
        assert_eq!(band.corners_of([10, 120, 300, 40]), (0, 0), "the middle");
    }

    #[test]
    fn whole_row_hover_covers_the_edges_and_expanded_actions_but_not_the_next_row() {
        let (top, panel) = test_panel();
        set(panel, page::tests::hover_fixture());
        scroll_to(panel, i32::MAX);
        let row = child(panel, page::skill_id(0, 0));
        let action = child(panel, page::skill_id(0, 4));
        let next = child(panel, page::skill_id(1, 0));
        let dpi = dpi_of(panel);
        let bounds = |hwnd| pixels(ctl_of(hwnd).unwrap().borrow().at, scroll_offset(panel), dpi);
        let (x, _, w, h) = bounds(row);
        let (_, ny, _, _) = bounds(next);
        // The line between two rows belongs to neither.
        let next_top = ctl_of(next).unwrap().borrow().at[1];
        let line = scale(next_top, dpi) - scale(next_top - 1, dpi);
        let pixel = |hwnd, px, py| {
            assert!(paint::begin(dpi, 1, 1, px, py));
            if hwnd == panel {
                draw_panel(panel)
            } else {
                draw_ctl(hwnd)
            }
            paint::pixels()[0]
        };
        let sample = || {
            [
                pixel(row, 0, h / 2),
                pixel(row, w - 1, h / 2),
                pixel(row, w / 2, 0),
                pixel(panel, x + w / 2, ny - line - 1),
                pixel(next, 0, h / 2),
                pixel(panel, x + w / 2, ny - 1),
            ]
        };
        let rest = sample();
        let move_to = |hwnd, px, py| unsafe { SendMessageW(hwnd, WM_MOUSEMOVE, 0, ((py << 16) | px) as LPARAM) };
        let leave = |hwnd| unsafe { SendMessageW(hwnd, WM_MOUSELEAVE, 0, 0) };
        move_to(row, 1, h / 2);
        let over = sample();
        for i in 0..4 {
            assert_ne!(over[i], rest[i], "unlit row edge or expanded area at sample {i}");
        }
        assert_eq!(over[4], rest[4], "neighbour stays at rest");
        assert_eq!(over[5], rest[5], "the line between two rows stays a line");
        move_to(action, 2, 2);
        leave(row);
        assert_eq!(sample(), over, "the action belongs to the same highlighted row");
        move_to(panel, x + w / 2, ny - line - 2);
        leave(action);
        assert_eq!(sample(), over, "the bottom padding belongs to the row too");
        leave(panel);
        assert_eq!(sample(), rest);
        // The lit area is as round as the card where it meets the card's corners: the top of the first row and the
        // bottom of the last stay clear of them and are lit right up to them, as a lit row and as a pressed one.
        let (_, _, nw, nh) = bounds(next);
        let corners =
            || [pixel(row, 0, 0), pixel(row, w - 1, 0), pixel(row, 4, 4), pixel(next, 0, nh - 1), pixel(next, nw - 1, nh - 1), pixel(next, 4, nh - 5)];
        let rest = corners();
        for (hwnd, from, at, name) in [(row, 0, h / 2, "first"), (next, 3, nh / 2, "last")] {
            let lp = ((at << 16) | 1) as LPARAM;
            for pressed in [false, true] {
                move_to(hwnd, 1, at);
                if pressed {
                    unsafe { SendMessageW(hwnd, WM_LBUTTONDOWN, 1, lp) };
                }
                let over = corners();
                assert_eq!(over[from..from + 2], rest[from..from + 2], "the {name} row stays inside the card's corners (pressed: {pressed})");
                assert_ne!(over[from + 2], rest[from + 2], "and is lit up to them (pressed: {pressed})");
                if pressed {
                    unsafe { SendMessageW(hwnd, WM_LBUTTONUP, 0, lp) };
                }
                leave(hwnd);
            }
        }
        unsafe { DestroyWindow(top) };
        paint::release();
    }

    #[test]
    fn splitter_ignores_hover_and_commits_on_release_or_capture_loss() {
        use windows_sys::Win32::UI::WindowsAndMessaging::GWL_STYLE;

        let (top, panel) = test_panel();
        let dpi = dpi_of(panel);
        unsafe { SetWindowPos(panel, null_mut(), 240, 66, scale(12, dpi), scale(100, dpi), SWP_NOZORDER | SWP_NOACTIVATE) };
        set(panel, page::splitter(12, 100));
        let splitter = child(panel, page::id::SPLITTER);
        assert_eq!(text_of(splitter), "Resize list");
        assert_ne!(unsafe { GetWindowLongPtrW(splitter, GWL_STYLE) } & WS_TABSTOP as isize, 0);
        unsafe {
            SendMessageW(splitter, WM_MOUSEMOVE, 0, 4);
            SendMessageW(splitter, WM_MOUSELEAVE, 0, 0);
        }
        assert!(SPLIT_INPUT.with(|c| c.take()).is_empty());

        for lose_capture in [false, true] {
            unsafe { SendMessageW(splitter, WM_LBUTTONDOWN, MK_LBUTTON, 4) };
            assert_eq!(unsafe { GetCapture() }, splitter);
            unsafe { SendMessageW(splitter, WM_MOUSEMOVE, MK_LBUTTON, 28) };
            assert_eq!(SPLIT_INPUT.with(|c| c.take()), [(WM_SPLIT_DRAG, 0, 264)]);
            set(panel, page::splitter(12, 90));
            assert_eq!(child(panel, page::id::SPLITTER), splitter, "layout changes must not destroy the grip mid-drag");
            if lose_capture {
                unsafe { SetCapture(panel) };
            } else {
                unsafe { SendMessageW(splitter, WM_LBUTTONUP, 0, 28) };
            }
            let events = SPLIT_INPUT.with(|c| c.take());
            let expected: &[_] = if lose_capture { &[(WM_SPLIT_DRAG, 1, 0)] } else { &[(WM_SPLIT_DRAG, 0, 264), (WM_SPLIT_DRAG, 1, 0)] };
            assert_eq!(events, expected);
        }
        unsafe {
            ReleaseCapture();
            DestroyWindow(top);
        }
    }

    #[test]
    fn sync_now_does_not_transfer_a_mouse_press_to_a_replacement_source() {
        let (top, panel) = test_panel();
        for (replacement, expected) in [("A", 1), ("B", 0)] {
            set(panel, page::tests::sync_button_page("A"));
            let check = child(panel, page::id::SYNC_SOURCE);
            unsafe { SendMessageW(check, WM_LBUTTONDOWN, 1, 0) };
            set(panel, page::tests::sync_button_page(replacement));
            assert_eq!(child(panel, page::id::SYNC_SOURCE), check);
            unsafe { SendMessageW(check, WM_LBUTTONUP, 0, 0) };
            assert_eq!(COMMANDS.with(|c| c.take()).len(), expected, "press on A, release on {replacement}");
        }
        unsafe { DestroyWindow(top) };
    }

    #[test]
    fn a_skill_card_button_press_does_not_transfer_to_an_identically_labelled_replacement() {
        let (top, panel) = test_panel();
        let card = |skill: &str, part, label: &str| Surface {
            items: vec![
                Item {
                    id: page::skill_id(0, 0),
                    at: [0, 0, 500, 40],
                    text: skill.into(),
                    look: Look::Row { tone: Tone::Ok, glyph: None, commands: vec![], disclosure: Some(true), copy: None },
                    enabled: true,
                },
                Item {
                    id: page::skill_id(0, part),
                    at: [0, 40, 120, 40],
                    text: label.into(),
                    look: Look::Button { kind: Kind::Standard, glyph: None },
                    enabled: true,
                },
            ],
            height: 80,
            ..Surface::default()
        };
        for (part, label) in [(2, "Show changes"), (4, "Keep my version")] {
            set(panel, card("alpha", part, label));
            let id = page::skill_id(0, part);
            let button = child(panel, id);
            unsafe { SendMessageW(button, WM_LBUTTONDOWN, 1, 0) };
            set(panel, card("bravo", part, label));
            assert_eq!(child(panel, id), button);
            unsafe { SendMessageW(button, WM_LBUTTONUP, 0, 0) };
            assert!(COMMANDS.with(|c| c.take()).is_empty(), "{label} dispatched to replacement skill");
            unsafe {
                SendMessageW(button, WM_LBUTTONDOWN, 1, 0);
                SendMessageW(button, WM_LBUTTONUP, 0, 0);
            }
            assert_eq!(COMMANDS.with(|c| c.take()).len(), 1, "fresh {label} press should work");
        }
        unsafe { DestroyWindow(top) };
    }

    #[test]
    fn row_details_cover_body_and_badge_without_shadowing_icon_tips() {
        use windows_sys::Win32::UI::Controls::{TTHITTESTINFOW, TTM_GETTEXTW, TTM_GETTOOLCOUNT, TTM_HITTESTW};

        let (top, panel) = test_panel();
        let at = [8, 5, 510, 48];
        let page = |text: &str, commands| Surface {
            items: vec![Item {
                id: FIRST,
                at,
                text: text.into(),
                look: Look::Row { tone: Tone::Ok, glyph: None, commands, disclosure: None, copy: None },
                enabled: true,
            }],
            height: 60,
            ..Surface::default()
        };
        let details = "alpha\nReady\nYesterday\nFirst line\nSecond line";
        set(panel, page(details, vec![]));
        let row = child(panel, FIRST);
        let tip_at = |x, y| {
            let pt = POINT { x, y };
            unsafe { SendMessageW(row, WM_MOUSEMOVE, 0, ((y << 16) | x) as LPARAM) };
            let tip = panel_of(panel).unwrap().borrow().row_tip;
            assert!(!tip.is_null());
            let mut hit = TTHITTESTINFOW { hwnd: row, pt, ti: tool_info(row, 0) };
            assert_ne!(unsafe { SendMessageW(tip, TTM_HITTESTW, 0, (&raw mut hit) as isize) }, 0, "missing tooltip at {x},{y}");
            let mut buf = [0u16; 128];
            hit.ti.lpszText = buf.as_mut_ptr();
            unsafe { SendMessageW(tip, TTM_GETTEXTW, buf.len(), (&raw mut hit.ti) as isize) };
            String::from_utf16_lossy(&buf[..buf.iter().position(|&n| n == 0).unwrap()])
        };
        let body = "First line\nSecond line\nYesterday";
        let dpi = dpi_of(row);
        let bounds = client_rect(at, at, dpi);
        assert_eq!(tip_at(bounds.right - 1, bounds.bottom - 1), body);

        set(panel, page(details, vec![RowCmd::Preview]));
        let tip = panel_of(panel).unwrap().borrow().row_tip;
        assert_eq!(unsafe { SendMessageW(tip, TTM_GETTOOLCOUNT, 0, 0) }, 0);
        let parts = row_parts(at, paint::measure("alpha", Font::Body, 0, dpi).0, paint::pill_width("Ready", None, dpi), &[RowCmd::Preview]);
        let icon = client_rect(at, parts.icons[0].1, dpi);
        let badge = client_rect(at, parts.pill, dpi);
        assert_eq!(ctl_of(row).unwrap().borrow().row(row, dpi).unwrap().pill, parts.pill);
        for (x, y) in [(0, 0), (icon.left, icon.top - 1), (icon.right - 1, icon.bottom), (badge.left, badge.top)] {
            assert_eq!(tip_at(x, y), body);
        }
        assert_eq!(tip_at(icon.left, icon.top), "Preview");
        for (text, expected) in [("alpha\nReady\n\nDetails", "Details"), ("alpha\nReady\nYesterday\n", "Yesterday"), ("alpha\nReady", "Ready")] {
            set(panel, page(text, vec![]));
            assert_eq!(tip_at(1, 1), expected);
        }
        unsafe { DestroyWindow(top) };
    }

    #[test]
    fn issue8_a_source_entry_shows_its_whole_name_as_a_tooltip() {
        use windows_sys::Win32::UI::Controls::{TTHITTESTINFOW, TTM_GETTEXTW, TTM_GETTOOLCOUNT, TTM_HITTESTW};

        let (top, panel) = test_panel();
        let at = [8, 5, 232, 86];
        let page = |text: &str| Surface {
            items: vec![Item {
                id: FIRST,
                at,
                text: text.into(),
                look: Look::Source { mark: Mark::Dot(Tone::Ok), selected: false, parts: vec![] },
                enabled: true,
            }],
            height: 100,
            ..Surface::default()
        };
        let first = "o/a-repository-with-a-long-name, main, a/long/folder. Skills 3, Instructions: Sync off. Up to date";
        set(panel, page(first));
        let entry = child(panel, FIRST);
        let dpi = dpi_of(entry);
        let tip_at = |x: i32, y: i32| {
            unsafe { SendMessageW(entry, WM_MOUSEMOVE, 0, ((y << 16) | x) as LPARAM) };
            let tip = panel_of(panel).unwrap().borrow().row_tip;
            assert!(!tip.is_null(), "no tooltip for a source entry");
            let mut hit = TTHITTESTINFOW { hwnd: entry, pt: POINT { x, y }, ti: tool_info(entry, 0) };
            assert_ne!(unsafe { SendMessageW(tip, TTM_HITTESTW, 0, (&raw mut hit) as isize) }, 0, "missing tooltip at {x},{y}");
            let mut buf = [0u16; 256];
            hit.ti.lpszText = buf.as_mut_ptr();
            unsafe { SendMessageW(tip, TTM_GETTEXTW, buf.len(), (&raw mut hit.ti) as isize) };
            String::from_utf16_lossy(&buf[..buf.iter().position(|&n| n == 0).unwrap()])
        };
        let bounds = client_rect(at, at, dpi);
        for (x, y) in [(0, 0), (bounds.right / 2, bounds.bottom / 2), (bounds.right - 1, bounds.bottom - 1)] {
            assert_eq!(tip_at(x, y), first);
        }
        unsafe { SendMessageW(entry, WM_MOUSELEAVE, 0, 0) };
        let tip = panel_of(panel).unwrap().borrow().row_tip;
        assert_eq!(unsafe { SendMessageW(tip, TTM_GETTOOLCOUNT, 0, 0) }, 0, "leaving the entry removes its tooltip");

        let second = "o/a-repository-with-a-long-name, main, a/long/folder. Skills 3. Needs attention";
        set(panel, page(second));
        assert_eq!(child(panel, FIRST), entry);
        assert_eq!(tip_at(1, 1), second, "the tooltip follows the entry's new text");
        unsafe { DestroyWindow(top) };
    }

    #[test]
    fn row_input_distinguishes_icons_disclosure_and_keyboard_and_cancels_on_rebind() {
        let (top, panel) = test_panel();
        let at = [0, 0, 560, 42];
        let page = |disclosure| Surface {
            items: vec![Item {
                id: FIRST,
                at,
                text: "alpha\nUp to date".to_string(),
                look: Look::Row { tone: Tone::Ok, glyph: Some(glyph::OK), commands: vec![RowCmd::Open, RowCmd::Preview], disclosure, copy: None },
                enabled: true,
            }],
            height: 42,
            ..Surface::default()
        };
        set(panel, page(None));
        let row = child(panel, FIRST);
        let dpi = dpi_of(row);
        let parts = row_parts(
            at,
            paint::measure("alpha", Font::Body, 0, dpi).0,
            row_status_width("Up to date", Some(glyph::OK), dpi),
            &[RowCmd::Open, RowCmd::Preview],
        );
        let [zx, zy, zw, zh] = parts.icons[0].1;
        let point = |x: i32, y: i32| ((scale(y, dpi) << 16) | (scale(x, dpi) & 0xFFFF)) as LPARAM;
        let (on_zone, on_name) = (point(zx + zw / 2, zy + zh / 2), point(60, 21));
        unsafe { SendMessageW(row, WM_MOUSEMOVE, 0, on_zone) };
        let tip = panel_of(panel).unwrap().borrow().row_tip;
        assert!(!tip.is_null());
        for (i, expected) in [(1, "Open this skill’s folder in File Explorer."), (2, "Preview")] {
            let mut info = tool_info(row, i);
            let mut buf = [0u16; 128];
            info.lpszText = buf.as_mut_ptr();
            unsafe { SendMessageW(tip, windows_sys::Win32::UI::Controls::TTM_GETTEXTW, buf.len(), (&raw mut info) as isize) };
            assert_eq!(String::from_utf16_lossy(&buf[..buf.iter().position(|&n| n == 0).unwrap()]), expected);
        }
        let click = |down: LPARAM, up: LPARAM| {
            COMMANDS.with(|c| c.borrow_mut().clear());
            unsafe {
                SendMessageW(row, WM_MOUSEMOVE, 0, down);
                SendMessageW(row, WM_LBUTTONDOWN, 1, down);
                SendMessageW(row, WM_MOUSEMOVE, 1, up);
                SendMessageW(row, WM_LBUTTONUP, 0, up);
            }
            COMMANDS.with(|c| c.borrow().clone())
        };

        let on_preview = point(zx + zw + zw / 2, zy + zh / 2);
        assert_eq!(click(on_zone, on_zone), [(FIRST, RowCmd::Open.code())]);
        assert_eq!(click(on_preview, on_preview), [(FIRST, RowCmd::Preview.code())]);
        assert_eq!(click(on_zone, on_preview), []);
        assert_eq!(click(on_name, on_name), []);
        assert_eq!(click(on_zone, on_name), [], "a press that leaves the button is no click");
        assert_eq!(click(on_name, on_zone), []);
        unsafe { SendMessageW(row, WM_KEYDOWN, VK_RETURN.into(), 0) };
        assert_eq!(COMMANDS.with(|c| c.take()), [(FIRST, ROW_MENU)]);
        set(panel, page(Some(false)));
        assert_eq!(click(on_name, on_name), [(FIRST, BN_CLICKED)]);
        assert_eq!(click(on_name, on_zone), []);
        unsafe { SendMessageW(row, WM_KEYDOWN, VK_APPS.into(), 0) };
        assert_eq!(COMMANDS.with(|c| c.take()), [(FIRST, ROW_MENU)]);
        unsafe { SendMessageW(row, WM_LBUTTONDOWN, 1, on_zone) };
        let mut rebound = page(Some(false));
        rebound.items[0].text = "bravo\nUp to date".into();
        set(panel, rebound);
        unsafe { SendMessageW(row, WM_LBUTTONUP, 0, on_zone) };
        assert!(COMMANDS.with(|c| c.take()).is_empty());
        let mut narrow = page(None);
        narrow.items[0].at[2] = 170;
        set(panel, narrow);
        let more = {
            let c = ctl_of(row).unwrap().borrow();
            let &(target, [x, y, w, h]) = c.row(row, dpi).unwrap().icons.last().unwrap();
            assert_eq!(target, RowTarget::More);
            point(x + w / 2, y + h / 2)
        };
        assert_eq!(click(more, more), [(FIRST, ROW_MENU)]);
        unsafe { DestroyWindow(top) };
    }

    #[test]
    fn a_combo_checks_the_current_entry_and_keeps_its_accessible_name_after_a_choice() {
        let items = ["Daily", "Every 7 days", "Every 30 days"].map(String::from);
        for purpose in ["App update check interval\n", ""] {
            let before = format!("{purpose}Every 30 days");
            let changed = choose_combo(&before, &items, |offered, checked| {
                assert_eq!(offered, ["Daily", "Every 7 days", "Every 30 days"]);
                assert_eq!(checked, Some(2));
                Some(1)
            })
            .unwrap();
            assert_eq!(changed, format!("{purpose}Every 7 days"));
            assert_eq!(combo_value(&changed), "Every 7 days", "what the button paints and dispatches");
            assert!(
                choose_combo(&changed, &items, |_, checked| {
                    assert_eq!(checked, Some(1));
                    None
                })
                .is_none()
            );
        }
    }
}
