//! Starting other programs: the GitHub CLI for its token, Copilot for plugins, File Explorer, verified tray updates and
//! this program again as a helper for the folder picker.
//! Captured commands run in jobs, so an ended or stopped command cannot leave helpers holding its pipes.
//!
//! Programs are started with `CreateProcessW` rather than `std::process`, which costs the tray exe about 60 KB.

use std::ffi::{OsStr, OsString, c_void};
use std::io;
use std::mem::{size_of, size_of_val, zeroed};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{Builder, JoinHandle};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::ERROR_NO_DATA;
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_BROKEN_PIPE, GENERIC_READ, HANDLE, HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE, SetHandleInformation, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
use windows_sys::Win32::Storage::FileSystem::WriteFile;
use windows_sys::Win32::Storage::FileSystem::{CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING, ReadFile};
use windows_sys::Win32::System::IO::CancelSynchronousIo;
use windows_sys::Win32::System::Pipes::CreatePipe;
use windows_sys::Win32::System::Pipes::{PIPE_NOWAIT, PeekNamedPipe, SetNamedPipeHandleState};
use windows_sys::Win32::System::SystemInformation::{GetSystemDirectoryW, GetSystemWindowsDirectoryW};
use windows_sys::Win32::System::Threading::{
    BELOW_NORMAL_PRIORITY_CLASS, CREATE_NO_WINDOW, CREATE_UNICODE_ENVIRONMENT, CreateProcessW, DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT,
    GetExitCodeProcess, IO_COUNTERS, InitializeProcThreadAttributeList, PROC_THREAD_ATTRIBUTE_HANDLE_LIST, PROC_THREAD_ATTRIBUTE_JOB_LIST, PROCESS_INFORMATION,
    STARTF_USESTDHANDLES, STARTUPINFOEXW, TerminateProcess, UpdateProcThreadAttribute, WaitForSingleObject,
};

use super::{wide, wide_os};
use crate::secret::Secret;

pub const GH_TIMEOUT: Duration = Duration::from_secs(5);
/// Without `--hostname`, gh answers for whichever host it considers the default (`GH_HOST`, or the only host it is signed
/// in to), and that token would then be sent to github.com.
const TOKEN_ARGS: [&str; 4] = ["auth", "token", "--hostname", "github.com"];
pub(super) const NO_CWD_EXE_LOOKUP: (&str, &str) = ("NoDefaultCurrentDirectoryInExePath", "1");
const GH_ENV: [(&str, &str); 4] = [("GH_PROMPT_DISABLED", "1"), ("GH_NO_UPDATE_NOTIFIER", "1"), ("NO_COLOR", "1"), NO_CWD_EXE_LOOKUP];
const MAX_OUTPUT: usize = 64 * 1024;

struct Owned(HANDLE);

// SAFETY: a kernel handle may be used and closed from any thread.
unsafe impl Send for Owned {}

impl Drop for Owned {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

fn last() -> io::Error {
    io::Error::last_os_error()
}

// These are the kernel32 job APIs and the layout of JOBOBJECT_EXTENDED_LIMIT_INFORMATION.
// The two imports do not need a new dependency or a change to the crate's Windows features.
#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateJobObjectW(attributes: *const SECURITY_ATTRIBUTES, name: *const u16) -> HANDLE;
    fn SetInformationJobObject(job: HANDLE, class: i32, limits: *const c_void, size: u32) -> i32;
}

#[repr(C)]
struct BasicLimits {
    user_time: [i64; 2],
    flags: u32,
    working_set: [usize; 2],
    active_processes: u32,
    affinity: usize,
    priority: u32,
    scheduling_class: u32,
}

#[repr(C)]
struct JobLimits {
    basic: BasicLimits,
    io: IO_COUNTERS,
    memory: [usize; 4],
}

const JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK: u32 = 0x1000;

/// `extra` adds job limits, such as letting what the child starts leave the job.
fn kill_on_close_job(extra: u32) -> io::Result<Owned> {
    const JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE: u32 = 0x2000;
    const JOB_OBJECT_EXTENDED_LIMIT_INFORMATION: i32 = 9;
    let handle = unsafe { CreateJobObjectW(null(), null()) };
    if handle.is_null() {
        return Err(last());
    }
    let job = Owned(handle);
    // SAFETY: the C structure contains only integer fields.
    let mut limits: JobLimits = unsafe { zeroed() };
    limits.basic.flags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | extra;
    if unsafe { SetInformationJobObject(job.0, JOB_OBJECT_EXTENDED_LIMIT_INFORMATION, (&raw const limits).cast(), size_of_val(&limits) as u32) } == 0 {
        return Err(last());
    }
    Ok(job)
}

/// Finds a program by name and returns only its exit code and stdout.
#[cfg(test)]
fn run_capture(program: &str, args: &[&str], env: &[(&str, &str)], timeout: Duration) -> io::Result<Option<(u32, Vec<u8>)>> {
    let path = find(program)?;
    let dir = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let options = CaptureOptions { dir, env, below_normal: false };
    match capture(&path, args, options, timeout, &AtomicBool::new(false)) {
        Ok(result) => Ok(Some((result.code, result.stdout))),
        Err(e) if e.kind() == io::ErrorKind::TimedOut => Ok(None),
        Err(e) => Err(e),
    }
}

pub(super) struct Captured {
    pub code: u32,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub stdout_cut: bool,
}

pub(super) struct CaptureOptions<'a> {
    pub dir: &'a Path,
    pub env: &'a [(&'a str, &'a str)],
    pub below_normal: bool,
}

/// Runs exactly this executable, with NUL stdin and separate, continuously drained output pipes.
pub(super) fn capture(path: &Path, args: &[&str], options: CaptureOptions<'_>, timeout: Duration, cancel: &AtomicBool) -> io::Result<Captured> {
    capture_with_exit_hook(path, args, options, timeout, cancel, inherited_env, || {})
}

fn capture_with_exit_hook(
    path: &Path,
    args: &[&str],
    options: CaptureOptions<'_>,
    timeout: Duration,
    cancel: &AtomicBool,
    make_env: impl FnOnce(&[(&str, &str)]) -> Vec<u16>,
    after_exit: impl FnOnce(),
) -> io::Result<Captured> {
    check_cancel(cancel)?;
    let args: Vec<&OsStr> = args.iter().map(OsStr::new).collect();
    let mut line = command_line(path, &args)?;
    let block = make_env(options.env);
    let inherit = SECURITY_ATTRIBUTES { nLength: size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: null_mut(), bInheritHandle: 1 };
    let (stdout, out) = pipe(&inherit, 0)?;
    let (stderr, err) = pipe(&inherit, 0)?;
    let nul = wide("NUL");
    let nul = unsafe { CreateFileW(nul.as_ptr(), GENERIC_READ, FILE_SHARE_READ | FILE_SHARE_WRITE, &inherit, OPEN_EXISTING, 0, null_mut()) };
    if nul == INVALID_HANDLE_VALUE {
        return Err(last());
    }
    let nul = Owned(nul);
    let job = kill_on_close_job(0)?;
    check_cancel(cancel)?;
    let process = create(path, &mut line, Some(&block), Some(options.dir), Some(([nul.0, out.0, err.0], job.0)), options.below_normal)?;
    drop((out, err, nul));
    let mut readers = [None, None];
    let exited = (|| {
        let start = Instant::now();
        for (reader, read) in readers.iter_mut().zip([stdout, stderr]) {
            *reader = Some(Builder::new().spawn(move || read_some(read))?);
        }
        loop {
            check_cancel(cancel)?;
            let ms = timeout.saturating_sub(start.elapsed()).as_millis();
            if ms == 0 {
                return Err(io::ErrorKind::TimedOut.into());
            }
            match unsafe { WaitForSingleObject(process.0, ms.min(50) as u32) } {
                WAIT_OBJECT_0 => break,
                WAIT_TIMEOUT => continue,
                _ => return Err(last()),
            }
        }
        let mut code = 0;
        if unsafe { GetExitCodeProcess(process.0, &mut code) } == 0 {
            return Err(last());
        }
        after_exit();
        Ok(code)
    })();
    // Only the job owns the tree. Close it before joining so a grandchild cannot keep a pipe open.
    drop(job);
    let deadline = Instant::now() + Duration::from_secs(1);
    let [out, err] = readers.map(|reader| read_result(reader, deadline));
    // A late cancel must not hide a completed command from verification.
    let code = exited?;
    let (stdout, stdout_cut) = out?;
    Ok(Captured { code, stdout, stderr: err?.0, stdout_cut })
}

