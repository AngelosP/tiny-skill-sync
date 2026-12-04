//! Windows sign-in program runners for the wizard.
//!
//! Start with [`start_gh`] or [`start_git`] and the resolved absolute tool path (`win::proc::Tools`). A session worker
//! launches and reads the helper, retrying older GitHub CLI builds once if they reject the clipboard flag. Both
//! attempts share the same deadline. Use the dialog's timer to call [`Session::poll`]: it only collects new
//! [`RunnerEvent`]s and never waits on the worker or child. Git sends a credential only after a successful exit,
//! immediately before `ExitedOk`; the wizard must check its shape before use. The GitHub CLI's code may arrive before
//! exit. Use the fixed GitHub device URL, not any text from the child.
//!
//! A terminal event follows closing the child handles, including its kill-on-close job. Call [`Session::stop`] or
//! drop the session on Back, Cancel or close. Cancellation discards events and wakes the worker to stop the tree
//! without joining on the dialog thread. If Windows is already starting the child, the worker closes its job as
//! soon as that call returns. No worker or timer is kept around between sessions.

use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, TryLockError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use super::proc::{StreamPipe, StreamStatus, Streaming, signin_env, windows_dir, wipe_pipe_bytes};
use crate::secret::Secret;
use crate::signin::RunnerEvent;

const SIGN_IN_TIMEOUT: Duration = Duration::from_secs(15 * 60);
const PIPE_POLL: Duration = Duration::from_millis(100);
const GH_ARGS: &[&str] = &["auth", "login", "--web", "--clipboard=false", "--hostname", "github.com"];
const GH_COMPAT_ARGS: &[&str] = &["auth", "login", "--web", "--hostname", "github.com"];
const GIT_ARGS: &[&str] = &["-c", "core.askPass=", "-c", "credential.helper=", "-c", "credential.helper=manager", "credential", "fill"];
const GIT_STDIN: &[u8] = b"protocol=https\nhost=github.com\n\n";

/// A pending or running sign-in helper. It owns the process tree until it finishes or the session is stopped.
pub struct Session {
    state: State,
}

enum State {
    Running(Worker),
    CouldNotStart(Role),
    Stopped,
}

struct Worker {
    inbox: Arc<Inbox>,
    thread: JoinHandle<()>,
}

#[derive(Default)]
struct Inbox {
    cancelled: AtomicBool,
    pending: Mutex<Batch>,
}

#[derive(Default)]
struct Batch {
    events: Vec<RunnerEvent>,
    done: bool,
}

