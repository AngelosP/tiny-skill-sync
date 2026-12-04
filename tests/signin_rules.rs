use std::collections::hash_map::RandomState;
use std::hash::BuildHasher;
use std::path::PathBuf;

use tiny_skill_sync::secret::Secret;
use tiny_skill_sync::signin::*;

const REPO: &str = "octocat/private-skills";
const GH: &str = r"C:\Tools\gh.exe";
const GIT: &str = r"C:\Tools\git.exe";

fn need(kind: NeedKind) -> Option<Need> {
    Some(Need { kind, repo: Some(REPO.into()) })
}

fn detection(name: &str, gh: Option<GhSignIn>, git: GitDetection, state: EnvState) -> Detection {
    Detection {
        gh: gh.map_or(GhDetection::NotFound, |sign_in| GhDetection::Found { path: GH.into(), sign_in }),
        git,
        env: EnvDetection { name: name.into(), state },
    }
}

fn no_tools(name: &str, state: EnvState) -> Detection {
    detection(name, None, GitDetection::NotFound, state)
}

fn canary() -> String {
    let letters = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
    let random = RandomState::new();
    let tail: String = (0..36).map(|i| letters[(random.hash_one(i) % letters.len() as u64) as usize] as char).collect();
    format!("ghp_{tail}")
}

fn one(effects: Vec<Effect>) -> Effect {
    let [effect]: [Effect; 1] = effects.try_into().expect("one effect");
    effect
}

fn detection_ticket(effect: Effect, expected: &str) -> Ticket {
    let Effect::Detect { ticket, name } = effect else { panic!("expected detection, got {effect:?}") };
    assert_eq!(name, expected);
    ticket
}

fn setup(need: Option<Need>, has_saved_token: bool, detection: Detection) -> Wizard {
    let name = &detection.env.name;
    let (mut wizard, effects) = Wizard::open(need, Opened::ByButton, name, has_saved_token);
    let ticket = detection_ticket(one(effects), name);
    assert!(wizard.handle(Event::Detected { ticket, detection }).is_empty());
    wizard
}

fn rows(wizard: &Wizard) -> [WayRow; 4] {
    let WizardPage::Choose { prompt, check_again, rows, other_variable_link } = wizard.view().unwrap().page else { panic!("expected Choose") };
    assert_eq!((prompt, check_again, other_variable_link), ("How do you want to sign in?", "Check again", None));
    rows
}

fn selected(wizard: &Wizard) -> Way {
    let choices: Vec<_> = rows(wizard).into_iter().filter(|row| row.selected).map(|row| row.way).collect();
    assert_eq!(choices.len(), 1);
    choices[0]
}

fn status(wizard: &Wizard, tone: StatusTone, text: &str) {
    assert_eq!(wizard.view().unwrap().status, Some(StatusView { tone, text: text.into() }));
}

fn primary(wizard: &Wizard, text: &str, enabled: bool) {
    let footer = wizard.view().unwrap().footer;
    assert_eq!((footer.primary.as_str(), footer.primary_enabled), (text, enabled));
}

fn page_two(wizard: &Wizard, heading: &str, body: &str) -> WizardView {
    let view = wizard.view().unwrap();
    assert_eq!((view.title, view.step, view.heading.as_str(), view.body.as_str()), ("Tiny Skill Sync", "Step 2 of 2", heading, body));
    assert_eq!((view.footer.back, view.footer.cancel), (Some("Back"), Some("Cancel")));
    view
}

#[test]
fn signin_rules_choose_reasons_and_footers() {
    use NeedKind::*;
    for (reason, saved, opened, text, cancel) in [
        (
            need(NotFoundWithoutToken),
            false,
            Opened::ByItself,
            "GitHub could not find octocat/private-skills. If it is private, sign in so the app can read it.",
            "Not now",
        ),
        (need(TokenRefused), true, Opened::ByItself, "GitHub no longer accepts the token saved on this PC. It may have expired or been revoked.", "Not now"),
        (need(TokenRefused), false, Opened::ByButton, "GitHub no longer accepts the token this PC uses. It may have expired or been revoked.", "Cancel"),
        (need(AccessDenied), true, Opened::ByItself, "GitHub refused access to octocat/private-skills. Sign in with an account that can read it.", "Not now"),
        (
            need(NotFoundWithToken),
            true,
            Opened::ByButton,
            "GitHub could not find octocat/private-skills with the sign-in this PC uses. It may be misspelled, or the sign-in may not have access to it.",
            "Cancel",
        ),
        (
            need(RateLimited { authenticated: false }),
            false,
            Opened::ByButton,
            "GitHub is limiting how often this PC can check. Signing in raises the limit.",
            "Cancel",
        ),
        (
            need(RateLimited { authenticated: true }),
            true,
            Opened::ByButton,
            "GitHub is limiting how often this PC can check, even though it is signed in. Try again later.",
            "Cancel",
        ),
        (None, false, Opened::ByButton, "Sign in so Tiny Skill Sync can read private repositories and avoid GitHub's limit on anonymous checks.", "Cancel"),
    ] {
        let (wizard, request) = Wizard::open(reason, opened, "CUSTOM_PAT", saved);
        detection_ticket(one(request), "CUSTOM_PAT");
        let view = wizard.view().unwrap();
        assert_eq!((view.title, view.step, view.heading.as_str(), view.body.as_str()), ("Tiny Skill Sync", "Step 1 of 2", "Sign in to GitHub", text));
        assert_eq!(view.footer, FooterView { primary: "Next".into(), primary_enabled: true, back: None, cancel: Some(cancel) });
        status(&wizard, StatusTone::Busy, "Checking this PC…");
        assert_eq!(
            rows(&wizard).map(|row| row.caption),
            ["Checking this PC…", "Checking this PC…", "Checking this PC…", "Create one on GitHub and paste it here."]
        );
    }
}

