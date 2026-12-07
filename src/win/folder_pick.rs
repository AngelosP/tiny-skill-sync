//! The Windows folder picker. It runs in a short-lived copy of this program, started with [`HELPER_FLAG`], because what
//! Windows loads for it stays loaded: in the tray it kept about 400 handles and 8.5 MB, and threads that kept waking it.
//! The copy writes its answer to a pipe and ends; the tray goes on handling its own messages while it waits.

use std::cell::Cell;
use std::ffi::{CStr, OsStr, OsString, c_void};
use std::mem::{offset_of, size_of, transmute};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::PathBuf;
use std::ptr::{NonNull, null_mut};

use windows_sys::Win32::Foundation::{
    ERROR_CANCELLED, FreeLibrary, HANDLE, HANDLE_FLAG_INHERIT, HMODULE, HWND, RPC_E_CHANGED_MODE, S_FALSE, S_OK, SetHandleInformation,
};
use windows_sys::Win32::Storage::FileSystem::WriteFile;
use windows_sys::Win32::System::Console::{GetStdHandle, STD_OUTPUT_HANDLE};
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
use windows_sys::Win32::System::Threading::TerminateProcess;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, IsWindowEnabled};
use windows_sys::Win32::UI::Shell::{FOS_FORCEFILESYSTEM, FOS_NOCHANGEDIR, FOS_PATHMUSTEXIST, FOS_PICKFOLDERS, SIGDN, SIGDN_FILESYSPATH};
use windows_sys::Win32::UI::WindowsAndMessaging::IsWindow;
use windows_sys::core::{GUID, HRESULT};

use super::proc::Helper;
use super::wide;

/// Starts this program as the folder picker. A tray started before an update replaced its exe starts the newer copy,
/// so the flag, its two arguments (the owner window as a decimal number, then the title) and the exit codes below never
/// change meaning.
const HELPER_FLAG: &str = "--choose-folder";
/// The answer is the chosen path, as UTF-16.
const EXIT_CHOSEN: u32 = 0;
/// No answer. The tray ending the helper reads the same.
const EXIT_CANCELLED: u32 = 1;
/// The answer is a message for the user, as UTF-16.
const EXIT_FAILED: u32 = 2;
/// The answer could not be written whole.
const EXIT_UNWRITTEN: u32 = 3;
const STOPPED: &str = "The folder picker stopped unexpectedly.";
/// The longest message from the helper that the tray shows, in UTF-16 units. Its own messages are one short sentence.
const MAX_MESSAGE: usize = 512;

const CANCELLED: HRESULT = (0x8007_0000 | (ERROR_CANCELLED & 0xFFFF)) as HRESULT;
const COINIT_APARTMENTTHREADED: u32 = 2;
const CLSCTX_INPROC_SERVER: u32 = 1;
const CLSID_FILE_OPEN_DIALOG: GUID = GUID::from_u128(0xdc1c5a9c_e88a_4dde_a5a1_60f82a20aef7);
const IID_FILE_OPEN_DIALOG: GUID = GUID::from_u128(0xd57c7288_d4ad_4768_be02_9d969532d960);

// ShObjIdl_core.h. Uncalled slots are opaque, but still occupy one pointer each.
#[repr(C)]
struct FileOpenDialogVtable {
    _query_interface: *const c_void,
    _add_ref: *const c_void,
    release: unsafe extern "system" fn(*mut FileOpenDialog) -> u32,
    show: unsafe extern "system" fn(*mut FileOpenDialog, HWND) -> HRESULT,
    _set_file_types: *const c_void,
    _set_file_type_index: *const c_void,
    _get_file_type_index: *const c_void,
    _advise: *const c_void,
    _unadvise: *const c_void,
    set_options: unsafe extern "system" fn(*mut FileOpenDialog, u32) -> HRESULT,
    get_options: unsafe extern "system" fn(*mut FileOpenDialog, *mut u32) -> HRESULT,
    _set_default_folder: *const c_void,
    _set_folder: *const c_void,
    _get_folder: *const c_void,
    _get_current_selection: *const c_void,
    _set_file_name: *const c_void,
    _get_file_name: *const c_void,
    set_title: unsafe extern "system" fn(*mut FileOpenDialog, *const u16) -> HRESULT,
    _set_ok_button_label: *const c_void,
    _set_file_name_label: *const c_void,
    get_result: unsafe extern "system" fn(*mut FileOpenDialog, *mut *mut ShellItem) -> HRESULT,
    _add_place: *const c_void,
    _set_default_extension: *const c_void,
    _close: *const c_void,
    _set_client_guid: *const c_void,
    _clear_client_data: *const c_void,
    _set_filter: *const c_void,
    _get_results: *const c_void,
    _get_selected_items: *const c_void,
}

