//! One source, several destinations: the engine against a fake GitHub, with Claude Code's and Codex's skills folders
//! made under the test's own root. Each destination has its own folder, record file and work folder, so what happens in
//! one never decides anything in another.

mod common;

use std::fs;
use std::path::{Path, PathBuf};

use common::*;
use tiny_skill_sync::apply::Step;
use tiny_skill_sync::config::Config;
use tiny_skill_sync::engine::{ApplyResult, CopyReport, Engine, Outcome, RepoReport, Resolution, SyncOptions, SyncReport};
use tiny_skill_sync::github::{FailureKind, RemoteError};
use tiny_skill_sync::reconcile::{Hold, Verdict};
use tiny_skill_sync::source::SourceKind;
use tiny_skill_sync::state::State;

const REPO_ID: &str = "fx";

fn with_destinations(ids: &[&str]) -> Config {
    let mut cfg = standard_config();
    for id in ids {
        cfg.set_destination_default(id, SourceKind::Skills, Some(true)).unwrap();
    }
    cfg
}

fn root_of(w: &World, dest: &str) -> PathBuf {
    match dest {
        "claude" => w.claude_skills(),
        "codex" => w.codex_skills(),
        _ => w.skills.clone(),
    }
}

fn names_in(root: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(root).map(|d| d.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect()).unwrap_or_default();
    names.sort();
    names
}

fn read_in(w: &World, dest: &str, rel: &str) -> String {
    fs::read_to_string(root_of(w, dest).join(rel)).unwrap_or_else(|e| panic!("cannot read {dest}/{rel}: {e}"))
}

fn write_in(w: &World, dest: &str, rel: &str, body: &str) {
    let path = root_of(w, dest).join(rel);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, body).unwrap();
}

fn record_of(w: &World, dest: &str) -> State {
    State::load_sources_with(&w.paths().state_file_for(dest), false).unwrap_or_else(|e| panic!("{dest}'s record cannot be read: {e:?}")).state
}

fn copy<'a>(repo: &'a RepoReport, dest: &str) -> &'a CopyReport {
    repo.copies
        .iter()
        .find(|c| c.destination == dest)
        .unwrap_or_else(|| panic!("no copy for {dest} in {:?}", repo.copies.iter().map(|c| &c.destination).collect::<Vec<_>>()))
}

fn copy_skill<'a>(repo: &'a RepoReport, dest: &str, name: &str) -> &'a tiny_skill_sync::engine::SkillReport {
    copy(repo, dest).skills.iter().find(|s| s.name == name).unwrap_or_else(|| panic!("no skill {name} in the {dest} copy"))
}

fn first_run(name: &str, dests: &[&str]) -> (Setup, SyncReport) {
    let mut s = Setup::fresh(name);
    s.cfg = with_destinations(dests);
    let report = s.sync();
    (s, report)
}

#[test]
fn every_enabled_destination_gets_its_own_copy_and_its_own_record() {
    let (s, report) = first_run("fan-out", &["claude", "codex"]);
    let repo = only(&report);

    assert!(matches!(repo.outcome, Outcome::Synced), "{:?}", repo.outcome);
    assert_eq!(repo.copies.iter().map(|c| c.destination.as_str()).collect::<Vec<_>>(), ["claude", "codex"]);
    for dest in ["claude", "codex"] {
        assert!(matches!(copy(repo, dest).outcome, Outcome::Synced), "{dest}: {:?}", copy(repo, dest).outcome);
        assert_eq!(copy_skill(repo, dest, "alpha").result, ApplyResult::Done);
        assert_eq!(names_in(&root_of(&s.w, dest)), ["alpha", "beta", "gamma"], "{dest}");
        assert_eq!(read_in(&s.w, dest, "alpha/SKILL.md"), ALPHA_V1);
        assert_eq!(read_in(&s.w, dest, "alpha/references/guide.md"), "guide v1\n");
        assert_eq!(record_of(&s.w, dest).repo("fx").expect("recorded").skills.len(), 3, "{dest} has its own record");
    }
    assert_eq!(s.w.skill_names(), ["alpha", "beta", "gamma"], "Copilot's folder is unchanged");
    // One listing for the source; the files are read once for each copy (documented cost).
    assert_eq!(s.remote.calls().tree, 1);
    assert_eq!(s.remote.calls().file, 15);
    for dest in ["claude", "codex"] {
        let work = tiny_skill_sync::destination::skill_work_dir(&root_of(&s.w, dest), dest);
        assert!(!work.exists() || names_in(&work).is_empty(), "{dest}'s work folder is empty afterwards: {:?}", names_in(&work));
    }
    assert!(s.w.work_leftovers().is_empty());
}