#[test]
fn signin_rules_rows_describe_the_pc_and_choose_in_priority_order() {
    use EnvState::*;
    let gh = [
        (Some(GhSignIn::SignedIn), "Found on this PC. Already signed in."),
        (Some(GhSignIn::SignedOut), "Found on this PC. You approve on GitHub with a code."),
        (Some(GhSignIn::NotChecked), "Found on this PC. You approve on GitHub with a code."),
        (None, "Not found on this PC."),
    ];
    let git = [
        (GitDetection::WithCredentialManager(GIT.into()), true, "Git Credential Manager found. It keeps GitHub sign-ins for Git."),
        (GitDetection::WithoutHelper(GIT.into()), false, "Git has no sign-in helper on this PC."),
        (GitDetection::NotFound, false, "Git is not installed on this PC."),
    ];
    let vars = [
        (TokenShaped, "Found on this PC. The app checks it with GitHub first."),
        (Unset, "Not set on this PC. You can use another environment variable."),
        (NotTokenShaped, "Found on this PC, but it does not look like a GitHub token. You can use another environment variable."),
    ];
    for (gh, gh_text) in gh {
        for (git, has_gcm, git_text) in &git {
            for (env, env_text) in vars {
                let mut wizard = setup(None, false, detection("MY_PAT", gh, git.clone(), env));
                let actual = rows(&wizard);
                let expected = [
                    (Way::GitHubCli, "Sign in with the GitHub CLI", gh_text, gh.is_some()),
                    (Way::Git, "Sign in through Git", *git_text, *has_gcm),
                    (Way::Environment, "Use the token in MY_PAT", env_text, true),
                    (Way::Paste, "Paste a token", "Create one on GitHub and paste it here.", true),
                ];
                assert_eq!(actual.each_ref().map(|row| (row.way, row.title.as_str(), row.caption, row.enabled)), expected);
                let want = if gh.is_some() {
                    Way::GitHubCli
                } else if *has_gcm {
                    Way::Git
                } else if env != Unset {
                    Way::Environment
                } else {
                    Way::Paste
                };
                assert_eq!(selected(&wizard), want);
                for row in actual.iter().filter(|row| !row.enabled) {
                    assert!(wizard.handle(Event::Select(row.way)).is_empty());
                    assert_eq!(selected(&wizard), want);
                }
                assert!(wizard.handle(Event::UseAnotherEnvironmentVariable).is_empty());
                assert_eq!(selected(&wizard), want);
                assert!(wizard.handle(Event::Select(Way::Environment)).is_empty());
                assert_eq!(selected(&wizard), Way::Environment);
            }
        }
    }
}

#[test]
fn signin_rules_check_again_keeps_a_lit_selection_and_discards_outdated_results() {
    let git = GitDetection::WithCredentialManager(GIT.into());
    let name = "LOCAL_PAT";
    let mut wizard = setup(None, false, detection(name, None, git.clone(), EnvState::Unset));
    assert_eq!(selected(&wizard), Way::Git);
    let earlier = detection_ticket(one(wizard.handle(Event::CheckAgain)), name);
    let [Effect::CancelWork { ticket }, Effect::Detect { ticket: latest, name: checked }]: [Effect; 2] = wizard.handle(Event::CheckAgain).try_into().unwrap()
    else {
        panic!("expected the previous check to be replaced")
    };
    assert_eq!((ticket, checked.as_str()), (earlier, name));
    assert_ne!(latest, earlier);
    let before = wizard.view();
    for (ticket, detection) in [(earlier, no_tools(name, EnvState::Unset)), (latest, no_tools(DEFAULT_TOKEN_ENV, EnvState::Unset))] {
        assert!(wizard.handle(Event::Detected { ticket, detection }).is_empty());
        assert_eq!(wizard.view(), before);
    }
    let detection = detection(name, Some(GhSignIn::SignedIn), git, EnvState::TokenShaped);
    assert!(wizard.handle(Event::Detected { ticket: latest, detection }).is_empty());
    assert_eq!(selected(&wizard), Way::Git, "keep even if a higher-priority choice appeared");
    let latest = detection_ticket(one(wizard.handle(Event::CheckAgain)), name);
    assert!(wizard.handle(Event::Detected { ticket: latest, detection: no_tools(name, EnvState::TokenShaped) }).is_empty());
    assert_eq!(selected(&wizard), Way::Environment, "choose the first lit row when the selection is lost");
    assert_eq!(wizard.view().unwrap().status, None);

    for invalid in ["", "contains =", "é", &"x".repeat(41)] {
        let (wizard, effects) = Wizard::open(None, Opened::ByButton, invalid, false);
        detection_ticket(one(effects), DEFAULT_TOKEN_ENV);
        assert_eq!(rows(&wizard)[2].title, "Use the token in GITHUB_TOKEN");
    }
}

#[test]
fn signin_rules_auto_open_requires_every_gate_for_each_kind_and_origin() {
    use ActionOrigin::*;
    use AutoOpenBlock::*;
    use NeedKind::*;

    let origins = [
        (AddSource, true),
        (PreviewSource, true),
        (RepreviewDraft, true),
        (Retry, true),
        (AddAndKeepInSync, true),
        (WindowSyncNow, true),
        (SourceTryAgain, true),
        (ShowChanges, true),
        (RemotePreview, true),
        (Resolve, true),
        (ScheduledPoll, false),
        (BackgroundPoll, false),
        (Startup, false),
        (TraySyncNow, false),
        (PluginApproval, false),
        (CommandLine, false),
        (Other, false),
    ];
    let needs = [
        (Some(NotFoundWithoutToken), Ok(())),
        (Some(TokenRefused), Ok(())),
        (Some(AccessDenied), Ok(())),
        (Some(NotFoundWithToken), Err(ButtonOnly)),
        (Some(RateLimited { authenticated: false }), Err(ButtonOnly)),
        (Some(RateLimited { authenticated: true }), Err(ButtonOnly)),
        (None, Err(NoSignInNeed)),
    ];
    for (origin, foreground) in origins {
        for (need, eligible) in needs {
            for mask in 0u32..(1 << 9) {
                let blocker = |bit| mask & (1u32 << bit) != 0;
                let facts = AutoOpenFacts {
                    origin,
                    need,
                    quitting: blocker(0),
                    startup_offer_open_or_pending: blocker(1),
                    dialog_or_menu_open: blocker(2),
                    installed_source_preview: blocker(3),
                    own_recheck: blocker(4),
                    target_current: !blocker(5),
                    window_open: !blocker(6),
                    window_in_front: !blocker(7),
                    already_opened: blocker(8),
                };
                let expected = [Quitting, StartupOffer, DialogOrMenu, InstalledPreview, OwnRecheck]
                    .into_iter()
                    .enumerate()
                    .find_map(|(bit, reason)| blocker(bit).then_some(Err(reason)))
                    .or_else(|| (!foreground).then_some(Err(NotForegroundAction)))
                    .or_else(|| eligible.err().map(Err))
                    .or_else(|| {
                        [TargetChanged, WindowClosed, WindowBehind, AlreadyOpened]
                            .into_iter()
                            .enumerate()
                            .find_map(|(bit, reason)| blocker(5 + bit).then_some(Err(reason)))
                    })
                    .unwrap_or(Ok(()));
                assert_eq!(auto_open(facts), expected, "{facts:?}");
            }
        }
    }
}

#[test]
fn signin_rules_fine_grained_page_prefills_only_encoded_query_values() {
    let url = fine_grained_token_url(Some("a&é #/repo#"));
    assert_eq!(
        url,
        "https://github.com/settings/personal-access-tokens/new?name=Tiny%20Skill%20Sync%3A%20a%26%C3%A9%20%23%2Frepo%23&description=Read%20a%26%C3%A9%20%23%2Frepo%23%20for%20Tiny%20Skill%20Sync&target_name=a%26%C3%A9%20%23&expires_in=30&contents=read"
    );
    let long_owner = "é".repeat(60);
    let url = fine_grained_token_url(Some(&format!("{long_owner}/repo")));
    let (name, rest) = url.split_once("&description=").unwrap();
    assert_eq!(name.strip_prefix("https://github.com/settings/personal-access-tokens/new?name=Tiny%20Skill%20Sync%3A%20"), Some("%C3%A9".repeat(23).as_str()));
    assert!(rest.contains(&format!("&target_name={}&", "%C3%A9".repeat(60))));
    assert_eq!(
        fine_grained_token_url(None),
        "https://github.com/settings/personal-access-tokens/new?name=Tiny%20Skill%20Sync&description=Read%20repositories%20for%20Tiny%20Skill%20Sync&expires_in=30&contents=read"
    );
}