#[repr(C)]
struct FileOpenDialog {
    vtable: *const FileOpenDialogVtable,
}

#[repr(C)]
struct ShellItemVtable {
    _query_interface: *const c_void,
    _add_ref: *const c_void,
    release: unsafe extern "system" fn(*mut ShellItem) -> u32,
    _bind_to_handler: *const c_void,
    _get_parent: *const c_void,
    get_display_name: unsafe extern "system" fn(*mut ShellItem, SIGDN, *mut *mut u16) -> HRESULT,
    _get_attributes: *const c_void,
    _compare: *const c_void,
}

#[repr(C)]
struct ShellItem {
    vtable: *const ShellItemVtable,
}

const _: () = {
    let slot = size_of::<*const c_void>();
    assert!(offset_of!(FileOpenDialogVtable, release) == 2 * slot);
    assert!(offset_of!(FileOpenDialogVtable, show) == 3 * slot);
    assert!(offset_of!(FileOpenDialogVtable, set_options) == 9 * slot);
    assert!(offset_of!(FileOpenDialogVtable, get_options) == 10 * slot);
    assert!(offset_of!(FileOpenDialogVtable, set_title) == 17 * slot);
    assert!(offset_of!(FileOpenDialogVtable, get_result) == 20 * slot);
    assert!(size_of::<FileOpenDialogVtable>() == 29 * slot);
    assert!(offset_of!(ShellItemVtable, release) == 2 * slot);
    assert!(offset_of!(ShellItemVtable, get_display_name) == 5 * slot);
    assert!(size_of::<ShellItemVtable>() == 8 * slot);
};

type Proc = unsafe extern "system" fn() -> isize;
type Initialize = unsafe extern "system" fn(*mut c_void, u32) -> HRESULT;
type Uninitialize = unsafe extern "system" fn();
type CreateInstance = unsafe extern "system" fn(*const GUID, *mut c_void, u32, *const GUID, *mut *mut c_void) -> HRESULT;
type TaskMemFree = unsafe extern "system" fn(*mut c_void);

struct Module(HMODULE);

impl Drop for Module {
    fn drop(&mut self) {
        unsafe { FreeLibrary(self.0) };
    }
}

struct Ole32 {
    initialize: Initialize,
    uninitialize: Uninitialize,
    create: CreateInstance,
    free: TaskMemFree,
    _module: Module,
}

impl Ole32 {
    fn load() -> Result<Self, &'static str> {
        let handle = unsafe { LoadLibraryExW(wide("ole32.dll").as_ptr(), null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32) };
        if handle.is_null() {
            return Err("Windows could not load the folder picker.");
        }
        let module = Module(handle);
        let get = |name: &CStr| unsafe { GetProcAddress(module.0, name.as_ptr().cast()) }.ok_or("Windows does not provide the folder picker.");
        // These four exports have the signatures declared by the Windows COM headers.
        unsafe {
            Ok(Self {
                initialize: transmute::<Proc, Initialize>(get(c"CoInitializeEx")?),
                uninitialize: transmute::<Proc, Uninitialize>(get(c"CoUninitialize")?),
                create: transmute::<Proc, CreateInstance>(get(c"CoCreateInstance")?),
                free: transmute::<Proc, TaskMemFree>(get(c"CoTaskMemFree")?),
                _module: module,
            })
        }
    }
}