#[test]
fn a_destination_nobody_turned_on_is_never_touched() {
    let (s, report) = first_run("off", &["codex"]);
    let repo = only(&report);

    assert_eq!(repo.copies.iter().map(|c| c.destination.as_str()).collect::<Vec<_>>(), ["codex"]);
    assert!(!s.w.claude_skills().exists(), "Claude Code was not turned on");
    assert!(!s.w.paths().state_file_for("claude").exists());
    assert!(s.w.paths().state_file_for("codex").exists());
}

#[test]
fn a_check_with_nothing_new_is_one_request_however_many_destinations() {
    let (mut s, _) = first_run("unchanged", &["claude", "codex"]);
    s.remote.reset();
    s.advance(3600);
    let before = s.w.snapshot();

    let report = s.sync();
    let repo = only(&report);

    assert!(matches!(repo.outcome, Outcome::Unchanged), "{:?}", repo.outcome);
    assert_eq!(repo.copies.iter().map(|c| &c.outcome).filter(|o| matches!(o, Outcome::Unchanged)).count(), 2);
    assert_eq!(s.remote.calls().tree, 1);
    assert_eq!(s.remote.calls().conditional, 1, "one conditional request answers for all three copies");
    assert_eq!(s.w.snapshot(), before, "nothing was written anywhere");
}

#[test]
fn a_destination_turned_on_later_is_installed_even_when_github_says_nothing_changed() {
    let mut s = Setup::installed("late");
    s.advance(3600);
    s.cfg = with_destinations(&["codex"]);
    s.remote.reset();

    let report = s.sync();
    let repo = only(&report);

    assert!(matches!(repo.outcome, Outcome::Unchanged), "Copilot's copy had nothing to do: {:?}", repo.outcome);
    assert!(matches!(copy(repo, "codex").outcome, Outcome::Synced), "{:?}", copy(repo, "codex").outcome);
    assert_eq!(s.remote.calls().conditional, 0, "a destination with no record cannot ride on another's 304");
    assert_eq!(names_in(&s.w.codex_skills()), ["alpha", "beta", "gamma"]);
    assert_eq!(s.w.skill_names(), ["alpha", "beta", "gamma"]);

    // And now every destination agrees, so the next look is one conditional request again.
    s.advance(3600);
    s.remote.reset();
    let report = s.sync();
    assert!(matches!(only(&report).outcome, Outcome::Unchanged));
    assert_eq!(s.remote.calls().conditional, 1);
}

#[test]
fn a_skill_edited_in_one_destination_leaves_the_others_healthy_and_updating() {
    let (mut s, _) = first_run("one-edit", &["claude", "codex"]);
    write_in(&s.w, "codex", "alpha/SKILL.md", "my own words in Codex\n");
    s.remote.put(REPO, "skills/alpha/SKILL.md", ALPHA_V2);
    s.advance(60);

    let report = s.sync();
    let repo = only(&report);

    assert_eq!(skill(repo, "alpha").verdict, Verdict::Update, "Copilot updates");
    assert_eq!(copy_skill(repo, "claude", "alpha").verdict, Verdict::Update, "Claude Code updates");
    assert!(matches!(copy_skill(repo, "codex", "alpha").verdict, Verdict::Held(Hold::UpdateBlocked(_))), "{:?}", copy_skill(repo, "codex", "alpha").verdict);
    assert!(matches!(copy(repo, "codex").outcome, Outcome::NeedsAttention), "{:?}", copy(repo, "codex").outcome);
    assert!(matches!(copy(repo, "claude").outcome, Outcome::Synced));
    assert!(matches!(repo.outcome, Outcome::Synced), "Copilot's own outcome does not carry Codex's hold: {:?}", repo.outcome);
    assert_eq!(s.w.read("alpha/SKILL.md"), ALPHA_V2);
    assert_eq!(read_in(&s.w, "claude", "alpha/SKILL.md"), ALPHA_V2);
    assert_eq!(read_in(&s.w, "codex", "alpha/SKILL.md"), "my own words in Codex\n", "the user's edit is untouched");
    assert!(s.w.backups().is_empty());

    // Only the edited copy is held; the other destinations' records say they are current.
    assert!(record_of(&s.w, "claude").repo("fx").unwrap().skills.iter().all(|k| k.pending.is_none()));
}