fn choose(wizard: &mut Wizard, way: Way) -> Vec<Effect> {
    assert!(wizard.handle(Event::Select(way)).is_empty());
    wizard.handle(Event::Next)
}

fn paste(need: Option<Need>) -> Wizard {
    let mut wizard = setup(need, false, no_tools(DEFAULT_TOKEN_ENV, EnvState::Unset));
    assert!(choose(&mut wizard, Way::Paste).is_empty());
    wizard
}

fn accepted(can_read_repo: Option<bool>) -> ProbeResult {
    ProbeResult::Accepted { login: "octocat".into(), can_read_repo }
}

fn probe_token(effect: Effect, expected: &str, expected_repo: Option<&str>) -> Ticket {
    let Effect::Probe { ticket, credential: ProbeCredential::Token(token), repo } = effect else { panic!("expected token probe, got {effect:?}") };
    assert!(token.expose() == expected, "the worker got the wrong credential");
    assert_eq!(repo.as_deref(), expected_repo);
    ticket
}

fn save_requested(effect: Effect, expected: &str) -> Ticket {
    let Effect::SaveToken { ticket, token } = effect else { panic!("expected a credential save, got {effect:?}") };
    assert!(token.expose() == expected, "the save must use the exact credential that was probed");
    ticket
}

fn finish(wizard: &mut Wizard, with_repo: bool, note: &str) {
    let view = wizard.view().unwrap();
    assert_eq!(view.page, WizardPage::Finish);
    assert_eq!((view.step, view.heading.as_str()), ("Step 2 of 2", "Signed in as octocat"));
    assert_eq!(view.footer, FooterView { primary: "Finish".into(), primary_enabled: true, back: None, cancel: None });
    assert_eq!(view.note, Some(NoteView { kind: NoteKind::Lock, text: note.into() }));
    if with_repo {
        assert_eq!(view.body, "Tiny Skill Sync is checking octocat/private-skills again now.");
        status(wizard, StatusTone::Good, "GitHub confirmed this sign-in can read octocat/private-skills.");
        assert!(matches!(wizard.handle(Event::Primary).as_slice(), [Effect::Close, Effect::Recheck]));
    } else {
        assert_eq!(view.body, "Tiny Skill Sync will use this sign-in from now on.");
        assert_eq!(view.status, None);
        assert!(matches!(wizard.handle(Event::Primary).as_slice(), [Effect::Close]));
    }
    assert!(wizard.view().is_none());
    assert!(wizard.handle(Event::Primary).is_empty());
}

#[test]
fn signin_rules_paste_has_prefilled_instructions_and_checks_shape_before_sending() {
    for (context, hint, repository_step) in [
        (
            need(NeedKind::NotFoundWithoutToken),
            "Name, owner and read-only access are filled in for you.",
            "Under Repository access, choose octocat/private-skills.",
        ),
        (None, "Name and read-only access are filled in for you.", "Under Repository access, choose the repositories you want the app to read."),
    ] {
        let expected_url = fine_grained_token_url(context.as_ref().and_then(|need| need.repo.as_deref()));
        let mut wizard = paste(context);
        let view = page_two(
            &wizard,
            "Paste a token",
            "It is kept in Windows Credential Manager and used automatically when a repository can't be read without it, or when GitHub limits app update checks. Read access to contents is enough.",
        );
        assert_eq!(
            view.page,
            WizardPage::Paste {
                link: "Open the token page on GitHub",
                link_hint: hint,
                repository_step: repository_step.into(),
                generate_step: "Choose Generate token, copy it, and paste it below.",
                field: "Token",
                editable: true,
            }
        );
        assert_eq!(view.note, None);
        status(&wizard, StatusTone::Hint, "Paste a personal access token. It is hidden as you type.");
        primary(&wizard, "Save and check", true);
        assert!(matches!(one(wizard.handle(Event::OpenTokenPage)), Effect::OpenUrl(url) if url == expected_url));
        assert!(wizard.handle(Event::Primary).is_empty(), "the paste box must supply the token explicitly");
        for invalid in [" ", "ghs_not_a_user_token", "ghp_", "ghp_internal space", "ghp_not_asciié", &format!("ghp_{}", "a".repeat(509))] {
            assert!(wizard.handle(Event::SubmitToken(Secret::new(invalid))).is_empty());
            status(&wizard, StatusTone::Error, "That does not look like a GitHub token. Nothing was sent to GitHub.");
        }
    }
}

#[test]
fn signin_rules_paste_saves_only_after_the_right_probe_and_visibility_proof() {
    const UNCHECKED: &str = "Could not check that token with GitHub. Nothing was saved.";
    let value = canary();
    for (repo, result, error) in [
        (true, accepted(Some(true)), None),
        (false, accepted(None), None),
        (
            true,
            accepted(Some(false)),
            Some("This token works, but octocat can't see octocat/private-skills. Give the token access to it, or ask the organization to approve it."),
        ),
        (true, accepted(None), Some(UNCHECKED)),
        (false, accepted(Some(false)), Some(UNCHECKED)),
        (false, accepted(Some(true)), Some(UNCHECKED)),
        (true, ProbeResult::Rejected, Some("GitHub did not accept that token. Check that you copied all of it and that it has not expired.")),
        (true, ProbeResult::CouldNotCheck("probe did not complete".into()), Some(UNCHECKED)),
        (true, ProbeResult::Accepted { login: "".into(), can_read_repo: Some(true) }, Some(UNCHECKED)),
    ] {
        let mut wizard = paste(if repo { need(NeedKind::NotFoundWithoutToken) } else { None });
        let ticket = probe_token(one(wizard.handle(Event::SubmitToken(Secret::new(format!("\n {value}\t "))))), &value, repo.then_some(REPO));
        status(&wizard, StatusTone::Busy, "Checking the token with GitHub…");
        primary(&wizard, "Save and check", false);
        assert!(matches!(wizard.view().unwrap().page, WizardPage::Paste { editable: false, .. }));
        assert!(wizard.handle(Event::SubmitToken(Secret::new(canary()))).is_empty());
        assert!(wizard.handle(Event::TokenSaved { ticket, ok: true }).is_empty(), "a reply with the wrong job kind is not a match");
        let effects = wizard.handle(Event::Probed { ticket, result });
        if let Some(error) = error {
            assert!(effects.is_empty(), "never save without valid access: {error}");
            status(&wizard, StatusTone::Error, error);
            primary(&wizard, "Save and check", true);
            assert!(matches!(wizard.view().unwrap().page, WizardPage::Paste { editable: true, .. }));
        } else {
            let save = save_requested(one(effects), &value);
            assert_ne!(save, ticket);
            status(&wizard, StatusTone::Busy, "Saving the token in Windows Credential Manager…");
            assert!(wizard.handle(Event::Probed { ticket, result: ProbeResult::Rejected }).is_empty());
            assert!(wizard.handle(Event::TokenSaved { ticket: save, ok: true }).is_empty());
            finish(&mut wizard, repo, "Saved in Windows Credential Manager.");
        }
    }
}

