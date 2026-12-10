# Architecture

How tiny-skill-sync works inside. For the introduction, see [README.md](README.md); for how to use it, see
[the user guide](docs/GUIDE.md). For building and
testing, see [CONTRIBUTING.md](CONTRIBUTING.md).

## The big picture

There are two programs, built from one Rust library:

- `tiny-skill-sync.exe`, the tray app. It runs all the time and checks on a schedule.
- `tss.exe`, the command line. It does one thing and exits.

Both drive the same **engine**, so every safety rule is the same in both. The engine owns no window, timer or thread;
it is called, does one piece of work, and returns a report.

```mermaid
flowchart TD
    You((You)) -->|click| Tray[Tray icon and window]
    You -->|type| Tss[tss]
    Tray -->|orders| App[App: what runs next]
    App -->|one job at a time| Worker[Worker thread]
    Worker -->|calls| Engine
    Tss -->|calls| Engine
    Engine -->|asks| GitHub[GitHub client]
    Engine -->|decides with| Reconcile
    Engine -->|changes through| Apply
    Engine -->|looks with| Verify
    Engine -->|records in| State[(state.json)]
```

The code is split so that **the decisions are pure functions** (no disk, no network, no clock) and can be tested
case by case. Code that talks to Windows is kept in `src\win\`.

| Module | Job | Pure? |
| --- | --- | --- |
| `config` | Configuration model and local `config.json` parsing and writing; the lane views of each source. | file I/O |
| `sources` | Source settings (format 3, 4 once a destination choice exists): the type and folder rules, lane IDs, per-source destination choices, and the migration of typed entries. | yes |
| `destination` | Destinations other than Copilot: the fixed capability table, defaults and per-source choices, custom folders, record and work-folder names, and the rules for their roots (see [Destinations](#destinations)). | yes |
| `location` | Reads `owner/repo` and github.com addresses, and splits a `tree/` address into a branch and a folder. | yes |
| `inventory` | Everything a branch listing holds below a folder, per type, each with its status and install name. | yes |
| `portable` | Versioned settings and repository companion files beside the executables; portable skills-path expansion. | file I/O |
| `tree` | Reads a GitHub tree listing; turns the inventory into one lane's installable items (`lane_discovery`) and checks each skill's files against the path rules. | yes |
| `seen` | `seen.json`: what each source's last complete listing held (branch and per-type summary), for display only. | file I/O |
| `source` | Source kinds, preview data and per-machine file destinations: root for Agents, flat or repo-named for Instructions. | yes, except root lookup |
| `pathsafe` | Rules for names and paths that come from GitHub (no `..`, no `CON`, no case clashes, length). | yes |
| `plugins::catalog`, `plugins::plan` | Match plugin manifests at a branch root; decide native actions from the catalog, local consent and Copilot's listings. | yes |
| `apply::plugins`, `win::copilot` | Run planned actions through `PluginManager` and verify the result with Copilot CLI. | Windows and file I/O |
| `reconcile` | The decision table: given upstream, the record and the disk, what may be done to each skill? | yes |
| `scheduler` | When is each repository due; how long to wait after a failure. | yes |
| `interval` | `30m`, `6h`, `1d`, `2w`, `1mo` and calendar-month arithmetic. | yes |
| `board` | What the tray and the window say: one line per repository and per skill, and the buttons. | yes |
| `app` | The tray app without its windows: which job runs next, when to wake up, and worker settings lifecycle. | state machine and worker I/O |
| `signin` | The GitHub sign-in pages, events and effects, token validation and automatic-open rules. | yes |
| `autostart` | Start with Windows: what the startup entry says, what it means, and which registry keys may be written. | yes |
| `diff` | What is different between the GitHub copy of a skill and the copy on disk, line by line ("Show changes"), and a skill's files whole ("Preview"). | yes |
| `text` | When two copies of a file are the same: line endings, the line break at the end and blank lines don't count. | yes |
| `logo` | The app's logo: its shapes, drawn to pixels at any size (the tray and window icons) and as SVG (see [below](#the-tray-and-the-window)). | yes |
| `state` | `state.json`, the ownership record: what the app installed, file by file. | file I/O |
| `verify` | Is a skill folder on disk still what was installed? | file I/O |
| `apply` | The only module that moves or deletes anything in the skills folder. | file I/O |
| `engine` | Puts it together: lock, load, ask GitHub, reconcile, apply, save. | uses all |
| `github` | List a folder, pin the commit, download a file, page through path history and read complete historical subtrees; the address of a skill on github.com (`web_url`). | network |
| `hash` | SHA-1 and Git blob hashes, in plain Rust. | yes |
| `cli` | `tss`. | uses engine |
| `win::fs` | File facts `std` does not give: file id, USN, volume, links; one-handle folder listing. | Windows |
| `win::http`, `win::release_hash` | Separate WinHTTP clients for skill checks and app releases. | Windows |
| `win::cred` | The token in Windows Credential Manager. | Windows |
| `win::signin`, `win::signin_run` | Detect sign-in choices and run GitHub CLI or Git sign-in on request. | Windows |
| `win::proc` | Starts other programs with `CreateProcessW` (not `std::process`, which costs the tray exe about 60 KB): `gh auth token`, the tray after an app update, Windows Explorer (`proc::explorer`) for folders and GitHub links that pass the UI allowlist, and this program again as the folder picker (`Helper`: only an output pipe, in a job that ends it if the tray goes). The launcher uses no COM. | Windows |
| `win::folder_pick` | The Windows folder picker, shown by a short-lived copy of this program (`--choose-folder`) so that what Windows loads for it never stays in the tray. | Windows |
| `win::clip` | Puts text on the clipboard (Copy path, Copy GitHub link). | Windows |
| `win::autorun` | The startup entry in the registry: read, written and deleted only when the user asks. | Windows |
| `win::ui` | The tray icon, the window, questions, and the controls they are drawn with (see [below](#the-tray-and-the-window)). | Windows |

## Threads and waking up

The tray app has two main threads.

- The **UI thread** owns the hidden main window, the tray icon, the window you open and the message loop. It sleeps in
  `MsgWaitForMultipleObjectsEx` on window messages and three handles: a waitable timer set to the next check, a change
  notification on the local app's folder (`config.json`, `state.json`), and one on the skills folder. While the folder
  picker is open, the same wait also holds the picker's process; no thread is started for it. Nothing polls
  while idle. Two waits around an app restart do: a tray started to replace an older one tries the single-instance
  mutex every 100 ms, for up to 120 s, until that one has gone, and a pending restart tries again every 500 ms while a
  question, the tray menu or a sign-out holds it.
- The **worker thread** owns the engine and runs one job at a time: loading settings, the start-up look, a check, a
  resolution. Network calls, hashing, portable companion-file I/O and file changes never run on the UI thread.
  Settings load at startup and are reloaded before a poll or explicit check, and when the window opens; no
  shared-folder or per-source watcher is added. Loose-file status is refreshed by the existing local look, startup,
  an explicit check, or a fresh listing on a scheduled check. An unchanged conditional poll does not read the files.

The GitHub sign-in window runs on the UI thread. Short-lived workers detect tools, probe GitHub and save sign-in
changes. Each interactive helper session has its own worker thread to launch the program and read its pipes.
Starting a session, polling for events and stopping it all return without waiting on the program or worker.
Dropping the session cancels it. While a GitHub CLI or Git helper is running, its worker checks the process and its
pipes every 100 ms, for up to 15 minutes. The dialog's 150 ms timer starts with the session and stops when it ends.
While the wizard is finding available ways to sign in, the separate read of Git's credential settings checks the
command every 10 ms and gives up after 5 s. None of this polling runs while the tray is idle.

```mermaid
sequenceDiagram
    participant UI as UI thread
    participant W as Worker thread
    participant E as Engine
    Note over UI: start: one copy per app folder (named mutex)
    UI->>UI: hidden window and tray icon (about 8 ms)
    UI->>W: Load settings
    W-->>UI: Settings
    Note over UI: started at sign-in: first look waits 30 s, unless you come
    UI->>W: Startup job
    W->>E: startup: finish interrupted changes, load the record, quick check
    E-->>W: report
    W-->>UI: done
    UI->>UI: update the icon, trim memory (now and again after 0.5 s), set the timer
    Note over UI: asleep: 0 CPU, 0 I/O
    UI->>W: Check job (timer fired, or "Sync now")
    W->>E: sync
    E-->>W: report
    W-->>UI: done
    UI->>UI: if idle with the window closed, trim now and again after 0.5 s
```

Timed checks run in Windows' background mode (low I/O and CPU priority); the start-up look and checks you ask for run
at normal priority, except the start-up look after a start at sign-in (below). Whenever a job ends or the window closes
and nothing else is running, the app trims its working set at once, and again half a second after the last use (the
clean-up after a job or a closing window touches memory for a few hundred milliseconds, and only the second trim lets
go of that). A sleeping app touches nothing, so while idle it holds well under 1 MiB of working set.

`app.rs` guards against busy loops whatever the engine answers: a job that could not run at all is retried after
5 minutes, doubling up to an hour; a job that found `tss` working is retried after a minute; two timed checks are at
least 30 seconds apart; and after the computer wakes from sleep, the app waits 30 seconds for the network.

Started by Windows at sign-in (`--background`, see [Start with Windows](#start-with-windows)), the app shows its icon
and reads settings on the worker, but does not look at skills or GitHub for 30 seconds (`SIGN_IN_GRACE`), so that
Windows can finish starting and the network can come up: the start-up job is taken off the queue
(`App::started_by_windows`) and the timer queues it when the time is up. It then runs in background mode, followed by
the check of any repository that is due. Meanwhile the icon is a blue ring with the tooltip "waiting for Windows to
finish starting" (`Health::Waiting`). Someone coming ends the wait:
opening the window, or any job they ask for, queues the start-up job at once at normal priority (`App::user_here`);
timed checks still wait for the 30 seconds. A look the skills folder's notification asks for during the wait is
dropped, because the start-up job looks anyway.

A change in the skills folder only leads to a read-only look, two seconds after the last change, so the window shows
an edit without waiting for the next check. Safety never depends on it: every change starts by comparing
the disk with the record. Settings that name another skills folder lead to a start-up job instead, retried like the
first one, so the change of folder is recorded and reported at once (see [Files on disk](#files-on-disk)).

## A check

This is the Skills check. [Copilot CLI plugins](#copilot-cli-plugins) have their own rules for conditional requests.

```mermaid
flowchart TD
    Due[Repository due] --> Lock[Take engine.lock]
    Lock --> Ask[List the folder, with the saved ETag]
    Ask -->|304 not modified| Quiet[Done: no file read or written]
    Ask -->|error of any kind| Fail[Report it, try again later: nothing decided]
    Ask -->|200 listing| Whole{Complete listing?}
    Whole -->|no, truncated| Fail
    Whole -->|yes| Find[Find the skills]
    Find --> Look[Look at the disk]
    Look --> Decide[Reconcile each skill]
    Decide --> Act[Apply what is safe]
    Act --> Save[Save the record, keep the ETag only if all settled]