fn check_cancel(cancel: &AtomicBool) -> io::Result<()> {
    if cancel.load(Ordering::Relaxed) { Err(io::ErrorKind::Interrupted.into()) } else { Ok(()) }
}

/// The read end stays here and the write end is for the child. `size` 0 is the Windows default.
fn pipe(inherit: &SECURITY_ATTRIBUTES, size: u32) -> io::Result<(Owned, Owned)> {
    let (mut read, mut write) = (null_mut(), null_mut());
    if unsafe { CreatePipe(&mut read, &mut write, inherit, size) } == 0 {
        return Err(last());
    }
    let (read, write) = (Owned(read), Owned(write));
    if unsafe { SetHandleInformation(read.0, HANDLE_FLAG_INHERIT, 0) } == 0 { Err(last()) } else { Ok((read, write)) }
}

pub(super) fn windows_dir() -> io::Result<PathBuf> {
    system_dir(GetSystemWindowsDirectoryW).ok_or_else(last)
}

/// A separate environment for each child: never change the app's environment.
pub(super) fn signin_env(vars: impl Iterator<Item = (OsString, OsString)>, gh_login: bool) -> Vec<u16> {
    let keep = |(name, value): &(OsString, OsString)| {
        let name = name.to_string_lossy().to_ascii_uppercase();
        let name = name.as_str();
        !(matches!(name, "GIT_ASKPASS" | "SSH_ASKPASS" | "GIT_DIR" | "GH_DEBUG")
            || ["GIT_TRACE", "GCM_TRACE", "GIT_CONFIG_"].iter().any(|prefix| name.starts_with(prefix))
            || (gh_login && matches!(name, "GH_TOKEN" | "GITHUB_TOKEN"))
            || (!gh_login && name == "GCM_INTERACTIVE" && value.eq_ignore_ascii_case(OsStr::new("never"))))
    };
    let git_env = [("GIT_TERMINAL_PROMPT", "0"), NO_CWD_EXE_LOOKUP];
    env_block(vars.filter(keep), if gh_login { &GH_ENV } else { &git_env })
}

