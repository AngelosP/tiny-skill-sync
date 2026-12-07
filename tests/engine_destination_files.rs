//! Agents and instructions in a custom destination: the engine against a fake GitHub, with the custom folders made
//! under the test's own root. A custom destination is a complete namespace like Copilot's: its own folders, record
//! file and leaf work folder, so a file edited, held or half-changed in one never decides anything in another.

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicI64;

use common::*;
use tiny_skill_sync::apply::Step;
use tiny_skill_sync::config::Config;
use tiny_skill_sync::destination::{COPILOT, leaf_work_dir};
use tiny_skill_sync::engine::{Access, ApplyResult, CopyReport, Engine, LocalStatus, Outcome, RepoReport, Resolution, SkillReport, SyncOptions, SyncReport};
use tiny_skill_sync::github::{FailureKind, RemoteError};
use tiny_skill_sync::reconcile::{Hold, LocalState, Verdict};
use tiny_skill_sync::source::SourceKind::{self, Agents, Instructions, Skills};
use tiny_skill_sync::sources::{SourceConfig, allocate_source_ids};
use tiny_skill_sync::state::State;

const REPO: &str = "o/kit";
const AGENT: &str = "review.agent.md";
const RULE: &str = "style.instructions.md";

struct Rig {
    w: World,
    remote: Arc<FakeRemote>,
    cfg: Config,
    engine: Engine,
    clock: Arc<AtomicI64>,
    source: SourceConfig,
    team: String,
}

fn team_dir(w: &World, kind: SourceKind) -> PathBuf {
    w.root.join("team").join(match kind {
        Skills => "skills",
        Agents => "agents",
        Instructions => "instructions",
        SourceKind::Plugins => unreachable!("plugins have no folder"),
    })
}

/// One source of `kinds` from a repository that has a skill, an agent and an instruction, and a custom destination
/// "Team" that has a folder for each of `team_kinds` and takes those types by default.
fn rig(name: &str, kinds: &[SourceKind], team_kinds: &[SourceKind]) -> Rig {
    let w = World::new(name);
    let remote = FakeRemote::new();
    remote.seed(REPO, &[("skills/alpha/SKILL.md", "alpha v1"), ("agents/review.agent.md", "review v1"), ("instructions/style.instructions.md", "style v1")]);
    let mut cfg = Config::default();
    let (id, lanes) = allocate_source_ids("kit", &mut cfg.taken_ids());
    let mut source = SourceConfig { id, repo: REPO.into(), lanes, ..SourceConfig::default() };
    for kind in [Skills, Agents, Instructions, SourceKind::Plugins] {
        source.types.set(kind, kinds.contains(&kind));
    }
    cfg.add_source_config(source.clone()).unwrap();
    let team = cfg.add_custom_destination("Team").unwrap();
    for &kind in team_kinds {
        cfg.set_custom_folder(&team, kind, Some(team_dir(&w, kind).to_str().unwrap())).unwrap();
        cfg.set_destination_default(&team, kind, Some(true)).unwrap();
    }
    let (engine, clock) = w.engine_at(&remote, &FakeTokens::none());
    Rig { w, remote, cfg, engine, clock, source, team }
}

impl Rig {
    fn lane(&self, kind: SourceKind) -> String {
        self.source.lanes.id(kind).unwrap().to_owned()
    }

    fn sync(&mut self) -> SyncReport {
        sync_all(&mut self.engine, &self.cfg)
    }

    fn advance(&self, secs: i64) {
        self.clock.fetch_add(secs, std::sync::atomic::Ordering::Relaxed);
    }

    fn team_file(&self, kind: SourceKind, name: &str) -> PathBuf {
        find(&team_dir(&self.w, kind), name).unwrap_or_else(|| panic!("{name} is not in Team's {kind:?} folder"))
    }

    fn copilot_file(&self, folder: &str, name: &str) -> PathBuf {
        find(&self.w.root.join(folder), name).unwrap_or_else(|| panic!("{name} is not in Copilot's {folder} folder"))
    }

    fn record(&self, dest: &str) -> State {
        State::load_sources_with(&self.w.paths().state_file_for(dest), false).unwrap_or_else(|e| panic!("{dest}'s record cannot be read: {e:?}")).state
    }

