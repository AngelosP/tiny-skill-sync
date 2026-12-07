//! What Settings can say about each destination before anything is delivered: the folder it will use and, when it
//! cannot be used, why. The answer comes from the same placement of folders the engine uses, so it never disagrees
//! with what a check then does. Folders are made under the test's own root.

mod common;

use std::fs;

use common::*;
use tiny_skill_sync::config::Config;
use tiny_skill_sync::destination::DestinationInfo;
use tiny_skill_sync::engine::{Outcome, check_destination_change, destination_list};
use tiny_skill_sync::source::SourceKind::{self, Agents, Plugins, Skills};
use tiny_skill_sync::sources::{SourceConfig, allocate_source_ids};

fn info<'a>(list: &'a [DestinationInfo], id: &str) -> &'a DestinationInfo {
    list.iter().find(|d| d.id == id).unwrap_or_else(|| panic!("no destination {id}"))
}

fn folder_of(list: &[DestinationInfo], id: &str, kind: SourceKind) -> Option<String> {
    info(list, id).types.iter().find(|t| t.kind == kind).and_then(|t| t.folder.clone())
}

fn problems(list: &[DestinationInfo]) -> Vec<(String, String)> {
    list.iter().filter_map(|d| d.problem.clone().map(|p| (d.id.clone(), p))).collect()
}

/// A sentence the window can show: it starts with a word, because the first letter is capitalised.
fn starts_with_a_word(text: &str) {
    assert!(text.chars().next().is_some_and(char::is_alphabetic), "{text:?} must start with a word");
}

#[test]
fn settings_see_the_folder_each_built_in_destination_will_use() {
    let s = Setup::fresh("problems-folders");
    let paths = s.w.paths();

    let list = destination_list(&paths, &s.cfg);

    assert_eq!(folder_of(&list, "claude", Skills), Some(s.w.claude_skills().display().to_string()));
    assert_eq!(folder_of(&list, "codex", Skills), Some(s.w.codex_skills().display().to_string()));
    assert_eq!(folder_of(&list, "copilot", Skills), Some(s.w.skills.display().to_string()));
    assert_eq!(folder_of(&list, "claude", Agents), None, "Claude Code takes skills only");
    assert_eq!(folder_of(&list, "copilot", Plugins), None, "plugins have no folder");
    assert_eq!(problems(&list), [], "nothing is wrong in a fresh copy");
}

#[test]
fn a_custom_destination_keeps_the_folder_its_owner_typed() {
    let mut s = Setup::fresh("problems-custom-folder");
    let team = s.cfg.add_custom_destination("Team").unwrap();
    let typed = s.w.root.join("team").join("skills");
    s.cfg.set_custom_folder(&team, Skills, Some(typed.to_str().unwrap())).unwrap();

    let list = destination_list(&s.w.paths(), &s.cfg);

    assert_eq!(folder_of(&list, &team, Skills), Some(typed.display().to_string()));
    assert_eq!(folder_of(&list, &team, Agents), None);
    assert_eq!(problems(&list), []);
}

#[test]
fn a_folder_that_overlaps_another_is_a_problem_that_names_its_type_and_the_other_folder() {
    let mut s = Setup::fresh("problems-overlap");
    let team = s.cfg.add_custom_destination("Team").unwrap();
    let inside = s.w.root.join("agents").join("team");
    s.cfg.set_custom_folder(&team, Agents, Some(inside.to_str().unwrap())).unwrap();

    let list = destination_list(&s.w.paths(), &s.cfg);

    assert_eq!(problems(&list), [(team.clone(), "The Agents folder overlaps the Copilot agents folder.".to_string())]);
    assert_eq!(folder_of(&list, &team, Agents), Some(inside.display().to_string()), "the chosen folder is still shown");
    assert!(!inside.exists(), "looking made nothing");
}

#[test]
fn a_folder_that_overlaps_a_work_folder_or_the_app_folder_says_which() {
    let mut s = Setup::fresh("problems-overlap-kinds");
    let team = s.cfg.add_custom_destination("Team").unwrap();
    let home = s.w.home.join("team");
    s.cfg.set_custom_folder(&team, Skills, Some(home.to_str().unwrap())).unwrap();
    let list = destination_list(&s.w.paths(), &s.cfg);
    assert_eq!(problems(&list), [(team.clone(), "The Skills folder overlaps the app's settings folder.".to_string())]);

    let work = s.w.work_dir().join("team");
    s.cfg.set_custom_folder(&team, Skills, Some(work.to_str().unwrap())).unwrap();
    let list = destination_list(&s.w.paths(), &s.cfg);
    assert_eq!(problems(&list), [(team, "The Skills folder overlaps the Copilot work folder.".to_string())]);
}