/// Reads Git's credential configuration on the worker, without starting a credential helper.
pub(super) fn git_credential_config_at(path: &Path, cancel: &AtomicBool) -> io::Result<Captured> {
    check_cancel(cancel)?;
    let deadline = Instant::now() + GH_TIMEOUT;
    let dir = windows_dir()?;
    let env = signin_env(std::env::vars_os(), false);
    let mut stream = Streaming::start(path, &["config", "--get-regexp", "^credential"], &dir, &env, None, deadline)?;
    let mut stdout = Vec::new();
    loop {
        check_cancel(cancel)?;
        match stream.poll(|pipe, bytes| {
            if pipe == StreamPipe::Stdout {
                stdout.extend_from_slice(bytes);
            }
        })? {
            StreamStatus::Running => std::thread::sleep(Duration::from_millis(10)),
            StreamStatus::Exited(code) => return Ok(Captured { code, stdout, stderr: Vec::new(), stdout_cut: false }),
            StreamStatus::TimedOut => return Err(io::ErrorKind::TimedOut.into()),
            StreamStatus::Stopped => return Err(io::ErrorKind::BrokenPipe.into()),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum StreamPipe {
    Stdout,
    Stderr,
}

pub(super) enum StreamStatus {
    Running,
    Exited(u32),
    TimedOut,
    Stopped,
}

/// A bounded child session. Only the caller's poll drives it; there are no reader threads or waits.
pub(super) struct Streaming {
    child: Option<StreamChild>,
    deadline: Instant,
}

struct StreamChild {
    _job: Owned,
    process: Owned,
    pipes: [(Owned, usize); 2],
}

impl Streaming {
    pub(super) fn start(path: &Path, args: &[&str], dir: &Path, env: &[u16], stdin: Option<&[u8]>, deadline: Instant) -> io::Result<Self> {
        if !path.is_absolute() || !dir.is_absolute() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let args: Vec<&OsStr> = args.iter().map(OsStr::new).collect();
        let mut line = command_line(path, &args)?;
        let inherit = SECURITY_ATTRIBUTES { nLength: size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: null_mut(), bInheritHandle: 1 };
        let (stdout, out) = pipe(&inherit, 0)?;
        let (stderr, err) = pipe(&inherit, 0)?;
        pipe_nowait(&stdout)?;
        pipe_nowait(&stderr)?;
        let input = closed_stdin(&inherit, stdin.unwrap_or_default())?;
        let job = kill_on_close_job(0)?;
        let process = create(path, &mut line, Some(env), Some(dir), Some(([input.0, out.0, err.0], job.0)), false)?;
        drop((input, out, err));
        Ok(Self { child: Some(StreamChild { _job: job, process, pipes: [(stdout, MAX_OUTPUT), (stderr, MAX_OUTPUT)] }), deadline })
    }

    /// Delivers only new bytes. On a terminal result, including an I/O error, all handles are released.
    pub(super) fn poll(&mut self, recv: impl FnMut(StreamPipe, &[u8])) -> io::Result<StreamStatus> {
        let Some(child) = &mut self.child else { return Ok(StreamStatus::Stopped) };
        let status = if Instant::now() >= self.deadline { Ok(StreamStatus::TimedOut) } else { child.poll(recv) };
        if !matches!(status, Ok(StreamStatus::Running)) {
            self.stop();
        }
        status
    }

    pub(super) fn stop(&mut self) {
        self.child = None;
    }
}

impl Drop for Streaming {
    fn drop(&mut self) {
        self.stop();
    }
}

impl StreamChild {
    fn poll(&mut self, mut recv: impl FnMut(StreamPipe, &[u8])) -> io::Result<StreamStatus> {
        // Check before draining so a writer that exits during the drain gets one final poll.
        let status = match unsafe { WaitForSingleObject(self.process.0, 0) } {
            WAIT_OBJECT_0 => {
                let mut code = 0;
                if unsafe { GetExitCodeProcess(self.process.0, &mut code) } == 0 {
                    return Err(last());
                }
                StreamStatus::Exited(code)
            }
            WAIT_TIMEOUT => StreamStatus::Running,
            _ => return Err(last()),
        };
        for ((pipe, remaining), which) in self.pipes.iter_mut().zip([StreamPipe::Stdout, StreamPipe::Stderr]) {
            drain_nowait(pipe, remaining, |bytes| recv(which, bytes))?;
        }
        Ok(status)
    }
}

fn pipe_nowait(pipe: &Owned) -> io::Result<()> {
    // Windows implements anonymous pipes as byte-mode named pipes. Set wait mode only on our ends.
    if unsafe { SetNamedPipeHandleState(pipe.0, &PIPE_NOWAIT, null(), null()) } == 0 { Err(last()) } else { Ok(()) }
}

fn closed_stdin(inherit: &SECURITY_ATTRIBUTES, bytes: &[u8]) -> io::Result<Owned> {
    if bytes.len() > MAX_OUTPUT {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let (mut read, mut write) = (null_mut(), null_mut());
    let len = bytes.len() as u32;
    if unsafe { CreatePipe(&mut read, &mut write, inherit, len) } == 0 {
        return Err(last());
    }
    let (read, write) = (Owned(read), Owned(write));
    if !bytes.is_empty() {
        pipe_nowait(&write)?;
        let mut written = 0;
        if unsafe { WriteFile(write.0, bytes.as_ptr(), len, &mut written, null_mut()) } == 0 {
            return Err(last());
        }
        if written != len {
            return Err(io::ErrorKind::WriteZero.into());
        }
    }
    // The writer is closed before launch, so a child can read to EOF without any help from the timer.
    Ok(read)
}

fn drain_nowait(pipe: &Owned, remaining: &mut usize, mut recv: impl FnMut(&[u8])) -> io::Result<()> {
    let mut buf = [0u8; 8192];
    while *remaining > 0 {
        let len = buf.len().min(*remaining) as u32;
        let mut got = 0;
        if unsafe { ReadFile(pipe.0, buf.as_mut_ptr(), len, &mut got, null_mut()) } == 0 {
            return empty_pipe();
        }
        if got == 0 {
            return Ok(());
        }
        let bytes = &mut buf[..got as usize];
        *remaining -= bytes.len();
        recv(bytes);
        wipe_pipe_bytes(bytes);
    }
    // An exact-size stream is fine; fail closed if there is another byte, without reading it.
    let mut available = 0;
    if unsafe { PeekNamedPipe(pipe.0, null_mut(), 0, null_mut(), &mut available, null_mut()) } == 0 {
        return empty_pipe();
    }
    if available > 0 { Err(io::ErrorKind::InvalidData.into()) } else { Ok(()) }
}

fn empty_pipe() -> io::Result<()> {
    let error = last();
    match error.raw_os_error().map(|n| n as u32) {
        Some(ERROR_NO_DATA | ERROR_BROKEN_PIPE) => Ok(()),
        _ => Err(error),
    }
}

pub(super) fn wipe_pipe_bytes(bytes: &mut [u8]) {
    for byte in bytes {
        unsafe { std::ptr::write_volatile(byte, 0) };
    }
    std::sync::atomic::compiler_fence(Ordering::SeqCst);
}

/// Starts File Explorer on a folder or a web address, without waiting. Explorer is taken from the Windows folder, never
/// from `PATH`. Started as a process, so no COM is needed on this thread.
pub fn explorer(arg: &OsStr) -> io::Result<()> {
    let exe = system_dir(GetSystemWindowsDirectoryW).ok_or_else(last)?.join("explorer.exe");
    let mut line = command_line(&exe, &[arg])?;
    create(&exe, &mut line, None, None, None, false).map(drop)
}

/// A program that was started and left to run. Dropping this closes the handle, not the program.
pub struct Started(Owned);

impl Started {
    /// Waits up to `wait` for the program to end: its exit code if it did, `None` while it still runs.
    pub fn ended_within(&self, wait: Duration) -> Option<u32> {
        let ms = wait.as_millis().min(u128::from(u32::MAX - 1)) as u32;
        let mut code = 0u32;
        (unsafe { WaitForSingleObject(self.0.0, ms) } == WAIT_OBJECT_0 && unsafe { GetExitCodeProcess(self.0.0, &mut code) } != 0).then_some(code)
    }

    /// Ends the program and waits a moment for it to be gone.
    pub fn stop(&self) {
        unsafe { TerminateProcess(self.0.0, 1) };
        self.ended_within(Duration::from_secs(5));
    }
}

/// Starts `program`, which the caller holds open after proving it is the program it means, and does not wait. The
/// program gets this process's environment and current folder, and no handles.
pub fn start(program: &Path, args: &[&OsStr]) -> io::Result<Started> {
    let mut line = command_line(program, args)?;
    create(program, &mut line, None, None, None, false).map(Started)
}

/// This program started again to do one thing away from the tray, such as showing a Windows dialog, and to write its
/// answer to its output. It gets only that pipe, and its job ends it if the tray goes; what it starts may leave the job.
pub(super) struct Helper {
    process: Owned,
    output: Owned,
    _job: Owned,
}

impl Helper {
    pub(super) fn start(args: &[&OsStr]) -> io::Result<Self> {
        let exe = std::env::current_exe()?;
        let mut line = command_line(&exe, args)?;
        let inherit = SECURITY_ATTRIBUTES { nLength: size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: null_mut(), bInheritHandle: 1 };
        // The pipe holds the whole answer, and neither end waits: the helper's write is all or a failure it can see.
        let (output, out) = pipe(&inherit, MAX_OUTPUT as u32)?;
        pipe_nowait(&output)?;
        pipe_nowait(&out)?;
        let job = kill_on_close_job(JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK)?;
        let process = create(&exe, &mut line, None, None, Some(([null_mut(), out.0, null_mut()], job.0)), false)?;
        drop(out);
        Ok(Self { process, output, _job: job })
    }

    /// Signalled when the helper has ended.
    pub(super) fn handle(&self) -> HANDLE {
        self.process.0
    }

    /// Ends the helper if it still runs, with exit code 1, then its exit code and what it wrote. `None` when either
    /// cannot be known.
    pub(super) fn finish(self) -> Option<(u32, Vec<u8>)> {
        if unsafe { WaitForSingleObject(self.process.0, 0) } != WAIT_OBJECT_0 {
            unsafe { TerminateProcess(self.process.0, 1) };
            if unsafe { WaitForSingleObject(self.process.0, 2000) } != WAIT_OBJECT_0 {
                return None;
            }
        }
        let mut code = 0;
        if unsafe { GetExitCodeProcess(self.process.0, &mut code) } == 0 {
            return None;
        }
        let mut bytes = Vec::new();
        let mut remaining = MAX_OUTPUT;
        drain_nowait(&self.output, &mut remaining, |chunk| bytes.extend_from_slice(chunk)).ok()?;
        Some((code, bytes))
    }
}

type Stream = io::Result<(Vec<u8>, bool)>;

fn read_some(h: Owned) -> Stream {
    let mut buf = [0u8; 8192];
    let mut bytes = Vec::new();
    let mut clipped = false;
    loop {
        let mut got = 0;
        if unsafe { ReadFile(h.0, buf.as_mut_ptr(), buf.len() as u32, &mut got, null_mut()) } == 0 {
            let e = last();
            if e.raw_os_error() != Some(ERROR_BROKEN_PIPE as i32) {
                return Err(e);
            }
            break;
        }
        let got = got as usize;
        if got == 0 {
            break;
        }
        let keep = got.min(MAX_OUTPUT - bytes.len());
        clipped |= keep != got;
        bytes.extend_from_slice(&buf[..keep]);
    }
    Ok((bytes, clipped))
}

fn read_result(reader: Option<JoinHandle<Stream>>, deadline: Instant) -> Stream {
    let reader = reader.ok_or(io::ErrorKind::BrokenPipe)?;
    let handle = reader.as_raw_handle();
    let ms = deadline.saturating_duration_since(Instant::now()).as_millis() as u32;
    if unsafe { WaitForSingleObject(handle, ms) } != WAIT_OBJECT_0 {
        // Defensive fallback for an unexpectedly retained pipe. Never join a busy reader indefinitely.
        unsafe { CancelSynchronousIo(handle) };
        if unsafe { WaitForSingleObject(handle, 100) } != WAIT_OBJECT_0 {
            return Err(io::ErrorKind::TimedOut.into());
        }
    }
    reader.join().map_err(|_| io::ErrorKind::BrokenPipe)?
}

/// The handle list limits inheritance; the job list assigns membership before any child code runs. A null standard
/// handle is passed as null and not inherited.
fn create(
    program: &Path,
    line: &mut [u16],
    env: Option<&[u16]>,
    dir: Option<&Path>,
    captured: Option<([HANDLE; 3], HANDLE)>,
    below_normal: bool,
) -> io::Result<Owned> {
    let app = wide_os(program.as_os_str());
    // SAFETY: plain integers and pointers, for which all-zero is a valid value.
    let mut si: STARTUPINFOEXW = unsafe { zeroed() };
    si.StartupInfo.cb = size_of_val(&si.StartupInfo) as u32;
    let mut flags = CREATE_NO_WINDOW | CREATE_UNICODE_ENVIRONMENT;
    if below_normal {
        flags |= BELOW_NORMAL_PRIORITY_CLASS;
    }
    let mut list_mem: Vec<usize> = Vec::new();
    // The attribute list keeps a pointer to this array until it is deleted. The list may not hold a null handle.
    let mut inherited: [HANDLE; 3] = [null_mut(); 3];
    let mut count = 0;
    if let Some((handles, job)) = &captured {
        si.StartupInfo.cb = size_of_val(&si) as u32;
        si.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        [si.StartupInfo.hStdInput, si.StartupInfo.hStdOutput, si.StartupInfo.hStdError] = *handles;
        for &handle in handles.iter().filter(|h| !h.is_null()) {
            inherited[count] = handle;
            count += 1;
        }
        let mut size = 0usize;
        unsafe { InitializeProcThreadAttributeList(null_mut(), 2, 0, &mut size) };
        list_mem = vec![0; size.div_ceil(size_of::<usize>())];
        let list = list_mem.as_mut_ptr().cast();
        if unsafe { InitializeProcThreadAttributeList(list, 2, 0, &mut size) } == 0 {
            return Err(last());
        }
        si.lpAttributeList = list;
        for (kind, ptr, bytes) in [
            (PROC_THREAD_ATTRIBUTE_HANDLE_LIST, inherited.as_ptr(), count * size_of::<HANDLE>()),
            (PROC_THREAD_ATTRIBUTE_JOB_LIST, job as *const HANDLE, size_of_val(job)),
        ] {
            if unsafe { UpdateProcThreadAttribute(list, 0, kind as usize, ptr.cast(), bytes, null_mut(), null()) } == 0 {
                let e = last();
                unsafe { DeleteProcThreadAttributeList(list) };
                return Err(e);
            }
        }
        flags |= EXTENDED_STARTUPINFO_PRESENT;
    }
    let mut pi: PROCESS_INFORMATION = unsafe { zeroed() };
    let environment = env.map_or(null(), |e| e.as_ptr().cast());
    let inherit = i32::from(captured.is_some());
    let directory = dir.map(|p| wide_os(p.as_os_str()));
    let current = directory.as_ref().map_or(null(), |d| d.as_ptr());
    let ok = unsafe { CreateProcessW(app.as_ptr(), line.as_mut_ptr(), null(), null(), inherit, flags, environment, current, (&raw const si).cast(), &mut pi) };
    let failed = (ok == 0).then(last);
    if !si.lpAttributeList.is_null() {
        unsafe { DeleteProcThreadAttributeList(si.lpAttributeList) };
    }
    drop(list_mem);
    if let Some(e) = failed {
        return Err(e);
    }
    unsafe { CloseHandle(pi.hThread) };
    Ok(Owned(pi.hProcess))
}

fn system_dir(get: unsafe extern "system" fn(*mut u16, u32) -> u32) -> Option<PathBuf> {
    let mut buf = [0u16; 260];
    let n = unsafe { get(buf.as_mut_ptr(), buf.len() as u32) } as usize;
    (n > 0 && n < buf.len()).then(|| PathBuf::from(OsString::from_wide(&buf[..n])))
}

/// Finds a program given by name: see `candidates`.
fn find(name: &str) -> io::Result<PathBuf> {
    let app_dir = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf));
    let system: Vec<PathBuf> = [system_dir(GetSystemDirectoryW), system_dir(GetSystemWindowsDirectoryW)].into_iter().flatten().collect();
    let path = std::env::var_os("PATH");
    let found = candidates(name, app_dir.as_deref(), &system, path.as_deref()).into_iter().find(|p| p.is_file());
    found.ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("{name} was not found")))
}

