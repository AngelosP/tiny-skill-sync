# Quality memory

## Map

- [Code style](../../CONTRIBUTING.md#code-style): formatting, user-facing text and dependencies.
- [Contributor rules](../../AGENTS.md): safety invariants and implementation constraints.
- [Where to change what](../../ARCHITECTURE.md#where-to-change-what): module responsibilities.

## Commands

- `git --no-pager diff --check -- <assigned-paths>` for whitespace errors in the assigned change.
- `scripts\dev.ps1 test` is the code-change gate: formatting, clippy and tests.
- `scripts\dev.ps1 test -Quick -Filter X` runs `cargo test --no-fail-fast -- X` with TSS_NO_APP_UPDATES=1, TSS_NO_SAVED_TOKEN=1 and TSS_TEST_ROOT set. Judge it by `All checks passed` and the exit code; PowerShell wraps cargo's stderr in a NativeCommandError banner even when the run passes.

## Learned

- Tray restart review (uncommitted, 2025 run): `restart()` in src/win/ui/shell.rs reads `quit_queued` only before the handoff. A Quit that arrives after its last check is dropped by the `SHUT_DOWN` early return in `on_command`. Verify before any fix.
- `WM_QUERYENDSESSION` in shell.rs returns 1 without setting a flag, so a restart timer can still start a new tray after a logoff query.
- `scripts/relaunch-smoke.ps1` depends on `New-LiveRoot <prefix> <build>` (common.ps1), `$UiId.AppStatus` (e2e-lib.ps1) and `$CMD_QUIT`, all of which exist.
- Plugins sources (issue #7 F, uncommitted at HEAD 893cebe):
  - Decisions are in the pure `plugins::plan`.
  - The only executor is `apply::plugins::execute`: snapshot, `ready`, one command, snapshot, `record_verified`.
  - The real CLI runs only through `win::copilot`, behind the `isolated()` guard. Tests inject `FakePluginManager`, so the test suite never launches Copilot.
- `-Filter plugin` misses the isolation-guard tests (`copilot_*`) and the Add-source G tests (`add_source_*`). Run those filters as well. The tests\plugin_manager.rs test is now `fake_plugin_manager_*`, so `-Filter plugin` covers it and `-Filter fake_manager` matches 0.
- Round-2 review of the Plugins fix waves (uncommitted, HEAD 893cebe). Verify each of these before fixing:
  - In `check_plugins_in` (src\engine\plugins.rs), the blocker and "choice no longer applies" paths `return Err` before the ETag, `needs_attention` and `plugin_attention_rows` bookkeeping.
  - `resolve_plugin` sets no retry.
  - `copilot::mask_encoded` treats `/`, `-` and `_` as encoded, so `AngelosP/tiny-skill-sync-fixtures-public` (exactly 40 characters) is masked.
  - `COPILOT_AUTO_UPDATE=false` is enforced only by scripts\e2e-lib.ps1:543. The `isolated()` guard does not check it, and does not check that HOME and CACHE differ.
  - proc.rs:171 still checks cancel after the child exits.
- `proc::capture` (src\win\proc.rs, about line 161) checks cancel again after the child has exited, so a finished command can still report Cancelled. When that happens, `apply::plugins::execute` skips its verification snapshot.
- `plugins::NameMap` rejects duplicate JSON keys on read, which ARCHITECTURE.md documents. `tss resolve` reads the action from the third word, so a skill named like a plugin action still parses.

- Issue #8: `Which::One(lane)` for a non-plugin lane still expands to the whole source (engine.rs `sync_in`). Round 2 scoped `confirm_mass_delete` to the named lane (root.rs `sync_source` `confirmed`; cli.rs `check` maps a lane-ID query to that lane). Check any new per-lane option the same way.
- Issue #8 round 2: `state.json` format 3 (`needs_format_3`: `lane_polls` or plugin approval `roots`); `seen::update` re-reads before merging and never overwrites a newer file; `catalog::Capabilities` is computed but read only by tests (board reads `inventory::PluginCapabilities`).
- Issue #8 lanes of one source run in order (skills, agents, instructions, plugins) after one shared root listing (src\engine\root.rs `sync_source`); a remote failure in a later lane stops only the lanes after it.
- Section headers (`Look::Section { title, icon, open, marks, warn }`): layout is the pure `section_parts` (control.rs), with the title measured only when `warn`. The warning shows only on a closed type that is on (`kind_is_on`) and where `kind_badge(k).1` is true; the window text then ends in "collapsed. Needs your attention.", which e2e-lib `Expand-SourceSections` accepts. A live `Test-Painted` check over a whole header cannot prove one glyph inside it was drawn.
- Header band (2026-11-22): roles Band/BandEnd/BandEdge in theme.rs; the gradient is drawn in page.rs `backdrop`/`diff_backdrop`, never in a panel. Two bars judge the same colours: theme.rs requires a summed RGB gap ≥ 30 to Bg and Layer at 17 samples, e2e `Test-Band` ≥ 24 (a dither tolerance). Keep them consistent when retuning the palette.
- e2e-lib `Open-Repo` discards `Wait-Live`'s result (fixed 2026-11-22); before that every call printed a stray `True`.
- App-release token fallback (uncommitted at HEAD 1417633, 2026-11-22):
  - `release::metadata_at` retries a `limited` anonymous answer once through `TokenProvider`, only while more than `TOKEN_LOOKUP_BUDGET` (GH_TIMEOUT + 2 s) remains. Any retry failure returns the original error.
  - `release_hash::request_headers` accepts a bearer only for https `api.github.com:443` with a printable-ASCII token, and wipes the header after the send. `release_hash::get` always connects with TLS on port 443, whatever the URL says.
  - The retry answer gets the same validation as the anonymous one; a validation error on the retry maps to the original anonymous error.
- `proc::gh_token` worst case: 5 s wait, plus the 1 s reader deadline (proc.rs:183), plus 2 x 100 ms (proc.rs:270). `run_capture` passes a fresh AtomicBool, so a lookup cannot be cancelled.
- The engine's `ask_github` also retries with the token on any RateLimited or NotFound, but it returns the retry's error.
- scripts\test.ps1 runs `cargo fmt --check`, then `cargo clippy --all-targets -- -D warnings`. Only the default lint groups apply (no pedantic).
- Strip Sync now, header switches and card headers (uncommitted at HEAD 205df7f; review found no blocker):
  - Ids: `SYNC_SOURCE` 306 (was `CHECK_NOW`), `KIND_SWITCH` 480..483, `SECTION_*` 470..475; no collisions. `PREVIEW_NOTE_TEXT` and `IGNORED_TEXT` are both 429, which predates it. `SYNC_NOW` is the one constant for the top button, the strip button and the More item.
  - `Surface.row_bands` is `Vec<RowBand { at, round }>`; `row_pointer` binary-searches it, so it must stay sorted and non-overlapping. Only `rows_card` and `section_header` push to it.
  - Header switch and "What to sync" list both mean `override.unwrap_or(global)`: the switch reads `kind_is_on` (saved: `KindView.on` from `source.effective_types`; draft: `type_enabled`), the list reads `type_choices`. Same snapshot, so they agree; the page tests cover a global Off too (`types_following(cfg, global)`).
  - Page width at the 640-DIP minimum is 344, so the card width `cw` is 296 (`PAD_X` 24).
  - Fixed after this review, in the same run: `engine::folder_changed()` now says "sync now (or run 'tss check')"; `scripts\e2e.ps1` (`ui` scenario) now checks `KindSwitch` both ways and the strip's tip (parse-checked only: it uses real GitHub); the "What to sync" marks keep a 12 DIP inset like the other right-hand controls.
  - Still open: the Section pressed fill and focus ring are drawn in the control's own, narrower rect (cosmetic; the hover band is the whole header).
  - Line endings in the working tree are mixed (CRLF: paint.rs, docs, scripts; LF: control.rs, page.rs, window.rs) with `core.autocrlf=true` and an LF index, so git prints "LF will be replaced by CRLF" warnings. `git diff --check` still exits 0.
- GitHub sign-in wizard (uncommitted at HEAD 37962b9, 2026-12-03, read-only review; nothing was run):
  - Pure model in src\signin.rs (`Wizard`, `Event`, `Effect`, `view`). The window is src\win\ui\github_auth_wizard.rs (never wizard.rs). Detection is in src\win\signin.rs; the helper sessions are in src\win\signin_run.rs.
  - Every GitHub link in the window now goes through `github_auth_wizard::open_github_url` (ShellExecuteW on the UI thread; there is no CoInitialize anywhere in src), not `proc::explorer`. `proc::explorer` now opens folders only (ui\mod.rs).
  - `proc::run_capture` has no production caller (it is pub, so dead_code does not fire). `gh_token` goes through `gh_token_at`. `TOKEN_ARGS` includes `--hostname github.com`.
  - `cred::target()` uses `tiny-skill-sync-test-<instance tag>` whenever TSS_HOME or TSS_TEST_ROOT is set. `win::signin::EnvKeys::from_env` reads only the process environment when TSS_HOME is set; tests never read the registry environment.
  - The wizard saves `token_env` to config.json (`config::save_token_env`, a fail-fast lock). The home-folder watch (`check_home` in shell.rs) reloads it, and `draft_settings_changed` ignores a change to `token_env` alone.
  - In `remove_token` (github_auth_wizard.rs), `Removal::Keep` and an unreadable token both return true. signin.rs then treats that as removed. Verify this before relying on the token-removal Finish text.
  - The doc comments named coordination work legs ("Frozen contracts", "Wiring", "Settings implements ..."). Grep for such names in later reviews.
  - Live log e2e-20261203-024519 (157 checks) never clicks "Copy code and open GitHub" or a link, and never removes a saved token.
- Destination UI (#10, branch agents/windows-destination-workflow-implementation, HEAD 6a16430, 2026-12-06):
  - Destination edits go App::edit_destinations (snapshot, SaveIntent::SaveOnly) through shell::settings_edit; draft choices go App::edit_draft_destination through with_source_edit (no write). `portable_probe_pending` is also set by any queued Job::Check, which is how "refused while a check is pending" works.
  - shell::settings_edit / with_source_edit already `tell()` every error, so `let _ = shell::edit_*` in window.rs is the local convention, not a dropped error.
  - Custom modal: window.rs `edit_custom_destination` loops `destination_dialog::run` + `Request::retry`; stale results are guarded by `page_revision` (`same_modal_page`) and `destination_form::check_original`.
  - Page ids: DEST_ROW 600..699, SOURCE_DEST_ROW 700..799; 438 and 451 are reserved comments. Modal ids 600..624 live in their own window.
  - `-Filter destination`: 58 passed (52 lib + 1 + 4 + 1), exit 0.
- Grouped copies (#10, uncommitted at HEAD b66371f, 2026-12-06):
  - `app::CopyRef::still_same` gates Resolve/Diff/DeleteGone on the worker. `board::copy_witness` is lane + dest + Skills folder only; it does not include delivery. `Engine::resolve_at` does not check `cfg.delivers` either. `Order.cfg` is cloned at dispatch (app.rs `next_order`).
  - DeleteGone scoping: root.rs:396/452 confirm Copilot only when `confirm_destination` is None, and only the named destination otherwise.
  - Board keeps `copies: BTreeMap<dest, CopyBoard>`. `forget_repo` clears every copy board. Slots of deleted custom destinations are never dropped.
  - Fix pass: `still_same` now checks the witness, then `cfg.delivers`. `with_copies` returns early for a disabled `view.enabled`. `App::retain_current_work` calls `Board::retain_destinations`. `board::other_destinations` hard-codes the order Claude, Codex, then the custom destinations. Grouped Open folder and Copy path go through `shell::destination_root` (window.rs `grouped_skill`).
  - Filters: `copy` 14 lib + 3 + 1 + 1 + 6 + 1 + 2 + 2 passed; `codex` 3 + 2; `one_copy` 1 + 1 + 3. All exited 0.
- Commit e7e3935 (agents and instructions in grouped rows):
  - `copy_witness` and `lane_delivers` take the kind from `cfg.find(lane)`.
  - The engine's `resolve_at` checks `delivers` itself (backend 4d6fee7). `loose::resolve_file` Overwrite refuses with STALE_REVIEW when `file_review.dest` differs.
  - `shell::destination_root` is hard-coded to Skills, but only Skills rows open or copy folders.
  - No grouped-row test covers an instructions lane.
- Commit 179953b (worktree windows-destination-settings-problems: problem lines in Settings):
  - The worker lists the destinations from `cfg = order.cfg`. That is the requested `after` even when a save was refused, because `perform_with_updates` never reverts `cfg`.
  - On a failed save, the UI's revert (`self.cfg = save.before` in `finish`) does not set `destinations_wanted`.
  - `App::destination_list` keeps the worker's problems and folders only while the destination IDs match the settings.
  - Fixed in 75c4b2c: `Done.destinations` is now a `Listed` (cfg, list) pair, shown only while that cfg equals `self.cfg`. A failed save sets `destinations_wanted`. `check_destination_edit` refuses with STILL_SAVING while `saves_sent` is set or a save is queued.
  - `CHECK_RUNNING` is chosen by `portable_probe_pending`, which `request_settings_reload` also sets.
- Folder picker helper (#10, commit 915d635):
  - `tiny-skill-sync.exe --choose-folder <owner hwnd, decimal> <title>` answers as UTF-16 LE on its stdout pipe. Exit codes: 0 chosen, 1 cancel, 2 message, 3 unwritten; anything else reads as "The folder picker stopped unexpectedly." Only the flag and codes 1 and 2 are pinned by tests\cli.rs.
  - Tray side: `folder_pick::choose` disables the owner, `proc::Helper::start` (job set via PROC_THREAD_ATTRIBUTE_JOB_LIST, kill-on-close with SILENT_BREAKAWAY_OK, nowait 64 KiB pipe), then a nested `shell::pump` until ACTIVE is marked exited. `Helper::finish` uses TerminateProcess(1) and waits 2 s.
  - The helper writes its answer only after CoUninitialize and FreeLibrary. Show re-enables the owner before that, so the dialog is enabled while `Editor.pick` is still pending (`editable()` false) until the helper exits.
  - `control::set` never rewrites the text of a `Look::Edit`, and destroys stale controls rather than hiding them. The dialogs' STYLE (dialogs.rs) has no minimize box.
  - Start-up lists no destinations. window.rs `go()` calls `shell::list_destinations` for Settings and Destination pages. `settings_reloaded` re-arms only when a list exists; it runs before `finish` stores the job's list, so one redundant listing is possible.
  - Filters at 915d635, all exit 0: `folder_pick` 5 lib + 1 cli; `folder_picker` 1 + 1; `destination_dialog` 2; `destination_form` 17; `starting_up_lists_no_destinations` 1; `a_reload_lists_the_destinations_again` 1.
  - Later the same day (coordinator): the lib test `the_helper_answer_is_a_whole_path_a_cancel_or_a_message` pins all four exit codes as literals, and a helper message over 512 UTF-16 units reads as STOPPED.
## Baselines

- `cargo test --lib win::proc` with TSS_NO_APP_UPDATES=1 and TSS_NO_SAVED_TOKEN=1: 9 passed.
- `cargo test --lib updater`: 12 passed.
- `cargo test --lib restart`: 5 passed.
- `git --no-pager diff --check` on the assigned paths: exit 0 (only CRLF warnings).
- Plugins work, uncommitted at HEAD 893cebe, 2026-11-20:
  - `-Filter plugin`: 44 passed (lib 23, app 1, cli 4, engine_plugins 16).
  - `-Filter copilot`: 4 passed (3 in lib, 1 in tests\cli.rs).
  - `-Filter fake_manager`: 1 passed. `-Filter add_source`: 3 passed.
  - All four exited with code 0.
- Plugins round-2 review, run through `scripts\dev.ps1 test -Quick -Filter X`; every run exited 0 with `All checks passed`:
  - `plugin`: 82 passed (38 + 3 + 11 + 29 + 1).
  - `copilot`: 17. `add_source`: 4. `question_height`: 1. `format`: 4.
- Re-check of fix round 1: `cargo test --lib restart` 6 passed; `a_restarted_tray_says_so_when_its_first_look_is_done` and `a_restarted_tray_is_told_apart_from_one_the_user_or_windows_started` each 1 passed. The PowerShell wrapper reported exit code 1 although each test reported ok; treat the exit status as unverified.

- Token fallback review (2026-11-22, run at the repo root):
  - `cargo fmt --check`: exit 0, no output.
  - `git --no-pager diff --check` on the 6 changed paths: exit 0.
  - Clippy was not run: Application Control blocks it on this PC.

## Open proposals

None.
