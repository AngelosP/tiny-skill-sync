//! The GitHub token in Windows Credential Manager: a generic credential of the current user, kept on this machine only.

use std::ffi::OsStr;
use std::io;
use std::path::Path;
use std::ptr::{null, null_mut};
use std::sync::OnceLock;

use windows_sys::Win32::Foundation::{CloseHandle, ERROR_NOT_FOUND, HANDLE, WAIT_ABANDONED, WAIT_FAILED, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows_sys::Win32::Security::Credentials::{CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW, CredFree, CredReadW, CredWriteW};
use windows_sys::Win32::System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject};

use crate::secret::Secret;
use crate::win::wide;

/// The real credential target. For the name actually in use, call [`target`].
pub const TOKEN_TARGET: &str = "tiny-skill-sync:github-token";
const TEST_TOKEN_TARGET: &str = "tiny-skill-sync-test:github-token";

/// The one Credential Manager target used by this process. Test builds and processes with `TSS_HOME` or
/// `TSS_TEST_ROOT` always use a `tiny-skill-sync-test:` target, tagged with the disposable folder if provided.
pub fn target() -> &'static str {
    static TARGET: OnceLock<String> = OnceLock::new();
    TARGET.get_or_init(|| choose_target(cfg!(test), std::env::var_os("TSS_HOME").as_deref(), std::env::var_os("TSS_TEST_ROOT").as_deref()))
}

fn choose_target(is_test: bool, home: Option<&OsStr>, test_root: Option<&OsStr>) -> String {
    match home.or(test_root) {
        Some(path) if !path.is_empty() => format!("{TEST_TOKEN_TARGET}-{}", crate::config::instance_tag(Path::new(path))),
        Some(_) => TEST_TOKEN_TARGET.to_owned(),
        None if is_test => TEST_TOKEN_TARGET.to_owned(),
        None => TOKEN_TARGET.to_owned(),
    }
}

struct TokenWriteLock(HANDLE);

impl TokenWriteLock {
    fn take(target: &str) -> io::Result<Self> {
        let name = wide(&format!(r"Local\{target}:write"));
        let handle = unsafe { CreateMutexW(null(), 0, name.as_ptr()) };
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        let error = match unsafe { WaitForSingleObject(handle, 0) } {
            WAIT_OBJECT_0 | WAIT_ABANDONED => return Ok(Self(handle)),
            WAIT_TIMEOUT => io::Error::new(io::ErrorKind::WouldBlock, "another copy is saving or removing the token; try again"),
            WAIT_FAILED => io::Error::last_os_error(),
            _ => io::Error::other("Windows could not lock the saved token"),
        };
        unsafe { CloseHandle(handle) };
        Err(error)
    }
}

impl Drop for TokenWriteLock {
    fn drop(&mut self) {
        unsafe { ReleaseMutex(self.0) };
        unsafe { CloseHandle(self.0) };
    }
}

/// Credential Manager's own dialog and `cmdkey` store text as UTF-16; other tools store UTF-8. Accept both.
/// (A token is plain ASCII, so a blob whose every second byte is zero is UTF-16.)
pub fn decode_blob(bytes: &[u8]) -> Option<String> {
    let utf16 = bytes.len() >= 2 && bytes.len() % 2 == 0 && bytes.chunks_exact(2).all(|c| c[1] == 0);
    let text = if utf16 {
        let units: Vec<u16> = bytes.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        String::from_utf16(&units).ok()?
    } else {
        String::from_utf8(bytes.to_vec()).ok()?
    };
    let trimmed = text.trim_matches(|c: char| c.is_whitespace() || c == '\0');
    if trimmed.is_empty() { None } else { Some(trimmed.to_string()) }
}

fn read_at(target: &str) -> io::Result<Option<Secret>> {
    let target = wide(target);
    let mut found: *mut CREDENTIALW = null_mut();
    if unsafe { CredReadW(target.as_ptr(), CRED_TYPE_GENERIC, 0, &mut found) } == 0 {
        let e = io::Error::last_os_error();
        return if e.raw_os_error() == Some(ERROR_NOT_FOUND as i32) { Ok(None) } else { Err(e) };
    }
    // SAFETY: CredReadW succeeded, so `found` points to a credential that stays valid until CredFree.
    let cred = unsafe { &*found };
    let blob = if cred.CredentialBlob.is_null() || cred.CredentialBlobSize == 0 {
        &[][..]
    } else {
        unsafe { std::slice::from_raw_parts(cred.CredentialBlob, cred.CredentialBlobSize as usize) }
    };
    let secret = decode_blob(blob).map(Secret::new);
    unsafe { CredFree(found.cast()) };
    secret.map(Some).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "Could not read the saved token."))
}

