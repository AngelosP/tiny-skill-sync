//! Whatever goes wrong, nothing the user owns changes because of it: errors, cancels, limits and folders in use.

mod common;

use std::os::windows::fs::OpenOptionsExt;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use common::*;
use tiny_skill_sync::app::{self, Answer, App, Job, SettingsSource};
use tiny_skill_sync::board::Board;
use tiny_skill_sync::config::{Config, RepoConfig, save_token_env};
use tiny_skill_sync::engine::{ApplyResult, Engine, EngineError, Failure, Outcome, RepoReport, Resolution, SyncOptions, Which, probe_token};
use tiny_skill_sync::github::{self, FailureKind, Remote, RemoteError, RepoRef, TreeReply};
use tiny_skill_sync::reconcile::Verdict;
use tiny_skill_sync::secret::Secret;
use tiny_skill_sync::signin::{Need, NeedKind, ProbeResult};
use tiny_skill_sync::win::http::Response;

const ALL_KINDS: [FailureKind; 10] = [
    FailureKind::Auth,
    FailureKind::NotFound,
    FailureKind::RateLimited,
    FailureKind::Server,
    FailureKind::Redirect,
    FailureKind::Protocol,
    FailureKind::Network,
    FailureKind::TooLarge,
    FailureKind::Changed,
    FailureKind::Local,
];

#[test]
fn historical_unsafe_versions_are_errors_not_proof() {
    let w = World::new("historical-unsafe");
    let remote = FakeRemote::new();
    remote.seed(REPO, &[("skills/alpha/SKILL.md", "old"), ("skills/alpha/CON", "bad")]);
    remote.remove(REPO, "skills/alpha/CON");
    remote.put(REPO, "skills/alpha/SKILL.md", "new");
    w.write("alpha/SKILL.md", "edited");
    let before = w.skills_snapshot();
    let report = sync_all(&mut w.engine(&remote), &standard_config());
    assert!(matches!(only(&report).outcome, Outcome::Failed(_)), "{report:?}");
    assert_eq!(w.skills_snapshot(), before);
}

fn failure(repo: &RepoReport) -> &Failure {
    match &repo.outcome {
        Outcome::Failed(f) => f,
        other => panic!("expected a failed check, got {other:?}"),
    }
}

fn error(kind: FailureKind) -> RemoteError {
    RemoteError::new(kind, format!("{kind:?}, on purpose"))
}

#[test]
fn historical_failures_abort_the_repository_before_any_deletion_and_are_retried() {
    for kind in ALL_KINDS {
        for tree_failure in [false, true] {
            let w = World::new("historical-failure");
            let remote = FakeRemote::new();
            remote.seed(REPO, &[("skills/gone/SKILL.md", "gone"), ("skills/alpha/SKILL.md", "old")]);
            let cfg = standard_config();
            let mut engine = w.engine(&remote);
            sync_all(&mut engine, &cfg);
            // Forget alpha's ownership without a keep-mine choice, as an existing manually installed copy.
            let mut state = w.state();
            state.repo_mut("fx").remove_skill("alpha");
            state.repo_mut("fx").etag = None;
            state.save(&w.state_file()).unwrap();
            remote.remove(REPO, "skills/gone");
            remote.put(REPO, "skills/alpha/SKILL.md", "new");
            if tree_failure {
                remote.fail_historical_tree(REPO, Some(error(kind)));
            } else {
                remote.fail_history(REPO, Some(error(kind)));
            }
            let before = w.skills_snapshot();
            let report = sync_all(&mut engine, &cfg);
            assert!(matches!(only(&report).outcome, Outcome::Failed(_)), "{report:?}");
            assert_eq!(w.skills_snapshot(), before, "{kind:?}");
            assert!(w.state().repo("fx").unwrap().searches.is_empty(), "a failure is not cached as no match");
            remote.fail_history(REPO, None);
            remote.fail_historical_tree(REPO, None);
            sync_all(&mut engine, &cfg);
            assert!(!w.exists("gone"));
            assert_eq!(w.read("alpha/SKILL.md"), "new");
        }
    }
}

/// A repository that is checked with the user's token.
fn private(id: &str, name: &str) -> RepoConfig {
    RepoConfig { use_token: true, ..repo(id, name, "skills") }
}

// ---------------------------------------------------------------------------------------------------------------------
// Errors from GitHub
// ---------------------------------------------------------------------------------------------------------------------

#[test]
fn no_error_from_github_is_ever_read_as_a_deletion_or_changes_anything() {
    for kind in ALL_KINDS {
        let mut s = Setup::installed(&format!("err-{kind:?}"));
        // Upstream really did remove one skill and change another, so that a wrong reading of the error would show.
        s.remote.remove(REPO, "skills/gamma");
        s.remote.put(REPO, "skills/alpha/SKILL.md", ALPHA_V2);
        s.remote.fail_tree(REPO, Some(error(kind)));
        let before = s.w.snapshot();
        s.advance(3600);

        let report = s.sync();
        let repo = only(&report);

        assert_eq!(failure(repo).kind, kind);
        assert!(repo.skills.is_empty(), "{kind:?}: no decision was made");
        assert_eq!(s.w.snapshot(), before, "{kind:?}: not one file, and not the record, changed");
        let retry = s.engine.schedule().retry_of("fx").expect("the check is tried again later");
        let first_wait = if kind == FailureKind::Changed { 60 } else { 300 };
        assert_eq!((retry.failures, retry.not_before), (1, T0 + 3600 + first_wait), "{kind:?}");

        // The error goes away: what upstream really did is applied now, and only now.
        s.remote.fail_tree(REPO, None);
        let report = s.sync();
        assert_eq!(skill(only(&report), "gamma").result, ApplyResult::Done, "{kind:?}");
        assert_eq!(skill(only(&report), "alpha").result, ApplyResult::Done, "{kind:?}");
        assert!(s.engine.schedule().retry_of("fx").is_none(), "{kind:?}: a success ends the waiting");
    }
}

#[derive(Clone, Copy, Debug)]
enum RetrySite {
    Check,
    HistoryHead,
    SourcePreview,
    LocationPreview,
}

fn github_failure(status: u16, secondary: bool, authenticated: bool) -> RemoteError {
    let mut response = Response { status, ..Response::default() };
    if secondary {
        response.error_body = br#"{"message":"You have exceeded a secondary rate limit."}"#.to_vec();
    } else if status == 429 {
        response.headers = vec![("retry-after".into(), "720".into())];
    }
    github::failure(&response, REPO, authenticated, T0)
}

