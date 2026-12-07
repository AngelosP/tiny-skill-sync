//! The tray app without its windows: which job runs next, what the board shows and when to wake up.
//!
//! The UI thread owns an [`App`]. It hands one [`Order`] at a time to the worker thread, which owns the [`Engine`],
//! runs the order with [`perform`] and answers with a [`Done`]. Everything here is plain data, so the whole cycle can
//! be tested with a real engine and a fake GitHub, without a window.
//!
//! Guards against busy loops, whatever the engine answers:
//! * a job that failed as a whole (the engine could not work) is retried after 5 minutes, doubling up to an hour;
//! * a job that found the engine busy (`tss` was working) is retried after a minute;
//! * two timer-driven checks are at least 30 seconds apart;
//! * a timer that fires much later than it was set for (the computer slept) waits 30 seconds for the network;
//! * started by Windows at sign-in, settings load on the worker, but the first look at the disk and the first check
//!   wait 30 seconds, so that Windows can finish starting and the network can come up, and then run as background
//!   work. The user coming (the window, or a job they ask for) starts the look at once.
//!
//! | Sign-in wiring | Guarantee |
//! | --- | --- |
//! | `want_from`, `finished_origin` | Keep the strongest origin through coalescing without changing queue order. `want` has no foreground origin. |
//! | `take_sign_in_candidate` | Take the latest failure once. A newer candidate replaces it; a newer result for its target clears it. |
//! | `auto_open_sign_in`, `sign_in_auto_opened` | Check the current target and live `SignInUi`; record the returned key only if the wizard actually opens. |
//! | `diff_is_current`, `dismiss_diff` | Show only the current comparison reply; invalidate it when the view goes away. |
//! | `draft_sign_in`, `source_sign_in` | Get current failure context for the two sign-in buttons. |
//! | `after_sign_in`, `credentials_changed`, `recheck_after_sign_in` | Apply the result after the wizard closes; Finish can queue a non-prompting follow-up. |

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use crate::board::{
    Board, CopyRow, CopyWitness, Health, Level, Row, SourceView, capitalized, copy_witness, lane_delivers, other_destinations, preview_source_view,
    previewed_plugins, recorded_plugin_rows, source_label,
};
use crate::config::{Config, Paths, RepoConfig};
use crate::destination::{COPILOT, ROUTED};
use crate::engine::{
    Access, CheckTarget, DiffReport, Engine, EngineError, LocationPreview, Outcome, RemoveReport, RepoReport, Resolution, ResolveReport, SkillFacts, Stamp,
    StartupReport, SyncOptions, SyncReport, VerifyReport, Which,
};
use crate::interval::{Interval, UnixSecs};
use crate::location::{Location, Target};
use crate::plugins::Choice;
use crate::replacement::VerifiedTray;
use crate::signin::{self, ActionOrigin, AutoOpenBlock, AutoOpenFacts, AutoOpenKey, Need, NeedKind};
use crate::source::SourceKind;
use crate::sources::{GlobalSettings, SourceConfig};
use crate::state::State;
use crate::update_clock::ClockState;
use crate::updater::{Action, Locations, Request, Updates};

/// How long to wait before trying again when another check held the engine.
pub const BUSY_RETRY: UnixSecs = 60;
/// The least time between two checks the timer starts.
pub const MIN_POLL_GAP: UnixSecs = 30;
/// After waking from sleep, the network gets this long to come back before checking.
pub const RESUME_GRACE: UnixSecs = 30;
/// Started by Windows at sign-in, the network gets this long to come up before the first check.
pub const SIGN_IN_GRACE: UnixSecs = RESUME_GRACE;
/// A timer that fires this much later than it was set for means the computer slept.
pub const LATE_TIMER: UnixSecs = 60;
/// The first wait after the engine could not work at all. It doubles with every failure in a row.
pub const FAILURE_BACKOFF: UnixSecs = 5 * 60;
pub const MAX_FAILURE_BACKOFF: UnixSecs = 60 * 60;
const KINDS: [SourceKind; 4] = [SourceKind::Skills, SourceKind::Agents, SourceKind::Instructions, SourceKind::Plugins];

#[derive(Clone, Debug, PartialEq)]
pub enum Job {
    /// Read settings on the worker before the first look at skills or GitHub.
    LoadSettings,
    /// The first job, and the first for another skills folder: look at the disk and find out whether the skills folder
    /// can be used.
    Startup,
    /// Something changed on disk (in the skills folder, or `state.json` by `tss`): look again, change nothing.
    Look,
    /// The timer: check the repositories whose time has come. Never a look at the disk first.
    Poll,
    /// Look at the disk, then check the selected source or lane; `None` checks everything.
    Check(Option<CheckTarget>),
    PreviewSource(Arc<DraftInput>),
    /// Save the reviewed location; with `true`, approve the reviewed plugins after the save.
    SaveSource(Arc<DraftInput>, Arc<PreviewSnapshot>, Box<SourceConfig>, bool),
    AppUpdate(Action),
    ScheduledUpdate,
    /// Only after receiving a successful Flush during an explicit Quit, not on logoff.
    InstallOnQuit {
        before: Instant,
    },
    Resolve {
        repo: String,
        skill: String,
        how: Resolution,
        copy: CopyRef,
    },
    ResolvePlugin {
        repo: String,
        choice: Choice,
    },
    /// Upstream lists no skills at all, and the user confirmed that the ones gone from it are deleted from this copy.
    DeleteGone(String, CopyRef),
    /// Stop managing a whole source (given its source ID or any lane ID) before it leaves the settings, deleting the
    /// unedited skills if asked.
    Remove {
        repo: String,
        delete_skills: bool,
    },
    /// "Show changes": what is different between a skill on GitHub and the copy on this PC; or, with `preview`, the files
    /// GitHub put in it as they are on this PC. Changes nothing.
    Diff {
        repo: String,
        skill: String,
        preview: bool,
        copy: CopyRef,
    },
    /// Quitting: save what is waiting to be saved.
    Flush,
    /// The settings changed: work out when to wake up next. Reads nothing.
    Plan,
}

/// The copy of a skill a choice is about: Copilot's, or the one in another destination. Another destination's copy
/// carries the witness the window showed (`board::copy_witness`); the worker refuses the job when the settings it runs
/// with no longer give the same one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CopyRef {
    pub dest: String,
    pub witness: Option<CopyWitness>,
}

impl CopyRef {
    pub fn copilot() -> CopyRef {
        CopyRef { dest: COPILOT.to_owned(), witness: None }
    }

    pub fn is_copilot(&self) -> bool {
        self.dest == COPILOT
    }

    /// The copy a grouped row showed. Copilot's is addressed the usual way.
    pub fn of(copy: &CopyRow) -> CopyRef {
        if copy.destination_id == COPILOT {
            return CopyRef::copilot();
        }
        CopyRef { dest: copy.destination_id.clone(), witness: Some(copy.witness.clone()) }
    }

