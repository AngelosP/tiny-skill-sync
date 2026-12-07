//! A modal editor for custom destination folders. Only the returned form can be saved by its caller.

use std::cell::{Cell, RefCell};
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{HDC, RDW_ALLCHILDREN, RDW_ERASE, RDW_INVALIDATE, RedrawWindow};
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, GetFocus, IsWindowEnabled, SetFocus, VK_RETURN};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DefWindowProcW, DestroyWindow, GetDlgCtrlID, GetDlgItem, HC_ACTION, IsChild, IsWindow, MSG, PM_REMOVE, PostMessageW, SW_SHOWNORMAL,
    SWP_NOACTIVATE, SWP_NOZORDER, SetForegroundWindow, SetWindowPos, SetWindowsHookExW, ShowWindow, UnhookWindowsHookEx, WA_INACTIVE, WH_GETMESSAGE,
    WM_ACTIVATE, WM_CLOSE, WM_COMMAND, WM_CTLCOLOREDIT, WM_CTLCOLORSTATIC, WM_DESTROY, WM_DISPLAYCHANGE, WM_DPICHANGED, WM_ERASEBKGND, WM_KEYDOWN,
    WM_SETTINGCHANGE, WM_SIZE, WM_SYSCOLORCHANGE, WM_THEMECHANGED,
};

use super::control::{self, BN_CLICKED};
use super::destination_form::{Editor, id};
use super::dialogs::{self, EN_CHANGE, EN_KILLFOCUS, EN_SETFOCUS};
use super::paint::{self, Font};
use super::{shell, text_of, theme};
use crate::win::folder_pick;

pub(super) use super::destination_form::{Form, Mode, Outcome, Request};

const CLASS: &str = "TinySkillSyncDestinationDialog";

struct State {
    hwnd: HWND,
    panel: HWND,
    editor: Editor,
    saved: Option<Form>,
    quit_tray: Option<HWND>,
    focus: i32,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
    static DRAWING: Cell<bool> = const { Cell::new(false) };
}

fn state<R>(hwnd: HWND, f: impl FnOnce(&mut State) -> R) -> Option<R> {
    STATE.with(|slot| Some(f(slot.try_borrow_mut().ok()?.as_mut().filter(|s| s.hwnd == hwnd)?)))
}

/// A folder picker can keep this modal open after Cancel. Resume Quit once the modal has closed.
pub(super) fn defer_quit(hwnd: HWND, tray: HWND) -> bool {
    state(hwnd, |s| s.quit_tray = Some(tray)).is_some()
}

/// Run on the UI thread outside any window or shell state borrow. An already open modal is brought forward instead.
pub(super) fn run(owner: HWND, request: Request) -> Outcome {
    let active = dialogs::active();
    if !active.is_null() {
        unsafe { SetForegroundWindow(active) };
        return Outcome::Cancelled;
    }
    let editor = Editor::new(request);
    let dpi = dialogs::dpi_of(owner);
    let height = editor.surface(false, &|t, f, w| paint::measure(t, f, w, dpi)).height;
    let Some((hwnd, panel)) = dialogs::make_frame(owner, CLASS, Some(window_proc), height) else { return Outcome::Cancelled };
    let hook = unsafe { SetWindowsHookExW(WH_GETMESSAGE, Some(default_enter), null_mut(), GetCurrentThreadId()) };
    if hook.is_null() {
        unsafe { DestroyWindow(hwnd) };
        return Outcome::Cancelled;
    }
    STATE.with(|slot| *slot.borrow_mut() = Some(State { hwnd, panel, editor, saved: None, quit_tray: None, focus: id::NAME }));
    dialogs::set_active(hwnd);
    draw(hwnd);
    let name = control::child(panel, id::NAME);
    let disabled_owner = if name.is_null() {
        None
    } else {
        control::hide_cues(hwnd);
        let disabled = DisabledOwner::disable(owner);
        unsafe {
            ShowWindow(hwnd, SW_SHOWNORMAL);
            SetForegroundWindow(hwnd);
            SetFocus(name);
        }
        control::reveal(panel, name);
        shell::pump(Some(&|| state(hwnd, |s| s.saved.is_some() || s.editor.cancelled()).unwrap_or(true)));
        disabled
    };

    unsafe { UnhookWindowsHookEx(hook) };
    if let Some(owner) = &disabled_owner {
        owner.enable();
    }
    if unsafe { IsWindow(hwnd) } != 0 {
        unsafe { DestroyWindow(hwnd) };
    }
    dialogs::set_active(null_mut());
    dialogs::release_edit_brush();
    let state = STATE.with(|slot| slot.borrow_mut().take());
    if let Some(owner) = disabled_owner {
        owner.foreground();
    }
    let Some(State { saved, quit_tray, .. }) = state else { return Outcome::Cancelled };
    if let Some(tray) = quit_tray {
        unsafe { PostMessageW(tray, WM_COMMAND, shell::CMD_QUIT, 0) };
    }
    saved.map_or(Outcome::Cancelled, Outcome::Saved)
}

