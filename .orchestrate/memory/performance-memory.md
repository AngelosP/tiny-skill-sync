# Performance memory

## Map

- [Measuring](../../CONTRIBUTING.md#measuring): benchmark commands and budgets.
- [Measured cost](../../docs/GUIDE.md#measured-cost): existing measurements and their conditions.
- [Threads and waking up](../../ARCHITECTURE.md#threads-and-waking-up): worker and idle behavior.

## Commands

- `scripts\dev.ps1 bench` measures the release app; coordinate builds and desktop access first.
  It uses the network and throwaway data, not the real installation.
- Use the [benchmark documentation](../../CONTRIBUTING.md#measuring) rather than inventing thresholds.
- `scripts\dev.ps1 test -Quick -Filter TEXT` runs only `cargo test -- TEXT` (no fmt or clippy). Run it nested from
  Windows PowerShell 5.1 and cargo's stderr turns into `NativeCommandError`; the tool may report exit 1 although the
  script printed "All checks passed." Capture `$LASTEXITCODE` explicitly (observed 0 on 2026-11-20).
- `-Filter plugin` skips `tests/plugin_manager.rs` (`fake_manager_distinguishes_false_success_failure_and_real_snapshot_change`).
- No approved size tool: `cargo-bloat` is installed in `~/.cargo/bin` but is not an approved check; no llvm-tools; no
  dumpbin on PATH. A no-op `cargo build --release` ("Finished" with no "Compiling") proves the exe matches the tree.
- Release profile (Cargo.toml:78-85): opt-level "z", fat LTO, codegen-units 1, panic abort, strip symbols.

## Learned

- Restart after an app update (verified tray, `--restarted`): the new tray polls `CreateMutexW` every 100 ms for up to
  120 s while the old tray holds the mutex (`src/win/ui/shell.rs` `run`). The old tray's `restart()` blocks the UI
  thread in `Started::ended_within(1 s)`; the new copy cannot exit in that second on the normal path, so the full
  second is always spent before `shutdown(false)`. Shutdown may add up to `QUIT_WAIT` (2 s) if a job is queued.
- Hashing for a restart (`replacement::verified_tray` -> `disk_hash`, streaming SHA-256, 16 KiB buffer) runs in
  `Updates::run`/`commit` on the worker thread (`spawn_worker`). The UI thread only moves the `Option<VerifiedTray>`.
- Retry timer `TIMER_RESTART` (500 ms) is set only while a pending restart meets an open question or menu, or a
  borrowed shell. It is not set otherwise.
- `ARCHITECTURE.md` "Threads and waking up" says nothing polls; the 100 ms mutex wait is a documented exception
  that is missing from the doc.
- Quit race (inspection): `quit_queued` runs only after the 1 s wait and before `shutdown(false)`. Messages posted
  between that check and `DestroyWindow` (e.g. `--quit` from the CLI) are dropped; the menu cannot open during the
  block.
- `cargo test --lib only_a_tray_proven_and_held` passed (0.31 s). It covers `proc::start`, `ended_within` (Some(7),
  then None while running), and `stop`.
- Intervals: `DEFAULT_INTERVAL` is 1 day (config.rs:20), not 6 h. Presets run from 30 min to 1 month (page.rs:35).
  The custom minimum is 5 min (`MIN_POLL_MINUTES`, interval.rs:12).
- The Engine is moved into the worker thread (`spawn_worker`, shell.rs:375), so the UI thread cannot call the engine
  or the Copilot CLI. The UI thread blocks on the worker only at Quit (`QUIT_WAIT` 2 s, after setting cancel).

### Plugins source (issue #7 F, inspection of the uncommitted tree on HEAD 893cebe)

- A timer poll that GitHub answers with 304 starts no process and does no file I/O. Test:
  `plugin_timer_304_is_one_root_request_with_no_manager_calls_or_state_write` (tests/engine_plugins.rs). On an
  explicit check, a 304 is followed by a second, unconditional root-tree request (no catalog is cached).
- `check_plugins_in` (engine/plugins.rs:249-264) stores no ETag while any row needs attention, meaning any status
  except UpToDate, HostedElsewhere or a completed Planned. `record_verified` (plan.rs:226) also clears it. The
  scheduler (`due_of`, scheduler.rs:124) checks such a source once in each app run (30 s after a sign-in start) and
  then at every interval, the same rule as a held Skills repository.
- One such poll costs: the root tree without ETag, a commit pin (2 API calls), 1+N raw manifest downloads,
  2 Copilot CLI launches, and a read of `COPILOT_HOME\settings.json` (whenever a non-default market exists).
- `decide` (plan.rs:402) returns TurnedOff before it checks the fingerprint. NeedsApproval has no decline choice.
  RemovedInCopilot offers only Reinstall. AlreadyInstalled, AlreadyTracked and Rejected have no choice. Each of
  these can leave a source unsettled indefinitely.
- `snapshot()` costs 2 launches. `execute()` costs 5 (before 2, command, after 2), or 4 for Adopt, Approve and
  Forget. A first check with N installs costs 7 + 5N. The engine lock is held throughout; another process waits
  `DEFAULT_LOCK_WAIT` (3 s, engine.rs:52) and then reports Busy.
- CLI timeouts (win/copilot.rs:19-20, 165): 30 s per probe, 180 s for add, install and update, 60 s for uninstall.
  Only cancel stops the action loop; a TimedOut moves on to the next action.
- `proc::capture`: a KILL_ON_JOB_CLOSE job, NUL stdin, 2 pipe readers (joined, 1 s deadline plus 100 ms after
  `CancelSynchronousIo`), and a 50 ms wait that polls cancel. The output cap is `MAX_OUTPUT`.
  - `create` sets no priority class, so CLI children run at normal priority even for background orders.
    `THREAD_MODE_BACKGROUND_BEGIN` applies only to the worker thread.
  - Since F, `gh auth token` (`run_capture`) also goes through `capture`.
- Bounds: `MAX_TREE_BYTES` is 16 MiB (github.rs:20), `MAX_MANIFEST_BYTES` 256 KiB, and `MAX_SETTINGS` 4 MiB. The
  plugin listing is always the whole branch root.

### Mixed sources (issue #8, inspection of the uncommitted tree, 2026-11-21)

- Smart App Control blocked every fresh build script in a new target dir (os error 4551 on proc-macro2, quote,
  serde_core), even after retries and `CARGO_PROFILE_RELEASE_BUILD_OVERRIDE_DEBUG=1`. A new reviewer target dir may
  therefore build nothing; plan on inspection or reuse an existing reviewer dir.
- Bench copies `target\release\*.exe` (`common.ps1` `New-LiveRoot`); the exe row budget is 1.70 MiB (bench.ps1:433;
  raised from 1.40 by the coordinator with the owner's delegated authority for issue #8, 2026-11-21).
- One source = one conditional root listing (`engine/root.rs` `sync_source`/`root_listing`, always `path ""`,
  recursive). `shared_etag` (root.rs:134) is conditional only if every on-lane holds the same `etag#rules` tag.
  A 304 calls only `touch_check` (lazy time); `set_lane_poll` ignores time-only changes (state.rs:775).
  Tests: `an_unchanged_source_costs_one_request_and_writes_nothing...` (tests/engine_lanes.rs:346).
- Saved history searches: the mixed-source shortcut is fixed. When the commit is unchanged and every lane could
  skip the listing (`shared_etag`), it costs 1 commit request and makes no state write (root.rs:267-277; test
  `a_finished_history_search_keeps_an_unchanged_mixed_source_at_one_request`, engine_lanes.rs:400).
- `confirm_source_at` (github.rs:230) fetches `historical_tree(.., "")`, i.e. a full recursive `COMMIT:` tree, only
  to compare the root SHA for lane views. `RootListing::confirmed` dedups it across file lanes, not with skills.
- `lane_files` (loose.rs:82-89) scans every entry under the lane path (whole repo for `""`) against every leaf with
  `same_win_name` (2 UTF-16 allocs + FFI each); HEAD scanned only top-level entries.
- `lane_discovery` (tree.rs:231) re-runs `entry_index` and clones every scoped entry per lane call; `sync_files_in`
  calls it twice for a new file lane.
- Splitter: drag saves `window.txt` once at the end (window.rs:547); each arrow key reads and writes it on the UI
  thread (window.rs:566-571). Every drag move re-lays out hero, nav and page. A list timer was removed; no new timer.

### UI polish (source entries, header band, soft dot; inspection of the uncommitted tree on 555ca17, 2026-11-22)

- `theme::palette` runs once per look: `derived` caches it with `get_or_insert_with` (theme.rs:252; `palette` at 375).
  Its colour step search is bounded (about 121 colours per search, about 1,000 `lum` calls), well under 1 ms.
- A source entry's layout costs about 8 to 13 `measure` calls (`page::source_entry`); `shortened` finds the owner's cut
  with `partition_point`. The nav layout reruns on every `WM_SIZE` and is linear in the sources (about 10 ms at 200
  sources: an estimate, not measured).
- The diff creates no GDI object per paint and adds no timer, idle wake-up or file I/O.
- Measured in the final bench (`bench-20261122-150051.md`, all rows within budget): open to painted median 33.0 ms,
  max 37.4; not measured: resize time with 50 to 200 sources.

### Row bands, header switches, Sync now (inspection of the uncommitted tree on 205df7f, 2026-12-01)

- Hover (control.rs `row_pointer`): the band under the pointer comes from `partition_point` over the sorted bands, O(log n)
  (about 11 probes for 2,100 bands) and the same shape as HEAD. A changed band invalidates only the old and new band
  rects (`RedrawWindow` with `RDW_INVALIDATE | RDW_ALLCHILDREN`, no `UPDATENOW`); an unchanged band invalidates nothing.
  The nav and diff lists have no bands and keep the per-control tint.
- Painting: `paint::begin` reuses one cached DIB and DC (grows in 128-px steps); `fill_argb_corners` writes into the DIB
  bits with no allocation and no GDI object. Every window painted runs `draw_panel`, which walks all decos with a
  `paint::visible` check: O(decos) per window, about 70 us at 2,000 decos (an estimate, not timed). Child HWNDs exist
  only within `NEAR` = 1,200 DIPs of the viewport.
- Rounded corners shade `ceil(max(top, bottom, bw) + 1)` rows per pixel with a `sqrt`: 6 rows at 96 DPI, 11 at 192 DPI,
  only for first/last rows and closed headers. Splitting top and bottom edges would save about 40 us (an estimate).
- Page build per row: 1 item, 1 divider, 1 band (24 bytes, 16 at HEAD). Per type header: +1 band and +1 switch child
  (`KIND_SWITCH`). The narrow interval layout adds about 10 `measure` calls. Nothing O(n^2) was added. `render()`
  rebuilds every panel on each `update` / `WM_SIZE`; `fitted()` builds twice when a page overflows (older than this).
- No new timer, thread, poll or file I/O; `type_switch` and `SYNC_SOURCE` run only on a click. `row_bands` is 24 bytes
  per band: about 50 KB at 2,100 bands (about 34 KB at HEAD).
- Size of the diff (counted with `git diff -U0` against each file's first `#[cfg(test)]` line): 196 production lines added
  (control 43, page 122, paint 15, window 16) and 296 test lines (control 51, page 223, paint 22). A rule of thumb of
  10 to 20 bytes of code per line at opt-level "z" gives 2 to 4 KB; not measured.

### Sky pattern around the lettering (inspection, 2026-12-01)

- `hero()` / `diff_head()` run only inside `window.rs` `lay_out`, called by `render` (window.rs:564) on `WM_REFRESH`
  (`update`), size, drag, theme and DPI. `window::refresh()` posts nothing while the window is closed (hwnd null), so a
  tray-only idle app and an unchanged poll with the window closed never build a header. An open window rebuilds every
  panel on each `on_kick` (older than this change). `monogram` is lazy, no allocation per mark; `keep_out` is one small Vec.
- Band marks: `paint::band_mark` looks up `MARKS` (Vec, <=8 masks per DPI: 4 kinds x 2 tilts) linearly, no allocation on a
  hit, blends the mask rows (about 20x20 px at 96 DPI). Masks are dropped at `paint.rs:258` (window close).
- `scripts\dev.ps1 test -Quick -Filter sky_pattern`: 5 lib tests passed (0.40 s) on this tree.
- Exe 1,780,224 bytes (coordinator) = 2,355 bytes under the budget.

## Baselines

- `bench-20261119-225701.md`: tray 7.9 ms median; idle threads/handles 5/149; after poll 9/340; exe 1,168,384 bytes.
- `bench-20261120-001349.md`: tray 8.1 ms median; idle threads/handles 5/154; after poll 9/345; exe 1,172,480 bytes
  (+4,096). The exe row is over its 1.1 MiB budget before and after this run; the user deferred size work.
- Handles grew by 5 between those runs (149 to 154 idle). Not attributed to the restart code; no measurement
  isolates it.
- `bench-20261120-122900.md` (before plugins): exe 1,287,680 bytes; tray median 9.3 ms; idle threads/handles 5/149;
  after a poll 9/340 (budget 10/350); an unchanged poll used 15.6 ms of CPU with 0 file I/O.
- Plugins F4 (verified by a no-op release build on 2026-11-20): tray exe 1,415,680 bytes, 104,960 over the
  1,310,720 budget; tss.exe 1,204,224. Plugins add about 127 KB. The coordinator's linker map put about 116 KB
  in plugins.
- Issue #8 (observed, not my build): `target\release` built 07:49 on 2026-11-21 from the feature tree (dep-info lists
  sources.rs and location.rs; no newer source): tray 1,707,520 bytes, tss.exe 1,482,240. That is 291,840 more than
    plugins F4. The coordinator's map: HEAD v0.8.0 1,434,112 bytes, +273,408, spread across modules
    (`target\size-diff.txt`).
  - `bench-20261121-082936.md` (issue #8, all rows within budget): tray 9.2 ms; startup job 8.54 ms for 5 files
    (5.7 ms before, 1.1 ms on 2026-11-20 00:13); open to painted 55.4 ms median, max 63.1 (37-47 before); unchanged
    poll 31.3 ms CPU, 0 I/O; idle 5/154; after a poll 9/345, 1.0/2.9 MiB; exe 1,707,520 against 1.70 MiB
    (75,059 bytes headroom). Bench now adds with `--yes` (bench.ps1:252), so the fixture source has all detected types,
    not skills only. Rows before and after are not like for like.
- `bench-20261122-024320.md` (section headers, coordinator's run, all within budget): open to painted median 31.1 ms,
  max 35.4; window working set 11.3 MiB; poll CPU 46.9 ms (3 ticks of 15.6 ms, about 3 ms under 50 ms); exe 1,738,752
  bytes (43,827 bytes headroom under 1.70 MiB).
- `bench-20261122-150051.md` (UI polish, coordinator's run on the final release pair, all within budget): tray 8.1 ms
  median; open to painted 33.0 ms median, max 37.4; window 11.4 MiB; poll CPU 46.9 ms (3 ticks); idle 5/154, after a poll
  9/345; exe 1,769,472 bytes (13,107 bytes headroom under 1.70 MiB), tss.exe 1,484,800. The exe grew 30,720 bytes since
  the section headers.
- A section header measures its title only when `warn` is set (control.rs `draw_ctl`, `Look::Section`). The bench
  fixture's 3 up-to-date skills probably never set it (not confirmed), so paint timing does not cover that branch.
- No measurement exists of a Copilot CLI launch (wall time, CPU, memory) or of a plugin poll.

- `bench-20261130-200454.md` (a local run on the owner's PC, Ryzen 7 5800X3D, Windows 11, warm): open to painted median
  76.1 ms, max 80.3 (n 5); the 19:42 run (exe 1,767,424 bytes, so a different build) read 58.9 / 66.2 and an unchanged
  poll of 15.6 ms CPU; not a pure noise estimate. Window
  13.7 / 5.1 MiB; poll CPU 46.9 ms (3 ticks, 3.1 ms under 50 ms), 0/0 file I/O; idle 0 CPU, threads/handles 5/149; after
  a poll 9/340; exe 1,771,008 bytes.
- `target\release\tiny-skill-sync.exe` seen on 2026-12-01, built 03:27 (before HEAD 205df7f was committed at 03:59 and
  before the row-bands change): 1,773,056 bytes, 9,523 bytes under the 1,782,579-byte budget (1.70 MiB).
- `target\release` built on 2026-12-01 at 16:10 from the final tree of the four-tweaks run (row bands, header switches,
  Sync now in the strip, stacked interval layout; coordinator's `scripts\build.ps1`, measured by file size, no bench):
  tray 1,779,200 bytes, 3,379 bytes under the budget (0.19%); tss.exe 1,486,848. The tray is 6,144 bytes larger than the
  03:27 build above, which is not exactly HEAD. The next change that adds code will probably need size work or a new budget.

## GitHub sign-in wizard (static review, 2026-12-03, HEAD 37962b9 plus working tree)

- Exe budget raised to 1.90 MiB = 1,992,294 bytes (`scripts\bench.ps1:433`). File stat of the live-run build (06:44):
  tray 1,901,568 bytes (90,726 bytes headroom), tss.exe 1,515,008. Cargo.toml, Cargo.lock, build.rs unchanged.
- Release profile is already opt-level z, fat LTO, 1 codegen unit, panic abort, strip; no profile win left.
  No size tool is wired into scripts (`size-s`/`size-z` profiles exist but are unused).
- Poll path additions are pure: `note_sign_in_outcome`/`checked_sign_in` return early without a `need`; engine
  `for_request`/`for_repo` run only in `map_err`; token acquisition (`SystemTokens`) unchanged.
- Wizard-only polling: helper worker `park_timeout` up to 15 min (`signin_run.rs` `PIPE_POLL`, 25 ms, raised to
  100 ms after review), dialog timer 150 ms, detection `git config` 10 ms sleep loop (5 s cap). Wizard open runs
  `Config::load` + CredRead on the UI thread. Detached wizard workers are not joined; a probe can outlive close by one
  WinHTTP timeout. No bench or soak opens the wizard, so these are inspection-only.
- Measured 2026-12-03 (coordinator, same PC, back to back): final build `bench-20261203-074412/074613/074725.md` vs
  HEAD 37962b9 `bench-HEAD-37962b9-run1/run2.md`. Equal within noise: tray 7.8 vs 7.8-7.9 ms, painted 35.3-35.7 vs
  35.1-35.7 ms, idle 0 cycles/0 I/O/0 faults and 5/154, unchanged poll 0/0 reads/writes with 1,181 other ops in all,
  after a poll 9/345 and 2.9 MiB private in all. Poll CPU 46.9/15.6/15.6 vs 31.3/31.3 ms (ticks). HEAD exe was
  1,781,760 bytes (819 under the old 1.70 MiB cap; an earlier brief's "1.63 MiB" was wrong); sign-in adds 119,808.
- Soak `soak-20261203-071631` (25 min, 5-min checks, 3 changes): private 3.1 MiB after warm-up, flat at about
  3.5 MiB after 614 s; 0 reads/writes between checks; CPU 203 ms. Its `cycles_m` column shows tick noise: the three
  changed checks each cost 145-154 M cycles but were charged 15.6 to 62.5 ms; unchanged checks cost about 40 M
  cycles. Compare soaks by cycles, not by ms totals (GUIDE's 22-min soak said 94 ms).

## Open proposals

- Replace the blocking `ended_within(1 s)` on the UI thread with a timer or a non-blocking check that pumps messages.
- Poll the old tray's exit at 250 ms, or wait on a signal, instead of 100 ms `CreateMutexW` polling.
- Update `ARCHITECTURE.md` "Threads and waking up" to describe the restart wait and retry timer.
- Plugins: treat stable attention as settled, keeping the ETag, or bound native rechecks for unsettled sources.
  Reuse the previous snapshot in `execute`. Stop the action loop after a TimedOut. Start CLI children below normal
  priority. Add bench rows for a plugin 304 poll and for an unsettled poll.
- Sign-in wizard (left as notes): nudge the dialog by message instead of the 150 ms timer, read only `token_env` on
  open, document the helper poll in `ARCHITECTURE.md`; add a bench row with the wizard open. Exe headroom is now
  90,726 bytes under 1.90 MiB; wire a size breakdown before the next feature.

## Destinations UI #10 (static review, 2026-12-06, ce04ed2..6a16430)

- `Config::destination_list()` (destination.rs:496 -> `DestinationSettings::list`, :300) allocates one Vec of
  DestinationInfo (id, name, 4 TypeInfo with optional folder String) per call; `MAX_DESTINATIONS` = 100
  (page/destinations.rs:9). Called from window.rs `page_of` (568/580/609, inside `fitted`, so up to 2x per render) only
  for Repo/Add/Settings pages, and from click handlers (window.rs 1160/1179/1215, `Win::destination` 147). Never on the
  tray-only idle path, timer or poll.
- Folder picker (src/win/folder_pick.rs) is the only ole32/COM user: `LoadLibraryExW` per click, drop order
  Dialog Release -> CoUninitialize -> FreeLibrary. Shell DLLs/threads the IFileDialog loads may stay after it; no bench
  row measures post-picker handles/threads (hypothesis, unmeasured).
- Destination dialog `WH_GETMESSAGE` hook is thread-local and installed only for the modal (destination_dialog.rs run).
- `SaveIntent::SaveOnly` skips `fresh_lane_ids` and the re-check loop; `edit_destinations` returns early when
  before == after (no save queued). Poll path unchanged. New painting uses cached fonts and the stock DC_BRUSH.
- No `target\release` exe existed in this worktree at review time; size headroom is unknown.

## Destination workflow #10 (static review, 2026-12-06, HEAD b66371f plus working tree)

- Copilot-only cost (inspection): `VerifyReport.copies` (engine.rs:1756) and `CopyReport`s (root.rs `sync_copies`) exist
  only for destinations that `delivers`, so `Board.copies` stays empty and `copy_lanes` returns at once. `Done.copy_records`
  (app.rs ~888) still runs per Skills lane: `ids()` Vec, then for claude/codex `last_check_at/kept_at/facts_at`
  (in-memory `records_of` -> `parked` map, no I/O) and `delivers`; all filtered out. No file I/O, timer or thread added.
- With another destination: `copy_lanes` calls `destination_list()` per Skills lane per `source_views`, and
  `grouped_rows` calls `copy_witness` (another `destination_list()` + format) per destination: O(D^2) lists per lane.
  `source_views` runs about 3 times per Done (health x2 via tooltip, plus health before/after). `Board.copies` slots are
  never dropped when a destination is removed or switched off.
- No target\release exe existed in this worktree; about 440 production lines added (estimate 4-9 KB).
- Fix pass (same day): `other_destinations` (board.rs:195) is a borrowed iterator, no Vec; `copy_witness` now looks up
  the custom destination directly (no `destination_list`), so views are O(D) per lane; `retain_destinations`
  (board.rs:1422, called from app.rs ~1585 on settings change) drops removed destinations' boards. `copy_records`
  still does 3 in-memory lookups per (Skills lane, other destination) before filtering; no I/O.

## Destination settings problems #10 (static review, 2026-12-06, commit 179953b in worktree windows-destination-settings-problems)

- `engine::destination_list` (roots.rs:338 -> `judge`, :281) reads and parses Copilot's `state.json` (`State::load_sources_with`,
  not the engine cache) plus one stamp and one state load for EACH other destination id (Claude, Codex always, customs).
  `check_destination_change` (:365) runs `judge` twice per destination save.
- Triggered via `App.destinations_wanted` (app.rs ~1843, excluded for Poll/ScheduledUpdate/InstallOnQuit/Flush): at App::new
  (first job), every `request_settings_reload` - which `window::open` calls (window.rs:403), so EVERY window open, not only
  Settings - every config save, a settings load that changed cfg, and each navigation to Settings/Destination (window.rs:765).
  An unchanged poll does not list. A save that rides on a poll queues a follow-up Plan.
- Fix 75c4b2c: `request_settings_reload` no longer sets `destinations_wanted`, so opening the window lists nothing unless the
  reload changed cfg (or moved). Still re-listed on each Settings/Destination navigation (window.rs:765) and `judge` still
  parses Copilot's state.json from disk (roots.rs:284), separate from the engine cache. `App::destination_list` clones the
  cached list per snapshot (window update only).
- Bench regression (2026-12-07): listing at App::new AND again after the first settings load (default cfg != loaded) put
  two `judge` runs on the start path: job-startup median 7.5 -> 15.9 ms (budget 10), sign-in read 573 -> 5,002 bytes.
  Fixed: `destinations_wanted` starts false and a reload re-lists only when `App.destinations` is Some (a list exists).

## Destinations finish #10 (review of f94ccee..915d635, 2026-12-07)

- Listing triggers now (inspection; tests `starting_up_lists_no_destinations_until_settings_asks_for_them` and
  `a_reload_lists_the_destinations_again_only_when_it_changed_the_settings_they_were_listed_for` passed): `window.rs go()`
  for Settings/Destination pages (each visit), every config save (app.rs:1605) and failed save (:2124), and a reload that
  changed cfg or moved while `App.destinations` is Some (:1618). `destinations` is never reset, so after the first
  Settings visit that rule holds for the whole tray session. Poll/ScheduledUpdate/InstallOnQuit/Flush never list
  (:1865); a wanted listing after one queues a single Plan (:2180). A non-portable unchanged poll loads no settings
  (app.rs:705-710), so it cannot re-arm.
- Bench unchanged-poll gate with -UseToken allows <=4 read ops and <=100 bytes for the sign-in answer
  (bench.ps1:442-445); "3 reads / 41 bytes" is that answer, not a listing.
- Folder picker helper (src/win/folder_pick.rs, proc.rs Helper): `shell::run` short-circuits on the flag before anything
  else. `Helper{process, output, _job}` are all `Owned`; `finish(self)` consumes it; start errors drop locals; `create`
  closes hThread and deletes the attribute list on every path; every inheriting `create` uses a handle list. The wait is
  `shell::pump` (MsgWaitForMultipleObjectsEx INFINITE); a signalled handle is marked exited and leaves the wait set; only
  WAIT_FAILED sleeps 10 ms. `finish` blocks the UI thread up to 2 s only when the pump returned before the helper ended
  (Quit). Test `an_ended_picker_is_no_longer_waited_on` passed.
- e2e destinations, two runs (15:19 and 15:32): picker open 1 context switch in 3 s, 150-157k cycles; "nothing new
  loaded" into the tray. App that used the picker, 40 s after the window closed: 393-396 handles, 6 threads, 4.0-4.2 MB
  private, 0.5 MB working set; next 30 s: 9-10 switches, 2.7-2.8M cycles, 0 I/O, 334-340 faults, and threads 6 -> 5 in
  that window (both runs). App that never used it: 396 handles, 6 threads, 4.1-4.3 MB, 1.8-1.9 MB working set; 8-10
  switches, 0.64-0.72M cycles, 1-2 faults. 0.5 MB + ~340 x 4 KiB ~= 1.9 MB: probably the same one-off re-fault of trimmed
  pages at a different time, here with a thread ending (hypothesis; no second idle window measured).
- Not measured anywhere: "Choose folder..." to picker shown (`Wait-FolderPicker` polls every 150 ms and logs no time);
  Quit with the picker open (e2e allows 10 s); Settings problem lines arriving (the bench window opens a repository
  page, not Settings).
- No bench-*.md in this worktree's bench\out; the coordinator's bench numbers were taken elsewhere.
- Measured later the same day (coordinator, e2e `destinations` 129/0): the picker showed 242, 229 and 230 ms after Enter
  on Choose folder… (the helper start included); 1.5 s after the third picker closed the tray had 0 more handles,
  threads or private MB (limit now 3 threads, waited on instead of fixed sleeps). Bench `bench-20261207-162256.md`:
  every row within budget, exe 2,095,616 bytes, startup job 7.40 ms, window painted 30.5 ms, poll 0/0 reads/writes.
