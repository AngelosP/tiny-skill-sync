//! Modal sign-in window. The shell calls `github_auth_wizard::run(owner, Request { need, opened })` on the UI
//! thread, outside any shell or window state borrow. If a dialog is already active, it is brought forward and `run`
//! returns the default outcome, as it does on window creation failure. `Outcome::shown` records whether the wizard
//! was actually shown. `signed_in` says Finish was reached; `token_saved` and `token_removed` report actual
//! successful writes/deletions (including before cancellation). `recheck` records a requested recheck; Settings-only
//! sign-in can finish without requesting one. The shell owns retrying the original job, without opening another
//! automatic wizard or replaying Resolve. Use
//! `github_auth_wizard::open_github_url(&str) -> bool` for the shell's GitHub links too; false means the URL was refused
//! or Windows could not open it.
//!
//! | Effect | What the window does |
//! | --- | --- |
//! | Detect | Find the tools and check the one named variable on a worker. |
//! | DetectEnvironment | Check the current variable name on a worker without returning its value. |
//! | ReadEnvironment | Read only the chosen variable on a worker; return its value as a Secret. |
//! | Probe | Check the candidate alone with GitHub on a worker, reading a fresh CLI token if needed. |
//! | SaveToken | Write the verified candidate to Credential Manager on a worker. |
//! | SaveVariableName | Remember the name in the local config on a worker, even in portable mode. |
//! | RemoveSavedToken | Re-probe the stored token on a worker and compare before deleting it. |
//! | CancelWork | Set the matching worker's cancel flag and discard any queued reply. |
//! | StartGh / StartGit | Start one session on the dialog thread and poll it only while it exists. |
//! | StopRunner | Drop the matching session, killing its process tree, and stop the timer. |
//! | CopyCode | Try to copy the visible one-time code for device approval. |
//! | OpenUrl | Launch an allowlisted GitHub link; on the device page, report whether copying and opening succeeded. |
//! | Close | Cancel all workers, drop the runner and end the modal loop. |
//! | Recheck | Record the recheck request, even though Close preceded it. |
//!
//! Workers echo their ticket through a per-dialog reply queue. Closing synchronizes with an already-started write
//! but does not wait for discovery or a network request. No write can begin after cancellation or finish after close.

use std::cell::{Cell, RefCell};
use std::ffi::OsStr;
use std::fmt::Write as _;
use std::io;
use std::path::PathBuf;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{HDC, RDW_ALLCHILDREN, RDW_ERASE, RDW_INVALIDATE, RedrawWindow};
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, GetFocus, SetFocus, VK_DOWN, VK_LEFT, VK_RETURN, VK_RIGHT, VK_SPACE, VK_TAB, VK_UP};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DefWindowProcW, DestroyWindow, GetDlgCtrlID, GetDlgItem, GetWindowTextLengthW, HC_ACTION, IDCANCEL, IDOK, IsChild, IsWindow,
    IsWindowVisible, KillTimer, MB_ICONWARNING, MSG, PM_REMOVE, PostMessageW, SW_SHOWNORMAL, SWP_NOACTIVATE, SWP_NOZORDER, SetForegroundWindow, SetTimer,
    SetWindowPos, SetWindowTextW, SetWindowsHookExW, ShowWindow, UnhookWindowsHookEx, WH_GETMESSAGE, WM_APP, WM_CLOSE, WM_COMMAND, WM_CTLCOLOREDIT,
    WM_CTLCOLORSTATIC, WM_DESTROY, WM_DISPLAYCHANGE, WM_DPICHANGED, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_MBUTTONDBLCLK,
    WM_MBUTTONDOWN, WM_RBUTTONDBLCLK, WM_RBUTTONDOWN, WM_SETTINGCHANGE, WM_SIZE, WM_SYSCOLORCHANGE, WM_THEMECHANGED, WM_TIMER,
};

use super::control::{self, BN_CLICKED, Surface};
use super::dialogs::{self, EN_CHANGE, EN_KILLFOCUS, EN_SETFOCUS};
use super::page::{Fit, Question, WizardDetails, WizardField, WizardPage, WizardRadio, WizardStatus, WizardSteps, wizard_id as id};
use super::paint::{self, Font, glyph};
use super::{shell, text_of, theme};
use crate::config::{self, CONFIG_FILE, Paths};
use crate::engine::probe_token;
use crate::github::GitHubRemote;
use crate::secret::Secret;
use crate::signin::{
    Detection, Effect, EnvDetection, EnvState, Event, GhDetection, GitDetection, Need, NoteKind, Opened, ProbeCredential, ProbeResult, RemovalReason,
    RunnerEvent, SavedTokenRemoval, StatusTone, Ticket, Wizard, WizardPage as ViewPage, WizardView, looks_like_token,
};
use crate::win::{clip, cred, proc, signin, signin_run};

// windows-sys files this user32 function under System::Diagnostics::Debug.
#[link(name = "user32")]
unsafe extern "system" {
    fn MessageBeep(kind: u32) -> i32;
}

const CLASS: &str = "TinySkillSyncSignIn";
const WM_REPLY: u32 = WM_APP + 20;
const WM_ENTER_WAY: u32 = WM_APP + 21;
const RUNNER_TIMER: usize = 1;
const POLL_MS: u32 = 150;
const DETAILS_HEIGHT: i32 = 472;

pub(super) struct Request {
    pub need: Option<Need>,
    pub opened: Opened,
}

#[derive(Default)]
pub(super) struct Outcome {
    pub shown: bool,
    pub signed_in: bool,
    pub token_saved: bool,
    pub token_removed: bool,
    pub recheck: bool,
}

#[derive(Clone, Copy, Default)]
struct Changes {
    saved: bool,
    removed: bool,
}

// There is only one current ticket, so the reply queue needs one slot. The lock serializes close/cancel with the
// write itself; it is never held during discovery or a probe.
#[derive(Default)]
struct Router {
    closed: bool,
    active: Option<(Ticket, Arc<AtomicBool>)>,
    reply: Option<Event>,
    changes: Changes,
}

type Inbox = Arc<Mutex<Router>>;

impl Router {
    fn start(&mut self, ticket: Ticket) -> Option<Arc<AtomicBool>> {
        if self.closed {
            return None;
        }
        self.cancel_active();
        let cancelled = Arc::new(AtomicBool::new(false));
        self.active = Some((ticket, Arc::clone(&cancelled)));
        Some(cancelled)
    }

    fn cancel_active(&mut self) {
        if let Some((_, flag)) = self.active.take() {
            flag.store(true, Ordering::Release);
        }
        self.reply = None;
    }

    fn cancel(&mut self, ticket: Ticket) {
        if self.active.as_ref().is_some_and(|(active, _)| *active == ticket) {
            self.cancel_active();
        }
    }

    fn close(&mut self) {
        self.closed = true;
        self.cancel_active();
    }

    fn publish(&mut self, ticket: Ticket, event: Event) -> bool {
        if !self.closed && self.active.as_ref().is_some_and(|(active, flag)| *active == ticket && !flag.load(Ordering::Acquire)) {
            self.reply = Some(event);
            true
        } else {
            false
        }
    }

    fn take(&mut self) -> Option<Event> {
        let event = self.reply.take()?;
        self.active = None;
        Some(event)
    }

    fn commit<T>(&mut self, cancelled: &AtomicBool, write: impl FnOnce(&mut Changes) -> T) -> Option<T> {
        (!self.closed && !cancelled.load(Ordering::Acquire)).then(|| write(&mut self.changes))
    }
}

struct State {
    hwnd: HWND,
    panel: HWND,
    opened: Opened,
    wizard: Wizard,
    inbox: Inbox,
    runner: Option<(Ticket, signin_run::Session)>,
    resume_focus_from: Option<i32>,
    outcome: Outcome,
    done: bool,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
    static DRAWING: Cell<bool> = const { Cell::new(false) };
}

fn state<R>(hwnd: HWND, f: impl FnOnce(&mut State) -> R) -> Option<R> {
    STATE.with(|slot| Some(f(slot.try_borrow_mut().ok()?.as_mut().filter(|s| s.hwnd == hwnd)?)))
}

fn inbox(hwnd: HWND) -> Option<Inbox> {
    state(hwnd, |s| Arc::clone(&s.inbox))
}

fn local_config() -> PathBuf {
    Paths::home_dir().join(CONFIG_FILE)
}