#[test]
fn a_destination_nobody_uses_never_blocks_one_that_is_in_use() {
    let mut s = Setup::fresh("problems-unused");
    s.cfg.set_destination_default("claude", Skills, Some(true)).unwrap();
    let team = s.cfg.add_custom_destination("Team").unwrap();
    let inside = s.w.claude_skills().join("team");
    s.cfg.set_custom_folder(&team, Skills, Some(inside.to_str().unwrap())).unwrap();

    let list = destination_list(&s.w.paths(), &s.cfg);

    assert_eq!(problems(&list), [(team.clone(), "The Skills folder overlaps the Claude Code skills folder.".to_string())]);

    // The same answer the check gives once Team is turned on, and Claude Code is delivered to either way.
    s.cfg.set_destination_default(&team, Skills, Some(true)).unwrap();
    let before = destination_list(&s.w.paths(), &s.cfg);
    let report = s.sync();
    let repo = only(&report);
    assert!(matches!(copy(repo, "claude").outcome, Outcome::Synced), "{:?}", copy(repo, "claude").outcome);
    match &copy(repo, &team).outcome {
        Outcome::Failed(f) => assert!(f.message.contains(before.iter().find(|d| d.id == team).unwrap().problem.as_deref().unwrap()), "{f:?}"),
        other => panic!("expected Team's copy to be refused, got {other:?}"),
    }
    assert_eq!(problems(&before), [(team.clone(), "The Skills folder overlaps the Claude Code skills folder.".to_string())], "{before:?}");
    assert_eq!(problems(&destination_list(&s.w.paths(), &s.cfg)), problems(&before), "delivering to Claude Code changed nothing about the answer");
    assert!(!inside.exists());
}

#[test]
fn a_destination_that_was_delivered_to_keeps_its_place_after_it_is_switched_off() {
    let mut s = Setup::fresh("problems-dormant");
    s.cfg.set_destination_default("claude", Skills, Some(true)).unwrap();
    s.sync();
    s.cfg.set_destination_default("claude", Skills, Some(false)).unwrap();
    let team = s.cfg.add_custom_destination("Team").unwrap();
    s.cfg.set_custom_folder(&team, Skills, Some(s.w.claude_skills().join("team").to_str().unwrap())).unwrap();

    // Claude Code still has delivered files in its folder, so another destination cannot move in on top of them.
    let list = destination_list(&s.w.paths(), &s.cfg);

    assert_eq!(problems(&list), [(team, "The Skills folder overlaps the Claude Code skills folder.".to_string())]);
}

#[test]
fn a_built_in_folder_that_cannot_be_used_is_that_destinations_problem_alone() {
    let s = Setup::fresh("problems-builtin");
    let inside = s.w.skills.join("claude-inside");
    let paths = s.w.paths().with_skill_roots(inside, s.w.codex_skills());

    for turned_on in [false, true] {
        let mut cfg = s.cfg.clone();
        if turned_on {
            cfg.set_destination_default("claude", Skills, Some(true)).unwrap();
        }
        let list = destination_list(&paths, &cfg);
        assert_eq!(problems(&list), [("claude".to_string(), "The Skills folder overlaps the Copilot skills folder.".to_string())], "{turned_on}");
        assert_eq!(info(&list, "copilot").problem, None);
        assert_eq!(info(&list, "codex").problem, None);
    }
}

/// One source of agents from a repository, and a custom destination "Team" with a folder for agents that takes them.
struct Rig {
    w: World,
    remote: std::sync::Arc<FakeRemote>,
    cfg: Config,
    engine: tiny_skill_sync::engine::Engine,
    clock: std::sync::Arc<std::sync::atomic::AtomicI64>,
    team: String,
}

