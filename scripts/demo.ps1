<#
.SYNOPSIS
  Make the README GIF from the real app and disposable public fixture data.
.DESCRIPTION
  Needs a signed-in gh with push access to AngelosP/tiny-skill-sync-fixtures-public,
  and Python with scripts\requirements-demo.txt installed. Takes about eight minutes:
  the automatic-update scene really waits for a five-minute scheduled check.
  Two more public repositories, AngelosP/team-copilot-skills and
  AngelosP/copilot-agents-and-rules, are only read (from main) so the window shows
  several sources and kinds. Claude Code and Codex are turned on for skills in the
  throwaway settings, so every skill also goes to their (throwaway) folders and the
  window shows a line per agent. The last capture closes the window; the app's memory, CPU
  and disk use are then measured in the tray (failing above the bench budget) and shown
  on the first scene.
  Only the app's own windows are captured (PrintWindow), never the desktop.
  Raw frames stay in bench\out for review; dev.ps1 clean removes them.
.PARAMETER Python
  Python executable with Pillow installed. No packages are installed by this script.
.PARAMETER SkipBuild
  Use the existing release exes.
.PARAMETER UseToken
  Use the read-only GitHub CLI stand-in for the two preset sources and when the public fixture needs sign-in.
#>
param([string]$Python = 'python', [switch]$SkipBuild, [switch]$UseToken)

. "$PSScriptRoot\common.ps1"
. "$PSScriptRoot\e2e-lib.ps1"

$fixture = 'AngelosP/tiny-skill-sync-fixtures-public'
$teamSkills = 'AngelosP/team-copilot-skills'
$agentsAndRules = 'AngelosP/copilot-agents-and-rules'
$branch = 'e2e-demo-' + [guid]::NewGuid().ToString('N').Substring(0, 8)
$root = $null
$tray = $null
$createdBranch = $false
$failed = $false
$savedGhHost = $env:GH_HOST
$env:GH_HOST = 'github.com'
$utf8 = New-Object Text.UTF8Encoding($false)
$shots = Join-Path $RepoRoot ("bench\out\demo-" + [guid]::NewGuid().ToString('N').Substring(0, 8))
$scenes = New-Object System.Collections.Generic.List[object]

function Assert-Demo([bool]$Ok, [string]$What) {
    if (-not $Ok) { throw $What }
    Write-Host "PASS: $What"
}

# Read-Skills opens every collapsed section to read it. Close "What to sync" again before a capture, as a saved source
# shows it, so the skills stay inside the window.
function Close-WhatToSync([IntPtr]$Window) {
    if ((Read-Ui $Window $UiPanel.Page $UiId.SectionWhat) -match '^What to sync, expanded\.') {
        Click-Ui $Window $UiPanel.Page $UiId.SectionWhat
        [void](Wait-Live { (Read-Ui $Window $UiPanel.Page $UiId.SectionWhat) -match '^What to sync, collapsed\.' } 'What to sync to close' 5 50)
    }
}

# Every visible text of one panel, to explain a wait that gave up.
function Read-Shown([IntPtr]$Window, [int]$Panel) {
    $p = [TssLive]::GetDlgItem($Window, $Panel)
    if ($p -eq [IntPtr]::Zero) { return '(no panel)' }
    (@(Get-Layout $p | Where-Object { $_.Shown } | ForEach-Object { [TssLive]::Text($_.Handle) -replace '\r?\n', ' / ' }) | Where-Object { $_ }) -join ' | '
}

function Wait-PublicDemo([string]$Commit, [string]$Relative, [string]$Blob) {
    [void](Wait-Live {
        (Get-PublicCommit $fixture $branch) -eq $Commit -and
        (Get-PublicFiles $fixture $branch 'demo-skills')[$Relative] -eq $Blob
    } 'the public commit and listing to agree' 150 15000)
}

# The fixture's own skills in one agent's skills folder equal its branch. The other demo sources' skills share the
# folder; they are checked by Assert-DemoFolder.
function Compare-DemoSkills([string]$Dir) {
    $diff = Compare-WithUpstream $Dir $fixture $branch 'demo-skills'
    , @($diff | Where-Object { $_ -notmatch '^unexpected: (commit-messages|explain-errors|plan-small-changes)/' })
}

# Scrolls the page from its top just far enough that the control is wholly in view, as a person scrolling to it would
# (e2e.ps1, Show-PageControl).
function Show-DemoControl([IntPtr]$Window, [int]$Id) {
    $pane = [TssLive]::GetDlgItem($Window, $UiPanel.Page)
    [void][TssLive]::SendMessageW($pane, 0x115, [IntPtr]6, [IntPtr]::Zero) # WM_VSCROLL, SB_TOP
    $bottom = ([int[]]([TssLive]::Bounds($pane) -split ','))[3]
    for ($i = 0; $i -lt 80 -and ([int[]]([TssLive]::Bounds((Get-Ui $Window $UiPanel.Page $Id)) -split ','))[3] -gt $bottom; $i++) {
        [void][TssLive]::SendMessageW($pane, 0x115, [IntPtr]1, [IntPtr]::Zero) # SB_LINEDOWN
        Start-Sleep -Milliseconds 30
    }
    Start-Sleep -Milliseconds 300
}