/// Executable paths for Settings and Sign-in programs. Tests can pass these values directly.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tools {
    /// GitHub CLI executable, if found.
    pub gh: Option<PathBuf>,
    /// Git executable, if requested and found.
    pub git: Option<PathBuf>,
}

impl Tools {
    /// The one environment-based resolver for Wiring and the existing GitHub CLI fallback. It honors
    /// `TSS_GH_EXE` and `TSS_GIT_EXE` only with a nonempty `TSS_HOME`; a bad override never falls back
    /// to a real tool. The token fallback passes `false` so it does not look for Git.
    pub fn from_env(include_git: bool) -> Self {
        resolve_tools(include_git, |name| std::env::var_os(name), |name| find(name).ok(), Path::is_file)
    }
}

fn resolve_tools(include_git: bool, env: impl Fn(&str) -> Option<OsString>, find: impl Fn(&str) -> Option<PathBuf>, is_file: impl Fn(&Path) -> bool) -> Tools {
    let isolated = env("TSS_HOME").is_some_and(|home| !home.is_empty());
    let path = |name, override_name| {
        if let Some(path) = isolated.then(|| env(override_name)).flatten() {
            let path = PathBuf::from(path);
            return (path.is_absolute() && is_file(&path)).then_some(path);
        }
        find(name)
    };
    Tools { gh: path("gh", "TSS_GH_EXE"), git: if include_git { path("git", "TSS_GIT_EXE") } else { None } }
}

/// Where a program is looked for, in order: the app's own folder (except Git), the Windows folders, then each
/// absolute folder on `PATH`. Never the current folder. `.exe` is added when the name has no extension.
fn candidates(name: &str, app_dir: Option<&Path>, system: &[PathBuf], path: Option<&OsStr>) -> Vec<PathBuf> {
    let file = if Path::new(name).extension().is_some() { name.to_string() } else { format!("{name}.exe") };
    let app_dir = app_dir.filter(|_| !file.eq_ignore_ascii_case("git.exe"));
    let on_path = path.map(|p| std::env::split_paths(p).filter(|d| d.is_absolute()).collect::<Vec<_>>()).unwrap_or_default();
    app_dir.into_iter().chain(system.iter().map(PathBuf::as_path)).chain(on_path.iter().map(PathBuf::as_path)).map(|d| d.join(&file)).collect()
}