fn git_wizard() -> Wizard {
    let mut wizard = setup(
        need(NeedKind::NotFoundWithoutToken),
        false,
        detection(DEFAULT_TOKEN_ENV, None, GitDetection::WithCredentialManager(GIT.into()), EnvState::Unset),
    );
    assert!(choose(&mut wizard, Way::Git).is_empty(), "Git must not start until its page gives consent");
    wizard
}

fn start_git(wizard: &mut Wizard) -> Ticket {
    let Effect::StartGit { ticket, path } = one(wizard.handle(Event::Primary)) else { panic!("expected Git to start") };
    assert_eq!(path, PathBuf::from(GIT));
    ticket
}

#[test]
fn signin_rules_git_starts_on_click_then_saves_the_verified_credential() {
    let value = canary();
    let mut wizard = git_wizard();
    let view = page_two(
        &wizard,
        "Sign in through Git",
        "Git Credential Manager keeps your GitHub sign-in for Git. If it has none yet, it opens its own window so you can sign in.",
    );
    assert_eq!(view.page, WizardPage::Git);
    assert_eq!(
        view.note,
        Some(NoteView { kind: NoteKind::Lock, text: "The app saves its own copy in Windows Credential Manager. Git's copy is not changed.".into() })
    );
    primary(&wizard, "Use Git's sign-in", true);
    let runner = start_git(&mut wizard);
    primary(&wizard, "Use Git's sign-in", false);
    status(&wizard, StatusTone::Busy, "Waiting for you to sign in in the Git Credential Manager window…");
    assert!(wizard.handle(Event::Primary).is_empty());
    assert!(wizard.handle(Event::Runner { ticket: runner, event: RunnerEvent::Code("A1B2-C3D4".into()) }).is_empty());
    let [Effect::StopRunner { ticket }, probe]: [Effect; 2] =
        wizard.handle(Event::Runner { ticket: runner, event: RunnerEvent::Credential(Secret::new(value.as_str())) }).try_into().unwrap()
    else {
        panic!("expected Git to stop and its result to be checked")
    };
    assert_eq!(runner, ticket);
    let probe = probe_token(probe, &value, Some(REPO));
    assert!(wizard.handle(Event::Runner { ticket: runner, event: RunnerEvent::ExitedFailed }).is_empty());
    let save = save_requested(one(wizard.handle(Event::Probed { ticket: probe, result: accepted(Some(true)) })), &value);
    assert!(wizard.handle(Event::TokenSaved { ticket: save, ok: true }).is_empty());
    finish(&mut wizard, true, "Saved in Windows Credential Manager.");
}

#[test]
fn signin_rules_git_failures_retry_and_bad_credentials_never_reach_the_probe() {
    let mut wizard = git_wizard();
    let value = canary();
    for (event, text, stops_child) in [
        (RunnerEvent::ExitedOk, "Git Credential Manager closed before a sign-in finished.", false),
        (RunnerEvent::ExitedFailed, "Git Credential Manager closed before a sign-in finished.", false),
        (RunnerEvent::TimedOut, "Git Credential Manager took too long to finish signing in.", false),
        (RunnerEvent::CouldNotStart(value), "Could not start Git Credential Manager.", false),
        (RunnerEvent::Credential(Secret::new(" gho_untrimmed")), "Git Credential Manager did not return a GitHub token. Nothing was sent to GitHub.", true),
    ] {
        let runner = start_git(&mut wizard);
        let effects = wizard.handle(Event::Runner { ticket: runner, event });
        if stops_child {
            assert!(matches!(one(effects), Effect::StopRunner { ticket } if ticket == runner));
        } else {
            assert!(effects.is_empty());
        }
        status(&wizard, StatusTone::Error, text);
        primary(&wizard, "Try again", true);
    }
}

fn environment(state: EnvState) -> Wizard {
    let mut wizard = setup(need(NeedKind::NotFoundWithoutToken), false, no_tools("MY_PAT", state));
    assert!(choose(&mut wizard, Way::Environment).is_empty());
    wizard
}

fn check_env(effect: Effect, expected: &str) -> Ticket {
    let Effect::DetectEnvironment { ticket, name } = effect else { panic!("expected a variable lookup, got {effect:?}") };
    assert_eq!(name, expected);
    ticket
}

fn env_reply(ticket: Ticket, name: &str, state: EnvState) -> Event {
    Event::EnvironmentDetected { ticket, detection: EnvDetection { name: name.into(), state } }
}

fn use_env(wizard: &mut Wizard, expected: &str) -> Ticket {
    let Effect::ReadEnvironment { ticket, name } = one(wizard.handle(Event::Primary)) else { panic!("expected to read the chosen variable") };
    assert_eq!(name, expected);
    ticket
}

#[test]
fn signin_rules_environment_status_follows_the_exact_typed_name_without_sending_or_saving() {
    let mut wizard = environment(EnvState::TokenShaped);
    let view = page_two(
        &wizard,
        "Use an environment variable",
        "Name the variable that holds your token. The app checks it with GitHub and uses it if GitHub accepts it. The token is never shown.",
    );
    assert_eq!(view.page, WizardPage::Environment { label: "Variable name", name: "MY_PAT".into(), editable: true });
    assert_eq!(
        view.note,
        Some(NoteView {
            kind: NoteKind::Lock,
            text: "The app saves its own copy in Windows Credential Manager and remembers the name. The variable itself is not changed.".into()
        })
    );
    status(&wizard, StatusTone::Good, "Found a token in MY_PAT on this PC.");
    primary(&wizard, "Check and use it", true);
    for (name, state, tone, text) in [
        ("GH_TOKEN", EnvState::Unset, StatusTone::Hint, "Nothing in GH_TOKEN on this PC."),
        ("BUILD_KEY", EnvState::NotTokenShaped, StatusTone::Error, "Found BUILD_KEY, but it does not look like a GitHub token. Nothing was sent to GitHub."),
        ("My-pat.2", EnvState::TokenShaped, StatusTone::Good, "Found a token in My-pat.2 on this PC."),
    ] {
        let ticket = check_env(one(wizard.handle(Event::EnvironmentNameChanged(name.into()))), name);
        status(&wizard, StatusTone::Busy, "Checking this PC…");
        primary(&wizard, "Check and use it", false);
        assert!(wizard.handle(Event::Primary).is_empty());
        assert!(wizard.handle(env_reply(ticket, name, state)).is_empty());
        status(&wizard, tone, text);
        primary(&wizard, "Check and use it", state == EnvState::TokenShaped);
        if state != EnvState::TokenShaped {
            assert!(wizard.handle(Event::Primary).is_empty());
        }
    }
    for (name, text) in [("BAD=NAME", "Use only letters, digits, underscores, hyphens and dots."), ("", "Use a name with 1 to 40 characters.")] {
        assert!(wizard.handle(Event::EnvironmentNameChanged(name.into())).is_empty());
        status(&wizard, StatusTone::Error, text);
        primary(&wizard, "Check and use it", false);
        assert!(wizard.handle(Event::Primary).is_empty());
    }
    assert!(wizard.handle(Event::Back).is_empty());
    assert_eq!(rows(&wizard)[2].title, "Use the token in MY_PAT");
}