fn check_during_settings_edit(job: Job, edit: impl FnOnce(&Path) + Send + 'static) -> (World, RepoReport) {
    let w = World::new("settings-during-check");
    let path = w.paths().config_file();
    let mut cfg = standard_config();
    cfg.skills_dir = Some(w.skills.to_string_lossy().into_owned());
    cfg.save(&path).unwrap();
    let remote = FakeRemote::new();
    remote.put(REPO, "skills/alpha/SKILL.md", ALPHA_V1);
    let (mut engine, _) = w.engine_at(&remote, &FakeTokens::none());
    let mut app = App::new(cfg, w.skills.clone());
    app.set_settings_source(SettingsSource::new(path.clone(), w.root.clone()));
    let order = app.next_order().unwrap();
    let mut done = app::perform(&mut engine, &order, &cancel_flag());
    assert!(matches!(done.result, Ok(Answer::Started(_))), "{:?}", done.result);
    app.settings_reloaded(done.settings.take().unwrap().result.unwrap(), &done.job);
    app.finish(done, T0);

    let mut edit = Some(edit);
    remote.on_call(move |call| {
        if call.starts_with("tree ")
            && let Some(edit) = edit.take()
        {
            edit(&path);
        }
    });
    assert!(app.want(job));
    let order = app.next_order().unwrap();
    let done = app::perform(&mut engine, &order, &cancel_flag());
    let Ok(Answer::Checked { mut sync, .. }) = done.result else { panic!("expected a completed check: {:?}", done.result) };
    assert_eq!(sync.repos.len(), 1, "{sync:?}");
    (w, sync.repos.pop().unwrap())
}

#[test]
fn engine_rejects_a_source_change_during_a_portable_check() {
    use tiny_skill_sync::portable;

    let w = World::new("portable-settings-during-check");
    let path = w.paths().config_file();
    let mut cfg = standard_config();
    cfg.skills_dir = Some(w.skills.to_string_lossy().into_owned());
    cfg.save(&path).unwrap();
    portable::export(&w.root, &cfg).unwrap();
    let exported = portable::load_sources(&w.root).unwrap().unwrap();
    portable::save_changes(&w.root, &exported, &cfg).unwrap();

    let remote = FakeRemote::new();
    remote.put(REPO, "skills/alpha/SKILL.md", ALPHA_V1);
    let (mut engine, _) = w.engine_at(&remote, &FakeTokens::none());
    let mut app = App::new(cfg.clone(), w.skills.clone());
    app.set_settings_source(SettingsSource::new(path, w.root.clone()));
    let order = app.next_order().unwrap();
    let mut done = app::perform(&mut engine, &order, &cancel_flag());
    let loaded = done.settings.take().unwrap().result.unwrap();
    assert!(loaded.portable);
    app.settings_reloaded(loaded, &done.job);
    app.finish(done, T0);

    let dir = w.root.clone();
    let mut updated = cfg.clone();
    updated.edit(|sources, _| sources[0].branch = "other".into());
    let mut updated = Some(updated);
    remote.on_call(move |call| {
        if call.starts_with("tree ")
            && let Some(updated) = updated.take()
        {
            portable::save_changes(&dir, &cfg, &updated).unwrap();
        }
    });
    assert!(app.want(Job::Check(None)));
    let done = app::perform(&mut engine, &app.next_order().unwrap(), &cancel_flag());
    let Ok(Answer::Checked { sync, .. }) = done.result else { panic!("expected a completed check") };
    let Outcome::Failed(failure) = &only(&sync).outcome else { panic!("a stale portable source was not rejected") };
    assert_eq!(failure.kind, FailureKind::Local);
    assert_eq!(failure.message, "the source settings changed; reload them and try again");
    assert!(w.skill_names().is_empty(), "the stale source must not reach the disk");
}

#[test]
fn engine_settings_change_during_check_allows_a_new_sign_in_variable_name() {
    for job in [Job::Poll, Job::Check(None)] {
        let (w, report) = check_during_settings_edit(job.clone(), |path| save_token_env(path, "FIXTURE_GITHUB_NAME").unwrap());
        assert!(matches!(report.outcome, Outcome::Synced), "{job:?}: {:?}", report.outcome);
        assert_eq!(w.read("alpha/SKILL.md"), ALPHA_V1);
        assert_eq!(Config::load_sources(&w.paths().config_file()).unwrap().token_env.as_deref(), Some("FIXTURE_GITHUB_NAME"));
    }
}

#[test]
fn engine_settings_change_during_check_still_blocks_source_and_other_changes() {
    for change in ["source", "global rules", "skills folder", "default interval", "app updates"] {
        let (w, report) = check_during_settings_edit(Job::Check(None), move |path| {
            save_token_env(path, "FIXTURE_GITHUB_NAME").unwrap();
            let mut cfg = Config::load_sources(path).unwrap();
            match change {
                "source" => cfg.edit(|sources, _| sources[0].branch = "other".into()),
                "global rules" => cfg.edit(|_, global| global.include_repo_items = !global.include_repo_items),
                "skills folder" => cfg.skills_dir = Some(path.with_file_name("another-skills").to_string_lossy().into_owned()),
                "default interval" => cfg.default_interval = tiny_skill_sync::interval::Interval::parse("6h").unwrap(),
                "app updates" => cfg.app_update.enabled = !cfg.app_update.enabled,
                _ => unreachable!(),
            }
            cfg.save(path).unwrap();
        });
        let failed = failure(&report);
        assert_eq!(failed.kind, FailureKind::Local, "{change}");
        assert_eq!(failed.message, "the source settings changed; reload them and try again", "{change}");
        assert!(w.skill_names().is_empty(), "the stale {change} must not reach the disk");
    }
}