```

- **One request when nothing changed.** The app lists the configured folder with
  `GET /repos/OWNER/NAME/git/trees/BRANCH:FOLDER?recursive=1` and sends the ETag it saved last time. GitHub answers
  `304 Not Modified` with no body when nothing in that folder changed, even if other parts of the repository did.
- **Downloads are pinned.** When something changed, the app reads the commit the branch points at and downloads each
  needed file from `raw.githubusercontent.com` at that commit. Every file is checked against the Git blob hash in the
  listing. If the branch moved during the download, a hash does not match, nothing is installed, and the check is
  tried again a minute later. A file the listing names that is not found at that commit (a push landed between the
  two reads, or GitHub answered them from caches of different ages) is the same kind of failure (`Changed`, in
  `engine.rs`, `missing_means_changed`), for a check, **Show changes** and an overwrite alike: it never reads as a
  missing or private repository.
- **The ETag is kept only when everything settled or a completed/paused comparison is recorded.** If other work was held, failed or was cancelled, the next check
  lists again instead of getting a 304, so unfinished work is never forgotten. Historical comparison evidence is
  checked before reusing a comparison: a changed relevant local path or source requires a fresh listing. A choice about a skill drops the ETag
  too. The tray checks such a repository once in each run, as soon as it sees it (see [Scheduling](#scheduling)). A
  304 says nothing new about the skills, so its report carries over what the record knew: a repository whose last
  listing had no skills still reports so.
- **A public repository usually doesn't make the app look for a token.** The app lists without one first unless
  the source requires a token (`use_token`) or the app remembers that it needed one and has one available. If
  GitHub says "not found" or rate-limits the anonymous request, the app retries once with a token if it has one
  and the check hasn't been cancelled. A successful retry after "not found" can mark the repository as needing a
  token (`needs_token`); a rate-limit retry does not. If no token is available for the retry, the anonymous failure
  stands. No failure counts as a removal.
- **`gh` supplies a token; it does not check or download skills.** Those requests use the app's own WinHTTP client.

### GitHub sign-in

- **Why a read failed.** `github` keeps the HTTP status with the existing `FailureKind` and retry deadline. The
  engine uses the failed attempt's authentication to attach a `Need`: 401 (refused), non-rate-limit 403 (denied),
  or a 404 or rate limit, with or without a token. The board keeps the reason with the failure it shows; it does not
  infer it from the message or the last known access. A missing pinned file still means `Changed`, and the app
  updater's retry is separate. All seven [safety rules](AGENTS.md#the-safety-rules-the-code-keeps) still apply:
  a sign-in failure stops the check, never proves absence and never reaches reconciliation as a deletion.
- **When to open.** `signin.rs` has the pure events and effects: detect ways, start or stop a helper, probe, save or
  remove a credential, and close or recheck. Its auto-open allowlist uses the job's original action, carried through
  coalescing by `app.rs`: Add and remote previews (including Retry), Add and keep in sync, **Sync now** or **Try
  again** in the window, **Show changes** and skill Resolve. Only an anonymous 404, a 401 or a non-rate-limit 403
  can open it. The shell checks that the failure is still current, the window is in front, and there is no other
  dialog, menu, startup offer or quit in progress. The app marks an actual open once per target, need and credential
  generation. Rate limits and authenticated 404s are button-only; background work, offline Preview and plugin
  approval cannot auto-open it. Finish queues a check, preview or comparison marked as the wizard's own recheck,
  which cannot reopen it even when coalesced. It never replays Resolve or plugin approval. From Settings, Finish
  requests a check only if a saved source still shows a sign-in need.
- **What runs.** `win::signin` checks `gh auth token --hostname github.com`, Git's configured helper names and the
  one selected environment variable, without starting interactive sign-in. `win\signin_run.rs` runs `gh auth login`
  for github.com or `git credential fill` with Git Credential Manager pinned and an HTTPS github.com request on
  stdin. For `gh` login it asks the CLI to leave the clipboard alone with `--clipboard=false`. If the first attempt
  fails and reports `unknown flag: --clipboard` on stderr, the same worker retries once without the option and
  within the original deadline. The interactive children start in the Windows folder with askpass, tracing and Git
  config overrides stripped. Both `gh auth login` and `gh auth token` run without `GH_TOKEN` or `GITHUB_TOKEN`.
  Normal Git discovery searches the Windows folders and absolute `PATH` entries, skipping the app's own folder
  in the search order. Interactive helpers use bounded pipes and a Windows job that stops the whole process tree
  on close. The app does not put tokens on command lines or log them. `Secret` masks debug output and wipes its
  value on drop.
- **What is verified.** `engine\probe.rs` checks the candidate's shape, then uses that credential alone for `/user`
  and, if a repository was named, its repository metadata. This checks visibility, not access to file contents.
  The probe uses `api.github.com` in production and may use a loopback API in an isolated test. It writes nothing.
  A copied token is saved only after the required checks succeed. Switching to `gh` can remove a token that blocks
  it only with consent: re-probe the stored credential and compare it with the current entry under the write lock
  before deleting.

### Sources and lanes

A source is one GitHub location: a repository, a branch (empty = whatever the default branch is now) and a folder. It
fans out into a **lane** per type (skills, agents, instructions, plugins). Each lane has its own stable ID, saved in
the source (`lanes`), and that ID is the key of its record in `state.json`; the per-type records did not change, and
the engine runs each lane through the same typed pipeline as before, using a `RepoConfig` view of it
(`Config::repos`).

- **Lane IDs come from the settings file only.** Loading never looks at `state.json`: missing lane IDs are filled in
  deterministically from the source ID (`foo`, `foo-agents`, `foo-instructions`, `foo-plugins`, then `-2`, `-3` on a
  clash with another ID in the settings; `sources::complete_lanes`), so every copy that reads the same file derives
  the same IDs. Only a brand-new source also avoids the IDs already in `state.json`
  (`Engine::preview_location` with `sources::allocate_source_ids`, rechecked by `check_fresh_id` before saving).
  When a settings change turns a type on (`tss source ID types`, `tss settings types` or the window's switches),
  `engine::source_preview::fresh_lane_ids` gives that lane a new ID (`SOURCE-TYPE`, then `-2`...) if its current ID
  carries records of another type or of another repository, branch or folder; its own records, kept while the type
  was off, are not foreign. `state.json` is read for this only when some type is turned on. After the window saves
  such a change, `App::finish` queues a check of each lane that is on now but was off or missing before, as it does
  for a source turned back on.

- `Config` keeps the sources and the global rules as the only truth and rebuilds the lane views after every change
  (`rebuild`). `repos()` holds only lanes whose type is on (`SourceConfig::effective_types`), in source order and then
  skills, agents, instructions, plugins. `known_lanes()` / `is_known_lane` hold every saved lane, on or off: a
  record of an off lane is not an orphan, is never checked and stays as it is.
- `engine::root::sync_source` checks every lane of a source together, on one listing, applying the lanes in the order
  skills, agents, instructions, plugins. It lists the **branch root** once (`git/trees/BRANCH:?recursive=1`, `HEAD:`
  for the default branch), pins the commit, downloads every plugin manifest and the root `marketplace.json` at that
  commit (each checked against its blob hash, and counted against the check's `max_download_bytes` budget, which is
  checked before each download; a cancel is honoured between files), and builds the `inventory` with the source's
  effective rules. A preview uses the default 512 MiB budget (`engine::DEFAULT_MAX_DOWNLOAD`).
  For a bare repository (no branch set) an unchanged poll is one conditional request against `HEAD:`. With the
  plugins lane on, a first check, a forced full check, a fresh listing for a choice, or a poll whose `HEAD:` listing
  came back changed first asks GitHub for the default branch's name and lists that branch by name, which every lane
  then uses, so the listing and the branch the plugins install from agree. When both listings show the same tree, the
  `HEAD:` reply's ETag is kept, so the next unchanged poll is again one 304. A change of default branch is noticed on
  the next full check.
  Each file lane then takes its items from
  the inventory (`tree::lane_discovery`) and runs the existing reconcile and apply path; the plugin lane takes the
  marketplace and manifests from the same listing into the [plugin pipeline](#copilot-cli-plugins).
- **Only what the listing still shows is kept, never removed.** An owned name the inventory still holds in any status
  (filtered by a folder rule, bundled in a plugin, colliding, rejected, standalone, or of a type that is off) is
  `Skip::Protected`: its files and ownership stay, nothing is updated, and the board shows "Sync off". Once it is
  installable again the normal full check runs, so an edit made meanwhile holds. Owned names are matched against the
  protected list with the Windows file-name rule (`win::fs::same_win_name`, `reconcile::listed_as`: case-insensitive the
  way NTFS compares names), not plain lowercasing. Two ASCII names are compared without asking Windows. A Windows name
  clash between two items installs neither and keeps any current owner.
- A failed, cut-short or invalid listing, a missing folder, an Agents or Instructions lane with no usable destination,
  or a failed or wrong manifest download fails every lane of the source before any of them runs. A remote failure
  inside one lane (a download, say) ends the source: the lanes after it are not run and report the same failure, but a
  lane before it that already finished keeps what it applied (contract D7). A local failure (Copilot CLI, for example)
  ends only its own lane.
  Absence is proved only by a complete listing, confirmed at the pin (`github::confirm_source_at`). The Agents and
  Instructions lanes of one listing confirm it once (`RootListing::confirmed`): the second lane reuses a proof of the
  same folder, pin and tree ID instead of asking for the pinned tree again. The empty-listing
  guard is per lane: a lane that owns items and whose type has nothing in the listing that the lane would install or
  rejects holds its deletions, even when other types are listed. Items it never syncs (filtered by a folder rule or
  bundled in a plugin) still keep a matching owned item as it is, but do not cancel the guard. A type that is off is
  not checked at all, so nothing of it is deleted. Confirmation is per
  lane too: `tss check LANE-ID --delete-all` confirms only that lane, and the source ID confirms its skills lane
  (`cli::check` passes the matched lane ID; `sync_source` clears `confirm_mass_delete` for every other lane).
- **One request when nothing changed.** Each lane saves the root ETag tagged with a hash of its rules
  (`etag#rules`). The request is conditional only when every lane holds the same tag, so changing a rule forces one
  full listing. When the skills lane keeps a finished history search, the poll asks for the branch commit instead of
  the tree; an unchanged commit means every lane stands as it was, as long as each lane could have skipped on its own
  (same tag, no retry, no choice, no confirmation); otherwise the source is listed in full.
  A file lane with no record and none of its type to place chooses no destination and installs nothing,
  and a plugin lane waiting for approval installs nothing either. Such a lane keeps its poll data in `state.json`
  (`lane_polls`, format 3, per lane ID): the tagged ETag, the last check time, whether it listed nothing, for a plugins
  lane whether it needs attention, and the location it was taken at. So after a restart it waits its normal interval,
  and an unchanged source still costs one conditional request. These entries are scheduling data only: they own
  nothing and never decide an adoption, an update or a deletion. One goes when the lane gets a real record, and it is
  ignored and dropped at the next save when the lane's location changed or the lane is no longer configured.
- **Sync now on a source's page** (the button in its **Sync every** card and the same entry in **More**; the **Sync now** at the top of the window is the global command) verifies and syncs only the saved source's active lanes. It is disabled for a paused source or one with no active lanes, and absent on a draft. The queue and worker both check the selected source's identity, active lanes and effective folder rules against reloaded settings. Turning on a single type queues only its lane, even when the lane ID is also the source ID. A scoped report leaves neighboring rows and the watcher's global look alone.
- Both writable stages (local verification and sync) check for interrupted work under `engine.lock` before recovery runs. A scoped check refuses any pending Skills change: its marker does not record the repository, branch and folder where the change began. It also refuses loose-file recovery outside the selected source or lane. **Sync now** can finish global recovery before checking all enabled sources. Only a completed global look at the disk acknowledges the home watcher's state stamp; a scoped check followed by a settings reload or scheduling decision does not.
- Scheduling is per source: a due lane, or `Which::One` with the source ID or a file lane's ID,
  checks every lane of that source, plugins included. `Which::One` with a plugin lane's ID (as `tss resolve` and the
  plugin rows use) checks only that lane. Reports stay per lane.