#[test]
fn signin_rules_environment_rereads_once_and_remembers_name_only_after_the_token_is_saved() {
    const SAVED: &str = "Saved in Windows Credential Manager.";
    let value = canary();
    for (storage_ok, name_ok) in [(false, false), (true, false), (true, true)] {
        let mut wizard = environment(EnvState::Unset);
        let name = "NEW_PAT";
        let ticket = check_env(one(wizard.handle(Event::EnvironmentNameChanged(name.into()))), name);
        assert!(wizard.handle(env_reply(ticket, name, EnvState::TokenShaped)).is_empty());
        let read = use_env(&mut wizard, name);
        status(&wizard, StatusTone::Busy, "Reading the environment variable…");
        assert!(wizard.handle(Event::Primary).is_empty());
        assert!(wizard.handle(Event::EnvironmentNameChanged("DONT_REMEMBER".into())).is_empty());
        assert_eq!(wizard.view().unwrap().page, WizardPage::Environment { label: "Variable name", name: name.into(), editable: false });
        let probe = probe_token(one(wizard.handle(Event::EnvironmentRead { ticket: read, result: Ok(Secret::new(value.as_str())) })), &value, Some(REPO));
        let save = save_requested(one(wizard.handle(Event::Probed { ticket: probe, result: accepted(Some(true)) })), &value);
        let effects = wizard.handle(Event::TokenSaved { ticket: save, ok: storage_ok });
        if storage_ok {
            let Effect::SaveVariableName { ticket, name: requested } = one(effects) else { panic!("a verified, stored token can remember the name") };
            assert_eq!(requested, name);
            status(&wizard, StatusTone::Busy, "Remembering the variable name…");
            assert!(wizard.handle(Event::VariableNameSaved { ticket, ok: name_ok }).is_empty());
            finish(&mut wizard, true, if name_ok { SAVED } else { "Saved in Windows Credential Manager. The variable name could not be remembered." });
        } else {
            assert!(effects.is_empty(), "the name must not be stored on a failed credential save");
            status(&wizard, StatusTone::Error, "Could not save the token in Windows Credential Manager.");
            primary(&wizard, "Check and use it", true);
        }
    }
}

#[test]
fn signin_rules_environment_ignores_stale_lookups_and_checks_again_if_the_value_changed() {
    let mut wizard = environment(EnvState::Unset);
    let old = check_env(one(wizard.handle(Event::EnvironmentNameChanged("OLD_PAT".into()))), "OLD_PAT");
    let [Effect::CancelWork { ticket }, check]: [Effect; 2] = wizard.handle(Event::EnvironmentNameChanged("NEW_PAT".into())).try_into().unwrap() else {
        panic!("new lookup must replace old one")
    };
    assert_eq!(ticket, old);
    let current = check_env(check, "NEW_PAT");
    let view = wizard.view();
    for (ticket, name) in [(old, "OLD_PAT"), (old, "NEW_PAT"), (current, "OLD_PAT")] {
        assert!(wizard.handle(env_reply(ticket, name, EnvState::TokenShaped)).is_empty());
        assert_eq!(wizard.view(), view);
    }
    assert!(wizard.handle(env_reply(current, "NEW_PAT", EnvState::TokenShaped)).is_empty());
    let read = use_env(&mut wizard, "NEW_PAT");
    assert!(wizard.handle(Event::EnvironmentRead { ticket: read, result: Ok(Secret::new("github-key-not-shaped")) }).is_empty());
    status(&wizard, StatusTone::Error, "Found NEW_PAT, but it does not look like a GitHub token. Nothing was sent to GitHub.");
    assert!(wizard.handle(Event::Primary).is_empty());

    let current = check_env(one(wizard.handle(Event::EnvironmentNameChanged("VANISHED".into()))), "VANISHED");
    assert!(wizard.handle(env_reply(current, "VANISHED", EnvState::TokenShaped)).is_empty());
    let read = use_env(&mut wizard, "VANISHED");
    let check = check_env(one(wizard.handle(Event::EnvironmentRead { ticket: read, result: Err("it was changed".into()) })), "VANISHED");
    assert!(wizard.handle(env_reply(check, "VANISHED", EnvState::Unset)).is_empty());
    status(&wizard, StatusTone::Hint, "Nothing in VANISHED on this PC.");
    primary(&wizard, "Check and use it", false);
}

fn gh(need: Option<Need>, saved: bool, sign_in: GhSignIn) -> Wizard {
    setup(need, saved, detection(DEFAULT_TOKEN_ENV, Some(sign_in), GitDetection::NotFound, EnvState::Unset))
}

fn start_gh(effect: Effect) -> Ticket {
    let Effect::StartGh { ticket, path } = effect else { panic!("expected GitHub CLI to start, got {effect:?}") };
    assert_eq!(path, PathBuf::from(GH));
    ticket
}

fn probe_gh(effect: Effect, expected_repo: Option<&str>) -> Ticket {
    let Effect::Probe { ticket, credential: ProbeCredential::GitHubCli(path), repo } = effect else { panic!("expected a GitHub CLI probe, got {effect:?}") };
    assert_eq!(path, PathBuf::from(GH));
    assert_eq!(repo.as_deref(), expected_repo);
    ticket
}

#[test]
fn signin_rules_gh_device_copy_uses_the_validated_code_and_pinned_url_then_finishes() {
    let mut wizard = gh(need(NeedKind::NotFoundWithoutToken), false, GhSignIn::SignedOut);
    let runner = start_gh(one(choose(&mut wizard, Way::GitHubCli)));
    let view = page_two(
        &wizard,
        "Sign in with the GitHub CLI",
        "Approve the sign-in on GitHub with this code. The GitHub CLI keeps the sign-in; this app saves nothing.",
    );
    let program = Some(format!("Using {GH}"));
    assert_eq!(view.page, WizardPage::GitHubCli { program: program.clone(), code: None });
    assert_eq!(
        view.note,
        Some(NoteView {
            kind: NoteKind::Info,
            text:
                "GitHub will say the GitHub CLI wants access to your repositories and organizations. That is the GitHub CLI's own request; this app only reads."
                    .into()
        })
    );
    status(&wizard, StatusTone::Busy, "Waiting for a code from the GitHub CLI…");
    primary(&wizard, "Copy code and open GitHub", false);
    assert!(wizard.handle(Event::Primary).is_empty());
    let code = "A1B2-C3D4";
    assert!(wizard.handle(Event::Runner { ticket: runner, event: RunnerEvent::Code(code.into()) }).is_empty());
    status(&wizard, StatusTone::Busy, "Waiting for you to approve on GitHub…");
    primary(&wizard, "Copy code and open GitHub", true);
    assert_eq!(wizard.view().unwrap().page, WizardPage::GitHubCli { program, code: Some(code.into()) });
    assert!(
        matches!(wizard.handle(Event::Primary).as_slice(), [Effect::CopyCode(c), Effect::OpenUrl(url)] if c == code && url == "https://github.com/login/device")
    );

    let ticket = probe_gh(one(wizard.handle(Event::Runner { ticket: runner, event: RunnerEvent::ExitedOk })), Some(REPO));
    status(&wizard, StatusTone::Busy, "Checking the GitHub CLI's sign-in…");
    primary(&wizard, "Copy code and open GitHub", false);
    assert!(wizard.handle(Event::Runner { ticket: runner, event: RunnerEvent::Code(code.into()) }).is_empty());
    assert!(wizard.handle(Event::Probed { ticket, result: accepted(Some(true)) }).is_empty());
    finish(&mut wizard, true, "The GitHub CLI keeps this sign-in. Tiny Skill Sync saved nothing.");
}