#[test]
fn signin_engine_retry_sites_keep_the_final_request_reason_and_installed_files() {
    use NeedKind::*;
    type Inject = fn(&FakeRemote, &str, Option<RemoteError>);
    #[derive(Clone, Copy)]
    enum Reply {
        Http(u16),
        Network,
    }
    use Reply::*;
    let failed_attempt = |reply, first, authenticated| match reply {
        Http(status) => github_failure(status, first == 429 && status == 403, authenticated),
        Network => error(FailureKind::Network),
    };
    for site in [RetrySite::Check, RetrySite::HistoryHead, RetrySite::SourcePreview, RetrySite::LocationPreview] {
        // First HTTP status, optional retry failure, forced token, and final classification.
        for (first, retry, forced, kind, need_kind, words, deadline) in [
            (404, None, false, FailureKind::NotFound, Some(NotFoundWithoutToken), "could not find", None),
            (404, Some(Http(404)), false, FailureKind::NotFound, Some(NotFoundWithToken), "sign-in cannot see it", None),
            (404, Some(Http(401)), false, FailureKind::Auth, Some(TokenRefused), "did not accept the token", None),
            (403, None, false, FailureKind::Auth, Some(AccessDenied), "refused access", None),
            (401, None, false, FailureKind::Auth, Some(TokenRefused), "did not accept the token", None),
            (401, None, true, FailureKind::Auth, Some(TokenRefused), "did not accept the token", None),
            (429, None, false, FailureKind::RateLimited, Some(RateLimited { authenticated: false }), "gh auth login", Some(T0 + 720)),
            (
                429,
                Some(Http(429)),
                false,
                FailureKind::RateLimited,
                Some(RateLimited { authenticated: true }),
                "request limit has been reached",
                Some(T0 + 720),
            ),
            (429, Some(Http(403)), false, FailureKind::RateLimited, Some(RateLimited { authenticated: true }), "request limit has been reached", Some(T0 + 60)),
            (503, None, false, FailureKind::Server, None, "having problems", None),
            (404, Some(Network), false, FailureKind::Network, None, "Network, on purpose", None),
        ] {
            let w = World::new("signin-retry");
            let remote = FakeRemote::new();
            remote.seed_standard(REPO);
            let candidate = canary_token();
            let tokens = if forced || retry.is_some() { FakeTokens::some(candidate.expose()) } else { FakeTokens::none() };
            let (mut engine, _) = w.engine_at(&remote, &tokens);
            let cfg = config(vec![RepoConfig { use_token: forced, ..repo("fx", REPO, "skills") }]);
            let source = cfg.find("fx").unwrap();
            if matches!(site, RetrySite::HistoryHead) {
                w.write("unowned/SKILL.md", "hand-written");
                remote.put(REPO, "skills/unowned/SKILL.md", "from GitHub");
            }
            sync_all(&mut engine, &cfg);
            assert!(w.exists("gamma/SKILL.md"));
            if matches!(site, RetrySite::HistoryHead) {
                assert!(w.state().repo("fx").unwrap().searches["unowned"].complete);
            }
            remote.reset();
            remote.remove(REPO, "skills/gamma");
            let before = w.snapshot();
            let (prefix, fail): (&str, Inject) = match site {
                RetrySite::Check | RetrySite::SourcePreview => ("tree ", FakeRemote::fail_tree),
                RetrySite::HistoryHead => ("commit ", FakeRemote::fail_commit),
                RetrySite::LocationPreview => ("default_branch ", FakeRemote::fail_default_branch),
            };
            let mut attempts = std::iter::once(Http(first)).chain(retry);
            let scripted = Arc::downgrade(&remote);
            let mut authenticated = forced;
            remote.on_call(move |line| {
                assert!(line.starts_with(prefix), "unexpected request after a failure");
                let reply = attempts.next().expect("an unexpected retry");
                fail(&scripted.upgrade().unwrap(), REPO, Some(failed_attempt(reply, first, authenticated)));
                authenticated = true;
            });

            let expected = need_kind.map(|kind| Need { kind, repo: Some(REPO.into()) });
            let message = match site {
                RetrySite::Check | RetrySite::HistoryHead => {
                    let report = sync_all(&mut engine, &cfg);
                    let lane = only(&report);
                    let f = failure(lane);
                    assert_eq!((f.kind, f.retry_at, lane.outcome.need()), (kind, deadline, expected.as_ref()));
                    if let Some(at) = deadline {
                        assert_eq!(engine.schedule().retry_of("fx").unwrap().not_before, at.max(T0 + tiny_skill_sync::scheduler::BACKOFF_FIRST_SECS));
                    }
                    let mut board = Board::default();
                    board.note_sync(&report, T0);
                    assert_eq!(board.source_views(&cfg, T0)[0].need, expected);
                    f.message.clone()
                }
                RetrySite::SourcePreview | RetrySite::LocationPreview => {
                    let e = if matches!(site, RetrySite::SourcePreview) {
                        engine.preview_source(&cfg, source, &cancel_flag()).unwrap_err()
                    } else {
                        engine.preview_location(&cfg, REPO, forced, &cancel_flag()).unwrap_err()
                    };
                    assert_eq!(e.need(), expected.as_ref());
                    e.to_string()
                }
            };
            let last = retry.unwrap_or(Http(first));
            let unchanged = failed_attempt(last, first, forced || retry.is_some()).message;
            assert!(message.starts_with(&unchanged) && message.contains(words), "{site:?}: {message}");
            let hint = matches!(last, Http(429)) && !forced && retry.is_none()
                || matches!(last, Http(404)) && retry.is_none() && !matches!(site, RetrySite::HistoryHead);
            assert_eq!(message.contains("gh auth login"), hint, "{site:?}");
            let sent: Vec<_> = remote.tokens_seen().iter().map(|(_, token)| token.is_some()).collect();
            assert_eq!(sent, if retry.is_some() { vec![false, true] } else { vec![forced] }, "{site:?}");
            assert_eq!(w.snapshot(), before, "{site:?}: a failed read is not a deletion");
        }
    }
}

#[test]
fn a_rate_limit_is_waited_out_for_as_long_as_github_asks() {
    let mut s = Setup::installed("rate");
    s.advance(86_400);
    let until = T0 + 86_400 + 7200;
    s.remote.fail_tree(REPO, Some(RemoteError { retry_at: Some(until), ..error(FailureKind::RateLimited) }));

    let report = sync_which(&mut s.engine, &s.cfg, &Which::Due);
    assert_eq!(failure(only(&report)).retry_at, Some(until));
    assert_eq!(s.engine.next_wake(&s.cfg), Some(until));

    s.advance(7199);
    assert!(sync_which(&mut s.engine, &s.cfg, &Which::Due).repos.is_empty(), "GitHub said wait, so the app waits");
    assert_eq!(s.remote.calls().tree, 1, "not one more request was made");

    s.advance(1);
    s.remote.fail_tree(REPO, None);
    let report = sync_which(&mut s.engine, &s.cfg, &Which::Due);
    assert!(matches!(only(&report).outcome, Outcome::Unchanged), "{:?}", only(&report).outcome);
}

#[test]
fn a_folder_that_vanished_upstream_is_an_error_not_a_deletion() {
    let mut s = Setup::installed("vanished");
    // The repository is still there (README.md, docs/), but `skills/` was renamed or removed.
    s.remote.remove(REPO, "skills");
    let before = s.w.snapshot();

    let report = s.sync();

    let f = failure(only(&report));
    assert_eq!(f.kind, FailureKind::NotFound);
    assert!(f.need.is_none(), "a complete listing proved the folder absent, not a sign-in failure");
    assert_eq!(s.w.snapshot(), before, "three installed skills are not 'removed upstream' just because their folder is gone");

    // It comes back exactly as it was: the stored ETag still matches, and nothing needs doing.
    s.remote.seed_standard(REPO);
    let report = s.sync();
    assert!(matches!(only(&report).outcome, Outcome::Unchanged), "{:?}", only(&report).outcome);
    assert_eq!(s.w.skill_names(), ["alpha", "beta", "gamma"]);
}

#[test]
fn a_listing_that_github_cut_short_is_never_trusted() {
    let mut s = Setup::installed("cut-short");
    // Trusted, this listing would mean 'gamma was removed upstream' and 'alpha changed'.
    s.remote.remove(REPO, "skills/gamma");
    s.remote.put(REPO, "skills/alpha/SKILL.md", ALPHA_V2);
    s.remote.set_truncated(REPO, true);
    let before = s.w.snapshot();
    s.advance(3600);

    let report = s.sync();

    assert_eq!(failure(only(&report)).kind, FailureKind::TooLarge);
    assert!(only(&report).skills.is_empty(), "no decision was made");
    assert_eq!(s.w.snapshot(), before, "not one file, and not the record, changed");

    // Once the listing is whole again, what upstream really did is applied.
    s.remote.set_truncated(REPO, false);
    let report = s.sync();
    assert_eq!(skill(only(&report), "gamma").result, ApplyResult::Done);
    assert_eq!(skill(only(&report), "alpha").result, ApplyResult::Done);
    assert_eq!(s.w.skill_names(), ["alpha", "beta"]);
}