struct Apartment<'a>(&'a Ole32);

impl<'a> Apartment<'a> {
    fn enter(ole: &'a Ole32) -> Result<Self, &'static str> {
        sta_result(unsafe { (ole.initialize)(null_mut(), COINIT_APARTMENTTHREADED) })?;
        Ok(Self(ole))
    }
}

impl Drop for Apartment<'_> {
    fn drop(&mut self) {
        unsafe { (self.0.uninitialize)() };
    }
}

fn sta_result(hr: HRESULT) -> Result<(), &'static str> {
    match hr {
        S_OK | S_FALSE => Ok(()),
        RPC_E_CHANGED_MODE => Err("The folder picker cannot open in the current Windows mode."),
        _ => Err("Windows could not start the folder picker."),
    }
}

fn show_result(hr: HRESULT) -> Result<bool, &'static str> {
    if hr == CANCELLED { Ok(false) } else { succeeded(hr, "Windows could not open the folder picker.").map(|()| true) }
}

fn succeeded(hr: HRESULT, error: &'static str) -> Result<(), &'static str> {
    if hr < 0 { Err(error) } else { Ok(()) }
}

struct Dialog(NonNull<FileOpenDialog>);

impl Dialog {
    fn create(ole: &Ole32) -> Result<Self, &'static str> {
        const ERROR: &str = "Windows could not create the folder picker.";
        let mut result = null_mut();
        let hr = unsafe { (ole.create)(&CLSID_FILE_OPEN_DIALOG, null_mut(), CLSCTX_INPROC_SERVER, &IID_FILE_OPEN_DIALOG, &mut result) };
        succeeded(hr, ERROR)?;
        NonNull::new(result.cast()).map(Self).ok_or(ERROR)
    }

    fn methods(&self) -> &FileOpenDialogVtable {
        // The successful COM call gave us a live interface, held until Release.
        unsafe { &*self.0.as_ref().vtable }
    }

    fn prepare(&self, title: &str) -> Result<(), &'static str> {
        const ERROR: &str = "Windows could not set up the folder picker.";
        let this = self.0.as_ptr();
        let methods = self.methods();
        let mut options = 0;
        unsafe {
            succeeded((methods.get_options)(this, &mut options), ERROR)?;
            options |= FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST | FOS_NOCHANGEDIR;
            succeeded((methods.set_options)(this, options), ERROR)?;
            succeeded((methods.set_title)(this, wide(title).as_ptr()), ERROR)
        }
    }

    fn show(&self, owner: HWND) -> Result<bool, &'static str> {
        // Show runs its own message loop until the picker closes.
        show_result(unsafe { (self.methods().show)(self.0.as_ptr(), owner) })
    }

    fn result(&self, ole: &Ole32) -> Result<PathBuf, &'static str> {
        const ERROR: &str = "Windows did not return the selected folder.";
        let mut item = null_mut();
        succeeded(unsafe { (self.methods().get_result)(self.0.as_ptr(), &mut item) }, ERROR)?;
        let item = Item(NonNull::new(item).ok_or(ERROR)?);
        item.path(ole)
    }
}

impl Drop for Dialog {
    fn drop(&mut self) {
        unsafe { (self.methods().release)(self.0.as_ptr()) };
    }
}

struct Item(NonNull<ShellItem>);

impl Item {
    fn methods(&self) -> &ShellItemVtable {
        unsafe { &*self.0.as_ref().vtable }
    }

    fn path(&self, ole: &Ole32) -> Result<PathBuf, &'static str> {
        const ERROR: &str = "Windows did not return a path for the selected folder.";
        let mut path = null_mut();
        succeeded(unsafe { (self.methods().get_display_name)(self.0.as_ptr(), SIGDN_FILESYSPATH, &mut path) }, ERROR)?;
        let path = TaskString { ptr: NonNull::new(path).ok_or(ERROR)?, ole };
        let ptr = path.ptr.as_ptr();
        // GetDisplayName returns a NUL-terminated UTF-16 buffer owned by the task allocator.
        let len = (0..).take_while(|&index| unsafe { *ptr.add(index) } != 0).count();
        if len == 0 {
            return Err(ERROR);
        }
        let name = OsString::from_wide(unsafe { std::slice::from_raw_parts(ptr, len) });
        Ok(PathBuf::from(name))
    }
}