#[test]
fn signin_rules_gh_device_verification_retry_does_not_make_the_user_approve_again() {
    let mut wizard = gh(None, false, GhSignIn::SignedOut);
    let runner = start_gh(one(choose(&mut wizard, Way::GitHubCli)));
    let probe = probe_gh(one(wizard.handle(Event::Runner { ticket: runner, event: RunnerEvent::ExitedOk })), None);
    assert!(wizard.handle(Event::Probed { ticket: probe, result: ProbeResult::CouldNotCheck("temporary network trouble".into()) }).is_empty());
    status(&wizard, StatusTone::Error, "Could not check the GitHub CLI's sign-in. Nothing was saved.");
    primary(&wizard, "Try again", true);
    let retry = probe_gh(one(wizard.handle(Event::Primary)), None);
    assert_ne!(retry, probe);
    assert!(wizard.handle(Event::Probed { ticket: retry, result: accepted(None) }).is_empty());
    finish(&mut wizard, false, "The GitHub CLI keeps this sign-in. Tiny Skill Sync saved nothing.");
}

#[test]
fn signin_rules_gh_device_errors_clear_codes_and_replace_the_attempt() {
    let mut wizard = gh(None, false, GhSignIn::NotChecked);
    let mut runner = start_gh(one(choose(&mut wizard, Way::GitHubCli)));
    for (event, text) in [
        (RunnerEvent::ExitedFailed, "The GitHub CLI closed before a sign-in finished."),
        (RunnerEvent::TimedOut, "The code expired."),
        (RunnerEvent::CouldNotStart(canary()), "Could not start the GitHub CLI."),
    ] {
        assert!(wizard.handle(Event::Runner { ticket: runner, event: RunnerEvent::Code("991A-B32Z".into()) }).is_empty());
        assert!(wizard.handle(Event::Runner { ticket: runner, event }).is_empty());
        assert!(matches!(wizard.view().unwrap().page, WizardPage::GitHubCli { code: None, .. }));
        status(&wizard, StatusTone::Error, text);
        primary(&wizard, "Try again", true);
        let next = start_gh(one(wizard.handle(Event::Primary)));
        assert_ne!(runner, next);
        let view = wizard.view();
        for late in [RunnerEvent::Code("ZZZZ-AAAA".into()), RunnerEvent::ExitedOk, RunnerEvent::TimedOut] {
            assert!(wizard.handle(Event::Runner { ticket: runner, event: late }).is_empty());
            assert_eq!(wizard.view(), view);
        }
        runner = next;
    }
}

#[test]
fn signin_rules_gh_existing_account_verifies_then_offers_that_login() {
    let mut wizard = gh(None, false, GhSignIn::SignedIn);
    let ticket = probe_gh(one(choose(&mut wizard, Way::GitHubCli)), None);
    status(&wizard, StatusTone::Busy, "Checking the GitHub CLI's sign-in…");
    primary(&wizard, "Use the GitHub CLI's sign-in", false);
    assert!(wizard.handle(Event::Primary).is_empty());
    assert!(wizard.handle(Event::Probed { ticket, result: accepted(None) }).is_empty());
    let view = page_two(
        &wizard,
        "Use the GitHub CLI's sign-in",
        "The GitHub CLI on this PC is signed in as octocat. The app can use that sign-in whenever it needs one.",
    );
    assert_eq!(view.page, WizardPage::GitHubCli { program: None, code: None });
    assert_eq!((view.note, view.status), (None, None));
    primary(&wizard, "Use octocat's sign-in", true);
    assert!(wizard.handle(Event::Primary).is_empty());
    finish(&mut wizard, false, "The GitHub CLI keeps this sign-in. Tiny Skill Sync saved nothing.");
}

#[test]
fn signin_rules_gh_probe_failures_retry_or_offer_a_new_device_sign_in() {
    for (result, text, retry) in [
        (ProbeResult::Rejected, "GitHub did not accept the GitHub CLI's sign-in. Sign in again.", false),
        (
            accepted(Some(false)),
            "The GitHub CLI is signed in as octocat, but that account can't see octocat/private-skills. Sign in with an account that can read it.",
            false,
        ),
        (ProbeResult::CouldNotCheck(canary()), "Could not check the GitHub CLI's sign-in. Nothing was saved.", true),
    ] {
        let mut wizard = gh(need(NeedKind::TokenRefused), true, GhSignIn::SignedIn);
        let ticket = probe_gh(one(choose(&mut wizard, Way::GitHubCli)), Some(REPO));
        assert!(wizard.handle(Event::Probed { ticket, result }).is_empty());
        status(&wizard, StatusTone::Error, text);
        assert!(wizard.view().unwrap().note.is_none(), "cannot offer to remove the old token before GitHub accepts the new one");
        primary(&wizard, if retry { "Try again" } else { "Sign in again" }, true);
        let effect = one(wizard.handle(Event::Primary));
        let next = if retry { probe_gh(effect, Some(REPO)) } else { start_gh(effect) };
        assert_ne!(ticket, next);
    }
}