#[test]
fn an_overwrite_that_goes_wrong_leaves_the_edited_skill_as_it_was() {
    type Break = fn(&FakeRemote);
    let cases: [(&str, Break, &str); 6] = [
        ("cut-short", |r| r.set_truncated(REPO, true), "in one piece"),
        ("listing-error", |r| r.fail_tree(REPO, Some(error(FailureKind::Network))), "Network"),
        ("gone-upstream", |r| r.remove(REPO, "skills/alpha"), "cannot be installed"),
        ("no-commit", |r| r.fail_commit(REPO, Some(error(FailureKind::Server))), "Server"),
        ("file-fails", |r| r.fail_file(REPO, "skills/alpha/references/guide.md", Some(error(FailureKind::Network))), "Network"),
        // The listing names a file the commit being read does not have: a push landed in between.
        (
            "listed-not-there",
            |r| r.fail_file(REPO, "skills/alpha/references/guide.md", Some(error(FailureKind::NotFound))),
            "changed on GitHub while references/guide.md was being read",
        ),
    ];
    for (name, break_it, words) in cases {
        let mut s = Setup::installed(&format!("overwrite-{name}"));
        s.w.write("alpha/SKILL.md", "my own words\n");
        break_it(&s.remote);
        let before = s.w.snapshot();

        let err = s.engine.resolve(&s.cfg, "fx", "alpha", Resolution::Overwrite, &cancel_flag()).unwrap_err();

        assert!(err.to_string().contains(words), "{name}: {err}");
        assert_eq!(s.w.snapshot(), before, "{name}: the edited skill, the record and the work folder are as they were");
    }
}

#[test]
fn losing_access_to_a_private_repository_removes_nothing() {
    let w = World::new("revoked");
    let remote = FakeRemote::new();
    remote.seed_standard("o/priv");
    remote.make_private("o/priv", "good");
    let tokens = FakeTokens::some("good");
    let mut cfg = config(vec![private("p", "o/priv")]);
    let mut engine = w.engine_with(&remote, &tokens);
    assert!(matches!(only(&sync_all(&mut engine, &cfg)).outcome, Outcome::Synced));
    let before = w.snapshot();

    // The token stops being accepted.
    remote.make_private("o/priv", "a different token");
    let report = sync_all(&mut engine, &cfg);
    assert_eq!(failure(only(&report)).kind, FailureKind::Auth);
    assert_eq!(w.snapshot(), before);

    // Without any token GitHub answers 'not found' for a private repository.
    cfg.update_lane_at(0, |r| r.use_token = false);
    let mut engine = w.engine_with(&remote, &FakeTokens::none());
    let report = sync_all(&mut engine, &cfg);
    assert_eq!(failure(only(&report)).kind, FailureKind::NotFound);
    assert_eq!(w.snapshot(), before);
}

// ---------------------------------------------------------------------------------------------------------------------
// Failures in the middle of a download
// ---------------------------------------------------------------------------------------------------------------------

#[test]
fn a_download_that_fails_halfway_installs_nothing_partial_and_the_next_check_finishes_the_job() {
    let mut s = Setup::fresh("halfway");
    s.remote.fail_file(REPO, "skills/beta/SKILL.md", Some(error(FailureKind::Network)));

    let report = s.sync();
    let repo = only(&report);

    assert_eq!(failure(repo).kind, FailureKind::Network);
    assert_eq!(skill(repo, "alpha").result, ApplyResult::Done, "what was complete before the failure stays");
    assert!(matches!(skill(repo, "beta").result, ApplyResult::Failed(_)));
    assert_eq!(skill(repo, "gamma").result, ApplyResult::NotTried, "after a network problem the rest is not attempted");
    assert_eq!(s.w.skill_names(), ["alpha"]);
    assert_eq!(s.w.files_of("alpha").len(), 3, "alpha is whole");
    assert!(s.w.work_leftovers().is_empty(), "{:?}", s.w.work_leftovers());
    let state = s.w.state();
    let rs = state.repo("fx").unwrap();
    assert_eq!(rs.skills.len(), 1);
    assert!(rs.etag.is_none(), "unfinished, so the next check must look at the listing again");
    assert!(rs.last_check.is_none());

    s.remote.fail_file(REPO, "skills/beta/SKILL.md", None);
    s.advance(300);
    s.remote.reset();
    let report = s.sync();
    let repo = only(&report);
    assert!(matches!(repo.outcome, Outcome::Synced), "{:?}", repo.outcome);
    assert_eq!(skill(repo, "alpha").verdict, Verdict::InSync);
    assert_eq!(skill(repo, "beta").result, ApplyResult::Done);
    assert_eq!(skill(repo, "gamma").result, ApplyResult::Done);
    assert_eq!(s.remote.calls().conditional, 0);
    assert!(s.w.work_leftovers().is_empty());
}

#[test]
fn a_problem_with_one_skill_on_this_computer_does_not_stop_the_others() {
    let mut s = Setup::fresh("local");
    // What a full disk or a locked file looks like to the engine.
    s.remote.fail_file(REPO, "skills/beta/SKILL.md", Some(error(FailureKind::Local)));

    let report = s.sync();
    let repo = only(&report);

    assert_eq!(failure(repo).kind, FailureKind::Local);
    assert!(failure(repo).message.contains("beta"), "{}", failure(repo).message);
    assert_eq!(skill(repo, "alpha").result, ApplyResult::Done);
    assert!(matches!(skill(repo, "beta").result, ApplyResult::Failed(_)));
    assert_eq!(skill(repo, "gamma").result, ApplyResult::Done);
    assert_eq!(s.w.skill_names(), ["alpha", "gamma"]);

    s.remote.fail_file(REPO, "skills/beta/SKILL.md", None);
    let report = s.sync();
    assert_eq!(skill(only(&report), "beta").result, ApplyResult::Done);
    assert_eq!(skill(only(&report), "alpha").verdict, Verdict::InSync);
}

#[test]
fn a_file_that_does_not_match_the_listing_is_never_installed() {
    let mut s = Setup::fresh("lie");
    // The same length but other bytes: only the hash can tell. This is what a push between listing and download is.
    s.remote.lie_about(REPO, "skills/alpha/references/guide.md", "tampered\n");

    let report = s.sync();

    assert_eq!(failure(only(&report)).kind, FailureKind::Changed);
    assert!(s.w.skill_names().is_empty(), "{:?}", s.w.skill_names());
    assert!(s.w.work_leftovers().is_empty(), "{:?}", s.w.work_leftovers());
    assert!(s.w.state().repo("fx").is_none_or(|r| r.skills.is_empty()));
    assert_eq!(s.engine.schedule().retry_of("fx").unwrap().not_before, T0 + 60, "a repository that changed under us is retried soon");

    // The push has landed: the listing and the files agree again.
    s.remote.put(REPO, "skills/alpha/references/guide.md", "tampered\n");
    s.advance(60);
    let report = s.sync();
    assert!(matches!(only(&report).outcome, Outcome::Synced), "{:?}", only(&report).outcome);
    assert_eq!(s.w.read("alpha/references/guide.md"), "tampered\n");
}

