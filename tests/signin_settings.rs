mod common;

use std::ffi::OsStr;
use std::process::Command;

use tiny_skill_sync::win::{cred, signin::EnvKeys};

#[test]
fn signin_settings_runtime_test_copies_never_select_the_real_target() {
    const CASE: &str = "TSS_SIGNIN_SETTINGS_TARGET_CASE";
    if let Ok(scope) = std::env::var(CASE) {
        let name = cred::target();
        assert_ne!(name, cred::TOKEN_TARGET);
        if scope == "empty TSS_HOME" {
            assert_eq!(std::env::var_os("TSS_HOME").as_deref(), Some(OsStr::new("")));
            assert_eq!(name, "tiny-skill-sync-test:github-token");
        } else {
            assert!(name.starts_with("tiny-skill-sync-test:github-token-"));
        }
        let keys = EnvKeys::from_env();
        if scope == "TSS_TEST_ROOT" {
            assert!(matches!(keys, EnvKeys::Windows));
        } else {
            assert!(matches!(keys, EnvKeys::ProcessOnly));
        }
        return;
    }

    // Integration binaries link the production library. Check both runtime guards without opening any credential.
    let exe = std::env::current_exe().unwrap();
    let disposable = std::env::current_dir().unwrap().join(format!("tss-signin-settings-{}", tiny_skill_sync::fsx::unique_suffix()));
    for (scope, var, value) in [
        ("TSS_HOME", "TSS_HOME", disposable.as_os_str()),
        ("TSS_TEST_ROOT", "TSS_TEST_ROOT", disposable.as_os_str()),
        ("empty TSS_HOME", "TSS_HOME", OsStr::new("")),
    ] {
        let output = Command::new(&exe)
            .args(["--quiet", "--exact", "signin_settings_runtime_test_copies_never_select_the_real_target"])
            .env_remove("TSS_HOME")
            .env_remove("TSS_TEST_ROOT")
            .env(var, value)
            .env(CASE, scope)
            .output()
            .unwrap();
        assert!(output.status.success(), "runtime isolation failed for {scope}");
        assert!(
            String::from_utf8_lossy(&output.stdout).lines().any(|line| line.starts_with("test result: ok. 1 passed;")),
            "the runtime isolation probe did not run exactly one test for {scope}",
        );
    }
}

#[test]
fn signin_settings_integration_fixtures_refuse_the_real_target() {
    const CHILD: &str = "TSS_SIGNIN_SETTINGS_FIXTURE_GUARD";
    if std::env::var_os(CHILD).is_some() {
        assert!(std::panic::catch_unwind(|| drop(common::World::new("credential-guard"))).is_err(), "the fixture accepted the real credential target");
        return;
    }

    let base = std::env::current_dir().unwrap();
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--quiet", "--exact", "signin_settings_integration_fixtures_refuse_the_real_target", "--nocapture"])
        .env_remove("TSS_HOME")
        .env_remove("TSS_TEST_ROOT")
        .env("TSS_NO_SAVED_TOKEN", "1")
        .env("TMP", &base)
        .env("TEMP", base)
        .env(CHILD, "1")
        .output()
        .unwrap();
    assert!(output.status.success(), "the fixture guard probe failed");
    assert!(String::from_utf8_lossy(&output.stderr).contains("Integration tests need a disposable TSS_HOME or TSS_TEST_ROOT."));
    assert!(String::from_utf8_lossy(&output.stdout).lines().any(|line| line.starts_with("test result: ok. 1 passed;")));
}

#[test]
fn signin_settings_refuses_token_shaped_names_before_touching_config() {
    use std::{fs, path::PathBuf};
    use tiny_skill_sync::{config, secret::Secret};

    struct Fixture(PathBuf);
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let exe = std::env::current_exe().unwrap();
    let root = std::env::var_os("TSS_TEST_ROOT").map_or_else(|| exe.parent().unwrap().to_path_buf(), PathBuf::from);
    let dir = root.join(format!("tss-signin-settings-{}", tiny_skill_sync::fsx::unique_suffix()));
    fs::create_dir(&dir).unwrap();
    let dir = Fixture(dir);
    let file = dir.0.join(config::CONFIG_FILE);
    // Unreadable settings prevent even an unguarded save from writing the test value.
    let original = b"not JSON";
    fs::write(&file, original).unwrap();
    let token = Secret::new(format!("ghp_{}", "x".repeat(36)));
    let result = config::save_token_env(&file, token.expose());
    assert!(matches!(result, Err(message) if message == "That looks like a GitHub token. Use Paste a token instead."));
    assert!(fs::read(&file).unwrap() == original);
    assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 1, "validation must not create even a settings lock");
}