fn write_at(target: &str, secret: &str) -> io::Result<()> {
    let target = wide(target);
    let user = wide("tiny-skill-sync");
    let mut blob: Vec<u8> = secret.encode_utf16().flat_map(u16::to_le_bytes).collect();
    // SAFETY: CREDENTIALW is plain data; all-zero means "no optional fields".
    let mut cred: CREDENTIALW = unsafe { std::mem::zeroed() };
    cred.Type = CRED_TYPE_GENERIC;
    cred.TargetName = target.as_ptr() as *mut u16;
    cred.UserName = user.as_ptr() as *mut u16;
    cred.CredentialBlobSize = blob.len() as u32;
    cred.CredentialBlob = blob.as_mut_ptr();
    cred.Persist = CRED_PERSIST_LOCAL_MACHINE;
    let ok = unsafe { CredWriteW(&cred, 0) };
    let result = if ok == 0 { Err(io::Error::last_os_error()) } else { Ok(()) };
    blob.fill(0);
    result
}

fn delete_at(target: &str) -> io::Result<bool> {
    let target = wide(target);
    if unsafe { CredDeleteW(target.as_ptr(), CRED_TYPE_GENERIC, 0) } != 0 {
        return Ok(true);
    }
    let e = io::Error::last_os_error();
    if e.raw_os_error() == Some(ERROR_NOT_FOUND as i32) { Ok(false) } else { Err(e) }
}

fn saved_token_disabled() -> bool {
    std::env::var_os("TSS_NO_SAVED_TOKEN").is_some()
}

fn disabled_error() -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, "Access to the saved token is disabled.")
}

fn read_token_using(disabled: bool, read: impl FnOnce(&str) -> io::Result<Option<Secret>>) -> io::Result<Option<Secret>> {
    if disabled { Err(disabled_error()) } else { read(target()) }
}

/// Returns `None` only when there is no entry, not when reading it failed or was disabled.
pub(super) fn read_token_checked() -> io::Result<Option<Secret>> {
    read_token_using(saved_token_disabled(), read_at)
}

pub fn read_token() -> Option<Secret> {
    read_token_checked().ok().flatten()
}

pub fn has_token() -> bool {
    read_token().is_some()
}

fn change_token<T>(name: &str, change: impl FnOnce(&str) -> io::Result<T>) -> io::Result<T> {
    let _lock = TokenWriteLock::take(name)?;
    change(name)
}

fn change_token_using<T>(name: &str, disabled: bool, change: impl FnOnce(&str) -> io::Result<T>) -> io::Result<T> {
    if disabled && name == TOKEN_TARGET {
        return Err(disabled_error());
    }
    change(name)
}

pub fn write_token(token: &str) -> io::Result<()> {
    write_token_using(target(), saved_token_disabled(), token, |name, token| change_token(name, |name| write_at(name, token)))
}

fn write_token_using(name: &str, disabled: bool, token: &str, write: impl FnOnce(&str, &str) -> io::Result<()>) -> io::Result<()> {
    let token = token.trim();
    if token.is_empty() || token.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "a token has no spaces or line breaks"));
    }
    change_token_using(name, disabled, |name| write(name, token))
}

/// Returns true when a token was stored and is now gone.
pub fn delete_token() -> io::Result<bool> {
    delete_token_using(target(), saved_token_disabled(), |name| change_token(name, delete_at))
}

fn delete_token_using(name: &str, disabled: bool, delete: impl FnOnce(&str) -> io::Result<bool>) -> io::Result<bool> {
    change_token_using(name, disabled, delete)
}

/// Re-reads the saved token and removes it only if it still equals the credential the caller checked.
/// Returns false when reads are disabled, the entry is missing, or its value changed. Call only with consent.
/// The lock prevents a cooperating copy in this Windows session from writing between the read and delete.
/// Windows has no atomic compare-and-delete for writes made directly in Credential Manager by other tools.
pub fn delete_token_if_matches(expected: &Secret) -> io::Result<bool> {
    delete_token_if_matches_using(expected, saved_token_disabled(), read_at, delete_at)
}

