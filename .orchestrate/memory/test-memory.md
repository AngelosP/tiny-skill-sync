# Test memory

## Map

- [Tests](../../CONTRIBUTING.md#tests): test locations, throwaway folders and alternate drives.
- [Fixing a bug](../../CONTRIBUTING.md#fixing-a-bug) and [mutant checks](../../CONTRIBUTING.md#when-a-new-test-passes-at-once).
- [Live runs](../../CONTRIBUTING.md#live-end-to-end-runs) and [contributor rules](../../AGENTS.md): isolation and fixture boundaries.

## Commands

- `scripts\dev.ps1 test -Quick -Filter TEXT` for a relevant test-name filter.
- `scripts\dev.ps1 test` for the combined code-change gate.
- `scripts\dev.ps1 test -Root FOLDER` for an explicitly selected alternate test drive.
- Coordinate live runs and cleanup; do not run global cleanup while another worktree's tests are active.

## Learned

- `cargo test --lib <filter>` with TSS_NO_APP_UPDATES=1 and TSS_NO_SAVED_TOKEN=1 works from the repo root; cargo's "Finished" line on stderr makes PowerShell report exit 1 even when tests pass. Read the "test result" line, not the exit code.
- relaunch-smoke.ps1 -NoBuild runs in about 20 s and reports five PASS lines; it uses disposable %TEMP% roots.
- `-Filter` is one substring passed to `cargo test --no-fail-fast -- TEXT`. For Plugins (issue #7 F), `-Filter plugin` misses
  `win::copilot` (`-Filter copilot`), the runner tests in `win::proc` (`a_timed_out_child`, `cancelling_an_active_command`,
  `capturing_drains`) and `tests\plugin_manager.rs` (`fake_manager`). The Add source message tests (G) match `add_source`.
- `tests\cli.rs` `tss()` runs `cli::run` in-process with a TestHost and FakePluginManager; no exe is spawned.
- No test constructs the real `Copilot` manager; engine tests inject FakePluginManager via `with_plugin_manager`. An unscripted
  fake mutation panics; `Done(None)` means exit 0 with no change. Never mutate `copilot.rs` `launch()`: it could reach the real CLI.
- Smart App Control (os error 4551) blocks fresh build-script and test exes in a new CARGO_TARGET_DIR. Seed it with
  `robocopy target\<idle-dir> target\rev-test /E` and, if a test exe stays blocked, rebuild from a source copy in
  `target\rev-copy` (no `.cargo` folder there: a nested copy merges rustflags and rebuilds everything) with a salt comment
  added to that copy's test file. Mutants also go in that copy, so the shared tree other agents build is never touched.
- `FakeRemote::tree` ETags hash only the listed entries by default, as real GitHub answers HEAD and the branch by name with
  the same ETag. `set_branch_etags(repo, true)` makes them differ per ref, so a test can tell which ETag the engine kept.
- Released v0.7.0 has state format 1 and refuses format 2; format 2 first appeared unreleased (loose sources, then plugins).

## Coverage gaps seen (issue #7 F, uncommitted review)

- Untested at review time: remove `--uninstall-plugins` "held" branch (`engine\plugins.rs`), `launch()` isolation wiring and
  error mapping, mid-action timeout/cancel in a check, failed native probe before planning, plugin kind guards in `tss resolve`/`remove`.

## Coverage gaps seen (issue #8, uncommitted review)

- Fixed and covered: bundled or filtered items no longer cancel a lane's empty-listing guard; a finished history search keeps
  an unchanged mixed source at one request; E (HEAD ETag kept), type off/on holds an edit, two sources on one agent,
  `check_claims`, and the instructions-lane guard in a mixed source now have tests that killed their mutants.
- Still untested: the single confirm for a mass delete (`window.rs` `act`); only a live UI run can count the dialogs.

## Baselines

- Relaunch restart tests (proc, app, updater x2, shell) pass by filter; relaunch-smoke.ps1 -NoBuild: 5 PASS, exit 0 (one run observed by the test specialist).
- Issue #7 F (uncommitted): `-Filter plugin` 44 passed (23 lib, 1 app, 4 cli, 16 engine_plugins); `-Filter copilot` 4 passed;
  `add_source` 3 passed.
- Issue #8 (uncommitted, 2026-11-21, final gate): lib 620, app 44, cli 63, downtime 23, engine_failures 29, engine_lanes 28,
  engine_lifecycle 41, engine_plugins 43, engine_sources 9, engine_sync 57, http 21, plugin_manager 1, source_preview 3: all pass.
  Mutants killed: `root.rs` per-lane confirm, `cli.rs` F rule, `fresh_lane_ids` foreign-record check.
- Issue #8 UX tests (`issue8_` in `page.rs`, `control.rs`, `board.rs`) check the pure Surface and Board: the hero and tray
  tooltip when every type is off, What to sync layout at 344/420/560/900 px, the Edit-first empty preview, the source tooltip.
- The ui e2e uses most of the anonymous 60 requests/hour by itself. When the limit is used up, the app falls back to the
  `gh` token and its checks get slower; a lane turned back on shows its last "Up to date" while its new check runs, and
  settings edits are refused until it ends, so a scenario must wait for the `job-check` mark before the next edit (this
  was the repo-specific switch failures in rate-limited ui runs). `Get-PublicCommit`/`Get-PublicFiles` fall back to
  `gh api` on 403/429 the same way. Only scenarios that strip `gh` from the PATH (mixed, portable, the private step
  without sign-in) still need the anonymous quota.

## Section headers (review, 2026-11-22)

- Filters `section`, `what_to_sync`, `a_closed_type` (3+3+1 lib tests) cover `section_parts` and the header Looks; `--frozen` works.
- `kind_badge` already returns no warning when `k.on` is false, so the `on &&` in `sections()` warn only matters in a draft
  (`kind_is_on` uses draft settings); no test covers a draft-off type that needs attention.
- The e2e attention check reopens Skills through `Expand-SourceSections`, so its widened regex runs live (e2e ui 262/262).

## Header band (review, 2026-11-22)

- Unit bar: theme.rs `the_band_stands_out_from_the_title_bar_...` (summed gap ≥ 30 to Bg and Layer, Text/Text2 ≥ 4.5:1,
  status circles ≥ 3:1, high-contrast edge differs); page.rs `the_diff_header_shows_its_whole_sentence_beside_or_under_the_choices`
  measures captions at 6 DIP per character (the shared 7-per-character `Fit` overstates Segoe UI, which is under 5.8).
- Live bar: e2e `Test-Band` (summed gap ≥ 24) in the ui scenario's light and dark restart pass, wide and 640-DIP-narrow
  Show changes (shots 18*, 19*). e2e ui baseline after the band: 302 checks, 0 failed.

## App-update token fallback (review, 2026-11-22, uncommitted)

- `-Filter release` matches `release::tests` (22), `win::release_hash::tests` (2) plus 4 unrelated lib tests, 1 cli and
  1 engine_plugins test: 30 passed. `-Filter updater`: 12 lib tests. Lib total 642, integration 367 (CONTRIBUTING says 991/624).
- release tests inject `NoLookup` (panics on lookup) or `Lookup(closure)`; `script_with_bearer` asserts URL, limit and bearer
  per request. `Updates` tests use `FeedDouble`, never `Official`. Every script sets `TSS_NO_APP_UPDATES=1`.
  `release_hash::request_headers` takes the `ReleaseRequest`, with unit tests per request kind; the ignored owner-run
  `live_metadata_bearer_reaches_github` proves the bearer reaches GitHub despite WINHTTP_DISABLE_AUTHENTICATION (passed
  2026-11-22). A boundary test pins `TOKEN_LOOKUP_BUDGET` (exactly the budget: no lookup; 1 ms more: one retry).
- Nested `powershell -File scripts\dev.ps1 test ... 2>&1` exits 1 on success; read "All checks passed." and the result lines.
  `CARGO_NET_OFFLINE=true` with the runner worked (already built; nothing fetched).

## UI polish (review, 2026-11-22)

- New unit bar in theme.rs: `entry_chip_inks_and_text_read_on_every_entry_background` (light, dark, forced high contrast),
  `the_warning_and_error_inks_read_on_every_page_tint_and_fill` (Warn and Err at least 4.6:1 on every page, tint and own
  fill, light and dark) and `the_focus_ring_stays_visible_on_every_entry_background`. page.rs
  `source_marks_use_the_soft_check_dot_only_when_synced` pins `source_mark`. `each_look` skips high contrast: test that
  look with `set(Some(Look { mode: Mode::Contrast, .. }))` and restore the saved look.
- Light `Warn` is `#905500` (was `#9D5D00`) and `Err` `#BD291B` (was `#C42B1C`), changed at the source so the words clear
  4.6:1 on a hovered or selected entry. Declined by design, with the light numbers: off-chip `Text3` 2.7 to 2.8:1 (an
  inactive control; the tooltip and accessible name carry the meaning), chip outline and fill 1.0 to 1.7:1, chip icon 6.47
  against the 7.0 aim, and the focus ring over the accent bar (as at HEAD).
- Live bar: e2e ui 306 checks, 0 failed (entry height `56 * dpi / 96`, a "type chips" label). `Read-WindowSizeFile` opens
  window.txt with `FileShare ReadWrite|Delete` because the app rewrites it while the script reads. The "choosing 12 hours
  in 'Check every'" check has an 8 s `Wait-Maybe` and failed once in four full runs (the worker's save queues behind a
  running check); 30 s like its siblings would settle it.
- Final gate: fmt and clippy clean (local clippy 0.1.100 matches CI), library 673 passed + 1 ignored, integration 367
  (app 49, cli 63, downtime 23, engine_failures 29, engine_lanes 28, engine_lifecycle 41, engine_plugins 43,
  engine_sources 9, engine_sync 57, http 21, plugin_manager 1, source_preview 3), 0 failed. CONTRIBUTING's count is 1,041.
- Smart App Control blocks random fresh exes (os error 4551). In the gate it hit `app`, `cli` and `engine_sources`: touch
  `src\lib.rs` and rerun only those with `cargo test --no-fail-fast --test NAME`. For the bench and e2e the verdict is per
  file hash: touch `src\bin\tss.rs`, `cargo build --release --bin tss` until `tss.exe --version` runs, then use
  `dev.ps1 bench -SkipBuild` and `dev.ps1 e2e -Only ui -SkipBuild`. Never probe the tray exe with `--version`: it ignores
  the flag and starts the tray (use throwaway TSS_ and COPILOT_ paths and stop only that PID).

## Strip Sync now, header switches, card headers (review, uncommitted)

- `cargo test --lib win::ui` with `TSS_TEST_ROOT` under `%TEMP%` and `TSS_SKILLS_DIR` removed: 133 passed, 0 failed at review (the
  11 new or changed tests ran, e.g. `a_saved_source_gets_sync_now_...`, `every_row_and_header_lights_up_...`,
  `whole_row_hover_covers_...`), 134 after the fixes (one test added for a long default interval). Output redirected with
  `*>`; "Finished ... 0.05s" means the exe was already built.
- A saved page's header switch reads the board's `on`, so the global default is applied by `type_enabled_settings` only for a
  preview; `types_following(cfg, global)` in the page tests plays the board. Mutants of that preview code (switch ignoring the
  global default, or ignoring the settings being edited) both fail `a_preview_header_switch_follows_the_settings_and_waits_with_its_list`.
- The lib test exe is DPI-unaware: `app.manifest` is linked only into bins and examples (`build.rs`) and nothing in `src` sets a
  DPI awareness, so `GetDpiForWindow` is 96 in `control.rs` pixel tests whatever the desktop scale. Other scales are covered
  only by `paint.rs` (96/120/144/192) and `scale()` loops. The page geometry tests use the synthetic 7-DIP-per-character `fit`.
- Gaps found at review and closed in the same run: the `ui` e2e scenario now uses `KindSwitch` (the header switch reads the same as
  the list, and clicking it makes the same change as the list's choice) and checks the strip's Sync now tooltip; a global Off
  is covered by `types_following(cfg, global)` in `page.rs`; `engine::folder_changed()` now says "sync now (or run 'tss
  check')". The e2e additions were only parse-checked, because that scenario reads real GitHub.
- Still without a unit test: `window.rs` glue (`type_switch`, `id::SYNC_SOURCE` -> `Job::check_source`, More menu
  `page::SYNC_NOW`); `tests\app.rs` `check_now_*` prove the scoped job only. It was proven by driving the real window against a
  local fake GitHub (next bullet). A live mutant (strip button and More menu wired to the all-sources job) failed 6 of the
  scoped-request checks; undoing it (hash-checked) gave all checks back.
- Driving the real window offline: point the debug exe at a tiny local HTTP server with `TSS_API_BASE` and `TSS_RAW_BASE`
  (`src\github.rs:363`). Under the API base it must answer `repos/<owner>/<repo>/git/trees/<ref>` (ETag and 304,
  `?recursive=1`) and `repos/<owner>/<repo>/commits/<ref>`; under the raw base `<owner>/<repo>/<commit>/<path>`
  (`src\github.rs:372`, `:588`). It should log each request and change one file on demand, so a check's scope is read from
  its log. Use a disposable `TSS_HOME`, a config of format 3 with `global.types.plugins` false, a `startup-offer-seen` file,
  `TSS_NO_SAVED_TOKEN=1` and `TSS_NO_APP_UPDATES=1` (`New-LiveStartInfo` in `scripts\common.ps1`).
- Narrowest page recipe: set the window to 640x480 DIPs and drag the splitter (control panel id 304) to the widest list; with
  its 17 px scroll bar the page then lays out at 344 px, which is where the stacked "Sync every" strip appears.
- The Section pressed fill and focus ring are drawn in the control's own (narrower) rect while the hover band spans the header
  (cosmetic; deferred).

## Sky pattern outline (review, uncommitted)

- `dev.ps1 test -Quick -Filter sky_pattern` runs 5 lib tests (3 in page.rs, 2 in theme.rs), 0.40 s; all passed. The theme.rs pixel
  test uses real GDI text at 96/120/144/192 but only the light theme and widths 641/979. e2e.ps1 parse check: 0 errors.
- `Test-Band` sky sample is x=71 DIP (hero) or 50 (diff), y = middle of the title control; both lie in the gap no mark can enter.
- Gaps found at review and closed in the same run: the theme.rs pixel test now also runs in dark mode and fails unless the repository
  text, chevron, title and sentence of each header left ink in the picture (so a gap around nothing cannot pass); a page.rs check
  proves every mark missing from the unobstructed pattern (`monogram(w, &[])`) is within 5 DIPs of something, which is what catches
  a clearance that is too wide; Show changes and Preview have density floors of 41 at 980 and 92 at 1400. 20 deliberate bugs were run
  one at a time (hash-checked undo): 17 failed a test, 3 survived as behaviour-neutral (the title's ink window 7/20 down to 4 or 14
  high changes no mark; the main header's button keep-out removes nothing because the right-hand mountains already do).

## GitHub sign-in wizard (review, uncommitted on 37962b9)

- `scripts\test.ps1 -Quick -Filter X` with `CARGO_NET_OFFLINE=true`, all passed: `signin` 93 (lib 41, app 12, engine_failures 5,
  engine_plugins 1, http 3, signin_rules 29, signin_settings 2), `wizard` 23 (lib 22, app 1), `github_auth` 15,
  `engine_settings_change` 2, `cancelled_session_end` 1, `gh_token` 1. Names include the module path, so `wizard` (15
  `github_auth_wizard` tests, 5 `page.rs` and 2 `control.rs` `wizard_` tests, 1 app test) contains all of `github_auth`;
  `signin` misses those 22 library tests. A nested child's "running 1 test" line is not an extra test. Full gate
  (coordinator): 1,201 passed, 1 ignored.
- `cred::target()` is a OnceLock over `choose_target(cfg!(test), TSS_HOME, TSS_TEST_ROOT)`. Unit tests always get a
  `tiny-skill-sync-test:` target; integration binaries get one only when TSS_HOME or TSS_TEST_ROOT is set (test.ps1 sets
  TSS_TEST_ROOT and TSS_NO_SAVED_TOKEN). There is no tests/common guard, although design section 6 asked for one. No integration test
  reaches cred, SystemTokens, `GitHubRemote::from_env`, `gh_token` or `Tools::from_env` (cli.rs uses the TestHost fake).
- `TokenWriteLock` is the named mutex `Local\<target>:write`, so two test runs with the same TSS_TEST_ROOT share it. The
  `delete_token_if_matches` unit test takes it for real, so a run in parallel with a mutation copy can flake.
- The child re-exec tests in `tests\signin_settings.rs` and `src\win\signin.rs` check only `status.success()`. After a rename
  they pass with 0 tests. `proc.rs` asserts "1 passed".
- The AutoOpenKey dedup table in `tests\signin_rules.rs` only exercises the derived PartialEq. The real dedup test is
  `tests\app.rs` `signin_auto_open_uses_live_gates_and_only_records_an_actual_open`.
- No unit test covers the shell.rs `try_auto_sign_in` sampling (`window_in_front`, `dialog_or_menu_open`, `leaving`) or the
  `run_sign_in` `outcome.shown` gate. Only the live token-wizard scenario does, and its "no wizard" checks are single snapshots.
- `GitHubRemote::from_env`'s TSS_HOME loopback gate has no test (the viewer test flips the field). The wizard probe uses `from_env`.
- e2e `Read-Ui` reads text with SendMessageW WM_GETTEXT, which waits for the app to pump messages. `Measure-Object -Line`
  skips blank lines; use `(Get-Content FILE).Count`.

## Open proposals

- CONTRIBUTING.md Tests: list the extra filters a Plugins change needs (copilot, proc runner, fake_manager), or prefix those tests `plugin_`.
- CONTRIBUTING.md GitHub sign-in tests: a quick filtered run needs both `-Filter signin` and `-Filter wizard`.

## Destinations UI #10 (review, branch agents/windows-destination-workflow-implementation vs ce04ed2)

- Page tests live in `win::ui::page::tests` and many names lack "destination" (e.g. `changing_codex_skills_...`): run
  `-Filter win::ui` (185) plus `-Filter destination` (lib 52, app 1, cli 4, engine_lanes 1), `-Filter folder_pick` (2), `-Filter draft`.
- A Check sets `portable_probe_pending`, which is what makes `check_destination_edit` refuse while a check is queued or running.
- Lanes (`cfg.repos()`) do not depend on destination routes, so the `SaveIntent::CheckNewLanes &&` guard in `App::finish` is
  behaviour-neutral today: removing it survives every test. `generated_settings` destinations mutant is killed by
  tests\app.rs `draft_destination_choice_...`; `destination_default_edit` supported_type mutant by `destination_settings_only_offers_...`.
- Untested glue: `window.rs` `back_destination` focus, `destination_default` (BM_GETCHECK), `edit_custom_destination` loop.

## Grouped copy rows #10 (review, uncommitted on b66371f)

- New tests run by `-Filter copy` (lib 14, app 3, plus destination engine tests), `-Filter codex`, `-Filter could_not_be_looked_at`:
  all 7 new tests (3 board.rs, 4 tests\app.rs) observed passing. tests\app.rs helpers: `three_copies`, `grouped`, `copy_of`.
- Mutant `Board::forget_repo` without the `self.copies` loop survives `-Filter remov` (61 tests): no test re-adds a removed
  source and checks its copy rows are gone. Restored by copy-back, hash 7B777B0F... confirmed.
- Untested at review: stale witness on `Job::Diff` and `Job::DeleteGone` (only Resolve is checked), an unavailable
  destination switched off for the source (`copy_lanes` `.filter(|_| delivered)`), page.rs `grouped_tag` "off for this
  source" text, `is_open` default-closed Manage again rows, window.rs `selected_copies` retain and `choose_copy`.
- Fix pass (re-review, read only): `CopyRef::still_same` now also refuses a destination the source no longer delivers to.
  tests\app.rs `copy_jobs` + `refused` helpers run Resolve x2, Diff preview false/true and DeleteGone. Grouped-row
  open state uses `page::open_key` (a `\n` suffix when the row is closed by default), so a toggle stays tied to the default it changed.
- e7e3935 (agents/instructions grouped rows): tests\common roots Copilot agents/instructions at `root\agents` / `root\instructions` (`with_file_roots`); app tests `agents_in_team` helper. No instructions-kind grouped test at review.
- 179953b (settings-problems worktree): Done.destinations is listed by the worker from order.cfg, the optimistic 'after' of a pending save; a refused save reverts App.cfg but keeps that list (stale-list risk when destination IDs match). App-level tests use a `finish_save` helper in src\app.rs tests.
- 75c4b2c fix: Done.destinations is now (Config, list), shown only while it equals App.cfg; a failed save sets destinations_wanted; destination edits refused (STILL_SAVING) while a save is queued or sent. portable_probe_pending is also set by request_settings_reload, so CHECK_RUNNING can show during a reload.

## Folder picker helper #10 (review of 915d635, 2026-12-07)

- Filters: `folder_pick` = 5 lib + cli `the_tray_executable_started_as_the_folder_picker_only_answers`; `win::proc::tests` = 20
  (stream tests are `win::proc::stream_tests`); `destination_dialog` 2; `destination_form` 17. All passed.
- No test calls `folder_pick::choose()` or `proc::Helper::start/finish`: owner re-enable after a failed helper, the "already open"
  refusal, finish() ending a running helper and kill-on-close are untested. Live Quit ends the helper via `close_active`, not the job.
- Survivors observed in a temp worktree: EXIT_CHOSEN/EXIT_UNWRITTEN 0<->3 swap (only 1 and 2 are pinned, by tests\cli.rs);
  `moved ||` removed from `App::settings_reloaded` (`-Filter destination` 119 tests, `app::tests` 31).
- Temp-worktree mutants: `git worktree add --detach $env:TEMP\tss-review-mutants HEAD`, then robocopy `target\debug` there
  with `/XD incremental` (about 1 GB, seconds); only the crate rebuilds, no Smart App Control block seen. Target uses the new
  build-dir layout (`target\debug\build\tiny-skill-sync\<hash>\out\*.exe`, no `deps`).
- Other agents commit in this checkout during a review (HEAD moved 915d635 -> a67788b, scripts only): check `git log -1` at the end.
- Live logs: `%TEMP%\tss-e2e-dest-final.txt` 106/0 (915d635), `tss-e2e-dest-shots.txt` 112/0 (a67788b). LastVisitedPidlMRU has no
  tiny-skill-sync.exe entry on this machine, so that check holds on an empty set.
- Closed later the same day (coordinator): `the_helper_answer_is_a_whole_path_a_cancel_or_a_message` pins exit codes 0-3 as
  literals; `a_picker_that_ends_without_an_answer_leaves_its_window_usable` calls `choose()` (owner re-enabled, "already
  open" refused); `a_helper_still_running_is_ended_by_finish_or_by_dropping_it` (proc.rs) covers finish() and kill-on-close;
  the app.rs reload test now also moves the skills folder, killing the `moved ||` survivor. Full gate 1,365 passed / 0 failed.