/// The program in quotes, then each argument, in quotes only when it is empty or has a space or a tab: `cmd /C` needs
/// its switch bare. Backslashes before a closing quote are doubled, so they stay backslashes. An argument with a `"` is
/// refused: nothing here needs one.
fn command_line(program: &Path, args: &[&OsStr]) -> io::Result<Vec<u16>> {
    const QUOTE: u16 = b'"' as u16;
    let mut line = vec![QUOTE];
    line.extend(program.as_os_str().encode_wide());
    line.push(QUOTE);
    for arg in args {
        let units: Vec<u16> = arg.encode_wide().collect();
        if units.contains(&QUOTE) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "an argument has a quote in it"));
        }
        line.push(b' ' as u16);
        let quoted = units.is_empty() || units.iter().any(|&u| u == b' ' as u16 || u == b'\t' as u16);
        if quoted {
            line.push(QUOTE);
        }
        line.extend(&units);
        if quoted {
            let backslashes = units.iter().rev().take_while(|&&u| u == b'\\' as u16).count();
            line.extend(std::iter::repeat_n(b'\\' as u16, backslashes));
            line.push(QUOTE);
        }
    }
    line.push(0);
    Ok(line)
}

/// `vars` with `set` in place of any variable of the same name (case does not matter), sorted by name as Windows
/// expects: each `NAME=value` ends in a NUL, and the block in another.
fn env_block(vars: impl Iterator<Item = (OsString, OsString)>, set: &[(&str, &str)]) -> Vec<u16> {
    let key = |k: &OsStr| k.to_string_lossy().to_uppercase();
    let replaced = |k: &OsStr| set.iter().any(|(s, _)| s.to_uppercase() == key(k));
    let mut all: Vec<(String, Vec<u16>)> = vars
        .filter(|(k, _)| !replaced(k))
        .map(|(k, v)| (key(&k), k.encode_wide().chain([b'=' as u16]).chain(v.encode_wide()).collect()))
        .chain(set.iter().map(|(k, v)| (k.to_uppercase(), format!("{k}={v}").encode_utf16().collect())))
        .collect();
    all.sort_by(|a, b| a.0.cmp(&b.0));
    let mut block: Vec<u16> = all.into_iter().flat_map(|(_, entry)| entry.into_iter().chain([0])).collect();
    if block.is_empty() {
        block.push(0);
    }
    block.push(0);
    block
}

fn inherited_env(set: &[(&str, &str)]) -> Vec<u16> {
    env_block(std::env::vars_os(), set)
}

fn gh_token_env(vars: impl Iterator<Item = (OsString, OsString)>, set: &[(&str, &str)]) -> Vec<u16> {
    let stored_only = vars.filter(|(name, _)| !name.eq_ignore_ascii_case(OsStr::new("GH_TOKEN")) && !name.eq_ignore_ascii_case(OsStr::new("GITHUB_TOKEN")));
    env_block(stored_only, set)
}

/// The token from `gh auth token` output: one line of printable ASCII.
pub fn parse_token_output(out: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(out).ok()?.trim();
    let ok = !text.is_empty() && text.len() <= 512 && text.bytes().all(|b| b.is_ascii_graphic());
    ok.then(|| text.to_string())
}

/// What Settings can learn from the existing `gh auth token` command without parsing error text.
pub(super) enum GhTokenRead {
    /// The command returned a token for github.com. GitHub has not checked it yet.
    Token(Secret),
    /// The command reported a nonzero exit code.
    SignedOut,
    /// The command succeeded but returned no usable text.
    NoToken,
}

/// Settings and the fallback read the GitHub CLI's stored sign-in, not its token overrides. Both use the explicit
/// path and the same five-second timeout. The result does not report raw command output.
pub(super) fn gh_token_at(path: &Path, cancel: &AtomicBool) -> io::Result<GhTokenRead> {
    let dir = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let options = CaptureOptions { dir, env: &GH_ENV, below_normal: false };
    let result = capture_with_exit_hook(path, &TOKEN_ARGS, options, GH_TIMEOUT, cancel, |set| gh_token_env(std::env::vars_os(), set), || {})?;
    Ok(if result.code == 0 {
        parse_token_output(&result.stdout).map_or(GhTokenRead::NoToken, |text| GhTokenRead::Token(Secret::new(text)))
    } else {
        GhTokenRead::SignedOut
    })
}