    fn with_hook(mut self, hook: impl FnMut(Step) -> Result<(), RemoteError> + Send + 'static) -> Rig {
        self.engine.set_step_hook(hook);
        self
    }
}

fn find(dir: &Path, name: &str) -> Option<PathBuf> {
    for entry in fs::read_dir(dir).ok()?.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if let Some(found) = find(&path, name) {
                return Some(found);
            }
        } else if entry.file_name() == name {
            return Some(path);
        }
    }
    None
}

fn lane_report<'a>(report: &'a SyncReport, id: &str) -> &'a RepoReport {
    report
        .repos
        .iter()
        .find(|r| r.repo_id == id)
        .unwrap_or_else(|| panic!("no report for {id} in {:?}", report.repos.iter().map(|r| &r.repo_id).collect::<Vec<_>>()))
}

fn copy<'a>(repo: &'a RepoReport, dest: &str) -> &'a CopyReport {
    repo.copies
        .iter()
        .find(|c| c.destination == dest)
        .unwrap_or_else(|| panic!("no copy for {dest} in {:?}", repo.copies.iter().map(|c| &c.destination).collect::<Vec<_>>()))
}

fn copy_item<'a>(repo: &'a RepoReport, dest: &str, name: &str) -> &'a SkillReport {
    copy(repo, dest).skills.iter().find(|s| s.name == name).unwrap_or_else(|| panic!("no {name} in the {dest} copy"))
}

fn interrupted(state: &State, lane: &str) -> bool {
    state.loose_sources().get(lane).is_some_and(|r| r.leaves().iter().any(|l| l.interrupted()))
}

fn only_the_owner_mark(dir: &Path) -> bool {
    fs::read_dir(dir).is_ok_and(|d| d.flatten().all(|e| e.file_name() == ".owner"))
}

/// The second time an old file is moved aside in one check is Team's: Copilot's copy is done first.
fn crash_in_the_second_copy() -> impl FnMut(Step) -> Result<(), RemoteError> + Send + 'static {
    let mut seen = 0;
    move |step| {
        if step == Step::OldMoved {
            seen += 1;
            if seen == 2 {
                return Err(RemoteError::new(FailureKind::Local, "the power went out"));
            }
        }
        Ok(())
    }
}

#[test]
fn a_custom_destination_gets_its_agents_and_instructions_unchanged_and_needs_no_skills_folder() {
    let mut r = rig("files-install", &[Skills, Agents, Instructions], &[Agents, Instructions]);

    let report = r.sync();

    let (agents, rules) = (r.lane(Agents), r.lane(Instructions));
    assert!(report.repos.iter().all(|x| matches!(x.outcome, Outcome::Synced)), "{report:?}");
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
    for (lane, kind, folder, name, body) in [(&agents, Agents, "agents", AGENT, "review v1"), (&rules, Instructions, "instructions", RULE, "style v1")] {
        let repo = lane_report(&report, lane);
        assert_eq!(repo.copies.iter().map(|c| c.destination.as_str()).collect::<Vec<_>>(), [r.team.as_str()]);
        assert_eq!(copy_item(repo, &r.team, name).result, tiny_skill_sync::engine::ApplyResult::Done);
        assert_eq!(fs::read_to_string(r.team_file(kind, name)).unwrap(), body, "Team's copy is the GitHub file unchanged");
        assert_eq!(fs::read_to_string(r.copilot_file(folder, name)).unwrap(), body, "Copilot's copy is unchanged");
        assert!(r.record(&r.team).loose_sources()[lane].leaf(name).is_some(), "Team's record owns it");
        assert!(r.w.state().loose_sources()[lane].leaf(name).is_some(), "so does Copilot's, separately");
    }
    // Skills were not asked for in Team: no copy, no folder, and no folder invented for the record either.
    assert!(lane_report(&report, &r.source.id).copies.is_empty());
    assert!(!team_dir(&r.w, Skills).exists());
    assert!(!r.w.home.join(format!("{}-no-skills", r.team)).exists());
    assert_eq!(r.w.skill_names(), ["alpha"]);
    // One listing for the source however many copies; each destination cleans up in its own leaf work folder, which
    // holds nothing but the mark that says whose it is.
    assert_eq!(r.remote.calls().tree, 1);
    for dir in [team_dir(&r.w, Agents), team_dir(&r.w, Instructions)] {
        assert!(only_the_owner_mark(&leaf_work_dir(&dir, &r.team)), "{:?}", leaf_work_dir(&dir, &r.team));
    }
    assert!(only_the_owner_mark(&r.w.root.join(".tss-leaf-work")));
    // Plugins have no copy anywhere but Copilot, even when asked.
    assert!(r.cfg.set_destination_default(&r.team, SourceKind::Plugins, Some(true)).is_err());
    assert!(r.cfg.set_source_route(&r.source.id, &r.team, SourceKind::Plugins, Some(true)).is_err());
}