#[test]
fn a_destination_whose_folder_cannot_be_used_fails_alone_and_its_record_is_never_written() {
    let mut s = Setup::fresh("blocked");
    s.cfg = with_destinations(&["claude"]);
    // Claude Code's folder inside Copilot's: the two overlap, so the later one is refused.
    let inside = s.w.skills.join("claude-inside");
    let mut engine = {
        let paths = s.w.paths().with_skill_roots(inside, s.w.codex_skills());
        tiny_skill_sync::engine::Engine::new(paths, s.remote.client(), s.tokens.provider())
    };

    let report = sync_all(&mut engine, &s.cfg);
    let repo = only(&report);

    assert!(matches!(repo.outcome, Outcome::Synced), "Copilot is fine: {:?}", repo.outcome);
    match &copy(repo, "claude").outcome {
        Outcome::Failed(f) => assert_eq!(f.kind, tiny_skill_sync::github::FailureKind::Local, "{f:?}"),
        other => panic!("expected a local failure, got {other:?}"),
    }
    assert_eq!(s.w.skill_names(), ["alpha", "beta", "gamma"], "nothing from Claude Code's copy went into Copilot's folder");
    assert!(!s.w.paths().state_file_for("claude").exists(), "a destination that cannot be used never gets a record");
}

#[test]
fn an_empty_listing_is_judged_for_each_destination_on_its_own() {
    let (mut s, _) = first_run("empty", &["claude", "codex"]);
    for path in ["skills/alpha", "skills/beta", "skills/gamma"] {
        s.remote.remove(REPO, path);
    }
    s.advance(60);

    // Nothing is deleted anywhere without a confirmation.
    let report = s.sync();
    let repo = only(&report);
    assert!(matches!(repo.outcome, Outcome::NeedsAttention), "{:?}", repo.outcome);
    for dest in ["claude", "codex"] {
        assert!(matches!(copy(repo, dest).outcome, Outcome::NeedsAttention), "{dest}: {:?}", copy(repo, dest).outcome);
        assert_eq!(names_in(&root_of(&s.w, dest)), ["alpha", "beta", "gamma"], "{dest}");
    }

    // The user confirmed it for Codex: only Codex's copy goes.
    let confirmed = SyncOptions { confirm_mass_delete: true, confirm_destination: Some("codex".into()), ..SyncOptions::default() };
    let report = sync_with(&mut s.engine, &s.cfg, confirmed);
    let repo = only(&report);
    assert!(matches!(copy(repo, "codex").outcome, Outcome::Synced), "{:?}", copy(repo, "codex").outcome);
    assert!(names_in(&s.w.codex_skills()).is_empty(), "{:?}", names_in(&s.w.codex_skills()));
    assert_eq!(names_in(&s.w.claude_skills()), ["alpha", "beta", "gamma"], "Claude Code's copy stays");
    assert_eq!(s.w.skill_names(), ["alpha", "beta", "gamma"], "Copilot's copy stays");
}

fn backups_of(w: &World, dest: &str) -> Vec<String> {
    let work = tiny_skill_sync::destination::skill_work_dir(&root_of(w, dest), dest);
    names_in(&work).into_iter().filter(|n| n.starts_with("backup-")).collect()
}

/// Codex holds an edited `alpha` while Copilot and Claude Code took the new version.
fn codex_holds() -> Setup {
    let (mut s, _) = first_run("codex-holds", &["claude", "codex"]);
    write_in(&s.w, "codex", "alpha/SKILL.md", "my own words in Codex\n");
    s.remote.put(REPO, "skills/alpha/SKILL.md", ALPHA_V2);
    s.advance(60);
    let report = s.sync();
    assert!(matches!(copy(only(&report), "codex").outcome, Outcome::NeedsAttention));
    s
}

