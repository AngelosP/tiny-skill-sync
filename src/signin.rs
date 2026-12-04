//! Shared, platform-independent data and validation for signing in to GitHub.
//!
//! The local settings use [`DEFAULT_TOKEN_ENV`] and [`validate_token_env`] for the variable name. Check a
//! candidate with [`looks_like_token`] before using it. The engine classifies failed GitHub reads as [`Need`]
//! and passes the reason with the job result; it is not inferred from the last known repository access.
//! `win::signin` discovers CLI and Git availability and checks the named environment variable without exposing
//! its value in [`Detection`]. `win::signin_run` starts the selected helper and reports [`RunnerEvent`]s.
//!
//! # Driving the wizard
//!
//! The dialog calls [`Wizard::open`] once, executes its initial detection effect, and calls [`Wizard::handle`] for
//! subsequent input and replies. Execute effects in order, outside any dialog-state borrow. Echo the effect's
//! [`Ticket`] on every asynchronous reply and route it to the original dialog instance (tickets are local to it).
//! [`Effect::StopRunner`] stops the child tree; [`Effect::CancelWork`] cancels worker jobs, including queued writes.
//! Honor cancellation before committing a write: a late reply cannot advance the wizard or authorize a new write.
//! [`Effect::Probe`] with [`ProbeCredential::GitHubCli`] means read a fresh `gh` credential, shape-check it before
//! any network request, and probe it without using the app's saved token. Probe and save only on the worker.
//! [`Effect::RemoveSavedToken`] is consent for guarded removal: verify the [`RemovalReason`] against the stored
//! token and preserve replacements. Report via [`SavedTokenRemoval`] whether the entry is gone, kept, or unverified.
//! [`Effect::Recheck`] follows `Close` after Finish: repeat the failed check or preview without auto-opening another
//! wizard, and never replay a Resolve. Settings-only sign-in has no failed job to repeat.
//!
//! The dialog draws [`Wizard::view`] without deciding copy or eligibility. [`WizardPage`] provides the inputs and
//! fixed content per page; `status`, `note`, and the `footer` describe dynamic text, tone and enabled state.
//! Send `Next` for the first page or `NextWithWay` to choose and advance together. Send `SubmitToken` with the
//! native password edit's current value on Paste, and `Primary` for the other primary buttons, including Finish.
//! Never read a pasted token back from the view: it does not contain one.
//! For unsolicited opens, use [`auto_open`] with the original [`ActionOrigin`] and record an [`AutoOpenKey`].

use std::fmt;
use std::path::PathBuf;

use crate::secret::Secret;

/// The default name of the one environment variable the wizard checks for a GitHub token.
pub const DEFAULT_TOKEN_ENV: &str = "GITHUB_TOKEN";

const TOKEN_AS_ENV_NAME: &str = "That looks like a GitHub token. Use Paste a token instead.";

/// Checks a variable name before reading the environment or saving the name. Never echoes the input.
pub fn validate_token_env(name: &str) -> Result<(), &'static str> {
    if looks_like_token(name) {
        return Err(TOKEN_AS_ENV_NAME);
    }
    if !(1..=40).contains(&name.len()) {
        return Err("Use a name with 1 to 40 characters.");
    }
    if !name.bytes().all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b)) {
        return Err("Use only letters, digits, underscores, hyphens and dots.");
    }
    Ok(())
}

/// The shared shape check before using a candidate. A known prefix needs a suffix; a legacy
/// token is exactly 40 hex digits. Nothing is trimmed, and passing this check does not prove a token works.
pub fn looks_like_token(value: &str) -> bool {
    value.len() <= 512
        && value.bytes().all(|b| b.is_ascii_graphic())
        && (["ghp_", "gho_", "ghu_", "github_pat_"].into_iter().any(|prefix| value.strip_prefix(prefix).is_some_and(|suffix| !suffix.is_empty()))
            || (value.len() == 40 && value.bytes().all(|b| b.is_ascii_hexdigit())))
}

/// Why a GitHub read failed. The engine sets it from the final request. It never contains a credential.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Need {
    /// What GitHub said, interpreted by the engine using whether the request carried a token.
    pub kind: NeedKind,
    /// The `owner/repo` the failed read was about, if there was one.
    pub repo: Option<String>,
}

/// The sign-in-related outcomes the engine distinguishes without changing its existing failure categories.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NeedKind {
    /// GitHub answered 404 to a request without a token. The repository may be private.
    NotFoundWithoutToken,
    /// GitHub answered 401: it refused the token.
    TokenRefused,
    /// GitHub answered 403 for a reason other than a rate limit.
    AccessDenied,
    /// GitHub answered 404 even with a token. It may not exist, or this sign-in may not see it.
    NotFoundWithToken,
    /// GitHub limited requests.
    RateLimited {
        /// The limited request carried a token.
        authenticated: bool,
    },
}

/// The four sign-in choices, in display order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Way {
    /// Use the GitHub CLI's sign-in without saving an app copy.
    GitHubCli,
    /// Ask Git Credential Manager for a token.
    Git,
    /// Read the configured environment variable.
    Environment,
    /// Paste a token; available on every PC.
    Paste,
}

/// Facts discovered on this PC. Paste needs no detection; no token value belongs here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Detection {
    /// Whether the GitHub CLI is installed and what is known about its sign-in.
    pub gh: GhDetection,
    /// Whether Git is installed and uses Git Credential Manager.
    pub git: GitDetection,
    /// Whether the configured variable holds a token-shaped value.
    pub env: EnvDetection,
}

/// What discovery knows about the GitHub CLI.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GhDetection {
    /// No executable was found.
    NotFound,
    /// The executable was found, with or without a known sign-in.
    Found {
        /// The resolved executable path.
        path: PathBuf,
        /// The result of checking for a credential, not the credential itself.
        sign_in: GhSignIn,
    },
}

/// The reported sign-in state of the GitHub CLI.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GhSignIn {
    /// The CLI reported that it is not signed in.
    SignedOut,
    /// The CLI returned a credential; this does not prove GitHub will accept it.
    SignedIn,
    /// No check was made, or it did not establish the sign-in state.
    NotChecked,
}

/// What discovery knows about Git and its configured helpers, without running a helper.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GitDetection {
    /// No Git executable was found.
    NotFound,
    /// Git was found at this path, but no supported sign-in helper was found.
    WithoutHelper(PathBuf),
    /// Git was found at this path with Git Credential Manager configured.
    WithCredentialManager(PathBuf),
}

/// What discovery found in the selected environment variable, without the value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EnvDetection {
    /// The validated name that was checked.
    pub name: String,
    /// Whether it was set and the result of the shape check if set.
    pub state: EnvState,
}

/// Whether the named variable is set and holds a token-shaped value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EnvState {
    /// The variable was not set.
    Unset,
    /// It was set, but the value did not look like a GitHub token.
    NotTokenShaped,
    /// It was set and passed the shape check; GitHub has not checked it yet.
    TokenShaped,
}

/// The result of probing a candidate with GitHub. Contains no credential.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProbeResult {
    /// GitHub accepted the token and identified its owner.
    Accepted {
        /// The owner's GitHub login.
        login: String,
        /// None when no repository was named, otherwise whether GitHub confirmed access to that repository.
        can_read_repo: Option<bool>,
    },
    /// GitHub refused the credential.
    Rejected,
    /// The probe could not finish; the plain-English reason contains no credential.
    CouldNotCheck(String),
}