#[test]
fn a_file_edited_in_one_destination_is_held_there_and_the_other_copy_keeps_updating() {
    let mut r = rig("files-one-edit", &[Agents], &[Agents]);
    r.sync();
    let agents = r.lane(Agents);
    fs::write(r.team_file(Agents, AGENT), "my own words in Team\n").unwrap();
    r.remote.put(REPO, "agents/review.agent.md", "review v2");
    r.advance(60);

    let report = r.sync();
    let repo = lane_report(&report, &agents);

    assert_eq!(skill(repo, AGENT).verdict, Verdict::Update, "Copilot updates");
    assert!(matches!(copy_item(repo, &r.team, AGENT).verdict, Verdict::Held(Hold::UpdateBlocked(_))), "{:?}", copy_item(repo, &r.team, AGENT).verdict);
    assert!(matches!(copy(repo, &r.team).outcome, Outcome::NeedsAttention), "{:?}", copy(repo, &r.team).outcome);
    assert!(matches!(repo.outcome, Outcome::Synced), "Copilot's own outcome does not carry Team's hold: {:?}", repo.outcome);
    assert_eq!(fs::read_to_string(r.copilot_file("agents", AGENT)).unwrap(), "review v2");
    assert_eq!(fs::read_to_string(r.team_file(Agents, AGENT)).unwrap(), "my own words in Team\n", "the user's edit is untouched");

    // The look at the disk says the same, one row for each copy.
    let verified = r.engine.verify(&r.cfg, Access::ReadOnly).unwrap();
    assert_eq!(status_of(&verified, AGENT), clean(), "Copilot's copy is healthy");
    let team = verified.copies.iter().find(|c| c.destination == r.team).expect("Team is looked at");
    let row = team.skills.iter().find(|k| k.name == AGENT && k.repo_id == agents).expect("Team's row");
    assert!(matches!(row.status, LocalStatus::Checked(LocalState::Dirty(_))), "{:?}", row.status);
}

#[test]
fn resolving_one_copy_of_a_file_changes_only_that_copy() {
    let mut r = rig("files-resolve", &[Agents], &[Agents]);
    r.sync();
    let agents = r.lane(Agents);
    fs::write(r.team_file(Agents, AGENT), "my own words in Team\n").unwrap();
    r.remote.put(REPO, "agents/review.agent.md", "review v2");
    r.advance(60);
    r.sync();
    let cancel = cancel_flag();

    // Looking at the copy shows Team's file, and nothing else.
    let shown = r.engine.preview_at(&r.cfg, &r.team, &agents, AGENT, &cancel).unwrap();
    assert!(format!("{shown:?}").contains("my own words in Team"), "{shown:?}");
    let diff = r.engine.diff_at(&r.cfg, &r.team, &agents, AGENT, &cancel).expect("compares Team's copy");
    assert!(diff.here && diff.on_github);
    let copilot = (snapshot_of(&r.w.root.join("agents")), snapshot_of(&r.w.root.join(".tss-leaf-work")));

    let done = r.engine.resolve_at(&r.cfg, &r.team, &agents, AGENT, Resolution::Overwrite, &cancel).expect("overwrites Team's copy");

    assert_eq!(fs::read_to_string(r.team_file(Agents, AGENT)).unwrap(), "review v2");
    assert_eq!(done.backups.len(), 1, "what was there is kept");
    assert!(done.backups[0].starts_with(leaf_work_dir(&team_dir(&r.w, Agents), &r.team)), "in Team's own work folder: {:?}", done.backups);
    assert_eq!((snapshot_of(&r.w.root.join("agents")), snapshot_of(&r.w.root.join(".tss-leaf-work"))), copilot, "Copilot's copy is untouched");
    r.advance(60);
    let report = r.sync();
    assert!(matches!(copy(lane_report(&report, &agents), &r.team).outcome, Outcome::Synced | Outcome::Unchanged));
}