#[test]
fn resolving_one_copy_changes_only_that_copy() {
    let mut s = codex_holds();
    let cancel = cancel_flag();

    let diff = s.engine.diff_at(&s.cfg, "codex", REPO_ID, "alpha", &cancel).expect("compares Codex's copy");
    assert!(diff.here && diff.on_github);
    let others = s.w.others_than("codex");
    assert_eq!(others.destinations(), ["copilot", "claude"]);

    s.engine.resolve_at(&s.cfg, "codex", REPO_ID, "alpha", Resolution::Overwrite, &cancel).expect("overwrites Codex's copy");

    assert_eq!(read_in(&s.w, "codex", "alpha/SKILL.md"), ALPHA_V2);
    assert_eq!(backups_of(&s.w, "codex").len(), 1, "what was there is kept in Codex's own backups");
    others.unchanged(&s.w);
    assert!(backups_of(&s.w, "claude").is_empty());

    s.advance(60);
    let report = s.sync();
    assert!(matches!(copy(only(&report), "codex").outcome, Outcome::Synced | Outcome::Unchanged), "{:?}", copy(only(&report), "codex").outcome);
}

#[test]
fn every_choice_on_one_copy_leaves_the_other_copies_exactly_as_they_were() {
    let mut s = codex_holds();
    let cancel = cancel_flag();
    let others = s.w.others_than("codex");

    s.engine.preview_at(&s.cfg, "codex", REPO_ID, "alpha", &cancel).unwrap();
    s.engine.diff_at(&s.cfg, "codex", REPO_ID, "alpha", &cancel).unwrap();
    others.unchanged(&s.w);

    s.engine.resolve_at(&s.cfg, "codex", REPO_ID, "alpha", Resolution::KeepMine, &cancel).unwrap();
    others.unchanged(&s.w);
    s.engine.resolve_at(&s.cfg, "codex", REPO_ID, "alpha", Resolution::ManageAgain, &cancel).unwrap();
    others.unchanged(&s.w);
    s.engine.diff_at(&s.cfg, "codex", REPO_ID, "alpha", &cancel).unwrap();
    s.engine.resolve_at(&s.cfg, "codex", REPO_ID, "alpha", Resolution::Overwrite, &cancel).unwrap();
    others.unchanged(&s.w);
    assert_eq!(read_in(&s.w, "codex", "alpha/SKILL.md"), ALPHA_V2);
}

#[test]
fn keeping_one_copy_as_mine_does_not_make_the_others_mine() {
    let mut s = codex_holds();

    s.engine.resolve_at(&s.cfg, "codex", REPO_ID, "alpha", Resolution::KeepMine, &cancel_flag()).unwrap();

    assert_eq!(s.engine.kept_at("codex", REPO_ID), ["alpha"]);
    assert!(s.engine.kept_at("claude", REPO_ID).is_empty());
    assert!(s.engine.kept(REPO_ID).is_empty());
    assert!(record_of(&s.w, "claude").repo("fx").unwrap().skill("alpha").is_some());
    s.advance(60);
    s.remote.put(REPO, "skills/alpha/SKILL.md", "version three\n");
    let report = s.sync();
    let repo = only(&report);
    assert_eq!(skill(repo, "alpha").verdict, Verdict::Update);
    assert_eq!(copy_skill(repo, "claude", "alpha").verdict, Verdict::Update);
    assert_eq!(read_in(&s.w, "codex", "alpha/SKILL.md"), "my own words in Codex\n", "Codex's copy is now the user's");
}

#[test]
fn a_comparison_of_one_copy_cannot_overwrite_another() {
    let mut s = codex_holds();
    // Both copies were edited the same way, so only the comparison's own binding can tell them apart.
    write_in(&s.w, "claude", "alpha/SKILL.md", "my own words in Codex\n");
    let cancel = cancel_flag();

    s.engine.diff_at(&s.cfg, "codex", REPO_ID, "alpha", &cancel).unwrap();
    let others = s.w.others_than("claude");
    let before = snapshot_of(&s.w.claude_skills());
    let err = s.engine.resolve_at(&s.cfg, "claude", REPO_ID, "alpha", Resolution::Overwrite, &cancel).unwrap_err();

    assert!(err.to_string().contains("The comparison changed"), "{err}");
    others.unchanged(&s.w);
    assert_eq!(snapshot_of(&s.w.claude_skills()), before, "nothing was replaced");
    assert!(backups_of(&s.w, "claude").is_empty());
}

