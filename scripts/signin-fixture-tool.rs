//! Offline sign-in fakes and the read-only sign-in tools for live fixtures.

use std::env;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::{self, Command, ExitCode, Stdio};
use std::thread;
use std::time::{Duration, Instant};

const TOKEN_ARGS: [&str; 4] = ["auth", "token", "--hostname", "github.com"];
const REAL_GH_EXE: &str = "TSS_LIVE_GH_EXE";

fn read_only_gh(args: &[OsString]) -> i32 {
    if !args.iter().map(OsString::as_os_str).eq(TOKEN_ARGS.map(OsStr::new)) {
        eprintln!("The live fixture only allows reading the GitHub CLI sign-in.");
        return 2;
    }
    let exe = env::var_os(REAL_GH_EXE).map(PathBuf::from);
    let Some(exe) = exe.filter(|p| p.is_absolute() && p.file_name().is_some_and(|n| n.eq_ignore_ascii_case("gh.exe"))) else {
        eprintln!("The live fixture needs the full path to gh.exe.");
        return 2;
    };
    let Some(dir) = exe.parent() else { return 2 };
    // The app owns both pipes. The stand-in never reads, buffers, or stores their contents.
    let mut command = Command::new(&exe);
    command.current_dir(dir).args(args).env_remove(REAL_GH_EXE).stdin(Stdio::null()).stdout(Stdio::inherit()).stderr(Stdio::inherit());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    match command.status() {
        Ok(status) => status.code().unwrap_or(1),
        Err(_) => {
            eprintln!("The live fixture could not start the GitHub CLI.");
            1
        }
    }
}

fn release(path: &Path) -> bool {
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(15 * 60) {
        // A release file is ready only after the driver has written its contents.
        if let Ok(value) = fs::read_to_string(path) {
            match value.trim() {
                "ok" | "fail" => {
                    let _ = fs::remove_file(path);
                    return value.trim() == "ok";
                }
                _ => {}
            }
        }
        thread::sleep(Duration::from_millis(25));
    }
    false
}

fn is_fill(args: &[&str]) -> bool {
    let Some(options) = args.strip_suffix(&["credential", "fill"]) else {
        return false;
    };
    let pairs = options.chunks_exact(2);
    pairs.remainder().is_empty() && pairs.clone().all(|pair| pair[0] == "-c" && (pair[1] == "core.askPass=" || pair[1].starts_with("credential.")))
}

fn mark_running(state: &Path, name: &str) -> bool {
    fs::write(state.join(name), std::process::id().to_string()).is_ok()
}

fn fill_request() -> bool {
    let mut lines = io::stdin().lock().lines();
    matches!(lines.next(), Some(Ok(line)) if line == "protocol=https")
        && matches!(lines.next(), Some(Ok(line)) if line == "host=github.com")
        && matches!(lines.next(), Some(Ok(line)) if line.is_empty())
}

fn gh_login(state: &Path, args: &[&str]) -> u8 {
    let old = state.join("gh-old").is_file();
    if old {
        // Record only the public command and known flags, never unexpected argument values.
        let safe = args
            .iter()
            .map(|&arg| match arg {
                "auth" | "login" | "--web" | "--clipboard" | "--clipboard=false" | "--hostname" | "github.com" => arg,
                _ => "[unexpected argument]",
            })
            .collect::<Vec<_>>()
            .join(" ");
        if fs::OpenOptions::new().append(true).create(true).open(state.join("gh-login-args.txt")).and_then(|mut log| writeln!(log, "{safe}")).is_err() {
            return 1;
        }
        if args.iter().any(|arg| arg.starts_with("--clipboard")) {
            eprintln!(
                "unknown flag: --clipboard\n\nUsage: gh auth login [flags]\n  --hostname string   The hostname to sign in to\n  --web               Open a browser to sign in"
            );
            return 1;
        }
    }
    if !matches!(args, ["auth", "login", "--web", "--clipboard=false", "--hostname", "github.com"] | ["auth", "login", "--web", "--hostname", "github.com"]) {
        eprintln!("Unexpected sign-in fixture command.");
        return 2;
    }
    if !mark_running(state, "gh-login.pid") {
        return 1;
    }
    eprintln!("! First copy your one-time code: ABCD-1234");
    eprintln!("Open https://github.com/login/device in your browser.");
    u8::from(!release(&state.join("gh-release")) || fs::write(state.join("gh-signed-in"), []).is_err())
}

fn run_offline(tool: Option<&str>) -> u8 {
    let state = env::var_os("TSS_SIGNIN_FIXTURE_STATE").map(PathBuf::from);
    let canary = env::var("TSS_SIGNIN_FIXTURE_TOKEN").ok();
    let (Some(state), Some(canary)) = (state, canary) else {
        eprintln!("The sign-in fixture is not configured.");
        return 2;
    };
    if !state.is_absolute() || !state.is_dir() || !canary.strip_prefix("ghp_").is_some_and(|s| s.len() == 36 && s.bytes().all(|b| b.is_ascii_alphabetic())) {
        eprintln!("The sign-in fixture is not configured.");
        return 2;
    }
    let args: Vec<String> = env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match (tool, args.as_slice()) {
        (Some("gh"), ["auth", "token", "--hostname", "github.com"]) => {
            if state.join("gh-token-hold").is_file() && (!mark_running(&state, "gh-token.pid") || !release(&state.join("gh-token-release"))) {
                return 1;
            }
            if !state.join("gh-signed-in").is_file() {
                eprintln!("The fixture GitHub CLI is not signed in.");
                return 1;
            }
            println!("{canary}");
            0
        }
        (Some("gh"), ["auth", "login", ..]) => gh_login(&state, &args),
        (Some("git"), ["config", "--get-regexp", "^credential"]) => {
            if state.join("git-no-helper").is_file() {
                return 1;
            }
            println!("credential.helper=manager");
            0
        }
        (Some("git"), args) if is_fill(args) => {
            if !fill_request()
                || !mark_running(&state, "git-fill.pid")
                || (state.join("git-hold").is_file() && !release(&state.join("git-release")))
                || state.join("git-fail").is_file()
            {
                eprintln!("The fixture Git Credential Manager did not return a credential.");
                return 128;
            }
            println!("protocol=https\nhost=github.com\nusername=octocat\npassword={canary}\n");
            0
        }
        _ => {
            eprintln!("Unexpected sign-in fixture command.");
            2
        }
    }
}

fn main() -> ExitCode {
    let exe = env::current_exe().ok();
    let tool = exe.as_deref().and_then(Path::file_stem).and_then(OsStr::to_str);
    match tool {
        Some("gh-readonly") => process::exit(read_only_gh(&env::args_os().skip(1).collect::<Vec<_>>())),
        Some("git-disabled") => {
            eprintln!("Live fixtures do not use Git sign-in.");
            ExitCode::FAILURE
        }
        _ => ExitCode::from(run_offline(tool)),
    }
}