/// Events the sign-in helpers send to the wizard. Debug omits every text payload.
pub enum RunnerEvent {
    /// A validated one-time code for GitHub's device sign-in.
    Code(String),
    /// A credential from the child, kept in memory only.
    Credential(Secret),
    /// The child exited successfully.
    ExitedOk,
    /// The child exited unsuccessfully. Its raw output is not included.
    ExitedFailed,
    /// The deadline passed and the process tree was stopped.
    TimedOut,
    /// The child could not start, with a plain-English reason and no child output.
    CouldNotStart(String),
}

impl fmt::Debug for RunnerEvent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Code(_) => "Code(..)",
            Self::Credential(_) => "Credential(..)",
            Self::ExitedOk => "ExitedOk",
            Self::ExitedFailed => "ExitedFailed",
            Self::TimedOut => "TimedOut",
            Self::CouldNotStart(_) => "CouldNotStart(..)",
        })
    }
}

/// How the dialog was opened, which determines the initial Cancel label.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Opened {
    /// It opened after a failed user action.
    ByItself,
    /// The user clicked a sign-in button.
    ByButton,
}

/// A failed job's original trigger, not the queue's current priority or its `by_user` flag.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActionOrigin {
    AddSource,
    PreviewSource,
    RepreviewDraft,
    Retry,
    AddAndKeepInSync,
    WindowSyncNow,
    SourceTryAgain,
    ShowChanges,
    RemotePreview,
    Resolve,
    ScheduledPoll,
    BackgroundPoll,
    Startup,
    TraySyncNow,
    PluginApproval,
    CommandLine,
    Other,
}

impl ActionOrigin {
    fn is_foreground(self) -> bool {
        use ActionOrigin::*;
        matches!(
            self,
            AddSource | PreviewSource | RepreviewDraft | Retry | AddAndKeepInSync | WindowSyncNow | SourceTryAgain | ShowChanges | RemotePreview | Resolve
        )
    }
}

/// Facts from the failed job and the current UI, sampled again just before opening.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AutoOpenFacts {
    pub origin: ActionOrigin,
    pub need: Option<NeedKind>,
    pub target_current: bool,
    pub window_open: bool,
    pub window_in_front: bool,
    pub dialog_or_menu_open: bool,
    pub quitting: bool,
    pub startup_offer_open_or_pending: bool,
    pub already_opened: bool,
    pub installed_source_preview: bool,
    pub own_recheck: bool,
}

/// Mark a key only when the wizard actually auto-opens. Use the source/draft identity as `target`, not the display label.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AutoOpenKey<T = String> {
    pub target: T,
    pub need: NeedKind,
    pub credential_generation: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AutoOpenBlock {
    Quitting,
    StartupOffer,
    DialogOrMenu,
    InstalledPreview,
    OwnRecheck,
    NotForegroundAction,
    NoSignInNeed,
    ButtonOnly,
    TargetChanged,
    WindowClosed,
    WindowBehind,
    AlreadyOpened,
}

/// `Ok(())` permits opening; the first applicable refusal explains why it cannot open on its own.
pub fn auto_open(facts: AutoOpenFacts) -> Result<(), AutoOpenBlock> {
    use AutoOpenBlock as Block;

    match facts {
        AutoOpenFacts { quitting: true, .. } => Err(Block::Quitting),
        AutoOpenFacts { startup_offer_open_or_pending: true, .. } => Err(Block::StartupOffer),
        AutoOpenFacts { dialog_or_menu_open: true, .. } => Err(Block::DialogOrMenu),
        AutoOpenFacts { installed_source_preview: true, .. } => Err(Block::InstalledPreview),
        AutoOpenFacts { own_recheck: true, .. } => Err(Block::OwnRecheck),
        _ if !facts.origin.is_foreground() => Err(Block::NotForegroundAction),
        AutoOpenFacts { need: None, .. } => Err(Block::NoSignInNeed),
        _ if !matches!(facts.need, Some(NeedKind::NotFoundWithoutToken | NeedKind::TokenRefused | NeedKind::AccessDenied)) => Err(Block::ButtonOnly),
        AutoOpenFacts { target_current: false, .. } => Err(Block::TargetChanged),
        AutoOpenFacts { window_open: false, .. } => Err(Block::WindowClosed),
        AutoOpenFacts { window_in_front: false, .. } => Err(Block::WindowBehind),
        AutoOpenFacts { already_opened: true, .. } => Err(Block::AlreadyOpened),
        _ => Ok(()),
    }
}

/// The only address the wizard opens for device sign-in, regardless of what the child prints.
pub const DEVICE_URL: &str = "https://github.com/login/device";

/// Prefill a fine-grained token form. GitHub accepts the owner, but not a specific repository, in the URL.
pub fn fine_grained_token_url(repo: Option<&str>) -> String {
    use std::fmt::Write as _;

    let owner = repo.and_then(|repo| repo.split_once('/')).map(|(owner, _)| owner).filter(|owner| !owner.is_empty());
    let name: String = repo.map_or_else(|| "Tiny Skill Sync".into(), |repo| format!("Tiny Skill Sync: {repo}")).chars().take(40).collect();
    let description = repo.map_or_else(|| "Read repositories for Tiny Skill Sync".into(), |repo| format!("Read {repo} for Tiny Skill Sync"));
    let mut url = String::from("https://github.com/settings/personal-access-tokens/new?");
    let fields = [
        ("name", Some(name.as_str())),
        ("description", Some(description.as_str())),
        ("target_name", owner),
        ("expires_in", Some("30")),
        ("contents", Some("read")),
    ];
    for (key, value) in fields.into_iter().filter_map(|(key, value)| Some((key, value?))) {
        if !url.ends_with('?') {
            url.push('&');
        }
        url.push_str(key);
        url.push('=');
        for b in value.bytes() {
            if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
                url.push(b as char);
            } else {
                let _ = write!(url, "%{b:02X}");
            }
        }
    }
    url
}

/// Identifies one asynchronous operation in one wizard instance.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ticket(u64);

/// An action in the dialog or a reply to one of its effects. Debug and Display omit all payloads.
pub enum Event {
    CheckAgain,
    Select(Way),
    Next,
    NextWithWay(Way),
    Primary,
    Back,
    Cancel,
    NotNow,
    UseAnotherEnvironmentVariable,
    EnvironmentNameChanged(String),
    OpenTokenPage,
    SubmitToken(Secret),
    Detected { ticket: Ticket, detection: Detection },
    EnvironmentDetected { ticket: Ticket, detection: EnvDetection },
    EnvironmentRead { ticket: Ticket, result: Result<Secret, String> },
    Runner { ticket: Ticket, event: RunnerEvent },
    Probed { ticket: Ticket, result: ProbeResult },
    TokenSaved { ticket: Ticket, ok: bool },
    VariableNameSaved { ticket: Ticket, ok: bool },
    SavedTokenRemoved { ticket: Ticket, result: SavedTokenRemoval },
    DeviceCodeHandoff { copied: bool, opened: bool },
}