#[test]
fn a_file_the_listing_names_that_is_not_in_the_commit_is_a_change_on_github_not_a_missing_repository() {
    let mut s = Setup::fresh("listed-not-there");
    // A push lands between the listing and the look-up of the commit (without a token GitHub can also answer the two
    // from caches of different ages): the commit the files are read at has no such file.
    let fake = Arc::clone(&s.remote);
    let mut pushed = false;
    s.remote.on_call(move |line| {
        if line.starts_with("commit ") && !pushed {
            pushed = true;
            fake.remove(REPO, "skills/alpha/references/guide.md");
        }
    });

    let report = s.sync();

    let f = failure(only(&report));
    assert_eq!(f.kind, FailureKind::Changed, "{}", f.message);
    assert!(f.need.is_none(), "a missing pinned file is not a request to sign in");
    assert!(f.message.contains("references/guide.md") && f.message.contains("changed on GitHub") && !f.message.contains("private"), "{}", f.message);
    // Shown as a sentence (first letter capitalized), the message must still name the file as GitHub does.
    let shown = tiny_skill_sync::board::capitalized(&f.message);
    assert!(shown.contains("references/guide.md"), "{shown}");
    assert!(s.w.skill_names().is_empty(), "{:?}", s.w.skill_names());
    assert!(s.w.work_leftovers().is_empty(), "{:?}", s.w.work_leftovers());
    assert_eq!(s.engine.schedule().retry_of("fx").unwrap().not_before, T0 + 60, "retried soon, like any change under way");

    s.remote.clear_hook();
    s.advance(60);
    let report = s.sync();
    assert!(matches!(only(&report).outcome, Outcome::Synced), "{:?}", only(&report).outcome);
    assert_eq!(names(&s.w.files_of("alpha")), ["SKILL.md", "scripts/hello.ps1"]);
}

fn names(map: &std::collections::BTreeMap<String, String>) -> Vec<&str> {
    map.keys().map(String::as_str).collect()
}

// ---------------------------------------------------------------------------------------------------------------------
// Tokens
// ---------------------------------------------------------------------------------------------------------------------

#[test]
fn signin_engine_probe_checks_identity_then_visibility_with_the_candidate() {
    let fake = FakeRemote::new();
    let candidate = canary_token();
    fake.seed_standard(REPO);
    fake.make_private(REPO, candidate.expose());
    fake.set_viewer(Ok("test-user".into()));
    let remote = fake.client();
    let probe = |repo| probe_token(remote.as_ref(), &candidate, repo, &cancel_flag());
    let accepted = |can_read_repo| ProbeResult::Accepted { login: "test-user".into(), can_read_repo };
    assert_eq!(probe(None), accepted(None));
    assert_eq!(fake.log(), ["viewer"]);

    fake.reset();
    assert_eq!(probe(Some(REPO)), accepted(Some(true)));
    assert_eq!(fake.log(), ["viewer".to_owned(), format!("default_branch {REPO}")]);
    assert!(fake.tokens_seen().iter().any(|(call, token)| call == "default_branch" && token.as_deref() == Some(candidate.expose())));

    fake.fail_default_branch(REPO, Some(github_failure(404, false, true)));
    assert_eq!(probe(Some(REPO)), accepted(Some(false)));

    fake.reset();
    let credential_in_repository = format!("o/{}", candidate.expose());
    assert!(matches!(probe(Some(&credential_in_repository)), ProbeResult::CouldNotCheck(_)));
    assert_eq!(fake.log(), ["viewer"], "the candidate must never become part of a URL");
}

#[test]
fn signin_engine_probe_does_not_confuse_rejection_with_an_inconclusive_check() {
    let fake = FakeRemote::new();
    let candidate = canary_token();
    fake.seed_standard(REPO);
    let remote = fake.client();
    assert!(matches!(probe_token(remote.as_ref(), &Secret::new("ordinary-value"), Some(REPO), &cancel_flag()), ProbeResult::CouldNotCheck(_)));
    assert!(fake.log().is_empty(), "the shape check must happen before any request");
    assert!(matches!(probe_token(remote.as_ref(), &candidate, Some(REPO), &AtomicBool::new(true)), ProbeResult::CouldNotCheck(_)));
    assert!(fake.log().is_empty());

    for viewer in [false, true] {
        for (kind, status, reject) in [
            (FailureKind::Auth, Some(401), true),
            (FailureKind::Auth, Some(403), true),
            (FailureKind::RateLimited, Some(403), false),
            (FailureKind::Network, None, false),
            (FailureKind::Server, Some(503), false),
            (FailureKind::TooLarge, None, false),
            (FailureKind::Protocol, None, false),
        ] {
            fake.reset();
            let error = RemoteError { status, ..RemoteError::new(kind, format!("https://user:{}@nowhere.invalid", candidate.expose())) };
            if viewer {
                fake.set_viewer(Err(error));
                fake.fail_default_branch(REPO, None);
            } else {
                fake.set_viewer(Ok("test-user".into()));
                fake.fail_default_branch(REPO, Some(error));
            }
            let got = probe_token(remote.as_ref(), &candidate, Some(REPO), &cancel_flag());
            assert!(!format!("{got:?}").contains(candidate.expose()), "the probe leaked a credential");
            if reject {
                assert_eq!(got, ProbeResult::Rejected);
            } else {
                let ProbeResult::CouldNotCheck(message) = got else { panic!("a failed check is not a rejection or acceptance") };
                assert!(message.starts_with(|c: char| c.is_ascii_uppercase()) && !message.contains("://"));
            }
            assert_eq!(fake.log().len(), if viewer { 1 } else { 2 }, "a failed viewer must not try the repository");
            assert!(fake.log().iter().all(|line| !line.contains(candidate.expose())));
        }
    }

    fake.set_viewer(Ok(candidate.expose().to_owned()));
    assert!(matches!(probe_token(remote.as_ref(), &candidate, None, &cancel_flag()), ProbeResult::CouldNotCheck(_)));
    fake.set_viewer(Ok("test-user".into()));
    fake.fail_default_branch(REPO, None);
    let cancel = Arc::new(cancel_flag());
    let stop = Arc::clone(&cancel);
    fake.on_call(move |line| {
        if line.starts_with("default_branch ") {
            stop.store(true, Ordering::Relaxed);
        }
    });
    assert!(matches!(probe_token(remote.as_ref(), &candidate, Some(REPO), &cancel), ProbeResult::CouldNotCheck(_)));
}

#[test]
fn signin_engine_diff_and_overwrite_keep_auth_errors_but_installed_preview_stays_offline() {
    use NeedKind::*;
    let s = Setup::installed("signin-followup");
    let cfg = config(vec![private("fx", REPO)]);
    let candidate = canary_token();
    let mut engine = s.w.engine_with(&s.remote, &FakeTokens::some(candidate.expose()));
    s.remote.put(REPO, "skills/alpha/SKILL.md", ALPHA_V2);
    s.w.write("alpha/SKILL.md", "hand-written");
    let before = s.w.snapshot();
    let path = "skills/alpha/SKILL.md";
    let reason = |kind| Need { kind, repo: Some(REPO.into()) };
    let cancel = cancel_flag();
    for (status, at_commit, expected, words) in [
        (401, true, Some(reason(TokenRefused)), "did not accept the token"),
        (403, false, Some(reason(AccessDenied)), "refused access"),
        (404, false, None, "changed on GitHub while SKILL.md was being read"),
    ] {
        let error = github_failure(status, false, true);
        s.remote.fail_commit(REPO, at_commit.then_some(error.clone()));
        s.remote.fail_file(REPO, path, (!at_commit).then_some(error));
        let diff = engine.diff(&cfg, "fx", "alpha", &cancel).unwrap_err();
        let overwrite = engine.resolve(&cfg, "fx", "alpha", Resolution::Overwrite, &cancel).unwrap_err();
        for e in [diff, overwrite] {
            assert_eq!(e.need(), expected.as_ref());
            assert!(e.to_string().contains(words), "{e}");
        }
        assert_eq!(s.w.snapshot(), before);
    }

    s.remote.fail_tree(REPO, Some(github_failure(401, false, true)));
    let address = format!("https://github.com/{REPO}/tree/main/skills");
    let e = engine.preview_location(&cfg, &address, true, &cancel).unwrap_err();
    assert_eq!(e.need(), Some(&reason(TokenRefused)), "the listing after a successful branch lookup keeps its own reason");
    s.remote.reset();
    assert!(engine.preview(&cfg, "fx", "alpha", &cancel).is_ok_and(|report| report.here && !report.files.is_empty()));
    assert!(s.remote.log().is_empty(), "the installed copy is entirely offline");
    assert_eq!(s.w.snapshot(), before);
}