fn delete_token_if_matches_using(
    expected: &Secret,
    disabled: bool,
    read: impl FnOnce(&str) -> io::Result<Option<Secret>>,
    delete: impl FnOnce(&str) -> io::Result<bool>,
) -> io::Result<bool> {
    if disabled {
        return Ok(false);
    }
    change_token(target(), |target| match read(target)? {
        Some(current) if current.expose() == expected.expose() => delete(target),
        _ => Ok(false),
    })
}

#[cfg(test)]
pub(super) fn test_canary() -> Secret {
    use std::hash::{BuildHasher, RandomState};

    let rng = RandomState::new();
    let letters = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ";
    Secret::new(format!("ghp_{}", (0..36).map(|i| letters[(rng.hash_one(i) % letters.len() as u64) as usize] as char).collect::<String>()))
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    #[test]
    fn signin_settings_never_selects_the_real_credential_target_in_unit_tests() {
        assert!(target().starts_with("tiny-skill-sync-test:"));
        assert!(choose_target(true, None, None).starts_with("tiny-skill-sync-test:"));
        assert_eq!(choose_target(false, None, None), TOKEN_TARGET);
        let first = choose_target(false, Some(OsStr::new(r"C:\tss-test\one")), None);
        let second = choose_target(false, Some(OsStr::new(r"C:\tss-test\two")), None);
        assert_ne!(first, second, "different sandbox copies do not share their saved token");
        assert!(first.starts_with("tiny-skill-sync-test:") && second.starts_with("tiny-skill-sync-test:"));
        assert!(choose_target(false, None, Some(OsStr::new(r"C:\tss-test"))).starts_with("tiny-skill-sync-test:"));
        assert!(choose_target(false, Some(OsStr::new("")), None).starts_with("tiny-skill-sync-test:"));
    }

    #[test]
    fn signin_settings_credential_operations_use_only_the_chosen_target_and_compare_before_delete() {
        const CHILD: &str = "TSS_SIGNIN_SETTINGS_CREDENTIAL_TARGET";
        let Ok(expected_target) = std::env::var(CHILD) else {
            let home = std::env::current_dir().unwrap().join(format!("tss-cred-{}", crate::fsx::unique_suffix()));
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--quiet", "--exact", "win::cred::tests::signin_settings_credential_operations_use_only_the_chosen_target_and_compare_before_delete"])
                .env(CHILD, format!("{TEST_TOKEN_TARGET}-{}", crate::config::instance_tag(&home)))
                .env("TSS_HOME", &home)
                .output()
                .unwrap();
            assert!(output.status.success(), "the isolated credential comparison failed");
            assert!(String::from_utf8_lossy(&output.stdout).lines().any(|line| line.starts_with("test result: ok. 1 passed;")));
            return;
        };
        assert_eq!(target(), expected_target, "compare and delete must not use a shared test lock");
        let refused = test_canary();
        let replacement = test_canary();
        assert!(refused.expose() != replacement.expose());
        let check = |name: &str| {
            assert_eq!(name, target());
            assert!(name.starts_with("tiny-skill-sync-test:"));
        };

        let read = read_token_using(false, |name| {
            check(name);
            Ok(Some(Secret::new(refused.expose())))
        });
        assert!(read.unwrap().is_some_and(|s| s.expose() == refused.expose()));
        assert_eq!(read_token_using(true, |_| panic!("reads are disabled")).unwrap_err().kind(), io::ErrorKind::PermissionDenied);
        write_token_using(target(), false, replacement.expose(), |name, written| {
            check(name);
            assert!(written == replacement.expose());
            Ok(())
        })
        .unwrap();
        assert!(
            delete_token_using(target(), false, |name| {
                check(name);
                Ok(true)
            })
            .unwrap()
        );

        for (stored, want_delete) in [(Some(&refused), true), (Some(&replacement), false), (None, false)] {
            let reread = Cell::new(false);
            let dropped = delete_token_if_matches_using(
                &refused,
                false,
                |name| {
                    check(name);
                    reread.set(true);
                    if want_delete {
                        let error = std::thread::scope(|scope| {
                            scope
                                .spawn(|| {
                                    write_token_using(target(), false, replacement.expose(), |name, _| {
                                        change_token(name, |_| panic!("a replacement slipped in"))
                                    })
                                })
                                .join()
                                .unwrap()
                        })
                        .unwrap_err();
                        assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
                    }
                    Ok(stored.map(|value| Secret::new(value.expose())))
                },
                |name| {
                    check(name);
                    assert!(reread.get() && want_delete);
                    Ok(true)
                },
            )
            .unwrap();
            assert!(reread.get());
            assert_eq!(dropped, want_delete);
        }
        assert!(!delete_token_if_matches_using(&refused, true, |_| panic!("reads are disabled"), |_| panic!("no read, no delete")).unwrap());
        let denied =
            delete_token_if_matches_using(&refused, false, |_| Err(io::ErrorKind::PermissionDenied.into()), |_| panic!("failed read, no delete")).unwrap_err();
        assert_eq!(denied.kind(), io::ErrorKind::PermissionDenied);
    }

    #[test]
    fn a_failed_credential_read_is_not_reported_as_an_absent_entry() {
        let result = read_token_using(false, |_| Err(io::ErrorKind::PermissionDenied.into()));
        assert_eq!(result.err().map(|error| error.kind()), Some(io::ErrorKind::PermissionDenied));
        assert!(read_token_using(false, |_| Ok(None)).unwrap().is_none());
    }

    #[test]
    fn blobs_are_decoded_from_utf16_or_utf8() {
        let utf16: Vec<u8> = "ghp_abc123".encode_utf16().flat_map(u16::to_le_bytes).collect();
        assert_eq!(decode_blob(&utf16).as_deref(), Some("ghp_abc123"));
        assert_eq!(decode_blob(b"ghp_abc123\r\n").as_deref(), Some("ghp_abc123"));
        assert_eq!(decode_blob(b"ab").as_deref(), Some("ab"));
        assert_eq!(decode_blob(b""), None);
        assert_eq!(decode_blob(b"  \0 "), None);
        assert_eq!(decode_blob(&[0xff, 0xfe, 0xfd]), None);
    }

    #[test]
    fn a_credential_round_trips_and_deletes_cleanly() {
        struct TestTarget(String);
        impl Drop for TestTarget {
            fn drop(&mut self) {
                let _ = delete_at(&self.0);
            }
        }
        let fixture = TestTarget(format!("{TEST_TOKEN_TARGET}-{}", crate::fsx::unique_suffix()));
        let target = &fixture.0;
        let first = test_canary();
        let second = test_canary();
        assert!(read_at(target).unwrap().is_none());
        write_at(target, first.expose()).unwrap();
        assert!(read_at(target).unwrap().unwrap().expose() == first.expose());
        write_at(target, second.expose()).unwrap();
        assert!(read_at(target).unwrap().unwrap().expose() == second.expose());
        assert!(delete_at(target).unwrap());
        assert!(read_at(target).unwrap().is_none());
        assert!(!delete_at(target).unwrap(), "deleting what is not there is not an error");
    }

    #[test]
    fn signin_settings_refuses_real_writes_and_deletes_when_saved_token_use_is_disabled() {
        let token = test_canary();
        for (name, disabled, allowed) in [
            (TOKEN_TARGET, true, false),
            (TOKEN_TARGET, false, true),
            (TEST_TOKEN_TARGET, true, true),
            ("tiny-skill-sync-test:github-token-fixture", true, true),
        ] {
            let calls = Cell::new(0);
            let write = write_token_using(name, disabled, token.expose(), |actual, _| {
                assert_eq!(actual, name);
                calls.set(calls.get() + 1);
                Ok(())
            });
            let delete = delete_token_using(name, disabled, |actual| {
                assert_eq!(actual, name);
                calls.set(calls.get() + 1);
                Ok(true)
            });
            let want_error = (!allowed).then_some(io::ErrorKind::PermissionDenied);
            assert_eq!(write.err().map(|error| error.kind()), want_error, "write guard for {name} with reads disabled: {disabled}");
            assert_eq!(delete.err().map(|error| error.kind()), want_error, "delete guard for {name} with reads disabled: {disabled}");
            assert_eq!(calls.get(), if allowed { 2 } else { 0 });
        }
    }

    #[test]
    fn tokens_with_whitespace_are_refused_before_anything_is_stored() {
        assert!(write_token("two words").is_err());
        assert!(write_token("   ").is_err());
        assert!(write_token("line\nbreak").is_err());
    }
}