#[test]
fn a_name_that_cannot_be_a_file_is_not_called_a_skill_name() {
    let r = rig("files-bad-name", &[Agents, Skills], &[Agents]);
    let (agents, skills) = (r.lane(Agents), r.lane(Skills));
    let mut engine = r.engine;
    let cancel = cancel_flag();

    for (lane, noun) in [(&agents, "file"), (&skills, "skill")] {
        let diff = engine.diff_at(&r.cfg, &r.team, lane, "a/b", &cancel).unwrap_err().to_string();
        let preview = engine.preview_at(&r.cfg, &r.team, lane, "a/b", &cancel).unwrap_err().to_string();
        for said in [diff, preview] {
            assert!(said.starts_with(&format!("'a/b' is not a {noun} name")), "{lane}: {said}");
        }
    }
}

#[test]
fn keeping_one_copy_of_a_file_as_mine_does_not_make_the_other_mine() {
    let mut r = rig("files-keep", &[Agents], &[Agents]);
    r.sync();
    let agents = r.lane(Agents);
    fs::write(r.team_file(Agents, AGENT), "my own words in Team\n").unwrap();

    r.engine.resolve_at(&r.cfg, &r.team, &agents, AGENT, Resolution::KeepMine, &cancel_flag()).unwrap();

    assert_eq!(r.engine.kept_at(&r.team, &agents), [AGENT]);
    assert!(r.engine.kept_at(COPILOT, &agents).is_empty());
    r.remote.put(REPO, "agents/review.agent.md", "review v3");
    r.advance(60);
    let report = r.sync();
    assert_eq!(skill(lane_report(&report, &agents), AGENT).verdict, Verdict::Update);
    assert_eq!(fs::read_to_string(r.copilot_file("agents", AGENT)).unwrap(), "review v3");
    assert_eq!(fs::read_to_string(r.team_file(Agents, AGENT)).unwrap(), "my own words in Team\n", "Team's copy is now the user's");
}

#[test]
fn a_comparison_of_a_file_in_one_destination_cannot_overwrite_another() {
    let mut r = rig("files-witness", &[Agents], &[Agents]);
    r.sync();
    let agents = r.lane(Agents);
    // Both copies are edited the same way, so only the comparison's own binding can tell them apart.
    fs::write(r.team_file(Agents, AGENT), "my own words\n").unwrap();
    fs::write(r.copilot_file("agents", AGENT), "my own words\n").unwrap();
    r.remote.put(REPO, "agents/review.agent.md", "review v2");
    r.advance(60);
    r.sync();
    let cancel = cancel_flag();

    r.engine.diff_at(&r.cfg, &r.team, &agents, AGENT, &cancel).unwrap();
    let before = snapshot_of(&r.w.root.join("agents"));
    let err = r.engine.resolve_at(&r.cfg, COPILOT, &agents, AGENT, Resolution::Overwrite, &cancel).unwrap_err();

    assert!(err.to_string().contains("The comparison changed"), "{err}");
    assert_eq!(snapshot_of(&r.w.root.join("agents")), before, "nothing was replaced in Copilot's folder");
    assert_eq!(fs::read_to_string(r.team_file(Agents, AGENT)).unwrap(), "my own words\n");
}

#[test]
fn a_comparison_of_a_missing_file_in_one_destination_cannot_restore_it_in_another() {
    let mut r = rig("files-witness-missing", &[Agents], &[Agents]);
    r.sync();
    let agents = r.lane(Agents);
    // With both copies gone the two comparisons look the same on disk, so only the destination tells them apart.
    let (team_path, copilot_path) = (r.team_file(Agents, AGENT), r.copilot_file("agents", AGENT));
    fs::remove_file(&team_path).unwrap();
    fs::remove_file(&copilot_path).unwrap();
    let cancel = cancel_flag();

    r.engine.diff_at(&r.cfg, &r.team, &agents, AGENT, &cancel).unwrap();
    let err = r.engine.resolve_at(&r.cfg, COPILOT, &agents, AGENT, Resolution::Overwrite, &cancel).unwrap_err();

    assert!(err.to_string().contains("The comparison changed"), "{err}");
    assert!(!copilot_path.exists(), "Copilot's copy was not put back by a comparison of Team's");
    assert!(!team_path.exists());
}