fn rig(name: &str) -> Rig {
    let w = World::new(name);
    let remote = FakeRemote::new();
    remote.seed("o/kit", &[("agents/review.agent.md", "review v1")]);
    let mut cfg = Config::default();
    let (id, lanes) = allocate_source_ids("kit", &mut cfg.taken_ids());
    let mut source = SourceConfig { id, repo: "o/kit".into(), lanes, ..SourceConfig::default() };
    for kind in [Skills, Agents, SourceKind::Instructions, Plugins] {
        source.types.set(kind, kind == Agents);
    }
    cfg.add_source_config(source).unwrap();
    let team = cfg.add_custom_destination("Team").unwrap();
    cfg.set_custom_folder(&team, Agents, Some(w.root.join("team").join("agents").to_str().unwrap())).unwrap();
    cfg.set_destination_default(&team, Agents, Some(true)).unwrap();
    let (engine, clock) = w.engine_at(&remote, &FakeTokens::none());
    Rig { w, remote, cfg, engine, clock, team }
}

#[test]
fn a_moved_folder_that_holds_delivered_files_is_a_problem_before_the_next_check() {
    let mut r = rig("problems-moved");
    let report = sync_all(&mut r.engine, &r.cfg);
    assert!(matches!(copy(&report.repos[0], &r.team).outcome, Outcome::Synced));
    assert_eq!(problems(&destination_list(&r.w.paths(), &r.cfg)), [], "delivered files in the folder it names: all is well");
    let moved = r.w.root.join("team-moved").join("agents");
    r.cfg.set_custom_folder(&r.team, Agents, Some(moved.to_str().unwrap())).unwrap();

    let list = destination_list(&r.w.paths(), &r.cfg);

    let problem = info(&list, &r.team).problem.clone().expect("the move is noticed without a check");
    starts_with_a_word(&problem);
    assert!(problem.starts_with("The Agents folder is not the one"), "{problem}");
    assert_eq!(problems(&list).len(), 1, "Copilot and the others are fine: {list:?}");
    r.clock.fetch_add(60, std::sync::atomic::Ordering::Relaxed);
    r.remote.put("o/kit", "agents/review.agent.md", "review v2");
    let report = sync_all(&mut r.engine, &r.cfg);
    match &copy(&report.repos[0], &r.team).outcome {
        Outcome::Failed(f) => assert!(f.message.contains(&problem), "the check says what Settings said: {f:?}"),
        other => panic!("expected Team's copy to be refused, got {other:?}"),
    }
    assert!(!moved.exists());
}

fn copy<'a>(repo: &'a tiny_skill_sync::engine::RepoReport, dest: &str) -> &'a tiny_skill_sync::engine::CopyReport {
    repo.copies
        .iter()
        .find(|c| c.destination == dest)
        .unwrap_or_else(|| panic!("no copy for {dest} in {:?}", repo.copies.iter().map(|c| &c.destination).collect::<Vec<_>>()))
}

#[test]
fn a_change_that_gives_a_destination_a_problem_is_refused_when_it_is_saved() {
    let mut s = Setup::fresh("problems-save");
    let paths = s.w.paths();
    let before = s.cfg.clone();
    let team = s.cfg.add_custom_destination("Team").unwrap();
    let good = s.w.root.join("team").join("agents");
    s.cfg.set_custom_folder(&team, Agents, Some(good.to_str().unwrap())).unwrap();
    check_destination_change(&paths, &before, &s.cfg, &team).expect("an unused, separate folder is fine");

    let inside = s.w.root.join("agents").join("team");
    let after = {
        let mut next = s.cfg.clone();
        next.set_custom_folder(&team, Agents, Some(inside.to_str().unwrap())).unwrap();
        next
    };
    let refused = check_destination_change(&paths, &s.cfg, &after, &team).unwrap_err();
    assert_eq!(refused, "The Agents folder overlaps the Copilot agents folder.");

    // A destination that already had that problem is not refused for another, unrelated edit.
    let mut renamed = after.clone();
    renamed.rename_custom_destination(&team, "Crew").unwrap();
    check_destination_change(&paths, &after, &renamed, &team).expect("the problem was there before, and the edit did not make it");
    // And fixing it is allowed, as is a different folder with a different problem refused.
    check_destination_change(&paths, &after, &s.cfg, &team).expect("back to a good folder");
}