# Every file of a folder of a demo repository's main branch is in the throwaway folder, byte for byte.
function Assert-DemoFolder([string]$Repo, [string]$Path, [string]$Dir) {
    $want = Get-UpstreamFiles $Repo 'main' $Path
    Assert-Demo ($want.Count -gt 0) "$Repo lists files in $Path"
    foreach ($rel in $want.Keys) {
        $file = Join-Path $Dir ($rel -replace '/', '\')
        Assert-Demo ((Test-Path -LiteralPath $file -PathType Leaf) -and (Get-BlobId $file) -eq $want[$rel].Id) "$Repo $Path/$rel is installed"
    }
}

# Whether a pixel of a capture is the background colour, give or take a shade. The faintest thing found against it, a
# grey label's tint, differs by about 15 in each colour (theme.rs, OffBg).
function Test-Background([Drawing.Color]$Pixel, [Drawing.Color]$Background) {
    ([math]::Abs($Pixel.R - $Background.R) + [math]::Abs($Pixel.G - $Background.G) + [math]::Abs($Pixel.B - $Background.B)) -le 12
}

# The titles of the open "What to sync" list (page.rs, what_to_sync), in screen bounds: from their marks to the last
# letter of the longest title, over the four type rows. They are painted text, so the capture is read from each list's
# left towards its title, along the row's middle.
function Get-TypeTitles([IntPtr]$Window, [string]$Shot, [int[]]$Origin) {
    $scale = [TssLive]::GetDpiForWindow($Window) / 96
    $section = @([TssLive]::Bounds((Get-Ui $Window $UiPanel.Page $UiId.SectionWhat)) -split ',' | ForEach-Object { [int]$_ })
    $lists = @(0..3 | ForEach-Object { , @([TssLive]::Bounds((Get-Ui $Window $UiPanel.Page ($UiId.SourceType + $_))) -split ',' | ForEach-Object { [int]$_ }) })
    $image = New-Object Drawing.Bitmap $Shot
    try {
        $right = -1
        foreach ($list in $lists) {
            Assert-Demo ($list[0] - $section[0] -gt 200 * $scale) 'the type lists sit beside their titles'
            $y = [int](($list[1] + $list[3]) / 2) - $Origin[1]
            $background = $image.GetPixel([int]($list[0] - 8 * $scale) - $Origin[0], $y)
            $ink = -1
            for ($x = [int]($list[0] - 10 * $scale) - $Origin[0]; $x -gt [int]($section[0] + 40 * $scale) - $Origin[0] -and $ink -lt 0; $x--) {
                if (-not (Test-Background $image.GetPixel($x, $y) $background)) { $ink = $x }
            }
            Assert-Demo ($ink -gt [int]($section[0] + 52 * $scale) - $Origin[0]) 'a type title was found in the capture'
            $right = [math]::Max($right, $ink)
        }
    } finally { $image.Dispose() }
    @([int]($section[0] + 16 * $scale), [int]($lists[0][1] - 6 * $scale), ($Origin[0] + $right + 1), [int]($lists[3][3] + 6 * $scale)) -join ','
}

# The status label at the right of a skill row (control.rs, row_parts: 16 DIPs in from the row's right, 22 high, in
# the middle), in screen bounds. Its width depends on the font, so the capture is read from inside the label to the
# left until the row's own background shows for a few pixels.
function Get-RowLabel([IntPtr]$Window, [int]$Row, [string]$Shot, [int[]]$Origin) {
    $scale = [TssLive]::GetDpiForWindow($Window) / 96
    $r = @([TssLive]::Bounds((Get-Ui $Window $UiPanel.Page $Row)) -split ',' | ForEach-Object { [int]$_ })
    $y = [int](($r[1] + $r[3]) / 2) - $Origin[1]
    $end = [int]($r[2] - 16 * $scale) - $Origin[0]
    $image = New-Object Drawing.Bitmap $Shot
    try {
        $background = $image.GetPixel([int]($r[2] - 8 * $scale) - $Origin[0], $y)
        $left = -1
        $run = 0
        for ($x = $end - [int](3 * $scale); $x -gt [int]($r[0] + 44 * $scale) - $Origin[0] -and $run -lt [int](6 * $scale); $x--) {
            if (Test-Background $image.GetPixel($x, $y) $background) { $run++ } else { $left = $x; $run = 0 }
        }
    } finally { $image.Dispose() }
    $width = $end - $left
    Assert-Demo ($left -ge 0 -and $width -ge 40 * $scale -and $width -le 240 * $scale) "the row's status label was found in the capture ($width px wide)"
    $half = [int](11 * $scale)
    @(($Origin[0] + $left), ($Origin[1] + $y - $half), ($Origin[0] + $end), ($Origin[1] + $y + $half)) -join ','
}

# $Focus is a control, screen bounds "left,top,right,bottom", or a script block that finds those bounds in the saved
# capture (given its path and the window's top-left); $Arrow is the side its arrow comes from (demo_gif.py,
# ARROW_SIDES). -TrayIcon puts the enlarged healthy tray icon beside the footer.
function Save-DemoScene([IntPtr]$Window, [string]$Name, [string]$Heading, [string]$Caption,
                        $Focus, [string]$Arrow, [string]$Footer, [int]$Duration = 4000, [switch]$TrayIcon) {
    Assert-Demo ([TssLive]::Ping($Window, 2000) -ge 0) 'the demo window responds'
    # The app gives the keyboard focus back to a row after a choice, and a focused row shows its action icons and a
    # keyboard hint (control.rs). Nobody in the story uses the keyboard, so the focus rests on the window itself. A window
    # in the background shows no focus.
    $focused = [TssLive]::Focused($Window)
    if ($Window -eq $win -and [TssLive]::GetForegroundWindow() -eq $Window -and $focused -ne [IntPtr]::Zero -and $focused -ne $Window) {
        Assert-Demo ([TssLive]::FocusFrame($Window)) 'the keyboard focus moved from a control to the window'
        Write-Host "Moved the keyboard focus to the window before $Name."
    }
    [void](Wait-Live { -not [TssLive]::Pending($Window) } 'the window to finish painting' 10 100)
    Start-Sleep -Milliseconds 400
    $bounds = @([TssLive]::Bounds($Window) -split ',' | ForEach-Object { [int]$_ })
    $parts = @(foreach ($panel in @(Get-Layout $Window | Where-Object Shown)) {
        Get-Layout $panel.Handle | Where-Object { $_.Shown -and [TssLive]::Text($_.Handle) }
    })
    foreach ($part in $parts) {
        $text = [TssLive]::Text($part.Handle)
        if ($text -match '[A-Za-z]:\\|\\\\|gh[pousr]_[A-Za-z0-9]|github_pat_') {
            throw 'A demo control contains a local path or credential-shaped text; refusing the capture.'
        }
    }
    $path = Join-Path $shots "$Name.png"
    # PrintWindow sometimes leaves a blank lower band. Require every visible text control to have painted;
    # never fall back to a desktop capture that might include another person's window.
    [void](Wait-Live {
        [void][TssLive]::Capture($Window, $path)
        $painted = $true
        foreach ($part in $parts) {
            $b = @([TssLive]::Bounds($part.Handle) -split ',' | ForEach-Object { [int]$_ })
            if ($b[0] -lt $bounds[0] -or $b[1] -lt $bounds[1] -or $b[2] -gt $bounds[2] -or $b[3] -gt $bounds[3]) { continue }
            if ([TssLive]::Contrast($path, $b[0] - $bounds[0], $b[1] - $bounds[1], $b[2] - $b[0], $b[3] - $b[1]) -lt 24) {
                [void][TssLive]::Repaint($part.Handle)
                $painted = $false
            }
        }
        $painted
    } 'a complete window-only capture' 15 300)
    $target = if ($Focus -is [scriptblock]) { & $Focus $path ([int[]]$bounds[0..1]) }
        elseif ($Focus -is [string]) { $Focus }
        else { [TssLive]::Bounds([IntPtr]$Focus) }
    $b = @($target -split ',' | ForEach-Object { [int]$_ })
    Assert-Demo ($b.Count -eq 4) "the arrow of $Name has a target"
    $scenes.Add([ordered]@{
        shot = "$Name.png"; heading = $Heading; caption = $Caption; footer = $Footer; duration = $Duration
        focus = @(($b[0] - $bounds[0]), ($b[1] - $bounds[1]), ($b[2] - $bounds[0]), ($b[3] - $bounds[1]))
        arrow = $Arrow; tray = [bool]$TrayIcon
    })
    Write-Host "Captured $Name."
}

# The process's I/O operations so far, read the way scripts\bench.ps1 reads them.
function Get-IoOps([Diagnostics.Process]$P) {
    $q = Get-CimInstance -ClassName Win32_PerfRawData_PerfProc_Process -Filter ("IDProcess={0}" -f $P.Id)
    if (-not $q) { throw "Windows lists no counters for process $($P.Id)." }
    [pscustomobject]@{ Read = [int64]$q.IOReadOperationsPersec; Write = [int64]$q.IOWriteOperationsPersec; Other = [int64]$q.IOOtherOperationsPersec }
}

try {
    Invoke-Native $Python @('-c', "from PIL import Image; print('Pillow is ready.')")
    $meta = Invoke-Gh @('api', "repos/$fixture") | ConvertFrom-Json
    Assert-Demo ($meta.full_name -ceq $fixture -and -not $meta.private -and $meta.permissions.push) 'the fixed public fixture is writable'
    if (-not $SkipBuild) { & "$PSScriptRoot\build.ps1" }
    $root = New-LiveRoot 'demo'
    New-Item -ItemType Directory -Force $shots | Out-Null
    $skills = Join-Path $root 'skills'
    $agents = Join-Path $root 'agents'
    $instructions = Join-Path $root 'instructions'
    $claudeSkills = Join-Path $root 'claude-skills'
    $codexSkills = Join-Path $root 'codex-skills'
    $everySkills = @($skills, $claudeSkills, $codexSkills)
    $homeDir = Join-Path $root 'home'
    $report = Join-Path $root 'out\marks.txt'
    New-RunBranch $fixture 'main' $branch
    $createdBranch = $true
    $review = "---`nname: review-notes`ndescription: A checklist for a friendly code review.`n---`n# Review notes`n`nExplain why each change helps.`n"
    $tests = "---`nname: write-tests`ndescription: Start with a small, useful test.`n---`n# Write tests`n`nTest the behavior, not the implementation.`n"
    $checklist = "# Review checklist`n`nCheck the happy path.`n"
    $commit = Push-Upstream $fixture $branch @(
        @{ Path = 'demo-skills/review-notes/SKILL.md'; Text = $review },
        @{ Path = 'demo-skills/review-notes/references/checklist.md'; Text = $checklist },
        @{ Path = 'demo-skills/write-tests/SKILL.md'; Text = $tests }
    ) 'demo: two small skills'
    $up = Get-UpstreamFiles $fixture $commit 'demo-skills'
    Wait-PublicDemo $commit 'review-notes/SKILL.md' $up['review-notes/SKILL.md'].Id
    # The app's usual default, once a day, which the Add question shows. The demo source alone is set to five minutes.
    [IO.File]::WriteAllText((Join-Path $homeDir 'config.json'), '{"version":1,"default_interval":"1d","repos":[]}', $utf8)
    # Every demo source is public. Block sign-in unless the run opts in to the read-only helper.
    $noTool = Join-Path $root 'no-sign-in-tool.exe'
    Assert-Demo (-not (Test-Path -LiteralPath $noTool)) 'the path that disables sign-in tools does not exist'
    $quiet = @{ TSS_API_BASE = $null; TSS_RAW_BASE = $null; TSS_GH_EXE = $noTool; TSS_GIT_EXE = $noTool; GH_TOKEN = $null; GITHUB_TOKEN = $null }
    $authArgs = @()
    if ($UseToken) {
        $tools = New-LiveTokenToolEnv $root
        foreach ($key in $tools.Keys) { $quiet[$key] = $tools[$key] }
        $quiet['GH_CONFIG_DIR'] = $null
        $authArgs = @('--use-token')
    }
    $envMap = @{ TSS_BENCH_REPORT = $report; TSS_THEME = $null; TSS_ACCENT = $null } + $quiet
    $child = Get-LiveChildEnv $root $envMap
    Assert-Demo ($child.TSS_HOME -eq $homeDir -and $child.TSS_SKILLS_DIR -eq $skills -and $child.TSS_AGENTS_DIR -eq $agents -and
        $child.TSS_INSTRUCTIONS_DIR -eq $instructions -and $child.TSS_CLAUDE_SKILLS_DIR -eq $claudeSkills -and
        $child.TSS_CODEX_SKILLS_DIR -eq $codexSkills -and $child.TSS_NO_SAVED_TOKEN -eq '1' -and $child.TSS_GH_EXE -eq $quiet.TSS_GH_EXE -and
        $child.TSS_GIT_EXE -eq $quiet.TSS_GIT_EXE -and -not $child.ContainsKey('GH_TOKEN') -and -not $child.ContainsKey('GITHUB_TOKEN')) `
        'the child uses only throwaway app data and the selected sign-in isolation'
    # Claude Code and Codex are off until chosen. Turned on once, as Settings does, every source sends its skills there
    # too; agents and instructions stay with Copilot.
    foreach ($agent in 'claude', 'codex') {
        $on = Invoke-LiveTss $root @('destination', $agent, 'default', 'skills=on') $quiet
        Assert-Demo ($on.Code -eq 0) "tss turned on $agent for skills (exit $($on.Code): $($on.Text))"
    }
    # Saved only; the tray's first check installs them. Once a day, so the five-minute wait reads only the fixture.
    foreach ($extra in $teamSkills, $agentsAndRules) {
        $added = Invoke-LiveTss $root (@('add', $extra, '--every', '1d', '--yes') + $authArgs) $quiet
        $why = if ($added.Code -ne 0) { " (exit $($added.Code): $($added.Text))" } else { '' }
        Assert-Demo ($added.Code -eq 0) "tss add saved $extra$why"
    }
    $tray = Start-LiveTray $root @() $envMap
    $win = Open-Window $tray
    # With sources already set up, the window offers once to start with Windows. The demo never turns it on.
    $offer = Wait-Live {
        $h = Find-Ask $tray
        if ($h -ne [IntPtr]::Zero -and (Read-Ui $h $AskPanel $AskId.Heading) -eq 'Start with Windows?') { $h }
    } 'the optional startup offer'
    Click-Ui $offer $AskPanel $AskId.Cancel
    [void](Wait-Live { (Find-Ask $tray) -eq [IntPtr]::Zero } 'Not now to close the offer')
    [void][TssLive]::SetWindowPos($win, [IntPtr]::Zero, 0, 0, 940, 620, 0x16)
    # A check keeps the settings locked until it ends, and a preview asked for meanwhile is refused: the dialog closes
    # and only the status line says why. So the first check of the two saved sources finishes first.
    [void](Wait-Live {
        $hero = Read-Hero $win
        $hero.Title -eq 'All items are up to date' -and $hero.Sub -match 'next check in' -and
        @($everySkills | Where-Object { Test-Path -LiteralPath (Join-Path $_ 'plan-small-changes\SKILL.md') }).Count -eq 3
    } 'the first check of the saved sources' 120 -Explain { $hero = Read-Hero $win; "headline: '$($hero.Title)'; status: '$($hero.Sub)'" })
    Assert-Demo (Wait-Quiet $report) 'the app finished its first check'
    Click-Ui $win $UiPanel.Nav $UiId.NavAdd
    $ask = Wait-Live { $h = Find-Ask $tray; if ($h -ne [IntPtr]::Zero) { $h } } 'Add repository'
    Set-UiText (Get-Ui $ask $AskPanel $AskId.Edit) "https://github.com/$fixture/tree/$branch/demo-skills"
    Assert-Demo ((Read-Ui $ask $AskPanel $AskId.Combo) -cmatch '^Sync every\r?\nDefault \(1 day\)$') 'Add GitHub folder offers the usual default, once a day'
    Save-DemoScene $ask '02-add' 'Add GitHub folder' 'One setup. No more copying each new version by hand.' `
        (Get-Ui $ask $AskPanel $AskId.Edit) 'left' 'Public repositories work without signing in.'
    Click-Ui $ask $AskPanel $AskId.Ok
    # Without a token, GitHub can miss a branch this new for a little while (each of its servers keeps its own answer).
    # Then the preview is unavailable and may open the sign-in wizard; the demo never signs in, so it closes the wizard
    # and presses Retry.
    $state = ''
    $shown = ''
    for ($try = 1; $try -le 6 -and $state -ne 'ready'; $try++) {
        $state = Wait-Live {
            if ((Find-TokenWizard $tray) -ne [IntPtr]::Zero) { 'wizard' }
            elseif ((Read-Ui $win $UiPanel.Page $UiId.ConfirmSource) -eq 'Add and keep in sync') { 'ready' }
            elseif ((Read-Ui $win $UiPanel.Page $UiId.RetrySource) -eq 'Retry') { 'unavailable' }
        } 'the shared source preview' 60 -Explain {
            $open = Find-Ask $tray
            $dialog = if ($open -ne [IntPtr]::Zero) { Read-Shown $open $AskPanel } else { 'closed' }
            "dialog: $dialog; status: '$((Read-Hero $win).Sub)'; page: $(Read-Shown $win $UiPanel.Page)"
        }
        if ($state -eq 'ready') { break }
        $wizard = Find-TokenWizard $tray
        if ($wizard -ne [IntPtr]::Zero) {
            Click-Ui $wizard $AskPanel $WizardId.CANCEL
            [void](Wait-Live { (Find-TokenWizard $tray) -eq [IntPtr]::Zero } 'the sign-in wizard to close' 10)
        }
        [void](Wait-Live { (Read-Ui $win $UiPanel.Page $UiId.RetrySource) -eq 'Retry' } 'Retry' 10)
        $shown = Read-Ui $win $UiPanel.Page $UiId.InfoText
        Write-Host "The preview was unavailable ($shown); retrying in 15 s."
        Start-Sleep -Seconds 15
        Click-Ui $win $UiPanel.Page $UiId.RetrySource
        Start-Sleep -Milliseconds 1500
    }
    Assert-Demo ($state -eq 'ready') "the shared source preview is ready (last shown: '$shown')"
    Assert-Demo (-not (Get-Checked $win $UiPanel.Page $UiId.Enabled)) 'the preview starts with Keep in sync off'
    # Five minutes is shorter than the listed choices, so it is typed through Custom, as a person would.
    Choose-Ui $win $UiPanel.Page $UiId.Every "Custom$([char]0x2026)"
    $custom = Wait-Live {
        $h = Find-Ask $tray
        if ($h -ne [IntPtr]::Zero -and (Read-Ui $h $AskPanel $AskId.Heading) -eq 'Sync every') { $h }
    } 'the custom interval question'
    Set-UiText (Get-Ui $custom $AskPanel $AskId.Edit) '5 minutes'
    Click-Ui $custom $AskPanel $AskId.Ok
    [void](Wait-Live { (Find-Ask $tray) -eq [IntPtr]::Zero } 'the custom interval question to close')
    [void](Wait-Live { (Read-Ui $win $UiPanel.Page $UiId.Every) -cmatch '^Sync every\r?\n5 minutes$' } 'the preview to sync every 5 minutes' 10 100 -Explain {
        "Sync every: '$(Read-Ui $win $UiPanel.Page $UiId.Every)'; status: '$((Read-Hero $win).Sub)'"
    })
    # The preview's Destinations card: Copilot takes every type, and Claude Code and Codex take the skills because they
    # were turned on in Settings.
    $destRows = @(for ($i = 0; $i -lt 8; $i++) {
        $t = Read-Ui $win $UiPanel.Page ($UiId.SourceDestRow + $i)
        if ($null -eq $t) { break }
        $t -replace '\r?\n', ' / '
    })
    $listed = $destRows -join ' | '
    Assert-Demo ($destRows.Count -eq 3 -and $destRows[0] -cmatch '^Copilot / Skills, agents' -and $destRows[1] -ceq 'Claude Code / Skills / Follows Settings' -and
        $destRows[2] -ceq 'Codex / Skills / Follows Settings') "the preview sends the skills to Copilot, Claude Code and Codex ($listed)"
    $inUse = Read-Ui $win $UiPanel.Page $UiId.DestinationsCount
    Assert-Demo ($inUse -ceq '3 destinations in use') "the preview counts three destinations ($inUse)"
    Show-DemoControl $win ($UiId.SourceDestRow + 2)
    $agentRows = @(@(0, 2) | ForEach-Object { , @([TssLive]::Bounds((Get-Ui $win $UiPanel.Page ($UiId.SourceDestRow + $_))) -split ',' | ForEach-Object { [int]$_ }) })
    Save-DemoScene $win '03-agents' 'Works with Copilot, Claude Code and Codex' 'Each source can go to Copilot, Claude Code, Codex or a folder you choose.' `
        (@($agentRows[0][0], $agentRows[0][1], $agentRows[1][2], $agentRows[1][3]) -join ',') 'left' `
        'Claude Code and Codex were turned on once in Settings; every source follows that.' 5000
    [void][TssLive]::SendMessageW([TssLive]::GetDlgItem($win, $UiPanel.Page), 0x115, [IntPtr]6, [IntPtr]::Zero) # WM_VSCROLL, SB_TOP
    Start-Sleep -Milliseconds 300
    Click-Ui $win $UiPanel.Page $UiId.ConfirmSource
    # The other sources may already be up to date, so wait for the new one to be listed and installed too.
    [void](Wait-Live {
        @(Read-Nav $win | Where-Object Repo -eq $fixture).Count -eq 1 -and
        @($everySkills | Where-Object {
            (Test-Path -LiteralPath (Join-Path $_ 'review-notes\SKILL.md')) -and (Test-Path -LiteralPath (Join-Path $_ 'write-tests\SKILL.md'))
        }).Count -eq 3 -and
        (Read-Hero $win).Title -eq 'All items are up to date'
    } 'the first install' 120 -Explain { "headline: '$((Read-Hero $win).Title)'; page: '$(Read-Ui $win $UiPanel.Page $UiId.InfoText)'" })
    $nav = @(Read-Nav $win)
    Assert-Demo ($nav.Count -eq 3) 'the window lists the three sources'
    $demoIndex = @($nav | Where-Object Repo -eq $fixture)[0].Index
    $agentsIndex = @($nav | Where-Object Repo -eq $agentsAndRules)[0].Index
    foreach ($dir in $everySkills) {
        Assert-Demo ((Compare-DemoSkills $dir).Count -eq 0) "every installed file in $(Split-Path -Leaf $dir) equals the fixture"
        Assert-DemoFolder $teamSkills 'skills' $dir
    }
    Assert-DemoFolder $agentsAndRules 'agents' $agents
    Assert-DemoFolder $agentsAndRules 'instructions' $instructions

    # The source with agents and instructions, with its list of the four types open.
    $kinds = @($nav | Where-Object Repo -eq $agentsAndRules)[0].Kinds
    Assert-Demo ($kinds -match '\bAgents 2\b' -and $kinds -match '\bInstructions 2\b') "the list shows the agents and instructions source's counts ($kinds)"
    [void](Open-Repo $win $agentsIndex)
    if ((Read-Ui $win $UiPanel.Page $UiId.SectionWhat) -match '^What to sync, collapsed\.') { Click-Ui $win $UiPanel.Page $UiId.SectionWhat }
    [void](Wait-Live {
        (Read-Ui $win $UiPanel.Page $UiId.SectionWhat) -match '^What to sync, expanded\.' -and
        (Find-Ui $win $UiPanel.Page ($UiId.SourceType + 3)) -ne [IntPtr]::Zero
    } 'What to sync to open' 5 50)
    $what = Read-Ui $win $UiPanel.Page $UiId.SectionWhat
    Assert-Demo ($what.EndsWith('Skills on; Agents on; Instructions on; Plugins on')) "every type syncs ($what)"
    # The Destinations card sits above the list of types, so the page scrolls down to the list.
    Show-DemoControl $win $UiId.RepoItems
    Save-DemoScene $win '04-everything' 'Not just skills' 'Agents, instructions and plugins sync the same way; each type can be turned off.' `
        { param($shot, $origin) Get-TypeTitles $win $shot $origin } 'right' 'This repo brings 2 agents and 2 instructions. Plugins install through GitHub Copilot CLI.' 5000
    Close-WhatToSync $win

    [void](Open-Repo $win $demoIndex)
    Assert-Demo ((Read-Ui $win $UiPanel.Page $UiId.Every) -cmatch '^Sync every\r?\n5 minutes$') 'the demo source syncs every 5 minutes'
    # One row per skill, with a line for each agent's copy.
    $installed = @(Read-Skills $win | Where-Object { $_.Name -in 'review-notes', 'write-tests' })
    $shown = ($installed | ForEach-Object { "$($_.Name): $($_.Tag) / $($_.Detail -replace '\r?\n', ' / ')" }) -join ' ;; '
    Assert-Demo ($installed.Count -eq 2 -and @($installed | Where-Object {
        $_.Tag -ceq 'All 3 up to date' -and $_.Detail -cmatch '(?m)^Copilot: ' -and $_.Detail -cmatch '(?m)^Claude Code: ' -and $_.Detail -cmatch '(?m)^Codex: '
    }).Count -eq 2) "each skill row lists its Copilot, Claude Code and Codex copies ($shown)"
    Close-WhatToSync $win
    Show-DemoControl $win $UiId.Skill
    Save-DemoScene $win '05-installed' 'Your skills are ready for Copilot, Claude Code and Codex' `
        'Installed on disk for each agent, next to agents and instructions from two more repos.' `
        (Get-Ui $win $UiPanel.Page $UiId.Skill) 'left' 'On disk: review-notes\SKILL.md and write-tests\SKILL.md'

    $updated = "# Review checklist`n`nCheck the happy path.`nCheck error messages too.`n"
    $polls = Get-MarkCount $report 'job-poll'
    $checks = Get-MarkCount $report 'job-check'
    $commit = Push-Upstream $fixture $branch @(@{ Path = 'demo-skills/review-notes/references/checklist.md'; Text = $updated }) 'demo: improve the checklist'
    $up = Get-UpstreamFiles $fixture $commit 'demo-skills'
    Wait-PublicDemo $commit 'review-notes/references/checklist.md' $up['review-notes/references/checklist.md'].Id
    Write-Host 'Waiting for the real five-minute scheduled check; no Sync now command is sent.'
    [void](Wait-Live {
        (Get-MarkCount $report 'job-poll') -gt $polls -and
        @($everySkills | Where-Object { [IO.File]::ReadAllText((Join-Path $_ 'review-notes\references\checklist.md')) -eq $updated }).Count -eq 3
    } 'the automatic update to reach disk' 420 1000 -Explain {
        $hero = Read-Hero $win
        "scheduled checks since the push: $((Get-MarkCount $report 'job-poll') - $polls); headline: '$($hero.Title)'; '$($hero.Sub)'"
    })
    Assert-Demo ((Get-MarkCount $report 'job-check') -eq $checks) 'the update arrived without a manual check'
    foreach ($dir in $everySkills) {
        Assert-Demo ((Compare-DemoSkills $dir).Count -eq 0) "the scheduled update matches GitHub in $(Split-Path -Leaf $dir)"
    }
    Save-DemoScene $win '06-updated' 'Updates arrive on their own' 'A real scheduled check installed the GitHub change.' `
        (Get-Ui $win $UiPanel.Page $UiId.Skill) 'left' '5-minute wait shortened. The usual default is once a day.'

    $localReview = Join-Path $skills 'review-notes\SKILL.md'
    $mine = $review + "`nMy rule: keep feedback kind and specific.`n"
    $newReview = $review + "`nNew upstream rule: include one example.`n"
    [IO.File]::WriteAllText($localReview, $mine, $utf8)
    [void](Wait-Live {
        @(Read-Skills $win | Where-Object { $_.Name -eq 'review-notes' -and $_.Detail -cmatch '(?m)^Copilot: Edited on this PC' }).Count -eq 1
    } 'the local edit to appear')
    $commit = Push-Upstream $fixture $branch @(@{ Path = 'demo-skills/review-notes/SKILL.md'; Text = $newReview }) 'demo: update an edited skill'
    $up = Get-UpstreamFiles $fixture $commit 'demo-skills'
    Wait-PublicDemo $commit 'review-notes/SKILL.md' $up['review-notes/SKILL.md'].Id
    # Each GitHub server keeps its own answer for up to a minute, so one check may still see the old version (as e2e's
    # holds scenario allows for), and the window shows a check's result a moment after the check's mark. Check again.
    $edited = $null
    $shown = ''
    for ($try = 1; $try -le 6 -and -not $edited; $try++) {
        [void](Invoke-TrayCheck $tray $report)
        $wait = [Diagnostics.Stopwatch]::StartNew()
        do {
            $rows = @(Read-Skills $win)
            $edited = $rows | Where-Object { $_.Name -eq 'review-notes' -and $_.Detail -cmatch '(?m)^Copilot: Edited on this PC . update held' } | Select-Object -First 1
            if (-not $edited) { Start-Sleep -Milliseconds 250 }
        } while (-not $edited -and $wait.Elapsed.TotalSeconds -lt 10)
        if (-not $edited) { $shown = ($rows | ForEach-Object { "$($_.Name): $($_.Tag) / $($_.Detail)" }) -join ' ;; ' }
    }
    Assert-Demo ([IO.File]::ReadAllText($localReview) -eq $mine) 'the upstream update did not overwrite the edit'
    $held = 'the window explicitly reports the held update'
    if (-not $edited) { $held += " (it showed: $shown)" }
    Assert-Demo ($null -ne $edited) $held
    Assert-Demo ($edited.Tag -ceq "Copilot $([char]0xB7) update held") "the row names the copy that waits ($($edited.Tag))"
    foreach ($dir in $claudeSkills, $codexSkills) {
        Assert-Demo ([IO.File]::ReadAllText((Join-Path $dir 'review-notes\SKILL.md')) -eq $newReview) "the unedited copy in $(Split-Path -Leaf $dir) took the update"
    }
    Close-WhatToSync $win
    # The open row lists every copy and its choices; it is taller than the rest of the window.
    Show-DemoControl $win ($edited.Id + 2)
    Save-DemoScene $win '07-held' 'Your edits stop an update' 'Only the copy you edited waits for you. Your words are still on disk.' `
        (Get-Ui $win $UiPanel.Page $edited.Id) 'left' 'Sync now used here to show the conflict without another wait.'
    Click-Ui $win $UiPanel.Page ($edited.Id + 2)
    [void](Wait-Live { Read-Ui $win $UiPanel.Files $UiId.File } 'Show changes')
    Assert-Demo ((Read-Ui $win $UiPanel.Files $UiId.File) -match '^SKILL.md') 'Show changes compares the edited file'
    Assert-Demo ((Read-Ui $win $UiPanel.Head ($UiId.DiffAction + 1)) -eq 'Keep my version') 'the selected action keeps the local version'
    Save-DemoScene $win '08-diff' 'See the difference before choosing' 'Red is your line; green is the GitHub alternative.' `
        (Get-Ui $win $UiPanel.Head ($UiId.DiffAction + 1)) 'below-left' "Keep my version stops managing Copilot's copy; everything else still syncs." 5000
    Click-Ui $win $UiPanel.Head ($UiId.DiffAction + 1)
    [void](Wait-Live { (Read-Hero $win).Title -eq 'All items are up to date' } 'the resolution to finish')
    if ([TssLive]::Shown([TssLive]::GetDlgItem($win, $UiPanel.Head))) { Click-Ui $win $UiPanel.Head $UiId.Back }
    $kept = Wait-Live {
        @(Read-Skills $win | Where-Object { $_.Name -eq 'review-notes' -and $_.Detail -cmatch '(?m)^Copilot: Kept as yours' }) | Select-Object -First 1
    } 'the kept skill'
    Assert-Demo ([IO.File]::ReadAllText($localReview) -eq $mine) 'Keep my version preserved the edit'
    foreach ($dir in $everySkills) {
        Assert-Demo ([IO.File]::ReadAllText((Join-Path $dir 'write-tests\SKILL.md')) -eq $tests) "the other skill is unchanged in $(Split-Path -Leaf $dir)"
    }
    foreach ($dir in $claudeSkills, $codexSkills) {
        Assert-Demo ([IO.File]::ReadAllText((Join-Path $dir 'review-notes\SKILL.md')) -eq $newReview) "the copy in $(Split-Path -Leaf $dir) still follows GitHub"
    }
    Close-WhatToSync $win
    Show-DemoControl $win $kept.Id
    Save-DemoScene $win '09-kept' 'Your version stays yours' 'Everything is settled. The other skills stay in sync.' `
        { param($shot, $origin) Get-RowLabel $win $kept.Id $shot $origin } 'left' "Copilot's review-notes keeps your words; the other copies still follow GitHub."

    [void](Open-Repo $win $agentsIndex)
    Close-WhatToSync $win
    $close = [TssLive]::CloseButton($win)
    Assert-Demo ($close -ne '') 'the window has a close button'
    Save-DemoScene $win '10-tray' 'Close the window; it keeps working' 'Closing only hides it. It keeps checking from the tray.' `
        $close 'below' 'Green tray icon: all is well (enlarged).' -TrayIcon
    Close-Window $tray
    [void](Wait-Live { (Find-LiveWindow $tray.Id $WINDOW_CLASS) -eq [IntPtr]::Zero } 'the window to close' 10 100)
    Assert-Demo (-not $tray.HasExited -and (Find-LiveWindow $tray.Id $TRAY_CLASS) -ne [IntPtr]::Zero) 'the app keeps running in the tray'
    # As the bench measures an idle app: no job for a few seconds, then CPU time and I/O over a stretch with no job (a
    # due scheduled check would add some, so try again) and the trimmed working set.
    $idle = $null
    for ($try = 1; $try -le 3 -and -not $idle; $try++) {
        Assert-Demo (Wait-Quiet $report) 'the app finished its work'
        Start-Sleep -Seconds 1
        $io = Get-IoOps $tray
        $tray.Refresh()
        $cpu = $tray.TotalProcessorTime
        $memory = $tray.WorkingSet64
        $marks = @(Read-Marks $report).Count
        Start-Sleep -Seconds 10
        $tray.Refresh()
        $after = Get-IoOps $tray
        $busy = "CPU $(($tray.TotalProcessorTime - $cpu).TotalMilliseconds) ms, I/O read/write/other " +
            "$($after.Read - $io.Read)/$($after.Write - $io.Write)/$($after.Other - $io.Other), marks $(@(Read-Marks $report).Count - $marks)"
        Write-Host "Idle try ${try}: $busy"
        if ($tray.TotalProcessorTime -eq $cpu -and @(Read-Marks $report).Count -eq $marks -and
            $after.Read -eq $io.Read -and $after.Write -eq $io.Write -and $after.Other -eq $io.Other) {
            $idle = [pscustomobject]@{ KiB = [int64]([math]::Max($memory, $tray.WorkingSet64) / 1KB) }
        }
    }
    Assert-Demo ($null -ne $idle) 'the closed app used no CPU and did no I/O for 10 s'
    Assert-Demo ($idle.KiB -le 1024) "the closed app's working set ($($idle.KiB) KiB) is within the 1 MiB bench budget"
    # One decimal, as the README says: the trimmed size is a fraction of a MiB, and it moves a little from run to run.
    $mib = ([math]::Max(0.1, [math]::Round($idle.KiB / 1024, 1, [MidpointRounding]::AwayFromZero))).ToString('0.0', [Globalization.CultureInfo]::InvariantCulture)
    # Measured last, shown first, and for longer: it opens the GIF.
    $scenes.Insert(0, [ordered]@{
        card = [ordered]@{
            title = '10 seconds in the tray, between checks'
            figures = @(, @("~$mib MiB", 'memory')) + @(, @('0 ms', 'CPU time')) + @(, @('0', 'disk reads or writes'))
        }
        heading = "Light enough to forget it's there"; caption = "Between checks it needs about $mib MiB of memory, and no CPU or disk."
        footer = 'Measured in this recording, with the window closed. Memory: RAM in use (working set).'; duration = 8000; tray = $false
    })
    $manifest = Join-Path $shots 'story.json'
    [IO.File]::WriteAllText($manifest, (ConvertTo-Json -InputObject $scenes.ToArray() -Depth 8), $utf8)
    $first = Join-Path $shots 'demo.gif'
    $second = Join-Path $shots 'repeat.gif'
    Invoke-Native $Python @("$PSScriptRoot\demo_gif.py", $manifest, $first)
    Invoke-Native $Python @("$PSScriptRoot\demo_gif.py", $manifest, $second)
    Assert-Demo ((Get-FileHash $first).Hash -eq (Get-FileHash $second).Hash) 'the same frames encode to identical GIF bytes'
    Copy-Item -LiteralPath $first -Destination (Join-Path $RepoRoot 'docs\demo.gif')
    Write-Host ('Made docs\demo.gif; review frames in ' + $shots.Substring($RepoRoot.Length + 1))
} catch {
    Write-Host ("Demo failed at line $($_.InvocationInfo.ScriptLineNumber): " + ($_.Exception.Message -replace '[^\x00-\x7F]', '?')) -ForegroundColor Red
    $failed = $true
} finally {
    try {
        Stop-LiveTray $tray
        if ($createdBranch) {
            try { Remove-RunBranch $fixture $branch; Write-Host "Deleted fixture branch $branch." }
            catch {
                Write-Host "CLEANUP FAILED: delete $fixture branch $branch before finishing." -ForegroundColor Red
                $failed = $true
            }
        }
        if ($root) {
            Remove-LiveRoot $root
            if (Test-Path -LiteralPath $root) { Write-Host 'CLEANUP FAILED: the demo folder remains.' -ForegroundColor Red; $failed = $true }
            else { Write-Host 'Deleted the throwaway demo install.' }
        }
    } finally {
        $env:GH_HOST = $savedGhHost
    }
}
if ($failed) { exit 1 }
