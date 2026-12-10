# Contributing

How to build, test and measure tiny-skill-sync. Read [ARCHITECTURE.md](ARCHITECTURE.md) first for how it works, and
[AGENTS.md](AGENTS.md) for the rules every change follows.

## What you need

- Windows 10 or 11, x64.
- Rust, stable, MSVC toolchain (`rustup`, `stable-x86_64-pc-windows-msvc`), 1.85 or newer. The code is edition 2024.
- The MSVC linker: Visual Studio Build Tools with the "Desktop development with C++" workload.
- Optional: the GitHub CLI (`gh`), to try private repositories without saving a token.

The scripts run in Windows PowerShell 5.1 and in PowerShell 7. If your execution policy blocks them, run them as
`powershell -NoProfile -ExecutionPolicy Bypass -File scripts\dev.ps1 ...`. The scripts add `%USERPROFILE%\.cargo\bin`
to the `PATH` when `cargo` is not found.

## The scripts

Start with `scripts\dev.ps1`; it runs the others.

| Command | What it does |
| --- | --- |
| `scripts\dev.ps1` or `scripts\dev.ps1 run` | Build (debug) and start the tray app on the sandbox, with the real GitHub CLI and Git blocked. Options: `-Release`, `-Fresh` (delete the sandbox first), `-Quit`. |
| `scripts\dev.ps1 build` | Build both exes (release) and print their sizes. `-DebugBuild` for a debug build. |
| `scripts\dev.ps1 test` | Formatting, clippy and every test. `-Quick` (tests only), `-Filter TEXT`, `-Root FOLDER` (see below). |
| `scripts\dev.ps1 tss ARGS` | Run `tss` on the sandbox, for example `scripts\dev.ps1 tss check --dry-run`. |
| `scripts\dev.ps1 dry-run [-Repo OWNER/NAME]` | Show what would change for the sandbox sources or one repository in throwaway folders. `-UseToken` uses an existing GitHub CLI sign-in. |
| `scripts\dev.ps1 bench` | Measure the release app against its budgets (see [Measuring](#measuring)). `-UseToken` fetches with your GitHub CLI sign-in (through the read-only stand-in) instead of the anonymous 60 requests an hour. |
| `scripts\dev.ps1 e2e` | Run the real exes against GitHub test repositories or a local sign-in fixture (see [Live end-to-end runs](#live-end-to-end-runs)). `-Only NAME,NAME`, `-Keep`, `-SkipBuild`. |
| `scripts\dev.ps1 soak` | Leave the release app running for 75 minutes against a repository that changes every 10 minutes, and sample its memory, handles, threads, CPU and file I/O. `-Minutes`, `-Every`, `-ChangeEveryMinutes`, `-Keep`. |
| `scripts\dev.ps1 demo` | Make `docs\demo.gif` from the real app and disposable public fixture data. `-Python PATH`, `-SkipBuild`, `-UseToken`. See [Remaking the README demo](#remaking-the-readme-demo). |
| `scripts\dev.ps1 clean` | Close sandbox and leftover live copies. Remove sandbox and test leftovers, test startup keys (`HKCU\Software\tiny-skill-sync-test`) and test credentials (`tiny-skill-sync-test:*`). Keeps `target\`. Never run it while another worktree or live run is active. |
| `scripts\dev.ps1 logo` | Write the files in `assets\` again from `src\logo.rs`: `logo.svg`, `logo-16.png` to `logo-256.png`, `favicon.ico` and `tiny-skill-sync.ico` (the exes' icon). Run it after changing the logo, look at the files, and commit them with the change; a test fails while they differ from what the code draws. |

The **sandbox** is `.tss-test\` in the repository (ignored by git): its own settings (`.tss-test\home`), skills
folder (`.tss-test\skills`), agents folder (`.tss-test\agents`) and instructions folder (`.tss-test\instructions`),
set through `TSS_HOME`, `TSS_SKILLS_DIR`, `TSS_AGENTS_DIR` and `TSS_INSTRUCTIONS_DIR`. The Claude Code and Codex
destinations get `.tss-test\claude-skills` and `.tss-test\codex-skills` through `TSS_CLAUDE_SKILLS_DIR` and
`TSS_CODEX_SKILLS_DIR`; an isolated copy without them refuses to deliver there rather than use the real profile. The
live scripts set all six too. A sandbox copy of the tray runs beside a
real one, with its own icon. Its Start with Windows entry is kept under `HKCU\Software\tiny-skill-sync-test`, which
Windows never reads, so turning it on there starts nothing at sign-in. The sandbox also uses its own Windows
Credential Manager target. By default, `TSS_GH_EXE` and `TSS_GIT_EXE` point at a missing executable, blocking the
real GitHub CLI and Git. An authenticated dry run uses the read-only stand-in described below instead.
`scripts\dev.ps1 tss token set` and `token clear` are still refused.

Two small public and private fixture repositories are used for live tries:
`AngelosP/tiny-skill-sync-fixtures-public` and `AngelosP/tiny-skill-sync-fixtures-private` (the private one needs a
token with access to it).

## Before a change is done

```powershell
scripts\dev.ps1 test
```

This runs `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` and `cargo test --no-fail-fast`. All three
must pass. The latest full run reported 1,210 passed, 0 failed, 1 ignored.

If the change can affect speed, memory or disk use (startup, verification, the poll, the tray, the window),
also run `scripts\dev.ps1 bench` and check that every row is still within budget.

## Tests

**Every test works in its own throwaway folder** under `%TEMP%` (named `tss-<area>-...`). No test reads or writes the
real skills folder, the real settings or the saved GitHub token. A failing test can leave its folder behind;
`scripts\dev.ps1 clean` removes those. The Start with Windows tests (`win::autorun`, `tests\cli.rs`) write only keys of
their own under `HKCU\Software\tiny-skill-sync-test`, which Windows never reads, and delete them when they end; the code
refuses to write Windows' own keys from a test.

| Where | What |
| --- | --- |
| `src\*.rs` (`#[cfg(test)]`) | Unit tests next to the code. The modules that make decisions (`reconcile`, `tree`, `scheduler`, `board`, `app`, `interval`, `pathsafe`, `autostart`) are pure, so every rule is tested without a disk or a network; so are the comparison behind **Show changes** (`diff`) and the window's pages (`win::ui::page`). `apply` and `win::fs` are tested on the real file system, `win::autorun` on the real registry. |
| `tests\engine_sync.rs`, `engine_failures.rs`, `engine_lifecycle.rs` | The engine end to end, on the real file system, with a fake GitHub (`tests\common\mod.rs`: `FakeRemote`, `World`). Failures, crashes in every step of a change, restarts. |
| `tests\engine_sources.rs`, `source_preview.rs`, `src\apply\leaf\tests.rs` | Typed discovery and read-only previews, independent file destinations, and per-file transactions on disposable roots. |
| `tests\downtime.rs` | Edits made while the app was stopped, and drives that cannot vouch for a file. The evidence for [How edits are found](docs/GUIDE.md#how-edits-are-found). |
| `tests\http.rs` | The real WinHTTP client against a local test server: redirects, timeouts, limits, cancel. |
| `tests\cli.rs`, `tests\app.rs` | The command line and the tray's logic, with a real engine and a fake GitHub. |

**Another drive.** `scripts\dev.ps1 test -Root FOLDER` sets `TSS_TEST_ROOT`, so the file-system tests make their folders
there: another drive, a ReFS or Dev Drive volume, or a network share. Run it when you change file-system code. A run on
an SMB share once found a bug the local NTFS runs could not. Without `-Root`, the runner sets `TSS_TEST_ROOT` to
`%TEMP%`; this makes engine tests fail closed if they do not inject disposable Agents and Instructions roots. The
`TSS_NO_SAVED_TOKEN` and `TSS_NO_APP_UPDATES` flags do not isolate file-system paths. The scripts use the long name of
`%TEMP%` and of `-Root` (`Get-LongPath` in `scripts\common.ps1`): GitHub's runners spell `%TEMP%` with an 8.3 short name
(`C:\Users\RUNNER~1\...`), and the app refuses such an alias for an Agents or Instructions folder. To try that case here,
pass `-Root` a short name, for example the one `cmd /c for %I in ("FOLDER") do @echo %~sI` prints.

**Live GitHub.** The regular tests never talk to GitHub. To try the real client, use `scripts\dev.ps1 dry-run`
for the sandbox sources, or add `-Repo OWNER/NAME` to preview one repository in throwaway folders. Without
`-UseToken`, the usual sandbox rules apply. With `-UseToken`, you must already be signed in to the GitHub CLI.
The app reads that sign-in through a [read-only stand-in](#sign-in-isolation), without reading or saving a token
of its own or starting Git. With `-Repo`, it sends the token for that repository. Without `-Repo`, the sandbox's
sources send it when needed or when set to send a token. Missing tools or no sign-in stop the run with an error.

To install into the sandbox instead, use `scripts\dev.ps1 tss add ...` then `scripts\dev.ps1 tss check`. For window
and tray checks, see [Live end-to-end runs](#live-end-to-end-runs).

Owner-run live check: in one PowerShell session set `$env:TSS_LIVE_RELEASE_BEARER = (gh auth token)`, run `cargo test --lib live_metadata_bearer_reaches_github -- --ignored`, then `Remove-Item Env:TSS_LIVE_RELEASE_BEARER`. Never echo the variable.

**App updater tests.** Keep a throwaway folder for the two executables as well as separate settings and skills
folders. Test release discovery with a fake transport and replacement with inert payloads. Do not start a program
to discover its version or to verify installation: compare both files' bytes and test interruption, file-in-use and
recovery instead. `TSS_NO_APP_UPDATES=1` disables release requests, installation and startup recovery during unrelated live runs;
it is not a feed override. After a release build, `scripts\app-update-smoke.ps1 -Screenshot` exercises both
guarded app buttons and saves and reloads local and portable preferences. `scripts\relaunch-smoke.ps1` builds the
debug exes and tests the restart after an install with real trays on throwaway folders: a debug-only tray command
fakes a verified install (nothing is downloaded or replaced), and the script checks that the old tray quits, the
new one runs from the same folder with the same settings and reopens an open window, a wrong digest starts nothing,
Quit stays quit, a sign-out holds the restart, and a sign-out, Quit or close during the handoff stops the new tray.
It posts or sends Windows' sign-out messages itself; no real sign-out happens. The regular benchmark sets
`TSS_NO_APP_UPDATES=1`, so it does not measure updater startup recovery, a retained update or a slow update transaction.

### Plugin checks and runner

For focused checks, run these from the repository root:

```powershell
scripts\dev.ps1 test -Quick -Filter copilot
scripts\dev.ps1 test -Quick -Filter plugin
scripts\dev.ps1 test -Quick -Filter 'win::proc::tests'
```

A complete plugin check saves the ETag and a separate `needs_attention` flag. Timer 304s start no process, write no
file and keep the last rows and choices. The first timer check per run for a source with saved attention is full if
its rows have not been rebuilt. A blocker or stale choice clears the saved ETag so the next timer check is full.
Explicit checks and plugin choices are always full. Actions reuse the latest Copilot snapshot; Adopt, Approve and
Forget start nothing. A cancel after the runner sees the child exit does not skip verification. Finished commands
get a fresh snapshot, and every verified action is saved before the next one. A timeout stops the remaining actions.
State formats 2 and 3 reject unknown top-level keys; legacy format 1 still ignores them. Plugin approval roots and
lane poll data need format 3, and a lower-format file that contains them is refused.

The app finds `copilot.exe` using `TSS_COPILOT_CLI` (an absolute path to the exe), then
`%LOCALAPPDATA%\GitHubCopilotCLI\copilot.exe`, then absolute entries on `PATH`, excluding the current folder.
An invalid explicit override is an error. Copilot CLI and `gh auth token` start in the folder of their own exe
with `NoDefaultCurrentDirectoryInExePath=1`; Copilot also uses below-normal priority and `NO_COLOR=1`. Under isolation,
Copilot's two folders must be absolute drive paths without a UNC or device prefix or any component containing `~`.
They must not overlap each other or the real homes. The app sets `COPILOT_AUTO_UPDATE=false` for an isolated child
and leaves the user's setting alone otherwise. Unknown fields in a marketplace origin from Copilot's `settings.json`
block it as unproven. Error text masks tokens, URL credentials, Authorization and Bearer values, `token=` and
`password=` values, and likely hex or base64 runs of 40 or more characters. Ordinary URLs and paths stay readable
when they do not look like encoded secrets.

### GitHub sign-in tests

For a quick check, run both commands. The `signin` filter alone misses the sign-in window's library tests.

```powershell
scripts\dev.ps1 test -Quick -Filter signin
scripts\dev.ps1 test -Quick -Filter wizard
```

Check the test count for each filtered run or child re-run, not just its exit status: zero matches can still pass.

`tests\signin_rules.rs` exercises the wizard's events and effects; `tests\app.rs` covers prompts and rechecks.
`tests\engine_failures.rs`, `tests\engine_plugins.rs` and `tests\http.rs` cover the GitHub responses, token probe
and the safety of failed checks. `tests\signin_settings.rs` checks runtime credential isolation. Unit tests sit
next to the code in `src\signin.rs`, `src\app.rs`, `src\config.rs`, `src\github.rs`, `src\win\cred.rs`, `src\win\proc.rs`,
`src\win\signin.rs` and `src\win\signin_run.rs`. UI tests are in `src\win\ui\github_auth_wizard.rs`, `page.rs` and `control.rs`.

Run `scripts\test-signin-fixtures.ps1` to check the fake `gh.exe`, fake `git.exe`, local proxy, child environment
and leak checks without starting the app or using Credential Manager. Use absolute paths in `TSS_GH_EXE` and
`TSS_GIT_EXE`; the resolver honours them only with a nonempty `TSS_HOME`. Unit tests can pass fake tool paths
into discovery directly. A bad explicit path does not fall back to a real tool.

A disposable `TSS_HOME` (or `TSS_TEST_ROOT` for tests without `TSS_HOME`) selects the Credential Manager target
`tiny-skill-sync-test:github-token-<tag>`, with a tag for that folder. Unit tests use a test target even without
those variables. `TSS_NO_SAVED_TOKEN` blocks reads of any saved token and blocks writes and deletes of the real
entry. Direct writes and deletes of test entries are still allowed. Never allow a sign-in test to use a real tool
or credential.

### Live end-to-end runs

`scripts\dev.ps1 e2e` starts the real release exes on throwaway folders, drives the tray and the window the
way a person would, and checks what ends up on disk, what the app says and what it leaves alone.

- **It needs** a release build (it makes one unless you pass `-SkipBuild`). Most scenarios also need the network
  and a signed-in GitHub CLI with access to the two fixture repositories. The harness skips the shared `gh api user`
  preflight if only `portable`, `plugins` or `token-wizard` are selected. The harness can still use the real CLI
  for fixture work, such as pushing fixture branches. The app never starts the real CLI directly in these runs.
- **It changes** only throwaway folders, keys under `HKCU\Software\tiny-skill-sync-test` (which Windows never reads),
  disposable sign-in credentials and branches of the fixture repositories named `e2e-<time>-<scenario>` or
  `soak-<time>`, which it deletes afterwards.
  It refuses to touch any other branch, so `main` is never pushed to. It never uses the real skills folder, settings
  or saved app token, and never writes Windows' own startup keys. The `signin` scenario reads the startup keys before
  and after to prove they haven't changed. A local proxy (`scripts\e2e-proxy.ps1`) injects errors for the `failures`
  scenario. Its `empty-tree` mode answers every listing with an empty tree; `empty-tree:FOLDER` keeps that folder
  and its parents so the source still finds the folder but lists no skills.
- **You will see** one tray icon per running copy of the app (Windows 11 keeps new ones in the overflow flyout), and the
  `ui` scenario opens, moves and photographs windows and the tray menu, keeping its throwaway window in front.
  It also moves the mouse pointer onto the window for a moment, then puts it back; puts text on the clipboard, then
  puts back the text that was there; and opens a skill's folder in File Explorer, then closes it. Leave the mouse and
  keyboard alone while it runs.
- **The result** is in `bench\out\e2e-<time>.txt`: every check, PASS or FAIL, with what was seen, plus a table at the
  end. The `ui` screenshots are in `bench\out\shots-<time>\`. The exit code is 1 if a check failed.

#### Sign-in isolation

- **Offline sign-in checks:** Only `token-wizard` uses a disposable Windows Credential Manager entry. It checks
  that its settings and skills folders are disposable before lifting the guard; every other scenario runs with
  `TSS_NO_SAVED_TOKEN=1`. `token-wizard` and the third, canned part of `private` use fake `gh` and Git, a throwaway
  `GH_CONFIG_DIR` and a local server that forwards nothing to GitHub. They clear inherited GitHub token variables
  and do not pass `--use-token`. They never start the real `gh`, Git or Git Credential Manager.
- **`places`:** Runs the app without `TSS_HOME` or the other folder overrides so the test tool overrides are off.
  It points `USERPROFILE` and `LOCALAPPDATA` into `%TEMP%`, checks the launch settings, and confirms the paths with
  `tss status`. Its `PATH` is just the test copy's `bin` folder. It refuses to start the app if `gh.exe` or `git.exe`
  is in that folder or the Windows folders, and points Copilot CLI at a missing file. The app makes anonymous
  requests, subject to GitHub's 60 requests per hour limit. The bench also uses anonymous requests unless you give it
  `-UseToken`, which supplies the same read-only stand-in as the other scenarios.
- **Other scenarios and `soak`:** The usual settings stay in place, including `--use-token` where already used.
  `New-LiveTokenToolEnv` builds `gh-readonly.exe` and supplies it to the app through
  `TSS_GH_EXE`. It forwards only `auth token --hostname github.com` to the developer's real `gh` and refuses all
  other commands. Git is disabled. PowerShell does not fetch or store the token; the real CLI writes directly to
  the app's private pipe. The signed-out checks in `private` set `TSS_GH_EXE` to a missing file instead.

The `Tss` helper withholds output that contains credential-shaped text instead of logging it. The real GitHub part
of `private` scans for token shapes without fetching the developer's token; the canned part also checks for the exact
fixture token.

#### Scenarios

| Scenario | What it checks |
| --- | --- |
| `install` | First start: what is installed, how the idle app behaves, how fast it quits. |
| `places` | In a throwaway profile, the app installs public skills anonymously beside a skill written by hand, and saves settings in the default location. With `skills_dir` set, the new folder gets its own copies and the old one stays as it is. Removing the setting while the tray runs goes back to the first folder and keeps and shows an edit made there meanwhile. |
| `portable` | `tss portable` exports two companion files without changing `config.json`; two tray copies read those shared sources but keep separate local state and skills folders. Uses the public fixture's existing branch without pushing. |
| `plugins` | Preview, install, update and remove real Copilot CLI plugins on a disposable public branch. Verifies the shared page's plugin rows and explicit approval choice, installed versions with Copilot, and that plain remove keeps plugins; saves preview and row screenshots. |
| `mixed` | On a disposable branch of the public fixture, two isolated profiles share one portable source list with Skills, Agents and Instructions. Exercises CLI preview and checks, the editable tray preview with Keep in sync off, preview/cancel and add, exact paths, separate state/work, root-level agent installation and untouched subfolder copies. |
| `autodetect` | One bare branch holds skills at several depths, an agent, an instructions file, a plugin listed by a branch-root marketplace, a plugin no marketplace lists, a skill bundled in the plugin, `AGENTS.md`, and skills under `tests` and `.github`. The CLI preview lists each item once, skips the filtered folders and the bundled skill, says the unlisted plugin cannot be installed and lists `AGENTS.md` as never synced; it saves and installs nothing. `tss add --yes` without `--approve-plugins` leaves the plugin waiting and starts no Copilot CLI; the check installs exactly the five skills, the agent and the instructions file, byte-equal to upstream. With Copilot CLI found, `tss resolve ... approve PUBLISHER` and a check install the plugin into throwaway Copilot folders. A second profile adds the `kit` folder and gets only the one skill inside it. |
| `changes` | Six kinds of upstream change reach the disk through the tray's **Sync now**. |
| `local-edit` | An edit made while the app runs, then an upstream change to the same skill. |
| `destinations` | One source delivered to Copilot, Claude Code, a custom destination and, for this source only, Codex. Settings lists the four destinations, and the Add custom destination pop-up and a source preview save and copy nothing. An edit to the Codex copy is held while the other copies update; the window names only that copy and its comparison; hovering that skill's row shows icons whose tooltips name the Codex copy (**Open Codex folder**, **Preview Codex copy**, **Copy Codex path**), its row menu lists the same actions, **Copy Codex path** copies the Codex folder, and **Preview Codex copy** shows the Codex copy's own `SKILL.md`; `--destination codex` keeps, hands back and replaces it, with a backup in `.tss-work-codex`. Turning Codex off deletes nothing there. Then every skill Codex still holds, the one kept and handed back included, is listed as off for this source by `tss status` (`alpha (Codex): Installed`, no command) and in the window (a line **Codex: Off for this source**, which hovering the row shows, and the tag **Up to date; Codex is off for this source**), also after the app restarts. An agent edited in the Agents folder of the custom destination, Team library, is named only in that copy by `tss status`; in the window its row has a line per copy, and its one action, **Preview Team library copy** (an icon and the row menu's only entry), shows that copy as it is on this PC and changes nothing. From the keyboard: the Codex page offers only Skills and names its folder; its switch saves at once and `tss destination codex` agrees; Esc goes back to the row; the custom destination's edit window opens filled in, Tab follows the drawn order, Enter on a switch only flips it, and Cancel and Esc save nothing. The Windows folder picker opens over that window three times, each time in a short-lived copy of the app that ends when the picker is cancelled: nothing changes, the picker's Windows code never loads into the app, the app does not grow, and the keyboard is back on **Choose folder** each time. Quit while the picker is open closes it and saves nothing. A switch pressed while a check runs stays off and saves nothing. A custom destination whose folder is a file says why in `tss destination`, in its Settings row, at the top of its page, and in its edit window, which opens showing it in red with Save still enabled; the empty Add pop-up's first hint is grey, not red (both colours are measured on the drawn text only). Remove destination asks first, takes it out of Settings and the settings file, and deletes nothing. The Codex page, the Destinations list and a source's Destinations card are drawn whole at the smallest window size (640 by 480). 40 s after the window closes, the copy that opened the picker must be within 60 handles, 3 threads and 1.5 MB of a fresh one that did not; both copies' idle wake-ups are printed. |
| `converged` | Three skills edited here, then the edits pushed to GitHub: one with Windows line endings against GitHub's Unix ones, one byte for byte, one differently. The first two are marked as in sync with nothing written and take the next update; the third stays edited. |
| `edit-stopped` | Edits made while the app was not running, including ones that keep a file's size and time; a file added meanwhile is not reported and stays. |
| `holds` | A skill deleted locally; a skill deleted upstream after being edited; every skill deleted upstream, where only the files GitHub put there go and a file the user added stays. |
| `unmanaged` | Current and whole historical copies, an edited old copy, a longer saved search, persistent pause (including a window screenshot) and overwrite with a backup. The user's extra file survives adoption, update and removal. Makes ten small history commits only on its own fixture branch. |
| `private` | A real private repository with and without sign-in, then a local canned check with a fake credential. Both parts scan for credential leaks. |
| `hostile` | A branch full of hostile shapes: nothing may be written outside the skills folder, and nothing reaches the Claude Code and Codex folders, which are off by default. |
| `names` | Upstream names with control and direction characters are shown escaped, and can still be selected. |
| `failures` | A bad network, bad answers, a bad token: the skills folder must not change. |
| `stale` | GitHub answering with a listing that is newer than its commit. |
| `empty` | A folder location with no skills in it: "No skills found", and the message names the folder it read. |
| `ui` | The window, its questions and the tray menu, driven and read from outside: layout, tab order, painting, failure text, the shared editable source preview with zero/off counts and Keep in sync off, skill details in row tooltips, inline folder and clipboard actions, **Preview**, and repair choices for an edited skill. **Show changes** compares a fixture update; neither comparison nor preview should list a file the user added. Also checks the splitter between the list and the details on the Sources and Show changes pages (dragged with the mouse, moved with the arrow keys, Home and End, and its width remembered), scroll positions, and remembering a new window size. UI row checks expand content sections first and tolerate gaps in row IDs; picture checks scroll each control into view first, because a source's Destinations card makes its page taller than the window; CLI preview output assertions stay distinct. Runs in the current Windows light or dark mode and accent colour, then restarts the app with `TSS_THEME=light` and Windows' gold accent and then `dark` and its iris accent (through `TSS_ACCENT`). It checks that the hills carry the accent against a white sky in light mode and a black sky in dark mode, and that the band stands apart from the content below it, on the main page and on **Show changes**, wide and at the narrowest width (shots `18-band-light`, `18b-band-light-changes`, `18c-band-light-changes-narrow`, `19-band-dark`, `19b-band-dark-changes`, `19c-band-dark-changes-narrow`). |
| `signin` | Start with Windows: `tss startup` on, off, and switched off in Task Manager; the app started from its entry the way Windows starts it at sign-in: only the tray, nothing looked at or checked for 30 seconds, then the look and the check; started by hand during that wait, it looks at once; a second start; settings that cannot be read; copies in folders too deep for the entry (named by the short path, or not possible). |
| `token-wizard` | GitHub sign-in in the real window with fake tools and a local-only GitHub fixture. |

Run it when you change the engine's visible behaviour, the tray, the window or anything GitHub-facing, at least
the scenarios that cover the change (`-Only`). `scripts\dev.ps1 soak` is the long run for leaks and idle cost. The screens
are checked on real screen copies, not on `PrintWindow`, which sometimes returns an unpainted bottom band for a window
that is fully painted on screen.

For mixed-source work, use `scripts\dev.ps1 e2e -Only mixed,autodetect` and inspect the screenshots. Each profile needs
disposable `USERPROFILE`, `LOCALAPPDATA`, `TSS_HOME`, `TSS_SKILLS_DIR`, `TSS_AGENTS_DIR` and `TSS_INSTRUCTIONS_DIR`
values. Their sibling work folders must also be separate and disposable. The harness disables saved-token reads and
app updates and never places test files in the real Copilot folders. Run the normal test and benchmark gates too.

For destination work, run `scripts\dev.ps1 test -Quick -Filter destination` and, for a window change, also
`-Filter win::ui`; then run `scripts\dev.ps1 e2e -Only destinations` and compare its `destinations-*` screenshots with the
approved designs. Each live profile has its own `claude-skills` and `codex-skills` folders; a test must never resolve
`~\.claude\skills` or `~\.agents\skills`.
The smallest-window checks use the screen's current scaling, and so far they have run only at 100% (96 DPI): after a layout change, also look at 150% and 200% by hand. Opening the Windows folder picker, even to cancel it, makes Windows remember the picker's size for the program name `tiny-skill-sync.exe` (under `HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\ComDlg32\CIDSizeMRU`), an entry the installed app shares. That is harmless. The scenario reads only hashes of these entries, never what is in them, and cancels every picker, so Windows' list of last chosen folders (`LastVisitedPidlMRU`) stays as it was.

Run `scripts\dev.ps1 e2e -Only plugins` for Plugins changes. The live script uses the full path in `TSS_COPILOT_CLI`
or `%LOCALAPPDATA%\GitHubCopilotCLI\copilot.exe`; if no executable is found it prints `SKIP`, not a pass. Tests
that launch Copilot must override **both** `COPILOT_HOME` and `COPILOT_CACHE_HOME` with separate throwaway folders
and set `COPILOT_AUTO_UPDATE=false`. The script sets these in each child and leaves the caller's environment unchanged.
The inert fixture's `e2e-*-plugins` branch is deleted on success or failure. Inspect `plugins-preview.png`,
`plugins-rows.png` and `plugins-uninstall-asks.png` under `bench\out\shots-<time>\`. On a small work area the
`ui` scenario also saves `03a-add-footer.png` after scrolling the Add source question.

Run `scripts\dev.ps1 e2e -Only token-wizard` for the GitHub sign-in window, not `-Only signin` (Start with Windows).
It needs a Windows desktop and disposable app, sync and credential locations. The fixture launch sets separate
throwaway `COPILOT_HOME` and `COPILOT_CACHE_HOME` folders and `COPILOT_AUTO_UPDATE=false`. It uses generated test
values, the fake programs and a proxy that never forwards to GitHub. Each case cleans up only its own credential
entry. The scenario exercises all four ways to sign in, what prompts, what is saved and what is retried.
For live checks, find the window by its `TinySkillSyncSignIn` class and inspect the light and dark screenshots
under `bench\out\shots-<time>\`. If a separate check against real GitHub shows **Rate limited**, the anonymous
request limit may be exhausted; that limit does not apply to this offline fixture.

### Fixing a bug

1. Write a test that shows the bug, and watch it fail for the right reason.
2. Fix the code. The test passes, and so does everything else.
3. Keep the test.

### Remaking the README demo

The demo needs Python 3.13, Pillow (development only), a release build, and a GitHub CLI sign-in with push access
to `AngelosP/tiny-skill-sync-fixtures-public`. It also reads two public demo repositories from `main` and never
changes them: `AngelosP/team-copilot-skills` (three skills) and `AngelosP/copilot-agents-and-rules` (two agents and
two instruction files). Keep both public, since the demo depends on them. The script never installs tools for you:

```powershell
python -m venv bench\out\demo-venv
bench\out\demo-venv\Scripts\python.exe -m pip install -r scripts\requirements-demo.txt
scripts\dev.ps1 demo -Python bench\out\demo-venv\Scripts\python.exe -UseToken
```

It takes about eight minutes plus GitHub's cache delays. Use `-UseToken` to avoid waiting for anonymous quota:
the app reads the two preset sources with the read-only GitHub CLI stand-in and can retry the source added in the
window with the same sign-in if GitHub rate-limits it. An anonymous run can use most of the 60 requests an hour.
The demo creates its own `e2e-demo-*` branch in
that fixed public fixture, turns on Claude Code and Codex for skills with `tss destination` (as a person would once
in Settings), adds the two demo repositories with `tss add` (checked once a day, so the scheduled wait
reads only the fixture), waits for the app's first check of them to finish (a check keeps the settings locked, and a
preview asked for meanwhile is refused), then adds two small skills through the app's window and proves that every
source reached disk, with each skill in all three agents' folders. The Add dialog shows the usual default, once a
day; on the preview the script types 5 minutes
through **Custom…** (the shortest interval allowed), so only the demo source is checked that often, and checks and
shows the preview's **Destinations** card: Copilot, Claude Code and Codex. If the new
branch is briefly missing from GitHub's answers without a token, it cancels any
sign-in wizard and retries the preview. It opens **What to sync** on the agents and instructions source and checks
that all four types are on. It checks that each skill's row lists a copy for each agent. It pushes an update and
**really waits for the five-minute scheduled check**, with no manual sync, until every agent's copy has it. Then it
edits Copilot's copy of a skill, pushes a conflicting change,
uses **Sync now**, opens **Show changes**, and chooses **Keep my version**. Assertions check that the edit survives,
the Claude Code and Codex copies took the update, the other skill is unchanged, and the window reports each result
on Copilot's line of the row. Finally it closes the window, checks that the app
is still running in the tray, and measures its working set, CPU time and I/O operations (reads, writes and other)
over 10 seconds without a job, as the bench does, trying up to three times when a scheduled job gets in the way. It
fails above the bench's 1 MiB closed-window budget or with any CPU use or I/O, and the first scene, shown longest,
holds the measured figures.

Every app process uses a throwaway `%TEMP%\tss-demo-*` install, with `TSS_HOME` and the skills, agents and
instructions folders set, the Claude Code and Codex skills folders (`TSS_CLAUDE_SKILLS_DIR`, `TSS_CODEX_SKILLS_DIR`)
inside it too, `TSS_NO_SAVED_TOKEN=1`, and no `GH_TOKEN` or `GITHUB_TOKEN`. Both sign-in tools point at
a path that does not exist unless `-UseToken` selects the read-only stand-in and disabled Git. The child environment
is checked before starting. The startup offer is declined.
The branch and app install are removed in `finally`, including on failure. Cleanup failures are reported and make
the script fail. There is no repository or branch override, so it cannot be pointed at a real skill repository.

Only the app's own windows are photographed, with `PrintWindow`, never a desktop capture. Because `PrintWindow`
can leave a blank band, captures are retried until the visible text controls have painted. The script refuses
captures whose controls contain a local absolute path or credential-shaped text. It uses the current Windows theme,
does not move the mouse or use the clipboard, and never opens Settings or File Explorer.

Pillow adds readable captions, an orange arrow pointing at what each scene is about, a progress strip and a
tray-icon illustration. The arrow slides in over its first three frames; `demo_gif.py` refuses an arrow that would
leave the screenshot or cover the captions, and the side it comes from is set per scene in `demo.ps1`.
Where the target is painted text rather than a control of its own (the type titles of **What to sync**, a skill's
status label), `demo.ps1` finds its edge in the capture itself and fails if it cannot.
The first scene has no screenshot: Pillow draws a card with the enlarged tray icon and the measured figures from
`story.json`, and refuses a figure too wide for its column.
That illustration is `assets\tray-ok-48.png` (the healthy tray icon), so it follows the logo after `scripts\dev.ps1 logo`.
The window captures themselves pick up new app icons on the next run. No logo is required in the README.
The five-minute wait is labelled as shortened; the later manual check is labelled too.

The output is 960 by 760 pixels, ten scenes, 47 seconds, loops forever and must be strictly under 5,000,000 bytes.
The renderer checks the decoded frame count, duration and loop, exports every decoded frame for review, and runs
twice on the same inputs to prove identical GIF bytes. A new live capture is not byte-identical: its branch,
commit and relative times change.

Raw shots, `story.json`, decoded `frame-*.png` files and both encodings are left in `bench\out\demo-*`.
Inspect every frame for clipped text, blank areas and private information before committing `docs\demo.gif`.
The web page shows the same GIF: `.github\workflows\pages.yml` copies `docs\demo.gif` into the published site, so a new
GIF reaches the page by itself on the next push to `main`. The page has no caption under the GIF; keep its alt text
(`site\index.html`) and the README's alt text the same.
To re-encode those same captures without another live run:

```powershell
bench\out\demo-venv\Scripts\python.exe scripts\demo_gif.py bench\out\demo-RUN\story.json bench\out\demo-RUN\demo.gif
```

Run `scripts\dev.ps1 test` after changing the script. `scripts\dev.ps1 clean` removes the capture folders,
the Python environment and any abandoned demo install, but keeps the committed GIF.
When worktrees share this PC, do not run the global cleanup while another run is active: remove only your own
worktree's outputs. Serialize live runs with the coordination lock agreed for that work.

### When a new test passes at once

For code that protects the user's files (`apply`, `reconcile`, `verify`, `text`, `win::fs`, the engine), a test that
passes on its first run is not yet proof that it tests anything. Check it with deliberate bugs ("mutants"):

1. Make one small wrong change in the code the test should guard (flip a condition, skip a step, return early).
2. Run the tests. At least one must fail. If none does, the tests have a gap: add a test.
3. Undo the change, and make sure the file is byte for byte as before (compare its hash). If you undo it by copying a
   saved copy back, give the file the current time afterwards (`(Get-Item FILE).LastWriteTime = Get-Date`): a copy
   keeps the saved copy's older time, so cargo does not rebuild, and the next test run still runs the bug.

To leave a shared checkout untouched, try the mutants in a temporary worktree
(`git worktree add --detach $env:TEMP\tss-mutants HEAD`) and copy the build into it first
(`robocopy target\debug $env:TEMP\tss-mutants\target\debug /E /XD incremental`, about 1 GB in a few seconds), so only
this crate rebuilds. Remove it afterwards with `git worktree remove --force $env:TEMP\tss-mutants`.

This has been done for `apply`, the engine, the downtime tests, the board, the HTTP layer and the command line, the
start at sign-in (`app`), the preview of a skill's files (the engine and the window's page), and for the `places`
scenario (a wrong default skills folder stops it before the app writes anything).

## Measuring

```powershell
scripts\dev.ps1 bench
scripts\dev.ps1 bench -Repo https://github.com/github/awesome-copilot/tree/main/skills -Runs 5
```

The bench builds the release exes first. It installs real skills from GitHub into a throwaway folder (this needs the
network), then starts the release tray app many times and reads Windows' own counters: time to the tray icon, the
start-up check, the start at sign-in, CPU, memory, disk and network operations while idle, the window and an unchanged
poll. The app writes timing marks only when `TSS_BENCH_REPORT` names a file (`src\win\ui\bench.rs`).

It prints a table, saves it as `bench\out\bench-<time>.md` (ignored by git) and exits with 1 if any row is over budget.
The window step briefly shows the app's window five times; leave the mouse and keyboard alone while it runs.
Since mixed sources, the bench adds its fixture with `tss add --yes`, so the source syncs every type that is on by
default. Its start-up job and window rows are therefore not directly comparable with reports from before that change.

The budgets, agreed before the app was written:

| Measure | Budget |
| --- | --- |
| Process start to tray icon | median 30 ms, p95 60 ms |
| Start-up check | 10 ms for an install of 84 files; 75 µs per file at scale |
| Start at sign-in | no job in the first 3 s after the icon; under 300 ms of CPU and 300 KB of file I/O by then (Task Manager's "low" startup impact) |
| Idle | 0 CPU, 0 disk or network operations, 0 page faults |
| Idle memory | 1 MiB working set once trimmed; 4 MiB private |
| Window | open to painted in 100 ms; 40 MiB working set while open; 1 MiB (trimmed) after it closes |
| Unchanged poll | 50 ms CPU, 0 file reads or writes, 1 request |
| After a poll | 1 MiB working set (trimmed), 5 MiB private, 10 threads, 350 handles |
| Quit | 2 s at most |
| `tiny-skill-sync.exe` | 2.00 MiB or less |

The exe's budget was 1 MiB until the shared-folder settings, the new skill rows and the check that marks an edit
GitHub also has as in sync took it to 1.01 MiB; the owner raised it to 1.1 MiB. Agents and Instructions sources took
it to 1.30 MiB; taking the Universal C Runtime from Windows brought it back to 1.23 MiB, and the owner raised the
budget to 1.25 MiB. Plugin sources took it to 1.39 MiB; sharing map and JSON code between the plugin records brought
it back to 1.35 MiB, and the budget became 1.40 MiB (the coordinator's call while the owner was away; the owner may
change it). The review fixes for plugins left it at 1.37 MiB. Sources that mix skills, agents, instructions and plugins
(the inventory, discovery, a list per type and the location preview) took it to 1.63 MiB with no new dependency; a
symbol map showed the growth spread over that new code rather than in one place to cut, and the budget became 1.70 MiB (again the
coordinator's call; the owner may change it). The tray exe measured 1.70 MiB (1,781,760 bytes) before GitHub sign-in,
819 bytes below its 1,782,579-byte cap. With GitHub sign-in it measured 1.81 MiB (1,901,568 bytes), an increase of
119,808 bytes (117 KiB) with no new dependency. The cap rose from 1.70 MiB to 1.90 MiB (the coordinator's call;
the owner may change it). Destinations (Claude Code, Codex and custom folders, with the custom-destination window and
its folder picker) took it to 2,092,032 bytes, an increase of 190,464 bytes (186 KiB) with no new dependency, and the
owner raised the cap to 2.00 MiB (2,097,152 bytes). Moving the folder picker into a separate copy of the app took it to
2,095,616 bytes, 1,536 bytes below the cap. Listing every copy a switched-off destination still holds took it to
2,096,640 bytes, 512 bytes below the cap. The current tray measures 2,097,152 bytes, exactly at the cap.
Make room before adding anything that grows the tray executable.
The other rows are as first agreed.

The recorded results and their test conditions are in [the user guide](docs/GUIDE.md#measured-cost).

## Code style

- `cargo fmt` (`rustfmt.toml`: 160 columns) and clippy with no warnings.
- Comments explain why, not what. Module comments (`//!`) say what a module is for and what it promises.
- Text the user reads (the tray, the window, `tss`) is short, plain English, and says what to do next. `tss`
  and the scripts print ASCII only, so every console shows it.
- Windows calls stay in `src\win\`. The rest of the code is plain Rust that tests can drive.
- A page is a `Surface` built by the pure `src\win\ui\page.rs` and shown with `control::set`
  (`src\win\ui\control.rs`), which makes, updates and scrolls its controls. When a kind of control is missing, add a
  `Kind` or `Look` there rather than calling `CreateWindowExW` in a window's code.
- Dependencies: `windows-sys`, `serde` and `serde_json` only. A new dependency needs a good reason: every one costs
  build time and start-up time.

## Release build

`Cargo.toml` and `.cargo\config.toml` set the release profile: `opt-level = "z"`, fat LTO, one codegen unit,
`panic = "abort"`, stripped symbols and a static Visual C++ runtime. `build.rs` links the Universal C Runtime part from
Windows (`ucrtbase.dll`, part of Windows 10 and 11), which saves about 75 KB per exe; no Visual C++ redistributable is
needed, and `tests\cli.rs` checks that neither exe imports one. The tray measures **2.00 MiB (2,097,152 bytes)**,
exactly at its cap; `tss.exe` measures **1.58 MiB (1,652,736 bytes)**. The tray previously measured
1.70 MiB (1,781,760 bytes) before GitHub sign-in, 1.81 MiB (1,901,568 bytes) with it, 2,092,032 bytes
with destinations, 2,095,616 bytes once the folder picker moved into a separate copy of the app and 2,096,640 bytes once
a switched-off destination listed every copy it still holds. `tss.exe` went from 1.42 MiB (1,486,848 bytes) to 1.44 MiB (1,515,008 bytes) with sign-in,
to 1.57 MiB (1,647,616 bytes) with destinations and to 1,651,712 bytes with that listing. Earlier tray builds measured 1,287,680 bytes with
Agents and Instructions sources, 1,434,112 bytes with Plugins sources, and 1,711,104 bytes with mixed sources.
In the earlier size comparison, `opt-level = "s"` made the 0.89 MiB exe
1.01 MiB, `opt-level = 3` larger still. Building for size costs about 12% of SHA-1 speed (339 MB/s instead of 384).
`build.rs` embeds
`app.manifest` (common controls 6, per-monitor DPI, long paths, UTF-8), a version resource: the name and version
Windows shows for each exe, as in Task Manager's startup apps (about 1 KiB), and the icon, `assets\tiny-skill-sync.ico`
(about 13 KB).

## Releases

`.github\workflows\release.yml` publishes a GitHub release when a tag `vX.Y.Z` is pushed:

1. Set `version` in `Cargo.toml` and in `app.manifest` (`assemblyIdentity`, with a fourth `.0`), build once so
   `Cargo.lock` follows, and commit. Run the live scripts (`e2e`, and
   `bench` for a change on a measured path) on that commit: the workflow cannot, as they need the fixture repositories
   and a desktop.
2. `git tag -a vX.Y.Z -m "tiny-skill-sync X.Y.Z"`, then `git push origin main vX.Y.Z`.

On a Windows runner, the workflow refuses a tag that does not match `Cargo.toml`, runs `scripts\test.ps1` and
`scripts\build.ps1`, and publishes `tiny-skill-sync-X.Y.Z-windows-x64.zip` (both exes, the README, user guide and demo GIF),
the same build's standalone `tiny-skill-sync.exe` and `tss.exe`, and `SHA256SUMS.txt` (the zip and both exes).
A tag with a hyphen (`v0.2.0-rc.1`) makes a pre-release. To check that a
release would build, without publishing anything: `gh workflow run release.yml`, then `gh run watch`.

The workflow uses the Rust version in its `RUSTUP_TOOLCHAIN`, so a new clippy lint cannot block a release. Raise it when
you move to a newer Rust here.

## The web page

`site\` holds the project's one-page site, `https://angelosp.github.io/tiny-skill-sync/`: `index.html` and
`style.css`, plain HTML and CSS with no build step. It follows the device's light or dark mode with the app's colours
(`src\win\ui\theme.rs`). Keep its wording in step with the README and [docs/GUIDE.md](docs/GUIDE.md). It shows the
README's demo, `docs\demo.gif`, and the logo from `assets\` (`logo.svg` beside the name and as the favicon,
`favicon.ico` for older browsers, `logo-256.png` as the link preview). None of them has a second copy in the
repository.

**Preview it** with any static server, then open `http://127.0.0.1:8765/`. Copy the GIF and the logo in first (git
ignores the copies):

```powershell
Copy-Item docs\demo.gif, assets\logo.svg, assets\logo-256.png, assets\favicon.ico site\
python -m http.server 8765 --bind 127.0.0.1 --directory site
```

Check it in light and dark mode, in a narrow and a wide window, and with the keyboard alone (Tab, Enter). Stop the
server afterwards (Ctrl+C).

**Publishing.** `.github\workflows\pages.yml` copies `docs\demo.gif` and those three logo files into `site\` and
publishes `site\`, on every push to `main` that changes `site\`, the GIF, the logo files or the workflow, and by hand
(`gh workflow run pages.yml`). Only what is in
`site\` is published, so any other picture the page shows must be in `site\`. Pages is turned on with **GitHub
Actions** as the source (**Settings**, **Pages**, **Build and deployment**); on GitHub Free that needs a public
repository. The site is public, and its download links work only while the releases are public.

## Spikes

`examples\` and `spikes\` hold the experiments the design was based on. They are not part of the app and are built only
with `--features spikes`. See [spikes/README.md](spikes/README.md).
