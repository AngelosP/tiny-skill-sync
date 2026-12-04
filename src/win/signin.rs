//! Read-only discovery for the GitHub sign-in wizard. It never saves or returns a token during detection.

use std::io;
use std::path::Path;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, Ordering};

use windows_sys::Win32::Foundation::{ERROR_MORE_DATA, ERROR_SUCCESS};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_NOEXPAND, RRF_RT_REG_EXPAND_SZ, RRF_RT_REG_SZ, RRF_ZEROONFAILURE, RegGetValueW,
};

use super::proc::{Captured, GhTokenRead, Tools, gh_token_at, git_credential_config_at};
use super::wide;
use crate::autostart::TEST_ROOT;
use crate::secret::Secret;
use crate::signin::{DEFAULT_TOKEN_ENV, Detection, EnvDetection, EnvState, GhDetection, GhSignIn, GitDetection, looks_like_token, validate_token_env};

/// Registry locations to read before falling back to the process environment.
pub enum EnvKeys {
    /// The normal Windows user and system environment keys.
    Windows,
    /// Disposable keys for tests. Both paths are relative to HKCU under `Software\tiny-skill-sync-test`.
    Isolated {
        /// The disposable key standing in for the user's environment.
        user: String,
        /// The disposable key standing in for the system environment.
        system: String,
    },
    /// No registry reads, for isolated script runs that set only the child's environment.
    ProcessOnly,
}

impl EnvKeys {
    /// Use the normal registry keys unless `TSS_HOME` is set, in which case only the process can supply a value.
    pub fn from_env() -> Self {
        if std::env::var_os("TSS_HOME").is_some() { Self::ProcessOnly } else { Self::Windows }
    }
}

/// Detects the available ways on request without starting a sign-in.
/// A corrupt configured name falls back to the default. Run this on the worker; it may start short-lived tools.
pub fn detect(tools: &Tools, keys: &EnvKeys, name: &str, cancel: &AtomicBool) -> Detection {
    detect_with(tools, name, cancel, gh_token_at, git_credential_config_at, |name| lookup_env(keys, name))
}

fn detect_with(
    tools: &Tools,
    name: &str,
    cancel: &AtomicBool,
    gh: impl FnOnce(&Path, &AtomicBool) -> io::Result<GhTokenRead>,
    git: impl FnOnce(&Path, &AtomicBool) -> io::Result<Captured>,
    env: impl FnOnce(&str) -> EnvValue,
) -> Detection {
    let name = if validate_token_env(name).is_ok() { name } else { DEFAULT_TOKEN_ENV };
    let active = || !cancel.load(Ordering::Relaxed);
    let gh = tools.gh.as_deref().map_or(GhDetection::NotFound, |path| describe_gh(path, active().then(|| gh(path, cancel))));
    let git = tools.git.as_deref().map_or(GitDetection::NotFound, |path| describe_git(path, active().then(|| git(path, cancel))));
    let env = describe_env(name, if active() { env(name) } else { EnvValue::Unset });
    Detection { gh, git, env }
}

fn describe_gh(path: &Path, result: Option<io::Result<GhTokenRead>>) -> GhDetection {
    let sign_in = match result {
        Some(Ok(GhTokenRead::Token(token))) if looks_like_token(token.expose()) => GhSignIn::SignedIn,
        Some(Ok(GhTokenRead::SignedOut)) => GhSignIn::SignedOut,
        Some(Err(e)) if e.kind() == io::ErrorKind::NotFound => return GhDetection::NotFound,
        _ => GhSignIn::NotChecked,
    };
    GhDetection::Found { path: path.to_owned(), sign_in }
}

fn describe_git(path: &Path, result: Option<io::Result<Captured>>) -> GitDetection {
    match result {
        Some(Ok(output)) if output.code == 0 && !output.stdout_cut && has_git_credential_manager(&output.stdout) => {
            GitDetection::WithCredentialManager(path.to_owned())
        }
        Some(Err(e)) if e.kind() == io::ErrorKind::NotFound => GitDetection::NotFound,
        _ => GitDetection::WithoutHelper(path.to_owned()),
    }
}