/// The error text is plain words for the status line; it never contains the token.
pub fn gh_token() -> Result<Secret, String> {
    let tools = Tools::from_env(false);
    let not_found = || "the GitHub CLI (gh) was not found".to_string();
    let path = tools.gh.as_deref().ok_or_else(not_found)?;
    match gh_token_at(path, &AtomicBool::new(false)) {
        Ok(GhTokenRead::Token(token)) => Ok(token),
        Ok(GhTokenRead::NoToken) => Err("the GitHub CLI (gh) returned no token".to_string()),
        Ok(GhTokenRead::SignedOut) => Err("the GitHub CLI (gh) is installed but not signed in; run: gh auth login".to_string()),
        Err(e) if e.kind() == io::ErrorKind::TimedOut => Err("the GitHub CLI (gh) did not answer within 5 seconds".to_string()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Err(not_found()),
        Err(e) => Err(format!("the GitHub CLI (gh) could not be started: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use windows_sys::Win32::System::Threading::GetPriorityClass;

    use super::*;

    fn line_of(program: &str, args: &[&str]) -> io::Result<String> {
        let args: Vec<&OsStr> = args.iter().map(OsStr::new).collect();
        let line = command_line(Path::new(program), &args)?;
        Ok(String::from_utf16_lossy(&line[..line.len() - 1]))
    }

    #[test]
    fn output_is_accepted_only_when_it_looks_like_a_token() {
        assert_eq!(parse_token_output(b"gho_abc123\r\n").as_deref(), Some("gho_abc123"));
        assert_eq!(parse_token_output(b""), None);
        assert_eq!(parse_token_output(b"two\nlines"), None);
        assert_eq!(parse_token_output(b"has space"), None);
        assert_eq!(parse_token_output(&[0xff, 0xfe]), None);
        assert_eq!(parse_token_output("é".as_bytes()), None);
        assert_eq!(parse_token_output("a".repeat(513).as_bytes()), None);
    }

    #[test]
    fn the_token_asked_for_is_always_the_one_for_github_com() {
        assert_eq!(line_of(r"C:\gh\gh.exe", &TOKEN_ARGS).unwrap(), r#""C:\gh\gh.exe" auth token --hostname github.com"#);
        let set = String::from_utf16_lossy(&env_block(std::iter::empty(), &GH_ENV));
        assert_eq!(set, "GH_NO_UPDATE_NOTIFIER=1\0GH_PROMPT_DISABLED=1\0NoDefaultCurrentDirectoryInExePath=1\0NO_COLOR=1\0\0");
    }

    #[test]
    fn gh_token_child_inherits_environment_without_token_overrides() {
        let keep = [("Path", r"C:\tools"), ("USERPROFILE", r"C:\fixture"), ("GH_DEBUG", "api"), ("GIT_TRACE", "1"), ("GH_TOKEN_OTHER", "keep")];
        for (gh, github) in [("GH_TOKEN", "GITHUB_TOKEN"), ("gh_token", "github_token"), ("gH_ToKeN", "GitHub_Token")] {
            let vars = keep.into_iter().chain([(gh, "ignore this value"), (github, "ignore this value"), ("gh_prompt_disabled", "0")]);
            let block = gh_token_env(vars.map(|(key, value)| (key.into(), value.into())), &GH_ENV);
            let block = String::from_utf16(&block).unwrap();
            let entries: Vec<_> = block.split('\0').filter_map(|entry| entry.split_once('=')).collect();
            for name in [gh, github] {
                assert!(!entries.iter().any(|(key, _)| key.eq_ignore_ascii_case(name)), "{name} reached the GitHub CLI child");
            }
            for entry in keep.into_iter().chain(GH_ENV) {
                assert!(entries.contains(&entry), "{} was not preserved or set", entry.0);
            }
        }
    }

    #[test]
    fn arguments_are_quoted_only_when_they_need_it_and_a_quote_is_refused() {
        let got = line_of(r"C:\Program Files\x.exe", &["/C", "a b", "", r"C:\my dir\", r"C:\plain\"]).unwrap();
        assert_eq!(got, r#""C:\Program Files\x.exe" /C "a b" "" "C:\my dir\\" C:\plain\"#);
        assert_eq!(line_of("x.exe", &["say \"hi\""]).unwrap_err().kind(), io::ErrorKind::InvalidInput);
    }

    #[test]
    fn a_program_is_looked_for_beside_the_app_then_in_windows_then_on_path_but_never_in_the_current_folder() {
        let system = [PathBuf::from(r"C:\Windows\System32"), PathBuf::from(r"C:\Windows")];
        let path = OsStr::new(r"C:\tools;.;relative\bin;;D:\more");
        let got = candidates("gh", Some(Path::new(r"C:\app")), &system, Some(path));
        let want = [r"C:\app\gh.exe", r"C:\Windows\System32\gh.exe", r"C:\Windows\gh.exe", r"C:\tools\gh.exe", r"D:\more\gh.exe"];
        assert_eq!(got, want.map(PathBuf::from));
        assert_eq!(candidates("run.cmd", None, &[], Some(OsStr::new(r"C:\t"))), [PathBuf::from(r"C:\t\run.cmd")], "an extension is kept");
    }

    #[test]
    fn git_lookup_skips_the_app_folder_but_keeps_windows_and_absolute_path() {
        let system = [PathBuf::from(r"C:\Windows\System32"), PathBuf::from(r"C:\Windows")];
        let path = OsStr::new(r"C:\tools;.;relative\bin;;D:\more");
        for (name, exe) in [("git", "git.exe"), ("GIT.EXE", "GIT.EXE")] {
            let got = candidates(name, Some(Path::new(r"C:\Downloads")), &system, Some(path));
            let want = [r"C:\Windows\System32", r"C:\Windows", r"C:\tools", r"D:\more"].map(|dir| Path::new(dir).join(exe));
            assert_eq!(got, want);
        }
    }

    #[test]
    fn signin_tool_paths_ignore_overrides_without_tss_home() {
        let regular = |name: &str| Some(PathBuf::from(format!(r"C:\tools\{name}.exe")));
        for (home, expected) in [(None, "tools"), (Some(""), "tools"), (Some(r"C:\sandbox"), "fakes")] {
            let env = |name: &str| match name {
                "TSS_HOME" => home.map(OsString::from),
                "TSS_GH_EXE" => Some(OsString::from(r"C:\fakes\gh.exe")),
                "TSS_GIT_EXE" => Some(OsString::from(r"C:\fakes\git.exe")),
                _ => None,
            };
            let tools = resolve_tools(true, env, regular, |_| true);
            assert_eq!(tools.gh, Some(PathBuf::from(format!(r"C:\{expected}\gh.exe"))));
            assert_eq!(tools.git, Some(PathBuf::from(format!(r"C:\{expected}\git.exe"))));
        }
    }

    #[test]
    fn signin_tool_paths_do_not_fall_back_for_a_bad_override() {
        let env = |name: &str| match name {
            "TSS_HOME" => Some(OsString::from(r"C:\sandbox")),
            "TSS_GH_EXE" => Some(OsString::from(r"C:\missing\gh.exe")),
            "TSS_GIT_EXE" => Some(OsString::from(r"relative\git.exe")),
            _ => None,
        };
        let tools = resolve_tools(true, env, |_| panic!("a bad override must not look up a real program"), |path| path.is_relative());
        assert_eq!(tools, Tools::default());
    }

    #[test]
    fn the_signin_token_fallback_does_not_search_for_git() {
        let gh = PathBuf::from(r"C:\tools\gh.exe");
        let tools = resolve_tools(
            false,
            |_| None,
            |name| {
                assert_eq!(name, "gh");
                Some(gh.clone())
            },
            |_| false,
        );
        assert_eq!(tools, Tools { gh: Some(gh), git: None });
    }

    #[test]
    fn the_childs_environment_is_ours_with_the_settings_in_place_sorted_by_name() {
        let ours = [("Path", r"C:\x"), ("no_color", "0"), ("=C:", r"C:\here"), ("alpha", "1")].map(|(k, v)| (OsString::from(k), OsString::from(v)));
        let block = env_block(ours.into_iter(), &[("NO_COLOR", "1"), ("GH_X", "1")]);
        assert_eq!(String::from_utf16_lossy(&block), "=C:=C:\\here\0alpha=1\0GH_X=1\0NO_COLOR=1\0Path=C:\\x\0\0");
        assert_eq!(env_block(std::iter::empty(), &[]), [0, 0], "an empty block is two NULs");
    }

    #[test]
    fn a_command_that_finishes_returns_its_exit_code_output_and_environment() {
        let (code, out) = run_capture("cmd", &["/C", "echo %TSS_PROC_TEST%"], &[("TSS_PROC_TEST", "hello")], Duration::from_secs(10)).unwrap().unwrap();
        assert_eq!(code, 0);
        assert_eq!(String::from_utf8_lossy(&out).trim(), "hello");
        let (code, _) = run_capture("cmd", &["/C", "exit 3"], &[], Duration::from_secs(10)).unwrap().unwrap();
        assert_eq!(code, 3);
    }

    #[test]
    fn a_command_that_hangs_is_killed_at_the_deadline() {
        let start = Instant::now();
        assert!(run_capture("cmd", &["/C", "ping -n 30 127.0.0.1 >nul"], &[], Duration::from_millis(300)).unwrap().is_none());
        assert!(start.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn a_timed_out_child_cannot_leave_its_grandchild_running() {
        let base = std::env::var_os("TSS_TEST_ROOT").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("target"));
        let dir = base.join(format!("tss-it-proc-tree-{}", crate::fsx::unique_suffix()));
        std::fs::create_dir_all(&dir).unwrap();
        let dir = std::path::absolute(dir).unwrap();
        let script = dir.join("grandchild.cmd");
        std::fs::write(&script, b"@echo off\r\necho ready >\"%TSS_PROC_DIR%\\ready\"\r\n\"%SystemRoot%\\System32\\ping.exe\" -n 4 127.0.0.1 >nul\r\necho escaped >\"%TSS_PROC_DIR%\\escaped\"\r\n").unwrap();
        let launch = format!(r#"cmd.exe /D /C call "{}""#, script.display());
        let start = Instant::now();
        let result = run_capture(
            "cmd",
            &["/D", "/C", "%TSS_PROC_LAUNCH%"],
            &[("TSS_PROC_LAUNCH", &launch), ("TSS_PROC_DIR", dir.to_str().unwrap())],
            Duration::from_millis(1800),
        );
        std::thread::sleep(Duration::from_secs(5).saturating_sub(start.elapsed()));
        let (ready, escaped) = (dir.join("ready").is_file(), dir.join("escaped").is_file());
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(result.unwrap().is_none(), "the parent must time out");
        assert!(ready, "the grandchild ran before the timeout");
        assert!(!escaped, "the grandchild survived and ran after the timeout");
    }

    #[test]
    fn capturing_starts_in_the_given_working_folder() {
        let dir = system_dir(GetSystemDirectoryW).unwrap();
        let cmd = dir.join("cmd.exe");
        let options = CaptureOptions { dir: &dir, env: &[], below_normal: false };
        let out = capture(&cmd, &["/D", "/U", "/C", "cd"], options, Duration::from_secs(10), &AtomicBool::new(false)).unwrap();
        assert_eq!(out.code, 0);
        let units: Vec<u16> = out.stdout.chunks_exact(2).map(|pair| u16::from_le_bytes([pair[0], pair[1]])).collect();
        let got = String::from_utf16(&units).unwrap();
        assert!(crate::win::fs::same_win_name(got.trim(), dir.to_str().unwrap()), "{got:?} is not {dir:?}");
    }

    #[test]
    fn a_child_requested_below_normal_starts_at_that_priority() {
        let dir = system_dir(GetSystemDirectoryW).unwrap();
        let cmd = dir.join("cmd.exe");
        let mut line = command_line(&cmd, &[OsStr::new("/D"), OsStr::new("/K")]).unwrap();
        let child = Started(create(&cmd, &mut line, None, Some(&dir), None, true).unwrap());
        let class = unsafe { GetPriorityClass(child.0.0) };
        child.stop();
        assert_eq!(class, BELOW_NORMAL_PRIORITY_CLASS);
    }

    #[test]
    fn capturing_drains_both_streams_even_after_each_limit() {
        let cmd = system_dir(GetSystemDirectoryW).unwrap().join("cmd.exe");
        let command = "echo only-stdout & echo only-stderr 1>&2 & (for /L %i in (1,1,7000) do @echo 1234567890) & (for /L %i in (1,1,7000) do @echo 1234567890 1>&2) & exit 7";
        let options = CaptureOptions { dir: cmd.parent().unwrap(), env: &[], below_normal: false };
        let out = capture(&cmd, &["/D", "/C", command], options, Duration::from_secs(10), &AtomicBool::new(false)).unwrap();
        assert_eq!(out.code, 7);
        assert_eq!(out.stdout.len(), MAX_OUTPUT);
        assert_eq!(out.stderr.len(), MAX_OUTPUT);
        assert!(out.stdout.starts_with(b"only-stdout") && out.stderr.starts_with(b"only-stderr"));
        assert!(out.stdout_cut);
    }

    #[test]
    fn a_cancel_after_child_exit_keeps_the_exit_code_and_output() {
        let dir = system_dir(GetSystemDirectoryW).unwrap();
        let cmd = dir.join("cmd.exe");
        let cancel = AtomicBool::new(false);
        let options = CaptureOptions { dir: &dir, env: &[], below_normal: false };
        let out = capture_with_exit_hook(&cmd, &["/D", "/C", "echo finished & exit 7"], options, Duration::from_secs(10), &cancel, inherited_env, || {
            cancel.store(true, Ordering::Relaxed);
        })
        .expect("a cancel after observing child exit must not discard the result");
        assert!(cancel.load(Ordering::Relaxed));
        assert_eq!(out.code, 7);
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "finished");
    }

    #[test]
    fn cancelling_an_active_command_does_not_wait_for_its_timeout() {
        let cmd = system_dir(GetSystemDirectoryW).unwrap().join("cmd.exe");
        let cancel = AtomicBool::new(false);
        let start = Instant::now();
        std::thread::scope(|s| {
            s.spawn(|| {
                std::thread::sleep(Duration::from_millis(300));
                cancel.store(true, Ordering::Relaxed);
            });
            let options = CaptureOptions { dir: cmd.parent().unwrap(), env: &[], below_normal: false };
            let output = capture(&cmd, &["/D", "/C", "ping -n 5 127.0.0.1 >nul"], options, Duration::from_secs(7), &cancel);
            assert!(matches!(output, Err(e) if e.kind() == io::ErrorKind::Interrupted));
        });
        assert!(start.elapsed() < Duration::from_secs(3));
    }

    #[test]
    fn a_missing_program_is_not_found() {
        let err = run_capture("tss-no-such-program-xyz", &[], &[], Duration::from_secs(1)).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::NotFound);
    }

    #[test]
    fn only_a_tray_proven_and_held_is_started_and_it_is_left_to_run() {
        let base = std::env::var_os("TSS_TEST_ROOT").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
        let dir = base.join(format!("tss-it-restart-{}", crate::fsx::unique_suffix()));
        std::fs::create_dir(&dir).unwrap();
        let tray = dir.join("tiny-skill-sync.exe");
        let bytes = std::fs::read(system_dir(GetSystemDirectoryW).unwrap().join("cmd.exe")).unwrap();
        std::fs::write(&tray, &bytes).unwrap();
        let mut wrong = crate::release::sha256(&bytes);
        wrong[31] ^= 1;
        assert!(crate::replacement::verified_tray(&dir, wrong).is_err());

        let proven = crate::replacement::verified_tray(&dir, crate::release::sha256(&bytes)).unwrap();
        assert!(std::fs::rename(&tray, dir.join("other.exe")).is_err(), "the proven file cannot be swapped before it starts");
        assert!(std::fs::write(&tray, b"not the tray").is_err());
        let ended = start(proven.path(), &[OsStr::new("/C"), OsStr::new("exit 7")]).unwrap();
        assert_eq!(ended.ended_within(Duration::from_secs(10)), Some(7));
        let running = start(proven.path(), &[OsStr::new("/K")]).unwrap();
        assert_eq!(running.ended_within(Duration::from_millis(200)), None);
        running.stop();
        assert_eq!(running.ended_within(Duration::ZERO), Some(1));
        drop(proven);
        std::fs::rename(&tray, dir.join("other.exe")).expect("only the hold refused the swap");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_helper_still_running_is_ended_by_finish_or_by_dropping_it() {
        use windows_sys::Win32::System::Threading::{GetProcessId, OpenProcess, PROCESS_SYNCHRONIZE};

        const WAIT: &str = "tss-helper-waits";
        if std::env::args().any(|arg| arg == WAIT) {
            // Started below as the helper: it stays until it is ended.
            std::thread::sleep(Duration::from_secs(20));
            return;
        }
        let args = ["--exact", "win::proc::tests::a_helper_still_running_is_ended_by_finish_or_by_dropping_it", "--test-threads=1", WAIT].map(OsStr::new);
        let helper = Helper::start(&args).unwrap();
        assert_eq!(unsafe { WaitForSingleObject(helper.handle(), 300) }, WAIT_TIMEOUT, "the helper must still be running");
        let asked = Instant::now();
        assert_eq!(helper.finish().map(|(code, _)| code), Some(1), "an ended helper reads as Cancel");
        assert!(asked.elapsed() < Duration::from_secs(2));

        let helper = Helper::start(&args).unwrap();
        let process = Owned(unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, GetProcessId(helper.handle())) });
        assert!(!process.0.is_null());
        assert_eq!(unsafe { WaitForSingleObject(process.0, 300) }, WAIT_TIMEOUT);
        drop(helper);
        assert_eq!(unsafe { WaitForSingleObject(process.0, 2000) }, WAIT_OBJECT_0, "the tray going must end its helper");
    }
}

#[cfg(test)]
mod stream_tests {
    use windows_sys::Win32::System::Threading::{GetProcessId, OpenProcess, PROCESS_SYNCHRONIZE};

    use super::*;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn QueryInformationJobObject(job: HANDLE, class: i32, info: *mut c_void, len: u32, copied: *mut u32) -> i32;
    }

    fn cmd(command: &str) -> Streaming {
        let dir = windows_dir().unwrap();
        let system = system_dir(GetSystemDirectoryW).unwrap();
        let vars = [(OsString::from("SystemRoot"), dir.clone().into_os_string()), (OsString::from("PATH"), system.clone().into_os_string())];
        Streaming::start(
            &system.join("cmd.exe"),
            &["/D", "/C", command],
            &dir,
            &env_block(vars.into_iter(), &[]),
            None,
            Instant::now() + Duration::from_secs(8),
        )
        .unwrap()
    }

    fn collect(stream: &mut Streaming) -> (io::Result<StreamStatus>, [usize; 2]) {
        let mut totals = [0; 2];
        loop {
            let status = stream.poll(|which, bytes| totals[usize::from(which == StreamPipe::Stderr)] += bytes.len());
            if !matches!(status, Ok(StreamStatus::Running)) {
                return (status, totals);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn stream_caps_each_pipe_and_does_not_read_past_the_cap() {
        let exact_both = "(for /L %i in (1,1,4096) do @echo 12345678901234)&(for /L %i in (1,1,4096) do @echo 12345678901234)1>&2&exit 7";
        let (status, totals) = collect(&mut cmd(exact_both));
        assert!(matches!(status, Ok(StreamStatus::Exited(7))));
        assert_eq!(totals, [MAX_OUTPUT; 2]);

        for (redirect, expected) in [("", [MAX_OUTPUT, 0]), ("1>&2", [0, MAX_OUTPUT])] {
            let mut stream = cmd(&format!("(for /L %i in (1,1,4097) do @echo 12345678901234){redirect}"));
            let (status, totals) = collect(&mut stream);
            assert!(matches!(status, Err(error) if error.kind() == io::ErrorKind::InvalidData));
            assert_eq!(totals, expected);
            assert!(matches!(stream.poll(|_, _| panic!("a stopped stream reported bytes")), Ok(StreamStatus::Stopped)));
        }
    }

    #[test]
    fn stream_uses_the_explicit_neutral_directory() {
        let mut stream = cmd("cd");
        let mut out = Vec::new();
        loop {
            let status = stream.poll(|pipe, bytes| {
                if pipe == StreamPipe::Stdout {
                    out.extend_from_slice(bytes);
                }
            });
            if !matches!(status, Ok(StreamStatus::Running)) {
                assert!(matches!(status, Ok(StreamStatus::Exited(0))));
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(crate::win::fs::same_win_name(String::from_utf8_lossy(&out).trim(), windows_dir().unwrap().to_str().unwrap()));
    }

    #[test]
    fn stream_does_not_pass_an_unrelated_inheritable_handle() {
        const CHILD: &str = "TSS_PROC_HANDLE_PROBE";
        if std::env::var_os(CHILD).as_deref() != Some(OsStr::new("1")) {
            // A parallel test can launch another child while the probe's pipe is inheritable.
            let exe = std::env::current_exe().unwrap();
            let options = CaptureOptions { dir: exe.parent().unwrap(), env: &[(CHILD, "1")], below_normal: false };
            let args = ["--exact", "win::proc::stream_tests::stream_does_not_pass_an_unrelated_inheritable_handle", "--test-threads=1", "--color=never"];
            let output = capture(&exe, &args, options, Duration::from_secs(8), &AtomicBool::new(false)).unwrap();
            let stdout = String::from_utf8_lossy(&output.stdout);
            assert_eq!(output.code, 0, "isolated handle probe failed:\n{stdout}");
            assert!(
                !output.stdout_cut && stdout.lines().any(|line| line.starts_with("test result: ok. 1 passed;")),
                "isolated handle probe did not run exactly one test:\n{stdout}"
            );
            return;
        }
        let inherit = SECURITY_ATTRIBUTES { nLength: size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: null_mut(), bInheritHandle: 1 };
        let (read, write) = pipe(&inherit, 0).unwrap();
        pipe_nowait(&read).unwrap();
        let mut stream = cmd("ping.exe -n 8 127.0.0.1 >nul");
        drop(write);
        let mut byte = 0;
        let mut got = 0;
        assert_eq!(unsafe { ReadFile(read.0, &mut byte, 1, &mut got, null_mut()) }, 0);
        assert_eq!(last().raw_os_error(), Some(ERROR_BROKEN_PIPE as i32));
        assert!(matches!(stream.poll(|_, _| {}), Ok(StreamStatus::Running)));
    }

    fn running_tree(stream: &Streaming) -> [Owned; 2] {
        #[repr(C)]
        struct Ids {
            assigned: u32,
            count: u32,
            pids: [usize; 2],
        }

        let child = stream.child.as_ref().unwrap();
        let end = Instant::now() + Duration::from_secs(3);
        let mut ids = Ids { assigned: 0, count: 0, pids: [0; 2] };
        loop {
            let ok = unsafe { QueryInformationJobObject(child._job.0, 3, (&raw mut ids).cast(), size_of::<Ids>() as u32, null_mut()) };
            if ok != 0 && ids.count == 2 {
                break;
            }
            assert!(Instant::now() < end, "cmd did not start its ping child in the job");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(ids.pids.contains(&(unsafe { GetProcessId(child.process.0) } as usize)));
        ids.pids.map(|pid| {
            let handle = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid as u32) };
            assert!(!handle.is_null());
            let owned = Owned(handle);
            assert_eq!(unsafe { WaitForSingleObject(owned.0, 0) }, WAIT_TIMEOUT);
            owned
        })
    }

    #[test]
    fn stream_stop_drop_and_timeout_kill_both_processes() {
        for end in ["stop", "drop", "timeout"] {
            let mut stream = cmd("ping.exe -n 8 127.0.0.1 >nul");
            let processes = running_tree(&stream);
            match end {
                "drop" => drop(stream),
                "stop" => {
                    stream.stop();
                    stream.stop();
                    assert!(matches!(stream.poll(|_, _| panic!("a stopped stream reported bytes")), Ok(StreamStatus::Stopped)));
                }
                _ => {
                    stream.deadline = Instant::now() + Duration::from_millis(20);
                    std::thread::sleep(Duration::from_millis(40));
                    assert!(matches!(stream.poll(|_, _| panic!("a timed out stream reported bytes")), Ok(StreamStatus::TimedOut)));
                    assert!(matches!(stream.poll(|_, _| panic!("a stopped stream reported bytes")), Ok(StreamStatus::Stopped)));
                }
            }
            for process in processes {
                assert_eq!(unsafe { WaitForSingleObject(process.0, 2000) }, WAIT_OBJECT_0, "{end} left a process running");
            }
        }
    }
}