#[test]
fn moving_a_custom_folder_that_holds_files_is_refused_for_that_copy_only() {
    let mut r = rig("files-retarget", &[Agents], &[Agents]);
    r.sync();
    let agents = r.lane(Agents);
    let moved = r.w.root.join("team-moved").join("agents");
    r.cfg.set_custom_folder(&r.team, Agents, Some(moved.to_str().unwrap())).unwrap();
    r.remote.put(REPO, "agents/review.agent.md", "review v2");
    r.advance(60);

    let report = r.sync();

    let repo = lane_report(&report, &agents);
    match &copy(repo, &r.team).outcome {
        Outcome::Failed(f) => assert!(f.message.contains("is not the one that holds the files already delivered"), "{f:?}"),
        other => panic!("expected Team's copy to be refused, got {other:?}"),
    }
    assert!(!moved.exists(), "nothing was written to the new folder");
    assert_eq!(fs::read_to_string(r.team_file(Agents, AGENT)).unwrap(), "review v1");
    assert_eq!(fs::read_to_string(r.copilot_file("agents", AGENT)).unwrap(), "review v2", "Copilot is not held up");
}

#[test]
fn an_empty_listing_of_a_type_is_judged_for_each_destination_on_its_own() {
    let mut r = rig("files-empty", &[Skills, Agents], &[Agents]);
    r.sync();
    let agents = r.lane(Agents);
    r.remote.remove(REPO, "agents");
    r.advance(60);

    let report = r.sync();
    let repo = lane_report(&report, &agents);
    assert_eq!(skill(repo, AGENT).verdict, Verdict::Held(Hold::MassDeletion), "{repo:?}");
    assert_eq!(copy_item(repo, &r.team, AGENT).verdict, Verdict::Held(Hold::MassDeletion), "{repo:?}");
    r.team_file(Agents, AGENT);
    r.copilot_file("agents", AGENT);

    // Confirmed for Team: only Team's copy goes.
    let confirmed = SyncOptions { confirm_mass_delete: true, confirm_destination: Some(r.team.clone()), ..SyncOptions::default() };
    let report = sync_with(&mut r.engine, &r.cfg, confirmed);
    assert_eq!(copy_item(lane_report(&report, &agents), &r.team, AGENT).verdict, Verdict::Delete);
    assert!(find(&team_dir(&r.w, Agents), AGENT).is_none());
    assert_eq!(fs::read_to_string(r.copilot_file("agents", AGENT)).unwrap(), "review v1", "Copilot's copy stays");
}

#[test]
fn a_destination_turned_on_later_gets_its_files_even_when_github_says_nothing_changed() {
    let mut r = rig("files-late", &[Agents], &[Agents]);
    r.cfg.set_destination_default(&r.team, Agents, Some(false)).unwrap();
    r.sync();
    assert!(find(&team_dir(&r.w, Agents), AGENT).is_none(), "off: nothing is delivered");
    assert!(!r.w.paths().state_file_for(&r.team).exists());
    r.advance(3600);
    r.remote.reset();
    r.cfg.set_destination_default(&r.team, Agents, Some(true)).unwrap();

    let report = r.sync();

    let repo = lane_report(&report, &r.lane(Agents));
    assert!(matches!(repo.outcome, Outcome::Unchanged), "Copilot's copy had nothing to do: {:?}", repo.outcome);
    assert!(matches!(copy(repo, &r.team).outcome, Outcome::Synced), "{:?}", copy(repo, &r.team).outcome);
    assert_eq!(r.remote.calls().conditional, 0, "a destination with no record cannot ride on another's 304");
    assert_eq!(fs::read_to_string(r.team_file(Agents, AGENT)).unwrap(), "review v1");

    r.advance(3600);
    r.remote.reset();
    let report = r.sync();
    assert!(matches!(lane_report(&report, &r.lane(Agents)).outcome, Outcome::Unchanged));
    assert_eq!(r.remote.calls().conditional, 1, "and now every copy agrees, so one conditional request answers for both");
}