#[test]
fn signin_viewer_uses_the_scripted_reply_with_an_in_memory_candidate() {
    use tiny_skill_sync::github::{FixedToken, TokenProvider};
    use tiny_skill_sync::secret::Secret;

    let fake = FakeRemote::new();
    let client = fake.client();
    let candidate = "ghp_probe_fixture";
    let provider = FixedToken::new(Secret::new(candidate));
    let viewer = || {
        let token = provider.token().unwrap();
        assert!(token.expose() == candidate, "the provider changed the candidate");
        client.viewer(&token, &cancel_flag())
    };

    fake.set_viewer(Ok("test-user".into()));
    assert_eq!(viewer().unwrap(), "test-user");
    fake.set_viewer(Err(RemoteError::new(FailureKind::Auth, "GitHub rejected the candidate")));
    assert_eq!(viewer().unwrap_err().kind, FailureKind::Auth);
    assert_eq!(fake.calls().viewer, 2);
    assert_eq!(fake.log(), ["viewer", "viewer"]);
    assert!(fake.tokens_seen().is_empty(), "the viewer must not record a candidate");
}

#[test]
fn a_repository_that_wants_a_token_fails_before_any_request_when_there_is_none() {
    let w = World::new("no-token");
    let remote = FakeRemote::new();
    remote.seed_standard(REPO);
    let tokens = FakeTokens::none();
    let mut engine = w.engine_with(&remote, &tokens);

    let report = sync_all(&mut engine, &config(vec![private("fx", REPO)]));

    let f = failure(only(&report));
    assert_eq!(f.kind, FailureKind::Auth);
    assert!(f.message.contains("token"), "{}", f.message);
    assert_eq!(remote.calls(), Calls::default(), "not a single request was sent");
    assert_eq!(tokens.asked(), 1);
    assert!(w.skill_names().is_empty());
}

#[test]
fn the_token_goes_only_to_the_repositories_that_ask_for_it_and_is_looked_up_once() {
    let w = World::new("token-scope");
    let remote = FakeRemote::new();
    remote.seed("o/pub", &[("skills/alpha/SKILL.md", "public alpha\n")]);
    remote.seed("o/priv", &[("skills/secret/SKILL.md", "private skill\n")]);
    remote.make_private("o/priv", "tok");
    let tokens = FakeTokens::some("tok");
    let cfg = config(vec![repo("pub", "o/pub", "skills"), private("priv", "o/priv")]);
    let mut engine = w.engine_with(&remote, &tokens);

    let report = sync_all(&mut engine, &cfg);

    assert_eq!(report.repos.len(), 2);
    assert!(report.repos.iter().all(|r| matches!(r.outcome, Outcome::Synced)), "{report:?}");
    assert_eq!(w.skill_names(), ["alpha", "secret"]);
    assert_eq!(tokens.asked(), 1, "looked up once per check, not once per request");
    let seen: Vec<(String, Option<String>)> = remote.log().into_iter().zip(remote.tokens_seen()).map(|(line, (_, token))| (line, token)).collect();
    assert!(seen.iter().any(|(line, _)| line.contains("o/pub")) && seen.iter().any(|(line, _)| line.contains("o/priv")));
    for (line, token) in &seen {
        if line.contains("o/priv") {
            assert_eq!(token.as_deref(), Some("tok"), "{line}");
        } else {
            assert_eq!(*token, None, "a public repository never receives the token: {line}");
        }
    }
}

#[test]
fn the_token_never_reaches_a_file_or_a_report() {
    const SECRET: &str = "ghp_0123456789abcdefSECRETSECRET";
    let w = World::new("secret");
    let remote = FakeRemote::new();
    remote.seed_standard(REPO);
    remote.make_private(REPO, SECRET);
    let tokens = FakeTokens::some(SECRET);
    let cfg = config(vec![private("fx", REPO)]);
    let mut engine = w.engine_with(&remote, &tokens);

    let first = sync_all(&mut engine, &cfg);
    remote.make_private(REPO, "something else");
    let second = sync_all(&mut engine, &cfg);
    engine.flush().unwrap();

    assert!(remote.tokens_seen().iter().any(|(_, t)| t.as_deref() == Some(SECRET)), "the token was in use");
    for (path, bytes) in w.snapshot() {
        assert!(!String::from_utf8_lossy(&bytes).contains(SECRET), "the token was written to {path}");
    }
    assert!(!format!("{first:?}{second:?}").contains(SECRET));
}

fn tree_without_token() -> (String, Option<String>) {
    ("tree".to_string(), None)
}

fn with_token(kind: &str, token: &str) -> (String, Option<String>) {
    (kind.to_string(), Some(token.to_string()))
}

#[test]
fn a_private_repository_is_read_with_the_token_without_being_told_and_that_is_remembered() {
    let w = World::new("auto-token");
    let remote = FakeRemote::new();
    remote.seed_standard(REPO);
    remote.make_private(REPO, "tok");
    let tokens = FakeTokens::some("tok");
    let cfg = standard_config();
    let mut engine = w.engine_with(&remote, &tokens);

    let report = sync_all(&mut engine, &cfg);

    assert!(matches!(only(&report).outcome, Outcome::Synced), "{:?}", only(&report).outcome);
    assert_eq!(w.skill_names(), ["alpha", "beta", "gamma"]);
    let seen = remote.tokens_seen();
    assert_eq!(seen[0], tree_without_token(), "the first try is without the token");
    assert_eq!(seen[1], with_token("tree", "tok"), "GitHub said 'not found', so the token is tried");
    assert!(seen[2..].iter().all(|(_, t)| t.as_deref() == Some("tok")), "the downloads use it too: {seen:?}");
    assert!(w.state().repo("fx").unwrap().needs_token, "remembered on disk");
    assert!(engine.needs_token("fx"));

    // The next check, even after a restart, goes straight to the token: one request, not two.
    remote.reset();
    let mut engine = w.engine_with(&remote, &tokens);
    let report = sync_all(&mut engine, &cfg);
    assert!(matches!(only(&report).outcome, Outcome::Unchanged), "{:?}", only(&report).outcome);
    assert_eq!(remote.tokens_seen(), [with_token("tree", "tok")]);
}

