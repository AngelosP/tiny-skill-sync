//! The Windows folder picker, loaded only when it is requested on the UI thread.

use std::cell::Cell;
use std::ffi::{CStr, OsString, c_void};
use std::mem::{offset_of, size_of, transmute};
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;
use std::ptr::{NonNull, null_mut};

use windows_sys::Win32::Foundation::{ERROR_CANCELLED, FreeLibrary, HMODULE, HWND, RPC_E_CHANGED_MODE, S_FALSE, S_OK};
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
use windows_sys::Win32::UI::Shell::{FOS_FORCEFILESYSTEM, FOS_NOCHANGEDIR, FOS_PATHMUSTEXIST, FOS_PICKFOLDERS, SIGDN, SIGDN_FILESYSPATH};
use windows_sys::core::{GUID, HRESULT};

use super::wide;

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
    close: unsafe extern "system" fn(*mut FileOpenDialog, HRESULT) -> HRESULT,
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
    assert!(offset_of!(FileOpenDialogVtable, close) == 23 * slot);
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
        let this = self.0.as_ptr();
        let hr = {
            ACTIVE.with(|slot| slot.set(Some(Showing { dialog: self.0, close_sent: false })));
            let _clear = ClearActive;
            // Show runs its own loop. The pointer remains live and Close may be called on this thread.
            unsafe { (self.methods().show)(this, owner) }
        };
        show_result(hr)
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

#[derive(Clone, Copy)]
struct Showing {
    dialog: NonNull<FileOpenDialog>,
    close_sent: bool,
}

thread_local! {
    static ACTIVE: Cell<Option<Showing>> = const { Cell::new(None) };
}

struct ClearActive;

impl Drop for ClearActive {
    fn drop(&mut self) {
        ACTIVE.with(|slot| slot.set(None));
    }
}

/// Lets the owning modal cancel the folder picker first, if Show is still running.
pub(super) fn close_active() {
    let Some(mut active) = ACTIVE.with(Cell::get).filter(|active| !active.close_sent) else { return };
    active.close_sent = true;
    ACTIVE.with(|slot| slot.set(Some(active)));
    let dialog = active.dialog.as_ptr();
    if unsafe { ((*(*dialog).vtable).close)(dialog, CANCELLED) } < 0 {
        // Close can pump messages itself. Suppress reentry, but let a later Quit retry a failed Close.
        active.close_sent = false;
        ACTIVE.with(|slot| slot.set(Some(active)));
    }
}

/// Choose a folder on the calling UI thread. Cancel is distinct from a Windows error.
pub fn choose(owner: HWND, title: &str) -> Result<Option<PathBuf>, String> {
    choose_while(owner, title, || true)
}

/// The owner may have been cancelled if COM pumped messages during setup, before Close was available.
pub(super) fn choose_while(owner: HWND, title: &str, still_open: impl FnOnce() -> bool) -> Result<Option<PathBuf>, String> {
    if ACTIVE.with(Cell::get).is_some() {
        return Err("A folder picker is already open.".into());
    }
    let ole = Ole32::load()?;
    let _apartment = Apartment::enter(&ole)?;
    let dialog = Dialog::create(&ole)?;
    dialog.prepare(title)?;
    if !still_open() || !dialog.show(owner)? {
        return Ok(None);
    }
    Ok(Some(dialog.result(&ole)?))
}

#[cfg(test)]
mod tests {
    use super::*;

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