#[test]
fn a_copy_cannot_be_settled_once_its_source_stops_delivering_there() {
    let mut s = codex_holds();
    let cancel = cancel_flag();
    s.cfg.set_source_route(REPO_ID, "codex", SourceKind::Skills, Some(false)).unwrap();
    let record = std::fs::read(s.w.paths().state_file_for("codex")).unwrap();
    let copies = snapshot_of(&s.w.codex_skills());

    // Codex still holds a record of this source, so only the settings can say that nothing may be settled there.
    for how in [Resolution::Overwrite, Resolution::KeepMine, Resolution::ManageAgain] {
        let err = s.engine.resolve_at(&s.cfg, "codex", REPO_ID, "alpha", how, &cancel).unwrap_err();
        assert!(err.to_string().contains("off for this source"), "{how:?}: {err}");
    }

    assert_eq!(std::fs::read(s.w.paths().state_file_for("codex")).unwrap(), record, "no record was written");
    assert_eq!(snapshot_of(&s.w.codex_skills()), copies, "nothing was replaced, backed up or moved");
    s.engine.resolve_at(&s.cfg, "copilot", REPO_ID, "alpha", Resolution::KeepMine, &cancel).expect("Copilot is not routed, so its answer is unchanged");
}

#[test]
fn a_destination_that_is_not_in_use_cannot_be_addressed() {
    let mut s = codex_holds();
    let cancel = cancel_flag();

    assert!(s.engine.diff_at(&s.cfg, "nowhere", REPO_ID, "alpha", &cancel).is_err());
    assert!(s.engine.resolve_at(&s.cfg, "nowhere", REPO_ID, "alpha", Resolution::KeepMine, &cancel).is_err());
    assert!(s.engine.preview_at(&s.cfg, "nowhere", REPO_ID, "alpha", &cancel).is_err());
    assert_eq!(read_in(&s.w, "codex", "alpha/SKILL.md"), "my own words in Codex\n");
}

#[test]
fn preview_shows_the_files_of_the_copy_that_was_asked_for() {
    let mut s = codex_holds();

    let codex = s.engine.preview_at(&s.cfg, "codex", REPO_ID, "alpha", &cancel_flag()).unwrap();
    let claude = s.engine.preview_at(&s.cfg, "claude", REPO_ID, "alpha", &cancel_flag()).unwrap();

    let body = |r: &tiny_skill_sync::engine::DiffReport| format!("{r:?}");
    assert!(body(&codex).contains("my own words in Codex"), "{}", body(&codex));
    assert!(!body(&claude).contains("my own words in Codex"));
}

#[test]
fn removing_a_source_cleans_every_destination_it_was_in() {
    let (mut s, _) = first_run("remove", &["claude", "codex"]);

    let report = s.engine.remove_source(&s.cfg, REPO_ID, true).unwrap();

    assert_eq!(report.deleted.len(), 9, "{:?}", report.deleted);
    assert!(report.deleted.iter().any(|d| d.starts_with("Codex: ")), "{:?}", report.deleted);
    for dest in ["claude", "codex"] {
        assert!(names_in(&root_of(&s.w, dest)).is_empty(), "{dest}");
        assert!(record_of(&s.w, dest).repo("fx").is_none(), "{dest}");
    }
    assert!(s.w.skill_names().is_empty());
}

#[test]
fn removing_a_source_and_keeping_its_skills_leaves_every_copy() {
    let (mut s, _) = first_run("remove-keep", &["claude", "codex"]);

    let report = s.engine.remove_source(&s.cfg, REPO_ID, false).unwrap();

    assert!(report.deleted.is_empty());
    assert_eq!(report.kept.len(), 9);
    for dest in ["claude", "codex"] {
        assert_eq!(names_in(&root_of(&s.w, dest)), ["alpha", "beta", "gamma"], "{dest}");
    }
}