struct DisabledOwner(HWND);

impl DisabledOwner {
    fn disable(hwnd: HWND) -> Option<Self> {
        if hwnd.is_null() || unsafe { IsWindowEnabled(hwnd) } == 0 {
            return None;
        }
        unsafe { EnableWindow(hwnd, 0) };
        Some(Self(hwnd))
    }

    fn enable(&self) {
        if unsafe { IsWindow(self.0) } != 0 {
            unsafe { EnableWindow(self.0, 1) };
        }
    }

    fn foreground(self) {
        if unsafe { IsWindow(self.0) } != 0 {
            unsafe { SetForegroundWindow(self.0) };
        }
    }
}

fn enter_command(focused_id: Option<i32>) -> Option<i32> {
    dialogs::default_enter_from(focused_id, &[id::NAME]).then_some(id::OK)
}

// Buttons and switches handle their own Enter. The folder picker runs in its own process.
unsafe extern "system" fn default_enter(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 && wp == PM_REMOVE as usize {
        let msg = unsafe { &mut *(lp as *mut MSG) };
        let hwnd = dialogs::active();
        if msg.message == WM_KEYDOWN
            && msg.wParam == usize::from(VK_RETURN)
            && !hwnd.is_null()
            && unsafe { GetFocus() } == msg.hwnd
            && (msg.hwnd == hwnd || unsafe { IsChild(hwnd, msg.hwnd) } != 0)
            && let Some(command) = enter_command((msg.hwnd != hwnd).then(|| unsafe { GetDlgCtrlID(msg.hwnd) }))
        {
            msg.hwnd = hwnd;
            msg.message = WM_COMMAND;
            msg.wParam = command as WPARAM;
            msg.lParam = 0;
        }
    }
    unsafe { CallNextHookEx(null_mut(), code, wp, lp) }
}

fn draw(hwnd: HWND) {
    if DRAWING.with(|drawing| drawing.replace(true)) {
        return;
    }
    let focus = unsafe { GetFocus() };
    let dpi = dialogs::dpi_of(hwnd);
    let fit = |t: &str, f: Font, w: i32| paint::measure(t, f, w, dpi);
    if let Some((panel, Some(surface))) = state(hwnd, |s| {
        let name_focused = !focus.is_null() && unsafe { GetDlgItem(s.panel, id::NAME) } == focus;
        let surface = (s.saved.is_none() && !s.editor.cancelled()).then(|| s.editor.surface(name_focused, &fit));
        (s.panel, surface)
    }) {
        dialogs::fit_frame(hwnd, surface.height, dpi);
        control::set(panel, surface);
        control::reveal(panel, unsafe { GetFocus() });
    }
    DRAWING.with(|drawing| drawing.set(false));
}

fn cancel(hwnd: HWND) {
    if state(hwnd, |s| s.saved.is_none() && s.editor.cancel()).unwrap_or(false) {
        folder_pick::close_active();
    }
}

fn pick(hwnd: HWND, row: usize) {
    let Some((pick, title)) = state(hwnd, |s| (s.saved.is_none() && s.editor.editable()).then(|| s.editor.begin_pick(row)).flatten()).flatten() else { return };
    let outcome = folder_pick::choose(hwnd, &title, |done| {
        shell::pump(Some(done));
    });
    if state(hwnd, |s| s.editor.complete_pick(pick, outcome)).unwrap_or(false) {
        draw(hwnd);
    }
}

/// Like a dialog box, gives the keyboard back to the control that had it (such as Choose folder once the folder picker
/// has closed) instead of to the window itself, where Enter saves.
fn activate(hwnd: HWND, active: bool) -> bool {
    if !active {
        let focus = unsafe { GetFocus() };
        if !focus.is_null() && unsafe { IsChild(hwnd, focus) } != 0 {
            let focus = unsafe { GetDlgCtrlID(focus) };
            state(hwnd, |s| s.focus = focus);
        }
        return false;
    }
    let control = state(hwnd, |s| unsafe { GetDlgItem(s.panel, s.focus) }).unwrap_or(null_mut());
    if control.is_null() || unsafe { IsWindowEnabled(control) } == 0 {
        return false;
    }
    unsafe { SetFocus(control) };
    true
}