impl Drop for Item {
    fn drop(&mut self) {
        unsafe { (self.methods().release)(self.0.as_ptr()) };
    }
}

struct TaskString<'a> {
    ptr: NonNull<u16>,
    ole: &'a Ole32,
}

impl Drop for TaskString<'_> {
    fn drop(&mut self) {
        unsafe { (self.ole.free)(self.ptr.as_ptr().cast()) };
    }
}

/// Runs the folder picker when this process was started as its helper: the exit code, or `None` for any other start.
/// The answer goes to the output the tray gave it.
pub(super) fn helper(args: &[String]) -> Option<i32> {
    let (flag, rest) = args.split_first()?;
    if flag != HELPER_FLAG {
        return None;
    }
    let out = unsafe { GetStdHandle(STD_OUTPUT_HANDLE) };
    // A program started from the picker must not keep the tray's pipe open.
    unsafe { SetHandleInformation(out, HANDLE_FLAG_INHERIT, 0) };
    let code = match parse(rest) {
        None => reply(out, EXIT_FAILED, "The folder picker was started incorrectly.".encode_utf16()),
        Some((owner, _)) if unsafe { IsWindow(owner) } == 0 => EXIT_CANCELLED,
        Some((owner, title)) => match pick(owner, title) {
            Ok(Some(path)) => reply(out, EXIT_CHOSEN, path.as_os_str().encode_wide()),
            Ok(None) => EXIT_CANCELLED,
            Err(error) => reply(out, EXIT_FAILED, error.encode_utf16()),
        },
    };
    Some(code as i32)
}

fn parse(args: &[String]) -> Option<(HWND, &str)> {
    let [owner, title] = args else { return None };
    Some((owner.parse::<usize>().ok()? as HWND, title))
}

/// Writes the whole answer at once. Neither end of the pipe waits, so an answer that does not fit fails here instead of
/// leaving this copy stuck.
fn reply(out: HANDLE, code: u32, units: impl Iterator<Item = u16>) -> u32 {
    let bytes: Vec<u8> = units.flat_map(u16::to_le_bytes).collect();
    let mut written = 0;
    let ok = unsafe { WriteFile(out, bytes.as_ptr(), bytes.len() as u32, &mut written, null_mut()) } != 0;
    if ok && written as usize == bytes.len() { code } else { EXIT_UNWRITTEN }
}

fn pick(owner: HWND, title: &str) -> Result<Option<PathBuf>, &'static str> {
    let ole = Ole32::load()?;
    let _apartment = Apartment::enter(&ole)?;
    let dialog = Dialog::create(&ole)?;
    dialog.prepare(title)?;
    // The tray disabled its window while this copy started. Show disables an enabled owner itself, and enables it and
    // gives it back the focus when the picker closes.
    unsafe { EnableWindow(owner, 1) };
    if !dialog.show(owner)? {
        return Ok(None);
    }
    Ok(Some(dialog.result(&ole)?))
}

#[derive(Clone, Copy)]
struct Waiting {
    process: HANDLE,
    exited: bool,
}

thread_local! {
    static ACTIVE: Cell<Option<Waiting>> = const { Cell::new(None) };
}

struct ClearActive;

impl Drop for ClearActive {
    fn drop(&mut self) {
        ACTIVE.with(|slot| slot.set(None));
    }
}

/// The open picker's process, for the tray's message loop to wait on until it ends.
pub(super) fn waiting() -> Option<HANDLE> {
    ACTIVE.with(Cell::get).filter(|w| !w.exited).map(|w| w.process)
}

/// Whether a handle Windows signalled was the picker's process ending. The loop waiting for it may then return.
pub(super) fn signalled(handle: HANDLE) -> bool {
    ACTIVE.with(|slot| match slot.get() {
        Some(w) if w.process == handle => {
            slot.set(Some(Waiting { exited: true, ..w }));
            true
        }
        _ => false,
    })
}