/// The third time the old folder is moved aside in one check is Codex's: Copilot's copy is done first, then Claude's.
fn crash_in_the_third_copy() -> impl FnMut(Step) -> Result<(), RemoteError> + Send + 'static {
    let mut seen = 0;
    move |step| {
        if step == Step::OldMoved {
            seen += 1;
            if seen == 3 {
                return Err(RemoteError::new(FailureKind::Local, "the power went out"));
            }
        }
        Ok(())
    }
}

fn engine_with_roots(s: &Setup, claude: PathBuf, codex: PathBuf) -> Engine {
    let paths = s.w.paths().with_skill_roots(claude, codex);
    let mut engine = Engine::new(paths, s.remote.client(), s.tokens.provider());
    let clock = std::sync::Arc::clone(&s.clock);
    engine.set_clock(move || clock.load(std::sync::atomic::Ordering::Relaxed));
    engine
}

#[test]
fn an_interrupted_change_in_one_destination_is_finished_there_and_nowhere_else() {
    let (mut s, _) = first_run("crash-codex", &["claude", "codex"]);
    s.remote.put(REPO, "skills/alpha/SKILL.md", ALPHA_V2);
    s.advance(60);
    s.engine.set_step_hook(crash_in_the_third_copy());

    let report = s.sync();
    let repo = only(&report);

    assert_eq!(skill(repo, "alpha").result, ApplyResult::Done);
    assert_eq!(copy_skill(repo, "claude", "alpha").result, ApplyResult::Done);
    assert!(
        matches!(&copy_skill(repo, "codex", "alpha").result, ApplyResult::Failed(why) if why.contains("power")),
        "{:?}",
        copy_skill(repo, "codex", "alpha").result
    );
    assert_eq!(read_in(&s.w, "claude", "alpha/SKILL.md"), ALPHA_V2);
    assert!(record_of(&s.w, "codex").has_pending(), "Codex's own record remembers the unfinished change");
    assert!(!record_of(&s.w, "claude").has_pending());
    assert!(!s.w.state().has_pending());

    // The next check finishes it, in Codex's own folders, and the three copies agree.
    s.advance(60);
    let report = s.sync();
    assert!(matches!(copy(only(&report), "codex").outcome, Outcome::Synced | Outcome::Unchanged), "{:?}", copy(only(&report), "codex").outcome);
    for dest in ["claude", "codex"] {
        assert_eq!(read_in(&s.w, dest, "alpha/SKILL.md"), ALPHA_V2, "{dest}");
        assert!(!record_of(&s.w, dest).has_pending(), "{dest}");
        let work = tiny_skill_sync::destination::skill_work_dir(&root_of(&s.w, dest), dest);
        assert!(names_in(&work).iter().all(|n| n.starts_with("backup-")), "{dest}: {:?}", names_in(&work));
    }
    assert_eq!(s.w.read("alpha/SKILL.md"), ALPHA_V2);
}

