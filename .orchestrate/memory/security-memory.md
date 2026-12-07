# Security memory

## Map

- [Contributor rules](../../AGENTS.md): protected data, credentials, registry keys and file-safety invariants.
- [Reconciliation](../../ARCHITECTURE.md#deciding-the-reconcile-table) and [file changes](../../ARCHITECTURE.md#changing-the-skills-folder).
- [Private repositories](../../docs/GUIDE.md#private-repositories): authentication behavior.

## Commands

- `git --no-pager diff -- <assigned-paths>` for the assigned trust-boundary changes.
- `scripts\dev.ps1 test -Quick -Filter TEXT` for relevant existing safety tests.
- No external scanner is configured in the profile; do not install one during a feature run.

## Learned

- Tray relaunch after an app update (reviewed 2026-11-20, uncommitted tree): `replacement::verified_tray` holds
  `tiny-skill-sync.exe` through `win::install::open(path, false)` (GENERIC_READ, `FILE_SHARE_READ` only, no link, one
  hard link) and every ancestor folder through `Directory::pin` (`FILE_SHARE_READ | FILE_SHARE_WRITE`, never DELETE).
  `win::proc::start` passes the absolute path as `lpApplicationName` (no path search), no handle inheritance, `None`
  environment (inherits), no current-folder override. `cloud()` accepts Cloud Files reparse tags, so a placeholder
  is accepted by `plain()`.
- Debug seam: `TEST_RESTART`, `CMD_TEST_RESTART*` and the `on_command` arm are all `#[cfg(debug_assertions)]`; the
  release profile and the `size-*` profiles do not turn debug assertions on, `.cargo\config.toml` only sets crt-static,
  and `release.yml` builds with `scripts\build.ps1` (`cargo build --release --bins`). A UTF-8/UTF-16 byte search of
  `target\release\*.exe` for "Debug test" and "TEST_RESTART" finds nothing.
- `--restarted` and `--restarted-open` give a caller no privilege: they wait at most 120 s for the single-instance
  mutex, set a status line, and reopen the window (a caller can already post `CMD_SETTINGS`).
- PowerShell 5.1 has no `[Text.Encoding]::Latin1`; use `GetEncoding(28591)` for byte searches.
- Copilot plugins (issue #7 F, reviewed 2026-11-20, uncommitted tree on 893cebe), `src\win\copilot.rs`:
  - `launch` → `proc::capture`: job via `PROC_THREAD_ATTRIBUTE_JOB_LIST` with KILL_ON_JOB_CLOSE, a 3-handle
    inherit list, 64 KiB per stream, and 30/180/60 s timeouts with cancel.
  - `proc::create` passes `lpCurrentDirectory = null`, so the Copilot child inherits the caller's current folder.
  - Its environment is inherited plus `NO_COLOR=1`. The app sets no token environment variable (`src` has no
    `set_var`).
  - `find_exe` order: `TSS_COPILOT_CLI` (an absolute `.exe`, no fallback), then
    `%LOCALAPPDATA%\GitHubCopilotCLI\copilot.exe`, then absolute PATH entries that pass `check_root` and do not
    name the current folder.
  - `isolated` runs only when a `TSS_HOME`/`TSS_SKILLS_DIR`/`TSS_TEST_ROOT`/`TSS_AGENTS_DIR`/`TSS_INSTRUCTIONS_DIR`
    variable is set. It compares names only against the environment's `USERPROFILE\.copilot` and
    `LOCALAPPDATA\copilot`.
  - It misses UNC admin shares, 8.3 names, junctions and a redirected `USERPROFILE`. The e2e `Assert-LiveCopilotEnv`
    adds an inside-scenario check and a reparse-point check.
  - `first_error` masks only `ghp_`/`gho_`/`ghu_`/`ghs_`/`ghr_`/`github_pat_` lines. state.json stores no error text,
    but stores self-declared publisher and version strings with no length bound.
- Plugin names: `normal_name` is `[a-z0-9]` runs joined by single `-`, at most 64 bytes.
  - `change()` re-checks both halves of `name@market`.
  - `add_market` requires a `RepoSpec` round trip and `check_branch`, and refuses `#` and `HEAD`.
  - `proc::command_line` refuses `"`. Branches may still contain `& | < > % ! ( ) ; $` and the backtick.
- Origin proof `NativeMarket::confirms` requires all of: a non-default market, the exact name, a listing that
  shows `GitHub: repo`, and settings.json `extraKnownMarketplaces.<name>.source` {github, repo, `ref` == branch}.
  Unknown origin fields are ignored.
- Plugin preview: `printable` escapes control and bidi characters but not zero-width/format characters. The
  publisher shown is self-declared: `author.name`, else the marketplace `owner.name`.
- Plugin tests use `FakePluginManager` (`World::plugin_engine`, the cli `TestHost`). `scripts\test.ps1` sets
  `TSS_TEST_ROOT`, so a real-manager launch in tests is refused unless COPILOT_HOME and COPILOT_CACHE_HOME are set.

- Issue #8 lanes (reviewed 2026-11-21, uncommitted tree; static only):
  - One branch-root listing per source (`engine\root.rs`). Truncation and a missing folder fail the source before any lane runs.
  - `tree::lane_discovery` treats filtered/bundled items as `protected` and colliding/rejected items as `rejected`; both are evidence.
  - Skills match those names with `reconcile::listed_as` (fold or `same_win_name`); leaves use `same_win_name`.
  - Type-off lanes are absent from `cfg.repos()` but listed in `known_lanes`, so they are never orphans.
  - Plugin capabilities = manifest keys + convention files (`catalog::HOOK/MCP/LSP_PATHS`) + default
    agents/skills/commands folders (`inventory.rs` ~452). `catalog::Capabilities` is now read only by tests.
  - Manifests: `root::check_budget` (size total + count <= MAX_SKILL_FILES) before downloads, and
    `read_manifests` checks cancel + budget per file; the preview uses `DEFAULT_MAX_DOWNLOAD`.
  - A bare source with plugins resolves the default branch and lists it by name. A poll is a conditional request at HEAD.
  - `state.json` format 3 (`needs_format_3`: `lane_polls` or plugin roots). `lane_polls` is scheduling only:
    filtered by `matches(lane)` and `!has_source_id`, pruned at load and sync, and never read for ownership.
  - Lane IDs are derived from config only; `fresh_lane_ids` renames a lane that is turned on when its ID has foreign records.
  - `seen::update` re-reads the file before merging and never overwrites a newer version. The file is display-only.
  - File lanes cache confirmation in `RootListing::confirmed` (repo/branch/path/pin/tree ID), set only after success.
  - `settings_write_lock_within`: CREATE_NEW + OPEN_REPARSE_POINT + delete-on-close; retry only waits.

- App-update token fallback (reviewed 2026-11-22, uncommitted tree):
  - `release::metadata_at` always sends anonymously first. It calls `TokenProvider::token()` only when
    `response_error(..).limited` holds (429, or 403 with remaining 0, retry-after, or reset without remaining) and
    more than `TOKEN_LOOKUP_BUDGET` (GH_TIMEOUT + 2 s) remains. It retries the same `MetadataUrl` once. Any retry
    failure returns the original anonymous `ReleaseError`.
  - `MetadataUrl` and `DownloadUrl` have private fields, so only `release` builds them.
    `ReleaseRequest::Download` carries no bearer.
  - `release_hash::request_headers` refuses a bearer unless the request is secure, the host is `api.github.com`,
    the port is 443 and the token is non-empty `is_ascii_graphic`. It builds the UTF-16 header at exact capacity and
    wipes it after a synchronous `WinHttpSendRequest` (`WinHttpOpen` flags 0).
  - The release transport sets NO_PROXY, DISABLE_REDIRECTS|AUTHENTICATION|COOKIES, AUTOLOGON HIGH, a null client
    cert and no global pooling, and never captures error bodies. `http_error` maps every error to fixed text.
  - `Updates::system()` hard-codes `Official::new(SystemTokens)`, not the host's `tokens()`.
  - `TSS_NO_APP_UPDATES` stops `Updates::run` before any network. test.ps1, the common.ps1 sandbox and e2e set it.
  - The skill engine was already anonymous-first with a token retry (`engine.rs` `request_tree`). The skill
    `http.rs` checks only CR/LF in a token and allows https or loopback.
  - Token copies that were never wiped (pre-existing): `cred::decode_blob` intermediates, the `proc::read_some`
    buffer and stdout Vec, and WinHTTP's internal copy of the header.

- GitHub sign-in wizard (reviewed 2026-12-03, uncommitted tree on 37962b9; static only):
  - `signin::looks_like_token`: at most 512 ASCII-graphic characters; ghp_/gho_/ghu_/github_pat_ plus a suffix, or
    40 hex; ghs_ refused. `engine\probe.rs` checks the shape, then GET /user (`valid_login`), then `default_branch`.
    Only NotFound means "cannot read"; 401 and every non-rate-limit 403 are `Rejected`.
  - `proc::signin_env` (login and `credential fill` only) drops GIT_ASKPASS, SSH_ASKPASS, GIT_DIR, GH_DEBUG,
    GIT_TRACE*, GCM_TRACE* and GIT_CONFIG_*, plus GH_TOKEN and GITHUB_TOKEN for `gh auth login`.
    `gh_token_at` (detection, the probe and the old fallback) inherits the full environment plus GH_ENV.
  - `proc::resolve_tools` honours TSS_GH_EXE/TSS_GIT_EXE only with a non-empty TSS_HOME: absolute, an existing
    file, no fallback. `candidates` order (pre-existing): the exe's folder, the Windows folders, absolute PATH.
  - `cred::target()` switches to `tiny-skill-sync-test:github-token-<tag>` under TSS_HOME, TSS_TEST_ROOT or
    cfg(test). TSS_NO_SAVED_TOKEN blocks `read_token`/`has_token`/`delete_token_if_matches`, not
    `write_token`/`delete_token`.
  - Wizard removal (`github_auth_wizard.rs` `removal_decision`) comes only from the GhAccount primary click. It
    re-probes the saved token and compares before deleting. Router `commit` drops work after cancel or close.
  - `github_url`: https only, authority exactly github.com[:443], no userinfo, backslash or control characters.
  - Harness: `signin-fixture-tool.rs gh-readonly` forwards only `auth token --hostname github.com`; `git-disabled`
    refuses everything. The e2e sign-in proxy never forwards and logs only flags. `Invoke-InSandbox`
    (`dev.ps1 run`) sets no TSS_GH_EXE/TSS_GIT_EXE, so the real gh, Git and GCM can start there.

- Destination UI (#10, reviewed 2026-12-06 at agents/windows-destination-workflow-implementation, diff ce04ed2..HEAD):
  - `win::folder_pick` (in-process then; since 915d635 the same COM code runs only in the helper, see below):
    `LoadLibraryExW(ole32, LOAD_LIBRARY_SEARCH_SYSTEM32)`; drop order Item→Dialog Release→CoUninitialize→FreeLibrary.
    Returns a PathBuf only; nothing is opened or written. Cargo.toml has `panic = "abort"`.
  - `destination_dialog::run`: thread-scoped WH_GETMESSAGE hook (null hmod, current thread id), unhooked on every
    path after install; Enter on the modal or its children becomes OK.
  - Save path: `Form::apply` → `Config::set_custom_folder` (validate → `check_folder` → `source::check_root`) via
    `App::edit_destinations` (SaveIntent::SaveOnly). Overlap/real-profile checks happen only at use (`custom_root`).
  - `pathsafe::check_component` allows bidi/format characters. By f94ccee both the page and the modal
    (`destination_form.rs` ~346) show folders through `printable`, which does not escape zero-width/format characters.
  - Tray Quit while a modal is open (915d635): the `CMD_QUIT if !ask.is_null()` arm calls
    `destination_dialog::defer_quit` (sets `quit_tray`) and posts IDCANCEL; `cancel` calls `folder_pick::close_active`.
    The quit is posted again once the modal closes; when deferral fails it re-posts CMD_QUIT.

- Folder picker helper (#10, reviewed 2026-12-07, diff f94ccee..915d635):
  - `shell::run` calls `folder_pick::helper(args)` first, before `Paths::home_dir`, the mutex, settings, token or
    registry. The flag must equal `--choose-folder` exactly (case variants fall to `start_of` → message box, exit 2);
    `parse` takes exactly [owner usize, title]. `IsWindow(owner) == 0` → exit 1. Exit codes: 0 chosen, 1 cancel,
    2 message, 3 unwritten. Every exit-2 text is a fixed `&'static str`.
  - `proc::Helper::start`: `current_exe()` as `lpApplicationName`, no hold/verification (unlike relaunch), inherited
    environment and current folder, default DLL search (no `SetDefaultDllDirectories` anywhere). Arguments: the flag,
    the HWND in decimal and a fixed title from `folder_action` (no user text); `command_line` refuses `"`.
  - Handles: a handle list with only the pipe write end (nulls filtered); stdin/stderr null; read end not
    inheritable; write end dropped after CreateProcess; the helper clears inherit on its stdout first. Every other
    non-test CreateProcess uses an explicit list or inherit 0, so the write end cannot leak to another child.
  - Job: `kill_on_close_job(SILENT_BREAKAWAY_OK)` assigned through JOB_LIST at creation. Pipe 64 KiB, PIPE_NOWAIT
    both ends; `finish` terminates a running helper with exit 1 (reads as Cancel), waits 2 s, drains ≤ 64 KiB and
    fails closed on one more byte (`drain_nowait` peek) → STOPPED.
  - `outcome`: odd byte count → empty; 0 needs non-empty, no NUL, `is_absolute()` (UNC, `\\?\`, `\\.\` pass here);
    2 needs non-empty and is shown raw via `wrap_report` (no `printable`, no length cap); anything else → STOPPED.
  - A chosen path only sets `form.folders[row]` (generation-checked `Pick`). Save: `to_str` → `set_custom_folder`
    (`check_folder` trims, `check_root` Disk/UNC only) → worker `check_destination_change` (refuses a new problem);
    at use `judge` overlap/alias and `check_isolated` (.copilot/.claude/.agents refused under isolation).
  - Windows' own picker keeps HKCU ComDlg32 LastVisitedPidlMRU/CIDSizeMRU keyed by exe name, shared by test copies and
    an installed app. e2e `destinations` only ever cancels the picker, checks the folder MRU is unchanged (hashes
    only) and merely notes a CIDSizeMRU change; it takes no screenshot of the picker.
  - Harness: `New-LiveStartInfo` and `Invoke-InSandbox` set TSS_CLAUDE_SKILLS_DIR/TSS_CODEX_SKILLS_DIR under the
    root; only `places` (`Get-E2eAppEnv`) removes them, with USERPROFILE/LOCALAPPDATA redirected and checked first.
  - Fixed later the same day (coordinator): a code-2 message longer than 512 UTF-16 units reads as STOPPED
    (`MAX_MESSAGE`), and the pop-up shows every notice through `printable` before `wrap_report`. `printable` escapes
    controls, U+2028/2029 and the bidi marks, embeddings and isolates (pathsafe.rs `needs_escape`), not zero-width
    characters (U+200B-U+200D, U+FEFF) or a soft hyphen.

- Per-copy actions (#10, reviewed 2026-12-06, uncommitted tree on b66371f; static + tests):
  - `app::CopyRef { dest, witness }`; `still_same` passes Copilot only with no witness, else needs
    `witness == board::copy_witness(cfg, lane, dest)` = "lane\ndest\nSkills folder setting" (built-ins: empty folder).
    After the fix pass it also requires `cfg.delivers(lane, dest, Skills)`. Grouped Open folder and Copy path
    resolve the root through `shell::destination_root` (current settings, read-only) and `skill_dir`'s plain-name check.
  - e7e3935 (agents/instructions copies): the witness and `board::lane_delivers` use the lane's own kind. The engine
    `resolve_at` refuses a destination the source no longer sends to. File diff, preview and resolve run in
    `s.within(dest)`; `lane_files` takes the root from `s.roots.path_of(&s.dest, kind)`, and
    `FileReview.dest`/`binding` must match before an Overwrite. `swap_slot` does not swap `s.roots`, so a file path
    built from `s.roots.path(kind)` alone would be Copilot's (root.rs:326 and :567 are checks only).
  - `grouped_rows` gives an unknown destination an empty witness, so it fails closed.
  - Queue dedup uses full `Job` equality, so jobs for two copies are never merged.
  - DeleteGone: `engine\root.rs` ~394 confirms Copilot only when `confirm_destination` is None or COPILOT. ~452
    confirms another copy only when it is `Some(dest)`. `sync_copies` iterates only `extra_destinations` (delivered).
  - Overwrite refuses a `skill_review` from another dest (`apply::STALE_REVIEW`). `within(changing)` refuses a
    moved slot. resolve/diff/preview `_at` run `pathsafe::check_component(skill)`.
  - Grouped rows: `row_commands` offers only CopyLink/OnGitHub. `skill()` sends other parts to `grouped_skill`
    (Compare and Action on `copy_target`). `still_offers` matches the copy by its full CopyRef.

- Settings saves (seen 2026-12-06 in the settings-problems worktree, 179953b):
  - One order carries every queued `ConfigSave`, run in order. The local save is `save_if_unchanged`, which compares
    the file with the save's `before`, so a save that follows a refused one fails. A portable save goes through
    `portable::save_changes(before, after)`.
  - `App::finish` reverts a failed save only when `cfg == save.requested`. Edits are therefore made one save at a time:
    every Shell edit path (`settings_edit_quiet`, `edit_config`, `edit_app_update`) refuses while
    `Shell.saving_settings` is set. That flag is cleared when an order carrying saves is answered. After 75c4b2c,
    `App::check_destination_edit` also refuses while `config_saves` is queued or `saves_sent` is set.
    `drop_from_config` queues a save after `finish`, with the current settings as `before`.
  - `engine::roots::judge` reads state files only. At use, Copilot is placed first, then used destinations in
    settings order; a clash blocks the later one. `check_destination_change` judges the edited destination last.

## Baselines

- 2026-11-20 relaunch review: `cargo test --lib only_a_tray_proven` and `cargo test --lib restarted` pass (debug);
  `cargo build --release --bins` was up to date. No scanner is in the profile; none was run. The e2e, soak and
  `relaunch-smoke.ps1` were not run by security. Source inspection is not scanner coverage.
- 2026-11-20 plugins review (issue #7 F): each of these exited 0.
  - `scripts\dev.ps1 test -Quick -Filter plugin`: lib 23, app 1, cli 4, engine_plugins 16 passed.
  - `-Filter isolat`: 4 passed.
  - `-Filter proc`: 12 passed, including the grandchild kill test.
  - The `win::copilot` lookup and `first_error` tests match neither filter (use `-Filter copilot`).
  - No live e2e, real Copilot CLI run or advisory scan.
- 2026-11-22 token fallback review: `scripts\dev.ps1 test -Quick -Filter release_hash` passed 2 lib tests (exit 0).
  The `release::tests` retry tests were inspected but not run by security.
- 2026-12-03 sign-in wizard review: static only; no check, test or scanner was run because a timing measurement
  was in progress. Cargo.toml and Cargo.lock were unchanged.
- 2026-12-06 destination UI review: `scripts\dev.ps1 test -Quick -Filter folder_pick` passed 2 lib tests (exit 0).
  Cargo.toml and Cargo.lock were unchanged. No picker, e2e or scanner was run.

- 2026-12-06 per-copy actions review: `scripts\dev.ps1 test -Quick -Filter copy` (lib 14, app 3 + others) and
  `-Filter settled_in_codex` (app 1) exited 0. No app, e2e, bench, clean or scanner was run.
- 2026-12-07 picker helper review (915d635): each exited 0. `-Filter folder_pick`: lib 5 + cli 1 passed;
  `-Filter folder_picker`: lib 1 + cli 1; `-Filter 'win::proc::tests'`: 20 passed. No `Helper` unit test exists;
  `drain_nowait`'s limit is covered by `capturing_drains_both_streams_even_after_each_limit`. The helper ran only inside
  the cli test; no hand-started app or helper, e2e, clippy, full gate or scanner. Cargo.toml/Cargo.lock unchanged.

## Open proposals

None.