    /// The job may run on this copy under these settings: Copilot's always (its lane is checked on its own), another
    /// destination's only while the settings still give the witness it was shown with and the source still delivers
    /// the lane's type there.
    pub fn still_same(&self, cfg: &Config, lane: &str) -> Result<(), EngineError> {
        if self.is_copilot() && self.witness.is_none() {
            return Ok(());
        }
        let name = || crate::pathsafe::printable(&cfg.destinations.name_of(&self.dest).unwrap_or_else(|| "destination".into())).into_owned();
        if self.witness.is_none() || self.witness != copy_witness(cfg, lane, &self.dest) {
            let item = cfg.find(lane).map_or("skill", |r| r.kind.nouns().0);
            return Err(EngineError::Failed(format!("The {} folder changed after this was shown. Look at the {item} again.", name())));
        }
        if !lane_delivers(cfg, lane, &self.dest) {
            return Err(EngineError::Failed(format!("{} is off for this source now. Nothing was changed.", name())));
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceRouteEdit {
    Set(SourceKind, Option<bool>),
    Reset,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DraftInput {
    pub ticket: u64,
    /// A preview request identity: settings may be changed back to earlier values while an older request is in flight.
    pub request: u64,
    /// The location as the user typed it.
    pub text: String,
    /// An immutable snapshot of the discovery choices for this request.
    pub settings: SourceConfig,
}

#[derive(Clone, Debug)]
pub struct SourceDraft {
    pub input: Arc<DraftInput>,
    /// Editable choices stay separate from the remote facts being revalidated.
    pub settings: SourceConfig,
    /// The last result, retained only as stale content while refreshing or after a failure.
    pub previous_preview: Option<Arc<PreviewSnapshot>>,
    pub stage: DraftStage,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PreviewSnapshot {
    location: LocationPreview,
    view: SourceView,
}

impl PreviewSnapshot {
    pub fn new(location: LocationPreview) -> PreviewSnapshot {
        let view = preview_source_view(&location);
        PreviewSnapshot { location, view }
    }

    pub fn location(&self) -> &LocationPreview {
        &self.location
    }

    pub fn view(&self) -> &SourceView {
        &self.view
    }
}

#[derive(Clone, Debug)]
pub enum DraftStage {
    Loading,
    Reviewed(Arc<PreviewSnapshot>),
    /// The location is already a source, with this ID.
    AlreadySetUp(String),
    /// A preview or save of this draft failed; Wiring can read the original sign-in reason, if any.
    Failed {
        /// The unchanged message shown for the draft.
        message: String,
        /// Engine's context for the failed GitHub read.
        need: Option<Need>,
    },
    Saving,
}

pub(crate) fn duplicate_source_message(id: &str) -> String {
    format!("This source is already set up. Its ID is '{id}'.")
}

/// The source already saved for the same repository (in any case), branch and folder.
pub(crate) fn same_location<'a>(cfg: &'a Config, repo: &str, branch: &str, path: &str) -> Option<&'a SourceConfig> {
    cfg.sources().iter().find(|s| s.repo.eq_ignore_ascii_case(repo) && s.branch == branch && s.path == path)
}

fn already_added(cfg: &Config, preview: &LocationPreview) -> Option<String> {
    let s = &preview.source;
    same_location(cfg, &s.repo, &s.branch, &s.path).map(|old| old.id.clone())
}

fn preview_with_settings(preview: &LocationPreview, settings: &SourceConfig, global: &GlobalSettings) -> LocationPreview {
    let mut preview = preview.clone();
    preview.source = generated_settings(preview.source, settings);
    preview.types = preview.source.effective_types(global);
    preview
}

fn generated_settings(mut generated: SourceConfig, settings: &SourceConfig) -> SourceConfig {
    generated.interval = settings.interval;
    generated.enabled = settings.enabled;
    generated.types = settings.types;
    generated.include_repo_items = settings.include_repo_items;
    generated.ignore_add.clone_from(&settings.ignore_add);
    generated.ignore_allow.clone_from(&settings.ignore_allow);
    generated.destinations.clone_from(&settings.destinations);
    generated
}

pub(crate) fn preview_syncs_for_settings(preview: &PreviewSnapshot, settings: &SourceConfig, global: &GlobalSettings, kind: SourceKind) -> bool {
    if !settings.effective_types(global).enabled(kind) {
        return false;
    }
    preview.view().kinds.iter().find(|view| view.kind == kind).is_some_and(|view| view.found.unwrap_or(0) > 0)
}

/// Save a reviewed location as a new source, after proving that what GitHub has, where it would go and the settings
/// are all as they were when the user looked. Plugins are approved only after the save, and only the reviewed ones.
#[allow(clippy::too_many_arguments)]
fn save_source(
    engine: &mut Engine,
    cfg: &mut Config,
    store: Option<&SettingsSource>,
    (portable_mode, skills_dir): (bool, &PathBuf),
    input: &DraftInput,
    reviewed: &PreviewSnapshot,
    settings: &SourceConfig,
    approve_plugins: bool,
    cancel: &AtomicBool,
) -> Result<Answer, EngineError> {
    let reviewed_location = preview_with_settings(reviewed.location(), settings, cfg.global());
    if let Some(id) = already_added(cfg, &reviewed_location) {
        return Err(EngineError::Failed(duplicate_source_message(&id)));
    }
    if engine.preview_location_with_settings(cfg, &input.text, false, settings, cancel)? != reviewed_location {
        return Err(EngineError::Failed("What GitHub has, or where it would go, changed since the preview. Preview the source again.".into()));
    }
    // A record left on this PC under one of the new lane IDs would be taken over by the new source.
    for id in KINDS.into_iter().filter_map(|kind| reviewed_location.source.lanes.id(kind)) {
        engine.check_fresh_id(id)?;
    }
    let store = store.ok_or_else(|| EngineError::Failed("The settings folder is unavailable.".into()))?;
    let active = store.load(portable_mode, true, true).map_err(EngineError::Failed)?;
    if !active.is_some_and(|s| s.config == *cfg && s.portable == portable_mode && s.skills_dir == *skills_dir) {
        return Err(EngineError::Failed("The settings changed. Preview the source again.".into()));
    }
    let source = reviewed_location.source.clone();
    let mut after = cfg.clone();
    after.add_source_config(source.clone()).map_err(EngineError::Failed)?;
    if cancel.load(Ordering::Acquire) {
        return Err(EngineError::Failed("Adding the source was cancelled.".into()));
    }
    store.save(cfg, &after, portable_mode).map_err(EngineError::Failed)?;
    let approved = if approve_plugins && !previewed_plugins(&reviewed_location).is_empty() {
        engine
            .approve_location_plugins(&after, &source.id, &reviewed_location)
            .map_err(|e| format!("The source was saved, but its plugins could not be approved: {e}"))
    } else {
        Ok(())
    };
    *cfg = after;
    Ok(Answer::SourceSaved { source, approved })
}

/// The lanes of a source to let go of: every type that syncs, and every type that is off but still has items on record.
pub(crate) fn removal_lanes(engine: &Engine, cfg: &Config, source: &SourceConfig) -> Result<Vec<(String, SourceKind)>, String> {
    let file = engine.paths().state_file();
    let state = State::load_sources_with(&file, false).map(|loaded| loaded.state).map_err(|e| format!("cannot read {}: {e}", file.display()))?;
    let recorded = |id: &str| state.source_ids().any(|s| s == id);
    Ok(KINDS.into_iter().filter_map(|kind| source.lanes.id(kind).filter(|id| cfg.find(id).is_some() || recorded(id)).map(|id| (id.to_owned(), kind))).collect())
}

/// Let go of a whole source, lane by lane. Plugins go first: when an uninstall fails, nothing else has been let go of
/// and the source stays. `delete_skills` applies to the skills lane only. The caller removes the source from the
/// settings afterwards.
pub(crate) fn remove_whole_source(
    engine: &mut Engine,
    cfg: &Config,
    lanes: &[(String, SourceKind)],
    delete_skills: bool,
    uninstall_plugins: bool,
) -> Result<Vec<(String, SourceKind, RemoveReport)>, EngineError> {
    let plugins_first = lanes.iter().filter(|(_, k)| *k == SourceKind::Plugins).chain(lanes.iter().filter(|(_, k)| *k != SourceKind::Plugins));
    let mut reports = Vec::new();
    for (id, kind) in plugins_first {
        let report = if *kind == SourceKind::Plugins && uninstall_plugins {
            engine.remove_source_with_plugins(cfg, id, &AtomicBool::new(false))?
        } else {
            remove_source(engine, cfg, id, delete_skills && *kind == SourceKind::Skills)?
        };
        reports.push((id.clone(), *kind, report));
    }
    Ok(reports)
}

pub(crate) fn remove_source(engine: &mut Engine, cfg: &Config, id: &str, delete_skills: bool) -> Result<RemoveReport, EngineError> {
    if let Some(source) = cfg.find(id) {
        if delete_skills && source.kind != SourceKind::Skills {
            return Err(EngineError::Failed("--delete-skills is only for a Skills source. Remove this source without it to keep its files.".into()));
        }
    }
    engine.remove_source(cfg, id, delete_skills)
}

impl Job {
    pub fn check_source(id: String) -> Self {
        Self::Check(Some(CheckTarget::Source(id)))
    }

    pub fn check_lane(id: String) -> Self {
        Self::Check(Some(CheckTarget::Lane(id)))
    }

    pub fn shows_work(&self) -> bool {
        !matches!(self, Job::LoadSettings | Job::Look | Job::Flush | Job::Plan | Job::Diff { .. } | Job::PreviewSource(_) | Job::SaveSource(..))
    }

    fn target(&self) -> Option<&str> {
        match self {
            Job::Check(Some(target)) => Some(target.id()),
            Job::DeleteGone(id, _)
            | Job::Resolve { repo: id, .. }
            | Job::ResolvePlugin { repo: id, .. }
            | Job::Remove { repo: id, .. }
            | Job::Diff { repo: id, .. } => Some(id),
            _ => None,
        }
    }

    /// The user asked for it, so they are told how it went.
    fn by_user(&self) -> bool {
        matches!(self, Job::Check(_) | Job::AppUpdate(_) | Job::Resolve { .. } | Job::ResolvePlugin { .. } | Job::DeleteGone(..) | Job::Remove { .. })
    }

    fn update_request(&self) -> Option<Request> {
        match self {
            Self::AppUpdate(action) => Some(Request::Manual(*action)),
            Self::ScheduledUpdate => Some(Request::Scheduled),
            Self::InstallOnQuit { .. } => Some(Request::Quit),
            _ => None,
        }
    }
}

/// Applied at every settings handoff while queued, and again against the worker's reload before starting.
fn check_still_current(target: &CheckTarget, before: &Config, after: &Config) -> bool {
    let active = |cfg: &Config| cfg.repos().iter().any(|r| target.includes(r));
    let id = target.id();
    active(before)
        && active(after)
        && before.lanes_of(id) == after.lanes_of(id)
        && before.find_source(id).zip(after.find_source(id)).is_some_and(|(old, new)| {
            old.id == new.id && old.effective_policy(before.global()).is_ok_and(|policy| new.effective_policy(after.global()) == Ok(policy))
        })
}

/// Where settings live. Portable companion files are probed on the worker; local config is loaded there at start
/// and when falling back from portable mode, while its existing folder notification remains unchanged.
#[derive(Clone, Debug)]
pub struct SettingsSource {
    pub local_file: PathBuf,
    pub executable_dir: PathBuf,
}

impl SettingsSource {
    pub fn new(local_file: PathBuf, executable_dir: PathBuf) -> SettingsSource {
        SettingsSource { local_file, executable_dir }
    }

    fn load(&self, portable_mode: bool, force_local: bool, probe_portable: bool) -> Result<Option<LoadedSettings>, String> {
        if probe_portable {
            if let Some(config) = crate::portable::load_sources(&self.executable_dir)? {
                let profile = std::env::var_os("USERPROFILE").map(PathBuf::from);
                let skills_dir = crate::portable::resolve_skills_dir(&config, std::env::var_os("TSS_SKILLS_DIR").as_deref(), profile.as_deref(), |name| {
                    std::env::var_os(name).map(|value| value.to_string_lossy().into_owned())
                })?;
                return Ok(Some(LoadedSettings { config, skills_dir, portable: true, first_run: !self.local_file.exists(), local_stamp: None }));
            }
        }

        if !force_local && !portable_mode {
            return Ok(None);
        }

        let local_stamp = crate::engine::stamp_of(&self.local_file);
        let config = Config::load_sources(&self.local_file)?;
        let skills_dir = Paths::skills_dir(&config);
        Ok(Some(LoadedSettings { config, skills_dir, portable: false, first_run: !self.local_file.exists(), local_stamp }))
    }

    fn save(&self, before: &Config, after: &Config, portable_mode: bool) -> Result<(), String> {
        if before.app_update != after.app_update {
            let active = self.load(portable_mode, true, true)?.ok_or("cannot locate the active settings")?;
            if active.portable != portable_mode {
                return Err("settings changed since they were loaded; reload before saving".into());
            }
            Locations { home: self.local_file.parent().ok_or("cannot locate the settings folder")?, dir: &self.executable_dir, skills: &active.skills_dir }
                .check()?;
        }
        if portable_mode {
            crate::portable::save_changes(&self.executable_dir, before, after).map(|_| ())
        } else {
            if crate::portable::load_sources(&self.executable_dir)?.is_some() {
                return Err("portable settings appeared since the local settings were loaded; reload before saving".into());
            }
            after.save_if_unchanged(&self.local_file, before)
        }
    }
}

#[derive(Clone, Debug)]
pub struct LoadedSettings {
    pub config: Config,
    pub skills_dir: PathBuf,
    pub portable: bool,
    pub first_run: bool,
    pub local_stamp: Option<Stamp>,
}

impl LoadedSettings {
    pub(crate) fn matches_local_file(&self, path: &std::path::Path) -> bool {
        self.portable || self.local_stamp == crate::engine::stamp_of(path)
    }
}

#[derive(Debug)]
pub struct SettingsOutcome {
    pub first_run: bool,
    pub result: Result<LoadedSettings, String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SaveIntent {
    CheckNewLanes,
    SaveOnly,
}

#[derive(Clone, Debug)]
pub struct ConfigSave {
    pub before: Config,
    pub after: Config,
    pub portable: bool,
    pub revert_on_failure: bool,
    intent: SaveIntent,
    /// The destination a destination edit changes: the worker refuses the save when it gives it a new problem.
    dest: Option<String>,
}

#[derive(Clone, Debug)]
pub struct ConfigSaveOutcome {
    pub before: Config,
    /// What was saved: the settings asked for, with any lane the worker had to give a fresh ID.
    pub after: Config,
    /// The settings the window asked to save, which it is showing.
    pub requested: Config,
    pub revert_on_failure: bool,
    pub result: Result<(), String>,
    intent: SaveIntent,
}

impl ConfigSave {
    pub(crate) fn outcome(self, result: Result<(), String>) -> ConfigSaveOutcome {
        let requested = self.after.clone();
        self.outcome_of(requested, result)
    }

    fn outcome_of(self, requested: Config, result: Result<(), String>) -> ConfigSaveOutcome {
        ConfigSaveOutcome { before: self.before, after: self.after, requested, revert_on_failure: self.revert_on_failure, result, intent: self.intent }
    }
}

/// One job for the worker, with the settings it runs against. Settings that change while it runs are only used by
/// the jobs after it; changing them queues a `Plan`, so the next wake-up is always worked out with the newest.
#[derive(Clone, Debug)]
pub struct Order {
    pub job: Job,
    pub cfg: Config,
    pub skills_dir: PathBuf,
    pub settings_source: Option<SettingsSource>,
    pub portable_mode: bool,
    pub settings_initialized: bool,
    pub reload_settings: bool,
    pub config_saves: Vec<ConfigSave>,
    /// List the destinations with their folders and problems. It reads the disk, so a poll never does.
    pub list_destinations: bool,
    plugin_rows: Vec<String>,
    update_generation: u64,
    /// Run it as background work: lower CPU, I/O and memory priority, so it never gets in the way.
    pub background: bool,
}

#[derive(Debug)]
pub enum Answer {
    Started(StartupReport),
    Looked(VerifyReport),
    /// Per-lane outcomes retain any sign-in reasons Engine attached to the check failures.
    Checked {
        verified: Option<VerifyReport>,
        sync: SyncReport,
    },
    SettingsLoaded,
    SourcePreview(Arc<PreviewSnapshot>),
    SourceSaved {
        source: SourceConfig,
        approved: Result<(), String>,
    },
    Resolved(ResolveReport),
    PluginResolved(RepoReport),
    Removed {
        source: String,
        label: String,
        lanes: Vec<(String, SourceKind, RemoveReport)>,
    },
    Diffed(DiffReport),
    Flushed,
    Planned,
    AppUpdate(String),
}

#[derive(Debug)]
pub struct UpdateState {
    generation: u64,
    clock: Option<ClockState>,
    staged: Option<crate::release::Version>,
    status: Option<Result<String, String>>,
    disk: Option<Result<String, String>>,
    restart: Option<Result<VerifiedTray, String>>,
}

impl UpdateState {
    /// The tray a successful install put in place, held and proven, or why it could not be: see [`Settled::restart`].
    pub fn take_restart(&mut self) -> Option<Result<VerifiedTray, String>> {
        self.restart.take()
    }
}

/// What one destination other than Copilot has on record for one Skills lane.
#[derive(Debug, Default)]
pub struct CopyRecord {
    pub dest: String,
    pub lane: String,
    pub last_check: Option<UnixSecs>,
    pub kept: Vec<String>,
    pub facts: Vec<SkillFacts>,
}

/// What the worker sends back: the answer, and what the engine knows now.
#[derive(Debug)]
pub struct Done {
    pub job: Job,
    /// Carries Engine's sign-in reasons in a job error or in the per-lane outcomes inside an answer.
    pub result: Result<Answer, EngineError>,
    pub next_wake: Option<UnixSecs>,
    pub last_checks: Vec<(String, UnixSecs)>,
    pub kept: Vec<(String, Vec<String>)>,
    /// What the record says about each repository's skills.
    pub facts: Vec<(String, Vec<SkillFacts>)>,
    pub plugin_records: Vec<(String, Vec<Row>)>,
    /// Whether the last listing of each repository had no skills in it at all.
    pub lists_nothing: Vec<(String, bool)>,
    /// Whether each repository was found to need the token. This is the last known access, not a new sign-in failure.
    pub private: Vec<(String, bool)>,
    /// What each other destination's record says about the Skills lanes it receives or still holds.
    pub copy_records: Vec<CopyRecord>,
    /// The stamp of `state.json` as this job left it.
    pub stamp: Option<Stamp>,
    /// Settings loaded before a startup, poll, check or window-open reload.
    pub settings: Option<SettingsOutcome>,
    /// Settings saves completed with this order.
    pub config_saves: Vec<ConfigSaveOutcome>,
    /// Whether this order checked for portable companions.
    pub settings_checked: bool,
    /// The display cache, read when the app starts.
    pub seen: Option<std::collections::BTreeMap<String, crate::seen::Seen>>,
    pub update: Option<UpdateState>,
    /// The destinations as Settings shows them, when the order asked for them.
    pub destinations: Option<Listed>,
}

/// The destinations as the worker listed them, and the settings it listed them from.
pub type Listed = (Config, Vec<crate::destination::DestinationInfo>);

pub const STILL_SAVING: &str = "Settings are still being saved. Try again in a moment.";
pub const CHECK_RUNNING: &str = "A check is running. Try again when it finishes.";

/// Runs one order. Called on the worker thread, which owns the engine.
/// Where the worker gave a lane a fresh ID while saving (`asked` became `saved`), give the same lane in `target` that
/// ID too, as long as it still has the ID that was asked for.
fn carry_lane_ids(asked: &Config, saved: &Config, target: &mut Config) {
    let mut moves = Vec::new();
    for source in saved.sources() {
        let Some(old) = asked.sources().iter().find(|s| s.id == source.id) else { continue };
        for kind in KINDS {
            if let (Some(from), Some(to)) = (old.lanes.id(kind), source.lanes.id(kind))
                && from != to
                && target.sources().iter().any(|s| s.id == source.id && s.lanes.id(kind) == Some(from))
            {
                moves.push((source.id.clone(), kind, to.to_owned()));
            }
        }
    }
    if moves.is_empty() {
        return;
    }
    target.edit(|list, _| {
        for (id, kind, lane) in moves {
            if let Some(s) = list.iter_mut().find(|s| s.id == id) {
                s.lanes = std::mem::take(&mut s.lanes).with(kind, lane);
            }
        }
    });
}

pub fn perform(engine: &mut Engine, order: &Order, cancel: &AtomicBool) -> Done {
    perform_with_updates(engine, order, cancel, None, crate::interval::now_secs())
}

pub(crate) fn perform_with_updates(engine: &mut Engine, order: &Order, cancel: &AtomicBool, mut updates: Option<&mut Updates>, now: UnixSecs) -> Done {
    let mut config_saves = Vec::with_capacity(order.config_saves.len());
    let mut cfg = order.cfg.clone();
    let mut renamed: Vec<(Config, Config)> = Vec::new();
    for save in &order.config_saves {
        let mut save = save.clone();
        let requested = save.after.clone();
        for (asked, saved) in &renamed {
            carry_lane_ids(asked, saved, &mut save.before);
            carry_lane_ids(asked, saved, &mut save.after);
        }
        let carried = save.after.clone();
        let checked = save.dest.as_deref().map_or(Ok(()), |dest| crate::engine::check_destination_change(engine.paths(), &save.before, &save.after, dest));
        let lanes = checked.and_then(|()| match save.intent {
            SaveIntent::CheckNewLanes => engine.fresh_lane_ids(&save.before, &mut save.after),
            SaveIntent::SaveOnly => Ok(()),
        });
        let result = lanes.and_then(|()| {
            order
                .settings_source
                .as_ref()
                .map_or_else(|| Err("the settings folder is unavailable".to_string()), |source| source.save(&save.before, &save.after, save.portable))
        });
        if result.is_ok() && save.after != carried {
            renamed.push((carried, save.after.clone()));
        }
        config_saves.push(save.outcome_of(requested, result));
    }
    for (requested, saved) in &renamed {
        carry_lane_ids(requested, saved, &mut cfg);
    }

    let update_request = order.job.update_request();
    let target = order.job.target();
    let explicit_check = matches!(order.job, Job::Check(_)) || target.is_some() || update_request.is_some();
    let probe_portable = !order.settings_initialized || order.portable_mode || order.reload_settings || explicit_check;
    let loads_settings = order.job == Job::LoadSettings
        || (!order.settings_initialized && order.job == Job::Startup)
        || update_request.is_some()
        || target.is_some()
        || (probe_portable && (matches!(order.job, Job::Poll | Job::Check(_)) || order.reload_settings));
    let force_local = target.is_some()
        || order.reload_settings
        || update_request.is_some()
        || (!order.settings_initialized && matches!(order.job, Job::LoadSettings | Job::Startup));
    let mut skills_dir = order.skills_dir.clone();
    let portable_mode = order.portable_mode;
    let mut settings = None;
    let mut settings_error = None;
    if loads_settings {
        if let Some(source) = &order.settings_source {
            let first_run = !source.local_file.exists();
            match source.load(portable_mode, force_local, probe_portable) {
                Ok(Some(loaded)) => {
                    cfg = loaded.config.clone();
                    skills_dir = loaded.skills_dir.clone();
                    settings = Some(SettingsOutcome { first_run: loaded.first_run, result: Ok(loaded) });
                }
                Ok(None) => {}
                Err(error) => {
                    settings_error = Some(error.clone());
                    settings = Some(SettingsOutcome { first_run, result: Err(error) });
                }
            }
        }
    }
    let moved = skills_dir != order.skills_dir;
    let reload_only = order.job == Job::LoadSettings || (order.job == Job::Plan && order.reload_settings);
    let skip_for_folder_change = moved && matches!(order.job, Job::Poll | Job::Check(_));
    if update_request.is_none() && settings_error.is_none() && !skip_for_folder_change && !reload_only && engine.paths().skills != skills_dir {
        engine.set_skills_dir(skills_dir.clone());
    }

    let mut update_status = None;
    let mut disk = None;
    let mut restart = None;
    let source = order.settings_source.as_ref();
    if let Some(store) = source {
        let shared = settings.as_ref().and_then(|s| s.result.as_ref().ok()).map_or(portable_mode, |s| s.portable);
        engine.settings_at(store.executable_dir.clone(), shared);
    }
    if let Some(worker) = updates.as_deref_mut() {
        worker.reset_if_changed(order.update_generation, cfg.app_update);
        if settings_error.is_none() {
            if let Some(source) = source {
                let loc = Locations { home: &engine.paths().home, dir: &source.executable_dir, skills: &skills_dir };
                if order.reload_settings {
                    disk = Some(loc.check().and_then(|()| worker.disk_status(loc.dir)));
                }
                if order.job == Job::Startup {
                    if let Err(e) = worker.initialize(&loc) {
                        update_status = Some(Err(e));
                    }
                } else if order.reload_settings && worker.clock.is_none() && order.job == Job::Plan {
                    // A previously unreadable clock can be repaired and loaded without restarting.
                    if let Err(e) = worker.initialize(&loc) {
                        update_status = Some(Err(e));
                    }
                }
            }
        }
    }
    let result = if let Some(error) = settings_error {
        Err(EngineError::Failed(error))
    } else if let Some(request) = update_request {
        let mut run = || -> Result<String, String> {
            let source = source.ok_or("cannot locate the installation folder")?;
            let worker = updates.as_deref_mut().ok_or("the app update worker is unavailable")?;
            let loaded_portable = settings.as_ref().and_then(|s| s.result.as_ref().ok()).is_some_and(|s| s.portable);
            if !matches!(request, Request::Manual(_)) && (cfg.app_update != order.cfg.app_update || moved || loaded_portable != order.portable_mode) {
                return Ok("App update settings changed; the schedule will use the new settings.".into());
            }
            let loc = Locations { home: &engine.paths().home, dir: &source.executable_dir, skills: &skills_dir };
            let confirm = || {
                if config_saves.iter().any(|s| s.result.is_err()) {
                    return Err("settings could not be saved; app update cancelled".into());
                }
                let active = source.load(loaded_portable, true, true)?.ok_or("cannot reload app update settings")?;
                if active.skills_dir != skills_dir || active.portable != loaded_portable {
                    return Err("the active settings folder changed; check again".into());
                }
                if !matches!(request, Request::Manual(_)) && (!active.config.app_update.enabled || active.config.app_update != cfg.app_update) {
                    return Err("app update settings changed; automatic installation cancelled".into());
                }
                if matches!(order.job, Job::InstallOnQuit { before } if Instant::now() >= before) {
                    return Err("the clean Quit timed out before replacement; neither program was installed".into());
                }
                Ok(())
            };
            let result = worker.run(&loc, request, cfg.app_update, now, cancel, &confirm);
            let installed = worker.take_restart();
            if result.is_ok() {
                restart = installed;
            }
            disk = Some(loc.check().and_then(|()| worker.disk_status(loc.dir)));
            result
        };
        run().map(Answer::AppUpdate).map_err(EngineError::Failed)
    } else if target.is_some_and(|id| {
        moved
            || if let Job::Check(Some(selected)) = &order.job {
                !check_still_current(selected, &order.cfg, &cfg)
            } else if matches!(order.job, Job::Remove { .. }) {
                order.cfg.find_source(id).is_none() || cfg.find_source(id) != order.cfg.find_source(id)
            } else {
                order.cfg.find(id).is_none() || cfg.find(id) != order.cfg.find(id)
            }
    }) {
        Err(EngineError::Failed("The source changed. Choose the source you want again.".into()))
    } else if reload_only || skip_for_folder_change {
        Ok(Answer::SettingsLoaded)
    } else {
        match &order.job {
            Job::LoadSettings => Ok(Answer::SettingsLoaded),
            Job::Startup => engine.startup(&cfg).map(Answer::Started),
            Job::Look => engine.verify(&cfg, Access::ReadOnly).map(Answer::Looked),
            Job::PreviewSource(input) => engine
                .preview_location_with_settings(&cfg, &input.text, false, &input.settings, cancel)
                .map(|preview| Answer::SourcePreview(Arc::new(PreviewSnapshot::new(preview)))),
            Job::SaveSource(input, reviewed, settings, approve) => {
                save_source(engine, &mut cfg, source, (portable_mode, &skills_dir), input, reviewed, settings, *approve, cancel)
            }
            Job::Poll => {
                engine.retain_plugin_attention_rows(&order.plugin_rows);
                engine.sync(&cfg, &Which::Due, &SyncOptions::default(), cancel).map(|sync| Answer::Checked { verified: None, sync })
            }
            Job::Check(target) => engine.verify_scoped(&cfg, Access::Write, target.as_ref()).and_then(|verified| {
                let which = target.clone().map_or(Which::All, Which::Selected);
                let sync = engine.sync(&cfg, &which, &SyncOptions::default(), cancel)?;
                Ok(Answer::Checked { verified: Some(verified), sync })
            }),
            Job::Resolve { repo, skill, how, copy } => copy
                .still_same(&cfg, repo)
                .and_then(|()| {
                    if copy.is_copilot() {
                        engine.resolve(&cfg, repo, skill, *how, cancel)
                    } else {
                        engine.resolve_at(&cfg, &copy.dest, repo, skill, *how, cancel)
                    }
                })
                .map(Answer::Resolved),
            Job::ResolvePlugin { repo, choice } => engine.resolve_plugin(&cfg, repo, choice, cancel).map(Answer::PluginResolved),
            Job::DeleteGone(id, copy) => copy.still_same(&cfg, id).and_then(|()| {
                let confirm_destination = (!copy.is_copilot()).then(|| copy.dest.clone());
                let opts = SyncOptions { ignore_etag: true, confirm_mass_delete: true, confirm_destination, ..SyncOptions::default() };
                engine.sync(&cfg, &Which::One(id.clone()), &opts, cancel).map(|sync| Answer::Checked { verified: None, sync })
            }),
            Job::Remove { repo, delete_skills } => (|| {
                let whole = cfg.find_source(repo).ok_or_else(|| EngineError::Failed("The source changed. Choose the source you want again.".into()))?;
                let lanes = removal_lanes(engine, &cfg, whole).map_err(EngineError::Failed)?;
                if *delete_skills && !lanes.iter().any(|(_, k)| *k == SourceKind::Skills) {
                    return Err(EngineError::Failed(
                        "Only a source with skills can delete them. Remove this source without deleting to keep its files.".into(),
                    ));
                }
                let id = whole.id.clone();
                let label = source_label(whole);
                let lanes = remove_whole_source(engine, &cfg, &lanes, *delete_skills, false)?;
                Ok(Answer::Removed { source: id, label, lanes })
            })(),
            Job::Diff { repo, skill, preview, copy } => copy
                .still_same(&cfg, repo)
                .and_then(|()| match (*preview, copy.is_copilot()) {
                    (false, true) => engine.diff(&cfg, repo, skill, cancel),
                    (true, true) => engine.preview(&cfg, repo, skill, cancel),
                    (false, false) => engine.diff_at(&cfg, &copy.dest, repo, skill, cancel),
                    (true, false) => engine.preview_at(&cfg, &copy.dest, repo, skill, cancel),
                })
                .map(Answer::Diffed),
            Job::Flush => engine.flush().map(|()| Answer::Flushed),
            Job::Plan => Ok(Answer::Planned),
            Job::AppUpdate(_) | Job::ScheduledUpdate | Job::InstallOnQuit { .. } => unreachable!("release jobs are handled separately"),
        }
    };
    let reported = || {
        cfg.repos().iter().filter(|r| match &order.job {
            Job::Check(Some(target)) => matches!(result, Ok(Answer::Checked { .. })) && target.includes(r),
            _ => true,
        })
    };
    Done {
        job: order.job.clone(),
        next_wake: engine.next_wake(&cfg),
        last_checks: reported().filter_map(|r| engine.last_check(&r.id).map(|at| (r.id.clone(), at))).collect(),
        kept: reported().map(|r| (r.id.clone(), engine.kept(&r.id))).collect(),
        facts: reported().filter(|r| r.kind != SourceKind::Plugins).map(|r| (r.id.clone(), engine.facts(&r.id))).collect(),
        plugin_records: if matches!(result, Ok(Answer::Started(_) | Answer::Looked(_) | Answer::Checked { .. } | Answer::PluginResolved(_))) {
            reported()
                .filter(|r| r.kind == SourceKind::Plugins)
                .map(|r| (r.id.clone(), engine.plugin_record(r).map(recorded_plugin_rows).unwrap_or_default()))
                .collect()
        } else {
            Vec::new()
        },
        lists_nothing: reported().map(|r| (r.id.clone(), engine.lists_nothing(&r.id))).collect(),
        private: reported().map(|r| (r.id.clone(), engine.needs_token(&r.id))).collect(),
        copy_records: reported()
            .filter(|r| r.kind != SourceKind::Plugins)
            .flat_map(|r| other_destinations(&cfg).map(move |dest| (r, dest)))
            .filter_map(|(r, dest)| {
                // A copy that is neither delivered nor recorded has nothing to show; an unloaded slot reads nothing.
                let delivered = cfg.delivers(&r.id, dest, r.kind);
                let last_check = engine.last_check_at(dest, &r.id);
                let kept = engine.kept_at(dest, &r.id);
                let facts = engine.facts_at(dest, &r.id);
                let shown = delivered || last_check.is_some() || !kept.is_empty() || !facts.is_empty();
                shown.then(|| CopyRecord { lane: r.id.clone(), dest: dest.to_owned(), last_check, kept, facts })
            })
            .collect(),
        stamp: engine.state_stamp(),
        settings,
        config_saves,
        settings_checked: loads_settings && probe_portable,
        seen: (order.job == Job::Startup).then(|| crate::seen::load(&engine.paths().seen_file())),
        destinations: order.list_destinations.then(|| (cfg.clone(), crate::engine::destination_list(engine.paths(), &cfg))),
        result,
        update: updates.map(|u| UpdateState { generation: order.update_generation, clock: u.clock, staged: u.staged(), status: update_status, disk, restart }),
    }
}

/// What the window has to do after a job.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Settled {
    /// The engine let go of this repository: take it out of the settings.
    pub removed: Option<String>,
    /// How a job the user asked for went, for the status line.
    pub feedback: Option<String>,
    /// The state changed without the user, so what they were last told no longer holds.
    pub stale_feedback: bool,
    /// "Show changes" finished.
    pub diff: Option<Shown>,
    /// For Wiring: Engine's sign-in reason for another directly failed job, such as Resolve. Drafts, diffs and
    /// individual lane checks keep theirs with the corresponding result instead.
    pub need: Option<Need>,
    /// The tray may restart into an app update this job installed, if it installed one: the user asked for the
    /// install, or the schedule made it under the settings in use, and the app is not quitting.
    pub restart: bool,
}

/// What "Show changes" or Preview found for a skill, or why it could not be shown.
#[derive(Debug, PartialEq, Eq)]
pub struct Shown {
    request: u64,
    pub repo: String,
    pub skill: String,
    pub preview: bool,
    /// The copy that was compared.
    pub copy: CopyRef,
    pub result: Result<DiffReport, String>,
    /// For Wiring: Engine's sign-in reason if the remote comparison failed; the display text is unchanged.
    pub need: Option<Need>,
}

/// The source ID or the identity of the draft input, stable across retries of that input.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SignInTarget {
    Source(String),
    Draft { ticket: u64, revision: u64 },
}

/// The failure that may open a wizard, and enough context to request a safe follow-up.
#[derive(Debug)]
pub struct SignInCandidate {
    pub target: SignInTarget,
    pub need: Need,
    pub origin: ActionOrigin,
    pub installed_source_preview: bool,
    pub own_recheck: bool,
    retry: SignInRetry,
}

impl SignInCandidate {
    fn new(target: SignInTarget, need: Need, trigger: JobTrigger, retry: SignInRetry) -> Self {
        let installed_source_preview = matches!(retry, SignInRetry::Diff { preview: true, .. });
        Self { target, need, origin: trigger.origin, installed_source_preview, own_recheck: trigger.own_recheck, retry }
    }
}

#[derive(Debug)]
enum SignInRetry {
    Draft(Arc<DraftInput>),
    Source { config: SourceConfig, scope: Option<CheckTarget>, on_board: bool },
    Diff { lane: RepoConfig, skill: String, preview: bool, copy: CopyRef, request: u64 },
}

#[derive(Debug)]
struct LatestSignIn {
    candidate: Arc<SignInCandidate>,
    taken: bool,
}

#[derive(Clone, Copy, Default)]
pub struct SignInUiFacts {
    pub window_open: bool,
    pub visible: bool,
    pub minimized: bool,
    pub foreground_is_owner: bool,
    pub dialog_open: bool,
    pub menu_open: bool,
    pub startup_offer_open_or_pending: bool,
}

impl SignInUiFacts {
    pub fn window_in_front(self) -> bool {
        self.window_open && self.visible && !self.minimized && self.foreground_is_owner
    }
}

/// Live window facts to sample just before deciding whether to open the wizard.
#[derive(Clone, Copy, Debug)]
pub struct SignInUi {
    pub window_open: bool,
    pub window_in_front: bool,
    pub dialog_or_menu_open: bool,
    pub startup_offer_open_or_pending: bool,
}

impl SignInUi {
    pub fn for_auto_open(leaving: bool, sample: impl FnOnce() -> SignInUiFacts) -> Option<Self> {
        (!leaving).then(|| {
            let facts = sample();
            Self {
                window_open: facts.window_open,
                window_in_front: facts.window_in_front(),
                dialog_or_menu_open: facts.dialog_open || facts.menu_open,
                startup_offer_open_or_pending: facts.startup_offer_open_or_pending,
            }
        })
    }
}

pub fn shown_sign_in_key(key: Option<AutoOpenKey<SignInTarget>>, shown: bool) -> Option<AutoOpenKey<SignInTarget>> {
    key.filter(|_| shown)
}

/// What the dialog did before it closed, without any UI state or credential values.
#[derive(Clone, Copy, Debug)]
pub struct SignInCompletion {
    pub signed_in: bool,
    pub token_saved: bool,
    pub token_removed: bool,
    pub recheck: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SignInRecheck {
    FailedJob,
    Settings,
}

/// Returns whether credentials changed and what to recheck. A write counts even if the user closed the wizard early.
pub fn after_sign_in(result: SignInCompletion, has_candidate: bool) -> (bool, Option<SignInRecheck>) {
    let changed = result.signed_in || result.token_saved || result.token_removed;
    let recheck = if has_candidate { result.recheck.then_some(SignInRecheck::FailedJob) } else { result.signed_in.then_some(SignInRecheck::Settings) };
    (changed, recheck)
}

#[derive(Clone, Copy, Debug)]
struct JobTrigger {
    origin: ActionOrigin,
    own_recheck: bool,
    revision: u64,
}

impl JobTrigger {
    const fn new(origin: ActionOrigin) -> Self {
        Self { origin, own_recheck: false, revision: 0 }
    }

    fn merge(&mut self, other: Self) {
        fn rank(origin: ActionOrigin) -> (bool, bool) {
            // Ask the frozen rule about the origin alone, with all other gates open.
            let foreground = signin::auto_open(AutoOpenFacts {
                origin,
                need: Some(NeedKind::TokenRefused),
                target_current: true,
                window_open: true,
                window_in_front: true,
                dialog_or_menu_open: false,
                quitting: false,
                startup_offer_open_or_pending: false,
                already_opened: false,
                installed_source_preview: false,
                own_recheck: false,
            })
            .is_ok();
            (foreground, origin != ActionOrigin::Other)
        }
        if self.origin != other.origin && rank(other.origin) > rank(self.origin) {
            self.origin = other.origin;
        }
        self.own_recheck |= other.own_recheck;
    }
}

/// Keep the existing read-only job queue surface. All mutations move the job and its trigger together.
#[derive(Debug, Default)]
struct JobQueue {
    jobs: VecDeque<Job>,
    triggers: VecDeque<JobTrigger>,
}

impl std::ops::Deref for JobQueue {
    type Target = VecDeque<Job>;

    fn deref(&self) -> &Self::Target {
        &self.jobs
    }
}

impl JobQueue {
    fn insert(&mut self, at: usize, job: Job, trigger: JobTrigger) {
        self.jobs.insert(at, job);
        self.triggers.insert(at, trigger);
    }

    fn pop_front(&mut self) -> Option<(Job, JobTrigger)> {
        Some((self.jobs.pop_front()?, self.triggers.pop_front().expect("job trigger")))
    }

    fn retain(&mut self, mut keep: impl FnMut(&Job, JobTrigger) -> bool) {
        self.jobs.retain(|job| {
            let trigger = self.triggers.pop_front().expect("job trigger");
            if keep(job, trigger) {
                self.triggers.push_back(trigger);
                true
            } else {
                false
            }
        });
    }

    fn clear(&mut self) {
        self.jobs.clear();
        self.triggers.clear();
    }
}

/// The state the UI thread keeps.
#[derive(Debug)]
pub struct App {
    pub board: Board,
    cfg: Config,
    skills_dir: PathBuf,
    settings_source: Option<SettingsSource>,
    portable_mode: bool,
    settings_initialized: bool,
    reload_settings_pending: bool,
    portable_probe_pending: bool,
    config_saves: Vec<ConfigSave>,
    draft: Option<SourceDraft>,
    next_ticket: u64,
    next_request: u64,
    queue: JobQueue,
    busy: Option<(Job, JobTrigger)>,
    finished_origin: ActionOrigin,
    draft_revision: u64,
    diff_request: Option<u64>,
    latest_sign_in: Option<LatestSignIn>,
    credential_generation: u64,
    auto_opened: Vec<AutoOpenKey<SignInTarget>>,
    next_wake: Option<UnixSecs>,
    update_clock: Option<ClockState>,
    update_hold: UnixSecs,
    update_generation: u64,
    staged_for_quit: Option<crate::release::Version>,
    app_disk: String,
    pub app_update_status: String,
    /// No timer-driven job starts before this.
    not_before: UnixSecs,
    /// Jobs in a row that failed as a whole.
    failures: u32,
    started: bool,
    /// When the timer was last set to fire.
    armed: Option<UnixSecs>,
    /// Windows started the app at sign-in, and its first look, still to come, is background work.
    at_sign_in: bool,
    /// Started at sign-in, the first look waits for the timer, or for the user to come.
    sign_in_wait: Option<JobTrigger>,
    quitting: bool,
    state_stamp: Option<Stamp>,
    /// Said on the status line when the first look is done: this tray restarted into the update the one before it
    /// installed.
    restart_note: Option<String>,
    /// The next order that may read the disk lists the destinations again.
    destinations_wanted: bool,
    /// The destinations as the worker last listed them, with their folders and problems, and the settings it listed.
    destinations: Option<Listed>,
    /// The order the worker is running carries settings saves.
    saves_sent: bool,
}

impl App {
    /// Startup is the first job.
    pub fn new(cfg: Config, skills_dir: PathBuf) -> App {
        let mut queue = JobQueue::default();
        queue.insert(0, Job::Startup, JobTrigger::new(ActionOrigin::Startup));
        App {
            board: Board::new(),
            cfg,
            skills_dir,
            settings_source: None,
            portable_mode: false,
            settings_initialized: false,
            reload_settings_pending: false,
            portable_probe_pending: false,
            config_saves: Vec::new(),
            draft: None,
            next_ticket: 0,
            next_request: 0,
            queue,
            busy: None,
            finished_origin: ActionOrigin::Other,
            draft_revision: 0,
            diff_request: None,
            latest_sign_in: None,
            credential_generation: 0,
            auto_opened: Vec::new(),
            next_wake: None,
            update_clock: None,
            update_hold: 0,
            update_generation: 0,
            staged_for_quit: None,
            app_disk: String::new(),
            app_update_status: "Not checked in this session.".into(),
            not_before: 0,
            failures: 0,
            started: false,
            armed: None,
            at_sign_in: false,
            sign_in_wait: None,
            quitting: false,
            state_stamp: None,
            restart_note: None,
            destinations_wanted: false,
            destinations: None,
            saves_sent: false,
        }
    }

    pub fn cfg(&self) -> &Config {
        &self.cfg
    }

    /// The destinations Settings shows: as the worker last listed them, with their folders and problems, while the
    /// settings are the ones it listed; otherwise only what the settings say.
    pub fn destination_list(&self) -> Vec<crate::destination::DestinationInfo> {
        match &self.destinations {
            Some((cfg, list)) if *cfg == self.cfg => list.clone(),
            _ => self.cfg.destination_list(),
        }
    }

    /// Settings is shown: list the destinations again on the worker.
    pub fn list_destinations(&mut self) {
        self.destinations_wanted = true;
        self.want(Job::Plan);
    }

    pub fn draft(&self) -> Option<&SourceDraft> {
        self.draft.as_ref()
    }

    pub fn saving_source(&self) -> bool {
        matches!(self.busy(), Some(Job::SaveSource(..))) || self.draft.as_ref().is_some_and(|d| matches!(d.stage, DraftStage::Saving))
    }

    /// Preview a location the user typed. A malformed location is refused at once; a bare `owner/repo` that is already a
    /// source gets a draft for the refusal, but no worker job.
    pub fn preview_location(&mut self, text: &str, every: Option<Interval>) -> Result<u64, String> {
        if self.quitting || self.saving_source() {
            return Err("Cannot start another preview now.".into());
        }
        let location = Location::parse(text)?;
        let known = match location.target {
            Target::Bare => same_location(&self.cfg, &format!("{}/{}", location.owner, location.name), "", "").map(|old| old.id.clone()),
            _ => None,
        };
        self.dismiss_source();
        self.next_ticket += 1;
        self.next_request += 1;
        let settings = SourceConfig { interval: every, enabled: false, ..SourceConfig::default() };
        let input = Arc::new(DraftInput { ticket: self.next_ticket, request: self.next_request, text: text.trim().to_string(), settings: settings.clone() });
        let stage = match known {
            Some(id) => DraftStage::AlreadySetUp(id),
            None => DraftStage::Loading,
        };
        let read = matches!(stage, DraftStage::Loading);
        self.draft = Some(SourceDraft { input: input.clone(), settings, previous_preview: None, stage });
        if read {
            self.want_from(Job::PreviewSource(input), ActionOrigin::PreviewSource);
        }
        Ok(self.next_ticket)
    }

    /// Retry the current preview with its existing settings and retain any previous result as stale content.
    pub fn retry_source(&mut self, ticket: u64) -> Result<(), String> {
        if self.quitting || self.saving_source() {
            return Err("Cannot retry this preview now.".into());
        }
        let Some(draft) = self.draft.as_mut().filter(|d| d.input.ticket == ticket) else {
            return Err("This preview is no longer current.".into());
        };
        let previous_preview = match &draft.stage {
            DraftStage::Reviewed(preview) => Some(preview.clone()),
            _ => draft.previous_preview.clone(),
        };
        self.next_request += 1;
        let input = Arc::new(DraftInput { ticket, request: self.next_request, text: draft.input.text.clone(), settings: draft.settings.clone() });
        draft.input = input.clone();
        draft.previous_preview = previous_preview;
        draft.stage = DraftStage::Loading;
        self.queue.retain(|job, _| !matches!(job, Job::PreviewSource(_)));
        self.want_from(Job::PreviewSource(input), ActionOrigin::Retry);
        Ok(())
    }

    /// Change the location of an unsaved source while keeping its staged type, interval and folder choices.
    pub fn edit_draft_location(&mut self, ticket: u64, text: &str, every: Option<Interval>) -> Result<(), String> {
        if self.quitting || self.saving_source() {
            return Err("Cannot edit this preview now.".into());
        }
        let location = Location::parse(text)?;
        let Some(draft) = self.draft.as_mut().filter(|d| d.input.ticket == ticket) else {
            return Err("This preview is no longer current.".into());
        };
        let mut settings = draft.settings.clone();
        settings.id.clear();
        settings.repo = format!("{}/{}", location.owner, location.name);
        settings.branch.clear();
        settings.path.clear();
        settings.lanes = Default::default();
        settings.use_token = false;
        settings.enabled = false;
        settings.interval = every;
        let known = match location.target {
            Target::Bare => same_location(&self.cfg, &settings.repo, "", "").map(|old| old.id.clone()),
            _ => None,
        };
        self.next_request += 1;
        let input = Arc::new(DraftInput { ticket, request: self.next_request, text: text.trim().to_string(), settings: settings.clone() });
        draft.input = input.clone();
        self.draft_revision = self.draft_revision.wrapping_add(1);
        draft.settings = settings;
        draft.previous_preview = None;
        draft.stage = known.map_or(DraftStage::Loading, DraftStage::AlreadySetUp);
        self.queue.retain(|job, _| !matches!(job, Job::PreviewSource(_)));
        if matches!(draft.stage, DraftStage::Loading) {
            self.want_from(Job::PreviewSource(input), ActionOrigin::RepreviewDraft);
        }
        Ok(())
    }

    /// Edit an unsaved source. Folder rules and repository-specific-item choices rediscover the preview.
    pub fn edit_draft(&mut self, ticket: u64, change: impl FnOnce(&mut SourceConfig)) -> Result<bool, String> {
        if self.quitting || self.saving_source() {
            return Err("Cannot edit this preview now.".into());
        }
        let Some(draft) = self.draft.as_mut().filter(|d| d.input.ticket == ticket) else {
            return Err("This preview is no longer current.".into());
        };
        let before = draft.settings.clone();
        change(&mut draft.settings);
        if draft.settings == before {
            return Ok(false);
        }
        self.draft_revision = self.draft_revision.wrapping_add(1);
        draft.settings.effective_policy(self.cfg.global()).map_err(|why| capitalized(&why))?;

        let rediscover = draft.settings.ignore_add != before.ignore_add
            || draft.settings.ignore_allow != before.ignore_allow
            || draft.settings.include_repo_items != before.include_repo_items;
        if rediscover {
            let previous_preview = match &draft.stage {
                DraftStage::Reviewed(preview) => Some(preview.clone()),
                _ => draft.previous_preview.clone(),
            };
            self.next_request += 1;
            let input = Arc::new(DraftInput { ticket, request: self.next_request, text: draft.input.text.clone(), settings: draft.settings.clone() });
            draft.input = input.clone();
            draft.previous_preview = previous_preview;
            draft.stage = DraftStage::Loading;
            self.queue.retain(|job, _| !matches!(job, Job::PreviewSource(_)));
            self.want_from(Job::PreviewSource(input), ActionOrigin::RepreviewDraft);
        }
        Ok(true)
    }

    pub fn dismiss_source(&mut self) {
        if !self.saving_source() {
            self.draft = None;
            self.queue.retain(|job, _| !matches!(job, Job::PreviewSource(_)));
        }
    }

    /// Save the reviewed preview. `approve_plugins` approves the plugins it showed, after the save, and only those.
    pub fn confirm_source(&mut self, ticket: u64, approve_plugins: bool) -> Result<(), String> {
        let draft = self.draft.as_mut().filter(|d| !self.quitting && d.input.ticket == ticket).ok_or("This preview is no longer current.")?;
        let DraftStage::Reviewed(preview) = &draft.stage else { return Err("There is no finished preview to add.".into()) };
        if !KINDS.iter().any(|&kind| preview_syncs_for_settings(preview, &draft.settings, self.cfg.global(), kind)) {
            return Err("Nothing here would sync. Turn on an item type or change the folder rules.".into());
        }
        draft.settings.enabled = true;
        let job = Job::SaveSource(draft.input.clone(), preview.clone(), Box::new(draft.settings.clone()), approve_plugins);
        draft.previous_preview = Some(preview.clone());
        draft.stage = DraftStage::Saving;
        let origin = if approve_plugins { ActionOrigin::PluginApproval } else { ActionOrigin::AddAndKeepInSync };
        self.want_from(job, origin);
        Ok(())
    }

    /// Change one source's settings (by source ID or lane ID) and save them. False when nothing changed, so nothing is saved.
    pub fn edit_source(&mut self, id: &str, change: impl FnOnce(&mut SourceConfig)) -> Result<bool, String> {
        let before = self.cfg.clone();
        let source = before.find_source(id).ok_or("The source changed. Choose the source you want again.")?;
        let mut edited = source.clone();
        change(&mut edited);
        if edited == *source {
            return Ok(false);
        }
        edited.effective_policy(before.global()).map_err(|why| capitalized(&why))?;
        let sid = source.id.clone();
        let mut after = before.clone();
        after.edit(|sources, _| {
            if let Some(s) = sources.iter_mut().find(|s| s.id == sid) {
                *s = edited;
            }
        });
        self.save_edit(before, after, SaveIntent::CheckNewLanes);
        Ok(true)
    }

    /// Change the defaults every source follows, and save them. False when nothing changed, so nothing is saved.
    pub fn edit_global(&mut self, change: impl FnOnce(&mut GlobalSettings)) -> Result<bool, String> {
        let before = self.cfg.clone();
        let mut global = before.global().clone();
        change(&mut global);
        if global == *before.global() {
            return Ok(false);
        }
        for source in before.sources() {
            source.effective_policy(&global).map_err(|why| capitalized(&why))?;
        }
        let mut after = before.clone();
        after.edit(|_, g| *g = global);
        self.save_edit(before, after, SaveIntent::CheckNewLanes);
        Ok(true)
    }

    /// Apply a destination-only edit to a snapshot so a refusal never leaves half an edit queued.
    pub(crate) fn edit_destinations(&mut self, change: impl FnOnce(&mut Config) -> Result<(), String>) -> Result<bool, String> {
        self.edit_destinations_of(|cfg| change(cfg).map(|()| None))
    }

    /// Like [`App::edit_destinations`], for an edit of the one destination `change` returns: the worker refuses to save
    /// it when it gives that destination a problem it did not have, such as a folder that clashes with another.
    pub fn edit_destination(&mut self, change: impl FnOnce(&mut Config) -> Result<String, String>) -> Result<bool, String> {
        self.edit_destinations_of(|cfg| change(cfg).map(Some))
    }

    fn edit_destinations_of(&mut self, change: impl FnOnce(&mut Config) -> Result<Option<String>, String>) -> Result<bool, String> {
        self.check_destination_edit()?;
        let mut after = self.cfg.clone();
        let dest = change(&mut after)?;
        Ok(self.save_destination_edit(after, dest))
    }

    fn save_destination_edit(&mut self, after: Config, dest: Option<String>) -> bool {
        let before = self.cfg.clone();
        if before == after {
            return false;
        }
        self.set_cfg(after.clone(), self.skills_dir.clone());
        self.enqueue_config_save(ConfigSave { before, after, portable: self.portable_mode, revert_on_failure: true, intent: SaveIntent::SaveOnly, dest });
        true
    }

    pub fn edit_source_destination(&mut self, source: &str, dest: &str, edit: SourceRouteEdit) -> Result<bool, String> {
        self.edit_destination(|cfg| {
            match edit {
                SourceRouteEdit::Set(kind, value) => cfg.set_source_route(source, dest, kind, value),
                SourceRouteEdit::Reset => ROUTED.into_iter().try_for_each(|kind| cfg.set_source_route(source, dest, kind, None)),
            }
            .map(|()| dest.to_owned())
        })
    }

    /// The draft isn't in Config until Add. Store its choices without a settings write or another discovery.
    pub fn edit_draft_destination(&mut self, ticket: u64, dest: &str, edit: SourceRouteEdit) -> Result<bool, String> {
        self.check_destination_edit()?;
        let draft = self.draft.as_ref().filter(|d| d.input.ticket == ticket).ok_or("This preview is no longer current.")?;
        if dest == COPILOT || self.cfg.destinations.name_of(dest).is_none() {
            return Err("This destination is no longer available here.".into());
        }
        let mut routes = draft.settings.destinations.get(dest).copied().unwrap_or_default();
        match edit {
            SourceRouteEdit::Set(kind, value) => {
                if value.is_some() && !self.cfg.destinations.supports(dest, kind) {
                    return Err(format!("This destination cannot receive {}.", kind.nouns().1));
                }
                routes.set(kind, value)?;
            }
            SourceRouteEdit::Reset => routes = Default::default(),
        }
        self.edit_draft(ticket, |settings| {
            if routes.is_empty() {
                settings.destinations.remove(dest);
            } else {
                settings.destinations.insert(dest.to_owned(), routes);
            }
        })
    }

    fn check_destination_edit(&self) -> Result<(), String> {
        if let Some(wait) = self.settings_wait() {
            Err(wait.into())
        } else if self.saves_sent || !self.config_saves.is_empty() {
            // One destination edit at a time, so the worker checks each against the settings that stand.
            Err(STILL_SAVING.into())
        } else if self.quitting || self.saving_source() {
            Err("Destination choices cannot be changed now.".into())
        } else {
            Ok(())
        }
    }

    fn save_edit(&mut self, before: Config, after: Config, intent: SaveIntent) {
        self.set_cfg(after.clone(), self.skills_dir.clone());
        self.enqueue_config_save(ConfigSave { before, after, portable: self.portable_mode, revert_on_failure: true, intent, dest: None });
    }

    pub fn skills_dir(&self) -> &PathBuf {
        &self.skills_dir
    }

    pub fn set_settings_source(&mut self, source: SettingsSource) {
        self.settings_source = Some(source);
    }

    pub fn queue_initial_settings_load(&mut self) {
        self.queue.insert(0, Job::LoadSettings, JobTrigger::new(ActionOrigin::Startup));
    }

    pub fn portable_mode(&self) -> bool {
        self.portable_mode
    }

    pub fn settings_initialized(&self) -> bool {
        self.settings_initialized
    }

    pub fn portable_probe_pending(&self) -> bool {
        self.portable_probe_pending
    }

    /// Why a settings edit must wait for the settings to be checked: a check only when one is queued or running.
    pub fn settings_wait(&self) -> Option<&'static str> {
        let check = |job: &Job| matches!(job, Job::Check(_));
        if !self.portable_probe_pending {
            None
        } else if self.busy.as_ref().is_some_and(|(job, _)| check(job)) || self.queue.iter().any(check) {
            Some(CHECK_RUNNING)
        } else {
            Some("Settings are being checked. Try again in a moment.")
        }
    }

    pub fn request_settings_reload(&mut self) {
        self.reload_settings_pending = true;
        self.portable_probe_pending = true;
        self.want(Job::Plan);
    }

    pub(crate) fn reload_before_next_job(&mut self) {
        if !self.quitting {
            self.request_settings_reload();
            let mut trigger = JobTrigger::new(ActionOrigin::Other);
            self.queue.retain(|job, old| {
                if *job == Job::Plan {
                    trigger.merge(old);
                    false
                } else {
                    true
                }
            });
            self.queue.insert(0, Job::Plan, trigger);
        }
    }

    pub fn queue_config_save(&mut self, before: Config, after: Config, portable: bool, revert_on_failure: bool) {
        self.enqueue_config_save(ConfigSave { before, after, portable, revert_on_failure, intent: SaveIntent::CheckNewLanes, dest: None });
    }

    fn enqueue_config_save(&mut self, save: ConfigSave) {
        self.config_saves.push(save);
        self.destinations_wanted = true;
        self.want(Job::Plan);
    }

    /// Takes in settings loaded on the worker. A changed skills folder is always started before it is checked.
    pub fn settings_reloaded(&mut self, loaded: LoadedSettings, during: &Job) {
        let moved = loaded.skills_dir != self.skills_dir;
        if self.settings_initialized && self.portable_mode != loaded.portable {
            self.revoke_update();
            self.invalidate_draft();
        }
        self.retain_current_work(&loaded.config, moved);
        // Only a list already made can go stale; until Settings is first shown, nothing needs one.
        self.destinations_wanted |= self.destinations.is_some() && (moved || self.cfg != loaded.config);
        self.cfg = loaded.config;
        self.skills_dir = loaded.skills_dir;
        self.portable_mode = loaded.portable;
        self.settings_initialized = true;
        if moved {
            self.started = false;
            if *during != Job::Startup && self.sign_in_wait.is_none() {
                self.want_from(Job::Startup, ActionOrigin::Startup);
            }
        } else if !self.started && *during != Job::Startup && self.sign_in_wait.is_none() {
            self.want_from(Job::Startup, ActionOrigin::Startup);
        }
    }

    /// New settings. The next job uses them; when to wake up is worked out again. Another skills folder is taken in
    /// the way the app starts, so the change is recorded, and the user told, at once rather than at the next check.
    pub fn set_cfg(&mut self, cfg: Config, skills_dir: PathBuf) {
        let moved = skills_dir != self.skills_dir;
        self.retain_current_work(&cfg, moved);
        self.cfg = cfg;
        self.skills_dir = skills_dir;
        if moved {
            self.started = false;
            self.want_from(Job::Startup, ActionOrigin::Startup);
        } else {
            self.want(Job::Plan);
        }
    }

    fn retain_current_work(&mut self, cfg: &Config, moved: bool) {
        if self.draft.is_some() && (moved || !self.cfg.same_except_token_env(cfg)) {
            self.invalidate_draft();
        }
        if moved || self.cfg.app_update != cfg.app_update {
            self.revoke_update();
        }
        for old in self.cfg.repos().iter().filter(|r| r.kind == SourceKind::Plugins) {
            if cfg.find(&old.id).is_none_or(|new| old.kind != new.kind || old.repo != new.repo || old.branch != new.branch || old.path != new.path) {
                self.board.forget_repo(&old.id);
            }
        }
        self.board.retain_destinations(cfg);
        if moved {
            self.diff_request = None;
        }
        self.queue.retain(|job, _| {
            job.target().is_none_or(|repo| {
                if let Job::Check(Some(target)) = job {
                    return !moved && check_still_current(target, &self.cfg, cfg);
                }
                if matches!(job, Job::Remove { .. }) {
                    return !moved
                        && self
                            .cfg
                            .find_source(repo)
                            .zip(cfg.find_source(repo))
                            .is_some_and(|(old, new)| old.id == new.id && old.repo == new.repo && old.branch == new.branch && old.path == new.path);
                }
                !moved
                    && self
                        .cfg
                        .find(repo)
                        .zip(cfg.find(repo))
                        .is_some_and(|(old, new)| old.repo == new.repo && old.branch == new.branch && old.path == new.path && old.kind == new.kind)
            })
        });
    }

    fn invalidate_draft(&mut self) {
        if let Some(draft) = self.draft.as_mut() {
            self.draft_revision = self.draft_revision.wrapping_add(1);
            draft.stage = DraftStage::Failed { message: "The settings changed. Preview the source again.".into(), need: None };
            self.queue.retain(|j, _| !matches!(j, Job::PreviewSource(_) | Job::SaveSource(..)));
        }
    }

    fn revoke_update(&mut self) {
        self.update_generation = self.update_generation.wrapping_add(1);
        if self.staged_for_quit.is_some() {
            self.app_update_status = "Pending automatic install cancelled.".into();
        }
        self.staged_for_quit = None;
        self.queue.retain(|job, _| !matches!(job, Job::ScheduledUpdate | Job::InstallOnQuit { .. }));
    }

    pub(crate) fn accepts_update(&self, done: &Done) -> bool {
        done.update.as_ref().is_none_or(|u| u.generation == self.update_generation)
    }

    pub(crate) fn release_summary(&self) -> String {
        let pending = self.staged_for_quit.map_or_else(|| "Nothing waiting for Quit.".into(), |v| format!("Waiting for Quit: {v}."));
        format!("{} {pending}\nLast result: {}", self.app_disk, self.app_update_status).trim_start().to_owned()
    }

    pub fn health(&self) -> Health {
        self.board.health(&self.cfg)
    }

    pub fn tooltip(&self) -> String {
        self.board.tooltip(&self.cfg)
    }

    pub fn started(&self) -> bool {
        self.started
    }

    pub fn busy(&self) -> Option<&Job> {
        self.busy.as_ref().map(|(job, _)| job)
    }

    pub fn queued(&self) -> &VecDeque<Job> {
        &self.queue
    }

    pub fn is_idle(&self) -> bool {
        self.busy.is_none() && self.queue.is_empty()
    }

    pub fn next_wake(&self) -> Option<UnixSecs> {
        self.next_wake
    }

    /// The last state stamp covering all lanes. A scoped check does not acknowledge the home watcher's global look.
    pub fn state_stamp(&self) -> Option<Stamp> {
        self.state_stamp
    }

    /// Asks for a job without attributing it to a user action for sign-in purposes.
    pub fn want(&mut self, job: Job) -> bool {
        self.want_from(job, ActionOrigin::Other)
    }

    /// Asks for a job, returning whether it was queued. A waiting job that covers it takes its origin if stronger.
    pub fn want_from(&mut self, job: Job, origin: ActionOrigin) -> bool {
        self.want_job(job, JobTrigger::new(origin))
    }

    fn want_job(&mut self, job: Job, mut trigger: JobTrigger) -> bool {
        if self.quitting {
            return false;
        }
        match &job {
            Job::Diff { .. } => {
                self.next_request += 1;
                trigger.revision = self.next_request;
                self.diff_request = Some(trigger.revision);
            }
            Job::PreviewSource(_) | Job::SaveSource(..) => trigger.revision = self.draft_revision,
            _ => {}
        }
        if let Some(at) = self.queue.iter().position(|old| *old == job) {
            let waiting = &mut self.queue.triggers[at];
            waiting.merge(trigger);
            if matches!(job, Job::Diff { .. }) {
                waiting.revision = trigger.revision;
            }
            return false;
        }
        if matches!(job, Job::Check(_)) {
            self.portable_probe_pending = true;
        }
        if job.by_user() {
            self.user_here();
        }
        let covered = match &job {
            Job::Poll | Job::Check(Some(_)) => self.queue.iter().position(|j| *j == Job::Check(None)),
            Job::Look => {
                // The first look after sign-in is still to come, and it looks anyway.
                if let Some(waiting) = &mut self.sign_in_wait {
                    waiting.merge(trigger);
                    return false;
                }
                self.queue.iter().position(|j| matches!(j, Job::Startup | Job::Look | Job::Check(None)))
            }
            Job::Plan => (!self.queue.is_empty()).then_some(0),
            _ => None,
        };
        if let Some(at) = covered {
            self.queue.triggers[at].merge(trigger);
            return false;
        }
        if job == Job::Check(None) {
            self.queue.retain(|j, old| {
                if matches!(j, Job::Poll | Job::Look | Job::Check(_)) {
                    trigger.merge(old);
                    false
                } else {
                    true
                }
            });
        }
        let at = if job == Job::Startup {
            if let Some(waiting) = self.sign_in_wait.take() {
                trigger.merge(waiting);
            }
            self.board.set_waiting(false);
            0
        } else if matches!(job, Job::Resolve { .. } | Job::ResolvePlugin { .. } | Job::Remove { .. }) {
            self.queue
                .iter()
                .position(|j| !matches!(j, Job::Startup | Job::Resolve { .. } | Job::ResolvePlugin { .. } | Job::Remove { .. }))
                .unwrap_or(self.queue.len())
        } else {
            self.queue.len()
        };
        self.queue.insert(at, job, trigger);
        true
    }

    /// The origin reported by the last call to `finish` (initially `Other`).
    pub fn finished_origin(&self) -> ActionOrigin {
        self.finished_origin
    }

    /// A comparison reply still belongs to the view the window requested, even if the same item was reopened.
    pub fn diff_is_current(&self, shown: &Shown) -> bool {
        self.diff_request == Some(shown.request)
    }

    /// The window stopped showing the comparison. A late reply must not prompt for it.
    pub fn dismiss_diff(&mut self) {
        self.diff_request = None;
    }

    /// The next order for the worker, unless it is still working on one.
    pub fn next_order(&mut self) -> Option<Order> {
        if self.busy.is_some() {
            return None;
        }
        // A preview never carries a pending settings write. Settle existing edits first.
        let (job, trigger) = if (self.reload_settings_pending || !self.config_saves.is_empty())
            && matches!(self.queue.front(), Some(Job::PreviewSource(_) | Job::SaveSource(..)))
        {
            (Job::Plan, JobTrigger::new(ActionOrigin::Other))
        } else {
            self.queue.pop_front()?
        };
        if job.shows_work() {
            self.board.set_working(true);
        }
        self.busy = Some((job.clone(), trigger));
        self.armed = None;
        let background = matches!(job, Job::Poll | Job::ScheduledUpdate) || (matches!(job, Job::LoadSettings | Job::Startup) && self.at_sign_in);
        let reload_settings = std::mem::take(&mut self.reload_settings_pending);
        let config_saves = std::mem::take(&mut self.config_saves);
        self.saves_sent = !config_saves.is_empty();
        let list_destinations = self.destinations_wanted && !matches!(job, Job::Poll | Job::ScheduledUpdate | Job::InstallOnQuit { .. } | Job::Flush);
        self.destinations_wanted &= !list_destinations;
        let plugin_rows = if job == Job::Poll {
            self.cfg.repos().iter().filter(|r| r.kind == SourceKind::Plugins && self.board.has_plugin_rows(&r.id)).map(|r| r.id.clone()).collect()
        } else {
            Vec::new()
        };
        Some(Order {
            plugin_rows,
            job,
            cfg: self.cfg.clone(),
            skills_dir: self.skills_dir.clone(),
            settings_source: self.settings_source.clone(),
            portable_mode: self.portable_mode,
            settings_initialized: self.settings_initialized,
            reload_settings,
            update_generation: self.update_generation,
            config_saves,
            list_destinations,
            background,
        })
    }

    /// Takes in what the worker sent back.
    pub fn finish(&mut self, done: Done, now: UnixSecs) -> Settled {
        let trigger = self.busy.take().filter(|(job, _)| *job == done.job).map_or(JobTrigger::new(ActionOrigin::Other), |(_, trigger)| trigger);
        self.finished_origin = trigger.origin;
        self.board.set_working(false);
        let before = self.health();
        let mut settled = Settled::default();
        let current = self.accepts_update(&done);
        if let Some(update) = done.update {
            self.update_clock = update.clock;
            if current {
                self.staged_for_quit = update.staged;
                if let Some(disk) = update.disk {
                    self.app_disk = disk.unwrap_or_else(|why| format!("Could not read the installed pair: {why}"));
                }
                if let Some(status) = update.status {
                    self.note_app_update(status, now, &mut settled);
                }
            }
        }
        let job = done.job;
        if let Some(seen) = done.seen {
            self.board.set_seen(seen);
        }
        let config_saves = done.config_saves;
        self.saves_sent = false;
        if done.settings_checked && !self.reload_settings_pending && !self.queue.iter().any(|job| matches!(job, Job::Check(_))) {
            self.portable_probe_pending = false;
        }
        let by_user = job.by_user();
        let mut checked = None;
        let mut plugin_checked = None;

        for (id, rows) in done.plugin_records {
            self.board.note_recorded_plugins(&id, rows);
        }
        let need = done.result.as_ref().err().and_then(EngineError::need).cloned();
        match done.result {
            Err(e) if matches!(job, Job::PreviewSource(_) | Job::SaveSource(..)) => {
                let (input, failed_preview) = match &job {
                    Job::PreviewSource(i) => (i, None),
                    Job::SaveSource(i, preview, ..) => (i, Some(preview.clone())),
                    _ => unreachable!(),
                };
                if let Some(draft) = self.draft.as_mut().filter(|d| d.input == *input) {
                    let text = format!("Source not added: {e}");
                    if let Some(preview) = failed_preview {
                        draft.settings.enabled = false;
                        draft.previous_preview = Some(preview);
                    }
                    draft.stage = DraftStage::Failed { message: text.clone(), need };
                    settled.feedback = Some(text);
                }
            }
            Err(e) if job.update_request().is_some() => {
                if current || matches!(job, Job::AppUpdate(_)) {
                    self.note_app_update(Err(e.to_string()), now, &mut settled);
                }
                if job == Job::ScheduledUpdate {
                    self.update_hold = now.saturating_add(FAILURE_BACKOFF);
                }
            }
            Err(e) if matches!(job, Job::Diff { .. }) => settled.diff = shown(&job, trigger.revision, Err(capitalized(&e.to_string())), need),
            Err(EngineError::Busy) => match job {
                Job::Startup | Job::Poll => self.hold(now + BUSY_RETRY),
                _ if by_user => settled.feedback = Some(capitalized(&EngineError::Busy.to_string())),
                _ => {}
            },
            Err(EngineError::Failed(why) | EngineError::SignIn { message: why, .. }) => {
                settled.need = need;
                if by_user {
                    if let Job::ResolvePlugin { repo, .. } = &job {
                        if self.cfg.find(repo).is_some_and(|r| r.kind == SourceKind::Plugins) {
                            self.board.note_plugin_failure(repo, &why);
                        }
                    }
                    self.board.say(now, Level::Error, why.clone());
                    settled.feedback = Some(why);
                } else if matches!(job, Job::LoadSettings | Job::Startup | Job::Poll | Job::Look) {
                    self.failures += 1;
                    self.board.note_failure(now, Some(&why));
                    self.hold(now + backoff(self.failures));
                    if job == Job::LoadSettings {
                        self.queue.retain(|queued, _| *queued != Job::Startup);
                    }
                }
            }
            Ok(answer) => {
                // Only a completed global look can acknowledge changes on behalf of every lane.
                if matches!(answer, Answer::Started(_) | Answer::Looked(_))
                    || (job == Job::Check(None) && matches!(answer, Answer::Checked { verified: Some(_), .. }))
                {
                    self.state_stamp = done.stamp;
                }
                if !matches!(
                    answer,
                    Answer::Flushed
                        | Answer::Planned
                        | Answer::SettingsLoaded
                        | Answer::Diffed(_)
                        | Answer::AppUpdate(_)
                        | Answer::SourcePreview(..)
                        | Answer::SourceSaved { .. }
                ) {
                    self.failures = 0;
                    self.board.note_failure(now, None);
                }
                match answer {
                    Answer::SourcePreview(preview) => {
                        if let Job::PreviewSource(input) = &job {
                            let known = already_added(&self.cfg, preview.location());
                            if let Some(d) = self.draft.as_mut().filter(|d| d.input == *input && matches!(d.stage, DraftStage::Loading)) {
                                d.stage = match known {
                                    Some(id) => {
                                        d.previous_preview = None;
                                        DraftStage::AlreadySetUp(id)
                                    }
                                    None => {
                                        d.settings = generated_settings(preview.location().source.clone(), &d.settings);
                                        d.previous_preview = None;
                                        DraftStage::Reviewed(preview)
                                    }
                                };
                            }
                        }
                    }
                    Answer::SourceSaved { source, approved } => {
                        if let Job::SaveSource(input, ..) = &job {
                            if self.draft.as_ref().is_some_and(|d| d.input == *input && matches!(d.stage, DraftStage::Saving)) {
                                self.draft = None;
                                let label = source_label(&source);
                                let id = source.id.clone();
                                if let Err(why) = self.cfg.add_source_config(source) {
                                    // The worker saved it, so the settings must be read again.
                                    self.board.say(now, Level::Error, why);
                                    self.reload_before_next_job();
                                }
                                match approved {
                                    Ok(()) => {
                                        settled.feedback = Some(format!("Added {label} [{id}]."));
                                        self.want_job(Job::check_source(id), trigger);
                                    }
                                    Err(why) => {
                                        self.board.say(now, Level::Error, why.clone());
                                        settled.feedback = Some(why);
                                    }
                                }
                            } else {
                                // Settings changed while the worker was replying. Never check a replacement with this ID.
                                self.reload_before_next_job();
                            }
                        }
                    }
                    Answer::AppUpdate(message) => {
                        if current || matches!(job, Job::AppUpdate(_)) {
                            self.note_app_update(Ok(message), now, &mut settled);
                        }
                        settled.restart = !self.quitting && (job == Job::AppUpdate(Action::Install) || (job == Job::ScheduledUpdate && current));
                    }
                    Answer::Started(report) => {
                        self.board.note_startup(&report, now);
                        self.board.note_copy_verify(&report.verify, &self.cfg, now);
                        self.started = true;
                        self.at_sign_in = false;
                        settled.feedback = self.restart_note.take();
                    }
                    Answer::Looked(report) => {
                        self.board.note_verify(&report, now);
                        self.board.note_copy_verify(&report, &self.cfg, now);
                    }
                    Answer::Checked { verified, sync } => {
                        if let Some(report) = &verified {
                            self.board.note_verify(report, now);
                            self.board.note_copy_verify(report, &self.cfg, now);
                        }
                        self.board.note_source_sync(&sync, now, &self.cfg);
                        self.board.note_copy_sync(&sync, now, &self.cfg);
                        checked = Some(sync);
                    }
                    Answer::Resolved(report) => {
                        if let Job::Resolve { repo, skill, how, copy } = &job {
                            if copy.is_copilot() {
                                self.board.note_resolved(repo, skill, *how);
                            } else {
                                self.board.note_copy_resolved(&copy.dest, repo, skill, *how);
                            }
                        }
                        let mut text = format!("{}.", report.message);
                        for backup in &report.backups {
                            text.push_str(&format!(" The replaced copy is in {}.", backup.display()));
                        }
                        self.board.say(now, Level::Ok, text);
                        settled.feedback = Some(capitalized(&report.message));
                    }
                    Answer::PluginResolved(report) => {
                        self.board.note_source_report(&report, now, &self.cfg);
                        let feedback = match (&report.outcome, &job) {
                            (Outcome::Failed(why), _) => Some((Level::Error, why.message.clone())),
                            (_, Job::ResolvePlugin { repo, choice }) => {
                                let name = choice.name();
                                self.board.plugin_tag(repo, name).map(|tag| (Level::Ok, format!("{name}: {tag}.")))
                            }
                            _ => None,
                        };
                        if let Some((level, text)) = feedback {
                            self.board.say(now, level, text.clone());
                            settled.feedback = Some(text);
                        }
                        plugin_checked = Some(report);
                    }
                    Answer::Removed { source, label, lanes } => {
                        let (text, attention) = removed_text(&label, &lanes);
                        for (lane, ..) in &lanes {
                            self.board.forget_repo(lane);
                        }
                        self.board.say(now, if attention { Level::Attention } else { Level::Ok }, text.clone());
                        settled.feedback = Some(text);
                        settled.removed = Some(source);
                    }
                    Answer::Diffed(report) => settled.diff = shown(&job, trigger.revision, Ok(report), None),
                    Answer::SettingsLoaded => {}
                    Answer::Flushed | Answer::Planned => {}
                }
            }
        }

        for save in config_saves {
            if let Err(error) = save.result {
                if save.revert_on_failure && self.cfg == save.requested {
                    self.cfg = save.before;
                    self.queue.retain(|queued, _| !matches!(queued, Job::Check(_)));
                }
                let text = format!("Settings could not be saved: {}", capitalized(&error));
                self.board.say(now, Level::Error, text.clone());
                settled.feedback = Some(text);
                // The list was made from the settings that were refused; the next job lists the ones that stand.
                self.destinations_wanted = true;
            } else {
                if self.cfg == save.before {
                    self.set_cfg(save.after.clone(), self.skills_dir.clone());
                } else if save.requested != save.after {
                    let mut cfg = self.cfg.clone();
                    carry_lane_ids(&save.requested, &save.after, &mut cfg);
                    for pending in &mut self.config_saves {
                        carry_lane_ids(&save.requested, &save.after, &mut pending.before);
                        carry_lane_ids(&save.requested, &save.after, &mut pending.after);
                    }
                    if cfg != self.cfg {
                        self.set_cfg(cfg, self.skills_dir.clone());
                    }
                }
                if save.intent == SaveIntent::CheckNewLanes && self.cfg == save.after {
                    // A lane that syncs again, because its source or its type was turned back on, is checked now.
                    for r in save.after.repos() {
                        if r.enabled && save.before.find(&r.id).is_none_or(|old| !old.enabled) {
                            self.want(Job::check_lane(r.id.clone()));
                        }
                    }
                }
                if self.cfg == save.after {
                    // A lane that now reaches a destination it did not reach before is checked now, so it gets there.
                    let others = save.after.destinations.ids().into_iter().filter(|d| d != COPILOT).collect::<Vec<_>>();
                    for r in save.after.repos().iter().filter(|r| r.enabled && r.kind != SourceKind::Plugins) {
                        if others.iter().any(|d| save.after.delivers(&r.id, d, r.kind) && !save.before.delivers(&r.id, d, r.kind)) {
                            self.want(Job::check_lane(r.id.clone()));
                        }
                    }
                }
            }
        }
        self.next_wake = done.next_wake;
        for (id, at) in &done.last_checks {
            self.board.note_last_check(id, *at);
        }
        for (id, names) in &done.kept {
            self.board.note_kept(id, names);
        }
        for (id, facts) in &done.facts {
            self.board.note_facts(id, facts);
        }
        for (id, nothing) in &done.lists_nothing {
            self.board.note_lists_nothing(id, *nothing);
        }
        for (id, needs_token) in &done.private {
            self.board.note_private(id, *needs_token);
        }
        for c in &done.copy_records {
            self.board.note_copy_records(&c.dest, &c.lane, c.last_check, &c.kept, &c.facts);
        }
        if let Some(list) = done.destinations {
            self.destinations = Some(list);
        }
        if self.destinations_wanted && matches!(job, Job::Poll | Job::ScheduledUpdate) {
            // A poll never reads the destinations; a save or reload that rode on it lists them in a job of its own.
            self.want(Job::Plan);
        }
        if job == Job::Poll {
            self.hold(now + MIN_POLL_GAP);
        }
        let reports = checked.as_ref().map(|sync| sync.repos.as_slice()).or_else(|| plugin_checked.as_ref().map(std::slice::from_ref));
        self.note_sign_in_outcome(&job, trigger, &settled, reports.unwrap_or_default());
        // Told once the board knows all the job brought back, so that it never says all is well when it is not.
        if let Some(sync) = checked.filter(|_| by_user) {
            settled.feedback = Some(summary(&sync, self.health() == Health::Ok, &self.cfg));
        }
        settled.stale_feedback = settled.feedback.is_none() && self.health() != before;
        settled
    }

    fn note_sign_in_outcome(&mut self, job: &Job, trigger: JobTrigger, settled: &Settled, reports: &[RepoReport]) {
        let candidate = match job {
            Job::PreviewSource(input) | Job::SaveSource(input, ..) => self
                .draft
                .as_ref()
                .filter(|draft| draft.input == *input && trigger.revision == self.draft_revision)
                .and_then(|draft| Self::draft_failure(draft, trigger)),
            Job::Diff { .. } => settled.diff.as_ref().and_then(|shown| {
                let need = shown.need.clone()?;
                let lane = self.cfg.find(&shown.repo)?;
                need_matches_repo(&need, &lane.repo).then(|| {
                    SignInCandidate::new(
                        SignInTarget::Source(lane.source.clone()),
                        need,
                        trigger,
                        SignInRetry::Diff {
                            lane: lane.clone(),
                            skill: shown.skill.clone(),
                            preview: shown.preview,
                            copy: shown.copy.clone(),
                            request: shown.request,
                        },
                    )
                })
            }),
            _ => {
                if let Some(need) = &settled.need {
                    self.direct_sign_in(job, need, trigger)
                } else if let Job::ResolvePlugin { repo, .. } = job {
                    // A plugin choice can fail inside a report rather than as an EngineError.
                    self.cfg
                        .find_source(repo)
                        .zip(reports.first().and_then(|report| report.outcome.need()))
                        .and_then(|(source, need)| Self::source_failure(source, need.clone(), trigger, None, true))
                } else {
                    self.checked_sign_in(job, reports, trigger)
                }
            }
        };
        if let Some(candidate) = candidate {
            self.latest_sign_in = Some(LatestSignIn { candidate: Arc::new(candidate), taken: false });
        } else if self.latest_sign_in.as_ref().is_some_and(|last| match &last.candidate.target {
            SignInTarget::Draft { ticket, .. } => matches!(job, Job::PreviewSource(input) | Job::SaveSource(input, ..) if input.ticket == *ticket),
            SignInTarget::Source(id) => job
                .target()
                .into_iter()
                .chain(reports.iter().map(|r| r.repo_id.as_str()))
                .any(|repo| self.cfg.find_source(repo).is_some_and(|source| source.id == *id)),
        }) {
            self.latest_sign_in = None;
        }
    }

    fn draft_failure(draft: &SourceDraft, trigger: JobTrigger) -> Option<SignInCandidate> {
        let DraftStage::Failed { need: Some(need), .. } = &draft.stage else { return None };
        let target = SignInTarget::Draft { ticket: draft.input.ticket, revision: trigger.revision };
        Some(SignInCandidate::new(target, need.clone(), trigger, SignInRetry::Draft(draft.input.clone())))
    }

    fn source_failure(source: &SourceConfig, need: Need, trigger: JobTrigger, scope: Option<CheckTarget>, on_board: bool) -> Option<SignInCandidate> {
        need_matches_repo(&need, &source.repo).then(|| {
            SignInCandidate::new(SignInTarget::Source(source.id.clone()), need, trigger, SignInRetry::Source { config: source.clone(), scope, on_board })
        })
    }

    fn direct_sign_in(&self, job: &Job, need: &Need, trigger: JobTrigger) -> Option<SignInCandidate> {
        let source = if let Some(id) = job.target() {
            self.cfg.find_source(id)?
        } else {
            let repo = need.repo.as_deref()?;
            let mut matching = self.cfg.sources().iter().filter(|s| s.enabled && s.repo.eq_ignore_ascii_case(repo));
            let source = matching.next()?;
            if matching.next().is_some() {
                return None;
            }
            source
        };
        Self::source_failure(source, need.clone(), trigger, recheck_scope(job, &source.id), false)
    }

    fn checked_sign_in(&self, job: &Job, reports: &[RepoReport], trigger: JobTrigger) -> Option<SignInCandidate> {
        if !reports.iter().any(|r| r.outcome.need().is_some()) {
            return None;
        }
        // A visible need must be from this check. Do not give the new origin to a failure that was merely left on the board.
        self.board.source_views(&self.cfg, 0).into_iter().find_map(|view| {
            let need = view.need?;
            let source = self.cfg.sources().iter().find(|source| source.id == view.id)?;
            let reported =
                reports.iter().any(|report| report.outcome.need() == Some(&need) && self.cfg.find(&report.repo_id).is_some_and(|lane| lane.source == view.id));
            if !reported {
                return None;
            }
            Self::source_failure(source, need, trigger, recheck_scope(job, &view.id), true)
        })
    }

    /// Transfer the latest job's candidate to the shell once, even if it decides not to open the wizard.
    pub fn take_sign_in_candidate(&mut self) -> Option<Arc<SignInCandidate>> {
        let last = self.latest_sign_in.as_mut().filter(|last| !last.taken)?;
        last.taken = true;
        Some(last.candidate.clone())
    }

    /// Context for the sign-in button on the failed draft card.
    pub fn draft_sign_in(&self, ticket: u64) -> Option<SignInCandidate> {
        let draft = self.draft.as_ref().filter(|draft| draft.input.ticket == ticket)?;
        let trigger = JobTrigger { revision: self.draft_revision, ..JobTrigger::new(ActionOrigin::Other) };
        Self::draft_failure(draft, trigger)
    }

    /// Context for the sign-in button on a saved source, even if the failure was from a background check.
    pub fn source_sign_in(&self, id: &str) -> Option<SignInCandidate> {
        let source = self.cfg.sources().iter().find(|source| source.id == id)?;
        let need = self.board.source_views(&self.cfg, 0).into_iter().find(|view| view.id == id)?.need?;
        Self::source_failure(source, need, JobTrigger::new(ActionOrigin::Other), Some(CheckTarget::Source(id.to_owned())), true)
    }

    /// Re-evaluate the live gates without using up the key. Pass the successful key to `sign_in_auto_opened` only after an actual open.
    pub fn auto_open_sign_in(&self, candidate: &SignInCandidate, ui: SignInUi) -> Result<AutoOpenKey<SignInTarget>, AutoOpenBlock> {
        let key = AutoOpenKey { target: candidate.target.clone(), need: candidate.need.kind, credential_generation: self.credential_generation };
        signin::auto_open(AutoOpenFacts {
            origin: candidate.origin,
            need: Some(candidate.need.kind),
            target_current: self.latest_sign_in.as_ref().is_some_and(|last| std::ptr::eq(last.candidate.as_ref(), candidate))
                && self.sign_in_target_current(candidate),
            window_open: ui.window_open,
            window_in_front: ui.window_in_front,
            dialog_or_menu_open: ui.dialog_or_menu_open,
            quitting: self.quitting,
            startup_offer_open_or_pending: ui.startup_offer_open_or_pending,
            already_opened: self.auto_opened.contains(&key),
            installed_source_preview: candidate.installed_source_preview,
            own_recheck: candidate.own_recheck,
        })?;
        Ok(key)
    }

    pub fn sign_in_auto_opened(&mut self, key: AutoOpenKey<SignInTarget>) {
        if key.credential_generation == self.credential_generation && !self.auto_opened.contains(&key) {
            self.auto_opened.push(key);
        }
    }

    /// Report a successful sign-in (including from Settings) or another credential change.
    pub fn credentials_changed(&mut self) {
        self.credential_generation = self.credential_generation.wrapping_add(1);
        self.auto_opened.clear();
    }

    fn sign_in_target_current(&self, candidate: &SignInCandidate) -> bool {
        match &candidate.retry {
            SignInRetry::Draft(input) => {
                candidate.target == SignInTarget::Draft { ticket: input.ticket, revision: self.draft_revision }
                    && self.draft.as_ref().is_some_and(|draft| {
                        draft.input == *input && matches!(&draft.stage, DraftStage::Failed { need: Some(need), .. } if need == &candidate.need)
                    })
            }
            SignInRetry::Source { config, on_board, .. } => {
                self.cfg.sources().contains(config)
                    && (!on_board
                        || self.board.source_views(&self.cfg, 0).iter().any(|view| view.id == config.id && view.need.as_ref() == Some(&candidate.need)))
            }
            SignInRetry::Diff { lane, request, .. } => self.diff_request == Some(*request) && self.cfg.find(&lane.id) == Some(lane),
        }
    }

    /// After Finish, queue (or coalesce) a normal-priority, non-prompting follow-up. For a returned `Job::Diff`, put
    /// the matching comparison back into its loading state before dispatching. No failed write choice is replayed.
    pub fn recheck_after_sign_in(&mut self, candidate: Option<&SignInCandidate>) -> Option<Job> {
        if self.quitting {
            return None;
        }
        let job = if let Some(candidate) = candidate {
            if !self.sign_in_target_current(candidate) {
                return None;
            }
            match &candidate.retry {
                SignInRetry::Draft(input) => {
                    self.draft.as_mut()?.stage = DraftStage::Loading;
                    Job::PreviewSource(input.clone())
                }
                SignInRetry::Source { scope, .. } => Job::Check(scope.clone()),
                SignInRetry::Diff { lane, skill, preview, copy, .. } => {
                    Job::Diff { repo: lane.id.clone(), skill: skill.clone(), preview: *preview, copy: copy.clone() }
                }
            }
        } else {
            if !self.board.source_views(&self.cfg, 0).iter().any(|view| view.need.is_some()) {
                return None;
            }
            Job::Check(None)
        };
        self.want_job(job.clone(), JobTrigger { own_recheck: true, ..JobTrigger::new(ActionOrigin::Other) });
        Some(job)
    }

    fn note_app_update(&mut self, result: Result<String, String>, now: UnixSecs, settled: &mut Settled) {
        let (level, message) = match result {
            Ok(message) => (Level::Ok, message),
            Err(why) => (Level::Error, format!("App update failed: {why}")),
        };
        self.app_update_status = message.clone();
        self.board.say(now, level, message.clone());
        settled.feedback = Some(message);
    }

    /// The tray could not restart into the update it installed, so it keeps running the build it has. What the user is
    /// told, for the status line.
    pub fn restart_failed(&mut self, why: &str, now: UnixSecs) -> String {
        let message = format!("Could not restart the tray: {why}. Quit and open it again to use the update.");
        self.app_update_status = format!("{} {message}", self.app_update_status).trim_start().to_owned();
        self.board.say(now, Level::Error, message.clone());
        message
    }

    /// This tray was started by the one before it, which installed this build and then quit. The status line says so
    /// once the first look at the skills folder is done, which would otherwise clear it.
    pub fn restarted(&mut self, version: &str, now: UnixSecs) {
        let message = format!("Restarted after the app update. Now running {version}.");
        self.app_update_status = message.clone();
        self.board.say(now, Level::Ok, message.clone());
        self.restart_note = Some(message);
    }

    fn update_due(&self, now: UnixSecs) -> Option<UnixSecs> {
        self.update_clock?.due(self.cfg.app_update, now).map(|t| t.max(self.update_hold))
    }

    pub(crate) fn has_quit_update(&self) -> bool {
        self.staged_for_quit.is_some() && self.cfg.app_update.enabled
    }

    /// When the timer should fire next, or `None` for no timer. Call after every change.
    pub fn arm(&mut self, now: UnixSecs) -> Option<UnixSecs> {
        let at = if self.busy.is_some() || self.quitting || !self.queue.is_empty() {
            None
        } else {
            let skills = if self.started { self.next_wake.map(|wake| wake.max(self.not_before)) } else { Some(self.not_before) };
            skills.into_iter().chain(self.update_due(now)).min()
        };
        self.armed = at.map(|at| at.max(now));
        self.armed
    }

    /// The timer fired: queue what is due. A timer that is far too late means the computer slept, so wait a little.
    pub fn on_timer(&mut self, now: UnixSecs) {
        let expected = self.armed.take();
        if self.busy.is_some() || self.quitting {
            return;
        }
        if expected.is_some_and(|at| now > at + LATE_TIMER) {
            self.resumed(now);
            return;
        }
        if now >= self.not_before {
            if !self.started {
                self.want_from(Job::Startup, ActionOrigin::Startup);
            } else if self.next_wake.is_some_and(|wake| wake <= now) {
                self.want_from(Job::Poll, ActionOrigin::ScheduledPoll);
            }
        }
        if self.update_due(now).is_some_and(|at| at <= now) {
            self.want_from(Job::ScheduledUpdate, ActionOrigin::ScheduledPoll);
        }
    }

    /// The computer woke up: give the network a moment.
    pub fn resumed(&mut self, now: UnixSecs) {
        self.hold(now + RESUME_GRACE);
        self.update_hold = self.update_hold.max(now + RESUME_GRACE);
    }

    /// Windows started the app as the user signed in. Settings load on the worker, but the first look at the disk waits
    /// as long as the first check, which gives the network time to come up, and both are background work. When the
    /// wait is over, the timer queues the look as it does after a failed one.
    pub fn started_by_windows(&mut self, now: UnixSecs) {
        self.at_sign_in = true;
        self.hold(now + SIGN_IN_GRACE);
        self.update_hold = self.update_hold.max(now + SIGN_IN_GRACE);
        self.queue.retain(|job, trigger| {
            if *job == Job::Startup {
                self.sign_in_wait = Some(trigger);
                self.board.set_waiting(true);
                false
            } else {
                true
            }
        });
    }

    /// The user opened the window or asked for a job. A first look still waiting after sign-in starts now, at full
    /// speed, since they are waiting for it. A check the timer starts still gives the network its time.
    pub fn user_here(&mut self) {
        if self.sign_in_wait.is_some() {
            self.at_sign_in = false;
            self.want_from(Job::Startup, ActionOrigin::Startup);
        }
    }

    /// Nothing more starts; the queue ends with saving what is waiting to be saved.
    pub fn quit(&mut self) {
        self.queue.clear();
        self.queue.insert(0, Job::Flush, JobTrigger::new(ActionOrigin::Other));
        self.quitting = true;
    }

    pub(crate) fn finish_on_quit(&mut self, clean_and_flushed: bool, before: Instant) -> bool {
        if clean_and_flushed && self.quitting && self.has_quit_update() && self.is_idle() && Instant::now() < before {
            self.queue.insert(0, Job::InstallOnQuit { before }, JobTrigger::new(ActionOrigin::Other));
            true
        } else {
            false
        }
    }

    fn hold(&mut self, until: UnixSecs) {
        self.not_before = self.not_before.max(until);
    }
}

/// What removing a whole source did, in one line, and whether something now needs the user's eye.
fn removed_text(label: &str, lanes: &[(String, SourceKind, RemoveReport)]) -> (String, bool) {
    let mut text = format!("Removed {label}.");
    let mut deleted = Vec::new();
    let mut kept = Vec::new();
    let mut attention = false;
    for (_, _, report) in lanes {
        if let Some(message) = report.message {
            text.push(' ');
            text.push_str(message);
            continue;
        }
        attention |= !report.kept.is_empty();
        deleted.extend(report.deleted.iter().cloned());
        kept.extend(report.kept.iter().map(|(name, why)| format!("{name} ({why})")));
    }
    if !deleted.is_empty() {
        text.push_str(&format!(" Deleted: {}.", deleted.join(", ")));
    }
    if !kept.is_empty() {
        text.push_str(&format!(" Kept as yours: {}.", kept.join(", ")));
    }
    (text, attention)
}

fn need_matches_repo(need: &Need, repo: &str) -> bool {
    need.repo.as_deref().is_none_or(|name| name.eq_ignore_ascii_case(repo))
}

fn recheck_scope(job: &Job, source: &str) -> Option<CheckTarget> {
    match job {
        Job::Check(Some(lane @ CheckTarget::Lane(_))) => Some(lane.clone()),
        Job::Check(_) | Job::Poll => Some(CheckTarget::Source(source.to_owned())),
        // A retry can check what is safe now; it cannot re-use consent for a failed choice.
        _ => None,
    }
}

fn backoff(failures: u32) -> UnixSecs {
    let doublings = failures.saturating_sub(1).min(16);
    (FAILURE_BACKOFF << doublings).min(MAX_FAILURE_BACKOFF)
}

fn shown(job: &Job, request: u64, result: Result<DiffReport, String>, need: Option<Need>) -> Option<Shown> {
    match job {
        Job::Diff { repo, skill, preview, copy } => {
            Some(Shown { request, repo: repo.clone(), skill: skill.clone(), preview: *preview, copy: copy.clone(), result, need })
        }
        _ => None,
    }
}

/// One line about a check the user asked for. The rows say the details. The line is cut at its end when it is too long,
/// so the reason comes first and the repository after it. `all_well` is whether nothing needs the user once the check is
/// taken in: a check that found nothing new does not mean an edit made earlier is settled.
fn summary(report: &SyncReport, all_well: bool, cfg: &Config) -> String {
    // The user sees one entry per source, so a source's types are told as one repository.
    let source = |r: &RepoReport| cfg.find_source(&r.repo_id).map_or_else(|| (r.repo_id.clone(), r.label.clone()), |s| (s.id.clone(), source_label(s)));
    let mut failed = Vec::new();
    // As the entry's "Nothing found": every type the source was checked for listed nothing, and nothing was left to do.
    let mut sources: Vec<(String, String, bool)> = Vec::new();
    for r in &report.repos {
        let (id, label) = source(r);
        if let Outcome::Failed(f) = &r.outcome {
            if !failed.iter().any(|(seen, ..): &(String, String, _)| *seen == id) {
                failed.push((id.clone(), label.clone(), f));
            }
        }
        let empty = r.lists_nothing && r.skills.is_empty() && r.plugins.is_empty();
        match sources.iter_mut().find(|(seen, ..)| *seen == id) {
            Some(entry) => entry.2 &= empty,
            None => sources.push((id, label, empty)),
        }
    }
    let empty: Vec<_> = sources.iter().filter(|(.., empty)| *empty).collect();
    let any = |f: fn(&Outcome) -> bool| report.repos.iter().any(|r| f(&r.outcome));
    // Each sentence names the types of the lanes it is about, so a source that only changed skills says "skills".
    let items = |about: &dyn Fn(&RepoReport) -> bool| {
        crate::board::item_nouns(report.repos.iter().filter(|r| about(r)).filter_map(|r| cfg.find(&r.repo_id).map(|s| s.kind))).1
    };
    let emptied = || items(&|r| empty.iter().any(|(id, ..)| *id == source(r).0));
    match failed.as_slice() {
        _ if report.repos.is_empty() => "There is nothing to check: no repository is enabled".to_string(),
        [(_, label, failure)] => format!("{} ({label})", capitalized(&failure.message)),
        [_, ..] => format!("{} repositories could not be checked", failed.len()),
        [] if any(|o| matches!(o, Outcome::Cancelled)) => "The check was stopped".to_string(),
        [] if any(|o| matches!(o, Outcome::NeedsAttention)) => {
            format!("Checked: some {} need your attention", items(&|r| matches!(r.outcome, Outcome::NeedsAttention)))
        }
        [] if empty.len() == 1 => format!("Checked: no {} found ({})", emptied(), empty[0].1),
        [] if !empty.is_empty() => format!("Checked: no {} found in {} repositories", emptied(), empty.len()),
        [] if any(|o| matches!(o, Outcome::Synced)) => format!("Checked: {} were updated", items(&|r| matches!(r.outcome, Outcome::Synced))),
        [] if all_well => "Checked: everything is up to date".to_string(),
        [] => "Checked: nothing new on GitHub".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::RepoSpec;
    use crate::engine::{Failure, RepoReport};
    use crate::github::FailureKind;

    fn repo_report(label: &str, outcome: Outcome) -> RepoReport {
        RepoReport {
            repo_id: label.to_string(),
            label: label.to_string(),
            outcome,
            skills: Vec::new(),
            plugins: Vec::new(),
            rejected: Vec::new(),
            stats: Default::default(),
            downloaded: 0,
            finished_at: 0,
            lists_nothing: false,
            copies: Vec::new(),
        }
    }

    fn checked(repos: Vec<RepoReport>) -> SyncReport {
        SyncReport { repos, notes: Vec::new(), warnings: Vec::new(), seen: Vec::new() }
    }

    fn failed_check(label: &str, message: &str) -> SyncReport {
        let outcome = Outcome::Failed(Failure { kind: FailureKind::Network, message: message.to_string(), retry_at: None, need: None });
        checked(vec![repo_report(label, outcome)])
    }

    #[test]
    fn a_failed_check_says_why_first_because_the_status_line_cuts_the_end() {
        let none = Config::default();
        let lost = failed_check("owner/repo@main : skills", "the connection was lost");
        assert_eq!(summary(&lost, false, &none), "The connection was lost (owner/repo@main : skills)");
        let refused = failed_check("owner/repo@main : skills", "GitHub refused access to owner/repo");
        assert_eq!(summary(&refused, false, &none), "GitHub refused access to owner/repo (owner/repo@main : skills)");
    }

    #[test]
    fn a_check_that_found_no_skills_does_not_say_everything_is_up_to_date() {
        let none = Config::default();
        let empty = |label| RepoReport { lists_nothing: true, ..repo_report(label, Outcome::Unchanged) };
        assert_eq!(summary(&checked(vec![empty("o/a"), repo_report("o/b", Outcome::Synced)]), false, &none), "Checked: no skills found (o/a)");
        assert_eq!(summary(&checked(vec![empty("o/a"), empty("o/b")]), false, &none), "Checked: no skills found in 2 repositories");
        // Skills that need the user come first.
        let attention = checked(vec![empty("o/a"), repo_report("o/b", Outcome::NeedsAttention)]);
        assert_eq!(summary(&attention, false, &none), "Checked: some skills need your attention");
        assert_eq!(summary(&checked(vec![repo_report("o/b", Outcome::Unchanged)]), true, &none), "Checked: everything is up to date");
    }

    #[test]
    fn a_check_is_told_per_source_not_per_type() {
        let mut cfg = Config::default();
        let (id, lanes) = crate::sources::allocate_source_ids("kit", &mut cfg.taken_ids());
        let source = crate::sources::SourceConfig { id, repo: "o/kit".into(), path: "skills".into(), lanes, ..Default::default() };
        cfg.add_source_config(source.clone()).unwrap();
        let label = crate::board::source_label(&source);
        let kinds = [SourceKind::Skills, SourceKind::Agents, SourceKind::Instructions, SourceKind::Plugins];
        let lanes = |outcome: fn(SourceKind) -> (Outcome, bool)| {
            checked(
                kinds
                    .iter()
                    .map(|&kind| {
                        let (outcome, lists_nothing) = outcome(kind);
                        RepoReport { repo_id: source.lanes.id(kind).unwrap().into(), lists_nothing, ..repo_report(&format!("{kind:?} lane"), outcome) }
                    })
                    .collect(),
            )
        };
        let nothing = lanes(|_| (Outcome::Unchanged, true));
        assert_eq!(summary(&nothing, false, &cfg), format!("Checked: no items found ({label})"));
        // A type the source does not have is no news while another type of it was installed, and the line names only
        // the type that changed, as the band above it does.
        let only_skills = lanes(|kind| if kind == SourceKind::Skills { (Outcome::Synced, false) } else { (Outcome::Unchanged, true) });
        assert_eq!(summary(&only_skills, false, &cfg), "Checked: skills were updated");
        let both = lanes(|kind| match kind {
            SourceKind::Skills | SourceKind::Agents => (Outcome::Synced, false),
            _ => (Outcome::Unchanged, true),
        });
        assert_eq!(summary(&both, false, &cfg), "Checked: items were updated");
        let agent_waits = lanes(|kind| match kind {
            SourceKind::Skills => (Outcome::Synced, false),
            SourceKind::Agents => (Outcome::NeedsAttention, false),
            _ => (Outcome::Unchanged, true),
        });
        assert_eq!(summary(&agent_waits, false, &cfg), "Checked: some agents need your attention");
        let lost = Failure { kind: FailureKind::Network, message: "the connection was lost".into(), retry_at: None, need: None };
        let failed = checked(
            kinds.iter().map(|&k| RepoReport { repo_id: source.lanes.id(k).unwrap().into(), ..repo_report("lane", Outcome::Failed(lost.clone())) }).collect(),
        );
        assert_eq!(summary(&failed, false, &cfg), format!("The connection was lost ({label})"));
    }

    #[test]
    fn the_wait_after_failures_doubles_up_to_an_hour() {
        let waits: Vec<UnixSecs> = (1..=7).map(backoff).collect();
        assert_eq!(waits, [300, 600, 1200, 2400, 3600, 3600, 3600]);
        assert_eq!(backoff(u32::MAX), MAX_FAILURE_BACKOFF);
    }

    #[test]
    fn historical_choices_run_before_queued_checks() {
        let mut app = App::new(Config::default(), PathBuf::from("skills"));
        app.queue.clear();
        app.want(Job::Check(None));
        let choice = Job::Resolve { repo: "r".into(), skill: "alpha".into(), how: Resolution::PauseHistory, copy: CopyRef::copilot() };
        app.want(choice.clone());
        assert_eq!(app.next_order().unwrap().job, choice);
        assert!(app.next_order().is_none(), "only one worker owns the engine");
    }

    fn signin_empty_queue() -> App {
        let mut app = App::new(Config::default(), PathBuf::from("unused"));
        app.queue.clear();
        app
    }

    fn signin_expect_origin(app: &mut App, job: Job, origin: ActionOrigin) {
        let order = app.next_order().expect("job expected");
        assert_eq!(order.job, job);
        app.finish(app_update_done(order.job, app.update_generation, Ok(Answer::Planned)), 0);
        assert_eq!(app.finished_origin(), origin);
    }

    #[test]
    fn signin_job_merges_keep_the_strongest_origin_in_both_arrival_orders() {
        use ActionOrigin::*;
        let scoped = Job::check_source("s".into());
        for (first, second) in [(TraySyncNow, SourceTryAgain), (SourceTryAgain, TraySyncNow)] {
            let mut app = signin_empty_queue();
            assert!(app.want_from(scoped.clone(), first));
            assert!(!app.want_from(scoped.clone(), second));
            signin_expect_origin(&mut app, scoped.clone(), SourceTryAgain);
            assert!(app.is_idle());
        }
        for covered in [Job::Poll, scoped, Job::Look] {
            for (first, second) in [(TraySyncNow, SourceTryAgain), (SourceTryAgain, TraySyncNow)] {
                let mut app = signin_empty_queue();
                assert!(app.want_from(Job::Check(None), first));
                assert!(!app.want_from(covered.clone(), second));
                signin_expect_origin(&mut app, Job::Check(None), SourceTryAgain);
                assert!(app.is_idle());

                let mut app = signin_empty_queue();
                assert!(app.want_from(covered.clone(), first));
                assert!(app.want_from(Job::Check(None), second));
                signin_expect_origin(&mut app, Job::Check(None), SourceTryAgain);
                assert!(app.is_idle());
            }
        }
    }

    #[test]
    fn signin_origins_travel_through_plan_coverage_and_delayed_startup_without_reordering() {
        use ActionOrigin::*;
        let mut app = App::new(Config::default(), PathBuf::from("unused"));
        assert!(!app.want_from(Job::Look, WindowSyncNow));
        app.started_by_windows(0);
        assert!(!app.want_from(Job::Look, TraySyncNow));
        assert!(app.queued().is_empty());
        app.user_here();
        assert!(!app.want_from(Job::Plan, Other));
        signin_expect_origin(&mut app, Job::Startup, WindowSyncNow);

        let keep = Job::Resolve { repo: "s".into(), skill: "alpha".into(), how: Resolution::KeepMine, copy: CopyRef::copilot() };
        assert!(app.want_from(Job::Poll, BackgroundPoll));
        assert!(app.want_from(keep.clone(), Resolve));
        assert!(!app.want_from(Job::Plan, SourceTryAgain));
        signin_expect_origin(&mut app, keep, Resolve);
        signin_expect_origin(&mut app, Job::Poll, BackgroundPoll);

        assert!(app.want_from(Job::Plan, Retry));
        app.reload_before_next_job();
        signin_expect_origin(&mut app, Job::Plan, Retry);
    }

    #[test]
    fn signin_real_startup_and_timer_jobs_report_non_foreground_origins() {
        let mut app = App::new(Config::default(), PathBuf::from("unused"));
        app.queue_initial_settings_load();
        signin_expect_origin(&mut app, Job::LoadSettings, ActionOrigin::Startup);
        signin_expect_origin(&mut app, Job::Startup, ActionOrigin::Startup);
        app.started = true;
        app.next_wake = Some(0);
        app.on_timer(0);
        signin_expect_origin(&mut app, Job::Poll, ActionOrigin::ScheduledPoll);
    }

    #[test]
    fn app_deadline_survives_a_busy_skill_job_with_no_extra_timer_or_poll() {
        let mut app = App::new(Config::default(), PathBuf::from("skills"));
        app.queue.clear();
        app.started = true;
        app.update_clock = Some(ClockState::default());
        app.next_wake = Some(50);
        assert_eq!(app.arm(50), Some(50));
        app.on_timer(50);
        assert_eq!(app.next_order().unwrap().job, Job::Poll);
        assert_eq!(app.queued(), &[Job::ScheduledUpdate]);
        assert_eq!(app.arm(55), None);
        assert!(app.next_order().is_none());
        app.busy = None;
        assert_eq!(app.next_order().unwrap().job, Job::ScheduledUpdate);
        app.busy = None;
        app.next_wake = None;
        app.not_before = 9999; // failed skill job or no configured repositories
        assert_eq!(app.arm(61), Some(61));
        app.resumed(61);
        assert_eq!(app.arm(61), Some(61 + RESUME_GRACE));
        app.on_timer(62);
        assert!(app.is_idle());
        app.on_timer(61 + RESUME_GRACE);
        assert_eq!(app.next_order().unwrap().job, Job::ScheduledUpdate);
    }

    #[test]
    fn app_checks_honor_sign_in_grace_even_after_a_user_opens_the_window() {
        let mut app = App::new(Config::default(), PathBuf::from("skills"));
        app.started_by_windows(100);
        app.user_here();
        assert_eq!(app.next_order().unwrap().job, Job::Startup);
        app.busy = None;
        app.started = true;
        app.update_clock = Some(ClockState::default());
        assert_eq!(app.arm(101), Some(100 + SIGN_IN_GRACE));
        app.on_timer(100 + SIGN_IN_GRACE);
        assert_eq!(app.next_order().unwrap().job, Job::ScheduledUpdate);
    }

    #[test]
    fn disabling_discards_a_queued_app_update_and_revokes_a_late_staged_answer() {
        let mut app = App::new(Config::default(), PathBuf::from("skills"));
        app.cfg.app_update.timing = crate::config::UpdateTiming::OnQuit;
        app.queue.clear();
        app.started = true;
        app.update_clock = Some(ClockState::default());
        app.staged_for_quit = Some("1.2.3".parse().unwrap());
        let generation = app.update_generation;
        app.want(Job::ScheduledUpdate);
        let mut off = app.cfg().clone();
        off.app_update.enabled = false;
        app.set_cfg(off, app.skills_dir.clone());
        assert!(!app.queued().contains(&Job::ScheduledUpdate));
        let delayed = Done {
            job: Job::ScheduledUpdate,
            result: Ok(Answer::AppUpdate("staged before Off".into())),
            update: Some(UpdateState { generation, clock: app.update_clock, staged: Some("1.2.3".parse().unwrap()), status: None, disk: None, restart: None }),
            seen: None,
            destinations: None,
            next_wake: None,
            last_checks: vec![],
            kept: vec![],
            facts: vec![],
            plugin_records: vec![],
            lists_nothing: vec![],
            private: vec![],
            copy_records: vec![],
            stamp: None,
            settings: None,
            config_saves: vec![],
            settings_checked: true,
        };
        assert!(app.finish(delayed, 100).feedback.is_none());
        assert!(!app.has_quit_update());
        app.queue.clear();
        assert_eq!(app.arm(101), None);
        assert!(app.want(Job::AppUpdate(Action::Check)));
    }

    #[test]
    fn plugin_app_does_not_queue_the_first_check_when_approval_fails_after_save() {
        let mut app = App::new(Config::default(), PathBuf::from("unused"));
        app.queue.clear();
        app.preview_location("https://github.com/o/r/tree/main", None).unwrap();
        app.queue.clear();
        let draft = app.draft.as_mut().unwrap();
        draft.stage = DraftStage::Saving;
        let source = SourceConfig {
            id: "o-r".into(),
            repo: "o/r".into(),
            branch: "main".into(),
            lanes: crate::sources::Lanes::default().with(SourceKind::Plugins, "o-r".into()),
            ..SourceConfig::default()
        };
        let preview = LocationPreview {
            source: source.clone(),
            branch: "main".into(),
            follows_default: false,
            types: crate::sources::Types::default(),
            inventory: crate::inventory::Inventory::default(),
            destinations: vec![],
        };
        let job = Job::SaveSource(draft.input.clone(), Arc::new(PreviewSnapshot::new(preview)), Box::new(draft.settings.clone()), true);
        let message = "The source was saved, but its plugins could not be approved.";
        let done = app_update_done(job, app.update_generation, Ok(Answer::SourceSaved { source, approved: Err(message.into()) }));
        assert_eq!(app.finish(done, 10).feedback.as_deref(), Some(message));
        assert!(app.cfg.find_source("o-r").is_some(), "the source was already saved");
        assert!(app.queue.is_empty(), "do not start the first check after this refusal");
    }

    #[test]
    fn plugin_choice_feedback_names_the_chosen_plugins_new_tag() {
        use crate::engine::{ApplyResult, PluginReport};
        use crate::plugins::{Operation, Status};
        let mut cfg = Config::default();
        let id = cfg.add_source(SourceKind::Plugins, &RepoSpec::parse("https://github.com/o/r/tree/main").unwrap(), None, false).id.clone();
        let mut app = App::new(cfg, PathBuf::from("unused"));
        let job = Job::ResolvePlugin { repo: id.clone(), choice: Choice::Approve { name: "alpha".into(), publisher: None } };
        let plugin =
            |name: &str, status, result| PluginReport { name: name.into(), version: None, publisher: None, path: None, status, choices: Vec::new(), result };
        let report = RepoReport {
            repo_id: id,
            plugins: vec![
                plugin("beta", Status::NeedsApproval, ApplyResult::NotApplicable),
                plugin("alpha", Status::Planned(Operation::Approve), ApplyResult::Done),
            ],
            ..repo_report("o/r", Outcome::NeedsAttention)
        };
        let done = app_update_done(job, app.update_generation, Ok(Answer::PluginResolved(report)));
        assert_eq!(app.finish(done, 10).feedback.as_deref(), Some("alpha: Up to date."));
    }

    #[test]
    fn plugin_choice_errors_reach_the_source_detail_even_without_a_report() {
        let mut cfg = Config::default();
        let id = cfg.add_source(SourceKind::Plugins, &RepoSpec::parse("https://github.com/o/r/tree/main").unwrap(), None, false).id.clone();
        let mut app = App::new(cfg, PathBuf::from("unused"));
        let job = Job::ResolvePlugin { repo: id, choice: Choice::Uninstall("alpha".into()) };
        let why = "Could not save the plugin record.";
        let done = app_update_done(job, app.update_generation, Err(EngineError::Failed(why.into())));
        assert_eq!(app.finish(done, 10).feedback.as_deref(), Some(why));
        let view = app.board.views(&app.cfg, 10).remove(0);
        assert_eq!(view.detail.as_deref(), Some(why));
        assert_eq!(view.level, Level::Error);
    }

    #[test]
    fn destination_reset_saves_all_types_together_without_a_check() {
        let mut cfg = Config::from_lanes(vec![RepoConfig { id: "s".into(), repo: "o/s".into(), ..RepoConfig::default() }]);
        let id = cfg.add_custom_destination("Team").unwrap();
        for (kind, folder) in ROUTED.into_iter().zip([r"D:\team\skills", r"D:\team\agents", r"D:\team\instructions"]) {
            cfg.set_custom_folder(&id, kind, Some(folder)).unwrap();
            cfg.set_source_route("s", &id, kind, Some(true)).unwrap();
        }
        cfg.set_custom_folder(&id, SourceKind::Agents, None).unwrap();
        cfg.set_source_route("s", crate::destination::CODEX, SourceKind::Skills, Some(true)).unwrap();
        let mut app = App::new(cfg, "unused".into());
        app.queue.clear();
        assert_eq!(app.edit_source_destination("s", &id, SourceRouteEdit::Reset), Ok(true));
        let order = app.next_order().unwrap();
        let [save] = order.config_saves.as_slice() else { panic!("reset saves every choice at once") };
        let source = save.after.find_source("s").unwrap();
        assert!(!source.destinations.contains_key(&id), "reset also clears choices for types without a folder");
        assert_eq!(source.destinations[crate::destination::CODEX].skills, Some(true));
        let mut done = app_update_done(order.job, app.update_generation, Ok(Answer::Planned));
        done.config_saves.push(save.clone().outcome(Ok(())));
        app.finish(done, 10);
        assert!(app.queued().is_empty(), "a destination save must not start a sync");
    }

    #[test]
    fn destination_route_on_checks_only_its_lane_and_custom_add_saves_without_a_check() {
        use crate::destination::CODEX;
        let cfg = Config::from_lanes(vec![
            RepoConfig { id: "s".into(), repo: "o/s".into(), ..RepoConfig::default() },
            RepoConfig { id: "t".into(), repo: "o/t".into(), ..RepoConfig::default() },
        ]);
        let mut app = App::new(cfg, "unused".into());
        app.queue.clear();

        assert_eq!(app.edit_destinations(|cfg| cfg.add_custom_destination("Team").map(drop)), Ok(true));
        assert!(finish_save(&mut app).is_empty(), "adding a destination must not start a check");
        assert!(app.cfg().destination_list().iter().any(|dest| dest.name == "Team"));

        assert_eq!(app.edit_source_destination("s", CODEX, SourceRouteEdit::Set(SourceKind::Skills, Some(true))), Ok(true));
        assert_eq!(finish_save(&mut app), [Job::check_lane("s".into())], "only the source turned on for Codex is checked");
        assert_eq!(app.cfg().find_source("s").unwrap().destinations[CODEX].skills, Some(true));

        let mut app = App::new(app.cfg().clone(), "unused".into());
        app.queue.clear();
        assert_eq!(app.edit_source_destination("s", CODEX, SourceRouteEdit::Set(SourceKind::Skills, Some(false))), Ok(true));
        assert!(finish_save(&mut app).is_empty(), "turning a source off for Codex checks nothing");
    }

    /// Hands the one waiting settings save to a worker that saved it, and returns the jobs queued after it.
    fn finish_save(app: &mut App) -> Vec<Job> {
        let order = app.next_order().unwrap();
        let [save] = order.config_saves.as_slice() else { panic!("one settings save") };
        let mut done = app_update_done(order.job, app.update_generation, Ok(Answer::Planned));
        done.config_saves.push(save.clone().outcome(Ok(())));
        app.finish(done, 10);
        app.queue.iter().cloned().collect()
    }

    #[test]
    fn turning_codex_on_by_default_checks_only_the_skills_lanes_that_follow_the_default() {
        use crate::destination::CODEX;
        let lane = |id: &str, kind| RepoConfig { id: id.into(), repo: format!("o/{id}"), kind, ..RepoConfig::default() };
        let mut cfg = Config::from_lanes(vec![
            lane("follows", SourceKind::Skills),
            lane("opted-out", SourceKind::Skills),
            lane("agents", SourceKind::Agents),
            RepoConfig { enabled: false, ..lane("paused", SourceKind::Skills) },
        ]);
        cfg.set_source_route("opted-out", CODEX, SourceKind::Skills, Some(false)).unwrap();
        let mut app = App::new(cfg, "unused".into());
        app.queue.clear();
        let on = |cfg: &mut Config| cfg.set_destination_default(CODEX, SourceKind::Skills, Some(true)).map(|()| CODEX.to_owned());
        assert_eq!(app.edit_destination(on), Ok(true));
        assert_eq!(finish_save(&mut app), [Job::check_lane("follows".into())]);
    }

    #[test]
    fn turning_off_renaming_moving_or_removing_a_destination_checks_nothing() {
        let mut cfg = Config::from_lanes(vec![RepoConfig { id: "s".into(), repo: "o/s".into(), ..RepoConfig::default() }]);
        let id = cfg.add_custom_destination("Team").unwrap();
        cfg.set_custom_folder(&id, SourceKind::Skills, Some(r"D:\team\skills")).unwrap();
        cfg.set_destination_default(&id, SourceKind::Skills, Some(true)).unwrap();
        assert!(cfg.delivers("s", &id, SourceKind::Skills));
        let mut app = App::new(cfg, "unused".into());
        app.queue.clear();
        let dest = id.clone();
        assert_eq!(app.edit_destination(|cfg| cfg.rename_custom_destination(&dest, "Shared").map(|()| dest.clone())), Ok(true));
        assert!(finish_save(&mut app).is_empty(), "rename");
        assert_eq!(app.edit_destination(|cfg| cfg.set_custom_folder(&dest, SourceKind::Skills, Some(r"E:\moved\skills")).map(|()| dest.clone())), Ok(true));
        assert!(finish_save(&mut app).is_empty(), "a folder moved from one place to another");
        assert_eq!(app.edit_destination(|cfg| cfg.set_destination_default(&dest, SourceKind::Skills, Some(false)).map(|()| dest.clone())), Ok(true));
        assert!(finish_save(&mut app).is_empty(), "off");
        assert_eq!(app.edit_destinations(|cfg| cfg.remove_custom_destination(&dest)), Ok(true));
        assert!(finish_save(&mut app).is_empty(), "remove");
    }

    #[test]
    fn a_poll_never_lists_the_destinations_but_a_save_it_carried_gets_a_plan_that_does() {
        let mut app = App::new(Config::from_lanes(vec![RepoConfig { id: "s".into(), repo: "o/s".into(), ..RepoConfig::default() }]), "unused".into());
        app.queue.clear();
        app.want(Job::Poll);
        assert!(app.edit_destinations(|cfg| cfg.add_custom_destination("Team").map(drop)).is_ok());
        let order = app.next_order().unwrap();
        assert_eq!((order.job.clone(), order.config_saves.len()), (Job::Poll, 1), "the save rides on the poll");
        assert!(!order.list_destinations);
        let mut done = app_update_done(Job::Poll, app.update_generation, Ok(Answer::Planned));
        done.config_saves.push(order.config_saves[0].clone().outcome(Ok(())));
        app.finish(done, 10);
        assert_eq!(app.queued(), &[Job::Plan]);
        assert!(app.next_order().unwrap().list_destinations);
    }

    #[test]
    fn the_listed_problems_are_shown_only_while_the_settings_are_the_ones_listed() {
        use crate::destination::CODEX;
        let mut cfg = Config::default();
        let mut app = App::new(cfg.clone(), "unused".into());
        let mut found = cfg.destination_list();
        found[2].problem = Some("The Skills folder overlaps the Copilot skills folder.".into());
        found[2].types[0].folder = Some(r"D:\codex".into());
        let mut done = app_update_done(Job::Plan, app.update_generation, Ok(Answer::Planned));
        done.destinations = Some((cfg.clone(), found.clone()));
        app.finish(done, 10);
        assert_eq!(app.destination_list(), found);
        cfg.set_destination_default(CODEX, SourceKind::Skills, Some(true)).unwrap();
        app.cfg = cfg.clone();
        assert_eq!(app.destination_list(), cfg.destination_list(), "a list made from other settings is never shown");
    }

    #[test]
    fn a_reload_lists_the_destinations_again_only_when_it_changed_the_settings_they_were_listed_for() {
        let listed = Config::default();
        let loaded =
            |config: &Config| LoadedSettings { config: config.clone(), skills_dir: "unused".into(), portable: false, first_run: false, local_stamp: None };
        let mut app = App::new(listed.clone(), "unused".into());
        app.queue.clear();
        app.list_destinations();
        let order = app.next_order().unwrap();
        let mut done = app_update_done(order.job, order.update_generation, Ok(Answer::Planned));
        done.destinations = Some((listed.clone(), listed.destination_list()));
        app.finish(done, 10);
        app.request_settings_reload();
        let order = app.next_order().unwrap();
        assert!(!order.list_destinations, "asking for a reload lists nothing by itself");
        app.settings_reloaded(loaded(&listed), &order.job);
        app.busy = None;
        app.queue.clear();
        app.want(Job::Plan);
        assert!(!app.next_order().unwrap().list_destinations, "an unchanged reload keeps the list");
        app.busy = None;
        let mut changed = listed.clone();
        changed.add_custom_destination("Team").unwrap();
        app.settings_reloaded(loaded(&changed), &Job::Plan);
        app.queue.clear();
        app.want(Job::Plan);
        let order = app.next_order().unwrap();
        assert!(order.list_destinations, "a changed one lists them again");
        let mut done = app_update_done(order.job, order.update_generation, Ok(Answer::Planned));
        done.destinations = Some((changed.clone(), changed.destination_list()));
        app.finish(done, 10);
        // The same settings with another skills folder: Copilot's row shows that folder.
        let moved = LoadedSettings { skills_dir: "elsewhere".into(), ..loaded(&changed) };
        app.settings_reloaded(moved, &Job::Plan);
        app.queue.clear();
        app.want(Job::Plan);
        assert!(app.next_order().unwrap().list_destinations, "a moved skills folder lists them again");
    }

    #[test]
    fn starting_up_lists_no_destinations_until_settings_asks_for_them() {
        let mut app = App::new(Config::default(), "unused".into());
        app.queue_initial_settings_load();
        let order = app.next_order().unwrap();
        assert_eq!(order.job, Job::LoadSettings);
        assert!(!order.list_destinations, "loading the settings lists nothing");
        // The settings on disk name a source and another skills folder: neither is what the app started with.
        let config = Config::from_lanes(vec![RepoConfig { id: "s".into(), repo: "o/s".into(), ..RepoConfig::default() }]);
        app.settings_reloaded(LoadedSettings { config, skills_dir: "elsewhere".into(), portable: false, first_run: false, local_stamp: None }, &order.job);
        app.finish(app_update_done(order.job, order.update_generation, Ok(Answer::Planned)), 10);
        let order = app.next_order().unwrap();
        assert_eq!(order.job, Job::Startup);
        assert!(!order.list_destinations, "nor does the first look");
        app.busy = None;
        app.list_destinations();
        assert!(app.next_order().unwrap().list_destinations, "Settings shown lists them");
    }

    #[test]
    fn a_settings_reload_without_a_check_does_not_say_a_check_is_running() {
        use crate::destination::CODEX;
        let mut app = App::new(Config::default(), "unused".into());
        app.busy = None;
        app.queue.clear();
        app.request_settings_reload();
        let on = |cfg: &mut Config| cfg.set_destination_default(CODEX, SourceKind::Skills, Some(true)).map(|()| CODEX.to_owned());
        let refusal = app.edit_destination(on).unwrap_err();
        assert_ne!(refusal, CHECK_RUNNING, "only a reload waits");
        app.want(Job::Check(None));
        assert_eq!(app.edit_destination(on), Err(CHECK_RUNNING.into()), "a check is queued");
    }

    #[test]
    fn a_second_destination_edit_waits_for_the_first_to_be_saved() {
        use crate::destination::{CLAUDE, CODEX};
        let mut app = App::new(Config::default(), "unused".into());
        app.queue.clear();
        let on = |dest: &'static str| move |cfg: &mut Config| cfg.set_destination_default(dest, SourceKind::Skills, Some(true)).map(|()| dest.to_owned());
        assert_eq!(app.edit_destination(on(CODEX)), Ok(true));
        assert_eq!(app.edit_destination(on(CLAUDE)), Err(STILL_SAVING.into()), "queued");
        let order = app.next_order().unwrap();
        assert_eq!(app.edit_destination(on(CLAUDE)), Err(STILL_SAVING.into()), "sent, not yet answered");
        let mut done = app_update_done(order.job, app.update_generation, Ok(Answer::Planned));
        done.config_saves.push(order.config_saves[0].clone().outcome(Ok(())));
        app.finish(done, 10);
        assert_eq!(app.edit_destination(on(CLAUDE)), Ok(true));
    }

    #[test]
    fn a_per_source_reset_to_a_default_that_is_on_checks_that_lane() {
        use crate::destination::CODEX;
        let mut cfg = Config::from_lanes(vec![RepoConfig { id: "s".into(), repo: "o/s".into(), ..RepoConfig::default() }]);
        cfg.set_destination_default(CODEX, SourceKind::Skills, Some(true)).unwrap();
        cfg.set_source_route("s", CODEX, SourceKind::Skills, Some(false)).unwrap();
        let mut app = App::new(cfg, "unused".into());
        app.queue.clear();
        assert_eq!(app.edit_source_destination("s", CODEX, SourceRouteEdit::Reset), Ok(true));
        assert_eq!(finish_save(&mut app), [Job::check_lane("s".into())]);
    }

    #[test]
    fn turning_a_custom_default_on_checks_the_agents_lane_it_now_reaches() {
        let lane = |id: &str, kind| RepoConfig { id: id.into(), repo: format!("o/{id}"), kind, ..RepoConfig::default() };
        let mut cfg = Config::from_lanes(vec![lane("skills", SourceKind::Skills), lane("agents", SourceKind::Agents)]);
        let id = cfg.add_custom_destination("Team").unwrap();
        cfg.set_custom_folder(&id, SourceKind::Agents, Some(r"D:\team\agents")).unwrap();
        let mut app = App::new(cfg, "unused".into());
        app.queue.clear();
        assert_eq!(app.edit_destination(|cfg| cfg.set_destination_default(&id, SourceKind::Agents, Some(true)).map(|()| id.clone())), Ok(true));
        assert_eq!(finish_save(&mut app), [Job::check_lane("agents".into())]);
    }

    #[test]
    fn queued_and_running_checks_refuse_destination_edits() {
        let cfg = Config::from_lanes(vec![RepoConfig { id: "s".into(), repo: "o/s".into(), ..RepoConfig::default() }]);
        let mut app = App::new(cfg.clone(), "unused".into());
        app.preview_location("o/new", None).unwrap();
        app.queue.clear();
        let ticket = app.draft().unwrap().input.ticket;
        let refuse = |app: &mut App| {
            let dest = crate::destination::CODEX;
            let choice = SourceRouteEdit::Set(SourceKind::Skills, Some(true));
            assert!(app.edit_destinations(|_| panic!("a pending check must refuse the edit first")).is_err());
            assert!(app.edit_source_destination("s", dest, choice).is_err());
            assert!(app.edit_draft_destination(ticket, dest, choice).is_err());
            assert_eq!(app.cfg(), &cfg);
            assert!(app.draft().unwrap().settings.destinations.is_empty());
        };
        app.want(Job::Check(None));
        refuse(&mut app);
        let order = app.next_order().unwrap();
        assert_eq!(order.job, Job::Check(None));
        assert!(order.config_saves.is_empty());
        refuse(&mut app);
        assert!(app.queued().is_empty());
    }

    #[test]
    fn turning_a_type_on_checks_its_lane_now() {
        let mut before = Config::default();
        let (id, lanes) = crate::sources::allocate_source_ids("s", &mut before.taken_ids());
        let mut source = SourceConfig { id: id.clone(), repo: "o/s".into(), lanes, ..SourceConfig::default() };
        source.set_type(SourceKind::Agents, Some(false));
        before.add_source_config(source).unwrap();
        let mut after = before.clone();
        after.edit(|sources, _| sources[0].set_type(SourceKind::Agents, Some(true)));
        let lane = |kind| after.find_source(&id).and_then(|s| s.lanes.id(kind)).unwrap().to_owned();
        let (agents, skills) = (lane(SourceKind::Agents), lane(SourceKind::Skills));
        assert!(before.find(&agents).is_none() && after.find(&agents).is_some_and(|r| r.enabled));

        let mut app = App::new(before.clone(), PathBuf::from("unused"));
        app.queue.clear();
        let mut done = app_update_done(Job::Plan, app.update_generation, Ok(Answer::Planned));
        done.config_saves = vec![
            ConfigSave { before, after: after.clone(), portable: false, revert_on_failure: false, intent: SaveIntent::CheckNewLanes, dest: None }
                .outcome(Ok(())),
        ];
        app.finish(done, 10);
        assert_eq!(app.cfg, after);
        assert!(app.queue.contains(&Job::check_lane(agents)), "the lane turned on is checked: {:?}", app.queue);
        assert!(!app.queue.contains(&Job::check_lane(skills)), "a lane that was on already waits for its schedule");
    }

    fn app_update_done(job: Job, generation: u64, result: Result<Answer, EngineError>) -> Done {
        Done {
            job,
            result,
            update: Some(UpdateState { generation, clock: None, staged: None, status: None, disk: None, restart: None }),
            seen: None,
            destinations: None,
            next_wake: None,
            last_checks: vec![],
            kept: vec![],
            facts: vec![],
            plugin_records: vec![],
            lists_nothing: vec![],
            private: vec![],
            copy_records: vec![],
            stamp: None,
            settings: None,
            config_saves: vec![],
            settings_checked: false,
        }
    }

    #[test]
    fn only_an_install_the_user_asked_for_or_a_current_schedule_restarts_the_tray() {
        let mut app = App::new(Config::default(), PathBuf::from("skills"));
        let generation = app.update_generation;
        let installed = || Ok(Answer::AppUpdate("Installed 1.2.3 on disk (both programs).".into()));
        let mut restarts = |job: Job, generation: u64, result| app.finish(app_update_done(job, generation, result), 100).restart;
        assert!(restarts(Job::AppUpdate(Action::Install), generation, installed()));
        assert!(restarts(Job::ScheduledUpdate, generation, installed()));
        // The settings changed while it ran: the answer is stale, whatever it did.
        assert!(!restarts(Job::ScheduledUpdate, generation.wrapping_add(1), installed()));
        assert!(!restarts(Job::AppUpdate(Action::Check), generation, installed()));
        assert!(!restarts(Job::InstallOnQuit { before: Instant::now() }, generation, installed()));
        assert!(!restarts(Job::AppUpdate(Action::Install), generation, Err(EngineError::Failed("the download failed".into()))));
        assert!(!restarts(Job::Check(None), generation, Ok(Answer::Flushed)));
        app.quit();
        for job in [Job::AppUpdate(Action::Install), Job::ScheduledUpdate] {
            assert!(!app.finish(app_update_done(job, generation, installed()), 100).restart);
        }
    }

    #[test]
    fn a_restarted_tray_says_so_when_its_first_look_is_done() {
        let started = || {
            let tracking = crate::engine::Tracking { check: crate::verify::Check::Full, volume_changed: false, journal: false, folder_missing: false };
            let verify = crate::engine::VerifyReport {
                skills: vec![],
                lanes: vec![],
                orphans: vec![],
                stats: Default::default(),
                tracking,
                notes: vec![],
                warnings: vec![],
                copies: vec![],
            };
            let report = crate::engine::StartupReport { verify, problem: None };
            Done { update: None, ..app_update_done(Job::Startup, 0, Ok(Answer::Started(report))) }
        };
        let mut app = App::new(Config::default(), PathBuf::from("skills"));
        app.restarted("1.2.3", 100);
        assert_eq!(app.finish(started(), 101).feedback.as_deref(), Some("Restarted after the app update. Now running 1.2.3."));
        assert_eq!(app.finish(started(), 102).feedback, None, "said once");
    }

    #[test]
    fn an_engine_error_reads_as_a_sentence() {
        assert_eq!(capitalized("another check"), "Another check");
        assert_eq!(capitalized(""), "");
    }
}