/// Lets the owning window close first: an open picker is ended, which reads as Cancel.
pub(super) fn close_active() {
    if let Some(process) = waiting() {
        unsafe { TerminateProcess(process, EXIT_CANCELLED) };
    }
}

/// Asks for a folder in a helper copy of this program. `pump` runs the tray's messages until its test is true, so the
/// tray goes on working while the picker is open. Cancel is `Ok(None)`.
pub(super) fn choose(owner: HWND, title: &str, pump: impl FnOnce(&dyn Fn() -> bool)) -> Result<Option<PathBuf>, String> {
    if ACTIVE.with(Cell::get).is_some() {
        return Err("A folder picker is already open.".into());
    }
    // Nothing typed reaches the owner while the helper starts. The picker enables it again as it opens.
    unsafe { EnableWindow(owner, 0) };
    let answer = ask(owner, title, pump);
    // A helper that failed or was ended could not enable it.
    if unsafe { IsWindow(owner) } != 0 && unsafe { IsWindowEnabled(owner) } == 0 {
        unsafe { EnableWindow(owner, 1) };
    }
    answer
}

fn ask(owner: HWND, title: &str, pump: impl FnOnce(&dyn Fn() -> bool)) -> Result<Option<PathBuf>, String> {
    let window = (owner as usize).to_string();
    let helper = Helper::start(&[OsStr::new(HELPER_FLAG), OsStr::new(&window), OsStr::new(title)]).map_err(|_| "Windows could not start the folder picker.")?;
    ACTIVE.with(|slot| slot.set(Some(Waiting { process: helper.handle(), exited: false })));
    let finished = {
        let _clear = ClearActive;
        pump(&|| ACTIVE.with(Cell::get).is_none_or(|w| w.exited));
        helper.finish()
    };
    let (code, bytes) = finished.ok_or(STOPPED)?;
    outcome(code, &bytes)
}