#[test]
fn a_public_repository_never_looks_for_the_token() {
    let w = World::new("public-no-token");
    let remote = FakeRemote::new();
    remote.seed_standard(REPO);
    let tokens = FakeTokens::some("tok");
    let mut engine = w.engine_with(&remote, &tokens);

    let report = sync_all(&mut engine, &standard_config());

    assert!(matches!(only(&report).outcome, Outcome::Synced), "{:?}", only(&report).outcome);
    assert_eq!(tokens.asked(), 0, "not looked up, so the GitHub CLI is not started");
    assert!(remote.tokens_seen().iter().all(|(_, t)| t.is_none()));
    assert!(!w.state().repo("fx").unwrap().needs_token);

    // Only 'not found' and the limit for anonymous requests are worth trying with the token; any other error is not.
    remote.fail_tree(REPO, Some(error(FailureKind::Server)));
    remote.reset();
    let report = sync_all(&mut engine, &standard_config());
    assert_eq!(failure(only(&report)).kind, FailureKind::Server);
    assert_eq!(remote.tokens_seen(), [tree_without_token()]);
    assert_eq!(tokens.asked(), 0);
}

#[test]
fn a_private_repository_without_any_sign_in_says_how_to_sign_in_and_changes_nothing() {
    let w = World::new("auto-no-token");
    let remote = FakeRemote::new();
    remote.seed_standard(REPO);
    remote.make_private(REPO, "tok");
    let tokens = FakeTokens::none();
    let mut engine = w.engine_with(&remote, &tokens);

    let report = sync_all(&mut engine, &standard_config());

    let f = failure(only(&report));
    assert_eq!(f.kind, FailureKind::NotFound, "still 'not found': the app cannot tell a private repository from a missing one");
    assert!(f.message.contains("gh auth login") && f.message.contains("save a token in Settings"), "{}", f.message);
    assert_eq!(remote.tokens_seen(), [tree_without_token()]);
    assert_eq!(tokens.asked(), 1);
    assert!(w.skill_names().is_empty());
    assert!(!engine.needs_token("fx"));
}

#[test]
fn a_limit_on_anonymous_requests_is_got_round_with_the_token_but_does_not_make_the_repository_private() {
    let w = World::new("auto-limit");
    let remote = FakeRemote::new();
    remote.seed_standard(REPO);
    remote.fail_anonymous(REPO, Some(error(FailureKind::RateLimited)));
    let tokens = FakeTokens::some("tok");
    let mut engine = w.engine_with(&remote, &tokens);

    let report = sync_all(&mut engine, &standard_config());

    assert!(matches!(only(&report).outcome, Outcome::Synced), "{:?}", only(&report).outcome);
    assert_eq!(&remote.tokens_seen()[..2], [tree_without_token(), with_token("tree", "tok")]);
    assert!(!w.state().repo("fx").unwrap().needs_token, "a public repository is not remembered as private");

    // Without a token the limit is waited out as before.
    let mut engine = w.engine_with(&remote, &FakeTokens::none());
    let report = sync_with(&mut engine, &standard_config(), SyncOptions { ignore_etag: true, ..SyncOptions::default() });
    assert_eq!(failure(only(&report)).kind, FailureKind::RateLimited);
}

#[test]
fn a_remembered_private_repository_is_tried_without_the_token_once_there_is_none() {
    let w = World::new("auto-forget");
    let remote = FakeRemote::new();
    remote.seed_standard(REPO);
    remote.make_private(REPO, "tok");
    let cfg = standard_config();
    sync_all(&mut w.engine_with(&remote, &FakeTokens::some("tok")), &cfg);
    assert!(w.state().repo("fx").unwrap().needs_token);
    let before = w.snapshot();

    // The user signed out while it is still private: the check fails and says how to sign in, and changes nothing.
    let tokens = FakeTokens::none();
    let mut engine = w.engine_with(&remote, &tokens);
    let f = failure(only(&sync_with(&mut engine, &cfg, SyncOptions { ignore_etag: true, ..SyncOptions::default() }))).clone();
    assert_eq!(f.kind, FailureKind::NotFound);
    assert!(f.message.contains("gh auth login"), "{}", f.message);
    assert_eq!(f.need, Some(Need { kind: NeedKind::NotFoundWithoutToken, repo: Some(REPO.into()) }));
    assert_eq!(w.snapshot(), before, "nothing changed, and it is still remembered as private");

    // It was made public: read without a token, and no longer remembered as private.
    remote.make_public(REPO);
    remote.reset();
    let report = sync_all(&mut engine, &cfg);
    assert!(matches!(only(&report).outcome, Outcome::Unchanged), "{:?}", only(&report).outcome);
    assert!(remote.tokens_seen().iter().all(|(_, t)| t.is_none()));
    assert!(!w.state().repo("fx").unwrap().needs_token);
    assert_eq!(w.skill_names(), ["alpha", "beta", "gamma"]);
}

#[test]
fn replacing_an_edited_skill_of_a_private_repository_uses_the_token() {
    let w = World::new("auto-overwrite");
    let remote = FakeRemote::new();
    remote.seed_standard(REPO);
    remote.make_private(REPO, "tok");
    let cfg = standard_config();
    let mut engine = w.engine_with(&remote, &FakeTokens::some("tok"));
    sync_all(&mut engine, &cfg);
    w.write("alpha/SKILL.md", "my own words\n");
    remote.reset();

    let report = engine.resolve(&cfg, "fx", "alpha", Resolution::Overwrite, &cancel_flag()).expect("replaced");

    assert!(report.message.contains("now matches"), "{}", report.message);
    assert_eq!(w.read("alpha/SKILL.md"), ALPHA_V1);
    assert!(remote.tokens_seen().iter().all(|(_, t)| t.as_deref() == Some("tok")), "{:?}", remote.tokens_seen());
}

#[test]
fn a_dry_run_reads_a_private_repository_with_the_token_but_remembers_nothing() {
    let w = World::new("auto-dry");
    let remote = FakeRemote::new();
    remote.seed_standard(REPO);
    remote.make_private(REPO, "tok");
    let mut engine = w.engine_with(&remote, &FakeTokens::some("tok"));
    let before = w.snapshot();

    let report = sync_with(&mut engine, &standard_config(), SyncOptions { dry_run: true, ..SyncOptions::default() });

    assert!(matches!(only(&report).outcome, Outcome::WouldChange), "{:?}", only(&report).outcome);
    assert_eq!(w.snapshot(), before);
    assert!(!engine.needs_token("fx"), "not even in memory");
}

// ---------------------------------------------------------------------------------------------------------------------
// Cancelling
// ---------------------------------------------------------------------------------------------------------------------

#[test]
fn a_cancel_before_the_check_starts_does_nothing() {
    let mut s = Setup::fresh("cancel-first");
    let cancel = AtomicBool::new(true);

    let report = s.engine.sync(&s.cfg, &Which::All, &SyncOptions::default(), &cancel).unwrap();

    assert!(report.repos.is_empty());
    assert_eq!(s.remote.calls(), Calls::default());
    assert!(s.w.skill_names().is_empty());
}