#[test]
fn a_destination_with_an_interrupted_change_keeps_it_when_its_folder_is_changed() {
    let (mut s, _) = first_run("crash-retarget", &["claude", "codex"]);
    s.remote.put(REPO, "skills/alpha/SKILL.md", ALPHA_V2);
    s.advance(60);
    s.engine.set_step_hook(crash_in_the_third_copy());
    s.sync();
    assert!(record_of(&s.w, "codex").has_pending());
    let old_work = tiny_skill_sync::destination::skill_work_dir(&s.w.codex_skills(), "codex");
    let set_aside = snapshot_of(&old_work);
    assert!(!set_aside.is_empty(), "the old version is set aside in Codex's work folder");

    // The user points Codex somewhere else. The unfinished change is not forgotten, and nothing is written over it.
    let elsewhere = s.w.root.join("codex-elsewhere").join("skills");
    let mut engine = engine_with_roots(&s, s.w.claude_skills(), elsewhere.clone());

    // Until a check has looked at the new folder, nothing may be changed there on the strength of the old records.
    let cancel = cancel_flag();
    let err = engine.resolve_at(&s.cfg, "codex", REPO_ID, "alpha", Resolution::KeepMine, &cancel).unwrap_err();
    assert!(err.to_string().contains("its folder changed"), "{err}");
    assert!(engine.kept_at("codex", REPO_ID).is_empty());

    s.advance(60);
    let report = sync_all(&mut engine, &s.cfg);
    let repo = only(&report);

    assert_eq!(snapshot_of(&old_work), set_aside, "what was set aside is still there");
    assert!(record_of(&s.w, "codex").set_aside.iter().any(|a| a.repos.values().any(|r| r.has_pending())), "the unfinished change is remembered");
    assert!(!repo.copies.is_empty());
    assert_eq!(s.w.skill_names(), ["alpha", "beta", "gamma"], "Copilot is unaffected");

    // Back to the old folder: the change is finished there.
    let mut engine = engine_with_roots(&s, s.w.claude_skills(), s.w.codex_skills());
    s.advance(60);
    let report = sync_all(&mut engine, &s.cfg);
    assert!(matches!(copy(only(&report), "codex").outcome, Outcome::Synced | Outcome::Unchanged), "{:?}", copy(only(&report), "codex").outcome);
    assert_eq!(read_in(&s.w, "codex", "alpha/SKILL.md"), ALPHA_V2);
    assert!(!record_of(&s.w, "codex").has_pending());
}

#[test]
fn a_destination_that_is_off_keeps_its_work_folder_when_copilot_sweeps_beside_it() {
    let mut s = Setup::fresh("sibling-stage");
    s.cfg = with_destinations(&["claude"]);
    // Codex is off, but it left a stage in its own work folder, which sits beside Copilot's.
    let codex = s.w.root.join("codex-skills");
    let others_stage = tiny_skill_sync::destination::skill_work_dir(&codex, "codex").join("stage-7");
    fs::create_dir_all(&others_stage).unwrap();
    fs::write(others_stage.join("half-written.md"), "not Copilot's to sweep").unwrap();
    let mut engine = engine_with_roots(&s, s.w.claude_skills(), codex);

    engine.startup(&s.cfg).unwrap();

    assert_eq!(fs::read_to_string(others_stage.join("half-written.md")).unwrap(), "not Copilot's to sweep");
}

#[test]
fn a_destinations_own_leftovers_are_swept_in_its_own_work_folder_only() {
    let (s, _) = first_run("own-sweep", &["claude", "codex"]);
    let codex_work = tiny_skill_sync::destination::skill_work_dir(&s.w.codex_skills(), "codex");
    let claude_work = tiny_skill_sync::destination::skill_work_dir(&s.w.claude_skills(), "claude");
    for work in [&codex_work, &claude_work] {
        fs::create_dir_all(work.join("stage-9")).unwrap();
        fs::write(work.join("stage-9").join("half.md"), "half-downloaded").unwrap();
        fs::create_dir_all(work.join("backup-mine-1")).unwrap();
    }
    let copilot_work = s.w.work_dir();
    fs::create_dir_all(copilot_work.join("stage-9")).unwrap();

    let mut engine = engine_with_roots(&s, s.w.claude_skills(), s.w.codex_skills());
    engine.startup(&s.cfg).unwrap();

    for work in [&codex_work, &claude_work] {
        assert!(!work.join("stage-9").exists(), "{}: a half-downloaded stage is removed", work.display());
        assert!(work.join("backup-mine-1").is_dir(), "{}: a backup is never removed", work.display());
    }
    assert!(!copilot_work.join("stage-9").exists());
}

#[test]
fn two_destinations_on_one_folder_are_refused_and_only_the_first_is_used() {
    let mut s = Setup::fresh("same-folder");
    s.cfg = with_destinations(&["claude", "codex"]);
    let mut engine = engine_with_roots(&s, s.w.claude_skills(), s.w.claude_skills());

    let report = sync_all(&mut engine, &s.cfg);
    let repo = only(&report);

    assert!(matches!(copy(repo, "claude").outcome, Outcome::Synced));
    assert!(
        matches!(&copy(repo, "codex").outcome, Outcome::Failed(f) if f.kind == tiny_skill_sync::github::FailureKind::Local),
        "{:?}",
        copy(repo, "codex").outcome
    );
    assert!(!s.w.paths().state_file_for("codex").exists(), "the refused destination gets no record");
    assert_eq!(names_in(&s.w.claude_skills()), ["alpha", "beta", "gamma"]);
    assert!(engine.schedule().retry_of(REPO_ID).is_some(), "one destination failing keeps the source due again soon");
}