impl fmt::Display for Event {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::CheckAgain => "CheckAgain",
            Self::Select(_) => "Select",
            Self::Next => "Next",
            Self::NextWithWay(_) => "NextWithWay",
            Self::Primary => "Primary",
            Self::Back => "Back",
            Self::Cancel => "Cancel",
            Self::NotNow => "NotNow",
            Self::UseAnotherEnvironmentVariable => "UseAnotherEnvironmentVariable",
            Self::EnvironmentNameChanged(_) => "EnvironmentNameChanged",
            Self::OpenTokenPage => "OpenTokenPage",
            Self::SubmitToken(_) => "SubmitToken",
            Self::Detected { .. } => "Detected",
            Self::EnvironmentDetected { .. } => "EnvironmentDetected",
            Self::EnvironmentRead { .. } => "EnvironmentRead",
            Self::Runner { .. } => "Runner",
            Self::Probed { .. } => "Probed",
            Self::TokenSaved { .. } => "TokenSaved",
            Self::VariableNameSaved { .. } => "VariableNameSaved",
            Self::SavedTokenRemoved { .. } => "SavedTokenRemoved",
            Self::DeviceCodeHandoff { .. } => "DeviceCodeHandoff",
        })
    }
}

impl fmt::Debug for Event {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

/// What the worker probes. `GitHubCli` is a path to the executable, not to the app's saved credential.
pub enum ProbeCredential {
    GitHubCli(PathBuf),
    Token(Secret),
}

/// The condition the worker must prove before removing the old, still-unchanged entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RemovalReason {
    Refused,
    CannotReadRepository { repo: String },
}

/// What the guarded attempt to remove the credential established.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SavedTokenRemoval {
    /// No entry remained, or the checked entry was deleted.
    Removed,
    /// The check proved the saved credential should still be used first.
    Kept,
    /// The entry could not be checked or safely removed.
    Failed,
}

/// An action for the dialog to execute. Debug and Display omit all payloads.
pub enum Effect {
    Detect { ticket: Ticket, name: String },
    DetectEnvironment { ticket: Ticket, name: String },
    ReadEnvironment { ticket: Ticket, name: String },
    StartGh { ticket: Ticket, path: PathBuf },
    StartGit { ticket: Ticket, path: PathBuf },
    StopRunner { ticket: Ticket },
    CancelWork { ticket: Ticket },
    Probe { ticket: Ticket, credential: ProbeCredential, repo: Option<String> },
    SaveToken { ticket: Ticket, token: Secret },
    SaveVariableName { ticket: Ticket, name: String },
    RemoveSavedToken { ticket: Ticket, reason: RemovalReason },
    CopyCode(String),
    OpenUrl(String),
    Close,
    Recheck,
}

impl fmt::Display for Effect {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Detect { .. } => "Detect",
            Self::DetectEnvironment { .. } => "DetectEnvironment",
            Self::ReadEnvironment { .. } => "ReadEnvironment",
            Self::StartGh { .. } => "StartGh",
            Self::StartGit { .. } => "StartGit",
            Self::StopRunner { .. } => "StopRunner",
            Self::CancelWork { .. } => "CancelWork",
            Self::Probe { .. } => "Probe",
            Self::SaveToken { .. } => "SaveToken",
            Self::SaveVariableName { .. } => "SaveVariableName",
            Self::RemoveSavedToken { .. } => "RemoveSavedToken",
            Self::CopyCode(_) => "CopyCode",
            Self::OpenUrl(_) => "OpenUrl",
            Self::Close => "Close",
            Self::Recheck => "Recheck",
        })
    }
}