#[test]
fn a_cancel_in_the_middle_of_a_download_leaves_only_whole_skills() {
    let mut s = Setup::fresh("cancel-mid");
    let cancel = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&cancel);
    s.remote.on_call(move |line| {
        if line.ends_with("skills/beta/SKILL.md") {
            flag.store(true, Ordering::Relaxed);
        }
    });

    let report = s.engine.sync(&s.cfg, &Which::All, &SyncOptions::default(), &cancel).unwrap();
    let repo = only(&report);

    assert!(matches!(repo.outcome, Outcome::Cancelled), "{:?}", repo.outcome);
    assert_eq!(skill(repo, "alpha").result, ApplyResult::Done);
    assert_eq!(skill(repo, "beta").result, ApplyResult::NotTried);
    assert_eq!(skill(repo, "gamma").result, ApplyResult::NotTried);
    assert_eq!(s.w.skill_names(), ["alpha"]);
    assert_eq!(s.w.files_of("alpha").len(), 3, "the one that was installed is whole");
    assert!(s.w.work_leftovers().is_empty(), "{:?}", s.w.work_leftovers());
    assert!(s.engine.schedule().retry_of("fx").is_none(), "a cancel is not a failure, so nothing is backed off");
    assert!(s.w.state().repo("fx").unwrap().etag.is_none(), "unfinished, so the next check looks again");
    assert!(s.w.state().repo("fx").unwrap().last_check.is_none(), "a cancelled check does not count as a check");

    s.remote.clear_hook();
    let report = sync_which(&mut s.engine, &s.cfg, &Which::Due);
    assert_eq!(report.repos.len(), 1, "still due, so the next tick finishes the job");
    assert_eq!(skill(only(&report), "alpha").verdict, Verdict::InSync);
    assert_eq!(skill(only(&report), "beta").result, ApplyResult::Done);
    assert_eq!(skill(only(&report), "gamma").result, ApplyResult::Done);
}

#[test]
fn a_cancel_while_listing_is_not_a_failure() {
    let mut s = Setup::installed("cancel-list");
    s.remote.fail_tree(REPO, Some(error(FailureKind::Cancelled)));
    let before = s.w.snapshot();

    let report = s.sync();

    assert!(matches!(only(&report).outcome, Outcome::Cancelled), "{:?}", only(&report).outcome);
    assert_eq!(s.w.snapshot(), before);
    assert!(s.engine.schedule().retry_of("fx").is_none());
}

// ---------------------------------------------------------------------------------------------------------------------
// Limits and odd answers
// ---------------------------------------------------------------------------------------------------------------------

#[test]
fn a_check_stops_at_the_download_limit_and_the_rest_waits_for_the_next_one() {
    let mut s = Setup::fresh("cap");

    let report = sync_with(&mut s.engine, &s.cfg, SyncOptions { max_download_bytes: 100, ..SyncOptions::default() });
    let repo = only(&report);

    assert_eq!(skill(repo, "alpha").result, ApplyResult::Done, "it fits");
    for name in ["beta", "gamma"] {
        assert!(matches!(&skill(repo, name).result, ApplyResult::Held(why) if why.contains("limit")), "{name}: {:?}", skill(repo, name).result);
    }
    assert!(matches!(repo.outcome, Outcome::NeedsAttention), "{:?}", repo.outcome);
    let alpha_bytes: usize = s.w.files_of("alpha").values().map(String::len).sum();
    assert_eq!(repo.downloaded, alpha_bytes as u64);
    assert_eq!(s.w.skill_names(), ["alpha"]);

    let report = s.sync();
    assert_eq!(skill(only(&report), "beta").result, ApplyResult::Done);
    assert_eq!(skill(only(&report), "gamma").result, ApplyResult::Done);
}

struct AlwaysNotModified;

impl Remote for AlwaysNotModified {
    fn history(&self, _: &RepoRef, _: &str, _: &str, _: u32, _: Option<&Secret>, _: &AtomicBool) -> Result<Vec<String>, RemoteError> {
        unreachable!()
    }
    fn historical_tree(
        &self,
        _: &RepoRef,
        _: &str,
        _: &str,
        _: Option<&Secret>,
        _: &AtomicBool,
    ) -> Result<Option<tiny_skill_sync::tree::Snapshot>, RemoteError> {
        unreachable!()
    }
    fn tree(&self, _: &RepoRef, _: Option<&str>, _: Option<&Secret>, _: &AtomicBool) -> Result<TreeReply, RemoteError> {
        Ok(TreeReply::NotModified)
    }

    fn commit(&self, _: &RepoRef, _: Option<&Secret>, _: &AtomicBool) -> Result<String, RemoteError> {
        Err(error(FailureKind::Protocol))
    }

    fn file(&self, _: &RepoRef, _: &str, _: &str, _: u64, _: Option<&Secret>, _: &AtomicBool, _: &mut dyn FnMut(&[u8]) -> bool) -> Result<(), RemoteError> {
        Err(error(FailureKind::Protocol))
    }
}

#[test]
fn a_not_modified_answer_to_a_request_without_an_etag_is_a_protocol_error() {
    let w = World::new("304");
    let mut engine = Engine::new(w.paths(), Box::new(AlwaysNotModified), FakeTokens::none().provider());

    let report = sync_all(&mut engine, &standard_config());

    assert_eq!(failure(only(&report)).kind, FailureKind::Protocol);
    assert!(w.skill_names().is_empty());
    assert!(!w.state_file().exists(), "nothing was learned, so nothing was recorded");
}

#[test]
fn an_unknown_repository_is_an_error_and_a_paused_one_is_checked_only_by_name() {
    let mut s = Setup::fresh("which");
    let err = s.engine.sync(&s.cfg, &Which::One("nope".into()), &SyncOptions::default(), &cancel_flag()).unwrap_err();
    assert!(matches!(&err, EngineError::Failed(why) if why.contains("nope")), "{err}");
    assert_eq!(s.remote.calls(), Calls::default());

    s.cfg.update_lane_at(0, |r| r.enabled = false);
    assert!(sync_which(&mut s.engine, &s.cfg, &Which::All).repos.is_empty(), "a paused repository is not part of 'check all'");
    assert!(sync_which(&mut s.engine, &s.cfg, &Which::Due).repos.is_empty());
    let report = sync_which(&mut s.engine, &s.cfg, &Which::One("fx".into()));
    assert!(matches!(only(&report).outcome, Outcome::Synced), "{:?}", only(&report).outcome);
}

// ---------------------------------------------------------------------------------------------------------------------
// Another program is using the folder
// ---------------------------------------------------------------------------------------------------------------------

#[test]
fn a_skill_folder_in_use_by_another_program_is_not_replaced_and_is_updated_later() {
    let mut s = Setup::installed("in-use");
    s.remote.put(REPO, "skills/alpha/SKILL.md", ALPHA_V2);
    // Opening a folder without FILE_SHARE_DELETE is what makes Windows refuse to rename it.
    let holder = std::fs::OpenOptions::new().read(true).custom_flags(0x0200_0000).share_mode(1 | 2).open(s.w.skills.join("alpha")).unwrap();
    let before = s.w.skills_snapshot();

    let report = s.sync();
    let repo = only(&report);

    assert!(matches!(&skill(repo, "alpha").result, ApplyResult::Held(why) if why.contains("in use")), "{:?}", skill(repo, "alpha").result);
    assert!(matches!(repo.outcome, Outcome::NeedsAttention), "{:?}", repo.outcome);
    assert_eq!(s.w.skills_snapshot(), before);
    assert!(s.w.work_leftovers().is_empty(), "{:?}", s.w.work_leftovers());

    drop(holder);
    let report = s.sync();
    assert_eq!(skill(only(&report), "alpha").result, ApplyResult::Done);
    assert_eq!(s.w.read("alpha/SKILL.md"), ALPHA_V2);
}