#[test]
fn signin_rules_gh_removes_only_on_confirmed_click_and_carries_the_guard() {
    use NeedKind::*;
    for (kind, reason, text) in [
        (
            TokenRefused,
            RemovalReason::Refused,
            "GitHub no longer accepts the token saved on this PC, so it will be removed. The GitHub CLI keeps its own sign-in.",
        ),
        (
            AccessDenied,
            RemovalReason::CannotReadRepository { repo: REPO.into() },
            "If the token saved on this PC can't read octocat/private-skills, it will be removed. The GitHub CLI keeps its own sign-in.",
        ),
        (
            NotFoundWithToken,
            RemovalReason::CannotReadRepository { repo: REPO.into() },
            "If the token saved on this PC can't read octocat/private-skills, it will be removed. The GitHub CLI keeps its own sign-in.",
        ),
    ] {
        let mut wizard = gh(need(kind), true, GhSignIn::SignedIn);
        let ticket = probe_gh(one(choose(&mut wizard, Way::GitHubCli)), Some(REPO));
        assert!(wizard.handle(Event::Probed { ticket, result: accepted(Some(true)) }).is_empty());
        assert_eq!(wizard.view().unwrap().note, Some(NoteView { kind: NoteKind::Info, text: text.into() }));
        assert!(wizard.handle(Event::Back).is_empty());
        let ticket = probe_gh(one(wizard.handle(Event::Next)), Some(REPO));
        assert!(wizard.handle(Event::Probed { ticket, result: accepted(Some(true)) }).is_empty());
        let mut old = None;
        for ok in [false, true] {
            let Effect::RemoveSavedToken { ticket, reason: got } = one(wizard.handle(Event::Primary)) else { panic!("expected a guarded removal") };
            assert_eq!(got, reason);
            status(&wizard, StatusTone::Busy, "Removing the saved token…");
            assert!(wizard.handle(Event::Primary).is_empty());
            if let Some(old) = old {
                assert_ne!(ticket, old);
                assert!(wizard.handle(Event::SavedTokenRemoved { ticket: old, result: SavedTokenRemoval::Removed }).is_empty());
                assert!(!matches!(wizard.view().unwrap().page, WizardPage::Finish));
            }
            assert!(
                wizard.handle(Event::SavedTokenRemoved { ticket, result: if ok { SavedTokenRemoval::Removed } else { SavedTokenRemoval::Failed } }).is_empty()
            );
            if !ok {
                status(&wizard, StatusTone::Error, "Could not remove the saved token. It is still used first.");
                primary(&wizard, "Try again", true);
            }
            old = Some(ticket);
        }
        finish(&mut wizard, true, "The GitHub CLI keeps this sign-in. Tiny Skill Sync saved nothing.");
    }
}

#[test]
fn signin_rules_gh_finishes_without_claiming_the_kept_token_was_removed() {
    let mut wizard = gh(need(NeedKind::TokenRefused), true, GhSignIn::SignedIn);
    let check = probe_gh(one(choose(&mut wizard, Way::GitHubCli)), Some(REPO));
    assert!(wizard.handle(Event::Probed { ticket: check, result: accepted(Some(true)) }).is_empty());
    let Effect::RemoveSavedToken { ticket, .. } = one(wizard.handle(Event::Primary)) else { panic!("expected a guarded removal") };
    assert!(wizard.handle(Event::SavedTokenRemoved { ticket, result: SavedTokenRemoval::Kept }).is_empty());
    finish(&mut wizard, true, "The GitHub CLI keeps this sign-in. Tiny Skill Sync still uses the saved token first.");
}

#[test]
fn signin_rules_device_code_handoff_failures_offer_manual_approval() {
    let mut wizard = gh(None, false, GhSignIn::SignedOut);
    let ticket = start_gh(one(choose(&mut wizard, Way::GitHubCli)));
    wizard.handle(Event::DeviceCodeHandoff { copied: false, opened: false });
    status(&wizard, StatusTone::Busy, "Waiting for a code from the GitHub CLI…");
    wizard.handle(Event::Runner { ticket, event: RunnerEvent::Code("A1B2-C3D4".into()) });
    for (copied, opened, text) in [
        (false, true, "Could not copy the code. Type it in at github.com/login/device."),
        (true, false, "Could not open your browser. Go to github.com/login/device and type in the code."),
        (false, false, "Could not copy the code or open your browser. Go to github.com/login/device and type in the code."),
    ] {
        assert!(matches!(wizard.handle(Event::Primary).as_slice(), [Effect::CopyCode(_), Effect::OpenUrl(_)]));
        assert!(wizard.handle(Event::DeviceCodeHandoff { copied, opened }).is_empty());
        status(&wizard, StatusTone::Info, text);
        assert!(matches!(wizard.view().unwrap().page, WizardPage::GitHubCli { code: Some(code), .. } if code == "A1B2-C3D4"));
        primary(&wizard, "Copy code and open GitHub", true);
    }
    wizard.handle(Event::Primary);
    wizard.handle(Event::DeviceCodeHandoff { copied: true, opened: true });
    status(&wizard, StatusTone::Busy, "Waiting for you to approve on GitHub…");
    probe_gh(one(wizard.handle(Event::Runner { ticket, event: RunnerEvent::ExitedOk })), None);
}

#[test]
fn signin_rules_rejects_token_shaped_text_in_the_variable_editor() {
    let mut wizard = environment(EnvState::TokenShaped);
    let token = Secret::new(canary());
    let effects = wizard.handle(Event::EnvironmentNameChanged(token.expose().into()));
    assert!(effects.is_empty(), "a token is not a variable to look up");
    let view = wizard.view().unwrap();
    assert!(matches!(view.page, WizardPage::Environment { ref name, editable: true, .. } if name.is_empty()));
    assert!(!view.footer.primary_enabled);
    status(&wizard, StatusTone::Error, "That looks like a GitHub token. Use Paste a token instead.");
    assert!(matches!(one(wizard.handle(Event::EnvironmentNameChanged("MY_PAT".into()))), Effect::DetectEnvironment { .. }));
}

#[test]
fn signin_rules_gh_device_copy_is_not_consent_to_remove_a_saved_token() {
    let mut wizard = gh(need(NeedKind::TokenRefused), true, GhSignIn::SignedOut);
    let runner = start_gh(one(choose(&mut wizard, Way::GitHubCli)));
    assert!(wizard.handle(Event::Runner { ticket: runner, event: RunnerEvent::Code("AB12-32CD".into()) }).is_empty());
    assert!(matches!(wizard.handle(Event::Primary).as_slice(), [Effect::CopyCode(_), Effect::OpenUrl(_)]));
    let ticket = probe_gh(one(wizard.handle(Event::Runner { ticket: runner, event: RunnerEvent::ExitedOk })), Some(REPO));
    assert!(wizard.handle(Event::Probed { ticket, result: accepted(Some(true)) }).is_empty());
    primary(&wizard, "Use octocat's sign-in", true);
    assert!(matches!(one(wizard.handle(Event::Cancel)), Effect::Close));
}

#[test]
fn signin_rules_gh_keeps_saved_entries_without_an_applicable_need() {
    use NeedKind::*;
    for (need, saved) in [
        (None, true),
        (need(TokenRefused), false),
        (need(NotFoundWithoutToken), true),
        (need(RateLimited { authenticated: true }), true),
        (Some(Need { kind: AccessDenied, repo: None }), true),
    ] {
        let repo = need.as_ref().and_then(|need| need.repo.as_deref()).map(str::to_owned);
        let mut wizard = gh(need, saved, GhSignIn::SignedIn);
        let probe = probe_gh(one(choose(&mut wizard, Way::GitHubCli)), repo.as_deref());
        assert!(wizard.handle(Event::Probed { ticket: probe, result: accepted(repo.map(|_| true)) }).is_empty());
        let note = wizard.view().unwrap().note;
        assert_eq!(
            note,
            saved.then(|| NoteView {
                kind: NoteKind::Info,
                text: "The app will keep using the saved token first. The GitHub CLI keeps its own sign-in.".into()
            })
        );
        assert!(wizard.handle(Event::Primary).is_empty());
        let view = wizard.view().unwrap();
        assert_eq!(view.page, WizardPage::Finish);
        if saved {
            assert_eq!(view.note.unwrap().text, "The GitHub CLI keeps this sign-in. Tiny Skill Sync still uses the saved token first.");
        }
    }
}