fn is_helper_key(key: &str) -> bool {
    if key == "credential.helper" {
        return true;
    }
    let Some(url) = key.strip_prefix("credential.").and_then(|key| key.strip_suffix(".helper")) else { return false };
    let host = url.strip_suffix('/').unwrap_or(url);
    host.eq_ignore_ascii_case("https://github.com") || host.eq_ignore_ascii_case("https://github.com:443")
}

// Match the helper the sign-in runner pins, not legacy helper names it cannot run.
fn has_git_credential_manager(output: &[u8]) -> bool {
    let Ok(text) = std::str::from_utf8(output) else { return false };
    let mut found = false;
    for line in text.lines() {
        let (key, value) = line.split_once(|c: char| c.is_ascii_whitespace() || c == '=').unwrap_or((line, ""));
        if is_helper_key(key) {
            match value.trim_ascii() {
                "manager" => found = true,
                "" => found = false, // An empty helper resets the list in Git.
                _ => {}
            }
        }
    }
    found
}

/// Checks just the named variable for the wizard's name field, without returning its value.
/// Run on the worker. Invalid names are refused before any lookup, with the shared validator's message.
pub fn detect_env(keys: &EnvKeys, name: &str) -> Result<EnvDetection, &'static str> {
    Ok(describe_env(name, checked_env(name, |name| lookup_env(keys, name))?))
}

/// Reads a token-shaped value only when the user chooses to use it. It does not save it or contact GitHub.
/// It validates both the name and the current value again before returning the candidate to the worker.
pub fn read_env_token(keys: &EnvKeys, name: &str) -> Result<Secret, String> {
    match checked_env(name, |name| lookup_env(keys, name))? {
        EnvValue::Token(token) => Ok(token),
        EnvValue::Unset => Err("No token was found in that environment variable.".to_owned()),
        EnvValue::NotTokenShaped => Err("The environment variable does not look like it holds a GitHub token. Nothing was sent to GitHub.".to_owned()),
    }
}

enum EnvValue {
    Unset,
    NotTokenShaped,
    Token(Secret),
}

impl EnvValue {
    fn from_text(value: String) -> Self {
        let secret = Secret::new(value);
        if looks_like_token(secret.expose()) { Self::Token(secret) } else { Self::NotTokenShaped }
    }
}

fn describe_env(name: &str, value: EnvValue) -> EnvDetection {
    let state = match value {
        EnvValue::Unset => EnvState::Unset,
        EnvValue::NotTokenShaped => EnvState::NotTokenShaped,
        EnvValue::Token(_) => EnvState::TokenShaped,
    };
    EnvDetection { name: name.to_owned(), state }
}

fn checked_env(name: &str, lookup: impl FnOnce(&str) -> EnvValue) -> Result<EnvValue, &'static str> {
    validate_token_env(name)?;
    Ok(lookup(name))
}

fn lookup_env(keys: &EnvKeys, name: &str) -> EnvValue {
    let keys = if cfg!(test) && matches!(keys, EnvKeys::Windows) { &EnvKeys::ProcessOnly } else { keys };
    lookup_env_with(keys, name, registry_value, |name| match std::env::var(name) {
        Ok(value) => EnvValue::from_text(value),
        Err(std::env::VarError::NotPresent) => EnvValue::Unset,
        Err(std::env::VarError::NotUnicode(_)) => EnvValue::NotTokenShaped,
    })
}