impl Inbox {
    fn cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    fn publish(&self, events: Vec<RunnerEvent>, done: bool) {
        if !events.is_empty() && !self.cancelled() {
            let mut pending = self.pending.lock().unwrap();
            if matches!(events.as_slice(), [RunnerEvent::TimedOut]) {
                pending.events.clear();
            }
            pending.events.extend(events);
            pending.done = done;
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Role {
    Gh,
    Git,
}

type Arguments = &'static [&'static str];

#[derive(Clone, Copy)]
struct Command {
    args: Arguments,
    stdin: Option<&'static [u8]>,
}

impl Role {
    fn command(self) -> Command {
        match self {
            Self::Gh => Command { args: GH_ARGS, stdin: None },
            Self::Git => Command { args: GIT_ARGS, stdin: Some(GIT_STDIN) },
        }
    }

    fn could_not_start(self) -> RunnerEvent {
        let tool = match self {
            Self::Gh => "The GitHub CLI",
            Self::Git => "Git",
        };
        RunnerEvent::CouldNotStart(format!("{tool} could not start. Check that it is installed, then try again."))
    }
}

/// Schedules the GitHub CLI's browser sign-in. Poll for the result, including any start failure.
pub fn start_gh(path: &Path) -> Session {
    Session::start(path, Role::Gh)
}

/// Schedules a request to Git Credential Manager. Poll for the result, including any start failure.
pub fn start_git(path: &Path) -> Session {
    Session::start(path, Role::Git)
}

impl Session {
    fn start(path: &Path, role: Role) -> Self {
        let path = path.to_path_buf();
        Self::start_with(role, SIGN_IN_TIMEOUT, move || {
            let dir = windows_dir()?;
            let env = signin_env(std::env::vars_os(), role == Role::Gh);
            Ok(move |command: Command, deadline| Streaming::start(&path, command.args, &dir, &env, command.stdin, deadline))
        })
    }

    fn start_with<L>(role: Role, timeout: Duration, prepare: impl FnOnce() -> io::Result<L> + Send + 'static) -> Self
    where
        L: FnMut(Command, Instant) -> io::Result<Streaming>,
    {
        let deadline = Instant::now() + timeout;
        let inbox = Arc::new(Inbox::default());
        let shared = Arc::clone(&inbox);
        let thread = thread::Builder::new().spawn(move || {
            if !shared.cancelled() {
                match prepare() {
                    Ok(launch) => run(role, deadline, &shared, launch),
                    Err(_) => shared.publish(vec![role.could_not_start()], true),
                }
            }
        });
        Self { state: thread.map_or_else(|_| State::CouldNotStart(role), |thread| State::Running(Worker { inbox, thread })) }
    }

    /// Returns only new events. Once there is a terminal event, further polls return no events.
    pub fn poll(&mut self) -> Vec<RunnerEvent> {
        let (events, done) = match &self.state {
            State::Running(worker) => match worker.inbox.pending.try_lock() {
                Ok(mut pending) => {
                    let mut events = std::mem::take(&mut pending.events);
                    if !pending.done && worker.thread.is_finished() {
                        events.push(RunnerEvent::ExitedFailed);
                        pending.done = true;
                    }
                    (events, pending.done)
                }
                Err(TryLockError::WouldBlock) => return Vec::new(),
                Err(TryLockError::Poisoned(_)) => (vec![RunnerEvent::ExitedFailed], true),
            },
            State::CouldNotStart(role) => (vec![role.could_not_start()], true),
            State::Stopped => return Vec::new(),
        };
        if done {
            self.stop();
        }
        events
    }

    /// Cancels pending or running work and discards buffered events. Safe to call more than once.
    pub fn stop(&mut self) {
        if let State::Running(worker) = std::mem::replace(&mut self.state, State::Stopped) {
            worker.inbox.cancelled.store(true, Ordering::Release);
            worker.thread.thread().unpark();
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.stop();
    }
}

fn run(role: Role, deadline: Instant, inbox: &Inbox, mut launch: impl FnMut(Command, Instant) -> io::Result<Streaming>) {
    let mut command = role.command();
    'attempt: loop {
        if inbox.cancelled() {
            return;
        }
        if Instant::now() >= deadline {
            inbox.publish(vec![RunnerEvent::TimedOut], true);
            return;
        }
        let started = launch(command, deadline);
        if inbox.cancelled() {
            return;
        }
        let Ok(mut stream) = started else {
            inbox.publish(vec![role.could_not_start()], true);
            return;
        };
        let mut output = Output::new(role);
        while !inbox.cancelled() {
            let mut events = Vec::new();
            match stream.poll(|pipe, bytes| output.read(pipe, bytes, &mut events)) {
                Ok(StreamStatus::Running) => {
                    inbox.publish(events, false);
                    thread::park_timeout(PIPE_POLL.min(deadline.saturating_duration_since(Instant::now())));
                    continue;
                }
                Ok(StreamStatus::Exited(code)) => {
                    output.exit(code, &mut events);
                    if code != 0 && command.args == GH_ARGS && output.clipboard_rejected {
                        inbox.pending.lock().unwrap().events.clear();
                        command.args = GH_COMPAT_ARGS;
                        continue 'attempt;
                    }
                }
                Ok(StreamStatus::TimedOut) => events.push(RunnerEvent::TimedOut),
                Ok(StreamStatus::Stopped) | Err(_) => events.push(RunnerEvent::ExitedFailed),
            }
            inbox.publish(events, true);
            return;
        }
        return;
    }
}

struct Output {
    role: Role,
    lines: Lines,
    password: Option<Secret>,
    clipboard_rejected: bool,
}

impl Output {
    fn new(role: Role) -> Self {
        Self { role, lines: Lines::default(), password: None, clipboard_rejected: false }
    }

    fn read(&mut self, pipe: StreamPipe, bytes: &[u8], events: &mut Vec<RunnerEvent>) {
        if matches!((self.role, pipe), (Role::Gh, StreamPipe::Stderr) | (Role::Git, StreamPipe::Stdout)) {
            self.lines.read(bytes, |line| accept_line(self.role, line, &mut self.password, &mut self.clipboard_rejected, events));
        }
    }

    fn exit(&mut self, code: u32, events: &mut Vec<RunnerEvent>) {
        if code == 0 || self.role == Role::Gh {
            let line = self.lines.0.strip_suffix(b"\r").unwrap_or(&self.lines.0);
            accept_line(self.role, line, &mut self.password, &mut self.clipboard_rejected, events);
        }
        if code == 0 && (self.role == Role::Gh || self.password.is_some()) {
            if let Some(password) = self.password.take() {
                events.push(RunnerEvent::Credential(password));
            }
            events.push(RunnerEvent::ExitedOk);
        } else {
            events.push(RunnerEvent::ExitedFailed);
        }
    }
}

fn accept_line(role: Role, line: &[u8], password: &mut Option<Secret>, clipboard_rejected: &mut bool, events: &mut Vec<RunnerEvent>) {
    match role {
        Role::Gh => {
            *clipboard_rejected |= line.eq_ignore_ascii_case(b"unknown flag: --clipboard");
            // gh frames the code with this exact notice; never scan arbitrary process text for code-shaped words.
            let candidate = line.strip_prefix(b"! First copy your one-time code: ").unwrap_or(line);
            if let Some(code) = parse_code(candidate) {
                events.push(RunnerEvent::Code(code));
            }
        }
        Role::Git if password.is_none() => {
            *password = line.strip_prefix(b"password=").filter(|value| !value.is_empty()).and_then(|value| std::str::from_utf8(value).ok()).map(Secret::new);
        }
        Role::Git => (),
    }
}

fn parse_code(candidate: &[u8]) -> Option<String> {
    let &[a, b, c, d, b'-', e, f, g, h] = candidate else { return None };
    if [a, b, c, d, e, f, g, h].into_iter().all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit()) {
        std::str::from_utf8(candidate).ok().map(str::to_owned)
    } else {
        None
    }
}

#[derive(Default)]
struct Lines(Vec<u8>);

impl Lines {
    fn read(&mut self, bytes: &[u8], mut accept: impl FnMut(&[u8])) {
        for part in bytes.split_inclusive(|&byte| byte == b'\n') {
            let Some(line) = part.strip_suffix(b"\n") else {
                self.0.extend_from_slice(part);
                break;
            };
            if self.0.is_empty() {
                accept(line.strip_suffix(b"\r").unwrap_or(line));
            } else {
                self.0.extend_from_slice(line);
                accept(self.0.strip_suffix(b"\r").unwrap_or(&self.0));
                wipe_pipe_bytes(&mut self.0);
                self.0.clear();
            }
        }
    }
}

impl Drop for Lines {
    fn drop(&mut self) {
        wipe_pipe_bytes(&mut self.0);
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::path::PathBuf;
    use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
    use std::thread;

    use super::*;

    #[test]
    fn the_device_code_is_an_exact_match() {
        let cases: &[(&[u8], Option<&str>)] = &[
            (b"ABCD-1234", Some("ABCD-1234")),
            (b"0Z9X-8A7B", Some("0Z9X-8A7B")),
            (b"aBCD-1234", None),
            (b"ABCD-123", None),
            (b"ABCD-12345", None),
            (b" ABCD-1234", None),
            (b"ABCD-1234 ", None),
            (b"code: ABCD-1234", None),
            (b"ABCD-1234 WXYZ-9876", None),
            (b"ABCD_1234", None),
            (b"AB!D-1234", None),
            (b"ABCD-1\xff34", None),
        ];
        for (bytes, expected) in cases {
            assert_eq!(parse_code(bytes).as_deref(), *expected, "{bytes:?}");
        }
    }

    #[test]
    fn only_stderr_codes_arrive_once_and_in_order_across_reads() {
        let mut output = Output::new(Role::Gh);
        let mut events = Vec::new();
        output.read(StreamPipe::Stderr, b"other text A0B1-C2D3\r\nA1B2-C", &mut events);
        output.read(StreamPipe::Stdout, b"QQQQ-0000\r\n", &mut events);
        output.read(StreamPipe::Stderr, b"3D4\r", &mut events);
        assert!(events.is_empty(), "a partial line must never be shown");
        output.read(
            StreamPipe::Stderr,
            b"\n! First copy your one-time code: WXYZ-9876\r\n! First copy your one-time code: ABCD-1234 extra\nhttps://github.com/login/device\n",
            &mut events,
        );
        output.exit(0, &mut events);
        assert!(
            matches!(events.as_slice(), [RunnerEvent::Code(first), RunnerEvent::Code(second), RunnerEvent::ExitedOk] if first == "A1B2-C3D4" && second == "WXYZ-9876")
        );
    }

    #[test]
    fn git_ignores_every_key_except_a_nonempty_password_without_validating_its_shape() {
        let mut output = Output::new(Role::Git);
        let mut events = Vec::new();
        output.read(StreamPipe::Stderr, b"password=other-stream\n", &mut events);
        output.read(StreamPipe::Stdout, b"username=name\npassword=\r\nother=password=ignored\npassword =ignored\npassword=\xff\npass", &mut events);
        output.read(StreamPipe::Stdout, b"word=not a token=shape", &mut events);
        assert!(events.is_empty(), "only a successful exit can release a credential");
        output.exit(0, &mut events);
        assert!(matches!(events.as_slice(), [RunnerEvent::Credential(value), RunnerEvent::ExitedOk] if value.expose() == "not a token=shape"));
    }

    fn cmd(command: &str, role: Role, vars: &[(&str, &str)], timeout: Duration) -> Streaming {
        stand_in(command, role, vars, role.command().stdin, Instant::now() + timeout).unwrap()
    }

    fn stand_in(command: &str, role: Role, vars: &[(&str, &str)], stdin: Option<&[u8]>, deadline: Instant) -> io::Result<Streaming> {
        let dir = windows_dir().unwrap();
        let system = dir.join("System32");
        let fixed = [(OsString::from("SystemRoot"), dir.clone().into_os_string()), (OsString::from("Path"), system.clone().into_os_string())];
        let env = signin_env(fixed.into_iter().chain(vars.iter().map(|(key, value)| (OsString::from(key), OsString::from(value)))), role == Role::Gh);
        Streaming::start(&system.join("cmd.exe"), &["/D", "/C", command], &dir, &env, stdin, deadline)
    }

    const TEST_WAIT: Duration = Duration::from_secs(7);

    fn raw_stdout(mut stream: Streaming) -> Vec<u8> {
        let mut stdout = Vec::new();
        loop {
            match stream.poll(|pipe, bytes| {
                if pipe == StreamPipe::Stdout {
                    stdout.extend_from_slice(bytes);
                }
            }) {
                Ok(StreamStatus::Running) => std::thread::sleep(Duration::from_millis(5)),
                Ok(StreamStatus::Exited(0)) => return stdout,
                _ => panic!("stand-in command did not finish successfully"),
            }
        }
    }

    fn run(role: Role, stream: Streaming) -> Session {
        Session::start_with(role, TEST_WAIT, move || {
            let mut stream = Some(stream);
            Ok(move |_, _| stream.take().ok_or_else(|| io::ErrorKind::AlreadyExists.into()))
        })
    }

    fn finish(mut session: Session) -> Vec<RunnerEvent> {
        let mut events = Vec::new();
        let limit = Instant::now() + TEST_WAIT;
        while !matches!(session.state, State::Stopped) {
            assert!(Instant::now() < limit, "runner did not send its terminal event");
            events.extend(session.poll());
            thread::sleep(Duration::from_millis(5));
        }
        assert!(session.poll().is_empty());
        events
    }

    fn fake_attempts(role: Role, scripts: Vec<&'static str>) -> (Session, Receiver<Arguments>) {
        let (record, attempts) = mpsc::channel();
        let session = Session::start_with(role, TEST_WAIT, move || {
            let mut scripts = scripts.into_iter();
            Ok(move |command: Command, deadline| {
                record.send(command.args).unwrap();
                let script = scripts.next().ok_or(io::ErrorKind::InvalidInput)?;
                stand_in(script, role, &[], command.stdin, deadline)
            })
        });
        (session, attempts)
    }

    const OLD_GH: &str = "1>&2 echo(UnKnOwN FlAg: --ClIpBoArD&1>&2 echo(Usage: gh auth login [flags]&exit 1";

    #[test]
    fn old_gh_retries_once_removing_only_the_clipboard_flag() {
        let compatible = ["1>&2 echo(! First copy your one-time code: WXYZ-9876&exit 0", OLD_GH];
        for (retry, succeeds) in compatible.into_iter().zip([true, false]) {
            let (session, attempts) = fake_attempts(Role::Gh, vec![OLD_GH, retry]);
            let events = finish(session);
            let attempts: Vec<_> = attempts.try_iter().collect();
            assert_eq!(attempts.len(), 2, "old gh must retry exactly once");
            assert_eq!(attempts[0], ["auth", "login", "--web", "--clipboard=false", "--hostname", "github.com"]);
            assert_eq!(attempts[1], attempts[0].iter().copied().filter(|&arg| arg != "--clipboard=false").collect::<Vec<_>>());
            if succeeds {
                assert!(matches!(events.as_slice(), [RunnerEvent::Code(code), RunnerEvent::ExitedOk] if code == "WXYZ-9876"));
            } else {
                assert!(matches!(events.as_slice(), [RunnerEvent::ExitedFailed]));
            }
        }
    }

    #[test]
    fn other_failures_are_not_retried() {
        let cases = [
            (Role::Gh, "1>&2 echo(unknown flag: --web&exit 1", false),
            (Role::Gh, "1>&2 echo(prefix unknown flag: --clipboard&exit 1", false),
            (Role::Gh, "1>&2 echo(unknown flag: --clipboard-extra&exit 1", false),
            (Role::Gh, "echo(unknown flag: --clipboard&exit 1", false),
            (Role::Gh, "1>&2 echo(unknown flag: --clipboard&exit 0", true),
            (Role::Git, OLD_GH, false),
        ];
        for (role, script, succeeds) in cases {
            let (session, attempts) = fake_attempts(role, vec![script]);
            let events = finish(session);
            assert_eq!(attempts.try_iter().count(), 1, "only the exact stderr diagnostic can trigger a retry");
            if succeeds {
                assert!(matches!(events.as_slice(), [RunnerEvent::ExitedOk]));
            } else {
                assert!(matches!(events.as_slice(), [RunnerEvent::ExitedFailed]));
            }
        }
    }

    #[test]
    fn stop_before_launch_creates_no_process() {
        for drop_session in [false, true] {
            let (preparing, entered) = mpsc::channel();
            let (release, proceed) = mpsc::channel();
            let (launched, process) = mpsc::channel();
            let mut session = Session::start_with(Role::Gh, TEST_WAIT, move || {
                preparing.send(()).unwrap();
                let _ = proceed.recv_timeout(Duration::from_secs(2));
                Ok(move |command: Command, deadline| {
                    let result = stand_in("ping.exe -n 5 127.0.0.1 >nul", Role::Gh, &[], command.stdin, deadline);
                    assert!(result.is_ok(), "fake process must be launchable");
                    launched.send(()).unwrap();
                    result
                })
            });
            entered.recv_timeout(TEST_WAIT).unwrap();
            if drop_session {
                drop(session);
            } else {
                session.stop();
                assert!(session.poll().is_empty());
            }
            let _ = release.send(());
            assert_eq!(process.recv_timeout(TEST_WAIT), Err(RecvTimeoutError::Disconnected), "a stopped start created a process");
        }
    }

    struct Scratch(PathBuf);

    impl Scratch {
        fn new() -> Self {
            let root = std::env::var_os("TSS_TEST_ROOT").map_or_else(|| PathBuf::from("target"), PathBuf::from);
            let dir = std::path::absolute(root).unwrap().join(format!("tss-it-runner-{}", crate::fsx::unique_suffix()));
            std::fs::create_dir(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn stop_during_retry_kills_the_child() {
        let scratch = Scratch::new();
        let ready = scratch.0.join("ready");
        let escaped = scratch.0.join("escaped");
        let ready_path = format!("\"{}\"", ready.display());
        let escaped_path = format!("\"{}\"", escaped.display());
        let retry = "echo(ready>%TSS_RUNNER_READY%&1>&2 echo(ABCD-1234&ping.exe -n 4 127.0.0.1 >nul&echo(escaped>%TSS_RUNNER_ESCAPED%";
        let mut session = Session::start_with(Role::Gh, TEST_WAIT, move || {
            let mut scripts = [OLD_GH, retry].into_iter();
            Ok(move |command: Command, deadline| {
                let vars = [("TSS_RUNNER_READY", ready_path.as_str()), ("TSS_RUNNER_ESCAPED", escaped_path.as_str())];
                stand_in(scripts.next().ok_or(io::ErrorKind::InvalidInput)?, Role::Gh, &vars, command.stdin, deadline)
            })
        });
        let limit = Instant::now() + TEST_WAIT;
        loop {
            let events = session.poll();
            if !events.is_empty() {
                assert!(matches!(events.as_slice(), [RunnerEvent::Code(code)] if code == "ABCD-1234"), "retry did not start or had already exited");
                break;
            }
            assert!(Instant::now() < limit, "retry did not start");
            thread::sleep(Duration::from_millis(5));
        }
        assert!(ready.is_file(), "the retry command did not run");
        session.stop();
        assert!(session.poll().is_empty());
        thread::sleep(Duration::from_secs(4));
        assert!(!escaped.exists(), "the retry process survived stop");
    }

    #[test]
    fn start_and_poll_return_promptly_even_when_the_child_is_slow() {
        let before = Instant::now();
        let mut session = Session::start_with(Role::Gh, TEST_WAIT, || {
            thread::sleep(Duration::from_millis(1250));
            Ok(|command: Command, deadline| stand_in("ping.exe -n 3 127.0.0.1 >nul&1>&2 echo(ABCD-1234", Role::Gh, &[], command.stdin, deadline))
        });
        let fast = Duration::from_millis(500);
        assert!(before.elapsed() < fast, "start blocked while preparing the program");
        let silent = Instant::now() + Duration::from_secs(2);
        while Instant::now() < silent {
            let before = Instant::now();
            assert!(session.poll().is_empty());
            assert!(before.elapsed() < fast, "poll blocked waiting for the program");
            thread::sleep(Duration::from_millis(20));
        }
        assert!(matches!(finish(session).as_slice(), [RunnerEvent::Code(code), RunnerEvent::ExitedOk] if code == "ABCD-1234"));
    }

    #[test]
    fn credential_request_is_written_and_stdin_is_closed() {
        let stdout = raw_stdout(cmd("findstr.exe /R .*", Role::Git, &[], TEST_WAIT));
        assert_eq!(stdout, b"protocol=https\nhost=github.com\n\n");
        let stdout = raw_stdout(cmd("findstr.exe /R .*&exit 0", Role::Gh, &[], TEST_WAIT));
        assert!(stdout.is_empty());
    }

    #[test]
    fn inherited_variables_are_scrubbed_in_the_actual_child() {
        let removed = [
            "git_askpass",
            "SSH_ASKPASS",
            "Git_Trace",
            "GIT_TRACE_CURL",
            "gCm_TrAcE",
            "GCM_TRACE_SECRETS",
            "GIT_DIR",
            "GiT_CoNfIg_COUNT",
            "GIT_CONFIG_KEY_0",
            "GH_DEBUG",
        ];
        let mut vars: Vec<_> = removed.iter().map(|&key| (key, "remove this value")).collect();
        vars.extend([
            ("Gh_Token", "gh override"),
            ("GitHub_Token", "github override"),
            ("TSS_RUNNER_KEEP", "keep this value"),
            ("USERPROFILE", "fixture profile"),
            ("APPDATA", "fixture appdata"),
            ("GIT_CONFIG", "keep this too"),
            ("GCM_INTERACTIVE", "Never"),
            ("GH_PROMPT_DISABLED", "0"),
            ("GIT_TERMINAL_PROMPT", "1"),
        ]);
        for role in [Role::Gh, Role::Git] {
            let stdout = raw_stdout(cmd("set", role, &vars, TEST_WAIT));
            let stdout = String::from_utf8(stdout).unwrap();
            let read = |key| stdout.lines().filter_map(|line| line.split_once('=')).find(|(name, _)| name.eq_ignore_ascii_case(key)).map(|(_, value)| value);
            for key in removed {
                assert!(read(key).is_none(), "{key} reached the child");
            }
            assert!(read("Path").is_some());
            assert_eq!(read("TSS_RUNNER_KEEP"), Some("keep this value"));
            assert_eq!(read("USERPROFILE"), Some("fixture profile"));
            assert_eq!(read("APPDATA"), Some("fixture appdata"));
            assert_eq!(read("GIT_CONFIG"), Some("keep this too"));
            if role == Role::Gh {
                assert!(read("GH_TOKEN").is_none());
                assert!(read("GITHUB_TOKEN").is_none());
                assert_eq!(read("GH_PROMPT_DISABLED"), Some("1"));
            } else {
                assert!(read("GCM_INTERACTIVE").is_none());
                assert_eq!(read("GH_TOKEN"), Some("gh override"));
                assert_eq!(read("GITHUB_TOKEN"), Some("github override"));
                assert_eq!(read("GIT_TERMINAL_PROMPT"), Some("0"));
            }
        }
    }

    fn canary() -> Secret {
        #[link(name = "advapi32")]
        unsafe extern "system" {
            #[link_name = "SystemFunction036"]
            fn gen_random(bytes: *mut u8, len: u32) -> u8;
        }
        let mut random = [0u8; 36];
        assert_ne!(unsafe { gen_random(random.as_mut_ptr(), random.len() as u32) }, 0);
        let suffix: String = random.into_iter().map(|byte| char::from(b'a' + byte % 26)).collect();
        Secret::new(format!("ghp_{suffix}"))
    }

    #[test]
    fn a_password_canary_reaches_only_the_successful_credential_event() {
        let canary = canary();
        let vars = [("TSS_RUNNER_CANARY", canary.expose())];
        let code = "echo(username=%TSS_RUNNER_CANARY%&1>&2 echo(password=%TSS_RUNNER_CANARY%&echo(password=%TSS_RUNNER_CANARY%";
        let events = finish(run(Role::Git, cmd(code, Role::Git, &vars, TEST_WAIT)));
        assert!(matches!(events.as_slice(), [RunnerEvent::Credential(value), RunnerEvent::ExitedOk] if value.expose() == canary.expose()));
        assert!(!format!("{events:?}").contains(canary.expose()));

        for code in ["echo(password=%TSS_RUNNER_CANARY%&exit 128", "1>&2 echo(password=%TSS_RUNNER_CANARY%", "echo(username=%TSS_RUNNER_CANARY%&echo(password="]
        {
            let events = finish(run(Role::Git, cmd(code, Role::Git, &vars, TEST_WAIT)));
            assert!(matches!(events.as_slice(), [RunnerEvent::ExitedFailed]));
            assert!(!format!("{events:?}").contains(canary.expose()));
        }
    }

    #[test]
    fn polls_do_not_wait_for_a_live_silent_process_or_its_exit() {
        let command = "echo(AAAA-0000&1>&2 echo(! First copy your one-time code: ABCD-1234&ping.exe -n 4 127.0.0.1 >nul&exit 7";
        let mut session = run(Role::Gh, cmd(command, Role::Gh, &[], TEST_WAIT));
        let until = Instant::now() + Duration::from_secs(2);
        loop {
            let before = Instant::now();
            let events = session.poll();
            assert!(before.elapsed() < Duration::from_secs(1), "poll waited for the child");
            if !events.is_empty() {
                assert!(matches!(events.as_slice(), [RunnerEvent::Code(code)] if code == "ABCD-1234"));
                break;
            }
            assert!(Instant::now() < until, "the code must arrive before exit");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(matches!(finish(session).as_slice(), [RunnerEvent::ExitedFailed]));
    }

    #[test]
    fn timeout_and_stop_discard_undelivered_events() {
        let command = "1>&2 echo(ABCD-1234&ping.exe -n 8 127.0.0.1 >nul";
        let mut timed = run(Role::Gh, cmd(command, Role::Gh, &[], Duration::from_millis(150)));
        let limit = Instant::now() + TEST_WAIT;
        while matches!(&timed.state, State::Running(worker) if !worker.thread.is_finished()) {
            assert!(Instant::now() < limit, "runner did not time out");
            thread::sleep(Duration::from_millis(5));
        }
        assert!(matches!(timed.poll().as_slice(), [RunnerEvent::TimedOut]));
        assert!(timed.poll().is_empty());

        let mut cancelled = run(Role::Gh, cmd(command, Role::Gh, &[], TEST_WAIT));
        cancelled.stop();
        cancelled.stop();
        assert!(cancelled.poll().is_empty());
    }

    #[test]
    fn a_start_failure_is_reported_once_without_windows_error_details() {
        let missing = windows_dir().unwrap().join("invalid|runner.exe");
        for (session, tool) in [(start_gh(&missing), "The GitHub CLI"), (start_git(&missing), "Git")] {
            let events = finish(session);
            assert!(matches!(events.as_slice(), [RunnerEvent::CouldNotStart(message)] if message.starts_with(tool) && !message.contains("invalid|")));
        }
    }
}