fn command(hwnd: HWND, wp: WPARAM, lp: LPARAM) {
    let id = (wp & 0xFFFF) as i32;
    let code = (wp >> 16 & 0xFFFF) as u32;
    if id == id::CANCEL && code == BN_CLICKED {
        cancel(hwnd);
        return;
    }
    if DRAWING.with(Cell::get) {
        return;
    }
    if id == id::OK && code == BN_CLICKED {
        state(hwnd, |s| {
            if s.saved.is_none() {
                s.saved = s.editor.saved();
            }
        });
        return;
    }
    let Some(panel) = state(hwnd, |s| s.saved.is_none().then_some(s.panel)).flatten() else { return };
    let sender = lp as HWND;
    if sender.is_null() || unsafe { GetDlgItem(panel, id) } != sender {
        return;
    }
    if id == id::NAME {
        match code {
            EN_CHANGE => {
                let name = text_of(sender);
                if state(hwnd, |s| s.editor.set_name(name)).unwrap_or(false) {
                    draw(hwnd);
                }
            }
            EN_SETFOCUS | EN_KILLFOCUS => draw(hwnd),
            _ => {}
        }
    } else if code == BN_CLICKED {
        if let Some(row) = id::pick(id) {
            pick(hwnd, row);
        } else if state(hwnd, |s| id::kind_switch(id).is_some_and(|row| s.editor.toggle_kind(row))).unwrap_or(false) {
            draw(hwnd);
        }
    }
}

unsafe extern "system" fn window_proc(hwnd: HWND, message: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match message {
        WM_COMMAND => command(hwnd, wp, lp),
        WM_ACTIVATE if activate(hwnd, (wp & 0xFFFF) as u32 != WA_INACTIVE) => {}
        WM_CLOSE | WM_DESTROY => cancel(hwnd),
        WM_ERASEBKGND => return 1,
        WM_SIZE => dialogs::fit_panel(hwnd),
        WM_CTLCOLORSTATIC if unsafe { GetDlgCtrlID(lp as HWND) } == id::NAME_LABEL => return control::edit_label_color(wp as HDC),
        WM_CTLCOLOREDIT | WM_CTLCOLORSTATIC => return dialogs::edit_color(lp as HWND, wp as HDC),
        WM_DISPLAYCHANGE | WM_SETTINGCHANGE | WM_THEMECHANGED | WM_SYSCOLORCHANGE => {
            if let Some(panel) = state(hwnd, |s| s.panel) {
                theme::refresh();
                theme::frame(hwnd);
                control::scrollbar_theme(panel);
                draw(hwnd);
                unsafe { RedrawWindow(panel, null(), null_mut(), RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN) };
            }
        }
        WM_DPICHANGED => {
            let rc = unsafe { &*(lp as *const RECT) };
            unsafe { SetWindowPos(hwnd, null_mut(), rc.left, rc.top, rc.right - rc.left, rc.bottom - rc.top, SWP_NOZORDER | SWP_NOACTIVATE) };
            draw(hwnd);
        }
        _ => return unsafe { DefWindowProcW(hwnd, message, wp, lp) },
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn destination_enter_defaults_only_from_frame_or_name() {
        assert_eq!(enter_command(None), Some(id::OK));
        assert_eq!(enter_command(Some(id::NAME)), Some(id::OK));
        let [_, _, picker, _, switch] = id::row(0);
        for focused in [id::CANCEL, picker, switch, id::OK] {
            assert_eq!(enter_command(Some(focused)), None, "control {focused} handles Enter itself");
        }
    }

    #[test]
    fn coming_back_to_the_window_gives_the_keyboard_to_the_control_that_had_it() {
        use windows_sys::Win32::UI::WindowsAndMessaging::{SendMessageW, WA_ACTIVE};

        // Such as Choose folder once the folder picker has closed, not the window itself, where Enter saves.
        let (hwnd, panel) = dialogs::make_frame(null_mut(), CLASS, Some(window_proc), 400).expect("the window");
        let request = Request { mode: Mode::Add, initial: Form::default(), existing_names: Vec::new(), error: None };
        STATE.with(|slot| *slot.borrow_mut() = Some(State { hwnd, panel, editor: Editor::new(request), saved: None, quit_tray: None, focus: id::NAME }));
        draw(hwnd);
        let choose = control::child(panel, id::row(0)[2]);
        assert!(!choose.is_null());
        unsafe {
            SetFocus(choose);
            SendMessageW(hwnd, WM_ACTIVATE, WA_INACTIVE as WPARAM, 0);
            SetFocus(hwnd);
            SendMessageW(hwnd, WM_ACTIVATE, WA_ACTIVE as WPARAM, 0);
        }
        let focus = unsafe { GetFocus() };
        STATE.with(|slot| slot.borrow_mut().take());
        unsafe { DestroyWindow(hwnd) };
        assert_eq!(focus, choose, "the window itself is {hwnd:?}");
    }
}