#[test]
fn a_folder_cannot_be_chosen_on_top_of_a_destination_that_is_off() {
    let mut s = Setup::fresh("problems-save-off");
    let paths = s.w.paths();
    let before = s.cfg.clone();
    let team = s.cfg.add_custom_destination("Team").unwrap();
    s.cfg.set_custom_folder(&team, Skills, Some(s.w.codex_skills().join("team").to_str().unwrap())).unwrap();

    // Codex is off, so a check would place Team without trouble today; saving still refuses a clash waiting to happen.
    assert_eq!(problems(&destination_list(&paths, &s.cfg)), []);
    let refused = check_destination_change(&paths, &before, &s.cfg, &team).unwrap_err();
    assert_eq!(refused, "The Skills folder overlaps the Codex skills folder.");
    starts_with_a_word(&refused);
}

#[test]
fn an_edit_that_clashes_with_a_later_destination_is_the_edited_ones_to_refuse() {
    let mut s = Setup::fresh("problems-save-later");
    let paths = s.w.paths();
    let (first, second) = (s.cfg.add_custom_destination("First").unwrap(), s.cfg.add_custom_destination("Second").unwrap());
    let shared = s.w.root.join("shared").join("skills");
    s.cfg.set_custom_folder(&second, Skills, Some(shared.to_str().unwrap())).unwrap();
    let before = s.cfg.clone();
    s.cfg.set_custom_folder(&first, Skills, Some(shared.join("first").to_str().unwrap())).unwrap();

    // Second comes later in the settings, but the folder being chosen now is the one that has to give way.
    let refused = check_destination_change(&paths, &before, &s.cfg, &first).unwrap_err();
    assert_eq!(refused, "The Skills folder overlaps the Second skills folder.");
}

#[test]
fn a_moved_folder_is_refused_when_saved_while_it_holds_delivered_files() {
    let mut r = rig("problems-save-moved");
    sync_all(&mut r.engine, &r.cfg);
    let before = r.cfg.clone();
    let moved = r.w.root.join("team-moved").join("agents");
    r.cfg.set_custom_folder(&r.team, Agents, Some(moved.to_str().unwrap())).unwrap();

    let refused = check_destination_change(&r.w.paths(), &before, &r.cfg, &r.team).unwrap_err();

    assert!(refused.starts_with("The Agents folder is not the one"), "{refused}");
    assert!(fs::read_dir(r.w.root.join("team").join("agents")).is_ok_and(|d| d.count() == 1), "the delivered file is where it was");
    assert!(!moved.exists());
}

/// A window cuts a long sentence at its end, so a full path in a sentence must come last, never in the middle of it.
fn ends_with_the_folder(text: &str, folder: &std::path::Path) {
    let folder = folder.display().to_string();
    let at = text.find(&folder).unwrap_or_else(|| panic!("{text:?} should say where the files are: {folder}"));
    let after = &text[at + folder.len()..];
    assert!(after.chars().all(|c| c == ')' || c == '.'), "{text:?} goes on after the folder");
    starts_with_a_word(text);
}

#[test]
fn a_problem_that_names_where_delivered_files_are_says_it_last() {
    let mut r = rig("problems-path-last");
    sync_all(&mut r.engine, &r.cfg);
    let delivered = r.w.root.join("team").join("agents");
    let before = r.cfg.clone();

    // The record says the files are in a folder other than the one the destination names now.
    let moved = r.w.root.join("team-moved").join("agents");
    r.cfg.set_custom_folder(&r.team, Agents, Some(moved.to_str().unwrap())).unwrap();
    let refused = check_destination_change(&r.w.paths(), &before, &r.cfg, &r.team).unwrap_err();
    assert!(refused.starts_with("The Agents folder is not the one"), "{refused}");
    ends_with_the_folder(&refused, &delivered);

    // Team stops taking agents, and another destination is pointed at the folder its files are in.
    let mut after = before.clone();
    after.set_custom_folder(&r.team, Agents, None).unwrap();
    let other = after.add_custom_destination("Other").unwrap();
    after.set_custom_folder(&other, Agents, Some(delivered.to_str().unwrap())).unwrap();
    after.set_destination_default(&other, Agents, Some(true)).unwrap();
    let refused = check_destination_change(&r.w.paths(), &before, &after, &r.team).unwrap_err();
    assert!(refused.starts_with("Files already delivered from source"), "{refused}");
    assert!(refused.contains("overlap the Other agents folder"), "{refused}");
    ends_with_the_folder(&refused, &delivered);
}