fn lookup_env_with(keys: &EnvKeys, name: &str, read: impl Fn(HKEY, &str, &str) -> EnvValue, process: impl FnOnce(&str) -> EnvValue) -> EnvValue {
    let test_key = |key: &str| key.strip_prefix(TEST_ROOT).and_then(|rest| rest.strip_prefix('\\')).is_some_and(|rest| !rest.is_empty());
    let roots = match keys {
        EnvKeys::Windows => {
            [Some((HKEY_CURRENT_USER, "Environment")), Some((HKEY_LOCAL_MACHINE, r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment"))]
        }
        EnvKeys::Isolated { user, system } => {
            [test_key(user).then_some((HKEY_CURRENT_USER, user.as_str())), test_key(system).then_some((HKEY_CURRENT_USER, system.as_str()))]
        }
        EnvKeys::ProcessOnly => [None, None],
    };
    roots.into_iter().flatten().map(|(root, path)| read(root, path, name)).find(|value| !matches!(value, EnvValue::Unset)).unwrap_or_else(|| process(name))
}

fn registry_value(root: HKEY, key: &str, name: &str) -> EnvValue {
    let (key, name) = (wide(key), wide(name));
    // At most 512 ASCII characters can be a token. Leave room for the string terminator and one extra unit.
    let mut units = [0u16; 514];
    let mut bytes = size_of_val(&units) as u32;
    let flags = RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ | RRF_NOEXPAND | RRF_ZEROONFAILURE;
    let status = unsafe { RegGetValueW(root, key.as_ptr(), name.as_ptr(), flags, null_mut(), units.as_mut_ptr().cast(), &mut bytes) };
    let value = match status {
        ERROR_SUCCESS if bytes % 2 == 0 => {
            let raw = &units[..(bytes as usize / 2).min(units.len())];
            let raw = raw.strip_suffix(&[0]).unwrap_or(raw);
            String::from_utf16(raw).map_or(EnvValue::NotTokenShaped, EnvValue::from_text)
        }
        ERROR_SUCCESS | ERROR_MORE_DATA => EnvValue::NotTokenShaped,
        _ => EnvValue::Unset,
    };
    for unit in &mut units {
        unsafe { std::ptr::write_volatile(unit, 0) };
    }
    std::sync::atomic::compiler_fence(Ordering::SeqCst);
    value
}

#[cfg(test)]
mod tests {
    use std::process::Command;
    use std::ptr::null;

    use windows_sys::Win32::System::Registry::{
        KEY_SET_VALUE, REG_EXPAND_SZ, REG_OPTION_NON_VOLATILE, REG_SZ, REG_VALUE_TYPE, RegCloseKey, RegCreateKeyExW, RegDeleteTreeW, RegSetValueExW,
    };

    use super::*;
    use crate::win::cred::test_canary;

    struct RegistryFixture(String);

    impl RegistryFixture {
        fn new() -> Self {
            Self(format!(r"{TEST_ROOT}\signin-{}", crate::fsx::unique_suffix()))
        }

        fn put(key: &str, name: &str, kind: REG_VALUE_TYPE, value: &str) {
            let mut handle = null_mut();
            let status = unsafe {
                RegCreateKeyExW(HKEY_CURRENT_USER, wide(key).as_ptr(), 0, null(), REG_OPTION_NON_VOLATILE, KEY_SET_VALUE, null(), &mut handle, null_mut())
            };
            assert_eq!(status, ERROR_SUCCESS);
            let value = wide(value);
            let status = unsafe { RegSetValueExW(handle, wide(name).as_ptr(), 0, kind, value.as_ptr().cast(), (value.len() * 2) as u32) };
            unsafe { RegCloseKey(handle) };
            assert_eq!(status, ERROR_SUCCESS);
        }
    }

    impl Drop for RegistryFixture {
        fn drop(&mut self) {
            unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, wide(&self.0).as_ptr()) };
        }
    }

    #[test]
    fn signin_settings_reports_a_selected_variable_without_returning_its_value() {
        let name = format!("TSS_{}", crate::fsx::unique_suffix());
        let fixture = RegistryFixture::new();
        let user = format!(r"{}\user", fixture.0);
        let system = format!(r"{}\system", fixture.0);
        let value = test_canary();
        let fallback_value = test_canary();
        RegistryFixture::put(&system, &name, REG_EXPAND_SZ, fallback_value.expose());
        let keys = EnvKeys::Isolated { user, system };
        assert!(read_env_token(&keys, &name).is_ok_and(|token| token.expose() == fallback_value.expose()));
        let EnvKeys::Isolated { user, .. } = &keys else { unreachable!() };
        RegistryFixture::put(user, &format!("{name}_OTHER"), REG_SZ, value.expose());
        RegistryFixture::put(user, &name, REG_SZ, "not a GitHub token");
        assert_eq!(detect_env(&keys, &name).unwrap().state, EnvState::NotTokenShaped);
        assert!(read_env_token(&keys, &name).is_err(), "a higher-priority invalid value must not fall through to a different token");
        let oversized = Secret::new(format!("{}{}", value.expose(), "x".repeat(500)));
        RegistryFixture::put(user, &name, REG_SZ, oversized.expose());
        assert_eq!(detect_env(&keys, &name).unwrap().state, EnvState::NotTokenShaped);
        let missing = format!("{name}_ABSENT");
        assert_eq!(detect_env(&keys, &missing).unwrap().state, EnvState::Unset);
        assert!(read_env_token(&keys, &missing).is_err());
        RegistryFixture::put(user, &name, REG_SZ, value.expose());
        let detection = detect_env(&keys, &name);
        let read = read_env_token(&keys, &name);
        let detection = detection.unwrap();
        assert_eq!(detection.name, name);
        assert_eq!(detection.state, EnvState::TokenShaped);
        assert!(!format!("{detection:?}").contains(value.expose()));
        assert!(read.is_ok_and(|token| token.expose() == value.expose()));
    }

    #[test]
    fn signin_settings_process_fallback_does_not_expand_registry_values() {
        const CHILD_KEY: &str = "TSS_SIGNIN_SETTINGS_REGISTRY_FIXTURE";
        const CHILD_NAME: &str = "TSS_SIGNIN_SETTINGS_PROCESS_NAME";
        if let Ok(user) = std::env::var(CHILD_KEY) {
            let name = std::env::var(CHILD_NAME).unwrap();
            let keys = EnvKeys::Isolated { system: format!(r"{user}\system"), user };
            assert_eq!(detect_env(&keys, &name).unwrap().state, EnvState::TokenShaped);
            assert_eq!(detect_env(&keys, &format!("{name}_RAW")).unwrap().state, EnvState::NotTokenShaped);
            assert!(read_env_token(&keys, &format!("{name}_RAW")).is_err());
            return;
        }

        let fixture = RegistryFixture::new();
        let name = format!("TSS_{}", crate::fsx::unique_suffix());
        RegistryFixture::put(&fixture.0, &format!("{name}_RAW"), REG_EXPAND_SZ, &format!("%{name}%"));
        let value = test_canary();
        let output = Command::new(std::env::current_exe().unwrap())
            .args(["--quiet", "--exact", "win::signin::tests::signin_settings_process_fallback_does_not_expand_registry_values"])
            .env(CHILD_KEY, &fixture.0)
            .env(CHILD_NAME, &name)
            .env(&name, value.expose())
            .output()
            .unwrap();
        assert!(output.status.success(), "the registry probe failed");
        assert!(
            String::from_utf8_lossy(&output.stdout).lines().any(|line| line.starts_with("test result: ok. 1 passed;")),
            "the registry probe did not run exactly one test",
        );
    }

    #[test]
    fn signin_settings_windows_lookup_uses_user_then_system_then_process() {
        use std::cell::Cell;

        let name = "BUILD_PREFER_THIS_NAME";
        let checked = Cell::new(0);
        let value = test_canary();
        let result = lookup_env_with(
            &EnvKeys::Windows,
            name,
            |hive, key, read_name| {
                assert_eq!(read_name, name);
                match key {
                    "Environment" if hive == HKEY_CURRENT_USER => assert_eq!(checked.replace(1), 0),
                    r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment" if hive == HKEY_LOCAL_MACHINE => assert_eq!(checked.replace(2), 1),
                    _ => panic!("looked in the wrong registry location"),
                }
                EnvValue::Unset
            },
            |read_name| {
                assert_eq!(read_name, name);
                assert_eq!(checked.get(), 2);
                EnvValue::from_text(value.expose().to_owned())
            },
        );
        assert!(matches!(result, EnvValue::Token(ref secret) if secret.expose() == value.expose()));
    }

    #[test]
    fn signin_settings_invalid_names_are_refused_before_any_lookup() {
        for name in ["", "BAD=NAME", "name with spaces", "bad\0name"] {
            let want = validate_token_env(name).err();
            assert!(want.is_some());
            assert_eq!(checked_env(name, |_| panic!("a bad name reached the operating system")).err(), want);
            assert_eq!(detect_env(&EnvKeys::ProcessOnly, name).err(), want);
            assert_eq!(read_env_token(&EnvKeys::ProcessOnly, name).err().as_deref(), want);
        }
    }

    #[test]
    fn signin_settings_only_recognizes_the_supported_configured_helpers() {
        for (output, found) in [
            ("credential.helper manager\n", true),
            ("credential.helper=manager\r\n", true),
            ("credential.helper=manager-core\r\n", false),
            ("credential.helper store\ncredential.https://github.com.helper manager-core\n", false),
            ("credential.helper manager-core\ncredential.helper manager\n", true),
            ("credential.https://github.com:443/.helper manager\n", true),
            ("credential.helper manager\ncredential.helper \n", false),
            ("credential.helper \ncredential.helper manager\n", true),
            ("credential.helper \ncredential.helper manager-core\n", false),
            ("credential.https://example.com.helper manager\n", false),
            ("credential.https://github.com.evil.helper manager\n", false),
            ("credential.username manager\ncredential.helperfake manager\n", false),
            ("credential.helper !manager\ncredential.helper manager-other\n", false),
            ("credential.helper manager --option\ncredential.helper store\n", false),
            ("", false),
        ] {
            assert_eq!(has_git_credential_manager(output.as_bytes()), found);
        }
        for (code, cut) in [(0, true), (1, false), (128, false), (0, false)] {
            let path = Path::new(r"C:\tools\git.exe");
            let result = Captured { code, stdout: b"credential.helper manager\n".to_vec(), stderr: Vec::new(), stdout_cut: cut };
            let available = describe_git(path, Some(Ok(result)));
            let expected = if code == 0 && !cut { GitDetection::WithCredentialManager(path.into()) } else { GitDetection::WithoutHelper(path.into()) };
            assert_eq!(available, expected);
        }
    }

    #[test]
    fn signin_settings_gh_check_returns_only_a_path_and_sign_in_state() {
        let path = Path::new(r"C:\tools\gh.exe");
        let value = test_canary();
        for (result, sign_in) in [
            (Some(Ok(GhTokenRead::Token(Secret::new(value.expose())))), GhSignIn::SignedIn),
            (Some(Ok(GhTokenRead::Token(Secret::new("no-credential")))), GhSignIn::NotChecked),
            (Some(Ok(GhTokenRead::SignedOut)), GhSignIn::SignedOut),
            (Some(Ok(GhTokenRead::NoToken)), GhSignIn::NotChecked),
            (Some(Err(io::ErrorKind::TimedOut.into())), GhSignIn::NotChecked),
            (None, GhSignIn::NotChecked),
        ] {
            let facts = describe_gh(path, result);
            assert_eq!(facts, GhDetection::Found { path: path.into(), sign_in });
            assert!(!format!("{facts:?}").contains(value.expose()));
        }
        assert_eq!(describe_gh(path, Some(Err(io::ErrorKind::NotFound.into()))), GhDetection::NotFound);
        assert_eq!(describe_git(path, Some(Err(io::ErrorKind::NotFound.into()))), GitDetection::NotFound);
        assert_eq!(describe_git(path, Some(Err(io::ErrorKind::TimedOut.into()))), GitDetection::WithoutHelper(path.into()));
    }

    #[test]
    fn signin_settings_only_checks_the_named_variable_and_stops_after_cancel() {
        let cancel = AtomicBool::new(false);
        for (name, expected) in [("BUILD_PAT", "BUILD_PAT"), ("bad=name", DEFAULT_TOKEN_ENV)] {
            let facts = detect_with(
                &Tools::default(),
                name,
                &cancel,
                |_, _| panic!("no gh"),
                |_, _| panic!("no git"),
                |read| {
                    assert_eq!(read, expected);
                    EnvValue::NotTokenShaped
                },
            );
            assert_eq!(
                facts,
                Detection {
                    gh: GhDetection::NotFound,
                    git: GitDetection::NotFound,
                    env: EnvDetection { name: expected.to_owned(), state: EnvState::NotTokenShaped }
                }
            );
        }
        let tools = Tools { gh: Some(r"C:\tools\gh.exe".into()), git: Some(r"C:\tools\git.exe".into()) };
        let facts = detect_with(
            &tools,
            "BUILD_PAT",
            &cancel,
            |path, cancel| {
                assert_eq!(Some(path), tools.gh.as_deref());
                cancel.store(true, Ordering::Relaxed);
                Err(io::ErrorKind::Interrupted.into())
            },
            |_, _| panic!("git started after cancellation"),
            |_| panic!("environment checked after cancellation"),
        );
        assert_eq!(facts.gh, GhDetection::Found { path: tools.gh.unwrap(), sign_in: GhSignIn::NotChecked });
        assert_eq!(facts.git, GitDetection::WithoutHelper(tools.git.unwrap()));
        assert_eq!(facts.env.state, EnvState::Unset);
    }
}