/// Runs the wizard over `owner`, or brings the existing dialog forward and does nothing else.
pub(super) fn run(owner: HWND, request: Request) -> Outcome {
    let active = dialogs::active();
    if !active.is_null() {
        unsafe { SetForegroundWindow(active) };
        return Outcome::default();
    }
    let (wizard, initial_effects) = Wizard::open(request.need, request.opened, &config::load_token_env(&local_config()), cred::has_token());
    let view = wizard.view().expect("a new wizard has a first page");
    let initial_height = render(&view, request.opened, false, dialogs::dpi_of(owner)).height;
    let Some((hwnd, panel)) = dialogs::make_frame(owner, CLASS, Some(window_proc), initial_height) else { return Outcome::default() };
    let hook = unsafe { SetWindowsHookExW(WH_GETMESSAGE, Some(default_enter), null_mut(), GetCurrentThreadId()) };
    if hook.is_null() {
        unsafe { DestroyWindow(hwnd) };
        return Outcome::default();
    }
    STATE.with(|slot| {
        *slot.borrow_mut() = Some(State {
            hwnd,
            panel,
            opened: request.opened,
            wizard,
            inbox: Inbox::default(),
            runner: None,
            resume_focus_from: None,
            outcome: Outcome::default(),
            done: false,
        });
    });
    dialogs::set_active(hwnd);
    let focus = draw(hwnd, true);
    control::hide_cues(hwnd);
    unsafe {
        if !owner.is_null() {
            EnableWindow(owner, 0);
        }
        ShowWindow(hwnd, SW_SHOWNORMAL);
    }
    if unsafe { IsWindowVisible(hwnd) } != 0 {
        state(hwnd, |s| s.outcome.shown = true);
        unsafe {
            SetForegroundWindow(hwnd);
            SetFocus(focus);
        }
        control::reveal(panel, focus);
        perform(hwnd, initial_effects);
        shell::pump(Some(&|| state(hwnd, |s| s.done).unwrap_or(true)));
    }

    close(hwnd); // Also covers WM_QUIT, which can return from the pump without a Close effect.
    unsafe {
        UnhookWindowsHookEx(hook);
        if !owner.is_null() {
            EnableWindow(owner, 1);
        }
        if IsWindow(hwnd) != 0 {
            DestroyWindow(hwnd);
        }
    }
    dialogs::set_active(null_mut());
    dialogs::release_edit_brush();
    let outcome = STATE.with(|slot| slot.borrow_mut().take().map_or_else(Outcome::default, |s| s.outcome));
    if !owner.is_null() && unsafe { IsWindow(owner) } != 0 {
        unsafe { SetForegroundWindow(owner) };
    }
    outcome
}

fn enter_command(focused_id: Option<i32>) -> Option<(u32, WPARAM)> {
    match focused_id {
        _ if dialogs::default_enter_from(focused_id, &[id::NAME, id::TOKEN]) => Some((WM_COMMAND, IDOK as WPARAM)),
        Some(row) if id::way(row).is_some() => Some((WM_ENTER_WAY, row as WPARAM)),
        _ => None,
    }
}

// Enter advances from the focused way or invokes the default action from the frame or an edit.
// Back, Cancel and links keep their own Enter action.
unsafe extern "system" fn default_enter(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 && wp == PM_REMOVE as usize {
        let msg = unsafe { &mut *(lp as *mut MSG) };
        let hwnd = dialogs::active();
        let key = (msg.message == WM_KEYDOWN).then(|| u16::try_from(msg.wParam).ok()).flatten();
        let navigates = matches!(key, Some(VK_TAB | VK_UP | VK_DOWN | VK_LEFT | VK_RIGHT | VK_RETURN | VK_SPACE));
        let clicks = matches!(msg.message, WM_LBUTTONDOWN | WM_LBUTTONDBLCLK | WM_MBUTTONDOWN | WM_MBUTTONDBLCLK | WM_RBUTTONDOWN | WM_RBUTTONDBLCLK);
        if (navigates || clicks) && !hwnd.is_null() && (msg.hwnd == hwnd || unsafe { IsChild(hwnd, msg.hwnd) } != 0) {
            state(hwnd, |s| s.resume_focus_from = None);
            let id = (msg.hwnd != hwnd).then(|| unsafe { GetDlgCtrlID(msg.hwnd) });
            if key == Some(VK_RETURN)
                && msg.hwnd == unsafe { GetFocus() }
                && let Some((message, command)) = enter_command(id)
            {
                msg.hwnd = hwnd;
                msg.message = message;
                msg.wParam = command;
                msg.lParam = 0;
            }
        }
    }
    unsafe { CallNextHookEx(null_mut(), code, wp, lp) }
}

fn layout(view: &WizardView, opened: Opened, focused: bool, fit: Fit) -> Surface {
    let q = Question {
        heading: view.heading.clone(),
        text: view.body.clone(),
        note: view.note.as_ref().map(|note| (if note.kind == NoteKind::Lock { glyph::LOCK } else { glyph::INFO }, note.text.clone())),
        ok: view.footer.primary.clone(),
        cancel: view.footer.cancel.unwrap_or_default().into(),
        focused,
        ..Question::default()
    };
    let status = view.status.as_ref().map(|status| {
        let text = status.text.clone();
        match status.tone {
            StatusTone::Hint => WizardStatus::Plain(text),
            StatusTone::Info => WizardStatus::Info(text),
            StatusTone::Busy => WizardStatus::Waiting(text),
            StatusTone::Good => WizardStatus::Ok(text),
            StatusTone::Error => WizardStatus::Err(text),
        }
    });
    let details = WizardDetails { primary_enabled: view.footer.primary_enabled, ..WizardDetails::default() };
    let page = match &view.page {
        ViewPage::Choose { rows, other_variable_link, .. } => WizardPage::Ways {
            opened,
            rows: std::array::from_fn(|i| WizardRadio { title: rows[i].title.clone(), caption: rows[i].caption.into(), enabled: rows[i].enabled }),
            selected: rows.iter().find(|row| row.selected).map(|row| row.way),
            check_again_enabled: true,
            next_enabled: view.footer.primary_enabled,
            alternate_env_link: other_variable_link.is_some(),
            status,
        },
        ViewPage::GitHubCli { program, code } => WizardPage::Details(WizardDetails { caption: program.clone(), code: code.clone(), status, ..details }),
        ViewPage::Git => WizardPage::Details(WizardDetails { status, ..details }),
        ViewPage::Environment { name, editable, .. } => {
            WizardPage::Details(WizardDetails { field: Some(WizardField::Name { initial: name.clone() }), edit_enabled: *editable, status, ..details })
        }
        ViewPage::Paste { link, link_hint, repository_step, generate_step, editable, .. } => WizardPage::Details(WizardDetails {
            steps: Some(WizardSteps {
                link: (*link).into(),
                caption: (*link_hint).into(),
                repository: Some(repository_step.clone()),
                paste: (*generate_step).into(),
            }),
            field: Some(WizardField::Token),
            edit_enabled: *editable,
            status,
            ..details
        }),
        ViewPage::Finish => WizardPage::Finish { status },
    };
    q.wizard(&page, fit)
}

fn render(view: &WizardView, opened: Opened, focused: bool, dpi: u32) -> Surface {
    layout(view, opened, focused, &|t: &str, f: Font, w: i32| paint::measure(t, f, w, dpi))
}

fn is_edit(id: i32) -> bool {
    matches!(id, id::NAME | id::TOKEN)
}