- After every complete listing `sync_source` hands the engine the source's branch (the one the plugin lane resolved,
  else the configured one, so `""` for a bare repository without plugins) and the inventory's summary. `seen.rs` keeps
  them in the local `seen.json` (format 1) only for the window and `tss status` to show what a source holds before
  and between checks. It is written only when the branch or summary changed, drops removed sources, and is never read
  by a decision; a missing, damaged or newer file just shows no details yet. The file is read again just before each
  save, and a file written by a newer version is never overwritten.
- `Engine::preview_location` reads an address (`location::Location::parse`, `matching_heads` and
  `location::resolve_tree` for `tree/` addresses), lists the branch root, checks the folder exists, and returns the
  inventory under the global rules, the branch it resolved (and whether it follows the default), the lane IDs the
  source would get, and where its files would go. It writes nothing and never starts Copilot CLI;
  `Config::add_source_config` saves the result.

### Destinations

A **destination** is a place a source's items are delivered. Copilot is the one the app has always had; Claude Code,
Codex and any number of user-defined **custom folders** are opt-in. `destination.rs` holds the model and the rules
(settings only: no disk, clock or environment except through an `env` argument). Each destination is a complete
namespace, so every safety rule above holds in each one on its own:

| Destination | ID | Takes | Roots | Record | Work folders |
| --- | --- | --- | --- | --- | --- |
| Copilot | `copilot` | skills, agents, instructions, plugins | exactly as before | `state.json` | `.tss-work`, `.tss-leaf-work` |
| Claude Code | `claude` | skills | `%USERPROFILE%\.claude\skills`, or `TSS_CLAUDE_SKILLS_DIR` | `state-claude.json` | `.tss-work-claude` beside the root |
| Codex | `codex` | skills | `%USERPROFILE%\.agents\skills`, or `TSS_CODEX_SKILLS_DIR` | `state-codex.json` | `.tss-work-codex` beside the root |
| Custom | `custom-N` | each type the user gave a folder | the chosen folders | `state-custom-N.json` | `.tss-work-custom-N` beside the skills folder; `.tss-leaf-work-custom-N` beside the agents and instructions folders |

The capabilities are a fixed table (`builtin_supports`), not a setting. A custom destination copies the files
**unchanged**: no conversion between formats, and never a plugin install. Plugins stay Copilot's. Lane IDs are the
same in every namespace, so (destination, lane) is the key and nothing is re-keyed; a Copilot record is
byte-for-byte what it was before. A leaf work folder always holds an `.owner` mark; an agents-only custom destination
gets a record that says "no skills folder" through a path under the app's own folder (`no_skills_stand_in`) that is
never created.

**Settings.** Whether a source reaches a destination is `source override ?? Settings default ?? built-in default`,
per type. Everything except Copilot is off by default, so an upgrade opts nobody in. Copilot is not routable: its
route is the existing type switches. `Config::delivers(source, dest, kind)` needs three things: the type is on for the
source, the destination can take it (a custom one: a folder is chosen for that type) and the route is on.
`config.json` and the portable sources file move to **format 4**, and the portable settings file to **format 2**,
only when the first destination choice is saved; until then they stay format 3 and 1 byte for byte. Custom
destinations, their folders and the counter that keeps IDs from being reused (`next_custom`) are machine-local and
never written to the portable companions, which carry only logical choices keyed by destination ID (an ID this
machine does not know is ignored, not an error). Removing a custom destination forgets its choices and deletes
nothing; its record file and its folders stay as they are.

**One listing, one copy per destination.** `sync_source` lists a source once. `Session` holds one `Slot` per other
destination (its own record, `Applier`, volume facts and work folders), and the existing typed pipeline (reconcile,
then `apply`) runs once for each destination that receives the lane, with that slot's pieces swapped in
(`Session::at`). `State::follow_folder` is never cycled to do this. The conditional request is sent only when
**every** destination that receives a lane holds the same tagged ETag, so a destination turned on later has no tag,
forces one full listing and installs even though the first destination was told "304". Each destination saves its own
ETag, listing outcome and holds; one destination's hold or failure never marks another settled. Files are downloaded
once per copy (documented cost: the tree is listed once, the bytes are fetched for each destination that needs them).
A confirmation of an empty listing names its destination (`SyncOptions::confirm_destination`; none means Copilot only),
and the guard is judged per destination.

**Binding and overlap.** Roots are placed first-come: Copilot, Claude Code, Codex, then the custom destinations in
order, all validated together with the settings home before anything is written (`engine::roots`). A later root that
is equal to, inside, or around an earlier one, or that resolves to the same folder through a link or a share (the file
ID of the nearest existing ancestor), makes **that destination's** copy fail with a plain reason: its record file is
not written, and Copilot and the others keep working. This physical check is defence in depth behind `win::fs`, which
never follows a link. Each destination's record is checked against its own root (`validate_state(dest, ...)`): a
source bound to another root is refused (a custom folder that holds files cannot be pointed somewhere else until they
are dealt with, as for `TSS_AGENTS_DIR`). If any folder a destination needs is unusable, the whole destination is
blocked for the call (it over-blocks harmlessly). An interrupted change is recovered only from its own record, root
and work folder (`recover` runs per slot), never from today's settings; a destination that is switched off keeps its
records, which stay dormant and are neither updated nor deleted. Start-up sweeps only a destination's own work folder
names, and only when every lane is skills.

**Problems and the folders Settings shows.** `engine::destination_list(paths, cfg)` is `Config::destination_list`
plus what only the disk can tell: for each destination, `DestinationInfo::problem` (`None`, or why the destination
cannot be used, in the words a check gives) and, for a built-in destination, the resolved folder in
`TypeInfo::folder` (a custom destination keeps the text its owner typed; Plugins never have one). It places the
folders exactly as a check does (`judge` in `engine\roots.rs`), but reads each record without writing and never
quarantines one. A destination nobody uses (nothing delivers to it and it has no record) is placed alone and released,
so it never blocks one that is in use. It reads the disk: call it where a check would run (opening a page), not on
every paint. `engine::check_destination_change(paths, before, after, dest)` is for a save: it places `dest` after every
other destination, in use or not, and refuses with that problem only when `after` gives `dest` a problem `before` did
not, so a clash with a destination that is switched off is refused now rather than on the day it is turned on, and an
old problem never blocks an unrelated edit. `set_custom_folder` already refuses a folder that is empty or not usable
on its own; the clashes need the call. Every text starts with a word, never a path, because the window and `tss`
capitalise the first letter, and names its type (`The Agents folder overlaps the Copilot agents folder.`, `The Skills
folder is not set: set TSS_CODEX_SKILLS_DIR ...`, `The Agents folder is not the one that holds the files already
delivered from source 'x'. Choose the folder they are in: PATH`). A full path always comes last, because the window
cuts a long sentence at its end.