#[test]
fn a_destination_inside_another_destination_is_refused() {
    let mut s = Setup::fresh("nested");
    s.cfg = with_destinations(&["claude", "codex"]);
    let inside = s.w.claude_skills().join("codex-inside");
    let mut engine = engine_with_roots(&s, s.w.claude_skills(), inside.clone());

    let report = sync_all(&mut engine, &s.cfg);
    let repo = only(&report);

    assert!(matches!(copy(repo, "claude").outcome, Outcome::Synced));
    assert!(matches!(copy(repo, "codex").outcome, Outcome::Failed(_)), "{:?}", copy(repo, "codex").outcome);
    assert!(!inside.exists());
    assert!(!names_in(&s.w.claude_skills()).contains(&"codex-inside".to_string()));
}

#[test]
fn a_link_to_another_destinations_folder_is_the_same_folder() {
    let mut s = Setup::fresh("alias");
    s.cfg = with_destinations(&["claude", "codex"]);
    fs::create_dir_all(s.w.claude_skills()).unwrap();
    let alias = s.w.root.join("alias-of-claude");
    let made = std::process::Command::new("cmd").args(["/C", "mklink", "/J"]).arg(&alias).arg(s.w.claude_skills()).output().unwrap().status.success();
    if !made {
        eprintln!("skipped: this drive cannot make a junction");
        return;
    }
    let mut engine = engine_with_roots(&s, s.w.claude_skills(), alias);

    let report = sync_all(&mut engine, &s.cfg);
    let repo = only(&report);

    assert!(matches!(copy(repo, "claude").outcome, Outcome::Synced));
    assert!(matches!(copy(repo, "codex").outcome, Outcome::Failed(_)), "{:?}", copy(repo, "codex").outcome);
    assert!(!s.w.paths().state_file_for("codex").exists());
}

#[test]
fn a_path_too_long_for_one_destination_rejects_the_skill_only_there() {
    let mut s = Setup::fresh("long-path");
    s.cfg = with_destinations(&["claude", "codex"]);
    // Sized from where this run's folders are, so the test holds however long the test folder's own path is: the
    // file fits the longest of Copilot's and Claude Code's by a few characters, and Codex's folder is deeper than that.
    let chars = |p: &Path| p.to_string_lossy().chars().count();
    let claude = s.w.claude_skills();
    let widest =
        [(chars(&s.w.skills), chars(&s.w.paths().work_dir())), (chars(&claude), chars(&tiny_skill_sync::destination::skill_work_dir(&claude, "claude")))]
            .iter()
            .map(|(root, work)| (*root).max(work + 30))
            .max()
            .unwrap();
    assert!(widest < 215, "the test folder's path is too long for this test ({widest})");
    let long_name = format!("references/{}.md", "x".repeat(230 - widest));
    s.remote.put(REPO, &format!("skills/alpha/{long_name}"), "deep\n");
    let codex = s.w.codex_skills();
    let deep = codex.join("d".repeat((widest + 25).saturating_sub(chars(&codex) + 47).max(1))).join("skills");
    let mut engine = engine_with_roots(&s, s.w.claude_skills(), deep.clone());

    let report = sync_all(&mut engine, &s.cfg);
    let repo = only(&report);

    assert!(s.w.exists("alpha") && s.w.exists(&format!("alpha/{long_name}")), "Copilot has it");
    assert!(root_of(&s.w, "claude").join("alpha").join(&long_name).exists(), "Claude Code has it");
    assert!(!deep.join("alpha").exists(), "Codex's path would be too long");
    assert!(copy(repo, "codex").rejected.iter().any(|r| r.name == "alpha"), "{:?}", copy(repo, "codex").rejected);
    assert!(repo.rejected.is_empty(), "{:?}", repo.rejected);
    assert!(deep.join("beta").exists(), "other skills still go there");
}