fn first_focus(surface: &Surface, visible: impl Fn(i32) -> bool) -> Option<i32> {
    let mut tab = surface.items.iter().filter(|item| item.focusable() && visible(item.id));
    tab.clone().find(|item| is_edit(item.id)).or_else(|| tab.next()).map(|item| item.id)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FocusPreference {
    None,
    Waiting,
    Ready(i32),
}

fn focus_preference(view: &WizardView, opened: Opened, surface: &Surface, visible: impl Fn(i32) -> bool) -> FocusPreference {
    let usable = |item: &control::Item| item.focusable() && visible(item.id);
    let target = match &view.page {
        // An automatic open stays on Check again, so a stray Enter cannot start sign-in.
        ViewPage::Choose { rows, .. } if opened == Opened::ByButton => {
            if view.status.is_none()
                && let Some(row) = rows.iter().find(|row| row.selected)
                && let Some(item) = surface.items.iter().find(|item| id::way(item.id) == Some(row.way) && usable(item))
            {
                return FocusPreference::Ready(item.id);
            }
            return FocusPreference::Waiting;
        }
        ViewPage::GitHubCli { .. } => id::PRIMARY,
        ViewPage::Environment { .. } => id::NAME,
        ViewPage::Paste { .. } => id::TOKEN,
        _ => return FocusPreference::None,
    };
    if surface.items.iter().any(|item| item.id == target && usable(item)) { FocusPreference::Ready(target) } else { FocusPreference::Waiting }
}

// Remember the fallback while a preferred control is unavailable. Switch only if focus stayed there without
// keyboard navigation or a click; those inputs clear the pending switch in the message hook.
fn focus_after_redraw(
    new_page: bool,
    before: Option<i32>,
    usable: bool,
    fallback: Option<i32>,
    preferred: FocusPreference,
    resume_from: Option<i32>,
) -> (Option<i32>, Option<i32>) {
    if new_page || (before.is_some() && !usable) {
        return match preferred {
            FocusPreference::Ready(id) => (Some(id), None),
            FocusPreference::Waiting => (fallback, fallback),
            FocusPreference::None => (fallback, None),
        };
    }
    if before.is_none() || before != resume_from {
        return (None, None);
    }
    match preferred {
        FocusPreference::Ready(id) => ((Some(id) != before).then_some(id), None),
        FocusPreference::Waiting => (None, resume_from),
        FocusPreference::None => (None, None),
    }
}

fn draw(hwnd: HWND, new_page: bool) -> HWND {
    if DRAWING.with(|drawing| drawing.replace(true)) {
        return null_mut();
    }
    let focus = draw_inner(hwnd, new_page);
    DRAWING.with(|drawing| drawing.set(false));
    focus
}

fn draw_inner(hwnd: HWND, new_page: bool) -> HWND {
    let Some((panel, opened, Some(view), resume_from)) = state(hwnd, |s| (s.panel, s.opened, s.wizard.view(), s.resume_focus_from)) else { return null_mut() };
    let focus = unsafe { GetFocus() };
    let before = (unsafe { IsChild(panel, focus) } != 0).then(|| unsafe { GetDlgCtrlID(focus) });
    let dpi = dialogs::dpi_of(hwnd);
    let surface = render(&view, opened, before.is_some_and(is_edit), dpi);
    let shown = unsafe { IsWindowVisible(hwnd) } != 0;
    let visible = |id| {
        let child = unsafe { GetDlgItem(panel, id) };
        !shown || child.is_null() || unsafe { IsWindowVisible(child) } != 0
    };
    let usable = before.is_some_and(|id| visible(id) && surface.items.iter().any(|item| item.id == id && item.focusable()));
    let preferred = focus_preference(&view, opened, &surface, visible);
    let (next, resume_from) = focus_after_redraw(new_page, before, usable, first_focus(&surface, visible), preferred, resume_from);
    // Exceptionally long names or paths can wrap farther: the whole surface remains reachable by scrolling.
    let height = client_height(&view.page, &surface);
    dialogs::fit_frame(hwnd, height, dpi);
    control::set(panel, surface);
    // The existing edit keeps its text across redraws. Clear it if the rules discarded a pasted credential.
    if matches!(&view.page, ViewPage::Environment { name, .. } if name.is_empty()) {
        let edit = unsafe { GetDlgItem(panel, id::NAME) };
        if !edit.is_null() && unsafe { GetWindowTextLengthW(edit) } != 0 {
            unsafe { SetWindowTextW(edit, [0u16].as_ptr()) };
        }
    }
    state(hwnd, |s| s.resume_focus_from = resume_from);
    if let Some(id) = next {
        if new_page {
            control::scroll_top(panel);
        }
        return control::child(panel, id);
    }
    control::reveal(panel, unsafe { GetFocus() });
    null_mut()
}

fn client_height(page: &ViewPage, surface: &Surface) -> i32 {
    if matches!(page, ViewPage::Choose { .. }) { surface.height } else { surface.height.min(DETAILS_HEIGHT) }
}

fn redraw(hwnd: HWND, new_page: bool) {
    let focus = draw(hwnd, new_page);
    if !focus.is_null() {
        unsafe { SetFocus(focus) };
        control::reveal(unsafe { GetDlgItem(hwnd, dialogs::PANEL) }, focus);
    }
}

fn page_identity(view: &WizardView) -> (std::mem::Discriminant<ViewPage>, bool) {
    (std::mem::discriminant(&view.page), matches!(&view.page, ViewPage::GitHubCli { program: Some(_), .. }))
}

fn on_event(hwnd: HWND, event: Event) {
    let Some((effects, new_page)) = state(hwnd, |s| {
        if s.done {
            return None;
        }
        let before = s.wizard.view().as_ref().map(page_identity);
        let effects = s.wizard.handle(event);
        let after = s.wizard.view();
        s.outcome.signed_in |= after.as_ref().is_some_and(|v| matches!(v.page, ViewPage::Finish));
        Some((effects, before != after.as_ref().map(page_identity)))
    })
    .flatten() else {
        return;
    };
    perform(hwnd, effects);
    if state(hwnd, |s| s.done).unwrap_or(true) {
        return;
    }
    redraw(hwnd, new_page);
}

fn dismiss_event(view: &WizardView) -> Event {
    if matches!(view.page, ViewPage::Finish) {
        Event::Primary
    } else if view.footer.cancel == Some("Not now") {
        Event::NotNow
    } else {
        Event::Cancel
    }
}

fn dismiss(hwnd: HWND) {
    if let Some(event) = state(hwnd, |s| s.wizard.view().as_ref().map(dismiss_event)).flatten() {
        on_event(hwnd, event);
    }
}

fn command(hwnd: HWND, wp: WPARAM, lp: LPARAM) {
    let id = (wp & 0xFFFF) as i32;
    let code = (wp >> 16 & 0xFFFF) as u32;
    if matches!(id, IDCANCEL | id::CANCEL) && code == BN_CLICKED {
        dismiss(hwnd);
        return;
    }
    if DRAWING.with(Cell::get) {
        return;
    }
    let Some((panel, Some(view))) = state(hwnd, |s| (s.panel, s.wizard.view())) else { return };
    let sender = lp as HWND;
    let event = match (id, code) {
        (id::NAME, EN_CHANGE) if matches!(view.page, ViewPage::Environment { editable: true, .. }) => {
            if sender.is_null() || unsafe { GetDlgItem(panel, id::NAME) } != sender {
                return;
            }
            Event::EnvironmentNameChanged(text_of(sender))
        }
        (id::NAME | id::TOKEN, EN_SETFOCUS | EN_KILLFOCUS) => {
            redraw(hwnd, false);
            return;
        }
        (IDOK | id::PRIMARY, BN_CLICKED) => {
            if !view.footer.primary_enabled {
                unsafe { MessageBeep(MB_ICONWARNING) };
                return;
            }
            match view.page {
                ViewPage::Choose { .. } => Event::Next,
                ViewPage::Paste { .. } => {
                    let edit = unsafe { GetDlgItem(panel, id::TOKEN) };
                    if edit.is_null() {
                        unsafe { MessageBeep(MB_ICONWARNING) };
                        return;
                    }
                    Event::SubmitToken(dialogs::take_secret(edit))
                }
                _ => Event::Primary,
            }
        }
        (_, BN_CLICKED) => match (id, &view.page) {
            (id::BACK, _) if view.footer.back.is_some() => Event::Back,
            (id::CHECK_AGAIN, ViewPage::Choose { .. }) => Event::CheckAgain,
            (id::ENV_LINK, ViewPage::Choose { other_variable_link: Some(_), .. }) => Event::UseAnotherEnvironmentVariable,
            (id::TOKEN_LINK, ViewPage::Paste { .. }) => Event::OpenTokenPage,
            (_, ViewPage::Choose { rows, .. }) => {
                let Some(way) = id::way(id).filter(|way| rows.iter().any(|row| row.way == *way && row.enabled)) else { return };
                Event::Select(way)
            }
            _ => return,
        },
        _ => return,
    };
    on_event(hwnd, event);
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_COMMAND => command(hwnd, wp, lp),
        WM_ENTER_WAY => {
            if let Some(way) = i32::try_from(wp).ok().and_then(id::way) {
                on_event(hwnd, Event::NextWithWay(way));
            }
        }
        WM_CLOSE => dismiss(hwnd),
        WM_DESTROY => close(hwnd),
        WM_ERASEBKGND => return 1,
        WM_SIZE => dialogs::fit_panel(hwnd),
        WM_CTLCOLOREDIT | WM_CTLCOLORSTATIC => return dialogs::edit_color(lp as HWND, wp as HDC),
        WM_REPLY => {
            let event = inbox(hwnd).and_then(|inbox| inbox.lock().unwrap().take());
            if let Some(event) = event {
                on_event(hwnd, event);
            }
        }
        WM_TIMER if wp == RUNNER_TIMER => poll_runner(hwnd),
        WM_DISPLAYCHANGE | WM_SETTINGCHANGE | WM_THEMECHANGED | WM_SYSCOLORCHANGE => {
            if let Some(panel) = state(hwnd, |s| s.panel) {
                theme::refresh();
                theme::frame(hwnd);
                control::scrollbar_theme(panel);
                redraw(hwnd, false);
                unsafe { RedrawWindow(panel, null(), null_mut(), RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN) };
            }
        }
        WM_DPICHANGED => {
            let rc = unsafe { &*(lp as *const RECT) };
            unsafe { SetWindowPos(hwnd, null_mut(), rc.left, rc.top, rc.right - rc.left, rc.bottom - rc.top, SWP_NOZORDER | SWP_NOACTIVATE) };
            redraw(hwnd, false);
        }
        _ => return unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
    0
}

fn close(hwnd: HWND) {
    let Some((inbox, runner)) = state(hwnd, |s| (!std::mem::replace(&mut s.done, true)).then(|| (Arc::clone(&s.inbox), s.runner.take()))).flatten() else {
        return;
    };
    let changes = {
        let mut inbox = inbox.lock().unwrap();
        inbox.close();
        inbox.changes
    };
    retire_runner(hwnd, runner);
    state(hwnd, |s| {
        s.outcome.token_saved = changes.saved;
        s.outcome.token_removed = changes.removed;
    });
}

fn perform(hwnd: HWND, effects: Vec<Effect>) {
    let mut copied_device_code = None;
    for effect in effects {
        if !matches!(effect, Effect::Recheck) && state(hwnd, |s| s.done).unwrap_or(true) {
            continue;
        }
        match effect {
            Effect::Detect { ticket, name } => start_work(hwnd, ticket, Work::Detect(name)),
            Effect::DetectEnvironment { ticket, name } => start_work(hwnd, ticket, Work::DetectEnvironment(name)),
            Effect::ReadEnvironment { ticket, name } => start_work(hwnd, ticket, Work::ReadEnvironment(name)),
            Effect::Probe { ticket, credential, repo } => start_work(hwnd, ticket, Work::Probe(credential, repo)),
            Effect::SaveToken { ticket, token } => start_work(hwnd, ticket, Work::SaveToken(token)),
            Effect::SaveVariableName { ticket, name } => start_work(hwnd, ticket, Work::SaveVariableName(name)),
            Effect::RemoveSavedToken { ticket, reason } => start_work(hwnd, ticket, Work::RemoveSavedToken(reason)),
            Effect::CancelWork { ticket } => {
                if let Some(inbox) = inbox(hwnd) {
                    inbox.lock().unwrap().cancel(ticket);
                }
            }
            Effect::StartGh { ticket, path } => start_runner(hwnd, ticket, || signin_run::start_gh(&path)),
            Effect::StartGit { ticket, path } => start_runner(hwnd, ticket, || signin_run::start_git(&path)),
            Effect::StopRunner { ticket } => stop_runner(hwnd, Some(ticket)),
            Effect::CopyCode(code) => {
                copied_device_code = Some(clip::set_text(hwnd, OsStr::new(&code)).is_ok());
            }
            Effect::OpenUrl(url) => {
                let opened = open_github_url(&url);
                if let Some(copied) = copied_device_code.take() {
                    on_event(hwnd, Event::DeviceCodeHandoff { copied, opened });
                }
            }
            Effect::Close => close(hwnd),
            Effect::Recheck => {
                state(hwnd, |s| s.outcome.recheck = true);
            }
        }
    }
}

fn retire_runner(hwnd: HWND, runner: Option<(Ticket, signin_run::Session)>) {
    if runner.is_some() {
        unsafe { KillTimer(hwnd, RUNNER_TIMER) };
        drop(runner);
    }
}

fn stop_runner(hwnd: HWND, ticket: Option<Ticket>) {
    let runner =
        state(hwnd, |s| if s.runner.as_ref().is_some_and(|(active, _)| ticket.is_none_or(|t| t == *active)) { s.runner.take() } else { None }).flatten();
    retire_runner(hwnd, runner);
}

fn start_runner(hwnd: HWND, ticket: Ticket, start: impl FnOnce() -> signin_run::Session) {
    stop_runner(hwnd, None);
    let session = start();
    if state(hwnd, |s| s.done).unwrap_or(true) {
        return;
    }
    if unsafe { SetTimer(hwnd, RUNNER_TIMER, POLL_MS, None) } == 0 {
        drop(session);
        on_event(hwnd, Event::Runner { ticket, event: RunnerEvent::CouldNotStart("Could not watch the sign-in program.".into()) });
        return;
    }
    state(hwnd, |s| s.runner = Some((ticket, session)));
}

fn poll_runner(hwnd: HWND) {
    let Some((ticket, mut session)) = state(hwnd, |s| s.runner.take()).flatten() else { return };
    let events = session.poll();
    let done = events.iter().any(|event| !matches!(event, RunnerEvent::Code(_) | RunnerEvent::Credential(_)));
    if done {
        retire_runner(hwnd, Some((ticket, session)));
    } else {
        state(hwnd, |s| s.runner = Some((ticket, session)));
    }
    for event in events {
        on_event(hwnd, Event::Runner { ticket, event });
    }
}

enum Work {
    Detect(String),
    DetectEnvironment(String),
    ReadEnvironment(String),
    Probe(ProbeCredential, Option<String>),
    SaveToken(Secret),
    SaveVariableName(String),
    RemoveSavedToken(RemovalReason),
}

fn unset(name: String) -> EnvDetection {
    EnvDetection { name, state: EnvState::Unset }
}

impl Work {
    fn start_failed(&self, ticket: Ticket) -> Event {
        const NO_WORKER: &str = "Could not start the sign-in check. Try again.";
        match self {
            Self::Detect(name) => {
                Event::Detected { ticket, detection: Detection { gh: GhDetection::NotFound, git: GitDetection::NotFound, env: unset(name.clone()) } }
            }
            Self::DetectEnvironment(name) => Event::EnvironmentDetected { ticket, detection: unset(name.clone()) },
            Self::ReadEnvironment(_) => Event::EnvironmentRead { ticket, result: Err(NO_WORKER.into()) },
            Self::Probe(..) => Event::Probed { ticket, result: ProbeResult::CouldNotCheck(NO_WORKER.into()) },
            Self::SaveToken(_) => Event::TokenSaved { ticket, ok: false },
            Self::SaveVariableName(_) => Event::VariableNameSaved { ticket, ok: false },
            Self::RemoveSavedToken(_) => Event::SavedTokenRemoved { ticket, result: SavedTokenRemoval::Failed },
        }
    }

    fn run(self, ticket: Ticket, inbox: &Inbox, cancel: &AtomicBool) -> Event {
        match self {
            Self::Detect(name) => {
                Event::Detected { ticket, detection: signin::detect(&proc::Tools::from_env(true), &signin::EnvKeys::from_env(), &name, cancel) }
            }
            Self::DetectEnvironment(name) => {
                let detection = signin::detect_env(&signin::EnvKeys::from_env(), &name).unwrap_or_else(|_| unset(name));
                Event::EnvironmentDetected { ticket, detection }
            }
            Self::ReadEnvironment(name) => Event::EnvironmentRead { ticket, result: signin::read_env_token(&signin::EnvKeys::from_env(), &name) },
            Self::Probe(candidate, repo) => Event::Probed { ticket, result: probe(candidate, repo.as_deref(), cancel) },
            Self::SaveToken(token) => {
                let ok = inbox
                    .lock()
                    .unwrap()
                    .commit(cancel, |changes| {
                        let saved = cred::write_token(token.expose()).is_ok();
                        changes.saved |= saved;
                        saved
                    })
                    .unwrap_or(false);
                Event::TokenSaved { ticket, ok }
            }
            Self::SaveVariableName(name) => {
                let path = local_config();
                let ok = inbox.lock().unwrap().commit(cancel, |_| config::save_token_env(&path, &name).is_ok()).unwrap_or(false);
                Event::VariableNameSaved { ticket, ok }
            }
            Self::RemoveSavedToken(reason) => Event::SavedTokenRemoved { ticket, result: remove_token(&reason, inbox, cancel) },
        }
    }
}

fn start_work(hwnd: HWND, ticket: Ticket, work: Work) {
    let Some(inbox) = inbox(hwnd) else { return };
    let Some(cancel) = inbox.lock().unwrap().start(ticket) else { return };
    let failed = work.start_failed(ticket);
    let target = hwnd as usize;
    let queue = Arc::clone(&inbox);
    if thread::Builder::new()
        .spawn(move || {
            if !cancel.load(Ordering::Acquire) {
                let event = work.run(ticket, &queue, &cancel);
                post_reply(target as HWND, &queue, ticket, event);
            }
        })
        .is_err()
    {
        post_reply(hwnd, &inbox, ticket, failed);
    }
}

fn post_reply(hwnd: HWND, inbox: &Inbox, ticket: Ticket, event: Event) {
    let mut inbox = inbox.lock().unwrap();
    if inbox.publish(ticket, event) {
        // Post before releasing the lock, so the nudge cannot be sent after closing this dialog instance.
        unsafe { PostMessageW(hwnd, WM_REPLY, 0, 0) };
    }
}

fn probe(candidate: ProbeCredential, repo: Option<&str>, cancel: &AtomicBool) -> ProbeResult {
    let token = match candidate {
        ProbeCredential::Token(token) => token,
        ProbeCredential::GitHubCli(path) => match proc::gh_token_at(&path, cancel) {
            Ok(proc::GhTokenRead::Token(token)) if looks_like_token(token.expose()) => token,
            _ => return ProbeResult::CouldNotCheck("Could not read a GitHub token from the GitHub CLI.".into()),
        },
    };
    probe_exact(&token, repo, cancel)
}

fn probe_exact(token: &Secret, repo: Option<&str>, cancel: &AtomicBool) -> ProbeResult {
    match GitHubRemote::from_env() {
        // The client takes the candidate explicitly; viewer also pins the API origin before any request.
        Ok(remote) => probe_token(&remote, token, repo, cancel),
        Err(_) => ProbeResult::CouldNotCheck("Could not start the GitHub sign-in check.".into()),
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Removal {
    Delete,
    Keep,
    Failed,
}

fn removal_decision(reason: &RemovalReason, checked_repo: Option<&str>, result: &ProbeResult) -> Removal {
    match (reason, result) {
        (RemovalReason::Refused, ProbeResult::Rejected) if checked_repo.is_none() => Removal::Delete,
        (RemovalReason::Refused, ProbeResult::Accepted { .. }) => Removal::Keep,
        (RemovalReason::CannotReadRepository { repo }, ProbeResult::Accepted { can_read_repo: Some(read), .. }) if checked_repo == Some(repo) => {
            if *read {
                Removal::Keep
            } else {
                Removal::Delete
            }
        }
        _ => Removal::Failed,
    }
}

fn remove_token(reason: &RemovalReason, inbox: &Inbox, cancel: &AtomicBool) -> SavedTokenRemoval {
    remove_token_using(reason, inbox, cancel, cred::read_token_checked, probe_exact, cred::delete_token_if_matches)
}

fn remove_token_using(
    reason: &RemovalReason,
    inbox: &Inbox,
    cancel: &AtomicBool,
    read: impl FnOnce() -> io::Result<Option<Secret>>,
    probe: impl FnOnce(&Secret, Option<&str>, &AtomicBool) -> ProbeResult,
    delete: impl FnOnce(&Secret) -> io::Result<bool>,
) -> SavedTokenRemoval {
    use SavedTokenRemoval::{Failed, Kept, Removed};
    let cancelled = || cancel.load(Ordering::Acquire);
    if cancelled() {
        return Failed;
    }
    let saved = read();
    if cancelled() {
        return Failed;
    }
    let token = match saved {
        Ok(Some(token)) => token,
        Ok(None) => return Removed,
        Err(_) => return Failed,
    };
    let repo = match reason {
        RemovalReason::Refused => None,
        RemovalReason::CannotReadRepository { repo } => Some(repo.as_str()),
    };
    let result = probe(&token, repo, cancel);
    if cancelled() {
        return Failed;
    }
    match removal_decision(reason, repo, &result) {
        Removal::Keep => Kept,
        Removal::Failed => Failed,
        Removal::Delete => inbox
            .lock()
            .unwrap()
            .commit(cancel, |changes| match delete(&token) {
                Ok(true) => {
                    changes.removed = true;
                    Removed
                }
                Ok(false) | Err(_) => Failed,
            })
            .unwrap_or(Failed),
    }
}

fn github_url(url: &str) -> Option<String> {
    if url.chars().any(|c| c == '\\' || c.is_whitespace() || c.is_control()) {
        return None;
    }
    let (scheme, rest) = url.split_once("://")?;
    let (authority, path) = rest.split_at(rest.find('/')?);
    if !scheme.eq_ignore_ascii_case("https") || !(authority.eq_ignore_ascii_case("github.com") || authority.eq_ignore_ascii_case("github.com:443")) {
        return None;
    }
    let mut encoded = String::with_capacity(url.len());
    encoded.push_str(&url[..url.len() - path.len()]);
    for (i, b) in path.bytes().enumerate() {
        if b.is_ascii_alphanumeric()
            || b"-._~:/?#@!$&'()*+,;=".contains(&b)
            || (b == b'%' && path.as_bytes().get(i + 1..i + 3).is_some_and(|hex| hex.iter().all(u8::is_ascii_hexdigit)))
        {
            encoded.push(b as char);
        } else {
            let _ = write!(encoded, "%{b:02X}");
        }
    }
    Some(encoded)
}

/// Opens only a validated HTTPS URL to github.com, through the app's Explorer launcher.
pub(super) fn open_github_url(url: &str) -> bool {
    open_github_url_using(url, proc::explorer)
}

fn open_github_url_using(url: &str, launch: impl FnOnce(&OsStr) -> io::Result<()>) -> bool {
    github_url(url).is_some_and(|url| launch(OsStr::new(&url)).is_ok())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::signin::{DEVICE_URL, GhSignIn, NeedKind, Way, fine_grained_token_url};
    use crate::win::ui::control::{Deco, Item, Look};
    use crate::win::ui::theme::Role;

    const OPENED: Opened = Opened::ByButton;
    const NAME: &str = "MY_PAT";
    const REPO: &str = "owner/repo";

    #[test]
    fn enter_dispatch_keeps_button_actions_and_carries_the_way_row() {
        let primary = Some((WM_COMMAND, IDOK as WPARAM));
        let way = |id| Some((WM_ENTER_WAY, id as WPARAM));
        for (focus, want) in [
            (None, primary),
            (Some(id::NAME), primary),
            (Some(id::TOKEN), primary),
            (Some(id::WAY_GH), way(id::WAY_GH)),
            (Some(id::WAY_GIT), way(id::WAY_GIT)),
            (Some(id::WAY_ENV), way(id::WAY_ENV)),
            (Some(id::WAY_PASTE), way(id::WAY_PASTE)),
            (Some(id::CANCEL), None),
            (Some(id::BACK), None),
            (Some(id::PRIMARY), None),
            (Some(id::CHECK_AGAIN), None),
            (Some(id::ENV_LINK), None),
            (Some(id::TOKEN_LINK), None),
            (Some(0), None),
        ] {
            assert_eq!(enter_command(focus), want, "focused control {focus:?}");
        }
    }

    #[test]
    fn redraw_focus_preserves_usable_controls_and_replaces_unusable_ones() {
        use FocusPreference::{Ready, Waiting};
        use id::{BACK, CANCEL, NAME, PRIMARY, TOKEN, TOKEN_LINK};
        for (case, new_page, before, usable, first, preferred, resume, want) in [
            ("disabled", false, Some(PRIMARY), false, Some(TOKEN), Ready(TOKEN), None, (Some(TOKEN), None)),
            ("hidden or removed", false, Some(TOKEN_LINK), false, Some(NAME), Ready(NAME), None, (Some(NAME), None)),
            ("usable link", false, Some(TOKEN_LINK), true, Some(TOKEN), Ready(TOKEN), None, (None, None)),
            ("intentional move to Cancel", false, Some(CANCEL), true, Some(TOKEN), Ready(TOKEN), Some(TOKEN_LINK), (None, None)),
            ("still checking", false, Some(BACK), true, Some(BACK), Waiting, Some(BACK), (None, Some(BACK))),
            ("outside the wizard", false, None, false, Some(NAME), Ready(NAME), Some(BACK), (None, None)),
            ("no preference", false, Some(PRIMARY), false, Some(BACK), FocusPreference::None, None, (Some(BACK), None)),
            ("no preference, unchanged focus", false, Some(BACK), true, Some(PRIMARY), FocusPreference::None, None, (None, None)),
            ("page change", true, Some(BACK), true, Some(NAME), Ready(NAME), Some(BACK), (Some(NAME), None)),
        ] {
            assert_eq!(focus_after_redraw(new_page, before, usable, first, preferred, resume), want, "{case}");
        }
    }

    #[test]
    fn wizard_gh_focus_waits_for_primary_and_respects_user_navigation() {
        use FocusPreference::{Ready, Waiting};
        use id::{BACK, CANCEL, PRIMARY};

        for (case, new_page, before, preferred, resume, want) in [
            ("waiting at page entry", true, Some(PRIMARY), Waiting, None, (Some(BACK), Some(BACK))),
            ("primary becomes ready", false, Some(BACK), Ready(PRIMARY), Some(BACK), (Some(PRIMARY), None)),
            ("user navigated", false, Some(BACK), Ready(PRIMARY), None, (None, None)),
            ("focus moved elsewhere", false, Some(CANCEL), Ready(PRIMARY), Some(BACK), (None, None)),
            ("still waiting", false, Some(BACK), Waiting, Some(BACK), (None, Some(BACK))),
        ] {
            assert_eq!(focus_after_redraw(new_page, before, true, Some(BACK), preferred, resume), want, "{case}");
        }
    }

    #[test]
    fn wizard_gh_device_and_account_prefer_the_primary_button() {
        use super::super::page::tests::fit;
        for sign_in in [GhSignIn::SignedOut, GhSignIn::SignedIn] {
            let (mut w, detect) = wizard(None, OPENED, false);
            detected(&mut w, detect, gh(sign_in), GitDetection::NotFound, EnvState::Unset);
            let effects = select(&mut w, Way::GitHubCli);
            let preference = |w: &Wizard| {
                let view = w.view().unwrap();
                let s = layout(&view, OPENED, false, &fit);
                focus_preference(&view, OPENED, &s, |_| true)
            };
            assert_eq!(preference(&w), FocusPreference::Waiting, "{sign_in:?}: keep a fallback until the primary is ready");
            let event = match effects.as_slice() {
                [Effect::StartGh { ticket, .. }] => Event::Runner { ticket: *ticket, event: RunnerEvent::Code("A1B2-C3D4".into()) },
                [Effect::Probe { ticket, .. }] => Event::Probed { ticket: *ticket, result: accepts(None) },
                _ => panic!("expected a device session or account probe"),
            };
            w.handle(event);
            assert_eq!(preference(&w), FocusPreference::Ready(id::PRIMARY), "{sign_in:?}: the primary is available");
        }
    }

    #[test]
    fn wizard_choose_focus_depends_on_how_it_opened() {
        use super::super::page::tests::fit;
        for (opened, ready) in [(Opened::ByButton, Some(id::WAY_GH)), (Opened::ByItself, None)] {
            let (mut w, detect) = wizard(None, opened, false);
            let focus = |w: &Wizard| {
                let view = w.view().unwrap();
                let s = layout(&view, opened, false, &fit);
                (first_focus(&s, |_| true), focus_preference(&view, opened, &s, |_| true))
            };
            let (initial, preference) = focus(&w);
            let (initial, resume) = focus_after_redraw(true, None, false, initial, preference, None);
            assert_eq!(initial, Some(id::CHECK_AGAIN));
            detected(&mut w, detect, gh(GhSignIn::SignedOut), git(), EnvState::TokenShaped);
            let (first, preferred) = focus(&w);
            assert_eq!(focus_after_redraw(false, initial, true, first, preferred, resume), (ready, None), "{opened:?}");
        }
    }

    #[test]
    fn failed_checks_return_displaced_focus_to_the_edit() {
        use super::super::page::tests::fit;

        for (way, edit, fallback) in [(Way::Paste, id::TOKEN, id::TOKEN_LINK), (Way::Environment, id::NAME, id::BACK)] {
            for before in [edit, id::PRIMARY] {
                let (mut w, detect) = wizard(None, OPENED, false);
                detected(&mut w, detect, GhDetection::NotFound, GitDetection::NotFound, EnvState::TokenShaped);
                select(&mut w, way);
                let effects = if way == Way::Paste {
                    w.handle(Event::SubmitToken(cred::test_canary()))
                } else {
                    let effects = w.handle(Event::Primary);
                    let [Effect::ReadEnvironment { ticket, .. }] = effects.as_slice() else { panic!("expected a variable read") };
                    w.handle(Event::EnvironmentRead { ticket: *ticket, result: Ok(cred::test_canary()) })
                };
                let [Effect::Probe { ticket, .. }] = effects.as_slice() else { panic!("expected a sign-in check") };
                let view = w.view().unwrap();
                let checking = layout(&view, OPENED, false, &fit);
                assert!(!item(&checking, before).focusable());
                let preferred = focus_preference(&view, OPENED, &checking, |_| true);
                let (to, resume) = focus_after_redraw(false, Some(before), false, first_focus(&checking, |_| true), preferred, None);
                // The shared control layer focuses the first tab stop unless the wizard chooses another control.
                let focused = to.or(Some(fallback));
                w.handle(Event::Probed { ticket: *ticket, result: ProbeResult::Rejected });
                let view = w.view().unwrap();
                let rejected = layout(&view, OPENED, false, &fit);
                assert!(item(&rejected, focused.unwrap()).focusable());
                let preferred = focus_preference(&view, OPENED, &rejected, |_| true);
                assert_eq!(
                    focus_after_redraw(false, focused, true, first_focus(&rejected, |_| true), preferred, resume),
                    (Some(edit), None),
                    "{way:?}, previous control {before}"
                );
            }
        }
    }

    #[test]
    fn accepts_only_https_github_and_preserves_escaped_parts() {
        let token_page = fine_grained_token_url(Some(REPO));
        for url in [DEVICE_URL, token_page.as_str(), "https://GitHub.com:443/x", "https://github.com/"] {
            assert_eq!(github_url(url).as_deref(), Some(url));
        }
        assert_eq!(github_url("https://github.com/caf\u{e9}/a%2fb?x=[a]&y=%junk").as_deref(), Some("https://github.com/caf%C3%A9/a%2fb?x=%5Ba%5D&y=%25junk"),);
        for url in [
            "",
            "http://github.com/x",
            "https://example.com/x",
            "https://github.com.evil.com/x",
            "https://evilgithub.com/x",
            "https://github.com@evil.com/x",
            "https://user:pw@github.com/x",
            "https://github.com:443@evil.com/x",
            "https://github.com:444/x",
            "https://github.com./x",
            "https://github.com\\x",
            "https://github.com/x\\y",
            "https://github.com/two words",
            "https://github.com/x\u{a0}y",
            "https://github.com/\n",
            "https://github.com/\0",
            "https://github.com/\x7f",
            "https://github.com",
            "https://github.com?next=/a",
            "https://g\u{0456}thub.com/x",
            "//github.com/x",
            "file:///github.com/x",
            "javascript:alert(0)",
            "ms-settings:privacy",
        ] {
            assert!(github_url(url).is_none(), "accepted a disallowed URL: {url:?}");
        }
    }

    fn accepts(readable: Option<bool>) -> ProbeResult {
        ProbeResult::Accepted { login: "octocat".into(), can_read_repo: readable }
    }

    #[test]
    fn guarded_removal_reports_what_actually_happened() {
        use SavedTokenRemoval::{Failed, Kept, Removed};
        use std::cell::Cell;

        let token = cred::test_canary();
        for (case, expected_repo, read, probe, delete, cancelled, cancel_after_check, want) in [
            ("absent", None, Ok(false), None, None, false, false, Removed),
            ("read error", None, Err(io::ErrorKind::PermissionDenied), None, None, false, false, Failed),
            ("still works", None, Ok(true), Some(accepts(None)), None, false, false, Kept),
            ("deleted", None, Ok(true), Some(ProbeResult::Rejected), Some(Ok(true)), false, false, Removed),
            ("changed before delete", None, Ok(true), Some(ProbeResult::Rejected), Some(Ok(false)), false, false, Failed),
            ("delete error", None, Ok(true), Some(ProbeResult::Rejected), Some(Err(io::ErrorKind::PermissionDenied)), false, false, Failed),
            ("check failed", None, Ok(true), Some(ProbeResult::CouldNotCheck("Could not check the sign-in.".into())), None, false, false, Failed),
            ("repo denied", Some(REPO), Ok(true), Some(accepts(Some(false))), Some(Ok(true)), false, false, Removed),
            ("repo denied but token changed", Some(REPO), Ok(true), Some(accepts(Some(false))), Some(Ok(false)), false, false, Failed),
            (
                "repo denied but delete failed",
                Some(REPO),
                Ok(true),
                Some(accepts(Some(false))),
                Some(Err(io::ErrorKind::PermissionDenied)),
                false,
                false,
                Failed,
            ),
            ("repo readable", Some(REPO), Ok(true), Some(accepts(Some(true))), None, false, false, Kept),
            ("repo unreadability not proven", Some(REPO), Ok(true), Some(accepts(None)), None, false, false, Failed),
            ("repo check rejected token", Some(REPO), Ok(true), Some(ProbeResult::Rejected), None, false, false, Failed),
            ("cancel before read", None, Ok(true), None, None, true, false, Failed),
            ("cancel after check", None, Ok(true), Some(ProbeResult::Rejected), None, false, true, Failed),
            ("cancel before keep", None, Ok(true), Some(accepts(None)), None, false, true, Failed),
        ] {
            let reason = expected_repo.map_or(RemovalReason::Refused, |repo| RemovalReason::CannotReadRepository { repo: repo.into() });
            let inbox = Inbox::default();
            let cancel = AtomicBool::new(cancelled);
            let must_delete = delete.is_some();
            let did_read = Cell::new(false);
            let did_probe = Cell::new(false);
            let did_delete = Cell::new(false);
            let must_probe = probe.is_some();
            let result = remove_token_using(
                &reason,
                &inbox,
                &cancel,
                || {
                    did_read.set(true);
                    read.map(|exists| exists.then(|| Secret::new(token.expose()))).map_err(io::Error::from)
                },
                |checked, repo, flag| {
                    assert!(did_read.get(), "{case}: the saved credential must be read before the probe");
                    did_probe.set(true);
                    assert!(checked.expose() == token.expose());
                    assert_eq!(repo, expected_repo, "{case}");
                    flag.store(cancel_after_check, Ordering::Release);
                    probe.expect("unexpected probe")
                },
                |expected| {
                    assert!(did_probe.get(), "{case}: the saved credential must be checked before the compare and delete");
                    did_delete.set(true);
                    assert!(expected.expose() == token.expose());
                    delete.expect("unexpected delete").map_err(io::Error::from)
                },
            );
            assert_eq!(result, want, "{case}");
            assert_eq!(did_read.get(), !cancelled, "{case}");
            assert_eq!(did_probe.get(), must_probe, "{case}");
            assert_eq!(did_delete.get(), must_delete, "{case}");
            assert_eq!(inbox.lock().unwrap().changes.removed, matches!(delete, Some(Ok(true))), "{case}");
        }
    }

    #[test]
    fn allowed_github_links_go_to_the_app_launcher() {
        let launch = |url: &OsStr| {
            assert_eq!(url, OsStr::new("https://github.com/x%22y"));
            Ok(())
        };
        assert!(open_github_url_using("https://github.com/x\"y", launch));
        assert!(!open_github_url_using("https://github.com/", |_| Err(io::ErrorKind::NotFound.into())));
        assert!(!open_github_url_using("https://github.com.example/x", |_| panic!("a disallowed URL reached the launcher")));
    }

    #[test]
    fn removal_needs_the_exact_proof_that_was_consented_to() {
        use Removal::*;
        let cant_read = RemovalReason::CannotReadRepository { repo: REPO.into() };
        let refused = RemovalReason::Refused;
        let trouble = ProbeResult::CouldNotCheck("Could not connect to GitHub.".into());
        for (reason, repo, result, want) in [
            (&refused, None, ProbeResult::Rejected, Delete),
            (&refused, None, accepts(None), Keep),
            (&refused, None, trouble.clone(), Failed),
            (&refused, Some(REPO), ProbeResult::Rejected, Failed),
            (&cant_read, Some(REPO), accepts(Some(false)), Delete),
            (&cant_read, Some(REPO), accepts(Some(true)), Keep),
            (&cant_read, Some(REPO), accepts(None), Failed),
            (&cant_read, Some(REPO), ProbeResult::Rejected, Failed),
            (&cant_read, Some(REPO), trouble, Failed),
            (&cant_read, Some("owner/other"), accepts(Some(false)), Failed),
            (&cant_read, None, accepts(Some(false)), Failed),
        ] {
            assert_eq!(removal_decision(reason, repo, &result), want, "{reason:?} with {repo:?} and {result:?}");
        }
    }

    fn wizard(need: Option<Need>, opened: Opened, saved: bool) -> (Wizard, Ticket) {
        let (wizard, effects) = Wizard::open(need, opened, NAME, saved);
        let [Effect::Detect { ticket, .. }] = effects.as_slice() else { panic!("expected detection") };
        (wizard, *ticket)
    }

    fn select(wizard: &mut Wizard, way: Way) -> Vec<Effect> {
        wizard.handle(Event::Select(way));
        wizard.handle(Event::Next)
    }

    #[test]
    fn reply_router_echoes_the_active_ticket_and_drops_cancelled_or_closed_replies() {
        let (mut wizard, first) = wizard(None, OPENED, false);
        let effects = wizard.handle(Event::CheckAgain);
        let [Effect::CancelWork { ticket }, Effect::Detect { ticket: second, .. }] = effects.as_slice() else { panic!("expected a replaced ticket") };
        let mut router = Router::default();
        let cancelled = router.start(first).unwrap();
        assert!(router.publish(first, Work::Detect(NAME.into()).start_failed(first)));
        router.cancel(*ticket);
        assert!(cancelled.load(Ordering::Acquire));
        assert!(router.take().is_none());
        assert!(router.commit(&cancelled, |_| panic!("cancelled write ran")).is_none());

        let live = router.start(*second).unwrap();
        router.cancel(first);
        assert!(!live.load(Ordering::Acquire));
        assert!(!router.publish(first, Work::Detect(NAME.into()).start_failed(first)));
        assert!(router.publish(*second, Work::Detect(NAME.into()).start_failed(*second)));
        let reply = router.take().unwrap();
        assert!(matches!(reply, Event::Detected { ticket, .. } if ticket == *second));
        wizard.handle(reply);
        assert!(wizard.view().unwrap().status.is_none());

        let closing = router.start(first).unwrap();
        assert!(router.commit(&closing, |changes| changes.saved = true).is_some());
        assert!(router.publish(first, Work::Detect(NAME.into()).start_failed(first)));
        router.close();
        assert!(closing.load(Ordering::Acquire));
        assert!(router.changes.saved, "a completed credential write must still be reported");
        assert!(router.take().is_none());
        assert!(!router.publish(first, Work::Detect(NAME.into()).start_failed(first)));
        assert!(router.start(*second).is_none());
        assert!(router.commit(&closing, |_| panic!("a write ran after close")).is_none());
    }

    fn item(surface: &Surface, id: i32) -> &Item {
        surface.items.iter().find(|item| item.id == id).unwrap_or_else(|| panic!("missing wizard control {id}"))
    }

    fn overlaps([x, y, w, h]: [i32; 4], [a, b, aw, ah]: [i32; 4]) -> bool {
        x < a + aw && a < x + w && y < b + ah && b < y + h
    }

    fn surface(wizard: &Wizard, opened: Opened) -> Surface {
        let v = wizard.view().expect("an open wizard");
        let s = render(&v, opened, false, 96);
        paint::release();
        for (i, control) in s.items.iter().enumerate() {
            let [x, y, w, h] = control.at;
            assert!((500..=524).contains(&control.id));
            assert!(x >= 0 && y >= 0 && w > 0 && h > 0 && x + w <= super::super::page::ASK_W && y + h <= s.height);
            for other in &s.items[i + 1..] {
                assert_ne!(control.id, other.id);
                assert!(!overlaps(control.at, other.at), "overlap of {} and {}", control.id, other.id);
            }
        }
        assert_eq!(item(&s, id::STEP).text, v.step);
        assert_eq!(item(&s, id::HEADING).text, v.heading);
        assert_eq!(item(&s, id::TEXT).text, v.body);
        assert_eq!(item(&s, id::PRIMARY).text, v.footer.primary);
        assert_eq!(item(&s, id::PRIMARY).enabled, v.footer.primary_enabled);
        assert_eq!(s.items.iter().find(|i| i.id == id::BACK).map(|i| i.text.as_str()), v.footer.back);
        assert_eq!(s.items.iter().find(|i| i.id == id::CANCEL).map(|i| i.text.as_str()), v.footer.cancel);
        if !matches!(v.page, ViewPage::Choose { .. }) {
            assert!(s.height <= DETAILS_HEIGHT, "{} is {} DIPs", v.heading, s.height);
        }
        assert_eq!(s.items.iter().find(|i| i.id == id::NOTE).map(|i| i.text.as_str()), v.note.as_ref().map(|note| note.text.as_str()));
        if let Some(note) = &v.note {
            let mark = if note.kind == NoteKind::Lock { glyph::LOCK } else { glyph::INFO };
            assert!(s.decos.iter().any(|d| matches!(d, Deco::Glyph { ch, .. } if *ch == mark)));
        }
        if let Some(status) = &v.status {
            let i = item(&s, id::STATUS);
            assert_eq!(i.text, status.text);
            let (ink, mark) = match status.tone {
                StatusTone::Hint => (Role::Text2, None),
                StatusTone::Info => (Role::Text2, Some(glyph::INFO)),
                StatusTone::Busy => (Role::Text2, Some(glyph::SYNC)),
                StatusTone::Good => (Role::Text2, Some(glyph::OK)),
                StatusTone::Error => (Role::Err, Some(glyph::ERROR_BADGE)),
            };
            assert!(matches!(i.look, Look::Text { ink: shown, .. } if ink == shown));
            assert_eq!(
                s.decos.iter().find_map(|d| match d {
                    Deco::Glyph { at, ch, .. } if at[1] == i.at[1] => Some(*ch),
                    _ => None,
                }),
                mark
            );
        } else {
            assert!(!s.items.iter().any(|i| i.id == id::STATUS));
        }
        s
    }

    fn gh(sign_in: GhSignIn) -> GhDetection {
        GhDetection::Found { path: r"C:\Tools\gh.exe".into(), sign_in }
    }

    fn git() -> GitDetection {
        GitDetection::WithCredentialManager(r"C:\Tools\git.exe".into())
    }

    fn detected(wizard: &mut Wizard, ticket: Ticket, gh: GhDetection, git: GitDetection, state: EnvState) {
        wizard.handle(Event::Detected { ticket, detection: Detection { gh, git, env: EnvDetection { name: NAME.into(), state } } });
    }

    fn need(kind: NeedKind) -> Option<Need> {
        Some(Need { kind, repo: Some(REPO.into()) })
    }

    #[test]
    fn choose_maps_each_detection_state_to_selectable_rows() {
        let envs = [EnvState::Unset, EnvState::NotTokenShaped, EnvState::TokenShaped];
        let ghs = [GhDetection::NotFound, gh(GhSignIn::NotChecked), gh(GhSignIn::SignedOut), gh(GhSignIn::SignedIn)];
        let gits = [GitDetection::NotFound, GitDetection::WithoutHelper(r"C:\Tools\git.exe".into()), git()];
        let opened = Opened::ByItself;
        let (mut w, mut ticket) = wizard(need(NeedKind::NotFoundWithoutToken), opened, false);
        let first = surface(&w, opened);
        assert_eq!(first_focus(&first, |_| true), Some(id::CHECK_AGAIN));
        assert_eq!(item(&first, id::WAY_PASTE).look, Look::RadioDetail { on: true });
        assert!(!item(&first, id::WAY_GH).focusable());
        assert!(!item(&first, id::WAY_GIT).focusable());
        assert!(!item(&first, id::WAY_ENV).focusable());
        for gh in ghs {
            for git in &gits {
                for state in envs {
                    detected(&mut w, ticket, gh.clone(), git.clone(), state);
                    let s = surface(&w, opened);
                    let ViewPage::Choose { rows, prompt, check_again, .. } = w.view().unwrap().page else { panic!("expected choices") };
                    for (row, id) in rows.into_iter().zip([id::WAY_GH, id::WAY_GIT, id::WAY_ENV, id::WAY_PASTE]) {
                        assert_eq!(id::way(id), Some(row.way));
                        let i = item(&s, id);
                        assert_eq!(i.look, Look::RadioDetail { on: row.selected });
                        assert_eq!(i.focusable(), row.enabled);
                        assert_eq!(i.text, format!("{}\n{}", row.title, row.caption));
                    }
                    assert_eq!(item(&s, id::WAYS_LABEL).text, prompt);
                    assert_eq!(item(&s, id::CHECK_AGAIN).text, check_again);
                    assert!(!s.items.iter().any(|i| i.id == id::ENV_LINK));
                    let effects = w.handle(Event::CheckAgain);
                    let [Effect::Detect { ticket: next, .. }] = effects.as_slice() else { panic!("expected another detection") };
                    ticket = *next;
                }
            }
        }
    }

    #[test]
    fn gh_device_shows_only_a_device_code_and_finishes_after_the_probe() {
        let (mut w, detect) = wizard(need(NeedKind::NotFoundWithoutToken), OPENED, false);
        detected(&mut w, detect, gh(GhSignIn::SignedOut), GitDetection::NotFound, EnvState::Unset);
        let effects = select(&mut w, Way::GitHubCli);
        let [Effect::StartGh { ticket, .. }] = effects.as_slice() else { panic!("expected a device session") };
        let s = surface(&w, OPENED);
        assert_eq!(first_focus(&s, |_| true), Some(id::BACK));
        assert!(!s.items.iter().any(|i| i.id == id::CODE));
        assert!(item(&s, id::CAPTION).text.starts_with("Using "));
        w.handle(Event::Runner { ticket: *ticket, event: RunnerEvent::Code("A1B2-C3D4".into()) });
        let s = surface(&w, OPENED);
        assert_eq!(item(&s, id::CODE).text, "A1B2-C3D4");
        assert_eq!(item(&s, id::CODE).look, Look::Code);
        assert!(!item(&s, id::CODE).focusable());
        assert!(matches!(w.handle(Event::Primary).as_slice(), [Effect::CopyCode(_), Effect::OpenUrl(url)] if url == DEVICE_URL));
        let effects = w.handle(Event::Runner { ticket: *ticket, event: RunnerEvent::ExitedOk });
        let [Effect::Probe { ticket, .. }] = effects.as_slice() else { panic!("expected to verify the CLI sign-in") };
        assert!(!surface(&w, OPENED).items.iter().any(|i| i.id == id::CODE));
        w.handle(Event::Probed { ticket: *ticket, result: accepts(Some(true)) });
        let finish = surface(&w, OPENED);
        assert_eq!(first_focus(&finish, |_| true), Some(id::PRIMARY));
        assert!(matches!(w.view().unwrap().page, ViewPage::Finish));
        assert!(matches!(item(&finish, id::STATUS).look, Look::Text { .. }));
    }

    #[test]
    fn dismissing_the_gh_account_confirmation_keeps_the_saved_token() {
        let (mut w, detect) = wizard(need(NeedKind::TokenRefused), OPENED, true);
        detected(&mut w, detect, gh(GhSignIn::SignedIn), GitDetection::NotFound, EnvState::Unset);
        let effects = select(&mut w, Way::GitHubCli);
        let [Effect::Probe { ticket, .. }] = effects.as_slice() else { panic!("expected to verify the CLI sign-in") };
        assert!(w.handle(Event::Probed { ticket: *ticket, result: accepts(Some(true)) }).is_empty());

        let event = dismiss_event(&w.view().unwrap());
        assert!(matches!(w.handle(event).as_slice(), [Effect::Close]), "dismissal must close without requesting token removal");
        assert!(w.view().is_none());
    }

    #[test]
    fn gh_account_shows_why_a_saved_token_might_be_removed() {
        let (mut w, detect) = wizard(need(NeedKind::TokenRefused), OPENED, true);
        detected(&mut w, detect, gh(GhSignIn::SignedIn), GitDetection::NotFound, EnvState::Unset);
        let effects = select(&mut w, Way::GitHubCli);
        let [Effect::Probe { ticket, .. }] = effects.as_slice() else { panic!("expected to verify the CLI sign-in") };
        let s = surface(&w, OPENED);
        assert!(!s.items.iter().any(|i| [id::CAPTION, id::CODE, id::NOTE].contains(&i.id)));
        w.handle(Event::Probed { ticket: *ticket, result: accepts(Some(true)) });
        let s = surface(&w, OPENED);
        assert!(item(&s, id::NOTE).text.contains("will be removed"));
        let effects = w.handle(Event::Primary);
        let [Effect::RemoveSavedToken { ticket, reason: RemovalReason::Refused }] = effects.as_slice() else { panic!("expected removal after consent") };
        assert!(!item(&surface(&w, OPENED), id::PRIMARY).enabled);
        w.handle(Event::SavedTokenRemoved { ticket: *ticket, result: SavedTokenRemoval::Failed });
        assert_eq!(item(&surface(&w, OPENED), id::PRIMARY).text, "Try again");
    }

    #[test]
    fn git_page_shows_waiting_and_retry_without_an_edit() {
        let (mut w, detect) = wizard(None, OPENED, false);
        detected(&mut w, detect, GhDetection::NotFound, git(), EnvState::Unset);
        assert!(select(&mut w, Way::Git).is_empty());
        let ready = surface(&w, OPENED);
        assert_eq!(first_focus(&ready, |_| true), Some(id::PRIMARY));
        assert!(!ready.items.iter().any(|i| matches!(i.look, Look::Edit { .. })));
        let effects = w.handle(Event::Primary);
        let [Effect::StartGit { ticket, .. }] = effects.as_slice() else { panic!("expected a Git session") };
        assert!(!item(&surface(&w, OPENED), id::PRIMARY).enabled);
        w.handle(Event::Runner { ticket: *ticket, event: RunnerEvent::ExitedFailed });
        assert_eq!(item(&surface(&w, OPENED), id::PRIMARY).text, "Try again");
    }

    #[test]
    fn environment_page_keeps_the_name_and_maps_every_check_state() {
        for env in [EnvState::Unset, EnvState::NotTokenShaped, EnvState::TokenShaped] {
            let (mut w, detect) = wizard(None, OPENED, false);
            detected(&mut w, detect, GhDetection::NotFound, GitDetection::NotFound, env);
            assert!(select(&mut w, Way::Environment).is_empty());
            let s = surface(&w, OPENED);
            assert_eq!(first_focus(&s, |_| true), Some(id::NAME));
            assert_eq!(item(&s, id::NAME).look, Look::Edit { secret: false });
            assert_eq!(item(&s, id::NAME).text, NAME);
            assert_eq!(item(&s, id::PRIMARY).enabled, env == EnvState::TokenShaped);
            w.handle(Event::EnvironmentNameChanged("not valid".into()));
            assert_eq!(item(&surface(&w, OPENED), id::NAME).text, "not valid");
            let effects = w.handle(Event::EnvironmentNameChanged("BUILD_KEY".into()));
            let [Effect::DetectEnvironment { ticket, name }] = effects.as_slice() else { panic!("expected variable check") };
            assert!(!item(&surface(&w, OPENED), id::PRIMARY).enabled);
            w.handle(Event::EnvironmentDetected { ticket: *ticket, detection: EnvDetection { name: name.clone(), state: EnvState::TokenShaped } });
            let s = surface(&w, OPENED);
            assert_eq!(item(&s, id::NAME).text, "BUILD_KEY");
            assert!(item(&s, id::PRIMARY).enabled);
            w.handle(Event::Primary);
            assert!(!item(&surface(&w, OPENED), id::NAME).enabled);
        }
    }

    #[test]
    fn paste_has_a_masked_empty_edit_and_layout_for_failed_probes() {
        let (mut w, _) = wizard(need(NeedKind::NotFoundWithoutToken), OPENED, false);
        select(&mut w, Way::Paste);
        let ready = surface(&w, OPENED);
        assert_eq!(first_focus(&ready, |_| true), Some(id::TOKEN));
        assert_eq!(item(&ready, id::TOKEN).look, Look::Edit { secret: true });
        assert!(item(&ready, id::TOKEN).text.is_empty());
        assert!(item(&ready, id::TOKEN_LINK).focusable());
        for result in [ProbeResult::Rejected, accepts(Some(false))] {
            let effects = w.handle(Event::SubmitToken(cred::test_canary()));
            let [Effect::Probe { ticket, .. }] = effects.as_slice() else { panic!("expected to verify the token") };
            let s = surface(&w, OPENED);
            assert!(!item(&s, id::TOKEN).enabled);
            assert!(item(&s, id::TOKEN).text.is_empty());
            w.handle(Event::Probed { ticket: *ticket, result });
            let s = surface(&w, OPENED);
            assert!(item(&s, id::TOKEN).enabled);
            assert!(item(&s, id::TOKEN).text.is_empty());
        }
    }

    #[test]
    fn dismiss_is_cancel_except_on_finish_and_settings_does_not_recheck() {
        for (opened, want) in [(Opened::ByItself, "NotNow"), (Opened::ByButton, "Cancel")] {
            let (mut w, _) = wizard(need(NeedKind::NotFoundWithoutToken), opened, false);
            let event = dismiss_event(&w.view().unwrap());
            assert_eq!(event.to_string(), want);
            assert!(matches!(w.handle(event).last(), Some(Effect::Close)));
        }
        for target in [None, need(NeedKind::NotFoundWithoutToken)] {
            let repo = target.is_some();
            let (mut w, _) = wizard(target, OPENED, false);
            select(&mut w, Way::Paste);
            assert!(matches!(dismiss_event(&w.view().unwrap()), Event::Cancel));
            let effects = w.handle(Event::SubmitToken(cred::test_canary()));
            let [Effect::Probe { ticket, .. }] = effects.as_slice() else { panic!("expected to verify the token") };
            let effects = w.handle(Event::Probed { ticket: *ticket, result: accepts(repo.then_some(true)) });
            let [Effect::SaveToken { ticket, .. }] = effects.as_slice() else { panic!("expected to save the verified token") };
            w.handle(Event::TokenSaved { ticket: *ticket, ok: true });
            assert_eq!(surface(&w, OPENED).items.iter().any(|i| i.id == id::STATUS), repo);
            let event = dismiss_event(&w.view().unwrap());
            assert!(matches!(event, Event::Primary));
            let effects = w.handle(event);
            if repo {
                assert!(matches!(effects.as_slice(), [Effect::Close, Effect::Recheck]));
            } else {
                assert!(matches!(effects.as_slice(), [Effect::Close]));
            }
        }
    }
}
