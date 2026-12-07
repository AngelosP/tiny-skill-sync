# UX memory

## Map

- [The tray and the window](../../ARCHITECTURE.md#the-tray-and-the-window): native controls, layout and interaction.
- [The window](../../docs/GUIDE.md#the-window): user-facing behavior.
- [Live runs](../../CONTRIBUTING.md#live-end-to-end-runs): UI checks and screenshots.

## Commands

- `scripts\dev.ps1 test -Quick -Filter TEXT` for relevant pure page or app tests.
- `scripts\dev.ps1 e2e -Only ui` only after the coordinator has approval for fixture writes and has coordinated desktop access.
  Inspect its saved screenshots; do not infer visual success from unit tests.

## Learned

- `tss` output is forced to ASCII by `ascii_lines` in `src\cli.rs` (applied in `run()` and before the add prompt);
  `help_is_plain_ascii` covers HELP. Tray text may use Unicode.
- The control layer has no `WM_GETOBJECT`/UIA provider (none in `src\win`): assistive tech gets only each control's
  window text. Paragraphs are not Tab stops, so text shown only in a paragraph is not heard while tabbing. Row text is
  `name\ntag\nfacts\nexplanation` (`RowText` in `src\win\ui\control.rs`). GUIDE "Limitations" documents this.
- Ask dialogs are a fixed `ASK_W` 468 DIP; `text` is a wrapped Body para 420 DIP wide; each radio choice adds 36 DIP
  (`page::ask`). `dialogs::fitted_size` (2026-11-22) clamps the client height to the work area and widens the dialog
  by a scroll bar when it must scroll. Ask for a small-work-area screenshot when choices are added.
- Settings rows (`page::setting`): a `Desc::Text` is measured with `fit` at its width and drawn as a WRAP para, so the
  card grows; controls stack under the text when under 160 DIP would remain beside them. `Desc::Path` is one 18-DIP
  line (path ellipsis). Titles are ONE_LINE decos. Narrowest Settings width is about 343 DIP (640 window, list 268,
  page 360, minus scroll bar). `paint::measure` and `paint::text` use the same DT_WORDBREAK|DT_EDITCONTROL flags.
- Shot `02c-settings-startup-token` (ui, light only) shows the Settings GitHub row with its "Sign in..." button. No e2e
  shot shows Settings at 640 wide. Never save a token to see the saved variant (shared credential).
- App-update rate limit text is "GitHub has limited update requests. Try again later." (`release.rs`), kept even when
  the token retry fails, so a user cannot tell whether a token was tried.
- Plugin choices (Approve, Reinstall, Uninstall, Forget) dispatch with no confirmation (`window.rs` `skill()`); only
  "Delete them" asks. Plugin row status words and details live in `board.rs` `plugin_row`, shared by tray and `tss`.
- `-Filter cli` runs the lib `cli` tests and only `tests\cli.rs` tests whose names contain "cli".
- Live evidence: screenshots in `bench\out\shots-<stamp>\`, logs in `bench\out\e2e-<stamp>.txt`.

- Issue #8 (mixed sources): `page::what_to_sync` `combo_line` sizes each combo from its label width (caps the label at
  120 DIP), so at the default list width in a 640-wide window "Repository-specific skills and agents" and its value
  ("Default ...") are both cut; screenshots 05e/05g/17-long-names-narrow-items show it.
- `board::item_nouns` falls back to Skills for an empty iterator, so `page::hero_of` says "All skills are up to date /
  0 skills" when every detected type is off (07c shot).
- A source entry in the nav (`Look::Source`) has one tooltip over the whole entry (`control::source_tool_move`, also at
  HEAD). It holds the entry's window text, which is also its accessible name: `page::nav_name` (owner/repo, folder and
  branch, what each chip means). Item rows have hover tips of their own (`control::row_tool_move`).
- Source entries (UI polish, 2026-11-22): `page::source_entry` is two lines at `ENTRY_H` 56 DIP with the owner dimmed
  and the repo strong. The owner gives way first (`entry_title`/`shortened`, `MIN_OWNER` 48 DIP), so long same-named
  repos can look alike in the list until the splitter is widened; the full text stays in the tooltip and accessible name.
  The e2e fixture repo names are so long that no live shot shows the owner; the pure `entry_title` tests are the evidence.
- Live UI shot names: 05e/05f/05g come in compact and wide pairs (`05g-{wide,compact}-flat-row-tab-focused`);
  17-long-names-{narrow,narrow-items,wide}. List the shots folder before using a glob: one glob missed 05g.
- Section headers (`Look::Section`) draw chevron, icon (x+28), title (x+52), an optional warning after the title and
  right-hand marks. `section_parts` cuts the title before the warning and drops the warning when it does not fit.
  Shot 08c-collapsed-attention shows a collapsed Skills header with its warning; no shot shows What to sync collapsed.
- Light-theme contrast on the page background: Text3 #8B8B8B is about 3.1:1 (What to sync's off marks rely on it
  alone, with no tooltip); Warn #9D5D00 is about 4.7:1.
- Header band (`HERO_H` 72 in page.rs): sky, hills and edge are derived from the system accent per look (`theme.rs`
  `palette`). A light sky must be at least `RICH` (150, summed RGB distance) from white so it never reads as a wash.
  The status disc has its own ring (`BandDotRing`, 3:1 against page and sky) and the Sync now button its own
  `BandButton`/`BandButtonText` roles, with a focus ring in the lettering colour (`control::focus_ink`); other focus
  rings use Role::Text. Colours follow the accent, so judge the shots 18-band-light to 19c-band-dark-changes-narrow
  rather than quoting hex. `diff_head` stacks its sentence under the buttons at y 44 when it does not fit beside them;
  a long Failed reason can still be cut at 640 DIP (one line, no tooltip).

- Review of the uncommitted "four UI tweaks" (collapsed cards, per-source Sync now, 44 DIP rows, type-header switches):
  `Look::Section` is made only in `page.rs` (What to sync, the four type headers, Never synced), so only the source page
  and the preview page have collapsible sections. Open = 28 DIP plain header; collapsed = `CARD_ROW_H` 56 DIP card
  (`section_height`). Pixel scans of the light and dark closed renders: every collapsed card is 56 px with 12 px between;
  the interval strip is 56 / 113 / 170 px for one / two / three rows.
- Type-header switch: `id::KIND_SWITCH + i` (480..483), a 92x32 `Look::Toggle` named "Sync <plural>: On|Off", 16 DIP from
  the card's right edge. Its header control is only `cw - 16 - 92 - 8` wide, so the header's focus ring and press tint
  cover the title part, not the whole card (inspection; the hover band is the panel's, whole header). Not yet seen:
  focus ring, disabled look, pressed look. Space/Enter activate any control (`ctl_proc` WM_KEYDOWN); `control::set`
  updates controls in place by id, so focus stays on a toggled switch and moves to the first tab stop only when the
  focused control is destroyed or disabled.
- `section_parts` kept the right-hand marks flush with the control edge, so their ink sat 4-6 px inside the card border while
  switches, combos and status dots sit 16 px in. Fixed in the same run with an inset of 12 DIP (`EDGE`): the marks now sit
  about 16 px in, seen live; the test `a_section_header_cuts_its_title_before_its_warning_or_its_marks` asserts the inset.
- Strip (`page::interval_card`): one row when `(cw - fixed)/2 >= labels`; else Sync now beside the list unless
  `cw < 52 + labels + 8 + least + 8 + taken` (about card width 388), then its own third row. `MIN_PAGE_W` is 360: layout
  width 344 there with a scroll bar (card 296); a 640 window gives card 332. At review a long default such as "Default (30
  minutes)" squeezed the "Sync every" label there. Fixed in the same run: when label and list cannot share a row, the list
  goes under its label, as in Settings (strip 143 px, or 200 px with Sync now on a row of its own). Covered by
  `a_long_default_interval_keeps_sync_every_and_its_longest_choice_whole` and seen live at the narrowest page (640x480 window,
  list dragged widest).
- Tooltips: `control::tip(ctl, text)`; each Sync now button has one: the band's (`SYNC_TIP`, "Checks every enabled source
  now. ...") and the strip's (`SYNC_SOURCE_TIP`, "Checks only this source now. ..."), both wired in `window.rs` `render()`
  (`tipped`, `tipped_source`); panel items have no tooltip field. Both buttons are named "Sync now", so the tip is what
  tells them apart.
- `engine::folder_changed` said "check now (or run 'tss check')" and reaches the window as error feedback (Resolve, Remove
  source, plugin approve); it now says "sync now (or run 'tss check')". `board.rs`/`app.rs` still say "Check again", which
  was kept on purpose. The page test only forbids an item text "Check now".
- Live smoke (scratch scripts against a local fake GitHub: 55 PASS, then 37 PASS in a second run) covers both Sync now
  buttons' tooltips and real hover, which repositories each button checks, and the layouts at 640/720/800 DIP and at the
  narrowest page. It still does not cover keyboard activation, the focus ring, the pressed look, the disabled header switch,
  the preview page, high DPI or a Plugins header (its fixture has no plugins). `system-96-*` renders are byte-identical to
  `light-96-*` (the OS was light): they add no dark coverage.
- Read-only PNG scans work with `Add-Type System.Drawing` + `Bitmap.FromFile` + `GetPixel`; smoke logs are UTF-16
  (`Get-Content -Encoding Unicode`).
- Sign-in wizard (replaced the one-page token dialog; reviewed 2026-12-03 from shots): wording in `signin.rs`
  `view`/`rows`/`reason`; layout in `github_auth_wizard.rs` `layout` and `page.rs` `Question::wizard` (`wizard_ways`,
  `wizard_details`, `wizard_steps`, `wizard_status`). e2e shots: `token-wizard-{light,dark}-{choose,gh-device,gh-account,
  gh-finish,git,git-finish,environment,environment-finish,paste-masked,paste-rejected,paste-finish}.png`. The harness
  will not shoot an unmasked token and always clicks a way row before Next (`Choose-WizardWay`). No shot yet of a greyed
  row, of "Sign in..." on the preview failure card or saved-source error box, or of Add/Settings in dark.
- Wizard keyboard (inspection): `first_focus` takes the first focusable item, edits first. Labels and paras are
  `Look::Text` (never focusable), so page 1 opens on the Check again link (always enabled) and the GitHub CLI pages on
  Back (Primary disabled at entry; `focus_after_redraw` keeps Back; seen in gh-device/gh-account). `default_enter` makes
  Enter IDOK on the dialog, NAME/TOKEN and way rows; IDOK on page 1 is Next with the *selected* way. Rows are separate
  tab stops and focus does not select (Space does), so Enter on an unselected row runs the selected way.
- Wizard size and look: ASK_W 468; detail pages capped at `DETAILS_HEIGHT` 472 client, the choose page is not
  (`client_height`). Shots carry about 8 px of invisible frame left/right/bottom; paste-rejected is the tallest seen
  (about 490 px window). Rows grey while "Checking this PC…" and when a tool is missing; greyed `RadioDetail` paints title
  and caption in Text3. Statuses are paras (no live region); errors have a glyph plus words. "Sign in..." buttons
  (page.rs infobar, preview_banner, Settings) use ASCII dots, unlike "Edit…" and "Folder rules…".

## Baselines

- 2026-11-20, uncommitted issue #7 F on 893cebe: `scripts\dev.ps1 test -Quick -Filter page` 36 passed;
  `-Filter board` 54 passed; `-Filter cli` 17 passed (12 lib, 5 tests\cli.rs). All 0 failed.
- 2026-11-22, uncommitted app-update token retry: `-Filter every_page_fits_a_narrow_and_a_wide_window` 1 passed,
  646 filtered out (647 lib tests). The cargo test binaries ran on this PC that day.
- 2026-12-07, 915d635: `-Quick -Filter destination_dialog` 2 passed (858 lib tests); `-Filter destination_form` 17 passed.

## Open proposals

- Plugin rows: explain Removed from GitHub (Uninstall vs Forget), Turned off in Copilot and Removed in Copilot in
  `plugin_row` details; confirm Uninstall; put the approve warning in row text (proposed 2026-11-20, issue #7 F).
- App-update rate limit: when no token could be found, add how to get one (as skill checks do); visually check
  Settings at 640 wide (proposed 2026-11-22).
- Sign-in wizard (proposed 2026-12-03): Enter on a way row selects it before Next (or one radio tab stop whose arrows
  select); first focus on the selected row; move focus from fallback Back to Primary once it enables; grey captions in
  Text2. Shots still wanted: a greyed row, the failure-card and error-box Sign in buttons, dark Add/Settings.
- Destinations (proposed 2026-12-07): seed the Folders… pop-up's `Request.error` with the destination's problem; show
  the add pop-up's validation neutral until the first edit or Add; "On by default" when every supported type is on;
  keep the last listed problem/built-in folder while a relist is pending. Shots wanted: problem row, Team library page,
  chosen-folder focus, preview Reset. Status 2026-12-07: the first three are done (the hints are grey rather than
  hidden); keeping the last listed problem was declined because problems deliberately show only while the listed
  settings equal the current ones; the problem row and a custom page now have shots.

- Destinations (#10, reviewed 2026-12-06 by inspection, no live shot): pages in `page\destinations.rs`; custom modal in
  `destination_form.rs` (layout, ASK_W, ROW_H 48, STATUS one LINE with ellipsis) + `destination_dialog.rs` (a WH_GETMESSAGE
  hook turns Enter on ANY focused child, Cancel included, into IDOK; Esc reaches IDCANCEL via IsDialogMessage).
  `page::settle` sends a removed Destination page back to Settings. Edit refusals (`App::check_destination_edit`
  "Destination choices cannot be changed now." while a check is queued/running) are dropped with `let _ =` in
  `window.rs` `destination_default`/`source_destination_choice`; older switches drop `shell::edit_*` errors the same way;
  `shell::tell` is the existing way to show one. `-Quick -Filter destination`: 52 lib + 6 integration passed.

- Grouped copies (#10 wiring, reviewed 2026-12-06 by inspection): copy lines in the open card and the row's accessible
  name are `page::copy_line` = "<Dest>: " + lower_first(copy.text), where copy.text is the board's long `row.text`
  ("In sync", "Update held: edited locally (...)"), not the tag; page tests use fixture text, not board text. The
  CopyCombo paints only its value (`combo_value`); "Copy to repair" is only in the window text. `VerifyReport::
  of_destination` returns None for an unavailable destination, so that copy board keeps its old rows and actions.
  Grouped rows drop Open folder/Preview/Copy path (`row_commands`), unlike mock-up 03-source.png.
- #10 fix pass (re-reviewed 2026-12-06, inspection): `CopyRow::line` now uses the tag (+ "update held"); unavailable
  copies get `UNAVAILABLE_TAG`, no actions; visible Caption "Copy to repair" 20 DIP above the combo; `open_key` marks
  the default a toggle changed; `update()` refocuses the held row by name (`focused_row`/`focus_skill`). Grouped rows'
  Open folder/Copy path/Preview target `page::folder_copy` (chosen copy, else first needing attention, else first) but
  `RowCmd` labels in control.rs:86 are static, so the icon never names the destination.
- Destination problems (#10 settings leg, commit 179953b in worktree windows-destination-settings-problems, reviewed
  2026-12-06 by inspection): a problem replaces the Settings row caption as ONE line, Warn ink, ellipsis (control.rs
  `draw_destination`), full text only in the window text and the page notice (DEST_PROBLEM 458, a para, not a tab stop).
  `check_destination_edit` refuses with "Settings are being checked. Try again in a moment." whenever
  `portable_probe_pending`, which `want(Job::Check)` sets until that check ends, so a turn-on check (network) blocks every
  destination edit. Refusals via `shell::settings_edit` now reach `tell` (status feedback); clash refusals arrive after
  the custom form closed, as "Settings could not be saved: ...", and the typed folder is reverted.
- 75c4b2c (settings leg fixes): edit refusals are `app::CHECK_RUNNING` "A check is running. Try again when it finishes."
  (whenever `portable_probe_pending`, which `request_settings_reload` also sets) and `STILL_SAVING` (a save queued or
  unanswered). Problems show only while the listed `Config` equals the current one. Clash-in-dialog fix deferred by owner.

- #10 coordinator pass f94ccee..915d635 (reviewed 2026-12-07 from live shots + e2e log + inspection):
  - Folder picker runs in a helper copy (`folder_pick.rs` `choose`: dialog disabled, `--choose-folder <hwnd> <title>`,
    pumps until the helper exits; `close_active` ends it on Quit). `destination_dialog.rs` `activate` keeps the focused
    child id on WA_INACTIVE and refocuses it on WA_ACTIVE. e2e covers only the Cancel path (keyboard on 612, 3 of 3);
    a chosen folder keeps the same id (`row(i)[2]` becomes the "…" MORE icon button; `control::set` reuses the hwnd
    by id), not seen live. Enter again before the helper exits is ignored (`pick` needs `editable()`, `pick.is_none()`).
  - `edit_custom_destination` (window.rs ~1279) passes `error: None`, so the Folders… pop-up never names the problem.
    `Request.error` shows in STATUS (Err ink) until a field changes and does not disable OK (OK = `validation()` only).
    The add pop-up shows `validation()` in Err ink at open ("Enter a name for this destination.", add-dialog shot).
  - Settings status words (destinations.rs 244-246): "Off by default" / "1 type on by default" / "n types on by default";
    the approved designs (destinations-list/01, compact-destinations/03) say "On by default" / "Off by default".
  - `App::destination_list` falls back to `cfg.destination_list()` (no problem, built-in folders None) while the listed
    cfg differs, i.e. after every edit until the worker relists: a page's problem box and Codex folder line drop out.
  - `destinations_wanted` starts false; `window.rs go()` lists for Settings/Destination pages; every save sets it.
  - Shots `bench\out\shots-20261207-151907\destinations-*`: codex-narrow-folder is byte-identical to codex-narrow
    (`$reveal` did not need to scroll); held does not show the alpha row (the log reads its text). No shot of a problem
    line, the custom destination page (Folders…/Remove), a preview override/Reset, or a chosen folder. e2e logs are UTF-8.
  - Fixed later the same day (coordinator): `Request::open` seeds the Folders… pop-up with the problem (Err ink, OK
    still enabled); missing name/folder hints are Text2, a name clash stays Err; Settings says "On by default" when every
    supported type is on. e2e `destinations` (129/0) now checks the ink by measuring only drawn pixels (`InkMean`:
    hint redness about -1, problem about 90) and shoots `destinations-problem-settings/-page/-edit` and
    `destinations-remove-question`. Still no shot of a chosen folder or a preview Reset.