/// What the helper's exit code and answer mean. A chosen path must be whole: absolute, and without a NUL.
fn outcome(code: u32, bytes: &[u8]) -> Result<Option<PathBuf>, String> {
    let units: Vec<u16> = if bytes.len() % 2 == 0 { bytes.chunks_exact(2).map(|pair| u16::from_le_bytes([pair[0], pair[1]])).collect() } else { Vec::new() };
    match code {
        EXIT_CANCELLED => Ok(None),
        EXIT_CHOSEN if !units.is_empty() && !units.contains(&0) => {
            let path = PathBuf::from(OsString::from_wide(&units));
            if path.is_absolute() { Ok(Some(path)) } else { Err(STOPPED.into()) }
        }
        EXIT_FAILED if (1..=MAX_MESSAGE).contains(&units.len()) => Err(String::from_utf16_lossy(&units)),
        _ => Err(STOPPED.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(text: &str) -> Vec<u8> {
        text.encode_utf16().flat_map(u16::to_le_bytes).collect()
    }

    #[test]
    fn the_helper_takes_exactly_an_owner_number_and_a_title() {
        let args = |list: &[&str]| list.iter().map(|arg| arg.to_string()).collect::<Vec<_>>();
        assert_eq!(parse(&args(&["4721", "Choose folder for Skills"])), Some((4721 as HWND, "Choose folder for Skills")));
        assert_eq!(parse(&args(&["4721"])), None);
        assert_eq!(parse(&args(&["4721", "Choose folder for Skills", "extra"])), None);
        assert_eq!(parse(&args(&["window", "Choose folder for Skills"])), None);
    }

    #[test]
    fn the_helper_answer_is_a_whole_path_a_cancel_or_a_message() {
        // A tray older or newer than its helper reads the same exit codes: 0 chosen, 1 cancelled, 2 a message.
        let path = "C:\\Users\\Zo\u{eb}\\\u{6280}\u{80fd} \u{1F600}\\skills";
        assert_eq!(outcome(0, &answer(path)), Ok(Some(PathBuf::from(path))));
        assert_eq!(outcome(1, &[]), Ok(None));
        assert_eq!(outcome(1, &answer(path)), Ok(None), "the tray ended a helper that was about to exit");
        let message = "Windows could not open the folder picker.";
        assert_eq!(outcome(2, &answer(message)), Err(message.to_string()));
        let longest = "m".repeat(512);
        assert_eq!(outcome(2, &answer(&longest)), Err(longest.clone()));
        let mut cut = answer(path);
        cut.pop();
        for (code, bytes) in [
            (0, Vec::new()),
            (0, cut),
            (0, answer("C:\\chosen\0skills")),
            (0, answer("chosen\\skills")),
            (2, Vec::new()),
            (2, answer(&format!("{longest}m"))),
            (3, answer(path)),
            (0xC000_0005, Vec::new()),
        ] {
            assert_eq!(outcome(code, &bytes), Err(STOPPED.to_string()), "exit code {code:#x} with {} bytes", bytes.len());
        }
    }

    #[test]
    fn a_picker_that_ends_without_an_answer_leaves_its_window_usable() {
        use windows_sys::Win32::Foundation::WAIT_OBJECT_0;
        use windows_sys::Win32::System::Threading::WaitForSingleObject;
        use windows_sys::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow};

        let owner =
            unsafe { CreateWindowExW(0, wide("STATIC").as_ptr(), std::ptr::null(), 0, 0, 0, 10, 10, null_mut(), null_mut(), null_mut(), std::ptr::null()) };
        assert!(!owner.is_null());
        let pump = |done: &dyn Fn() -> bool| {
            while !done() {
                let process = waiting().expect("the picker is waited on until it ends");
                assert_eq!(unsafe { WaitForSingleObject(process, 10_000) }, WAIT_OBJECT_0);
                assert!(signalled(process));
            }
        };
        // The helper is this test program, which does not know the picker's flag and ends at once.
        assert_eq!(choose(owner, "Choose folder for Skills", pump), Err(STOPPED.to_string()));
        assert_ne!(unsafe { IsWindowEnabled(owner) }, 0, "the window is enabled again");
        assert_eq!(waiting(), None);

        ACTIVE.with(|slot| slot.set(Some(Waiting { process: 0x7c as HANDLE, exited: false })));
        let _clear = ClearActive;
        let refused = choose(owner, "Choose folder for Agents", |_: &dyn Fn() -> bool| panic!("a second picker must not start"));
        assert_eq!(refused, Err("A folder picker is already open.".to_string()));
        assert_ne!(unsafe { IsWindowEnabled(owner) }, 0, "a refused picker leaves the window alone");
        unsafe { DestroyWindow(owner) };
    }

    #[test]
    fn an_ended_picker_is_no_longer_waited_on() {
        let process = 0x7c as HANDLE;
        ACTIVE.with(|slot| slot.set(Some(Waiting { process, exited: false })));
        let _clear = ClearActive;
        assert!(!signalled(0x80 as HANDLE), "another handle is the tray's own");
        assert_eq!(waiting(), Some(process));
        assert!(signalled(process));
        assert_eq!(waiting(), None, "a signalled process stays signalled, so waiting on it again would spin");
    }

    #[test]
    fn folder_picker_cancel_is_not_a_failure() {
        assert_eq!(show_result(S_OK), Ok(true));
        assert_eq!(show_result(0x8007_04C7_u32 as HRESULT), Ok(false));
        assert!(show_result(0x8000_4005_u32 as HRESULT).is_err());
    }

    #[test]
    fn sta_can_be_entered_twice_but_not_from_a_different_apartment() {
        assert_eq!(sta_result(S_OK), Ok(()));
        assert_eq!(sta_result(S_FALSE), Ok(()));
        assert_eq!(sta_result(RPC_E_CHANGED_MODE), Err("The folder picker cannot open in the current Windows mode."));
        assert!(sta_result(0x8000_4005_u32 as HRESULT).is_err());
    }
}