impl fmt::Debug for Effect {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

/// The four rows are always present in `Way` order, including ones that cannot be selected.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WayRow {
    pub way: Way,
    pub title: String,
    pub caption: &'static str,
    pub enabled: bool,
    pub selected: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WizardPage {
    Choose { prompt: &'static str, check_again: &'static str, rows: [WayRow; 4], other_variable_link: Option<&'static str> },
    GitHubCli { program: Option<String>, code: Option<String> },
    Git,
    Environment { label: &'static str, name: String, editable: bool },
    Paste { link: &'static str, link_hint: &'static str, repository_step: String, generate_step: &'static str, field: &'static str, editable: bool },
    Finish,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatusTone {
    Info,
    Hint,
    Busy,
    Good,
    Error,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StatusView {
    pub tone: StatusTone,
    pub text: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoteKind {
    Info,
    Lock,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NoteView {
    pub kind: NoteKind,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FooterView {
    pub primary: String,
    pub primary_enabled: bool,
    pub back: Option<&'static str>,
    pub cancel: Option<&'static str>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WizardView {
    pub title: &'static str,
    pub step: &'static str,
    pub heading: String,
    pub body: String,
    pub page: WizardPage,
    pub status: Option<StatusView>,
    pub note: Option<NoteView>,
    pub footer: FooterView,
}

const UNSET_VARIABLE_SELECTABLE: bool = true;
const WAYS: [Way; 4] = [Way::GitHubCli, Way::Git, Way::Environment, Way::Paste];

enum Screen {
    Choose,
    Device { path: PathBuf, code: Option<String> },
    GhAccount { path: PathBuf, login: Option<String> },
    Git(PathBuf),
    Environment { name: String, state: Option<EnvState> },
    Paste,
    Finish { login: String, way: Way, name_saved: bool },
    Closed,
}

enum Task {
    Detect { keep_selection: bool },
    DetectEnvironment,
    ReadEnvironment,
    Run,
    Probe { token: Option<Secret> },
    SaveToken { login: String },
    SaveName { login: String },
    RemoveToken { login: String },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Recovery {
    KeepButton,
    TryAgain,
    RetryProbe,
    SignInAgain,
}

struct Problem {
    tone: StatusTone,
    text: String,
    recovery: Recovery,
}

/// One dialog's decisions. No I/O takes place until the dialog executes a returned effect.
pub struct Wizard {
    need: Option<Need>,
    opened: Opened,
    saved_name: String,
    has_saved_token: bool,
    screen: Screen,
    detection: Option<Detection>,
    selected: Way,
    ticket: Ticket,
    pending: Option<(Ticket, Task)>,
    problem: Option<Problem>,
}

impl Wizard {
    /// Begin on Choose and request discovery of the tools and the one configured variable.
    pub fn open(need: Option<Need>, opened: Opened, stored_variable: &str, has_saved_token: bool) -> (Self, Vec<Effect>) {
        let saved_name = if validate_token_env(stored_variable).is_ok() { stored_variable } else { DEFAULT_TOKEN_ENV };
        let mut this = Self {
            need,
            opened,
            saved_name: saved_name.to_owned(),
            has_saved_token,
            screen: Screen::Choose,
            detection: None,
            selected: Way::Paste,
            ticket: Ticket(0),
            pending: None,
            problem: None,
        };
        let mut effects = Vec::new();
        this.detect(false, &mut effects);
        (this, effects)
    }

    /// Use the view after each event. Stale or mismatched asynchronous replies and events after close do nothing.
    pub fn handle(&mut self, event: Event) -> Vec<Effect> {
        let mut effects = Vec::new();
        if matches!(self.screen, Screen::Closed) {
            return effects;
        }
        match event {
            Event::Cancel | Event::NotNow => {
                self.stop_pending(&mut effects);
                self.screen = Screen::Closed;
                effects.push(Effect::Close);
            }
            Event::Back if !matches!(self.screen, Screen::Choose | Screen::Finish { .. }) => {
                self.stop_pending(&mut effects);
                self.problem = None;
                self.screen = Screen::Choose;
                if self.detection.is_none() {
                    self.detect(false, &mut effects);
                } else if !self.enabled(self.selected) {
                    self.select_first_available();
                }
            }
            Event::CheckAgain if matches!(self.screen, Screen::Choose) => self.detect(true, &mut effects),
            Event::Select(way) if matches!(self.screen, Screen::Choose) && self.enabled(way) => {
                self.selected = way;
                if let Some((_, Task::Detect { keep_selection })) = &mut self.pending {
                    *keep_selection = true;
                }
            }
            Event::Next if matches!(self.screen, Screen::Choose) => self.next(&mut effects),
            Event::NextWithWay(way) if matches!(self.screen, Screen::Choose) && self.enabled(way) => {
                self.selected = way;
                self.next(&mut effects);
            }
            Event::UseAnotherEnvironmentVariable if matches!(self.screen, Screen::Choose) && self.other_variable_link().is_some() => {
                self.selected = Way::Environment;
                self.enter_environment(&mut effects);
            }
            Event::Primary => self.primary(&mut effects),
            Event::EnvironmentNameChanged(name) => self.change_name(name, &mut effects),
            Event::OpenTokenPage if matches!(self.screen, Screen::Paste) => effects.push(Effect::OpenUrl(fine_grained_token_url(self.repo()))),
            Event::SubmitToken(token) if matches!(self.screen, Screen::Paste) && self.pending.is_none() => {
                let trimmed = token.expose().trim();
                if !looks_like_token(trimmed) {
                    self.fail("That does not look like a GitHub token. Nothing was sent to GitHub.", Recovery::KeepButton);
                } else {
                    let token = if trimmed.len() == token.expose().len() { token } else { Secret::new(trimmed) };
                    self.probe_token(token, &mut effects);
                }
            }
            Event::Detected { ticket, detection } => {
                if detection.env.name == self.saved_name
                    && let Some(Task::Detect { keep_selection }) = self.take_task(ticket, |task| matches!(task, Task::Detect { .. }))
                {
                    self.detection = Some(detection);
                    if !keep_selection || !self.enabled(self.selected) {
                        self.select_first_available();
                    }
                }
            }
            Event::EnvironmentDetected { ticket, detection } => {
                if matches!(&self.screen, Screen::Environment { name, .. } if *name == detection.name)
                    && self.take_task(ticket, |task| matches!(task, Task::DetectEnvironment)).is_some()
                    && let Screen::Environment { state, .. } = &mut self.screen
                {
                    *state = Some(detection.state);
                }
            }
            Event::EnvironmentRead { ticket, result } => {
                if self.take_task(ticket, |task| matches!(task, Task::ReadEnvironment)).is_some() {
                    match result {
                        Ok(token) if looks_like_token(token.expose()) => self.probe_token(token, &mut effects),
                        Ok(_) => {
                            if let Screen::Environment { state, .. } = &mut self.screen {
                                *state = Some(EnvState::NotTokenShaped);
                            }
                        }
                        Err(_) => {
                            if let Screen::Environment { name, state } = &mut self.screen {
                                *state = None;
                                let name = name.clone();
                                self.detect_variable(name, &mut effects);
                            }
                        }
                    }
                }
            }
            Event::Runner { ticket, event } => self.runner(ticket, event, &mut effects),
            Event::Probed { ticket, result } => {
                if let Some(Task::Probe { token }) = self.take_task(ticket, |task| matches!(task, Task::Probe { .. })) {
                    self.probed(token, result, &mut effects);
                }
            }
            Event::TokenSaved { ticket, ok } => {
                if let Some(Task::SaveToken { login }) = self.take_task(ticket, |task| matches!(task, Task::SaveToken { .. })) {
                    self.token_saved(login, ok, &mut effects);
                }
            }
            Event::VariableNameSaved { ticket, ok } => {
                if let Some(Task::SaveName { login }) = self.take_task(ticket, |task| matches!(task, Task::SaveName { .. })) {
                    self.finish(login, Way::Environment, ok);
                }
            }
            Event::SavedTokenRemoved { ticket, result } => {
                if let Some(Task::RemoveToken { login }) = self.take_task(ticket, |task| matches!(task, Task::RemoveToken { .. })) {
                    match result {
                        SavedTokenRemoval::Removed | SavedTokenRemoval::Kept => {
                            if result == SavedTokenRemoval::Removed {
                                self.has_saved_token = false;
                            }
                            self.finish(login, Way::GitHubCli, true);
                        }
                        SavedTokenRemoval::Failed => self.fail("Could not remove the saved token. It is still used first.", Recovery::TryAgain),
                    }
                }
            }
            Event::DeviceCodeHandoff { copied, opened }
                if matches!(self.screen, Screen::Device { code: Some(_), .. }) && matches!(self.pending, Some((_, Task::Run))) =>
            {
                self.problem = match (copied, opened) {
                    (true, true) => None,
                    (false, true) => Some("Could not copy the code. Type it in at github.com/login/device."),
                    (true, false) => Some("Could not open your browser. Go to github.com/login/device and type in the code."),
                    (false, false) => Some("Could not copy the code or open your browser. Go to github.com/login/device and type in the code."),
                }
                .map(|text| Problem { tone: StatusTone::Info, text: text.into(), recovery: Recovery::KeepButton });
            }
            _ => {}
        }
        effects
    }

    fn ready(&self) -> bool {
        self.pending.is_none()
    }

    fn matches_task(&self, ticket: Ticket, matches: impl FnOnce(&Task) -> bool) -> bool {
        self.pending.as_ref().is_some_and(|(active, task)| *active == ticket && matches(task))
    }

    fn take_task(&mut self, ticket: Ticket, matches: impl FnOnce(&Task) -> bool) -> Option<Task> {
        if self.matches_task(ticket, matches) { self.pending.take().map(|(_, task)| task) } else { None }
    }

    fn stop_pending(&mut self, effects: &mut Vec<Effect>) {
        if let Some((ticket, task)) = self.pending.take() {
            effects.push(match task {
                Task::Run => Effect::StopRunner { ticket },
                _ => Effect::CancelWork { ticket },
            });
        }
    }

    fn start(&mut self, task: Task, effects: &mut Vec<Effect>, effect: impl FnOnce(Ticket) -> Effect) {
        self.stop_pending(effects);
        self.problem = None;
        self.ticket.0 += 1;
        self.pending = Some((self.ticket, task));
        effects.push(effect(self.ticket));
    }

    fn detect(&mut self, keep_selection: bool, effects: &mut Vec<Effect>) {
        let name = self.saved_name.clone();
        self.start(Task::Detect { keep_selection }, effects, |ticket| Effect::Detect { ticket, name });
    }

    fn repo(&self) -> Option<&str> {
        self.need.as_ref().and_then(|need| need.repo.as_deref())
    }

    fn enabled(&self, way: Way) -> bool {
        match (way, &self.detection) {
            (Way::GitHubCli, Some(d)) => matches!(d.gh, GhDetection::Found { .. }),
            (Way::Git, Some(d)) => matches!(d.git, GitDetection::WithCredentialManager(_)),
            (Way::Environment, Some(d)) => d.env.state != EnvState::Unset || UNSET_VARIABLE_SELECTABLE,
            (Way::Paste, _) => true,
            _ => false,
        }
    }

    fn select_first_available(&mut self) {
        self.selected = WAYS
            .into_iter()
            .find(|&way| self.enabled(way) && (way != Way::Environment || self.detection.as_ref().is_some_and(|d| d.env.state != EnvState::Unset)))
            .unwrap_or(Way::Paste);
    }

    fn other_variable_link(&self) -> Option<&'static str> {
        (!UNSET_VARIABLE_SELECTABLE && self.detection.as_ref().is_some_and(|d| d.env.state == EnvState::Unset)).then_some("Use another environment variable")
    }

    fn next(&mut self, effects: &mut Vec<Effect>) {
        if !self.enabled(self.selected) {
            return;
        }
        match self.selected {
            Way::GitHubCli => {
                if let Some(GhDetection::Found { path, sign_in }) = self.detection.as_ref().map(|d| &d.gh) {
                    let path = path.clone();
                    if *sign_in == GhSignIn::SignedIn {
                        self.screen = Screen::GhAccount { path: path.clone(), login: None };
                        self.probe_gh(path, effects);
                    } else {
                        self.start_device(path, effects);
                    }
                }
            }
            Way::Git => {
                if let Some(GitDetection::WithCredentialManager(path)) = self.detection.as_ref().map(|d| &d.git) {
                    self.screen = Screen::Git(path.clone());
                    self.stop_pending(effects);
                }
            }
            Way::Environment => self.enter_environment(effects),
            Way::Paste => {
                self.stop_pending(effects);
                self.screen = Screen::Paste;
            }
        }
    }

    fn enter_environment(&mut self, effects: &mut Vec<Effect>) {
        self.stop_pending(effects);
        self.screen = Screen::Environment { name: self.saved_name.clone(), state: self.detection.as_ref().map(|d| d.env.state) };
    }

    fn primary(&mut self, effects: &mut Vec<Effect>) {
        if let Screen::Device { code: Some(code), .. } = &self.screen
            && matches!(self.pending, Some((_, Task::Run)))
        {
            effects.push(Effect::CopyCode(code.clone()));
            effects.push(Effect::OpenUrl(DEVICE_URL.to_owned()));
            return;
        }
        if !self.ready() {
            return;
        }
        match &self.screen {
            Screen::Device { path, .. } if self.recovery() == Recovery::RetryProbe => self.probe_gh(path.clone(), effects),
            Screen::Device { path, .. } => self.start_device(path.clone(), effects),
            Screen::GhAccount { path, .. } if self.recovery() == Recovery::SignInAgain => self.start_device(path.clone(), effects),
            Screen::GhAccount { login: Some(login), .. } => {
                let login = login.clone();
                if let Some(reason) = self.removal_reason() {
                    self.start(Task::RemoveToken { login }, effects, |ticket| Effect::RemoveSavedToken { ticket, reason });
                } else {
                    self.finish(login, Way::GitHubCli, true);
                }
            }
            Screen::GhAccount { path, login: None } => self.probe_gh(path.clone(), effects),
            Screen::Git(path) => {
                let path = path.clone();
                self.start(Task::Run, effects, |ticket| Effect::StartGit { ticket, path });
            }
            Screen::Environment { name, state: Some(EnvState::TokenShaped) } => {
                let name = name.clone();
                self.start(Task::ReadEnvironment, effects, |ticket| Effect::ReadEnvironment { ticket, name });
            }
            Screen::Finish { .. } => {
                self.screen = Screen::Closed;
                effects.push(Effect::Close);
                if self.need.is_some() {
                    effects.push(Effect::Recheck);
                }
            }
            _ => {}
        }
    }

    fn removal_reason(&self) -> Option<RemovalReason> {
        match (self.has_saved_token, &self.need) {
            (true, Some(Need { kind: NeedKind::TokenRefused, .. })) => Some(RemovalReason::Refused),
            (true, Some(Need { kind: NeedKind::AccessDenied | NeedKind::NotFoundWithToken, repo: Some(repo) })) => {
                Some(RemovalReason::CannotReadRepository { repo: repo.clone() })
            }
            _ => None,
        }
    }

    fn variable_editable(&self) -> bool {
        self.ready() || matches!(self.pending, Some((_, Task::DetectEnvironment)))
    }

    fn change_name(&mut self, name: String, effects: &mut Vec<Effect>) {
        if !self.variable_editable() || !matches!(&self.screen, Screen::Environment { name: old, .. } if *old != name) {
            return;
        }
        self.stop_pending(effects);
        self.problem = None;
        let validation = validate_token_env(&name);
        if validation == Err(TOKEN_AS_ENV_NAME) {
            drop(Secret::new(name));
            self.screen = Screen::Environment { name: String::new(), state: None };
            self.fail(TOKEN_AS_ENV_NAME, Recovery::KeepButton);
        } else {
            self.screen = Screen::Environment { name: name.clone(), state: None };
            if validation.is_ok() {
                self.detect_variable(name, effects);
            }
        }
    }

    fn detect_variable(&mut self, name: String, effects: &mut Vec<Effect>) {
        self.start(Task::DetectEnvironment, effects, |ticket| Effect::DetectEnvironment { ticket, name });
    }

    fn start_device(&mut self, path: PathBuf, effects: &mut Vec<Effect>) {
        self.screen = Screen::Device { path: path.clone(), code: None };
        self.start(Task::Run, effects, |ticket| Effect::StartGh { ticket, path });
    }

    fn runner(&mut self, ticket: Ticket, event: RunnerEvent, effects: &mut Vec<Effect>) {
        if !self.matches_task(ticket, |task| matches!(task, Task::Run)) {
            return;
        }
        match (&mut self.screen, event) {
            (Screen::Device { code, .. }, RunnerEvent::Code(value)) => *code = Some(value),
            (Screen::Device { path, code }, RunnerEvent::ExitedOk) => {
                let path = path.clone();
                *code = None;
                self.pending = None;
                self.probe_gh(path, effects);
            }
            (Screen::Device { code, .. }, event @ (RunnerEvent::ExitedFailed | RunnerEvent::TimedOut | RunnerEvent::CouldNotStart(_))) => {
                *code = None;
                self.pending = None;
                self.fail(
                    match event {
                        RunnerEvent::TimedOut => "The code expired.",
                        RunnerEvent::CouldNotStart(_) => "Could not start the GitHub CLI.",
                        _ => "The GitHub CLI closed before a sign-in finished.",
                    },
                    Recovery::TryAgain,
                );
            }
            (Screen::Git(_), RunnerEvent::Credential(token)) => {
                self.stop_pending(effects);
                if looks_like_token(token.expose()) {
                    self.probe_token(token, effects);
                } else {
                    self.fail("Git Credential Manager did not return a GitHub token. Nothing was sent to GitHub.", Recovery::TryAgain);
                }
            }
            (Screen::Git(_), event @ (RunnerEvent::ExitedOk | RunnerEvent::ExitedFailed | RunnerEvent::TimedOut | RunnerEvent::CouldNotStart(_))) => {
                self.pending = None;
                self.fail(
                    match event {
                        RunnerEvent::TimedOut => "Git Credential Manager took too long to finish signing in.",
                        RunnerEvent::CouldNotStart(_) => "Could not start Git Credential Manager.",
                        _ => "Git Credential Manager closed before a sign-in finished.",
                    },
                    Recovery::TryAgain,
                );
            }
            _ => {}
        }
    }

    fn probe_gh(&mut self, path: PathBuf, effects: &mut Vec<Effect>) {
        let repo = self.repo().map(str::to_owned);
        self.start(Task::Probe { token: None }, effects, |ticket| Effect::Probe { ticket, credential: ProbeCredential::GitHubCli(path), repo });
    }

    fn probe_token(&mut self, token: Secret, effects: &mut Vec<Effect>) {
        let candidate = Secret::new(token.expose());
        let repo = self.repo().map(str::to_owned);
        self.start(Task::Probe { token: Some(token) }, effects, |ticket| Effect::Probe { ticket, credential: ProbeCredential::Token(candidate), repo });
    }

    fn recovery(&self) -> Recovery {
        self.problem.as_ref().map_or(Recovery::KeepButton, |problem| problem.recovery)
    }

    fn token_recovery(&self) -> Recovery {
        if matches!(self.screen, Screen::Git(_)) { Recovery::TryAgain } else { Recovery::KeepButton }
    }

    fn fail(&mut self, text: impl Into<String>, recovery: Recovery) {
        self.problem = Some(Problem { tone: StatusTone::Error, text: text.into(), recovery });
    }

    fn probed(&mut self, token: Option<Secret>, result: ProbeResult, effects: &mut Vec<Effect>) {
        let from_gh = token.is_none();
        let repository = self.repo();
        let valid_login = |login: &str| !login.trim().is_empty() && !looks_like_token(login.trim());
        match result {
            ProbeResult::Accepted { login, can_read_repo } if can_read_repo == repository.map(|_| true) && valid_login(&login) => {
                if let Some(token) = token {
                    self.start(Task::SaveToken { login }, effects, |ticket| Effect::SaveToken { ticket, token });
                } else {
                    let confirm_removal = self.removal_reason().is_some();
                    match &mut self.screen {
                        Screen::GhAccount { login: found, .. } => *found = Some(login),
                        Screen::Device { path, .. } if confirm_removal => {
                            // Copying a device code is not consent to remove an existing token.
                            self.screen = Screen::GhAccount { path: path.clone(), login: Some(login) };
                        }
                        Screen::Device { .. } => self.finish(login, Way::GitHubCli, true),
                        _ => {}
                    }
                }
            }
            ProbeResult::Accepted { login, can_read_repo: Some(false) } if repository.is_some() && valid_login(&login) => {
                let login = crate::pathsafe::printable(&login);
                let repo = crate::pathsafe::printable(repository.unwrap_or("this repository"));
                if from_gh {
                    self.fail(
                        format!("The GitHub CLI is signed in as {login}, but that account can't see {repo}. Sign in with an account that can read it."),
                        Recovery::SignInAgain,
                    );
                } else {
                    self.fail(
                        format!("This token works, but {login} can't see {repo}. Give the token access to it, or ask the organization to approve it."),
                        self.token_recovery(),
                    );
                }
            }
            ProbeResult::Rejected if from_gh => {
                self.fail("GitHub did not accept the GitHub CLI's sign-in. Sign in again.", Recovery::SignInAgain);
            }
            ProbeResult::Rejected => {
                self.fail("GitHub did not accept that token. Check that you copied all of it and that it has not expired.", self.token_recovery());
            }
            _ if from_gh => self.fail("Could not check the GitHub CLI's sign-in. Nothing was saved.", Recovery::RetryProbe),
            _ => self.fail("Could not check that token with GitHub. Nothing was saved.", self.token_recovery()),
        }
    }

    fn token_saved(&mut self, login: String, ok: bool, effects: &mut Vec<Effect>) {
        if !ok {
            self.fail("Could not save the token in Windows Credential Manager.", self.token_recovery());
            return;
        }
        self.has_saved_token = true;
        match &self.screen {
            Screen::Environment { name, .. } => {
                let name = name.clone();
                self.start(Task::SaveName { login }, effects, |ticket| Effect::SaveVariableName { ticket, name });
            }
            Screen::Git(_) => self.finish(login, Way::Git, true),
            Screen::Paste => self.finish(login, Way::Paste, true),
            _ => {}
        }
    }

    fn finish(&mut self, login: String, way: Way, name_saved: bool) {
        self.problem = None;
        self.screen = Screen::Finish { login, way, name_saved };
    }

    fn reason(&self) -> String {
        let repo = crate::pathsafe::printable(self.repo().unwrap_or("this repository"));
        match self.need.as_ref().map(|need| need.kind) {
            None => "Sign in so Tiny Skill Sync can read private repositories and avoid GitHub's limit on anonymous checks.".into(),
            Some(NeedKind::NotFoundWithoutToken) => format!("GitHub could not find {repo}. If it is private, sign in so the app can read it."),
            Some(NeedKind::TokenRefused) if self.has_saved_token => {
                "GitHub no longer accepts the token saved on this PC. It may have expired or been revoked.".into()
            }
            Some(NeedKind::TokenRefused) => "GitHub no longer accepts the token this PC uses. It may have expired or been revoked.".into(),
            Some(NeedKind::AccessDenied) => format!("GitHub refused access to {repo}. Sign in with an account that can read it."),
            Some(NeedKind::NotFoundWithToken) => {
                format!("GitHub could not find {repo} with the sign-in this PC uses. It may be misspelled, or the sign-in may not have access to it.")
            }
            Some(NeedKind::RateLimited { authenticated: false }) => "GitHub is limiting how often this PC can check. Signing in raises the limit.".into(),
            Some(NeedKind::RateLimited { authenticated: true }) => {
                "GitHub is limiting how often this PC can check, even though it is signed in. Try again later.".into()
            }
        }
    }

    fn rows(&self) -> [WayRow; 4] {
        WAYS.map(|way| {
            let d = self.detection.as_ref();
            let (title, caption) = match way {
                Way::GitHubCli => (
                    "Sign in with the GitHub CLI".into(),
                    match d.map(|d| &d.gh) {
                        Some(GhDetection::Found { sign_in: GhSignIn::SignedIn, .. }) => "Found on this PC. Already signed in.",
                        Some(GhDetection::Found { .. }) => "Found on this PC. You approve on GitHub with a code.",
                        Some(GhDetection::NotFound) => "Not found on this PC.",
                        None => "Checking this PC…",
                    },
                ),
                Way::Git => (
                    "Sign in through Git".into(),
                    match d.map(|d| &d.git) {
                        Some(GitDetection::WithCredentialManager(_)) => "Git Credential Manager found. It keeps GitHub sign-ins for Git.",
                        Some(GitDetection::WithoutHelper(_)) => "Git has no sign-in helper on this PC.",
                        Some(GitDetection::NotFound) => "Git is not installed on this PC.",
                        None => "Checking this PC…",
                    },
                ),
                Way::Environment => (
                    format!("Use the token in {}", self.saved_name),
                    match d.map(|d| d.env.state) {
                        Some(EnvState::TokenShaped) => "Found on this PC. The app checks it with GitHub first.",
                        Some(EnvState::NotTokenShaped) => {
                            "Found on this PC, but it does not look like a GitHub token. You can use another environment variable."
                        }
                        Some(EnvState::Unset) if UNSET_VARIABLE_SELECTABLE => "Not set on this PC. You can use another environment variable.",
                        Some(EnvState::Unset) => "Not set on this PC.",
                        None => "Checking this PC…",
                    },
                ),
                Way::Paste => ("Paste a token".into(), "Create one on GitHub and paste it here."),
            };
            let enabled = self.enabled(way);
            WayRow { way, title, caption, enabled, selected: enabled && way == self.selected }
        })
    }

    fn status(&self) -> Option<StatusView> {
        use StatusTone::*;
        if let Some(problem) = &self.problem {
            return Some(status(problem.tone, &problem.text));
        }
        if let Some((_, task)) = &self.pending {
            let text = match task {
                Task::Detect { .. } | Task::DetectEnvironment => "Checking this PC…",
                Task::ReadEnvironment => "Reading the environment variable…",
                Task::Run => match &self.screen {
                    Screen::Git(_) => "Waiting for you to sign in in the Git Credential Manager window…",
                    Screen::Device { code: None, .. } => "Waiting for a code from the GitHub CLI…",
                    _ => "Waiting for you to approve on GitHub…",
                },
                Task::Probe { token: None } => "Checking the GitHub CLI's sign-in…",
                Task::Probe { token: Some(_) } => "Checking the token with GitHub…",
                Task::SaveToken { .. } => "Saving the token in Windows Credential Manager…",
                Task::SaveName { .. } => "Remembering the variable name…",
                Task::RemoveToken { .. } => "Removing the saved token…",
            };
            return Some(status(Busy, text));
        }
        match &self.screen {
            Screen::Environment { name, state } => Some(if let Err(message) = validate_token_env(name) {
                status(Error, message)
            } else {
                match state {
                    Some(EnvState::TokenShaped) => status(Good, format!("Found a token in {name} on this PC.")),
                    Some(EnvState::NotTokenShaped) => {
                        status(Error, format!("Found {name}, but it does not look like a GitHub token. Nothing was sent to GitHub."))
                    }
                    _ => status(Hint, format!("Nothing in {name} on this PC.")),
                }
            }),
            Screen::Paste => Some(status(Hint, "Paste a personal access token. It is hidden as you type.")),
            Screen::Finish { .. } => {
                self.repo().map(|repo| status(Good, format!("GitHub confirmed this sign-in can read {}.", crate::pathsafe::printable(repo))))
            }
            _ => None,
        }
    }

    fn gh_note(&self) -> Option<NoteView> {
        let text = match self.removal_reason() {
            Some(RemovalReason::Refused) => {
                "GitHub no longer accepts the token saved on this PC, so it will be removed. The GitHub CLI keeps its own sign-in.".into()
            }
            Some(RemovalReason::CannotReadRepository { repo }) => format!(
                "If the token saved on this PC can't read {}, it will be removed. The GitHub CLI keeps its own sign-in.",
                crate::pathsafe::printable(&repo)
            ),
            None if self.has_saved_token => "The app will keep using the saved token first. The GitHub CLI keeps its own sign-in.".into(),
            None => return None,
        };
        Some(note(NoteKind::Info, text))
    }

    /// A snapshot of every string and enabled state to render, or `None` after Close.
    pub fn view(&self) -> Option<WizardView> {
        use NoteKind::{Info, Lock};
        use Screen::*;
        let ready = self.ready();
        let (heading, body, page, note, primary, enabled) = match &self.screen {
            Choose => ("Sign in to GitHub".into(), self.reason(), WizardPage::Choose {
                prompt: "How do you want to sign in?", check_again: "Check again", rows: self.rows(), other_variable_link: self.other_variable_link(),
            }, None, "Next".into(), self.enabled(self.selected)),
            Device { path, code } => ("Sign in with the GitHub CLI".into(), "Approve the sign-in on GitHub with this code. The GitHub CLI keeps the sign-in; this app saves nothing.".into(),
                WizardPage::GitHubCli { program: Some(format!("Using {}", crate::pathsafe::printable(&path.to_string_lossy()))), code: code.clone() },
                Some(note(Info, "GitHub will say the GitHub CLI wants access to your repositories and organizations. That is the GitHub CLI's own request; this app only reads.")),
                match self.recovery() { Recovery::TryAgain | Recovery::RetryProbe => "Try again", Recovery::SignInAgain => "Sign in again", _ => "Copy code and open GitHub" }.into(),
                code.is_some() || self.problem.is_some()),
            GhAccount { login, .. } => {
                let (body, primary) = if let Some(login) = login {
                    let login = crate::pathsafe::printable(login);
                    (format!("The GitHub CLI on this PC is signed in as {login}. The app can use that sign-in whenever it needs one."), format!("Use {login}'s sign-in"))
                } else {
                    ("The app can use the sign-in that the GitHub CLI keeps on this PC.".into(), "Use the GitHub CLI's sign-in".into())
                };
                let primary = match self.recovery() { Recovery::TryAgain | Recovery::RetryProbe => "Try again".into(), Recovery::SignInAgain => "Sign in again".into(), _ => primary };
                ("Use the GitHub CLI's sign-in".into(), body, WizardPage::GitHubCli { program: None, code: None }, login.as_ref().and_then(|_| self.gh_note()), primary, ready)
            }
            Git(_) => ("Sign in through Git".into(), "Git Credential Manager keeps your GitHub sign-in for Git. If it has none yet, it opens its own window so you can sign in.".into(),
                WizardPage::Git, Some(note(Lock, "The app saves its own copy in Windows Credential Manager. Git's copy is not changed.")),
                (if self.problem.is_some() { "Try again" } else { "Use Git's sign-in" }).into(), ready),
            Environment { name, state } => ("Use an environment variable".into(), "Name the variable that holds your token. The app checks it with GitHub and uses it if GitHub accepts it. The token is never shown.".into(),
                WizardPage::Environment { label: "Variable name", name: name.clone(), editable: self.variable_editable() },
                Some(note(Lock, "The app saves its own copy in Windows Credential Manager and remembers the name. The variable itself is not changed.")),
                "Check and use it".into(), ready && *state == Some(EnvState::TokenShaped)),
            Paste => ("Paste a token".into(), "It is kept in Windows Credential Manager and used automatically when a repository can't be read without it, or when GitHub limits app update checks. Read access to contents is enough.".into(),
                WizardPage::Paste { link: "Open the token page on GitHub",
                    link_hint: if self.repo().is_some() { "Name, owner and read-only access are filled in for you." } else { "Name and read-only access are filled in for you." },
                    repository_step: self.repo().map_or_else(|| "Under Repository access, choose the repositories you want the app to read.".into(), |repo| format!("Under Repository access, choose {}.", crate::pathsafe::printable(repo))),
                    generate_step: "Choose Generate token, copy it, and paste it below.", field: "Token", editable: ready,
                }, None, "Save and check".into(), ready),
            Finish { login, way, name_saved } => {
                let body = if let Some(repo) = self.repo() {
                    format!("Tiny Skill Sync is checking {} again now.", crate::pathsafe::printable(repo))
                } else if *way == Way::GitHubCli && self.has_saved_token {
                    "Tiny Skill Sync will use the GitHub CLI's sign-in when no token is saved.".into()
                } else {
                    "Tiny Skill Sync will use this sign-in from now on.".into()
                };
                let text = match way {
                    Way::GitHubCli if self.has_saved_token => "The GitHub CLI keeps this sign-in. Tiny Skill Sync still uses the saved token first.",
                    Way::GitHubCli => "The GitHub CLI keeps this sign-in. Tiny Skill Sync saved nothing.",
                    Way::Environment if !name_saved => "Saved in Windows Credential Manager. The variable name could not be remembered.",
                    _ => "Saved in Windows Credential Manager.",
                };
                (format!("Signed in as {}", crate::pathsafe::printable(login)), body, WizardPage::Finish, Some(note(Lock, text)), "Finish".into(), true)
            }
            Closed => return None,
        };
        let (step, back, cancel) = match &self.screen {
            Choose => ("Step 1 of 2", None, Some(if self.opened == Opened::ByItself { "Not now" } else { "Cancel" })),
            Finish { .. } => ("Step 2 of 2", None, None),
            _ => ("Step 2 of 2", Some("Back"), Some("Cancel")),
        };
        Some(WizardView {
            title: "Tiny Skill Sync",
            step,
            heading,
            body,
            page,
            status: self.status(),
            note,
            footer: FooterView { primary, primary_enabled: enabled, back, cancel },
        })
    }
}

fn status(tone: StatusTone, text: impl Into<String>) -> StatusView {
    StatusView { tone, text: text.into() }
}

fn note(kind: NoteKind, text: impl Into<String>) -> NoteView {
    NoteView { kind, text: text.into() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signin_enter_uses_the_focused_enabled_way_not_the_previous_selection() {
        for (git, enabled) in [(GitDetection::WithCredentialManager("git.exe".into()), true), (GitDetection::NotFound, false)] {
            let (mut wizard, effects) = Wizard::open(None, Opened::ByButton, DEFAULT_TOKEN_ENV, false);
            let [Effect::Detect { ticket, .. }] = effects.as_slice() else { panic!("expected detection") };
            wizard.handle(Event::Detected {
                ticket: *ticket,
                detection: Detection {
                    gh: GhDetection::Found { path: "gh.exe".into(), sign_in: GhSignIn::SignedOut },
                    git,
                    env: EnvDetection { name: DEFAULT_TOKEN_ENV.into(), state: EnvState::Unset },
                },
            });
            assert_eq!(wizard.selected, Way::GitHubCli);
            let before = wizard.view();
            let effects = wizard.handle(Event::NextWithWay(Way::Git));
            let after = wizard.view().unwrap();
            if enabled {
                assert!(matches!(after.page, WizardPage::Git), "Enter should open the focused Git row's page");
                assert_eq!(wizard.selected, Way::Git);
            } else {
                assert_eq!(Some(after), before, "a disabled focused row must not start another sign-in");
            }
            assert!(effects.is_empty(), "Git must wait for consent on its own page");
        }
    }

    #[test]
    fn next_with_a_stale_disabled_selection_leaves_the_wizard_unchanged() {
        let (mut wizard, _) = Wizard::open(None, Opened::ByButton, DEFAULT_TOKEN_ENV, false);
        wizard.selected = Way::Environment;
        let before = wizard.view().unwrap();
        assert!(!before.footer.primary_enabled);

        assert!(wizard.handle(Event::Next).is_empty());
        assert_eq!(wizard.view(), Some(before));
    }

    #[test]
    fn token_environment_name_accepts_only_short_ascii_names() {
        let length = Err("Use a name with 1 to 40 characters.");
        let characters = Err("Use only letters, digits, underscores, hyphens and dots.");
        let full = "n".repeat(40);
        let long = "n".repeat(41);
        for (name, want) in [
            (DEFAULT_TOKEN_ENV, Ok(())),
            ("aB0_-.", Ok(())),
            ("9", Ok(())),
            (&full, Ok(())),
            ("", length),
            (&long, length),
            ("a=b", characters),
            ("a b", characters),
            ("a\tb", characters),
            ("a\0b", characters),
            ("%NAME%", characters),
            ("caf\u{e9}", characters),
        ] {
            assert_eq!(validate_token_env(name), want, "variable name {name:?}");
        }
    }

    #[test]
    fn signin_settings_refuses_token_shaped_variable_names() {
        let expected = Err("That looks like a GitHub token. Use Paste a token instead.");
        for prefix in ["ghp_", "gho_", "ghu_", "github_pat_"] {
            let token = Secret::new(format!("{prefix}{}", "x".repeat(36)));
            assert_eq!(validate_token_env(token.expose()), expected, "prefix {prefix}");
        }
        let legacy = Secret::new("a1".repeat(20));
        assert_eq!(validate_token_env(legacy.expose()), expected, "legacy token");
        assert_eq!(validate_token_env("GITHUB_TOKEN"), Ok(()));
    }

    #[test]
    fn token_shape_accepts_only_recognised_graphic_ascii_tokens() {
        let hex = "a1B2".repeat(10);
        let long_hex = format!("{hex}A");
        let bad_hex = format!("{}g", &hex[..39]);
        let max = format!("github_pat_{}", "x".repeat(501));
        let over = format!("{max}x");
        for (label, value, want) in [
            ("classic", "ghp_example", true),
            ("OAuth", "gho_example", true),
            ("user", "ghu_example", true),
            ("fine-grained", "github_pat_example", true),
            ("legacy", &hex, true),
            ("max length", &max, true),
            ("over max", &over, false),
            ("short legacy", &hex[..39], false),
            ("long legacy", &long_hex, false),
            ("non-hex legacy", &bad_hex, false),
            ("installation", "ghs_example", false),
            ("unknown prefix", "ghr_example", false),
            ("only a prefix", "ghp_", false),
            ("empty", "", false),
            ("not ASCII", "ghp_caf\u{e9}", false),
            ("space", "ghp_two words", false),
            ("trailing newline", "ghp_example\n", false),
            ("control", "ghp_example\x7f", false),
            ("unexpanded variable", "%GITHUB_TOKEN%", false),
        ] {
            assert_eq!(looks_like_token(value), want, "{label}");
        }
    }

    #[test]
    fn runner_event_debug_never_shows_a_credential() {
        let canary = format!("ghp_{}", "rD".repeat(18));
        let events = [RunnerEvent::Credential(Secret::new(canary.as_str())), RunnerEvent::Code(canary.clone()), RunnerEvent::CouldNotStart(canary.clone())];
        for event in events {
            assert!(!format!("{event:?}").contains(&canary), "a secret appeared in a runner event's debug output");
        }
    }
}