In the app, the worker makes this list when the window shows Settings or a destination page (`App::list_destinations`),
after a settings save is answered (saved, failed or refused), and, once a list has been made, after a settings reload
that changed the settings; a reload that changed nothing (opening the window) lists nothing. It never lists while the
app starts (the settings load and the first look): nothing shows the list before Settings opens, and listing there
doubled the start-up job's time in `bench`. Until the first list arrives, Settings shows the plain list, without
problems. It never lists in a poll or a scheduled update: `next_order` sets `Order::list_destinations` only for other
jobs, and a request that waits behind a poll gets a `Plan` of its own. The list comes back in `Done::destinations`
together with the settings it was made from; `App::destination_list` shows it only while those settings equal the
current ones, and otherwise shows the plain `Config::destination_list`, so a refused folder's problem is never shown
against the settings that stand. A
destination edit is refused while a settings save is queued or unanswered ("Settings are still being saved. Try again
in a moment.") and while the settings wait to be checked (`App::settings_wait`): "A check is running. Try again when
it finishes." when a check is queued or running, otherwise "Settings are being checked. Try again in a moment.". A row with a
problem shows the sentence on its second line in the warning ink (the row keeps its height), and the destination's page
heads it with a notice; the pages of Claude Code and Codex show their resolved Skills folder. A destination edit
carries the ID it changes (`ConfigSave::dest`), and the worker calls `check_destination_change` before it saves: a
refusal saves nothing and goes back through the usual failed-save path (the settings are reverted and the user reads
"Settings could not be saved: ..."). Removing a destination carries no ID and is never checked. After any settings save
lands, every enabled lane (Plugins aside) that now reaches a non-Copilot destination it did not reach before is checked
(`Job::check_lane`), so turning a destination on, a per-source On or a Reset to a default that is on delivers at once;
adding, renaming, removing, moving a folder and turning off check nothing. Giving a type its first folder on a
destination that is already on counts as reaching it.

**Per-copy addressing.** Each lane report and each look at the disk has one entry per destination copy
(`RepoReport::copies` holds `CopyReport`s, `VerifyReport::copies` holds `CopyVerify`s: destination ID, name and
outcome or rows). A lane has entries only in the destinations the source delivers it to: a check runs it only there,
and a look at the disk walks a destination only for the lanes delivered there (and skips a destination no lane
reaches). A destination that is off for a source has no entry for it, even while a record of that source remains there.
Choosing on a copy is addressed by
(lane ID, destination ID): `resolve_at`, `diff_at` and `preview_at`; the shorter calls mean Copilot. A comparison made
with Show changes is kept with the destination it was made of (`SkillComparison::dest`, `FileReview::dest`) next to the
root-bound binding and the file identity, and an overwrite of another destination's copy is refused with "The
comparison changed". So a skill edited only in Codex is held in Codex alone, the other copies update, and replacing,
keeping or managing it again changes no other copy. `remove_source` forgets the records of every destination; the
files stay unless `--delete-skills` deletes the skills of a Skills source, each by its own destination's rules.
`resolve_at` also refuses a non-Copilot destination that is off for the source ("That destination is off for this
source"), even while a record of that source remains there, so a stale choice cannot touch a copy the settings no longer
deliver to; `diff_at` and `preview_at` only read.
A copy of an Agents or Instructions file that fails midway reports only a copy-level failure (no per-file row).

**`tss`.** `tss destinations` lists the destinations with the folder of each type and, when there is one, a `Problem:`
line. `tss destination ID default KIND=on|off|default`,
`add NAME [--skills DIR] [--agents DIR] [--instructions DIR]`, `ID folder KIND DIR|none`, `ID rename NAME` and
`remove ID` change them; `add` and `folder` are refused (exit 3, nothing saved) when they would give the destination a
problem. `tss source REPO destination DEST KIND=on|off|default` is the per-source override.
`tss check` and `tss status` show a section per destination copy, `tss check REPO --delete-all --destination DEST`
confirms one copy's empty listing, and `tss resolve REPO ITEM ACTION --destination DEST` settles one copy. A row of
another destination's copy carries that destination's name after the item (`! alpha (Codex): Update held: edited
locally`); Copilot's rows keep today's wording. A destination that is unknown, or that does not receive the source's
type (its route is off), is a bad command line (exit 3) and names the destinations that do; nothing is written.
So `tss check` never shows a destination that is off for the source. `tss status` goes through every destination
other than Copilot and adds each lane's last check, kept items and facts from that destination's records
(`last_check_at`, `kept_at`, `facts_at`). A lane that is off there but whose record still holds something gets a
section headed "Off for this source" (`board::DESTINATION_OFF_TAG`, as in the window) that lists every item the record
holds, without looking at the folder (`Board::recorded_rows`): what the app put there reads "Installed", what the user
kept reads "Kept as yours". Its rows suggest no command, since `resolve_at` would refuse it, and it never raises the
exit code. Only a record the engine loaded is read (`load_slots`: a destination some source delivers to, or one with a
record file, when the settings use destinations at all).

## Deciding: the reconcile table

`reconcile.rs` turns three facts about each skill into a verdict: what upstream lists, what the record says the app
owns, and what is on disk. It is a pure function; every row below is a test.

| Upstream | Record | Disk | Verdict |
| --- | --- | --- | --- |
| has it | not owned | no folder | **Install** |
| has it | not owned | a folder holding every upstream file, the same | **Adopt** (record it as owned, change nothing) |
| has it | not owned | every file of one whole historical version matches | **Adopt historical**, then **Update** |
| has it | not owned | history search still active or paused | Hold only this skill; show search controls |
| has it | not owned | a folder, different | **Hold**: it may be yours |
| has it, same | owned | clean | In sync |
| has it, changed | owned | clean | **Update** |
| has it, same | owned | edited or deleted | Report only |
| has it, changed | owned | edited, and the folder is now what upstream has | **Catch up** (record it, change nothing) |
| has it, changed | owned | edited (not what upstream has) or deleted | **Hold** |
| gone | owned | clean | **Delete** |
| gone | owned | edited | **Hold** |
| gone | owned | no folder | Forget it |
| rejected (unsafe) | any | any | Leave it untouched, report why |
| any | owned by another repository | any | Skip: a name clash |
| any | "keep mine" | any | Skip |

**What the user added is theirs.** A skill folder the record does not own is adopted only when every file in the
current upstream version, or in one single past version from the configured branch's history, is present and the
same under the existing text comparison rules. A folder matching a past version may then be updated automatically;
otherwise it is held. A file the user added to a skill is never changed, deleted, reported or shown: an update or a
removal moves it along (`carry`), and when GitHub adds a file with the same name, the user's goes to `backup-*`.
An edit means a file GitHub put there was changed or deleted. If a
listing has no skills at all while some are owned, every delete is held until you confirm (the **mass-deletion
guard**): an empty listing is more often a mistake than a real removal.

"Identical", "same" and "clean" all mean the same as `text.rs` says: two copies of a text file are the same when only
their line endings, the line break at the end or blank lines differ. That holds for adopting a folder, for finding
edits, and for the proof `apply.rs` needs before it replaces or deletes a folder. Downloads are still checked byte for
byte against the Git blob hash.

**A failure never reaches this table.** `github::FailureKind` separates authentication, not found, rate limited, server
error, redirect, protocol, network, too large, cancelled, changed during download and local errors. Any of them ends
the check of that repository before anything is decided.

### An edit that GitHub has too

"Edited" in the table means the folder differs from what the app *recorded* when it installed the skill. **Show
changes** compares the folder with what GitHub has *now*. When an edit made here is later put on GitHub too, the two
disagree: the folder is not what was recorded, and yet it is exactly what GitHub has. Held for ever, the skill would
look edited while **Show changes** says there is nothing to show.

So before reconciling, for each owned skill that is edited **and** whose upstream changed (`reconcile::needs_comparison`:
a clean skill or an unchanged upstream costs nothing), the engine compares the folder with upstream
(`Engine::compare_owned`, `verify::compare_owned`). The folder counts as what upstream has only when every upstream
file is here and the same as `text.rs` says, **and** every file the record owns that upstream dropped is gone. Then the
verdict is **Catch up**: `Applier::catch_up` looks at the folder once more, records the current commit and files, and
writes not one byte to it. Any other difference keeps the hold, as before.

- **Reads are only for what the record cannot answer.** For every file GitHub did not change, the record's `canon`
  already says what GitHub has (`verify::known_canons`), so the common hold, "edited one file here while GitHub
  changed another", reads nothing from GitHub. Otherwise a text file whose bytes differ from GitHub's is read from
  GitHub, one file at a time, until a difference is proven or everything agrees. Cost: a held skill is listed again at
  every check (it already was), and this comparison runs again with it: at most one small download per file GitHub
  changed, usually one, and none once the skill settles.
- **A failed read ends the check** of the repository before anything is decided, like any failure. So a read that
  keeps failing for one edited skill also holds back the repository's other skills until it stops failing or that
  skill is resolved. That is the price of one simple rule: a failure decides nothing. Going past the download limit
  only leaves that skill held; it is never read as a match.

### Recognising older copies

`compare_unmanaged` compares the current version first. For a different copy, `Remote::history` requests commits
touching that skill's path, pinned to the configured branch's commit, in pages of 100. The pin's configured tree must
match the current listing. `Remote::historical_tree` walks complete parent trees and reads the skill subtree:
missing paths must be proven by a parent listing, never inferred from a 404. Truncated, malformed or unsafe trees
and failed downloads abort the repository before reconciliation. Downloads still prove their Git blob hashes.

The quick budget is **eight historical candidates per repository check**, shared across its unowned skills.
Remaining candidates continue in the same bounded slices, at least 30 seconds apart, on the existing worker. It is
not a total-depth limit: pages continue until a whole version matches or the actual history is exhausted. An active
slice is work, not an unchanged poll. A comparison that reaches the download limit is an error, never a no-match.
User resolutions run before queued checks; the shell cancels an ongoing check with a flag belonging to that order
alone, so cancellation before starting or just after finishing cannot cancel the following resolution.

`RepoState::searches` saves the source, current tree, pin, page/cursor, candidates checked, pause/completion flags,
volume/journal identity and local evidence for the union of paths actually compared. File fingerprints include the
USN; missing paths are probed again through `Spots`, including their parent paths. This detects repairs and nested
edits without reading unrelated extras. Without a trusted journal, content hashes are used instead. Root changes
follow the ordinary set-aside records. Source/tree changes or invalid evidence restart comparisons; none of this
cached evidence authorizes a file change. Completed/paused unchanged polls make one branch-commit request and
write nothing; last-check times remain lazy. Failures are not cached as no-match, and active-search retry times
survive restart. Pauses persist until Resume, even across a source change.
The eight-candidate quick budget took 11.4 seconds in the live unmanaged fixture check, including the initial
install and an older-copy update. It bounds candidates, not wall time; network latency still varies. The worker
checks cancellation before swapping a staged version, and retains the search until a historical update succeeds,
so a late Cancel can still pause the already adopted old baseline without losing its proof.

The branch-commit probe is needed even when the current tree is unchanged: a push followed by a revert can add a
matching past version without changing the tree's ETag. Ordinary owned-only polls still use the conditional tree
request. Both unchanged paths cost one request, zero file content reads and zero writes on NTFS.

Only a full matching version creates `UnmanagedState::Historical` and the distinct pure
`Verdict::AdoptHistorical`. The context keeps that old version and its text proof. `Applier::adopt` fully rechecks and
records **the old baseline**, then the ordinary update transaction stages the current version and rechecks again.
A stop after adoption leaves a valid owned old baseline. No unconditional backup is made; extras and collision
backups use the normal carry/recovery path. UI, CLI and Activity report historical update success only when apply
succeeds. Force/keep remove or supersede saved searches; no queued continuation has independent installation authority.

## Changing the skills folder

`apply.rs` is the only code that moves or deletes anything in the skills folder. An update goes like this:

```mermaid
stateDiagram-v2
    [*] --> Listed: the live folder can be listed
    [*] --> Held: it cannot (a path too long, no access)
    Listed --> Staged: download into stage-txn, check every hash
    Staged --> Checked: Full check of the files GitHub put there
    Checked --> Held: edited meanwhile
    Checked --> Marked: pending marker saved in state.json
    Marked --> Swapped: old folder renamed out, new one renamed in
    Swapped --> Carried: what the user added moved into the new folder
    Carried --> Audited: old folder checked once more
    Audited --> RolledBack: a late edit slipped in
    Audited --> Done: final record saved, marker cleared
    RolledBack --> Held
    Held --> [*]
    Done --> [*]
```

- The work folder (`.tss-work`) sits **beside** the skills folder, on the same drive. Copilot never sees a half-made
  skill, and the renames are atomic.
- The swap uses renames, so the skills folder never holds half a skill.
- **What the user added moves with the skill.** After the swap, `carry` moves every entry of the old folder that the
  old version did not list into the new folder, one at a time and never replacing anything. Something in the way of a
  file of the new version (the user's file of the same name) stays in the old folder, which then becomes a backup.
  `carry` returns those paths, so an update says `Applied::Displaced` and the engine adds a warning naming them and
  the backup (Activity shows it, and so does `tss`); a recovery that finishes such an update says the same in its
  note. An overwrite says nothing of its own, because it keeps the whole old folder and `resolve` reports that backup.
  A folder that cannot be listed (with Windows long paths off, one of the user's whose path is over 260 characters)
  holds the update before anything is downloaded, since what is in it could not be carried.
- A delete is the same without the download: Full check, marker, rename to `trash-txn`, audit, remove. When the folder
  holds anything else, an empty new version is swapped in instead, so the user's files are carried back and only the
  files GitHub put there go; the folder itself is removed at the end only if it is then empty.
- **A folder is deleted only after it was proven to equal a version the app installed or fully verified and adopted
  from upstream history** (equal as `text.rs` says, so a
  copy that differs only in line endings or blank lines is replaced or deleted like the original), and to hold nothing
  else. Anything else is kept as `backup-<skill>-<txn>` in the work folder, and backups are never deleted
  automatically.
- For Skills transactions, if the app or the computer stops between two steps, `recover` reads the pending marker at
  the next start and finishes or undoes the change, even if its source was removed or changed in settings. It finishes
  an update only when the new folder is a plain folder in place and the old one is still clean; otherwise it moves the
  user's files back (`uncarry`) and puts the old folder back. Tests stop the code at every step, including between two
  carried files, to prove it (`engine_lifecycle`, `apply` tests). Loose-file recovery uses the separate source-identity
  rule below.

### Loose files and reviewed changes

`engine::loose` checks Agents and Instructions sources with the same scheduler, but owns one file at a time.
Before accepting any absence it checks a complete, safe listing at the recorded source and pinned commit.
A refusal or failed lookup is not absence. The empty-listing confirmation is separate from the full local check.
Remote planning and downloads finish before changing files. After a local binding is recorded, a blocked leaf is
held without moving the binding or holding unrelated leaves. Agents use only their root. An old agent subfolder binding remains readable but is never used to sync or recover a file, or reinterpreted as ownership in the root. Instructions still check the alternate layout for that exact name; an ambiguous unbound layout is never selected.

`apply::leaf` stages verified bytes in `.tss-leaf-work` on the destination volume, outside the installed files (in another
destination, `.tss-leaf-work-ID`, which belongs to that destination alone and is never swept by another).
New work requires the directory's owner marker to match its physical identity and the settings home. The journal
and opened file identities authorize only its named live, staged and backup objects. Recovery restores a proven
original or finishes an already proven change; it never installs a stage on its own or sweeps unrelated contents.
At the next writable start, pending leaf work is recovered only when the active source has the same ID, kind,
repository, branch and path as its recorded origin. If the source was removed or rebound, its files, state and work
remain untouched until the original source configuration is restored. Recovery uses the transaction's immutable
destination binding, bounded paths and identity proofs; it does not choose a destination from current settings.
If the change is already committed and the old file cannot be retired, the result reports success with a retained
backup. Atomic settings/state writes flush, publish and clean up their own temporary file through its open handle.
The directories still rely on the caller's Windows permissions.

**Show changes** keeps the evidence for the displayed comparison in memory. A later overwrite must still match
the source, selected upstream file hashes, relevant local byte hashes and presence. The transaction rechecks the
local evidence before publication. A mismatch requires a new comparison and choice; a successful overwrite discards
the comparison, so it cannot authorize a later retry. This does not change the
text comparison rules used for ordinary sync, or make unrelated files part of a comparison.

### Copilot CLI plugins

The plugin lane of a source reads the same complete branch-root listing as its other lanes (see
[Sources and lanes](#sources-and-lanes)), even when the source selects a subfolder, and every downloaded manifest must
match its Git blob hash. `plugins::catalog` selects the entries in the source's folder and records what they declare.
The capabilities shown for a plugin (`inventory::plugin_items`) are the manifest's declared fields together with the
files and folders Copilot loads by convention, so an undeclared one is still shown before approval: MCP servers from
`.mcp.json`, `.github/mcp.json` or `mcp.json`; hooks from `hooks.json`, `hooks/hooks.json` or
`com.github.copilot/hooks/hooks.json`; LSP servers from `lsp.json`, `.github/lsp.json` or
`com.github.copilot/lsp.json` (`catalog::MCP_PATHS`, `HOOK_PATHS`, `LSP_PATHS`); and agents, skills and commands from
files in the default `agents/`, `skills/` and `commands/` folders.
A plugin root that the branch-root `marketplace.json` does not list is shown but never installed
(`catalog::NOT_LISTED`, spike S4 in [spikes/README.md](spikes/README.md)). Without a marketplace at the top of the
branch nothing installs and installed plugins are kept. A preview stops here: it never starts Copilot CLI.
A lane that follows the default branch records the branch it resolved; when the default branch moves to another
branch, the lane asks for fresh approval ("The default branch is now ...; approve this source's plugins again to
follow it") and keeps acting on the branch its record was made for.

A complete check keeps the ETag even if some plugins need attention; `PluginPoll` saves `needs_attention` separately.
A timer poll answered with a 304 starts no process and writes no file. The tray keeps the last rows and choices.
The first timer check per app run for a source with saved attention skips the ETag if its rows have not been rebuilt
in that run. A blocker or a choice that no longer applies clears the ETag and marks an existing source as needing
attention, without changing its last check time or creating a new record. **Sync now**, `tss check` and plugin
choices always check in full. An update held while a plugin was turned off in Copilot can go through once it is on
again at the next full check.

`plugins::plan` takes the catalog, the local record and the native plugin and marketplace lists. It produces status
rows and the actions that are safe to attempt. `apply::plugins` checks the plan against the latest Copilot snapshot:
the one used for planning, or the one taken to verify the previous command. Adopt, Approve and Forget need no new
launch. Cancel stops a running command, but once the runner sees the child exit, a late cancel does not discard its
result. A finished command gets a fresh snapshot for verification; the engine saves state after each verified action.
A timeout stops the remaining actions until the next check. Upstream removal is a status, not an uninstall.
Read-only status uses the local record without launching Copilot.

Production uses `win::copilot` and a bounded process runner; tests inject a fake. Copilot CLI and `gh auth token`
start in their own exe folders with `NoDefaultCurrentDirectoryInExePath=1`. Copilot runs at below-normal priority and with `NO_COLOR=1`;
the app adds no token. Under isolation, `COPILOT_HOME` and `COPILOT_CACHE_HOME` must be separate absolute drive paths,
without a UNC or device prefix or a component containing `~`. Neither may contain the other or overlap the real homes.
The child gets `COPILOT_AUTO_UPDATE=false` only under isolation. The app never writes Copilot's own files.
It proves marketplace origin from both Copilot's marketplace list and `settings.json`; an unknown field in the origin
makes the proof fail and blocks the source. Copilot errors mask tokens, URL credentials, Authorization and Bearer
values, `token=` and `password=` values, and likely hex or base64 runs of 40 or more characters. Ordinary URLs and paths
stay readable when they can be told apart from those long runs.

Consent (name and publisher) lives in the `plugin_sources` namespace in local `state.json`, bound to the
source, marketplace and Copilot home; its approval roots need state format 3. Adding from a preview saves settings first, then records consent from the same
preview. IDs must not overlap any other state record. If the origin, marketplace or Copilot home changes while the
source still lists installed plugins, approval refuses to replace the record. Portable settings carry only the source,
not consent. Plugin records share an ordered name index with the catalog and plan. They use JSON objects on disk,
written in key order and read only if the keys are unique. State formats 2 and 3 refuse unknown top-level keys;
format 1 still ignores them.
The CLI follows a moving branch; the app cannot force it to install the exact commit used to build the catalog.

## Finding edits: quick and full checks

`verify.rs` has two strengths.

```mermaid
flowchart TD
    Start[A managed file] --> Can{Drive can vouch?}
    Can -->|no journal, other journal id, no answer| Hash[Read and hash it]
    Can -->|yes| Same{Fingerprint matches?}
    Same -->|yes| Clean[Clean, nothing read]
    Same -->|no| Hash
    Hash --> Cmp{Same Git hash, or same lines that count?}
    Cmp -->|yes| Learn[Clean: learn the new fingerprint]
    Cmp -->|no| Edited[Edited]
```

- The **fingerprint** is what Windows reports for a file through one handle: file id, size, last-write time, change
  time and the NTFS **USN** (update sequence number). The USN moves on every content change, even when the size and all
  the times are put back, so the quick check finds edits made while the app was not running. The app never reads the
  journal's history, so a journal that wrapped around cannot hide an edit; a re-created journal has a new id, and then
  nothing is trusted.
- The **quick check** is used for status: start-up, a look after the folder changed, and before deciding. When every
  fingerprint matches, it reads no file contents at all.
- The **full check** reads and hashes every file. It runs before any update or delete, because a write through a
  memory-mapped view that was not flushed yet does not move the USN.
- A file that changes while it is being checked counts as edited. When in doubt, a file is edited, never clean.
- A file is compared by its Git hash, and a text file also by the hash of its lines that count (`text::canon`, kept in
  the record as `canon`; empty for a file that is not text or is over 1 MiB, which is compared byte for byte). So
  another size rules a file out at once only when it is not text. Records written by version 0.2 or older have no
  `canon`: such a file is compared byte for byte, and is not vouched for by its fingerprint until a check has read it
  once and learned its `canon` from bytes equal to its Git hash.
- Each skill folder is opened once without following links, and listed through that same handle
  (`win::fs::Folder`, `GetFileInformationByHandleEx`). The first query restarts the listing, so asking twice gives the
  same answer, and "not found" means an empty folder only on that first query; later it is an error, never a complete
  listing. Subfolders are opened by their path, again without following a link at the end of the path, so a folder
  replaced by a link is reported, never followed. A listing only reads names; if a folder higher up is swapped for a
  link while it runs, the names may come from the link's target (a known limit of opening by path).
- "Edited" always means *different from what was recorded*. The other question, *is the folder what GitHub has now*,
  is `verify::compare_owned`, asked only of an edited skill whose upstream changed (see
  [An edit that GitHub has too](#an-edit-that-github-has-too)).

The evidence for this design, including the spikes that measured it, is in [spikes/README.md](spikes/README.md) and the
tests in `tests\downtime.rs`.

## Scheduling

### The app release schedule

`release` asks the official latest stable release endpoint. When installing, each existing executable must match
the role, version, size and SHA-256 digest of its exact official stable release. Both downloads must match the
target release. The updater distinguishes the running build from the files on disk. Status and check report
both versions when they differ and do not write anything. Only an explicit install can repair a mismatch,
after replication has finished and only if the target is no older than either file. Scheduled and on-Quit
installs do not repair a mixed pair.

Each metadata request starts without a token. Only after GitHub limits it does the updater retry the same URL
once, using the token saved in Windows Credential Manager or, if none is saved, `gh auth token`. The bearer is
sent only to `https://api.github.com` on port 443. Metadata redirects are rejected; downloads and their allowed
redirects never carry a token. Both answers go through the same validation: for the latest release, a draft,
prerelease or version that is not newer yields no offer, and only a newer stable release needs asset checks.
If the retry is unavailable or fails, the updater keeps the original rate-limit error and wait time. Metadata,
token lookup, redirects and both downloads share a 90-second deadline. The skill client's redirect and token
rules do not change.

`update_clock` lives in the machine-local settings home, separate from preferences, skill timestamps and the
ownership record. The tray uses the earlier app or skill deadline on the **existing** timer. A release request,
verification and replacement all use the same serialized worker as skills, with separate failure/backoff state.
Queued automatic work reloads the active preferences. A preference change revokes a pending pair; no settings
or timing file is a deferred instruction to install code.

`replacement` coordinates writers at the executable folder, not the settings home, and rechecks the installed
versions and digests there. A mixed-pair install also rechecks the identities verified before download. Staging,
backups and the shared receipt use the installation volume. A separate witness in the initiating settings home
corroborates local recovery, which never installs a staged executable. If both live files are present, detached
replica artifacts can be left in place and a fresh install can use work names scoped to the current folder's
identity. A copied receipt is not replayed; invalid local evidence or an I/O error blocks the update. Neither
record authorizes a future install or permits deleting an unproven backup.

An on-Quit pair is held only in worker memory (at most two 8 MiB payloads). Explicit Quit drains current work and
requires successful settings saves and an engine flush. Its two-second drain is a limit on starting new work,
not a promise to terminate an already active filesystem transaction in two seconds. Session end revokes an
uncommitted install. A filesystem lock coordinates one physical
directory, not independent cloud replicas: use one writer and allow replication to finish before using another PC.

Only two installs start a program afterwards: **Install now** in the tray and a scheduled Immediate install whose
preferences are still current. Each must really have replaced the pair. Then `replacement::verified_tray` opens the
new `tiny-skill-sync.exe` and its folder without delete sharing, and compares the file's SHA-256 with the release
digest. The tray starts that held file (`win::proc::start`: no inherited handles, the same environment and current
folder, so `TSS_HOME` and `TSS_SKILLS_DIR` carry over) with `--restarted`, or `--restarted-open` when its window was
open, and quits the normal way. The proof relies on the volume enforcing the held handle's share modes. The new copy
waits up to 120 s on the single-instance mutex, which the old one holds until its process ends, so it cannot take
over early. Quit, `--quit`, an On-Quit install, sign-out, a `WM_CLOSE` to the tray, a failed or unneeded install, a
stale schedule, an app clock that could not be saved and `tss update install` start nothing. A restart waits while a
question, the tray menu or a sign-out (`WM_QUERYENDSESSION` until `WM_ENDSESSION`) is pending. After the start, the
UI thread waits one second to see that the new copy keeps running, and the window does not answer meanwhile. If the
new file cannot be proven or started, or it stops within that second, the old tray keeps running and says why. A
Quit, a close or a sign-out that arrives during that second, or while the old tray finishes quitting, stops the new
copy, which is still waiting for the mutex, so the app stays closed. Only a `--quit` in the fraction of a second
between the old tray's window going and the new one's appearing finds no tray to close. `--restarted` and
`--restarted-open` only choose the first status line and whether the window opens; they grant nothing. The new
tray's status line says it restarted once its first look at the skills folder is done. Debug builds only have tray
commands 1098 and 1099, which fake such an install with a right or wrong digest for `scripts\relaunch-smoke.ps1`.

### The skill schedule

`scheduler.rs` is pure: the time is passed in.

- A repository that was never checked is due now; otherwise one interval after its last successful check (so
  restarting the app causes no extra requests). That holds for a lane without a record too: its last check comes from
  `state.json`'s `lane_polls`.
- Except: a repository without an ETag (its last check held something, or a choice about one of its skills was made)
  is checked once in each run of the app, as soon as the app sees it so, usually straight after start. What a check
  held is known only to the run that found it, so without this the window would show no rows for those skills until
  the next interval. That is at most one request per run for each such repository (`Schedule::checked`). A plugins
  lane waiting for approval counts as holding something: its rows are rebuilt the same way, once per run.
- After a failure: 5 minutes, then 10, 20, 40 and so on, never later than the repository's own interval. A rate limit
  waits for the time GitHub named.
- Nothing runs more often than every 5 minutes. A month is a calendar month, clamped to the end of a shorter month.
- Active historical work is the exception: a bounded slice every 30 seconds, with normal failure backoff and saved
  rate-limit waits. Paused and completed searches use the ordinary repository interval.
- A last-check time in the future (the clock was set back) counts as now.
- The tray re-plans the timer when the clock changes (`WM_TIMECHANGE`) and when the computer wakes from sleep.

## Files on disk

```mermaid
flowchart TD
    Home["%LOCALAPPDATA%\tiny-skill-sync"] --> Config[config.json: what you set]
    Home --> StateFile[state.json: what the app owns]
    Home --> LockFile[engine.lock: one worker at a time]
    Home --> Seen[seen.json: what each source held, for display]
    Exe["Executable folder (shared, optional)"] --> Settings[tiny-skill-sync.settings.json]
    Exe --> Sources[tiny-skill-sync.sources.json]
    Parent["%USERPROFILE%\.copilot"] --> Skills[skills: only skill folders]
    Parent --> Work[.tss-work: stage, old, trash, backups]
```

- In local mode, `config.json` is meant to be read and edited by hand. The tray reloads it when it changes.
- Portable mode is selected when either companion file exists beside the executable. `portable.rs` merges the two
  versioned portions into the existing `Config` model; a missing portion uses defaults, while a malformed or
  unsupported present file is an error. `tss portable` exports local settings into both files and refuses to replace
  either existing file.
- Companion files are read and written on the worker, without a new notification handle. The app reloads them before a
  portable poll or explicit check and when the window opens. Saves compare the changed portion with the version last
  loaded and write only that portion; separate files are not a cross-file transaction, so simultaneous writers are
  unsupported.
- `config.json` and the portable sources file are written in format 3: global `types`, `include_repo_items` and
  `ignore_folders`, then the sources with their own overrides (`types`, `include_repo_items`, `ignore_add`,
  `ignore_allow`) and `lanes`. Formats 1 and 2 are migrated on load (`sources::migrate_legacy`): each typed entry
  becomes a source with only its type on (a missing `kind` is Skills) and its old ID as that lane's ID; entries with
  the same location, token, interval and enabled state and different types merge into one source. Lane IDs are
  derived from the settings file alone (see [Sources and lanes](#sources-and-lanes)); a file without `version` that
  holds `sources` or `global` is refused rather than read as an empty format 1 file. Plugin approval is never inferred.
  Saving the first destination choice (see [Destinations](#destinations)) moves these files to format 4 and the
  portable settings file to format 2; a file nobody changed that way stays in the old format, byte for byte.
- Every destination other than Copilot has its own record, `state-ID.json`, in the settings home, written in the same
  way as `state.json` and read by nothing else, and its own work folders beside its roots (`.tss-work-ID`,
  `.tss-leaf-work-ID`). Copilot's `state.json`, `.tss-work` and `.tss-leaf-work` are exactly as before.
- `state.json` is written in the oldest format that holds everything in it (`State::wire_version`): format 1 for
  skills only, 2 with loose-file or plugin records, 3 once it holds plugin approval roots or lane poll data
  (`lane_polls`). A file below format 3 that contains those fields is refused, so an older app never drops them.
  Binding, loose-file ownership, plugin approvals, `seen.json` and the window's splitter width stay local, not in
  portable files.
  The portable settings file (`tiny-skill-sync.settings.json`) stays format 1.
- `state.json`, `engine.lock`, window size, the startup-offer marker, mutex and saved token stay per machine. Shared
  repository records include their enabled state and interval. A missing shared repository becomes an orphan in the
  local ownership record; it is not a request to delete its skills.
- `win::cred` keeps the app's token in Windows Credential Manager, never in settings or state. `TSS_NO_SAVED_TOKEN`
  blocks all saved-token reads and prevents writing or deleting the real entry. Direct writes and deletes of test
  entries are still allowed.
- The wizard only saves the environment variable's **name** (`token_env`) in local `config.json`, even in portable
  mode. A missing or invalid name means `GITHUB_TOKEN`; the default is omitted when saved. A successful environment
  sign-in saves the token first, then the name under the local settings lock. If the second write fails, the wizard
  reports it. The app's draft check and the engine's settings check before a change ignore only `token_env`
  (`Config::same_except_token_env`), so remembering the name alone doesn't interrupt either job.
- The default skills folder is resolved from each machine's `%USERPROFILE%`. Portable `skills_dir` values may contain
  environment variables; a folder shared by machines is unsupported because each machine keeps its own ownership
  record and can otherwise race while changing the same skills.
- `state.json` holds, per repository: the ETag of the last fully applied listing, the last check time, whether the last
  listing had no skills in it at all, the "keep mine" list, and per owned skill its commit, its files (path, Git blob
  hash, size, fingerprint, and `canon`, the hash of the lines that count), when the app last installed, updated or took
  over the skill (`updated`, only ever shown; an older record has none until the skill's next update) and an optional
  pending marker. It also
  keeps resumable historical searches and their local evidence (above). It is written
  only when something changed, through a temporary file and a rename. A damaged one is kept as `state.json.damaged-*`;
  one written by a newer version is not touched.
- `state.json` also names the skills folder its records describe (`skills_dir`). Every call compares it with the folder
  in use before it reads a fingerprint or sorts out an interrupted change (`State::follow_folder`). On a change the
  records are set aside under the old folder's name (`set_aside`, the last four folders), and the new folder's own
  records from an earlier visit, or empty ones, take their place, so the old folder is never touched and its unfinished
  changes are never replayed in the new one. Only calls that report warnings take in such a change: start-up and check
  record it, and a read-only look (`tss status`) only reports it. The others (`resolve`, `remove_repo`, `flush`) leave
  the file alone and ask for a check first. `sweep` waits
  while a set-aside record holds an unfinished change, because two skills folders can share a work folder.
- `engine.lock` stops the tray and `tss` from working at the same time; the loser is told to try again.
- `.tss-settings.lock` (beside the executables in portable mode, in the settings home otherwise) keeps settings
  writers apart: it is held while a writer re-reads, decides and replaces a settings file. A check takes it before its
  first change (`Session::authorize`) and, because another computer may hold it briefly while saving the shared
  files, waits up to 10 seconds for it (`config::settings_write_lock_within` with `engine::SETTINGS_LOCK_WAIT`)
  instead of failing at once. Window and `tss` settings saves and `tss portable` use `config::settings_write_lock`,
  which does not wait: a busy lock fails the save with "cannot lock settings ... try again". A 304 never takes it.
  Cooperating writers must see the same folder; separately synchronised cloud copies do not share a lock.
- `seen.json` (local, beside `state.json`, format 1) is the display cache described in
  [Sources and lanes](#sources-and-lanes). It never travels with portable settings and nothing is decided from it.
- The app keeps nothing inside the skills folder, so Copilot only ever sees skill folders. The same holds in every
  other destination's folders.

## The tray and the window

`board.rs` turns the engine's reports into what you see: a level per skill (fine, needs attention, error), a line of
text, and the buttons that make sense. It is pure, so every sentence and button is tested. The newest news about a
skill wins; a failed check or a 304 says nothing new about the skills, so the last real rows stay. A repository whose
last listing had no skills in it says "No skills found". That comes from the record, not from an empty list of rows,
because after a restart a repository whose skills were all held or skipped has no rows either. A check of the disk
(`note_verify`) changes only the rows of the lanes it walked (`VerifyReport.lanes`), so a type that is off keeps its
"Sync off" rows. A source whose listing (or saved summary) holds only items of types that are off is "Sync off", not
"Nothing found" (`worst_of`).

The board above is Copilot's copy. Each other destination (Claude Code, Codex, a custom one) has a board of its own in `Board` (`CopyBoard`), fed the same way from the same answers: `note_copy_verify` and `note_copy_sync` take each report's `of_destination` part, and after every job `note_copy_records` takes that destination's last check, kept skills and facts (`Done.copy_records`, which skips lanes that neither deliver to a destination nor have a record there, and does nothing with Copilot only). A destination whose folder could not be looked at (`CopyVerify.unavailable`) makes its lanes say "Codex could not be checked", and each of its copies reads "Codex could not be checked. Its folder is missing." with no actions, and needs attention; if the destination is off for the source, it says neither. Removing a source forgets its lanes on every board, and a change of settings drops the boards of destinations that no longer exist (`retain_destinations`). A skills, agents or instructions lane with at least one other destination's copy loaded shows one grouped row per skill or file (merged by folded name, so an item found in only one destination still gets a row): `Row.copies` lists Copilot first, then the destinations in the settings' order, each with its own status, actions and witness (`copy_witness`: the lane, the destination and its folder setting for the lane's type, such as a custom destination's Agents folder). Only a custom destination with a folder for agents or instructions can hold such a copy; plugins never have copies. A lane with no other copy, or whose source is paused, keeps the plain Copilot rows exactly as before. A copy in a destination switched off for the source is shown as "This destination is off for this source; what is there is left as it is.", with no actions or Preview, and never raises the health. That destination is not looked at, so its copies are listed from its record alone (`Board::recorded_rows`: each item in its facts and each one kept as the user's), whatever this session saw, and they read the same after a restart. The record does not say whether GitHub still lists an item, so such a copy adds no GitHub link to its row. A problem in any other copy counts like one in Copilot's: the row, the lane, the source and the tray say it needs attention, and the band's title names the destination (`grouped_hero_text`: "Codex: alpha was edited locally. The other destinations are up to date.").

The app draws its Win32 windows (`src\win\ui\`) without dialog templates or a UI library. The custom destination
editor shows the native Windows folder picker from a separate copy of the program (see `destination_dialog.rs` below).

- **`control.rs`** has one window class for every kind of control (button, skill row, switch, choice, list, entry in the
  repository list, label) and one for a panel, which holds controls, scrolls them and draws what is behind them (cards,
  dividers, icons, plain text). A page is a `Surface`: its items, each a real child window with an id and the text it
  shows (so the tests find them), and its decorations. `set` matches a new surface with the controls already there by
  id, so the focus, the hover and the scroll position survive a refresh. A window costs about 0.15 ms to make, so only
  the controls within about two screens of what is shown are made initially (`NEAR`); the others are made as the page scrolls to
  them, or when the window asks for one by id (`child`). 463 skills open in about 43 ms; with a control made for every
  row it took 125 ms. The controls of a page never overlap: they are sibling windows that do not clip each other, so a
  control that paints again by itself (under the mouse, on a click) would draw over the part of a neighbour it covers.
  The `page.rs` tests and the e2e layout check enforce this. A skill row draws its action icons after the measured
  name, sharing their rectangles with hit testing. A section header likewise draws its warning after its measured
  title (the pure `section_parts` in `control.rs`). The focused row also offers a native menu with the command names.
  After the popup returns, the window looks up the repository and skill again before acting: a refresh can reorder
  the rows or remove a command while the menu is open. Keyboard focus returns by skill identity rather than by the
  old row index.
  Navigation entries paint their full width. For a source's page, the `Surface` also lists the areas that light up (`row_bands`, in order and never overlapping): one per item row, with its expanded details, and one per section header. A plain row is one 44-DIP control that is exactly its area, so its content is centred in what lights up. Each area carries the radius of its two ends: the first and last row of a card follow the card's rounded corners, and the others are square where they meet the next row (`RowBand::corners_of` gives a control only the corners it reaches, so a pressed row is as round as a lit one). The panel paints the one hover background behind every control in the area; crossing from the heading to an action changes the action under the pointer, not the row highlight or click targets. Only the old and new area bounds need repainting.
- **`paint.rs`** draws each paint into one off-screen bitmap and copies it to the screen at once, so nothing flickers.
  Rounded boxes are anti-aliased by hand (GDI cannot); text is drawn by GDI with ClearType. Positions are in DIPs and
  become pixels at the window's DPI. A control has no background of its own: it asks its parent to draw what is under
  it into the same bitmap (`WM_PAINTBG`), so its corners blend with the card beneath. In the header, `Deco::BandPrint`
  draws five overlapping mountain layers against a flat sky. Each ridge has its own peaks and slopes. The picture
  is positioned relative to the band, not to the control being repainted, so the ridges line up behind the controls.
  Text in a clear ink is not drawn.
- **`theme.rs`** holds the Windows 11 light and dark colours and the high contrast colours. It follows the app mode the
  user chose in Windows (`AppsUseLightTheme`) and the accent colour, as the seven shades Windows derives from it
  (`Explorer\Accent\AccentPalette`). `TSS_THEME=dark` or `light` and `TSS_ACCENT` (seven `RRGGBB` shades separated by
  commas, lightest first) override them, for screenshots. The window reads both again whenever Windows says a setting
  or the theme changed, and repaints only when one did. The title bar and menus are asked to match through DWM and
  uxtheme, both loaded only when a window opens. The title bar keeps the window background (`Bg`).
  In the band, the sky is solid white in light mode and solid black in dark mode. The mountains take their shades
  from the Windows accent. In dark mode, blue and other accents use brighter, more vivid shades.
  **Sync now** uses the Windows accent, with distinct hover and pressed shades and a focus ring in its lettering colour.
  The header text and the choices in Show changes stay neutral. The status logo keeps the tray's colour and fill, not the accent.
  In Windows high contrast the band uses Window with a WindowText line, without mountains; its primary buttons use
  Highlight and HighlightText.
  On the pages, buttons, switches and links still use the accent colours (`Accent`, `AccentText`, `OnAccent`).
  There the palette targets 3:1 for buttons and 4.5:1 for links, including on hovered or selected rows.
  The check-dot is a soft mid-green disc (a muted sage in dark mode) with a thin edge: its check reads 3:1 on the
  disc, and the disc or its edge reads 3:1 on the pages and under hovered or selected rows (`Tone::dot`, `dot_ink`,
  `dot_edge`; `paint::dot` draws the edge and the ink). `Role::Ok` stays the ink for words that say "ok", not for the dot.
- **`page.rs`** builds every page as a `Surface` from what the app knows. It calls no Windows function (text is
  measured through a `Fit` the window passes in), so every layout and sentence is tested without a screen.
- A saved source and an unsaved location preview use the same source-page renderer. Preview settings remain editable,
  while rows contain only discovered GitHub facts, detected counts and validated remote paths, never local status or
  repair actions. The worker packages each discovery with its page projection in an immutable snapshot; the window
  reuses that projection for type, interval and enabled edits. Repository-specific-item inclusion and folder-rule edits
  trigger a new discovery, retaining the old snapshot while it refreshes. Keep in sync starts off; the main Add action
  saves the source and starts its check, while plugin approval remains a separate explicit choice. Each section header
  shows a chevron, an icon, then its title. Type sections show detected counts, including zero and Sync off, and
  their section text spells out the count, type state and expanded/collapsed state. A collapsed type that is on and
  has something needing the user (an item needing attention or a plugin awaiting approval, as on its chip in the
  sources list) shows a warning after its title, and its section text adds "Needs your attention." Every section keeps the same 56-DIP header card and inset hover area when opened. Text is laid out with the closed hints even when they are not drawn, so a narrow caption cannot move the title. The saved source and preview pages reserve the scroll bar's width. If collapsing a visible header would otherwise scroll it out from under the pointer, the panel keeps its offset; any extra space below the last row disappears as the user scrolls back.
  Each type's header also holds an On/Off switch at its right end. It is the same setting as the type's choice in **What to sync**: `page::type_switch` gives the same `SourceEdit::Type(kind, Some(on))` as choosing On or Off there, and both controls are built from the one snapshot after the edit, so they cannot disagree. It is as editable as the list (not while a preview is being read or saved). A saved source's interval card also holds the source's **Sync now** (one row when wide, beside the interval or on a row of its own when narrow; where a long default leaves the label and the list no room side by side, the list goes under its label, as in Settings); a preview has none.
- **`window.rs`** is the main window: the header band at the top, the repositories down the left, the page on the
  right. The main view, **Show changes** and **Preview** share a 90-DIP band (`HERO_H` in `page.rs`), up from
  72 DIPs without enlarging the controls. Both `page::backdrop` and `page::diff_backdrop` draw `page::band` in the
  window's background layer, behind the header controls.
  "Show changes" turns the whole window into the differences of one skill until Back (or Esc); the worker reads them
  with `engine::diff`, which only reads, and `diff.rs` lines them up from this PC (`−`) to GitHub (`+`), so they read
  as what taking GitHub's version would do. Only upstream's files and the files the record says this repository put
  there are compared; files the user added are never read or shown. "Preview" uses the same view (`DiffView.preview`)
  with nothing to choose: `engine::preview` asks GitHub nothing, reads only the files the record lists through
  `win::fs` on the worker, with the same size limits, and `diff::whole` shows each one whole with one column of line
  numbers. Source-section collapse choices live in UI memory per source until the app exits, not in settings; choices
  made in a draft carry over when that source is saved. The window is made when opened and destroyed when
  closed (its fonts and bitmap released, the memory trimmed), so it costs nothing while closed. Its size is saved in
  `window.txt` when you finish resizing it.
- **The same splitter resizes the list on the left** in the main and diff views. Its own strip separates the panes;
  it captures the mouse while dragged and is also a Tab stop named "Resize list". The layout keeps at least 160 DIPs
  for the list and, when there is room, 360 for the page. The arrow keys move it 8 DIPs (32 with Shift), Home and End
  to the narrowest and widest list (`page::width_after_key`). A drag or resize key saves the preferred list width as the
  third number in `window.txt`; a smaller window limits what is shown without changing that preference. The cards,
  headers and contents use the same `DiffLayout`. Selection, opened unchanged lines and scroll positions survive
  the resize. The divider is a thin full-height line, without a grip. Hover or drag highlights the full line, and keyboard focus outlines it. Hovering never changes the pane widths and the splitter adds no timer.
- **`dialogs.rs`** asks questions in a small modal window drawn the same way, with a native edit box for typing.
  The client fits the monitor's work area after allowing for the frame. The panel scrolls to show the rest of the
  question and brings the focused control into view. It is not `TaskDialogIndirect`, which lives only in comctl32
  version 6; the test executables do not load that, so importing it would stop them from starting.
- **`destination_dialog.rs`** uses the same frame for custom destinations. Enter activates the focused button or
  switch, or saves from the frame or name field. Save refusals stay in the dialog and wrap like other long messages.
  **Folders…** opens it showing the destination's problem, if it has one (`destination_form::Request::open`), until a
  field changes; Save stays enabled so the fix can be saved. A missing name or folder is a hint in secondary text, and
  only a refusal, a problem or a name clash uses error ink. Every message passes through `printable` first.
  Like a dialog box, it remembers which control had the keyboard when it stops being the active window and gives it
  back when it is active again (`WM_ACTIVATE`); otherwise Windows gives the keyboard to the frame, where Enter saves.
- **The folder picker** (`win::folder_pick`) runs in a copy of the tray exe started with
  `--choose-folder <owner window> <title>`. Windows' picker loads code that stays loaded: in the tray it kept about
  400 handles and 8.5 MB of private memory, and threads that kept waking the idle app. The copy takes all that with it when it
  ends. The tray disables the dialog, starts the copy with only an output pipe, in a job that ends it if the tray goes
  (what it starts may leave the job), and keeps handling its own messages while it waits on the copy's process. The
  copy enables the dialog again, shows the picker with the dialog as its owner, writes the answer to the pipe as UTF-16 and
  exits: 0 with the chosen folder, 1 for Cancel, 2 with a message for the user (at most 512 UTF-16 units; a longer one
  reads as the picker having stopped), 3 when it could not write its answer.
  A tray started before an update replaced its exe starts the newer copy, so the flag, its arguments and these codes
  never change meaning. Quit with the picker open cancels the dialog, which ends the copy (that reads as Cancel), and
  quits once the dialog has closed; it does not keep sending Cancel while the picker is open.
- **`github_auth_wizard.rs`** runs the modal GitHub sign-in window using the same frame and controls. It renders
  the pure view through `Question`, `Surface` and `control::set`, and runs effects after releasing the UI borrow.
  A dialog has one active ticket. Its short-lived detection and probe workers use a single reply slot. Back,
  Cancel and close cancel the matching session or worker, discard stale replies and prevent a new write. Closing
  waits only for a write already in progress, not for a helper or a probe. Tab skips disabled ways, Space selects
  the focused way, and Enter selects it and opens its page. When opened by a button, the wizard moves focus from
  **Check again** to the selected way after detection. When it opens by itself, focus stays on **Check again**, so
  Enter only checks again. On the GitHub CLI pages, focus moves to the main button when it becomes available. If a
  pasted token is rejected, the wizard returns displaced focus to the token box. These delayed moves are skipped
  if the user navigates or clicks while waiting. The wizard opens only HTTPS links to `github.com`.
- **The icons** are the logo, which `logo.rs` describes as three shapes in a square from -1 to 1: a rounded tile, two
  sync arrows (a circle cut to two arcs, a round tail, a triangle head) and a four-point spark (four parabolas through
  the centre). `logo::draw` decides each pixel from 16 samples (4 by 4) inside or outside the shapes, so the edges are
  smooth at any size, and gives straight-alpha pixels, which `tray::icon` copies into a 32-bit icon. Nothing is scaled:
  each icon is drawn at the exact size Windows asks for. The tray draws the icon at the small-icon size of the
  taskbar's DPI, one picture per `Health` made the first time it is shown (solid green, amber or red, or hollow blue
  or grey: the colour says how things are), and draws them again when the display or its scale changes
  (`tray::rescale`, on `WM_DISPLAYCHANGE`, `WM_DPICHANGED`, `WM_SETTINGCHANGE` and `TaskbarCreated`). The window
  band's status mark uses that same `App::health` and `tray::look`, through `Deco::Logo` and `tray::icon`;
  `paint` caches the icons at the window's scale and releases them when the window closes. The window
  draws its big and small icons at its own DPI when it opens and when it moves to a screen with another scale. The
  drawing uses no trigonometry (the arrows' directions are written out as numbers, checked by a test): with `atan2`,
  `sin` and `cos` the tray exe was 16 KB larger. The files in `assets\` are made from the same code by a test-only PNG and
  ICO writer (`src\logo\files.rs`): `logo.svg`, `logo-16.png` to `logo-256.png`, `favicon.ico` (16, 32 and 48) and
  `tiny-skill-sync.ico` (16 to 256), which `build.rs` puts into both exes as their icon (about 13 KB). A test fails
  when a file there is not what the code draws; `scripts\dev.ps1 logo` writes them again.

A window procedure can be entered again while it runs (a control notifies its parent from inside the call that changed
it). So the UI state lives in thread-local `RefCell`s borrowed only with `try_borrow_mut`, and no borrow is held across a
call that runs a message loop (a question, the tray menu, `DestroyWindow`).

The main header (`page::hero`) holds the tray status logo, a title, the line under it, a row of four type tiles and
**Sync now**. The logo shows the app's health; the check-dots in the list show the status of individual entries. The
tiles are small rounded squares, one each for skills, agents, instructions and plugins (`kind_glyph`, in that order),
just left of **Sync now**: 32 DIPs square, 8 apart, ending 16 DIPs from the button. They are decorations, not
controls. They show only where the longer of the title and the line under it still ends 16 DIPs before the first tile;
otherwise the row is left out and the words keep the room. Show changes and Preview have no tiles.

The band's title says how everything is in one line, the worst first: a problem of the app, sources that can't be read,
items that need you, sources that need you, the first check still to come, or all up to date. The line under it says
where, when the last check was, and when the next one is (`page::hero_of`). It counts sources, not lanes: it takes the
snapshot's `SourceView`s, so the four types of one source count once, and it says "items" instead of "skills" when
more than one type is present (`board::item_nouns`). When every type found is off, nothing is counted as up to date:
it says "Nothing is being synced" in the calm tone. While the app works, or just after it told you something, that
line says so instead. After a check you asked for, it is `summary` in `app.rs`: a failed check puts the reason first,
and a check that found nothing new says "Checked: nothing new on GitHub" unless all is well. Each sentence names only
the types of the lanes it is about (`item_nouns` over the lanes that need you, found nothing, or changed), so a source
whose skills alone changed says "skills were updated". Each skill header paints only its name, actions and status
(`control::row_status`): a synced row, "Up to date" or "Installed" with the check as its mark, draws the source list's
check-dot and no word; other statuses keep their word in a pill. Plugin rows reuse these two tags, so they follow the
same rule. The tooltip of a check-dot row starts with its tag, since the dot has no word, and the row's window text
still says the tag. Its window text also carries the explanation (`Row.text`, `board.rs`) and known facts for the row
tooltip, whether open or closed; hovering an action shows that action's tooltip instead. A source entry in the list on
the left uses the same tooltip for its whole window text (`page::nav_name`), which its painted line may cut short.
`page::source_entry` keeps every source on one 36-DIP navigation row (`ENTRY_H`). The list starts directly with the first source, or Add source if empty. The repository is in strong type with its owner dimmed in front ("owner/"); the owner shortens, then goes, and the repository is cut last. Alongside are small rounded count chips, one per type (icon and count): a chip
whose type needs the user is amber with a warning sign, and a type that does not sync has no fill and is muted. Chips
that cannot fit become a "+N" chip, amber when a hidden type needs the user. The status word at the right appears only when needed and when it fits alongside the name and counts or overflow chip. The status mark is centred vertically, and the selected entry keeps its accent bar. Hover and
selection are drawn by one routine shared with the Add source, Activity and Settings rows. The full location, types
and status remain in the window text and tooltip.
Only attention/error rows with resolution choices expand. Routine commands remain beside the name even while
those choices are open. The facts (`Row.facts`) come from the record after every job
(`engine::facts`, which reads nothing from disk) and are worded by `board::facts_text`; a plain row ("Up to date",
"Installed") that has them leaves out its sentence, which says no more than its tag. A skill that needs you starts
open. Each skill has 16 ids (`page::id::STRIDE`): its row, its parts and its buttons, so `page::hit` tells the skill and
the button from the id alone. The links name the repository's branch, or `HEAD` when none is set (`github::web_url`).
Text that came from a repository passes through `printable` before it is shown, so a name cannot carry
control or text-direction characters.

A grouped row lists every copy with its own mark and a short line ("Copilot: Up to date", "Codex: Edited on this PC · update held"; `CopyRow::line`), and its own tag names the copy that needs attention ("Codex · update held"). When none does, the tag says "All 3 up to date" or names the destinations that are off for the source ("Up to date; Codex is off for this source", or only "Codex is off for this source" when every copy is in one; `page::grouped_tag`). The open card then explains one copy in full, under "These choices affect only the Codex copy of alpha.", and its buttons name that copy when it is not Copilot's ("Use GitHub for Codex", "Keep Codex copy", as in the comparison). When more than one copy has choices, a **Copy to repair** list (part 13, `id::COPY_PART`), with that caption above it, picks the copy; it starts on the first copy that needs attention (`page::copy_target`). The window keeps the choice per row (`Win.selected_copies`, by the row's key) until the page changes, and drops it when the row no longer shows that copy. A row the user opened or closed keeps that state only while its default does (`page::open_key`), so a closed row does not open again when its state changes. Every action on a grouped row (Show changes, Use the GitHub version, Keep my version, Manage again, Delete them) is sent as a job for that one copy: `Job::Resolve`, `Job::Diff` and `Job::DeleteGone` carry an `app::CopyRef` (the destination ID and, for a destination other than Copilot, the witness the row showed). Before acting, the window looks the copy up again and acts only if it still offers that action; the **Delete them** question names the copy. On the worker, `CopyRef::still_same` compares the witness with the settings the job runs with, and checks that the source still delivers the lane's type to that destination. If the destination's folder setting changed, the job is refused with "The Codex folder changed after this was shown. Look at the skill again." ("agent" or "instruction file" for those lanes); if the destination was switched off for the source, with "Codex is off for this source now. Nothing was changed."; either way nothing is changed. The worker then calls the engine's per-destination methods (`resolve_at`, `diff_at`, `preview_at`), and **Delete them** confirms the empty listing for that destination alone (`SyncOptions.confirm_destination`). Show changes names the destination for a copy other than Copilot's (in the line under the skill's name, also while it loads, and as "Only in Codex"; `DiffView.destination_name`), and its answer is shown only for the copy it was asked about. Open folder, Copy path and Preview on a grouped row read one copy (`page::folder_copy`): the one chosen in **Copy to repair**, else the first that needs attention, else the first, of the copies whose folder should be there. Their icons' tooltips and menu entries name it ("Open Codex folder", "Copy Codex path", "Preview Codex copy"; `Look::Row.copy`, `RowCmd::label_for`), while a plain row keeps "Open folder". Copilot's copy opens the same folder as a plain row; another copy's folder is the one the worker uses for that destination (`shell::destination_root`, which calls `Paths::destination_root`), and when it can't be found the status line says why. The commands are left out when no copy has a folder, and Preview when the copy they read can't be previewed (for example when it is off for the source). A grouped agent or instruction row offers only Preview, like a plain one: a file has no folder of its own to open or copy. Copy GitHub link and Open on GitHub are offered as on a plain row of the same type. After a choice, focus returns to the row by its name, not its old position.

## Start with Windows

Windows starts the app at sign-in from one `REG_SZ` value, `Tiny Skill Sync`, under the user's
`HKCU\Software\Microsoft\Windows\CurrentVersion\Run` key: `"<path of tiny-skill-sync.exe>" --background`. Windows reads
that key once the desktop is up, at a low priority and after a delay of its own. Task Manager's Startup apps page and
Settings > Apps > Startup switch an entry off with a binary value of the same name under
`...\Explorer\StartupApproved\Run`, whose first byte is odd then.

`autostart.rs` decides, and is pure. `Startup::decide` turns the entry and that mark into one of five states: off, on,
switched off in Windows (the app's own entry with an odd mark), another copy (the entry starts an exe at another
path) and too long. The entry is matched by the program it starts, found the way Windows finds it (`program`), with
no case and in either form of this exe's path. `win\autorun.rs` reads and writes the registry:

- It reads only when the Settings page is shown, before the one-time per-machine offer after the first repository is
  added or first shared repositories are opened, and in `tss startup`. Never at start or on a timer.
- It writes only when the user turns the switch, accepts the offer or runs `tss startup on|off`, and never puts back
  an entry the user deleted or switched off. Turning it on writes the entry and deletes Windows' mark; turning it off
  deletes both, but only when the entry starts this copy.
- Windows starts no command over 260 characters from the `Run` key (`MAX_COMMAND`), so the entry names the exe by its
  long path when the command fits (a path of at most 245 characters), else by its short (8.3) path from
  `GetShortPathNameW`. When neither fits, the state is too long and the switch is greyed out. The `\\?\` prefix is
  never written.
- When a running copy resolves to a UNC network path, `win\autorun.rs` prefers that path for the startup entry and
  `build.rs` links both executables with `/SWAPRUN:NET`. This permits Windows to load the image from a network share;
  it does not make an unavailable share or an unsynced OneDrive file available at sign-in.
- A copy with an app folder of its own (`TSS_HOME`: the scripts and tests) keeps its entry and mark under
  `HKCU\Software\tiny-skill-sync-test\<instance>\`, which Windows never reads. `Keys::allowed` and `autorun::guard`
  refuse to write any other key, and refuse Windows' own keys from the tests and from such a copy whatever keys it is
  handed. `scripts\dev.ps1 clean` deletes `HKCU\Software\tiny-skill-sync-test`.

`--background` is all a start at sign-in changes: no window (unless settings can't be read, which the window
says), the 30-second wait described in [Threads and waking up](#threads-and-waking-up), and a second start while a copy
runs ends at once with 0 instead of opening that copy's window. `build.rs` writes a version resource into both exes
(about 1 KiB), so Task Manager names the entry "Tiny Skill Sync" rather than the exe's file name, and the logo as their
icon (`RT_ICON` and `RT_GROUP_ICON` from `assets\tiny-skill-sync.ico`), so Settings, Explorer and a taskbar pin show it.

## Measuring

When `TSS_BENCH_REPORT` names a file, the tray app appends timing marks to it (`src\win\ui\bench.rs`): the tray icon
shown, each finished job (with how long it took), the window painted, quit and exit. `scripts\bench.ps1` reads the marks together with Windows' process counters and compares them with the
budgets. Without the variable, nothing is written. `scripts\e2e.ps1` and `scripts\soak.ps1` read the same marks to know
when a job has finished; the first also reads and drives the real windows with Win32 messages and measures whether
text fits (`scripts\e2e-lib.ps1`). See [CONTRIBUTING.md](CONTRIBUTING.md#live-end-to-end-runs).

## Where to change what

| To change... | Look in |
| --- | --- |
| Which folders count as skills, agents, instructions or plugins, and the folder rules | `inventory.rs` (then `tree.rs` for one lane's items) |
| Source settings, type switches and migration of older settings | `sources.rs`, `config.rs`, `portable.rs` |
| Destinations: which places a source reaches, their folders, records and overlap rules | `destination.rs` (rules), `engine\roots.rs` (validating the roots), `engine.rs` (`load_slots`, `Session::at`), `engine\root.rs` (the per-destination run) |
| What is installed, updated, deleted or held | `reconcile.rs` (and its tests first) |
| How a change is made on disk | `apply.rs` |
| How edits are found | `verify.rs`, `win\fs.rs` |
| Requests to GitHub | `github.rs`, `win\http.rs` |
| GitHub sign-in | `signin.rs` (rules), `app.rs` (when to open and recheck), `win\ui\github_auth_wizard.rs` (window), `win\signin.rs` and `win\signin_run.rs` (tools), `engine\probe.rs` (verification) |
| When checks happen | `scheduler.rs`, `app.rs` |
| Start with Windows | `autostart.rs` (what is written and what it means), `win\autorun.rs` (the registry), `app.rs` (the wait at sign-in) |
| What the user reads | `board.rs` (tray and window), `win\ui\page.rs` (the window's pages), `cli.rs` (`tss`) |
| How two copies of a file are compared | `text.rs` (when they are the same), `diff.rs` (Show changes) |
| The windows | `win\ui\window.rs`, `win\ui\tray.rs`, `win\ui\dialogs.rs` |
| How the windows look | `win\ui\control.rs` (controls), `win\ui\paint.rs` (drawing), `win\ui\theme.rs` (colours) |
| The logo and the icons | `logo.rs` (the shapes; then `scripts\dev.ps1 logo`), `win\ui\tray.rs` (the look of each state), `build.rs` (the exes' icon) |