#[test]
fn a_custom_folder_inside_copilots_is_refused_and_only_that_copy_fails() {
    let mut r = rig("files-overlap", &[Agents], &[]);
    let inside = r.w.root.join("agents").join("team");
    r.cfg.set_custom_folder(&r.team, Agents, Some(inside.to_str().unwrap())).unwrap();
    r.cfg.set_destination_default(&r.team, Agents, Some(true)).unwrap();

    let report = r.sync();
    let repo = lane_report(&report, &r.lane(Agents));

    assert!(matches!(repo.outcome, Outcome::Synced), "Copilot is fine: {:?}", repo.outcome);
    match &copy(repo, &r.team).outcome {
        Outcome::Failed(f) => assert_eq!(f.kind, FailureKind::Local, "{f:?}"),
        other => panic!("expected a local failure, got {other:?}"),
    }
    assert_eq!(fs::read_to_string(r.copilot_file("agents", AGENT)).unwrap(), "review v1");
    assert!(!inside.exists(), "nothing was made inside Copilot's folder");
    assert!(!r.w.paths().state_file_for(&r.team).exists(), "a destination that cannot be used never gets a record");
}

#[test]
fn an_interrupted_file_change_in_one_destination_is_finished_there_and_nowhere_else() {
    let mut r = rig("files-crash", &[Agents], &[Agents]);
    r.sync();
    let agents = r.lane(Agents);
    r.remote.put(REPO, "agents/review.agent.md", "review v2");
    r.advance(60);
    let mut r = r.with_hook(crash_in_the_second_copy());

    let report = r.sync();
    let repo = lane_report(&report, &agents);

    assert_eq!(skill(repo, AGENT).result, ApplyResult::Done);
    match &copy(repo, &r.team).outcome {
        Outcome::Failed(f) => assert!(f.message.contains("power"), "{f:?}"),
        other => panic!("expected Team's copy to fail, got {other:?}"),
    }
    assert!(interrupted(&r.record(&r.team), &agents), "Team's own record remembers the unfinished change");
    assert!(!interrupted(&r.w.state(), &agents));
    assert_eq!(fs::read_to_string(r.copilot_file("agents", AGENT)).unwrap(), "review v2");

    // A new process finishes it from Team's own record and work folder.
    let (mut engine, clock) = r.w.engine_at(&r.remote, &FakeTokens::none());
    clock.fetch_add(120, std::sync::atomic::Ordering::Relaxed);
    let report = sync_all(&mut engine, &r.cfg);

    assert!(matches!(copy(lane_report(&report, &agents), &r.team).outcome, Outcome::Synced | Outcome::Unchanged), "{report:?}");
    assert_eq!(fs::read_to_string(r.team_file(Agents, AGENT)).unwrap(), "review v2");
    assert!(!interrupted(&r.record(&r.team), &agents));
    assert!(!interrupted(&r.w.state(), &agents));
}

#[test]
fn removing_a_source_forgets_its_files_in_every_destination() {
    let mut r = rig("files-remove", &[Agents, Instructions], &[Agents, Instructions]);
    r.sync();
    let (agents, rules) = (r.lane(Agents), r.lane(Instructions));

    let kept = r.engine.remove_source(&r.cfg, &agents, false).unwrap();

    assert!(kept.deleted.is_empty());
    assert!(kept.kept.iter().any(|(label, _)| label.starts_with("Team: ")), "{:?}", kept.kept);
    assert!(r.record(&r.team).loose_sources().get(&agents).is_none(), "Team's record of the agents is gone");
    assert!(r.w.state().loose_sources().get(&agents).is_none(), "and Copilot's");
    r.team_file(Agents, AGENT);
    r.copilot_file("agents", AGENT);
    assert!(r.record(&r.team).loose_sources().get(&rules).is_some(), "the other type is not touched");
    assert!(r.engine.remove_source(&r.cfg, &rules, true).is_err(), "files are never deleted by removing their source");
    r.team_file(Instructions, RULE);
}