#[test]
fn signin_rules_back_cancel_and_not_now_stop_children_and_ignore_late_events() {
    for use_gh in [false, true] {
        for (event, closes) in [(Event::Back, false), (Event::Cancel, true), (Event::NotNow, true)] {
            let (mut wizard, runner) = if use_gh {
                let mut wizard = gh(need(NeedKind::TokenRefused), true, GhSignIn::SignedOut);
                let runner = start_gh(one(choose(&mut wizard, Way::GitHubCli)));
                (wizard, runner)
            } else {
                let mut wizard = git_wizard();
                let runner = start_git(&mut wizard);
                (wizard, runner)
            };
            let stopped = wizard.handle(event);
            if closes {
                assert!(matches!(stopped.as_slice(), [Effect::StopRunner { ticket }, Effect::Close] if *ticket == runner));
                assert!(wizard.view().is_none());
            } else {
                assert!(matches!(stopped.as_slice(), [Effect::StopRunner { ticket }] if *ticket == runner));
                assert_eq!(selected(&wizard), if use_gh { Way::GitHubCli } else { Way::Git });
            }
            let before = wizard.view();
            for event in [RunnerEvent::Code("A1B2-C3D4".into()), RunnerEvent::Credential(Secret::new(canary())), RunnerEvent::ExitedOk] {
                assert!(wizard.handle(Event::Runner { ticket: runner, event }).is_empty());
                assert_eq!(wizard.view(), before);
            }
        }
    }
}

#[test]
fn signin_rules_back_invalidates_an_accepted_reply_even_during_a_new_attempt() {
    let value = canary();
    let mut wizard = paste(need(NeedKind::NotFoundWithoutToken));
    let old = probe_token(one(wizard.handle(Event::SubmitToken(Secret::new(value.as_str())))), &value, Some(REPO));
    assert!(matches!(one(wizard.handle(Event::Back)), Effect::CancelWork { ticket } if ticket == old));
    assert_eq!(selected(&wizard), Way::Paste);
    assert!(wizard.handle(Event::Next).is_empty());
    let next_value = canary();
    let current = probe_token(one(wizard.handle(Event::SubmitToken(Secret::new(next_value.as_str())))), &next_value, Some(REPO));
    assert_ne!(old, current);
    let view = wizard.view();
    assert!(wizard.handle(Event::Probed { ticket: old, result: accepted(Some(true)) }).is_empty());
    assert_eq!(wizard.view(), view);
    let save = save_requested(one(wizard.handle(Event::Probed { ticket: current, result: accepted(Some(true)) })), &next_value);
    assert!(matches!(wizard.handle(Event::Cancel).as_slice(), [Effect::CancelWork { ticket }, Effect::Close] if *ticket == save));
    assert!(wizard.handle(Event::TokenSaved { ticket: save, ok: true }).is_empty());
    assert!(wizard.view().is_none());
}

#[test]
fn signin_rules_not_now_closes_during_detect_with_no_late_actions() {
    let (mut wizard, request) = Wizard::open(need(NeedKind::NotFoundWithoutToken), Opened::ByItself, DEFAULT_TOKEN_ENV, true);
    let detect = detection_ticket(one(request), DEFAULT_TOKEN_ENV);
    assert!(matches!(wizard.handle(Event::NotNow).as_slice(), [Effect::CancelWork { ticket }, Effect::Close] if *ticket == detect));
    assert!(wizard.handle(Event::Detected { ticket: detect, detection: no_tools(DEFAULT_TOKEN_ENV, EnvState::TokenShaped) }).is_empty());
    assert!(wizard.handle(Event::Next).is_empty());
    assert!(wizard.view().is_none());
}

#[test]
fn signin_rules_back_during_env_storage_cannot_remember_a_name_from_a_stale_reply() {
    let value = canary();
    let mut wizard = environment(EnvState::TokenShaped);
    let read = use_env(&mut wizard, "MY_PAT");
    let probe = probe_token(one(wizard.handle(Event::EnvironmentRead { ticket: read, result: Ok(Secret::new(value.as_str())) })), &value, Some(REPO));
    let save = save_requested(one(wizard.handle(Event::Probed { ticket: probe, result: accepted(Some(true)) })), &value);
    assert!(matches!(one(wizard.handle(Event::Back)), Effect::CancelWork { ticket } if ticket == save));
    assert!(wizard.handle(Event::TokenSaved { ticket: save, ok: true }).is_empty());
    assert_eq!(selected(&wizard), Way::Environment);
}

#[test]
fn signin_rules_a_canary_does_not_appear_in_events_effects_or_views() {
    let value = canary();
    let mut wizard = paste(need(NeedKind::NotFoundWithoutToken));
    let event = Event::SubmitToken(Secret::new(value.as_str()));
    let safe = |debug: String, pretty: String, display: String| {
        assert!(!debug.contains(&value));
        assert!(!pretty.contains(&value));
        assert!(!display.contains(&value));
    };
    safe(format!("{event:?}"), format!("{event:#?}"), event.to_string());
    let check = one(wizard.handle(event));
    safe(format!("{check:?}"), format!("{check:#?}"), check.to_string());
    let probe = probe_token(check, &value, Some(REPO));
    for event in [
        Event::Runner { ticket: probe, event: RunnerEvent::Credential(Secret::new(value.as_str())) },
        Event::EnvironmentRead { ticket: probe, result: Ok(Secret::new(value.as_str())) },
        Event::EnvironmentRead { ticket: probe, result: Err(value.clone()) },
        Event::EnvironmentNameChanged(value.clone()),
    ] {
        safe(format!("{event:?}"), format!("{event:#?}"), event.to_string());
    }
    let result = Event::Probed { ticket: probe, result: ProbeResult::CouldNotCheck(value.clone()) };
    safe(format!("{result:?}"), format!("{result:#?}"), result.to_string());
    assert!(wizard.handle(result).is_empty());
    assert!(!format!("{:?}", wizard.view()).contains(&value));

    let probe = probe_token(one(wizard.handle(Event::SubmitToken(Secret::new(value.as_str())))), &value, Some(REPO));
    assert!(wizard.handle(Event::Probed { ticket: probe, result: ProbeResult::Accepted { login: value.clone(), can_read_repo: Some(true) } }).is_empty());
    assert!(!format!("{:?}", wizard.view()).contains(&value));

    let probe = probe_token(one(wizard.handle(Event::SubmitToken(Secret::new(value.as_str())))), &value, Some(REPO));
    let save = one(wizard.handle(Event::Probed { ticket: probe, result: accepted(Some(true)) }));
    safe(format!("{save:?}"), format!("{save:#?}"), save.to_string());
    let save = save_requested(save, &value);
    assert!(wizard.handle(Event::TokenSaved { ticket: save, ok: true }).is_empty());
    assert!(!format!("{:?}", wizard.view()).contains(&value));
}
