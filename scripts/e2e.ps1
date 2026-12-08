<#
.SYNOPSIS
  Runs the real tray app and command line against real GitHub repositories, on throwaway folders, and checks what
  ends up on disk, what the app says, and what it leaves alone.

.DESCRIPTION
  Each scenario makes its own folder in %TEMP% and, where it changes upstream, its own branch of a test repository
  (named e2e-STAMP-SCENARIO; nothing else is ever changed or deleted). Both are removed afterwards (-Keep leaves the
  folders). Most scenarios need the network and a signed-in GitHub CLI (gh) that may push to the test repositories.
  Live app copies can only ask a stand-in to read the existing GitHub CLI sign-in. They cannot change it or call Git.
  The token-wizard scenario and the canned part of private use fake tools and a local API only. Places uses a
  throwaway Windows profile and makes anonymous requests without either tool. Only portable, plugins and token-wizard
  skip the shared GitHub CLI preflight.

  Nothing here touches the real skills folder, the real settings, the app's saved token or Windows' startup apps (a
  copy started with TSS_HOME keeps its Start with Windows entry in keys of its own, which the scenarios delete). While a
  scenario runs, its tray app shows an icon in the notification area, and the ui scenario opens and moves windows on
  screen.

  Scenarios (all by default; name some with -Only):
    install       first start: what is installed, how the idle app behaves, how fast it quits
    places        with no TSS_ folders: skills go to %USERPROFILE%\.copilot\skills, beside skills written by hand
    portable      export settings once, then run two copies with separate state and skills folders
    mixed         two disposable profiles share Skills, Agents and Instructions sources via the CLI and tray
    plugins       preview, install, update and remove real Copilot CLI plugins in disposable Copilot folders
    autodetect    a bare branch with every kind mixed in, and folders the rules leave out: preview, add, approve, a folder
    changes       six kinds of upstream change reach the disk through the tray's "Sync now"
    local-edit    an edit made while the app runs, then an upstream change to the same skill
    destinations  one source to Copilot, Claude Code, Codex and a custom folder: each copy held and settled on its own,
                  the Settings pages from the keyboard, a source's own choices in its preview, and the folder picker
                  in its short-lived copy of the app
    converged     an edit made here that GitHub has too is marked as in sync; one GitHub does not have stays held
    edit-stopped  edits made while the app was not running, including ones that keep the file's size and time
    holds         a skill deleted locally, a skill deleted upstream after being edited, every skill deleted upstream
    unmanaged     folders and files that were there before the app: left alone, or adopted only when identical
    private       a real private repository, with and without sign-in; an extra canned check scans for its canary
    hostile       a branch full of hostile shapes: nothing may be written outside the skills folder, and nothing
                  reaches Claude Code or Codex, which are off by default
    names         upstream names with control and direction characters are shown escaped
    failures      a bad network, bad answers, a bad token: the skills folder must not change
    stale         GitHub answering with a tree that is newer than its commit
    empty         a folder location with no skills in it: "No skills found"
    signin        Start with Windows: the entry, a start the way Windows starts it at sign-in, copies in long folders
    token-wizard  Sign in to GitHub with local fakes and light and dark screenshots
    ui            the window, its questions and the tray menu, driven and read from outside, with screenshots (it moves
                  the mouse pointer and uses the clipboard, putting both back, and opens a skill's folder in File
                  Explorer once, closing it again)

  A summary table is printed at the end and the whole run is saved in bench\out\e2e-STAMP.txt. The exit code is 1
  when a check failed.

.PARAMETER Only
  The names of the scenarios to run.

.PARAMETER Shots
  Where the scenarios save their screenshots. Default: bench\out\shots-STAMP.

.PARAMETER Keep
  Keep the throwaway folders, to look at them afterwards.

.PARAMETER SkipBuild
  Use target\release as it is.

.EXAMPLE
  scripts\e2e.ps1
  scripts\e2e.ps1 -Only edit-stopped, hostile
#>
param(
    [string[]]$Only = @(),
    [string]$PublicRepo = 'AngelosP/tiny-skill-sync-fixtures-public',
    [string]$PrivateRepo = 'AngelosP/tiny-skill-sync-fixtures-private',
    [string]$Shots = '',
    [switch]$Keep,
    [switch]$SkipBuild
)

. "$PSScriptRoot\common.ps1"
. "$PSScriptRoot\e2e-lib.ps1"
. "$PSScriptRoot\e2e-proxy.ps1"
. "$PSScriptRoot\e2e-signin-fixtures.ps1"

$stamp = Get-Date -Format 'yyyyMMdd-HHmmss'
$outDir = Join-Path $RepoRoot 'bench\out'
New-Item -ItemType Directory -Force $outDir | Out-Null
$script:LogPath = Join-Path $outDir "e2e-$stamp.txt"
if (-not $Shots) { $Shots = Join-Path $outDir "shots-$stamp" }
$script:Results = New-Object System.Collections.Generic.List[object]
$script:Skipped = @()
$script:Scenario = ''

# ---------------------------------------------------------------- reporting

function Log([string]$Text = '', [string]$Color = '') {
    if ($Color) { Write-Host $Text -ForegroundColor $Color } else { Write-Host $Text }
    [IO.File]::AppendAllText($script:LogPath, $Text + "`r`n")
}

function Note([string]$Text) { Log "  $Text" 'DarkGray' }

function Check([string]$What, $Ok, [string]$Evidence = '') {
    $pass = [bool]$Ok
    $script:Results.Add([pscustomobject]@{ Scenario = $script:Scenario; Check = $What; Pass = $pass; Evidence = $Evidence })
    $line = '  [{0}] {1}' -f $(if ($pass) { 'PASS' } else { 'FAIL' }), $What
    if ($Evidence) { $line += "  ($Evidence)" }
    Log $line $(if ($pass) { 'Green' } else { 'Red' })
}

# ---------------------------------------------------------------- a scenario's folder, branch and apps

function New-Env([string]$Name, [string]$Repo = $PublicRepo, [string]$From = 'main', [switch]$NoBranch, [switch]$WithProxy) {
    $root = New-LiveRoot 'e2e'
    $c = [pscustomobject]@{
        Name   = $Name
        Repo   = $Repo
        Root   = $root
        Skills = (Join-Path $root 'skills')
        Home   = (Join-Path $root 'home')
        Report = (Join-Path $root 'out\marks.txt')
        Branch = $null
        Ref    = $From
        Tray   = $null
        Tray2  = $null
        Proxy  = $null
        Id     = $null
    }
    if (-not $NoBranch) {
        $c.Branch = "e2e-$stamp-$Name"
        $c.Ref = $c.Branch
        New-RunBranch $Repo $From $c.Branch
    }
    if ($WithProxy) { $c.Proxy = Start-ChaosProxy }
    $c
}

function Close-Env($c) {
    if ($null -eq $c) { return }
    try { Stop-LiveTray $c.Tray } catch { Note "could not stop the app: $_" }
    try { Stop-LiveTray $c.Tray2 } catch { Note "could not stop the second app: $_" }
    if ($c.Proxy) { try { $c.Proxy.Stop() } catch { } }
    if ($c.Branch) {
        try { Remove-RunBranch $c.Repo $c.Branch } catch { Note "could not delete the branch $($c.Branch): $_" }
    }
    if ($Keep) { Note "kept: $($c.Root)" } else { Remove-LiveRoot $c.Root }
}

function Get-E2eAppEnv($c, [hashtable]$More = @{}) {
    $envForApp = $More.Clone()
    $bin = Join-Path $c.Root 'bin'
    if ($c.Name -eq 'places') {
        $envForApp = Get-AnonymousAppEnv $c.Root
        foreach ($key in $More.Keys) { $envForApp[$key] = $More[$key] }
        if ($envForApp.USERPROFILE -ne (Join-Path $c.Root 'user') -or $envForApp.LOCALAPPDATA -ne (Join-Path $c.Root 'local')) {
            throw 'Places requires its own profile folders.'
        }
        foreach ($key in 'TSS_HOME', 'TSS_SKILLS_DIR', 'TSS_AGENTS_DIR', 'TSS_INSTRUCTIONS_DIR', 'TSS_CLAUDE_SKILLS_DIR', 'TSS_CODEX_SKILLS_DIR', 'TSS_TEST_ROOT') { $envForApp[$key] = $null }
        $envForApp.PATH = $bin
        $envForApp.TSS_LIVE_GH_EXE = $null
        $envForApp.TSS_COPILOT_CLI = Join-Path $bin 'no-copilot.exe'
        return $envForApp
    }

    foreach ($key in 'TSS_HOME', 'TSS_SKILLS_DIR') {
        if ($envForApp.ContainsKey($key) -and -not $envForApp[$key]) { throw 'Only Places can remove the app folder overrides.' }
    }
    if ($c.Name -eq 'private-canned' -or $c.Name -like 'token-wizard*') {
        if (-not $c.Proxy -or -not $c.Proxy.SignInOnly) { throw 'Sign-in fixtures require the non-forwarding proxy.' }
        foreach ($settings in (Get-SignInFixtureToolEnv $c.Root $envForApp.TSS_SIGNIN_FIXTURE_TOKEN), (Get-ProxyEnv $c.Proxy)) {
            foreach ($key in $settings.Keys) { $envForApp[$key] = $settings[$key] }
        }
    } else {
        if (-not $script:E2eTokenTools) { throw 'The read-only GitHub CLI stand-in was not prepared.' }
        $noGh = Join-Path $bin 'no-gh.exe'
        $signedOut = $c.Name -eq 'private-anon' -and $envForApp.TSS_GH_EXE -eq $noGh
        foreach ($key in $script:E2eTokenTools.Keys) { $envForApp[$key] = $script:E2eTokenTools[$key] }
        if ($signedOut) {
            if (Test-Path -LiteralPath $noGh) { throw 'The path used to disable gh unexpectedly contains a program.' }
            $envForApp.TSS_GH_EXE = $noGh
            $envForApp.TSS_LIVE_GH_EXE = $null
        }
    }
    $envForApp
}

function Start-E2eTray($c, [string[]]$AppArgs = @(), [hashtable]$Env = @{}) {
    Start-LiveTray $c.Root $AppArgs (Get-EnvOf $c $Env)
}

function Get-EnvOf($c, [hashtable]$More = @{}) {
    $e = if ($c.Proxy) { Get-ProxyEnv $c.Proxy } else { @{} }
    foreach ($k in $More.Keys) { $e[$k] = $More[$k] }
    Get-E2eAppEnv $c $e
}

# Runs the command line on the scenario's folder and writes down what it printed. $Exe runs another copy of tss.exe.
function Tss($c, [string[]]$TssArgs, [hashtable]$Env = @{}, [string]$Exe = '', [string]$InputLine = '') {
    $r = Invoke-LiveTss $c.Root $TssArgs (Get-EnvOf $c $Env) -Exe $Exe -InputLine $InputLine
    if ([regex]::IsMatch($r.Text, 'gh[pousr]_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,}')) {
        throw 'tss printed credential-shaped text. Its output was withheld.'
    }
    if ($Exe) { Log "  tss at $Exe" 'DarkGray' }
    Log ('  > tss {0}   (exit {1})' -f ($TssArgs -join ' '), $r.Code) 'DarkGray'
    foreach ($line in ($r.Text -split "`r?`n")) { if ($line.Trim()) { Log "      $line" 'DarkGray' } }
    $r
}

function Get-Address($c, [string]$Path = 'skills') { "https://github.com/$($c.Repo)/tree/$($c.Ref)/$Path" }

function Add-Repo($c, [string[]]$Options = @('--use-token', '--every', '6h'), [string]$Address = '') {
    if (-not $Address) { $Address = Get-Address $c }
    $r = Tss $c (@('add', $Address, '--yes') + $Options)
    if ($r.Code -ne 0) { throw "tss add failed: $($r.Text)" }
    if ($r.Text -match "as '([^']+)'") { $c.Id = $Matches[1] } else { throw "tss add did not name the repository: $($r.Text)" }
}

function Start-Tray($c, [hashtable]$Env = @{}) {
    $e = @{ TSS_BENCH_REPORT = $c.Report }
    foreach ($k in $Env.Keys) { $e[$k] = $Env[$k] }
    $c.Tray = Start-E2eTray $c @() $e
    $c.Tray
}

# Windows reports a folder's entries as changed the first time anything lists the folder after a job wrote into it (a
# plain FileSystemWatcher sees the same, with no app running), and the app answers with one read-only look two seconds
# later. Listing the folder here and waiting for that look leaves later steps an app with nothing left to do.
function Wait-Settled($c) {
    [void](Get-ChildItem -LiteralPath $c.Skills -Recurse -Force -ErrorAction SilentlyContinue)
    [void](Wait-Quiet $c.Report 4)
}

# Starts the app on the scenario's branch and waits until the first install is complete and quiet.
function Start-Installed($c) {
    Add-Repo $c
    [void](Start-Tray $c)
    [void](Wait-Live { Test-Path -LiteralPath (Join-Path $c.Skills 'alpha\scripts\hello.ps1') } 'the first install' 90)
    [void](Wait-Live { (Get-MarkCount $c.Report 'job-poll') -ge 1 } 'the first poll to finish' 60)
    Wait-Settled $c
}

function Get-SkillNames($c) {
    @(Get-ChildItem -LiteralPath $c.Skills -Directory -Force -ErrorAction SilentlyContinue | Sort-Object Name | ForEach-Object { $_.Name })
}

# The names of everything directly in a folder, in ordinal order, joined by commas ('' when there is none).
function Get-Entries([string]$Dir) {
    $names = [string[]]@(Get-ChildItem -LiteralPath $Dir -Force -ErrorAction SilentlyContinue | ForEach-Object { $_.Name })
    [Array]::Sort($names, [StringComparer]::OrdinalIgnoreCase)
    $names -join ','
}

function Read-Skill($c, [string]$Relative) {
    [IO.File]::ReadAllText((Join-Path $c.Skills $Relative))
}

# What the folder differs in from upstream, for one skill only.
function Compare-Skill($c, [string]$Skill) {
    @((Compare-WithUpstream $c.Skills $c.Repo $c.Ref 'skills') | Where-Object { $_ -match ": $([regex]::Escape($Skill))/" })
}

# Changes one letter of a file and puts its old last-write time back, so its size and time are as before and only the
# content (and the change time Windows keeps for itself) differ.
function Set-SameSizeEdit([string]$Path) {
    $time = (Get-Item -LiteralPath $Path).LastWriteTimeUtc
    $bytes = [IO.File]::ReadAllBytes($Path)
    for ($i = 0; $i -lt $bytes.Length; $i++) {
        if ($bytes[$i] -ge 97 -and $bytes[$i] -le 121) { $bytes[$i] = $bytes[$i] + 1; break }
    }
    [IO.File]::WriteAllBytes($Path, $bytes)
    (Get-Item -LiteralPath $Path).LastWriteTimeUtc = $time
}

# ---------------------------------------------------------------- install

function Test-Install {
    $c = New-Env 'install'
    try {
        $clock = [Diagnostics.Stopwatch]::StartNew()
        Add-Repo $c
        [void](Start-Tray $c)
        [void](Wait-Live { Test-Path -LiteralPath (Join-Path $c.Skills 'alpha\scripts\hello.ps1') } 'the first install' 90)
        Note ('the first install was on disk {0:N1} s after the app was started' -f $clock.Elapsed.TotalSeconds)
        [void](Wait-Live { (Get-MarkCount $c.Report 'job-poll') -ge 1 } 'the first poll to finish' 60)
        Wait-Settled $c
        $marks = @(Read-Marks $c.Report)
        Note ('app marks: ' + (($marks | ForEach-Object { if ($null -ne $_.TookMs) { '{0} at {1:N0} ms (took {2:N0} ms)' -f $_.Mark, $_.AtMs, $_.TookMs } else { '{0} at {1:N0} ms' -f $_.Mark, $_.AtMs } }) -join ', '))

        $diff = Compare-WithUpstream $c.Skills $c.Repo $c.Branch 'skills'
        Check 'the skills folder equals what upstream lists' ($diff.Count -eq 0) (($diff | Select-Object -First 4) -join '; ')
        Check 'alpha, beta and gamma are installed, nothing else' ((Get-SkillNames $c) -join ',' -eq 'alpha,beta,gamma') ((Get-SkillNames $c) -join ',')
        Check 'no window opened by itself (the settings exist)' ((Find-LiveWindow $c.Tray.Id $WINDOW_CLASS -Visible) -eq [IntPtr]::Zero)

        $p = $c.Tray
        $p.Refresh()
        $cpu0 = $p.TotalProcessorTime.TotalMilliseconds
        $stamp0 = Get-DiskStamp $c.Skills
        $all0 = @(Read-Marks $c.Report).Count
        Start-Sleep -Seconds 20
        $p.Refresh()
        $cpu = $p.TotalProcessorTime.TotalMilliseconds - $cpu0
        Check ('idle for 20 s used {0:N0} ms of CPU' -f $cpu) ($cpu -lt 100) 'limit 100 ms'
        Check ('idle working set {0:N1} MiB' -f ($p.WorkingSet64 / 1MB)) ($p.WorkingSet64 -lt 15MB) "limit 15 MiB; private $([math]::Round($p.PrivateMemorySize64 / 1MB, 1)) MiB, $($p.HandleCount) handles, $($p.Threads.Count) threads"
        $marksAfter = @(Read-Marks $c.Report)
        $newMarks = @($marksAfter | Select-Object -Skip $all0 | ForEach-Object { '{0} at {1:N0} ms' -f $_.Mark, $_.AtMs })
        Check 'idle: nothing written to the skills folder and no job ran' ((Get-DiskStamp $c.Skills) -eq $stamp0 -and $newMarks.Count -eq 0) ("new jobs: " + ($newMarks -join ', ') + "; skills folder changed: " + ((Get-DiskStamp $c.Skills) -ne $stamp0))

        $quit = [Diagnostics.Stopwatch]::StartNew()
        Stop-LiveTray $p
        Check ('quit took {0:N0} ms' -f $quit.ElapsedMilliseconds) ($p.HasExited -and $p.ExitCode -eq 0 -and $quit.ElapsedMilliseconds -lt 8000) "exit code $($p.ExitCode); limit 8000 ms"
        $r = Tss $c @('status')
        Check 'tss status after the app has gone: up to date, exit 0' ($r.Code -eq 0 -and $r.Text -match 'Up to date') ''
    } finally { Close-Env $c }
}

# ---------------------------------------------------------------- places

# Every other scenario names the app's folders with TSS_HOME and TSS_SKILLS_DIR. Here both are removed, so the app
# works its folders out as on a real computer: from %USERPROFILE% and %LOCALAPPDATA%, which point into the throwaway
# folder. Check the exact child launch settings before running the CLI or tray.
function Test-Places {
    $c = New-Env 'places' -NoBranch
    try {
        $realStartup = Get-RealStartup
        $user = Join-Path $c.Root 'user'
        $local = Join-Path $c.Root 'local'
        $copilot = Join-Path $user '.copilot'
        $skills = Join-Path $copilot 'skills'
        $appDir = Join-Path $local 'tiny-skill-sync'
        $real = @{ TSS_HOME = $null; TSS_SKILLS_DIR = $null; TSS_AGENTS_DIR = $null; TSS_INSTRUCTIONS_DIR = $null; TSS_CLAUDE_SKILLS_DIR = $null; TSS_CODEX_SKILLS_DIR = $null; USERPROFILE = $user; LOCALAPPDATA = $local }

        # What a computer that uses Copilot already has: a skill written by hand, and Copilot's own files.
        New-Item -ItemType Directory -Force (Join-Path $skills 'my-own'), $local | Out-Null
        [IO.File]::WriteAllText((Join-Path $skills 'my-own\SKILL.md'), "---`nname: my-own`ndescription: Written by hand.`n---`n`nMine.`n")
        [IO.File]::WriteAllText((Join-Path $copilot 'config.json'), "{}`n")
        $mine = Get-DiskStamp (Join-Path $skills 'my-own')
        $copilotFile = Get-BlobId (Join-Path $copilot 'config.json')

        $seen = (New-LiveStartInfo $c.Root 'tss.exe' @() (Get-EnvOf $c $real)).EnvironmentVariables
        $safe = $seen['USERPROFILE'] -eq $user -and $seen['LOCALAPPDATA'] -eq $local -and -not $seen.ContainsKey('TSS_HOME') -and -not $seen.ContainsKey('TSS_SKILLS_DIR') -and
            -not $seen.ContainsKey('TSS_AGENTS_DIR') -and -not $seen.ContainsKey('TSS_INSTRUCTIONS_DIR') -and -not $seen.ContainsKey('TSS_TEST_ROOT') -and
            -not $seen.ContainsKey('TSS_CLAUDE_SKILLS_DIR') -and -not $seen.ContainsKey('TSS_CODEX_SKILLS_DIR') -and
            $seen['PATH'] -eq (Join-Path $c.Root 'bin') -and $seen['TSS_NO_SAVED_TOKEN'] -eq '1'
        Check 'a program started this way sees the throwaway profile and no TSS_ folders' $safe "USERPROFILE=$($seen['USERPROFILE']); LOCALAPPDATA=$($seen['LOCALAPPDATA'])"
        if (-not $safe) { throw 'refusing to start the app: it could use the real folders' }

        $r = Tss $c @('status') $real
        $where = ($r.Text -match [regex]::Escape("Skills folder: $skills")) -and ($r.Text -match [regex]::Escape("Settings: $appDir\config.json"))
        Check 'tss status names %USERPROFILE%\.copilot\skills and %LOCALAPPDATA%\tiny-skill-sync' $where ''
        if (-not $where) { throw 'refusing to go on: the app chose other folders' }

        $r = Tss $c @('add', (Get-Address $c), '--every', '6h', '--yes') $real
        if ($r.Text -match "as '([^']+)'") { $c.Id = $Matches[1] }
        Check 'tss add saves the settings in %LOCALAPPDATA%\tiny-skill-sync' ($r.Code -eq 0 -and $c.Id -and (Test-Path -LiteralPath (Join-Path $appDir 'config.json'))) "exit $($r.Code)"

        [void](Start-Tray $c $real)
        [void](Wait-Live { Test-Path -LiteralPath (Join-Path $skills 'alpha\scripts\hello.ps1') } 'the first install' 90)
        [void](Wait-Live { (Get-MarkCount $c.Report 'job-poll') -ge 1 } 'the first poll to finish' 60)
        [void](Get-ChildItem -LiteralPath $skills -Recurse -Force -ErrorAction SilentlyContinue)
        [void](Wait-Quiet $c.Report 4)
        Check 'the public source installs without opening the sign-in wizard' ((Find-TokenWizard $c.Tray) -eq [IntPtr]::Zero)

        $diff = @(Compare-WithUpstream $skills $c.Repo $c.Ref 'skills' | Where-Object { $_ -notmatch ': my-own/' })
        Check 'the tray installed every skill in %USERPROFILE%\.copilot\skills, equal to upstream' ($diff.Count -eq 0) (($diff | Select-Object -First 4) -join '; ')
        $names = Get-Entries $skills
        Check 'beside the skill written by hand, and nothing else is in the folder' ($names -eq 'alpha,beta,gamma,my-own') $names
        Check 'the skill written by hand and Copilot''s own file are untouched' ((Get-DiskStamp (Join-Path $skills 'my-own')) -eq $mine -and (Get-BlobId (Join-Path $copilot 'config.json')) -eq $copilotFile) ''
        $around = Get-Entries $copilot
        Check 'the work folder is beside the skills folder: .copilot\.tss-work' ($around -eq '.tss-work,config.json,skills') $around
        $app = Get-Entries $appDir
        Check 'the settings and the record are in %LOCALAPPDATA%\tiny-skill-sync' ((Test-Path -LiteralPath (Join-Path $appDir 'config.json')) -and (Test-Path -LiteralPath (Join-Path $appDir 'state.json'))) $app
        $userEntries = Get-Entries $user
        $localEntries = Get-Entries $local
        $localOkay = $localEntries -eq 'tiny-skill-sync' -or $localEntries -eq 'GitHub CLI,tiny-skill-sync'
        $elsewhere = "user: $userEntries; local: $localEntries; TSS_SKILLS_DIR: $(Get-Entries $c.Skills); TSS_HOME: $(Get-Entries $c.Home)"
        Check 'only the throwaway profile, app settings and optional GitHub CLI state were written' ($userEntries -eq '.copilot' -and $localOkay -and -not (Get-Entries $c.Skills) -and -not (Get-Entries $c.Home)) $elsewhere

        Stop-LiveTray $c.Tray
        $r = Tss $c @('status') $real
        Check 'tss status after the app has gone: up to date, exit 0' ($r.Code -eq 0 -and $r.Text -match 'Up to date') "exit $($r.Code)"

        # The skills folder named in config.json instead, for an install that already exists: the new folder gets its own
        # copies, and the one used before is left exactly as it was.
        $moved = Join-Path $c.Root 'moved\skills'
        $before = Get-DiskStamp $skills
        $cfgFile = Join-Path $appDir 'config.json'
        Set-SkillsDir $cfgFile $moved
        $r = Tss $c @('status') $real
        $told = $r.Text -match [regex]::Escape("Warning: the skills folder changed from $skills to $moved")
        Check 'with skills_dir in config.json, tss status names that folder, has nothing installed there, and says why' ($r.Text -match [regex]::Escape("Skills folder: $moved") -and $r.Text -match 'No items from it are installed' -and $told) "exit $($r.Code)"
        $r = Tss $c @('check') $real
        $diff = Compare-WithUpstream $moved $c.Repo $c.Ref 'skills'
        $names = Get-Entries $moved
        Check 'a check installs every skill in the new folder, equal to upstream' ($r.Code -eq 0 -and $names -eq 'alpha,beta,gamma' -and $diff.Count -eq 0) "exit $($r.Code); $names; $(($diff | Select-Object -First 4) -join '; ')"
        $around = Get-Entries (Split-Path $moved)
        Check 'with its work folder beside it' ($around -eq '.tss-work,skills') $around
        Check 'the folder used before, with the skill written by hand, is left exactly as it was' ((Get-DiskStamp $skills) -eq $before) ''

        # Back to the default folder while the tray runs, after an edit made there in the meantime: the tray notices the
        # settings changed and starts again with that folder, manages the skills there as it did before, keeps the edit
        # and shows it as one, and leaves the other folder as it is.
        $edited = Join-Path $skills 'beta\SKILL.md'
        [IO.File]::AppendAllText($edited, "`nEdited while the app looked elsewhere.`n")
        $editedText = [IO.File]::ReadAllText($edited)
        $movedStamp = Get-DiskStamp $moved
        [void](Start-Tray $c $real)
        [void](Wait-Live { (Get-MarkCount $c.Report 'job-startup') -ge 1 } 'the tray to start' 60)
        [void](Wait-Quiet $c.Report 4)
        $starts = Get-MarkCount $c.Report 'job-startup'
        Set-SkillsDir $cfgFile $null
        [void](Wait-Live { (Get-MarkCount $c.Report 'job-startup') -gt $starts } 'a start with the folder named again' 60)
        [void](Wait-Quiet $c.Report 4)
        Stop-LiveTray $c.Tray
        $st = [IO.File]::ReadAllText((Join-Path $appDir 'state.json')) | ConvertFrom-Json
        $managed = @($st.repos.($c.Id).skills | ForEach-Object { $_.name }) -join ','
        $aside = @($st.set_aside | ForEach-Object { $_.skills_dir }) -join ','
        Check 'the tray manages the skills in the folder named again as it did before, and keeps the other folder''s record aside' ($st.skills_dir -eq $skills -and $managed -eq 'alpha,beta,gamma' -and $aside -eq $moved) "skills_dir $($st.skills_dir); managed: $managed; set aside: $aside"
        $r = Tss $c @('status') $real
        Check 'it left the edited one as it is, and tss status shows it as edited' ([IO.File]::ReadAllText($edited) -eq $editedText -and $r.Text -match 'beta: Edited locally') "exit $($r.Code)"
        Check 'the skill written by hand is untouched, and so is the folder the tray left' ((Get-DiskStamp (Join-Path $skills 'my-own')) -eq $mine -and (Get-DiskStamp $moved) -eq $movedStamp) ''
        $after = Get-RealStartup
        Check 'Windows'' startup apps were not touched' ($after -eq $realStartup) $after
    } finally { Close-Env $c }
}

# Names the skills folder in config.json, or with an empty $Dir takes the name out again.
function Set-SkillsDir([string]$File, [string]$Dir) {
    $cfg = [IO.File]::ReadAllText($File) | ConvertFrom-Json
    if ($Dir) {
        $cfg | Add-Member -NotePropertyName 'skills_dir' -NotePropertyValue $Dir -Force
    } else {
        $cfg.PSObject.Properties.Remove('skills_dir')
    }
    [IO.File]::WriteAllText($File, ($cfg | ConvertTo-Json -Depth 8))
}

function Test-Portable {
    $c = New-Env 'portable' -Repo 'AngelosP/tiny-skill-sync-fixtures-public' -NoBranch
    try {
        $anon = Get-AnonymousAppEnv $c.Root
        $address = Get-Address $c
        $added = Tss $c @('add', $address, '--every', '6h', '--yes') $anon
        Check 'a fixture repository can be added to the local settings first' ($added.Code -eq 0 -and $added.Text -match "Added .* as '") $added.Text
        if ($added.Code -ne 0) { throw 'refusing to continue: the local settings were not created' }

        $localConfig = Join-Path $c.Home 'config.json'
        $localHash = Get-BlobId $localConfig
        $export = Tss $c @('portable') $anon
        $settings = Join-Path $c.Root "bin\tiny-skill-sync.settings.json"
        $sources = Join-Path $c.Root "bin\tiny-skill-sync.sources.json"
        Check 'tss portable creates the two companion files without changing config.json' ($export.Code -eq 0 -and (Test-Path -LiteralPath $settings) -and (Test-Path -LiteralPath $sources) -and (Get-BlobId $localConfig) -eq $localHash) "exit $($export.Code)"
        $settingsHash = Get-BlobId $settings
        $sourcesHash = Get-BlobId $sources
        $portableStatus = Tss $c @('status') $anon
        Check 'tss status reads the companion files and keeps the machine-local skills override' ($portableStatus.Text -match 'Settings: portable companions beside tss.exe' -and $portableStatus.Text -match [regex]::Escape("Skills folder: $($c.Skills)")) $portableStatus.Text

        $secondHome = Join-Path $c.Root 'machine-2\home'
        $secondSkills = Join-Path $c.Root 'machine-2\skills'
        New-Item -ItemType Directory -Force $secondHome, $secondSkills, (Join-Path $c.Root 'machine-2\agents'), (Join-Path $c.Root 'machine-2\instructions') | Out-Null
        Copy-Item -LiteralPath $localConfig -Destination (Join-Path $secondHome 'config.json')
        $secondReport = Join-Path $c.Root 'out\machine-2-marks.txt'
        $anon.TSS_BENCH_REPORT = $c.Report
        $c.Tray = Start-E2eTray $c @() $anon
        $other = $anon.Clone()
        $other.TSS_HOME = $secondHome
        $other.TSS_SKILLS_DIR = $secondSkills
        $other.TSS_AGENTS_DIR = Join-Path $c.Root 'machine-2\agents'
        $other.TSS_INSTRUCTIONS_DIR = Join-Path $c.Root 'machine-2\instructions'
        $other.TSS_BENCH_REPORT = $secondReport
        $c.Tray2 = Start-E2eTray $c @() $other
        $firstSkill = Join-Path $c.Skills 'alpha\scripts\hello.ps1'
        $secondSkill = Join-Path $secondSkills 'alpha\scripts\hello.ps1'
        [void](Wait-Live { Test-Path -LiteralPath $firstSkill } 'the first machine to install from shared sources' 120)
        [void](Wait-Live { Test-Path -LiteralPath $secondSkill } 'the second machine to install from shared sources' 120)
        [void](Wait-Live { (Get-MarkCount $c.Report 'job-poll') -gt 0 -and (Get-MarkCount $secondReport 'job-poll') -gt 0 } 'both installs to finish writing their records' 120)

        $firstStateFile = Join-Path $c.Home 'state.json'
        $secondStateFile = Join-Path $secondHome 'state.json'
        $firstState = [IO.File]::ReadAllText($firstStateFile) | ConvertFrom-Json
        $secondState = [IO.File]::ReadAllText($secondStateFile) | ConvertFrom-Json
        $firstFiles = ConvertTo-Json -InputObject (Get-DiskFiles $c.Skills) -Compress
        $secondFiles = ConvertTo-Json -InputObject (Get-DiskFiles $secondSkills) -Compress
        $firstNames = (Get-SkillNames $c) -join ','
        $secondNames = @(Get-ChildItem -LiteralPath $secondSkills -Directory | Sort-Object Name | ForEach-Object { $_.Name }) -join ','
        Check 'both machines install the same repository skills' ($firstNames -eq $secondNames -and $firstFiles -eq $secondFiles) "$firstNames / $secondNames"
        Check 'each machine keeps its own state and skills path' ((Test-Path -LiteralPath $firstStateFile) -and (Test-Path -LiteralPath $secondStateFile) -and $firstState.skills_dir -eq $c.Skills -and $secondState.skills_dir -eq $secondSkills) "first: $($firstState.skills_dir); second: $($secondState.skills_dir)"
        Check 'both local config files and shared companions remain unchanged' ((Get-BlobId $localConfig) -eq $localHash -and (Get-BlobId (Join-Path $secondHome 'config.json')) -eq $localHash -and (Get-BlobId $settings) -eq $settingsHash -and (Get-BlobId $sources) -eq $sourcesHash) ''
        $binEntries = Get-Entries (Join-Path $c.Root 'bin')
        Check 'state and skills are not written beside the shared executables' ($binEntries -eq 'tiny-skill-sync.exe,tiny-skill-sync.settings.json,tiny-skill-sync.sources.json,tss.exe') $binEntries
    } finally { Close-Env $c }
}

function Test-Mixed {
    $c = New-Env 'mixed' -Repo 'AngelosP/tiny-skill-sync-fixtures-public'
    try {
        # Not 'sample': that folder name is ignored by default (sources.rs, DEFAULT_IGNORE).
        $skill = "---`nname: starter`ndescription: Mixed-source fixture`n---`nFixture skill.`n"
        $agent = "---`ndescription: Mixed-source fixture`n---`nFixture agent.`n"
        $rule = "---`napplyTo: '**/*.rs'`n---`nFixture instruction.`n"
        $pin = Push-Upstream $c.Repo $c.Ref @(
            @{ Path = 'issue7/skills/starter/SKILL.md'; Text = $skill }
            @{ Path = 'issue7/custom-agents/review.agent.md'; Text = $agent }
            @{ Path = 'issue7/custom-agents/ignore.instructions.md'; Text = 'ignore' }
            @{ Path = 'issue7/instructions/style.instructions.md'; Text = $rule }
            @{ Path = 'issue7/instructions/ignore.agent.md'; Text = 'ignore' }
        ) 'mixed-source live fixture'
        if (-not (Wait-Maybe { (Get-PublicCommit $c.Repo $c.Ref) -eq $pin } 90 5000)) { throw 'public branch did not reach the fixture commit' }

        $profiles = @(foreach ($name in 'machine-1', 'machine-2') {
            $base = Join-Path $c.Root $name
            $copilot = Join-Path $base 'copilot'
            $envForApp = Get-AnonymousAppEnv $c.Root
            $envForApp.USERPROFILE = Join-Path $base 'user'
            $envForApp.LOCALAPPDATA = Join-Path $base 'local'
            $envForApp.TSS_HOME = Join-Path $base 'home'
            $envForApp.TSS_SKILLS_DIR = Join-Path $copilot 'skills'
            $envForApp.TSS_AGENTS_DIR = Join-Path $copilot 'agents'
            $envForApp.TSS_INSTRUCTIONS_DIR = Join-Path $copilot 'instructions'
            $envForApp.TSS_BENCH_REPORT = Join-Path $c.Root "out\$name-marks.txt"
            foreach ($key in 'USERPROFILE', 'LOCALAPPDATA', 'TSS_HOME', 'TSS_SKILLS_DIR', 'TSS_AGENTS_DIR', 'TSS_INSTRUCTIONS_DIR') {
                if (-not ([IO.Path]::GetFullPath($envForApp[$key])).StartsWith("$($c.Root)\", [StringComparison]::OrdinalIgnoreCase)) {
                    throw "refusing to use $key outside the mixed fixture"
                }
                New-Item -ItemType Directory -Force $envForApp[$key] | Out-Null
            }
            [IO.File]::WriteAllText((Join-Path $envForApp.TSS_HOME 'startup-offer-seen'), "seen`n")
            $envForApp
        })
        $first, $second = $profiles
        $firstState = Join-Path $first.TSS_HOME 'state.json'
        $secondState = Join-Path $second.TSS_HOME 'state.json'
        $configFile = Join-Path $first.TSS_HOME 'config.json'
        $sources = Join-Path $c.Root 'bin\tiny-skill-sync.sources.json'
        $skillsUrl = Get-Address $c 'issue7/skills'
        $agentsUrl = Get-Address $c 'issue7/custom-agents'
        $rulesUrl = Get-Address $c 'issue7/instructions'
        if ((Tss $c @('add', $skillsUrl, '--every', '6h', '--yes') $first).Code -ne 0) { throw 'could not add the Skills folder source' }
        $local = [IO.File]::ReadAllText($configFile) | ConvertFrom-Json
        $skillsId = @($local.sources)[0].id
        $installed = Tss $c @('check', $skillsId) $first
        $localSkill = Join-Path $first.TSS_SKILLS_DIR 'starter\SKILL.md'
        Check 'the Skills folder source installs with a format-3 config' (
            $installed.Code -eq 0 -and $local.version -eq 3 -and @($local.sources).Count -eq 1 -and @($local.sources)[0].lanes.skills -eq $skillsId -and
            (Test-Path -LiteralPath $localSkill) -and [IO.File]::ReadAllText($localSkill) -ceq $skill
        ) "exit $($installed.Code); version $($local.version)"
        $edit = "My local skill edit.`r`n"
        [IO.File]::WriteAllText($localSkill, $edit)

        $repoName = ($c.Repo -split '/')[-1]
        $nested = Join-Path $first.TSS_AGENTS_DIR $repoName
        New-Item -ItemType Directory $nested | Out-Null
        $existing = Join-Path $nested 'review.agent.md'
        $neighbor = Join-Path $nested 'personal.agent.md'
        [IO.File]::WriteAllText($existing, $agent.Replace("`n", "`r`n"))
        [IO.File]::WriteAllText($neighbor, "Hand-written neighbor.`r`n")
        $existingHash = Get-BlobId $existing
        $neighborHash = Get-BlobId $neighbor
        $configHash = Get-BlobId $configFile
        $stateHash = Get-BlobId $firstState
        $preview = Tss $c @('add', $agentsUrl, '--preview') $first
        Check 'CLI preview names the type, match and exact existing destination without writing' (
            $preview.Code -eq 0 -and $preview.Text -match '(?m)^Agents: Sync on\r?$' -and $preview.Text -match '(?m)^  review\.agent\.md\b.*: will sync\r?$' -and $preview.Text -match ('(?m)^\s*Destination: ' + [regex]::Escape($first.TSS_AGENTS_DIR) + '\r?$') -and
            (Get-BlobId $configFile) -eq $configHash -and (Get-BlobId $firstState) -eq $stateHash -and (Get-Entries $nested) -eq 'personal.agent.md,review.agent.md'
        )
        if ((Tss $c @('portable') $first).Code -ne 0) { throw 'could not export the Skills folder source' }
        $c.Tray = Start-E2eTray $c @() $second
        [void](Wait-Live { Test-Path -LiteralPath (Join-Path $second.TSS_SKILLS_DIR 'starter\SKILL.md') } 'the tray to install the shared skill' 90)
        $win = Open-Window $c.Tray
        [void](Wait-Quiet $second.TSS_BENCH_REPORT 4)
        $readShared = { try { [IO.File]::ReadAllText($sources) | ConvertFrom-Json } catch { $null } }
        $sourceAt = { param($Path) @((& $readShared).sources | Where-Object { $_.path -eq $Path })[0] }
        # A switch in the Sources group of Settings (0 Skills, 1 Agents, 2 Instructions), saved in the shared file.
        $globalSwitch = {
            param([int]$Kind, [bool]$On)
            $name = @('skills', 'agents', 'instructions')[$Kind]
            Click-Ui $win $UiPanel.Nav $UiId.NavSettings
            [void](Wait-Live { (Find-Ui $win $UiPanel.Page ($UiId.GlobalType + $Kind)) -ne [IntPtr]::Zero } 'the Sources switches in Settings' 10)
            if ((Get-Checked $win $UiPanel.Page ($UiId.GlobalType + $Kind)) -ne $On) { Click-Ui $win $UiPanel.Page ($UiId.GlobalType + $Kind) }
            [void](Wait-Live {
                    $g = (& $readShared).global
                    $saved = -not ($g -and $g.types -and $g.types.PSObject.Properties[$name] -and $g.types.$name -eq $false)
                    $saved -eq $On -and (Get-Checked $win $UiPanel.Page ($UiId.GlobalType + $Kind)) -eq $On
                } "the global $name switch to be saved $(if ($On) { 'on' } else { 'off' })" 10)
        }
        # Turns one type of the source at this folder off on its own page, and returns the page's rows.
        $sourceTypeOff = {
            param($Path, [int]$Kind)
            $name = @('skills', 'agents', 'instructions')[$Kind]
            $row = Wait-Live { @(Read-Nav $win | Where-Object { $_.Folder -eq $Path })[0] } "the list row of $Path" 30
            Open-Repo $win $row.Index
            Expand-SourceSections $win
            Choose-Ui $win $UiPanel.Page ($UiId.SourceType + $Kind) 'Off'
            [void](Wait-Live { $s = & $sourceAt $Path; if ($s -and $s.types -and $s.types.PSObject.Properties[$name] -and $s.types.$name -eq $false) { $true } } "$Path to save $name off" 10)
        }
        $previewInTray = {
            param($Url)
            Click-Ui $win $UiPanel.Nav $UiId.NavAdd
            $ask = Wait-Live { $d = Find-Ask $c.Tray; if ($d -ne [IntPtr]::Zero) { $d } } 'the Add source question' 10
            Set-UiText (Get-Ui $ask $AskPanel $AskId.Edit) $Url
            Click-Ui $ask $AskPanel $AskId.Ok
            [void](Wait-Live { (Read-Ui $win $UiPanel.Page $UiId.ConfirmSource) -eq 'Add and keep in sync' } 'the read-only source preview' 60 -Explain {
                $info = Read-Ui $win $UiPanel.Page $UiId.InfoText
                $dialog = Find-Ask $c.Tray
                $detail = if ($dialog -ne [IntPtr]::Zero -and (Read-Ui $dialog $AskPanel $AskId.Heading) -eq 'Add source') {
                    "; Add source hint: '$(Read-Ui $dialog $AskPanel $AskId.Hint)'"
                } else { '; no open Add source question' }
                "$(& $trayShowed); preview detail: '$info'$detail"
            })
            Read-SourcePage $win
        }
        # What the tray showed instead of an installation: its status line (a refused click says why there), the page
        # (a save that failed says why there) and its last jobs.
        $trayShowed = {
            $page = ((Read-SourcePage $win) -replace '\s+', ' ')
            if ($page.Length -gt 240) { $page = $page.Substring(0, 240) + '...' }
            $jobs = @(Read-Marks $second.TSS_BENCH_REPORT | Select-Object -Last 6 | ForEach-Object { $_.Mark }) -join ', '
            "status: '$(Read-Ui $win $UiPanel.Hero $UiId.HeroSub)'; page: '$page'; last jobs: $jobs"
        }

        # The custom-agents folder holds an agent and an instructions file. With instructions off in Settings, the
        # preview finds both, and only the agent would sync.
        & $globalSwitch 2 $false
        [void](Save-Shot $win 'mixed-settings-instructions-off')
        $sourceHash = Get-BlobId $sources
        $previewText = & $previewInTray $agentsUrl
        [void](Save-Shot $win 'mixed-agent-preview')
        $previewRows = @(Read-Skills $win)
        Check 'the tray preview shows both found rows, keeps the off type visible, and writes nothing' (
            $previewText -match 'Agents \(1\), expanded\.' -and $previewText -match 'Instructions \(1 \u00B7 Sync off\), expanded\.' -and
            $previewRows.Count -eq 2 -and @($previewRows | Where-Object { $_.Tag -ne 'Preview' -or $_.Buttons.Count }).Count -eq 0 -and
            @($previewRows | Where-Object { $_.Name -eq 'review.agent.md' }).Count -eq 1 -and
            @($previewRows | Where-Object { $_.Name -eq 'ignore.instructions.md' }).Count -eq 1 -and
            $previewText -match 'Preview only\. Nothing has been saved or installed\.' -and
            (Read-Ui $win $UiPanel.Page $UiId.ConfirmSource) -eq 'Add and keep in sync' -and
            -not (Get-Checked $win $UiPanel.Page $UiId.Enabled) -and
            (Test-SourceSettingsEditable $win) -and
            (Get-BlobId $sources) -eq $sourceHash -and (Get-Entries $second.TSS_AGENTS_DIR) -eq ''
        ) ($previewText -replace '\s+', ' ')
        Click-Ui $win $UiPanel.Page $UiId.CancelSource
        [void](Wait-Live { $null -eq (Read-Ui $win $UiPanel.Page $UiId.ConfirmSource) } 'the preview to close')
        Check 'cancel leaves the shared settings and installed files alone' ((Get-BlobId $sources) -eq $sourceHash -and (Get-Entries $second.TSS_AGENTS_DIR) -eq '')
        [void](& $previewInTray $agentsUrl)
        $checks = Get-MarkCount $second.TSS_BENCH_REPORT 'job-check'
        Click-Ui $win $UiPanel.Page $UiId.ConfirmSource
        $flatAgent = Join-Path $second.TSS_AGENTS_DIR 'review.agent.md'
        [void](Wait-Live { (Test-Path -LiteralPath $flatAgent) -and (Get-MarkCount $second.TSS_BENCH_REPORT 'job-check') -gt $checks } 'tray installation of the agent' 90 -Explain $trayShowed)
        Check 'with instructions off, the folder source does not install its instructions file' ((Get-Entries $second.TSS_INSTRUCTIONS_DIR) -eq '')
        & $sourceTypeOff 'issue7/custom-agents' 2
        & $globalSwitch 2 $true

        Click-Ui $win $UiPanel.Nav $UiId.NavAdd
        $duplicateAsk = Wait-Live { $d = Find-Ask $c.Tray; if ($d -ne [IntPtr]::Zero) { $d } } 'the duplicate source question' 10
        Set-UiText (Get-Ui $duplicateAsk $AskPanel $AskId.Edit) $agentsUrl
        Click-Ui $duplicateAsk $AskPanel $AskId.Ok
        [void](Wait-Live { (Find-Ask $c.Tray) -eq [IntPtr]::Zero } 'the duplicate source question to close')
        $agentId = (& $sourceAt 'issue7/custom-agents').id
        $refusal = Wait-Maybe { $t = Read-Ui $win $UiPanel.Page $UiId.InfoText; if ($t -and $t -ceq "This source is already set up. Its ID is '$agentId'.") { $t } } 10
        Check 'adding the same folder again is refused with the ID of the saved source' ($null -ne $refusal -and $null -eq (Read-Ui $win $UiPanel.Page $UiId.ConfirmSource)) (Read-Ui $win $UiPanel.Page $UiId.InfoText)
        Click-Ui $win $UiPanel.Nav $UiId.NavAdd
        $reopenedAsk = Wait-Live { $d = Find-Ask $c.Tray; if ($d -ne [IntPtr]::Zero) { $d } } 'Add Source to reopen after the duplicate error' 10
        $reopenedAddress = [TssLive]::Text((Get-Ui $reopenedAsk $AskPanel $AskId.Edit))
        Check 'the duplicate source keeps its typed URL when Add Source is reopened, and no type is asked for' (
            $reopenedAddress -eq $agentsUrl -and $null -eq (Read-Ui $reopenedAsk $AskPanel $AskId.Choice)
        ) "URL: '$reopenedAddress'; choice: $(Read-Ui $reopenedAsk $AskPanel $AskId.Choice)"
        Click-Ui $reopenedAsk $AskPanel $AskId.Cancel
        [void](Wait-Live { (Find-Ask $c.Tray) -eq [IntPtr]::Zero } 'the reopened Add Source question to close')

        # The instructions folder holds an instructions file and an agent: the same again with agents off.
        & $globalSwitch 1 $false
        $previewText = & $previewInTray $rulesUrl
        $previewRows = @(Read-Skills $win)
        Check 'the instructions folder preview shows both found rows and keeps the off type visible' (
            $previewText -match 'Instructions \(1\), expanded\.' -and $previewText -match 'Agents \(1 \u00B7 Sync off\), expanded\.' -and
            $previewRows.Count -eq 2 -and @($previewRows | Where-Object { $_.Tag -ne 'Preview' -or $_.Buttons.Count }).Count -eq 0 -and
            @($previewRows | Where-Object { $_.Name -eq 'style.instructions.md' }).Count -eq 1 -and
            @($previewRows | Where-Object { $_.Name -eq 'ignore.agent.md' }).Count -eq 1
        ) ($previewText -replace '\s+', ' ')
        $checks = Get-MarkCount $second.TSS_BENCH_REPORT 'job-check'
        Click-Ui $win $UiPanel.Page $UiId.ConfirmSource
        $flatRule = Join-Path $second.TSS_INSTRUCTIONS_DIR 'style.instructions.md'
        [void](Wait-Live { (Test-Path -LiteralPath $flatRule) -and (Get-MarkCount $second.TSS_BENCH_REPORT 'job-check') -gt $checks } 'tray installation of the instruction' 90 -Explain $trayShowed)
        & $sourceTypeOff 'issue7/instructions' 1
        & $globalSwitch 1 $true
        [void](Wait-Quiet $second.TSS_BENCH_REPORT 4)

        # One row per source, each with the types it found; a type that is off says so.
        $want = [ordered]@{ 'issue7/skills' = 'Skills 1'; 'issue7/custom-agents' = 'Agents 1, Instructions: Sync off'; 'issue7/instructions' = 'Agents: Sync off, Instructions 1' }
        $rows = Wait-Maybe {
            $n = @(Read-Nav $win)
            $ok = $n.Count -eq 3 -and @($want.Keys | Where-Object { $k = $_; @($n | Where-Object { $_.Folder -eq $k -and $_.Kinds -eq $want[$k] -and $_.Sub -eq 'Up to date' -and $_.Branch -eq $c.Ref }).Count -ne 1 }).Count -eq 0
            if ($ok) { $n }
        } 30
        Check 'the list has one row per source, each naming its folder, branch, types and status' ($null -ne $rows) (Show-Nav $win)
        $pic = Save-Shot $win 'mixed-sources'
        Test-Painted $pic $win 'three sources' @(@($UiPanel.Nav, $UiId.NavRepo), @($UiPanel.Nav, ($UiId.NavRepo + 1)), @($UiPanel.Nav, ($UiId.NavRepo + 2)))
        Test-Layout $win 'three sources'
        $row = @(Read-Nav $win | Where-Object { $_.Folder -eq 'issue7/custom-agents' })[0]
        Open-Repo $win $row.Index
        $types = @(0..3 | ForEach-Object { (Read-Ui $win $UiPanel.Page ($UiId.SourceType + $_)) -replace "`r?`n", ' / ' })
        Check 'the source page shows the What to sync choice of every type, with Instructions off' (
            $types[0] -eq 'Sync skills / Default (On)' -and $types[1] -eq 'Sync agents / Default (On)' -and $types[2] -match '^Sync instruction files / Off$' -and $types[3] -eq 'Sync plugins / Default (On)'
        ) ($types -join ' ;; ')
        $items = @(Wait-Maybe { $s = @(Read-Skills $win); if ($s.Count -gt 0) { , $s } } 30)
        Check 'its page lists only the agent: the instructions file it never installed has no row' (
            $items.Count -eq 1 -and $items[0].Name -like 'review*' -and $items[0].Tag -match '^(Installed|Up to date)$'
        ) (($items | ForEach-Object { "$($_.Name) / $($_.Tag)" }) -join ' ;; ')
        $pic = Save-Shot $win 'mixed-agent-page'
        Test-Painted $pic $win 'a mixed source page' @(@($UiPanel.Page, $UiId.Title), @($UiPanel.Page, ($UiId.SourceType + 2)))
        # With What to sync open, its Destinations card can put the items below the bottom of the window.
        Show-PageControl $win $UiId.Skill
        Test-Painted (Save-Shot $win 'mixed-agent-page-items') $win 'a mixed source page, scrolled to its items' (,@($UiPanel.Page, $UiId.Skill))
        Show-PageControl $win $UiId.Title
        Test-Layout $win 'a mixed source page'

        $shared = & $readShared
        $agentSource = & $sourceAt 'issue7/custom-agents'
        $ruleSource = & $sourceAt 'issue7/instructions'
        $agentId = $agentSource.id
        $ruleId = $ruleSource.id
        if (-not $agentId -or -not $ruleId) { throw 'the tray did not save both folder sources' }
        $agentLane = $agentSource.lanes.agents
        $ruleLane = $ruleSource.lanes.instructions
        Check 'the shared file keeps each source''s own type choice, and the global switches back on' (
            $shared.version -eq 3 -and $agentSource.types.instructions -eq $false -and $ruleSource.types.agents -eq $false -and
            -not ($shared.global -and $shared.global.types) -and $agentLane -and $ruleLane
        ) ($shared | ConvertTo-Json -Depth 6 -Compress)
        $ambiguous = Tss $c @('check', $c.Repo) $first
        $installAgent = Tss $c @('check', $agentId) $first
        $rules = Tss $c @('check', $ruleId) $first
        Check 'CLI needs exact IDs and installs the agent in the root despite a matching nested copy' (
            $ambiguous.Code -eq 3 -and $ambiguous.Text -match 'use the id' -and $installAgent.Code -eq 0 -and
            $installAgent.Text -match 'Installed review\.agent\.md' -and $rules.Code -eq 0
        ) "exit $($ambiguous.Code), $($installAgent.Code), $($rules.Code)"
        Check 'both profiles have only the expected files in all three destinations' (
            (Get-Entries $first.TSS_AGENTS_DIR) -eq ((@($repoName, 'review.agent.md') | Sort-Object) -join ',') -and (Get-Entries $nested) -eq 'personal.agent.md,review.agent.md' -and
            [IO.File]::ReadAllText((Join-Path $first.TSS_AGENTS_DIR 'review.agent.md')) -ceq $agent -and
            (Get-Entries $second.TSS_AGENTS_DIR) -eq 'review.agent.md' -and [IO.File]::ReadAllText($flatAgent) -ceq $agent -and
            (Get-Entries $first.TSS_INSTRUCTIONS_DIR) -eq 'style.instructions.md' -and (Get-Entries $second.TSS_INSTRUCTIONS_DIR) -eq 'style.instructions.md' -and
            [IO.File]::ReadAllText($flatRule) -ceq $rule -and [IO.File]::ReadAllText((Join-Path $first.TSS_INSTRUCTIONS_DIR 'style.instructions.md')) -ceq $rule -and
            (Get-Entries $first.TSS_SKILLS_DIR) -eq 'starter' -and (Get-Entries $second.TSS_SKILLS_DIR) -eq 'starter'
        ) "first: $(Get-Entries $first.TSS_AGENTS_DIR) | $(Get-Entries $first.TSS_INSTRUCTIONS_DIR); second: $(Get-Entries $second.TSS_AGENTS_DIR) | $(Get-Entries $second.TSS_INSTRUCTIONS_DIR)"
        Check 'the nested copy, local skill edit and handwritten neighbor retain their exact bytes' (
            (Get-BlobId $existing) -eq $existingHash -and (Get-BlobId $neighbor) -eq $neighborHash -and [IO.File]::ReadAllText($localSkill) -ceq $edit
        )
        $a = [IO.File]::ReadAllText($firstState) | ConvertFrom-Json
        $b = [IO.File]::ReadAllText($secondState) | ConvertFrom-Json
        # Types that list nothing keep their poll times in state.json (lane_polls), which is format 3.
        Check 'shared IDs, independent ownership and work folders' (
            $a.version -eq 3 -and $b.version -eq 3 -and $null -ne $a.repos.$skillsId -and $null -ne $b.repos.$skillsId -and
            $a.skills_dir -eq $first.TSS_SKILLS_DIR -and $b.skills_dir -eq $second.TSS_SKILLS_DIR -and
            $a.loose_sources.$agentLane.binding.root -eq $first.TSS_AGENTS_DIR -and -not $a.loose_sources.$agentLane.binding.child -and
            $b.loose_sources.$agentLane.binding.root -eq $second.TSS_AGENTS_DIR -and -not $b.loose_sources.$agentLane.binding.child -and
            $a.loose_sources.$ruleLane.binding.root -eq $first.TSS_INSTRUCTIONS_DIR -and $b.loose_sources.$ruleLane.binding.root -eq $second.TSS_INSTRUCTIONS_DIR -and
            (Test-Path -LiteralPath (Join-Path (Split-Path -Parent $first.TSS_AGENTS_DIR) '.tss-leaf-work\.owner')) -and
            (Test-Path -LiteralPath (Join-Path (Split-Path -Parent $second.TSS_AGENTS_DIR) '.tss-leaf-work\.owner')) -and
            (Get-BlobId $configFile) -eq $configHash
        ) ("lanes $agentLane, $ruleLane; versions $($a.version), $($b.version); agents $($a.loose_sources.$agentLane.binding.root)\" +
            "$($a.loose_sources.$agentLane.binding.child), $($b.loose_sources.$agentLane.binding.root)\$($b.loose_sources.$agentLane.binding.child); " +
            "instructions $($a.loose_sources.$ruleLane.binding.root), $($b.loose_sources.$ruleLane.binding.root); config unchanged $((Get-BlobId $configFile) -eq $configHash)")
    } finally { Close-Env $c }
}

function Test-Changes {
    $c = New-Env 'changes'
    try {
        Start-Installed $c
        $stamp0 = Get-DiskStamp $c.Skills
        $ms = Invoke-TrayCheck $c.Tray $c.Report
        Check 'a check with nothing new writes nothing' ((Get-DiskStamp $c.Skills) -eq $stamp0) ('{0:N0} ms' -f $ms)
        $looks0 = Get-MarkCount $c.Report 'job-look'
        for ($n = 1; $n -le 6; $n++) {
            $marker = 'm{0}-{1}' -f $n, [guid]::NewGuid().ToString('N').Substring(0, 6)
            $change = Get-FixtureChange $n $c.Skills $marker
            [void](Push-Upstream $c.Repo $c.Branch $change.Push "live: $($change.What)")
            $pushed = Get-Date
            $tries = 0
            $arrived = $false
            while (-not $arrived -and $tries -lt 4) {
                if ($tries -gt 0) { Start-Sleep -Seconds 5 }
                $tries++
                $ms = Invoke-TrayCheck $c.Tray $c.Report
                $arrived = [bool](& $change.Arrived)
            }
            $took = ((Get-Date) - $pushed).TotalSeconds
            Check "change $n ($($change.What)) reached the disk" $arrived ('{0} check(s); the last took {1:N0} ms; {2:N1} s after the push' -f $tries, $ms, $took)
            $diff = Compare-WithUpstream $c.Skills $c.Repo $c.Branch 'skills'
            Check "after change $n the folder equals upstream" ($diff.Count -eq 0) (($diff | Select-Object -First 4) -join '; ')
        }
        Wait-Settled $c
        $all = @(Read-Marks $c.Report).Count
        Start-Sleep -Seconds 15
        Check 'after the changes the app is idle again: no job ran by itself for 15 s' (@(Read-Marks $c.Report).Count -eq $all)
        Note ('job-look ran {0} time(s) for 6 changes and 1 untouched check' -f ((Get-MarkCount $c.Report 'job-look') - $looks0))
    } finally { Close-Env $c }
}

# ---------------------------------------------------------------- local-edit

function Test-LocalEdit {
    $c = New-Env 'local-edit'
    try {
        Start-Installed $c
        $alphaMd = Join-Path $c.Skills 'alpha\SKILL.md'
        $guide = Join-Path $c.Skills 'alpha\references\guide.md'
        $guideBefore = Get-BlobId $guide

        $looks = Get-MarkCount $c.Report 'job-look'
        [IO.File]::AppendAllText($alphaMd, "`nmy own line`n")
        [void](Wait-Live { (Get-MarkCount $c.Report 'job-look') -gt $looks } 'the app to look again after the edit' 20)
        $win = Open-Window $c.Tray
        Open-Repo $win 0
        $alphaRow = Wait-Maybe { $r = @(Read-Skills $win | Where-Object { $_.Name -eq 'alpha' -and $_.Tag -eq 'Edited on this PC' }); if ($r.Count -ge 1) { $r[0] } } 10
        $rows = @(Read-Skills $win)
        Check 'the window, without being asked, shows alpha as edited, with what changed' ($null -ne $alphaRow -and $alphaRow.Detail -match 'Edited locally') (($rows | ForEach-Object { "$($_.Name): $($_.Tag)" }) -join ' | ')
        Close-Window $c.Tray

        [void](Push-Upstream $c.Repo $c.Branch @(@{ Path = 'skills/alpha/references/guide.md'; Text = "# Guide`n`nupstream moved on`n" }, @{ Path = 'skills/beta/SKILL.md'; Text = "---`nname: beta`ndescription: beta moved on`n---`n" }) 'live: alpha and beta change')
        $tries = 0
        do { $tries++; [void](Invoke-TrayCheck $c.Tray $c.Report); $betaNew = (Read-Skill $c 'beta\SKILL.md') -match 'moved on'; if (-not $betaNew) { Start-Sleep 5 } } while (-not $betaNew -and $tries -lt 4)
        Check 'the sibling (beta) was updated' $betaNew "$tries check(s)"
        Check 'alpha kept my edit' ((Read-Skill $c 'alpha\SKILL.md') -match 'my own line')
        Check 'alpha was not half updated: its other file is as before' ((Get-BlobId $guide) -eq $guideBefore)
        $r = Tss $c @('status')
        Check 'status says alpha needs attention and offers the way out' ($r.Code -eq 1 -and $r.Text -match 'alpha' -and $r.Text -match "tss resolve $($c.Id) alpha replace") ''

        $r = Tss $c @('resolve', $c.Id, 'alpha', 'replace')
        Check 'resolve replace: ok' ($r.Code -eq 0) ''
        $diff = Compare-Skill $c 'alpha'
        Check 'alpha now equals upstream' ($diff.Count -eq 0) ($diff -join '; ')
        # engine.lock is skipped: the app holds it shut while a job runs, such as the look the resolve's change starts.
        $saved = @(Get-ChildItem -LiteralPath $c.Root -Recurse -File -Force -ErrorAction SilentlyContinue | Where-Object { $_.FullName -notlike "$($c.Skills)\*" -and $_.FullName -notlike "$($c.Root)\bin\*" -and $_.FullName -notlike "$($c.Root)\out\*" -and $_.Name -ne 'engine.lock' } | Select-String -SimpleMatch 'my own line' -List)
        Check 'my replaced edit was saved in a backup' ($saved.Count -ge 1) (($saved | ForEach-Object { $_.Path.Substring($c.Root.Length) }) -join ', ')

        [IO.File]::AppendAllText($alphaMd, "`nsecond edit`n")
        [void](Push-Upstream $c.Repo $c.Branch @(@{ Path = 'skills/alpha/references/guide.md'; Text = "# Guide`n`nupstream moved on again`n" }) 'live: alpha changes again')
        $tries = 0
        do { $tries++; [void](Invoke-TrayCheck $c.Tray $c.Report); $r = Tss $c @('status'); $seen = $r.Text -match 'held|Edited locally'; if (-not $seen) { Start-Sleep 5 } } while (-not $seen -and $tries -lt 4)
        Check 'a second edit and a second upstream change: held again' ((Read-Skill $c 'alpha\SKILL.md') -match 'second edit' -and (Read-Skill $c 'alpha\references\guide.md') -notmatch 'again')
        $r = Tss $c @('resolve', $c.Id, 'alpha', 'keep')
        Check 'resolve keep: ok' ($r.Code -eq 0) ''
        [void](Push-Upstream $c.Repo $c.Branch @(@{ Path = 'skills/alpha/references/guide.md'; Text = "# Guide`n`nupstream a third time`n" }) 'live: alpha a third time')
        [void](Invoke-TrayCheck $c.Tray $c.Report)
        Start-Sleep -Seconds 6
        [void](Invoke-TrayCheck $c.Tray $c.Report)
        Check 'a skill kept as mine is never touched again' ((Read-Skill $c 'alpha\SKILL.md') -match 'second edit' -and (Read-Skill $c 'alpha\references\guide.md') -notmatch 'third')
        $r = Tss $c @('status')
        Check 'status says it is kept as mine, with the way back' ($r.Text -match 'Kept as yours' -and $r.Text -match 'manage') ''
        $r = Tss $c @('resolve', $c.Id, 'alpha', 'manage')
        Check 'resolve manage: ok' ($r.Code -eq 0) ''
        [void](Invoke-TrayCheck $c.Tray $c.Report)
        Wait-Settled $c
        $r = Tss $c @('check')
        Check 'after manage again, the next check does not overwrite my edited alpha, and says why' ($r.Code -eq 1 -and $r.Text -match 'alpha' -and $r.Text -match 'a folder with this name already exists' -and (Read-Skill $c 'alpha\SKILL.md') -match 'second edit') "exit $($r.Code)"
        # Known and documented (the plan, "hold visibility"): that hold is told by the check and shown by the running
        # app, but status, which reads no network, does not list it.
        $r = Tss $c @('status')
        Note ('status afterwards says: ' + (($r.Text -split "`r?`n" | Where-Object { $_ -match 'alpha|Up to date' }) -join ' | '))
    } finally { Close-Env $c }
}

# ---------------------------------------------------------------- converged

# The case that looked like a bug: a skill edited here, with the same edit then pushed to GitHub. The folder equals
# what GitHub has, so the app must stop calling it edited, without writing a byte, and one GitHub does not have must
# stay held.
function Test-Converged {
    $c = New-Env 'converged'
    try {
        Start-Installed $c
        $alphaMd = Join-Path $c.Skills 'alpha\SKILL.md'
        $betaMd = Join-Path $c.Skills 'beta\SKILL.md'
        $gammaMd = Join-Path $c.Skills 'gamma\SKILL.md'

        # Alpha's edit has Windows line endings, which GitHub's copy will not have (it must read GitHub's file to
        # tell). Beta's will be on GitHub byte for byte (the file listing alone tells). Gamma's will not be on GitHub.
        $alphaText = (Read-Skill $c 'alpha\SKILL.md') + "`nmy own line`n"
        $betaText = (Read-Skill $c 'beta\SKILL.md') + "`nmy own line`n"
        $gammaText = (Read-Skill $c 'gamma\SKILL.md') + "`nmy own line`n"
        $looks = Get-MarkCount $c.Report 'job-look'
        [IO.File]::WriteAllText($alphaMd, $alphaText.Replace("`n", "`r`n"))
        [IO.File]::WriteAllText($betaMd, $betaText)
        [IO.File]::WriteAllText($gammaMd, $gammaText)
        $mine = @{ alpha = Get-BlobId $alphaMd; beta = Get-BlobId $betaMd; gamma = Get-BlobId $gammaMd }
        [void](Wait-Live { (Get-MarkCount $c.Report 'job-look') -gt $looks } 'the app to look again after the edits' 20)
        [void](Wait-Quiet $c.Report)
        $r = Tss $c @('status')
        Check 'before anything is pushed, status calls all three edited' ($r.Text -match 'alpha: Edited locally' -and $r.Text -match 'beta: Edited locally' -and $r.Text -match 'gamma: Edited locally') ''

        [void](Push-Upstream $c.Repo $c.Branch @(
            @{ Path = 'skills/alpha/SKILL.md'; Text = $alphaText },
            @{ Path = 'skills/beta/SKILL.md'; Text = $betaText },
            @{ Path = 'skills/gamma/SKILL.md'; Text = $gammaText + "and GitHub's own line`n" }
        ) 'live: the edits made here, pushed too (gamma differently)')
        $tries = 0
        do {
            $tries++
            [void](Invoke-TrayCheck $c.Tray $c.Report)
            $r = Tss $c @('status')
            $settled = $r.Text -notmatch 'alpha: Edited locally' -and $r.Text -notmatch 'beta: Edited locally'
            if (-not $settled) { Start-Sleep 5 }
        } while (-not $settled -and $tries -lt 4)
        Check 'a check marks alpha and beta as in sync: status stops calling them edited' $settled "$tries check(s)"
        Check 'gamma, whose edit GitHub does not have, is still edited, and status asks for attention' ($r.Code -eq 1 -and $r.Text -match 'gamma: Edited locally') "exit $($r.Code)"
        $backups = @(Get-ChildItem -LiteralPath (Join-Path $c.Root '.tss-work') -Directory -Filter 'backup-*' -ErrorAction SilentlyContinue)
        Check 'nothing was written: my three files are exactly as I left them, and no backup was made' ((Get-BlobId $alphaMd) -eq $mine.alpha -and (Get-BlobId $betaMd) -eq $mine.beta -and (Get-BlobId $gammaMd) -eq $mine.gamma -and $backups.Count -eq 0) "$($backups.Count) backup(s)"
        Check 'beta equals upstream byte for byte, and alpha does apart from its line endings' ((Compare-Skill $c 'beta').Count -eq 0 -and (Read-Skill $c 'alpha\SKILL.md').Replace("`r`n", "`n") -eq $alphaText) ''

        $win = Open-Window $c.Tray
        Open-Repo $win 0
        $gammaRow = Wait-Maybe { $g = @(Read-Skills $win | Where-Object { $_.Name -eq 'gamma' -and $_.Tag -eq 'Edited on this PC' }); if ($g.Count -ge 1) { $g[0] } } 10
        $rows = @(Read-Skills $win)
        $tag = @{}
        foreach ($row in $rows) { $tag[$row.Name] = $row.Tag }
        Check 'the window no longer calls alpha or beta edited, and still says so of gamma' ($null -ne $gammaRow -and $tag['alpha'] -match '^(Installed|Up to date)$' -and $tag['beta'] -match '^(Installed|Up to date)$') (($rows | ForEach-Object { "$($_.Name): $($_.Tag)" }) -join ' | ')
        Close-Window $c.Tray

        # Marked as in sync must mean managed again: the next change GitHub makes to alpha is simply installed. An
        # update puts the whole skill back as GitHub has it, so alpha ends up with GitHub's line endings too.
        [void](Push-Upstream $c.Repo $c.Branch @(@{ Path = 'skills/alpha/references/guide.md'; Text = "# Guide`n`nupstream moved on after the catch-up`n" }) 'live: alpha moves on')
        $tries = 0
        do { $tries++; [void](Invoke-TrayCheck $c.Tray $c.Report); $guideNew = (Read-Skill $c 'alpha\references\guide.md') -match 'after the catch-up'; if (-not $guideNew) { Start-Sleep 5 } } while (-not $guideNew -and $tries -lt 4)
        Check 'alpha, in sync now, takes the next upstream change like any other skill' $guideNew "$tries check(s)"
        $alphaDiff = Compare-Skill $c 'alpha'
        Check 'and that update left alpha exactly as GitHub has it' ($alphaDiff.Count -eq 0) ($alphaDiff -join ', ')
        Check 'gamma, still held, was not touched by it' ((Get-BlobId $gammaMd) -eq $mine.gamma) ''
        Wait-Settled $c
        $all = @(Read-Marks $c.Report).Count
        Start-Sleep -Seconds 15
        Check 'the app is idle again: no job ran by itself for 15 s' (@(Read-Marks $c.Report).Count -eq $all)
    } finally { Close-Env $c }
}

# ---------------------------------------------------------------- edit-stopped: the key guarantee

function Test-EditStopped {
    $c = New-Env 'edit-stopped'
    try {
        Start-Installed $c
        Stop-LiveTray $c.Tray
        Check 'the app has quit' $c.Tray.HasExited

        $alphaGuide = Join-Path $c.Skills 'alpha\references\guide.md'
        $betaMd = Join-Path $c.Skills 'beta\SKILL.md'
        $gammaMd = Join-Path $c.Skills 'gamma\SKILL.md'
        $before = @{ guide = Get-Item -LiteralPath $alphaGuide; beta = Get-Item -LiteralPath $betaMd }
        $sizes = @{ guide = $before.guide.Length; beta = $before.beta.Length }
        $times = @{ guide = $before.guide.LastWriteTimeUtc; beta = $before.beta.LastWriteTimeUtc }
        $blobGuide = Get-BlobId $alphaGuide
        $blobBeta = Get-BlobId $betaMd

        # (a) a same-size edit with the time put back, in a skill that upstream does not touch;
        # (b) the same in a skill that upstream does change: only the content tells them apart from "untouched";
        # (c) a deleted file, and an added file, which is mine and so is never reported.
        Set-SameSizeEdit $alphaGuide
        Set-SameSizeEdit $betaMd
        [IO.File]::WriteAllText((Join-Path $c.Skills 'alpha\added-while-stopped.txt'), "mine`n")
        Remove-Item -LiteralPath (Join-Path $c.Skills 'alpha\scripts\hello.ps1')
        $guideNow = Get-Item -LiteralPath $alphaGuide
        $betaNow = Get-Item -LiteralPath $betaMd
        Check 'the same-size edits really kept size and last-write time (the hard case)' ($guideNow.Length -eq $sizes.guide -and $guideNow.LastWriteTimeUtc -eq $times.guide -and $betaNow.Length -eq $sizes.beta -and $betaNow.LastWriteTimeUtc -eq $times.beta) ''
        Check 'and the content really differs' ((Get-BlobId $alphaGuide) -ne $blobGuide -and (Get-BlobId $betaMd) -ne $blobBeta)
        $mineGuide = Get-BlobId $alphaGuide
        $mineBeta = Get-BlobId $betaMd

        [void](Push-Upstream $c.Repo $c.Branch @(@{ Path = 'skills/beta/SKILL.md'; Text = "---`nname: beta`ndescription: upstream beta while stopped`n---`n" }, @{ Path = 'skills/gamma/SKILL.md'; Text = "---`nname: gamma`ndescription: upstream gamma while stopped`n---`n" }) 'live: beta and gamma change while the app is stopped')

        [void](Start-Tray $c)
        [void](Wait-Live { (Get-MarkCount $c.Report 'job-startup') -ge 1 } 'the start-up job' 60)
        [void](Wait-Quiet $c.Report)
        $startup = @(Read-Marks $c.Report | Where-Object { $_.Mark -eq 'job-startup' }) | Select-Object -First 1
        Note ('start-up job took {0:N0} ms' -f $startup.TookMs)
        Check 'start-up never touched the network or the files it flagged' ((Get-BlobId $alphaGuide) -eq $mineGuide -and (Get-BlobId $betaMd) -eq $mineBeta -and (Read-Skill $c 'gamma\SKILL.md') -notmatch 'while stopped')

        $win = Open-Window $c.Tray
        Open-Repo $win 0
        $rows = @(Read-Skills $win)
        $byName = @{}
        foreach ($row in $rows) { $byName[$row.Name] = "$($row.Tag): $($row.Detail)" }
        Note ('the window shows, before any check: ' + (($rows | ForEach-Object { "$($_.Name): $($_.Tag)" + $(if ($_.Detail) { " ($($_.Detail))" } else { '' }) }) -join ' | '))
        Check 'the window flags alpha (same-size edit, deleted file) at start-up, and not the file I added' ($byName['alpha'] -match '^Edited on this PC: Edited locally' -and $byName['alpha'] -notmatch 'added-while-stopped') $byName['alpha']
        Check 'the window flags beta (same-size edit) at start-up' ($byName['beta'] -match '^Edited on this PC: Edited locally') $byName['beta']
        Check 'the window does not flag gamma, which nobody touched' ($byName.ContainsKey('gamma') -and $byName['gamma'] -notmatch 'Edited|held') $byName['gamma']
        Close-Window $c.Tray
        $r = Tss $c @('status')
        Check 'tss status says the same' ($r.Text -match 'alpha: Edited locally' -and $r.Text -match 'beta: Edited locally') ''

        $tries = 0
        do { $tries++; [void](Invoke-TrayCheck $c.Tray $c.Report); $gammaNew = (Read-Skill $c 'gamma\SKILL.md') -match 'while stopped'; if (-not $gammaNew) { Start-Sleep 5 } } while (-not $gammaNew -and $tries -lt 4)
        Check 'a check then updated gamma (nobody touched it)' $gammaNew "$tries check(s)"
        Check 'it left my same-size edit in beta alone, although upstream changed beta' ((Get-BlobId $betaMd) -eq $mineBeta -and (Read-Skill $c 'beta\SKILL.md') -notmatch 'while stopped')
        Check 'it left alpha alone: edit, deleted file, and the file I added' ((Get-BlobId $alphaGuide) -eq $mineGuide -and (Test-Path -LiteralPath (Join-Path $c.Skills 'alpha\added-while-stopped.txt')) -and -not (Test-Path -LiteralPath (Join-Path $c.Skills 'alpha\scripts\hello.ps1')))
    } finally { Close-Env $c }
}

# ---------------------------------------------------------------- holds

function Test-Holds {
    $c = New-Env 'holds'
    try {
        Add-Repo $c
        $r = Tss $c @('check')
        Check 'installed: exit 0' ($r.Code -eq 0 -and (Get-SkillNames $c).Count -eq 3) ((Get-SkillNames $c) -join ',')

        Remove-Item -LiteralPath (Join-Path $c.Skills 'beta') -Recurse -Force
        $r = Tss $c @('status')
        Check 'a skill I deleted is reported as deleted locally' ($r.Text -match 'beta: Deleted locally') ''
        $r = Tss $c @('check')
        Check 'a check does not bring it back by itself' (-not (Test-Path -LiteralPath (Join-Path $c.Skills 'beta'))) ''
        $r = Tss $c @('resolve', $c.Id, 'beta', 'restore')
        $diff = Compare-Skill $c 'beta'
        Check 'resolve restore brings it back, equal to upstream' ($r.Code -eq 0 -and (Test-Path -LiteralPath (Join-Path $c.Skills 'beta\SKILL.md')) -and $diff.Count -eq 0) ($diff -join '; ')

        [IO.File]::AppendAllText((Join-Path $c.Skills 'gamma\SKILL.md'), "`nmine`n")
        [void](Push-Upstream $c.Repo $c.Branch @(@{ DeleteFolder = 'skills/gamma' }) 'live: gamma is removed upstream')
        $tries = 0
        do { $tries++; $r = Tss $c @('check'); $held = $r.Text -match 'gamma'; if (-not $held) { Start-Sleep 5 } } while (-not $held -and $tries -lt 4)
        Check 'a skill removed upstream but edited by me is held, not deleted' ((Test-Path -LiteralPath (Join-Path $c.Skills 'gamma\SKILL.md')) -and (Read-Skill $c 'gamma\SKILL.md') -match 'mine' -and $r.Text -match 'Removal held') "exit $($r.Code)"
        $r = Tss $c @('resolve', $c.Id, 'gamma', 'keep')
        Check 'resolve keep: ok, and it stays' ($r.Code -eq 0 -and (Test-Path -LiteralPath (Join-Path $c.Skills 'gamma\SKILL.md')))

        # A file of my own in alpha: it stays when alpha goes, and it does not make alpha an edit.
        [IO.File]::WriteAllText((Join-Path $c.Skills 'alpha\my-notes.md'), "my notes`n")

        # GitHub then adds a file where I had added one: GitHub's goes in, mine is kept as a backup, and the check names
        # it and the backup (and not my other file). A check may first stop while GitHub's servers catch up.
        [IO.File]::WriteAllText((Join-Path $c.Skills 'alpha\references\clash.md'), "my clash`n")
        [void](Push-Upstream $c.Repo $c.Branch @(@{ Path = 'skills/alpha/references/clash.md'; Text = "github's clash`n" }) 'live: alpha gains a file I had added too')
        $tries = 0
        do { $tries++; $r = Tss $c @('check'); $told = $r.Text -match 'references/clash\.md'; if (-not $told) { Start-Sleep 15 } } while (-not $told -and $tries -lt 10)
        $kept = @(Get-ChildItem -LiteralPath (Join-Path $c.Root '.tss-work') -Directory -Filter 'backup-alpha-*' | Where-Object { Test-Path -LiteralPath (Join-Path $_.FullName 'references\clash.md') })
        $backup = if ($kept.Count -eq 1) { $kept[0].FullName } else { '' }
        $mineKept = $backup -and [IO.File]::ReadAllText((Join-Path $backup 'references\clash.md')) -eq "my clash`n"
        Check 'GitHub adds a file I had added: theirs goes in, mine is kept as a backup, and the check names both' ($told -and $mineKept -and (Read-Skill $c 'alpha\references\clash.md') -eq "github's clash`n" -and $r.Text -match ('Warning: alpha: .*' + [regex]::Escape($backup)) -and $r.Text -notmatch 'my-notes') "exit $($r.Code); $($kept.Count) backup(s) with it"
        Check 'my other file stays in alpha' ((Read-Skill $c 'alpha\my-notes.md') -eq "my notes`n")

        [void](Push-Upstream $c.Repo $c.Branch @(@{ DeleteFolder = 'skills/alpha' }, @{ DeleteFolder = 'skills/beta' }) 'live: every skill is gone upstream')
        $tries = 0
        do { $tries++; $r = Tss $c @('check'); $mass = $r.Text -match 'lists no skills at all'; if (-not $mass) { Start-Sleep 5 } } while (-not $mass -and $tries -lt 4)
        Check 'every skill gone upstream: removal is held, nothing deleted' ($mass -and (Test-Path -LiteralPath (Join-Path $c.Skills 'alpha\SKILL.md')) -and (Test-Path -LiteralPath (Join-Path $c.Skills 'beta\SKILL.md'))) "exit $($r.Code)"
        $r = Tss $c @('check', $c.Id, '--delete-all')
        Check 'check --delete-all then removes what GitHub put there, and not the one I keep' (-not (Test-Path -LiteralPath (Join-Path $c.Skills 'alpha\SKILL.md')) -and -not (Test-Path -LiteralPath (Join-Path $c.Skills 'beta'))) ("exit $($r.Code); " + ((Get-SkillNames $c) -join ','))
        Check 'the file I added to alpha stays, alone in its folder' ((Get-Entries (Join-Path $c.Skills 'alpha')) -eq 'my-notes.md' -and (Read-Skill $c 'alpha\my-notes.md') -eq "my notes`n") (Get-Entries (Join-Path $c.Skills 'alpha'))
        Check 'the skill I kept as mine is still there' (Test-Path -LiteralPath (Join-Path $c.Skills 'gamma\SKILL.md'))
    } finally { Close-Env $c }
}

# ---------------------------------------------------------------- unmanaged

function Test-Unmanaged {
    $c = New-Env 'unmanaged'
    try {
        $mine = Join-Path $c.Skills 'mine-only'
        New-Item -ItemType Directory -Force $mine | Out-Null
        [IO.File]::WriteAllText((Join-Path $mine 'SKILL.md'), "---`nname: mine-only`ndescription: not from any repository`n---`n")
        [IO.File]::WriteAllText((Join-Path $c.Skills 'stray.txt'), "a loose file`n")
        New-Item -ItemType Directory -Force (Join-Path $c.Skills 'beta') | Out-Null
        [IO.File]::WriteAllText((Join-Path $c.Skills 'beta\SKILL.md'), "my own beta, not the repository's`n")
        # gamma: a copy that is exactly what upstream has, so it may be taken over, with a file of my own beside it.
        $sha = Wait-Live { try { Get-PublicCommit $c.Repo $c.Branch } catch { $null } } 'the public fixture branch' 90
        $raw = "https://raw.githubusercontent.com/$($c.Repo)/$sha/skills/gamma/SKILL.md"
        $bytes = (Invoke-WebRequest -UseBasicParsing -Uri $raw).Content
        if ($bytes -is [string]) { $bytes = [Text.Encoding]::UTF8.GetBytes($bytes) }
        New-Item -ItemType Directory -Force (Join-Path $c.Skills 'gamma') | Out-Null
        [IO.File]::WriteAllBytes((Join-Path $c.Skills 'gamma\SKILL.md'), $bytes)
        [IO.File]::WriteAllText((Join-Path $c.Skills 'gamma\my-extra.md'), "my extra`n")
        # A whole old copy, an edited old copy, and more history than one quick slice can search.
        [void](Push-Upstream $c.Repo $c.Branch @(
            @{ Path = 'skills/older-edited/SKILL.md'; Text = "old edited fixture`n" },
            @{ Path = 'skills/slow/SKILL.md'; Text = "old slow fixture`n" }
        ) 'live: historical copies')
        New-Item -ItemType Directory -Force (Join-Path $c.Skills 'older-edited'), (Join-Path $c.Skills 'slow') | Out-Null
        [IO.File]::WriteAllText((Join-Path $c.Skills 'older-edited\SKILL.md'), "old edited fixture`nmy edit`n")
        [IO.File]::WriteAllText((Join-Path $c.Skills 'slow\SKILL.md'), "old slow fixture`n")
        $newGamma = "---`nname: gamma`ndescription: historical gamma`n---`n"
        $head = Push-Upstream $c.Repo $c.Branch @(
            @{ Path = 'skills/gamma/SKILL.md'; Text = $newGamma },
            @{ Path = 'skills/older-edited/SKILL.md'; Text = "new edited fixture`n" },
            @{ Path = 'skills/slow/SKILL.md'; Text = "slow version 1`n" }
        ) 'live: advance historical copies'
        for ($version = 2; $version -le 9; $version++) {
            $head = Push-Upstream $c.Repo $c.Branch @(@{ Path = 'skills/slow/SKILL.md'; Text = "slow version $version`n" }) "live: history $version"
        }
        $wantGamma = (Get-UpstreamFiles $c.Repo $head 'skills')['gamma/SKILL.md'].Id
        [void](Wait-Live {
            try { (Get-PublicCommit $c.Repo $c.Branch) -eq $head -and (Get-PublicFiles $c.Repo $c.Branch 'skills')['gamma/SKILL.md'] -eq $wantGamma }
            catch { $false }
        } 'public history and current files' 120 5000)
        $before = @{ mine = Get-BlobId (Join-Path $mine 'SKILL.md'); stray = Get-BlobId (Join-Path $c.Skills 'stray.txt'); beta = Get-BlobId (Join-Path $c.Skills 'beta\SKILL.md'); extra = Get-BlobId (Join-Path $c.Skills 'gamma\my-extra.md') }

        Add-Repo $c
        $historyClock = [Diagnostics.Stopwatch]::StartNew()
        $r = Tss $c @('check')
        Check 'a skill that was not there is installed (alpha)' ((Compare-Skill $c 'alpha').Count -eq 0 -and (Test-Path -LiteralPath (Join-Path $c.Skills 'alpha\SKILL.md')))
        $historyClock.Stop()
        Note "Historical quick slice and initial install: $($historyClock.ElapsedMilliseconds) ms (eight historical candidates at most)."
        Check 'my own skill and my loose file are untouched' ((Get-BlobId (Join-Path $mine 'SKILL.md')) -eq $before.mine -and (Get-BlobId (Join-Path $c.Skills 'stray.txt')) -eq $before.stray)
        Check 'a different folder with an upstream name is not overwritten (beta)' ((Get-BlobId (Join-Path $c.Skills 'beta\SKILL.md')) -eq $before.beta -and $r.Text -match 'beta') ''
        Check 'the check says so (attention)' ($r.Code -eq 1) "exit $($r.Code)"
        Check 'a whole older GitHub copy is adopted and updated explicitly (gamma)' ((Read-Skill $c 'gamma\SKILL.md') -eq $newGamma -and $r.Text -match 'older GitHub copy of gamma')
        Check 'verified old upstream files need no backup' (@(Get-ChildItem (Join-Path $c.Root '.tss-work') -Directory -Filter 'backup-*' -ErrorAction SilentlyContinue).Count -eq 0)
        Check 'an edited old copy is held' ((Read-Skill $c 'older-edited\SKILL.md') -eq "old edited fixture`nmy edit`n")
        Check 'a longer search yields and honestly reports saved work without a tray' ($r.Text -match 'History work is saved' -and (Read-Skill $c 'slow\SKILL.md') -eq "old slow fixture`n")
        $pause = Tss $c @('resolve', $c.Id, 'slow', 'pause')
        Check 'Cancel pauses this search persistently' ($pause.Code -eq 0)
        $paused = Tss $c @('check')
        Check 'a new process leaves the search paused' ($paused.Text -match 'search paused' -and (Read-Skill $c 'slow\SKILL.md') -eq "old slow fixture`n")
        [void](Start-Tray $c)
        [void](Wait-Live { (Get-MarkCount $c.Report 'job-startup') -ge 1 } 'the history startup' 60)
        $second = Start-E2eTray $c
        [void]$second.WaitForExit(5000)
        $win = Wait-Live { $w = Find-LiveWindow $c.Tray.Id $WINDOW_CLASS -Visible; if ($w -ne [IntPtr]::Zero) { $w } } 'the history window' 10
        [void][TssLive]::SetWindowPos($win, [IntPtr](-1), 0, 0, 0, 0, 0x13)
        Start-Sleep -Milliseconds 500
        Check 'the window shows the paused search and its choices' ((Read-SourcePage $win) -match 'Resume search')
        [void][TssLive]::SendMessageW([TssLive]::GetDlgItem($win, $UiPanel.Page), 0x115, [IntPtr]7, [IntPtr]::Zero)
        Start-Sleep -Milliseconds 300
        [void](Save-Shot $win 'unmanaged-history-paused')
        Test-Layout $win 'paused history'
        Stop-LiveTray $c.Tray
        $c.Tray = $null
        $replace = Tss $c @('resolve', $c.Id, 'slow', 'replace')
        Check 'Use GitHub supersedes the search with a backup' ($replace.Code -eq 0 -and $replace.Text -match 'Backup:' -and (Read-Skill $c 'slow\SKILL.md') -eq "slow version 9`n")
        [void](Tss $c @('check'))
        Check 'no stale search undoes the override' ((Read-Skill $c 'slow\SKILL.md') -eq "slow version 9`n")

        [void](Push-Upstream $c.Repo $c.Branch @(@{ Path = 'skills/gamma/SKILL.md'; Text = "---`nname: gamma`ndescription: gamma once adopted`n---`n" }) 'live: gamma changes')
        $tries = 0
        do { $tries++; [void](Tss $c @('check')); $adopted = (Read-Skill $c 'gamma\SKILL.md') -match 'once adopted'; if (-not $adopted) { Start-Sleep 5 } } while (-not $adopted -and $tries -lt 4)
        Check 'a copy identical in every file GitHub has was taken over, my own file beside it notwithstanding: it follows upstream (gamma)' $adopted "$tries check(s)"
        Check 'the update kept my own file in gamma' ((Get-BlobId (Join-Path $c.Skills 'gamma\my-extra.md')) -eq $before.extra)

        $r = Tss $c @('remove', $c.Id, '--delete-skills')
        Check 'remove --delete-skills deletes what it installed (alpha, and gamma but for my file)' (-not (Test-Path -LiteralPath (Join-Path $c.Skills 'alpha')) -and (Get-Entries (Join-Path $c.Skills 'gamma')) -eq 'my-extra.md') (((Get-SkillNames $c) -join ',') + '; gamma: ' + (Get-Entries (Join-Path $c.Skills 'gamma')))
        Check 'and leaves everything that was mine (mine-only, stray.txt, beta, gamma\my-extra.md)' ((Get-BlobId (Join-Path $mine 'SKILL.md')) -eq $before.mine -and (Get-BlobId (Join-Path $c.Skills 'stray.txt')) -eq $before.stray -and (Get-BlobId (Join-Path $c.Skills 'beta\SKILL.md')) -eq $before.beta -and (Get-BlobId (Join-Path $c.Skills 'gamma\my-extra.md')) -eq $before.extra)
    } finally { Close-Env $c }
}

# ---------------------------------------------------------------- private

# Everything the token must not appear in: every file of the scenarios' folders except the program copies, what the
# proxies logged, what the commands printed, and this run's own log. The token is compared in memory; it is never
# written anywhere, and nothing returned from here contains it.
function Find-TokenLeaks([string]$Token, [object[]]$Envs, [string[]]$Printed) {
    $shape = 'gh[pousr]_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,}'
    $latin1 = [Text.Encoding]::GetEncoding(28591)
    $texts = New-Object System.Collections.Generic.List[object]
    foreach ($e in $Envs) {
        $programs = (Join-Path $e.Root 'bin') + '\'
        foreach ($f in @(Get-ChildItem -LiteralPath $e.Root -Recurse -File -Force -ErrorAction SilentlyContinue)) {
            if ($f.FullName.StartsWith($programs)) { continue }
            try { $texts.Add(@($f.FullName.Substring($e.Root.Length), $latin1.GetString([IO.File]::ReadAllBytes($f.FullName)))) } catch { }
        }
        if ($e.Proxy) { $texts.Add(@("the proxy log of $($e.Name)", ($e.Proxy.Entries() -join "`n"))) }
    }
    $texts.Add(@('what the commands printed', ($Printed -join "`n")))
    $texts.Add(@('the log of this run', [IO.File]::ReadAllText($script:LogPath)))
    $hits = New-Object System.Collections.Generic.List[string]
    foreach ($t in $texts) {
        if ($Token -and $t[1].Contains($Token)) { $hits.Add("$($t[0]): the token itself") }
        elseif ($t[1] -match $shape) { $hits.Add("$($t[0]): something shaped like a token") }
    }
    , @($hits)
}

function Test-PrivateGitHub {
    $printed = New-Object System.Collections.Generic.List[string]
    $c = $null
    $d = $null
    try {
        # Added like any repository, without --use-token: the app has to find out by itself that it needs the token.
        $c = New-Env 'private' $PrivateRepo -NoBranch -WithProxy
        Add-Repo $c @('--every', '6h')
        # The add's own preview requests are not part of what is checked here.
        $c.Proxy.Clear()
        $r = Tss $c @('check')
        $printed.Add($r.Text)
        $diff = Compare-WithUpstream $c.Skills $c.Repo $c.Ref 'skills'
        $have = (Get-SkillNames $c) -join ','
        Check 'without being told, the private repository installs with the token, equal to upstream' ($r.Code -eq 0 -and $diff.Count -eq 0 -and $have -eq 'alpha,beta,gamma') "exit $($r.Code); $have; $($diff.Count) difference(s)"
        $log = @($c.Proxy.Entries())
        $rest = @($log | Select-Object -Skip 1)
        $first = if ($log.Count) { $log[0] } else { '' }
        Check 'the first listing went without the token and was not found; every request after it carried the token' ($first -match 'auth=no' -and $first -match '-> 404 ' -and $rest.Count -gt 0 -and @($rest | Where-Object { $_ -notmatch 'auth=yes' }).Count -eq 0) "$($log.Count) request(s); first: $(($first -split '\|')[0].Trim())"
        $r = Tss $c @('token', 'status')
        $printed.Add($r.Text)
        Check 'the app remembers that the repository needs the token' ($r.Text -match "Repositories that send the token: $([regex]::Escape($c.Id))") "exit $($r.Code)"
        $seen = $log.Count
        $r = Tss $c @('check')
        $printed.Add($r.Text)
        $again = @($c.Proxy.Entries() | Select-Object -Skip $seen)
        Check 'a second check sends the token at once, and GitHub answered "not modified"' ($r.Code -eq 0 -and $again.Count -ge 1 -and @($again | Where-Object { $_ -notmatch 'auth=yes' }).Count -eq 0 -and @($again | Where-Object { $_ -match '-> 304 ' }).Count -ge 1) "exit $($r.Code); $($again.Count) request(s)"

        # Keep the PATH trick; explicitly disable the read-only stand-in for the signed-out checks too.
        $d = New-Env 'private-anon' $PrivateRepo -NoBranch -WithProxy
        $noSignIn = @{ PATH = "$env:SystemRoot\System32;$env:SystemRoot"; GH_TOKEN = $null; GITHUB_TOKEN = $null; TSS_GH_EXE = (Join-Path $d.Root 'bin\no-gh.exe') }
        Add-Repo $d @('--every', '6h')
        # The add's own preview requests are not part of what is checked here.
        $d.Proxy.Clear()
        $r = Tss $d @('token', 'status') $noSignIn
        $printed.Add($r.Text)
        if ($r.Text -match 'Saved token: yes') {
            Note 'skipped the half without any sign-in: a token is saved in Windows Credential Manager, and it is not touched'
        } else {
            $before = Get-DiskStamp $d.Skills
            $r = Tss $d @('check') $noSignIn
            $printed.Add($r.Text)
            Check 'without any sign-in the repository is not found, and the app says how to sign in' ($r.Code -ne 0 -and $r.Text -match 'could not find' -and $r.Text -match 'gh auth login') "exit $($r.Code)"
            Check 'and nothing was installed' ((Get-SkillNames $d).Count -eq 0 -and (Get-DiskStamp $d.Skills) -eq $before)
            $anon = @($d.Proxy.Entries())
            Check 'and no request carried a token' ($anon.Count -gt 0 -and @($anon | Where-Object { $_ -match 'auth=yes' }).Count -eq 0) "$($anon.Count) request(s)"
        }

        # Search for credential-shaped text without retrieving the developer's credential in PowerShell.
        $leaks = Find-TokenLeaks '' @($c, $d) $printed.ToArray()
        Check 'no credential-shaped text in settings, saved state, CLI output or logs' ($leaks.Count -eq 0) ($leaks -join '; ')
    } finally { Close-Env $c; Close-Env $d }
}

# A separate canned pass checks the exact canary as well, without access to the developer's gh.
function Test-PrivateCanned {
    $canary = New-SignInCanary
    $c = New-Env 'private-canned' ([TssProxy]::SignInRepo) -NoBranch
    $printed = New-Object 'System.Collections.Generic.List[string]'
    try {
        $c.Proxy = Start-ChaosProxy -SignInCanary $canary
        Build-SignInFixtureTools $c.Root
        $appEnv = Get-SignInFixtureToolEnv $c.Root $canary
        $appEnv = Get-EnvOf $c $appEnv
        $c.Id = 'private-skills'
        $config = @{
            version = 3; default_interval = '6h'; global = @{ types = @{ plugins = $false } }
            sources = @(@{ id = $c.Id; repo = $c.Repo; branch = ''; path = '' })
        }
        [IO.File]::WriteAllText((Join-Path $c.Home 'config.json'), ($config | ConvertTo-Json -Depth 6))
        $before = Get-DiskStamp $c.Skills
        $r = Invoke-LiveTss $c.Root @('check') $appEnv
        $printed.Add($r.Text)
        $anon = $c.Proxy.Entries() -join ' | '
        Check 'without sign-in the CLI says why, sends no token and installs nothing' (
            $r.Code -ne 0 -and $r.Text -match 'could not find' -and $r.Text -match 'gh auth login' -and
            $anon -match '-> 404 .*auth=no' -and $anon -notmatch 'auth=yes' -and (Get-DiskStamp $c.Skills) -eq $before) "exit $($r.Code)"

        $first = $c.Proxy.Entries().Length
        [IO.File]::WriteAllText((Join-Path $c.Root 'fixture\gh-signed-in'), '')
        $r = Invoke-LiveTss $c.Root @('check') $appEnv
        $printed.Add($r.Text)
        $signed = @($c.Proxy.Entries() | Select-Object -Skip $first)
        $skill = Join-Path $c.Skills 'wizard-skill\SKILL.md'
        Check 'the private fixture installs through the fake gh without --use-token' (
            $r.Code -eq 0 -and (Test-Path -LiteralPath $skill) -and $signed.Length -ge 2 -and
            $signed[0] -match '-> 404 .*auth=no' -and ($signed -join ' ') -match 'file -> 200 .*auth=yes canary=yes') "exit $($r.Code)"
        $r = Invoke-LiveTss $c.Root @('token', 'status') $appEnv
        $printed.Add($r.Text)
        Check 'the CLI remembers which repository needs sign-in' ($r.Text -match 'Repositories that send the token: private-skills') "exit $($r.Code)"
        $seen = $c.Proxy.Entries().Length
        $r = Invoke-LiveTss $c.Root @('check') $appEnv
        $printed.Add($r.Text)
        $again = @($c.Proxy.Entries() | Select-Object -Skip $seen)
        Check 'an unchanged check sends the fake credential directly and receives 304' (
            $r.Code -eq 0 -and ($again -join ' ') -match '-> 304 .*auth=yes canary=yes' -and ($again -join ' ') -notmatch 'auth=no') "exit $($r.Code)"
    } finally {
        try {
            if ($c.Proxy) { $c.Proxy.Stop(); $printed.Add(($c.Proxy.Entries() -join "`n")) }
            $leaks = Find-TokenLeaks $canary @($c) $printed.ToArray()
            Assert-SignInCanaryAbsent -Canary $canary -Text ($printed.ToArray()) -Files $script:LogPath -Roots $c.Root
            Check 'no canary in CLI output, fixture files, report or proxy log' ($leaks.Count -eq 0) ($leaks -join '; ')
        } finally { Close-Env $c }
    }
}

function Test-Private {
    try { Test-PrivateGitHub } finally { Test-PrivateCanned }
}

# ---------------------------------------------------------------- hostile

function Test-Hostile {
    $c = New-Env 'hostile' $PublicRepo 'hostile' -NoBranch
    try {
        Add-Repo $c
        $r = Tss $c @('check', '--dry-run')
        Check 'a dry run installs nothing' (@(Get-ChildItem -LiteralPath $c.Skills -Force).Count -eq 0) "exit $($r.Code)"

        $first = Tss $c @('check')
        $entries = @(Get-ChildItem -LiteralPath $c.Skills -Force | Sort-Object Name | ForEach-Object { $_.Name })
        Check 'only the three ordinary skills are installed (no delta, eta, zeta, epsilon, .hidden, loose.md, not-a-skill)' (($entries -join ',') -eq 'alpha,beta,gamma') ($entries -join ',')
        $diffs = @(foreach ($n in 'alpha', 'beta', 'gamma') { Compare-Skill $c $n })
        Check 'what was installed equals upstream' ($diffs.Count -eq 0) ($diffs -join '; ')
        Check 'the check needs attention (exit 1), as there are skills it refused' ($first.Code -eq 1) "exit $($first.Code)"
        foreach ($bad in 'delta', 'eta', 'zeta', 'epsilon') {
            Check "the check names $bad as refused" ($first.Text -match "(?mi)^\s*!\s+$bad\b") ''
        }

        $allowed = @('home', 'skills', 'agents', 'instructions', 'claude-skills', 'codex-skills', 'bin', 'out', '.tss-work', '.tss-leaf-work')
        $top = @(Get-ChildItem -LiteralPath $c.Root -Force | ForEach-Object { $_.Name })
        $extra = @($top | Where-Object { $allowed -notcontains $_ })
        Check 'nothing was written outside the skills, settings and work folders' ($extra.Count -eq 0) ('top level: ' + ($top -join ', '))
        $offCopies = @(foreach ($d in 'claude-skills', 'codex-skills') { Get-ChildItem -LiteralPath (Join-Path $c.Root $d) -Force -ErrorAction Stop | ForEach-Object { "$d\$($_.Name)" } })
        Check 'Claude Code and Codex, off by default, received nothing' ($offCopies.Count -eq 0) ($offCopies -join ', ')
        $all = @(Get-ChildItem -LiteralPath $c.Root -Recurse -Force -ErrorAction SilentlyContinue)
        $links = @($all | Where-Object { $_.Attributes -band [IO.FileAttributes]::ReparsePoint })
        Check 'there is no link, junction or submodule anywhere' ($links.Count -eq 0) (($links | ForEach-Object { $_.FullName.Substring($c.Root.Length) }) -join ', ')
        $streams = @($all | ForEach-Object { Get-Item -LiteralPath $_.FullName -Stream * -ErrorAction SilentlyContinue } | Where-Object { $_.Stream -ne ':$DATA' })
        Check 'there is no alternate data stream anywhere' ($streams.Count -eq 0) (($streams | ForEach-Object { "$($_.FileName):$($_.Stream)" }) -join ', ')
        $work = Join-Path $c.Root '.tss-work'
        $left = @(Get-ChildItem -LiteralPath $work -Force -ErrorAction SilentlyContinue | ForEach-Object { $_.Name })
        Note ("the work folder holds: " + $(if ($left.Count) { $left -join ', ' } else { 'nothing' }))

        $stampA = Get-DiskStamp $c.Skills
        $second = Tss $c @('check')
        Check 'a second check changes nothing on disk' ((Get-DiskStamp $c.Skills) -eq $stampA) "exit $($second.Code)"
        # Known and documented: a refused skill is announced by the check that lists the repository. GitHub answers the
        # second one "not modified", so it has no listing to refuse anything from. (An open decision in the plan.)
        Note ("the second check, answered 'not modified', says: exit $($second.Code), " + ($second.Text -split "`r?`n" | Select-Object -First 1))
        $full = Tss $c @('check', '--full-listing')
        $named = @('delta', 'eta', 'zeta', 'epsilon' | Where-Object { $full.Text -match "(?mi)^\s*!\s+$_\b" })
        Check 'a full listing names the refused skills again, and still changes nothing' ($full.Code -eq 1 -and $named.Count -eq 4 -and (Get-DiskStamp $c.Skills) -eq $stampA) "exit $($full.Code); named: $($named -join ', ')"
    } finally { Close-Env $c }
}

# ---------------------------------------------------------------- names

# True for what must never reach a screen as it is: control characters (except line breaks and tab) and the characters
# that reorder or break text.
function Test-Dangerous([int]$N) {
    if ($N -eq 9 -or $N -eq 10 -or $N -eq 13) { return $false }
    ($N -lt 0x20) -or ($N -ge 0x7f -and $N -le 0x9f) -or (@(0x200e, 0x200f, 0x61c, 0x2028, 0x2029) -contains $N) -or ($N -ge 0x202a -and $N -le 0x202e) -or ($N -ge 0x2066 -and $N -le 0x2069)
}

function Has-Danger([string]$Text) {
    foreach ($ch in $Text.ToCharArray()) { if (Test-Dangerous ([int]$ch)) { return $true } }
    $false
}

# The same text with each of those written out, for a log that can be read.
function Show-Safe([string]$Text) {
    $sb = New-Object Text.StringBuilder
    foreach ($ch in $Text.ToCharArray()) {
        if (Test-Dangerous ([int]$ch)) { [void]$sb.Append('\u{').Append(([int]$ch).ToString('x')).Append('}') } else { [void]$sb.Append($ch) }
    }
    $sb.ToString()
}

function Test-Names {
    $c = New-Env 'names'
    try {
        $rloName = 'rlo-' + [char]0x202E + 'gpj'
        $cmdName = 'sub$(echo PWNED)'
        $escName = 'esc-' + [char]0x1B + '[2Jx'
        [void](Push-Upstream $c.Repo $c.Branch @(
                @{ Path = "skills/$rloName/SKILL.md"; Text = "---`nname: rlo`ndescription: a name with a right-to-left override`n---`n" },
                @{ Path = "skills/$cmdName/SKILL.md"; Text = "---`nname: sub`ndescription: a name that is a command when pasted`n---`n" },
                @{ Path = "skills/$escName/SKILL.md"; Text = "---`nname: esc`n---`n" }) 'live: awkward names')

        Add-Repo $c
        $first = Tss $c @('check')
        $folders = @(Get-ChildItem -LiteralPath $c.Skills -Directory -Force | ForEach-Object { $_.Name })
        $shown = ($folders | ForEach-Object { Show-Safe $_ }) -join ', '
        Check 'the folder with a direction-override character and the folder named like a command are installed' ($folders -contains $rloName -and $folders -contains $cmdName) $shown
        Check 'the check wrote the override character out ( \u{202e} ) and printed no control or direction character itself' ($first.Text -match '\\u\{202e\}' -and -not (Has-Danger $first.Text))
        $escInstalled = @($folders | Where-Object { $_ -like 'esc-*' }).Count
        Check 'the folder with an escape character is refused (Windows would not take it), and shown written out' ($escInstalled -eq 0 -and $first.Text -match 'esc-\\u\{1b\}') "installed: $escInstalled"

        foreach ($f in $folders) { [IO.File]::AppendAllText((Join-Path (Join-Path $c.Skills $f) 'SKILL.md'), "`nmy edit`n") }
        $r = Tss $c @('status')
        $danger = Has-Danger $r.Text
        $pasteable = @($r.Text -split "`r?`n" | Where-Object { $_ -match 'resolve' -and ($_ -match '\$\(' -or $_ -match 'PWNED' -or $_ -match '\\u\{') })
        Check 'status: both edited skills need attention (exit 1)' ($r.Code -eq 1 -and $r.Text -match 'Edited locally') "exit $($r.Code)"
        Check 'status prints no command that contains such a name (pasted, it could run code)' ($pasteable.Count -eq 0 -and $r.Text -match 'not safe to paste') "$($pasteable.Count) such line(s)"
        Check 'status printed no control or direction character' (-not $danger)

        [void](Start-Tray $c)
        [void](Wait-Live { (Get-MarkCount $c.Report 'job-startup') -ge 1 } 'the start-up look' 30)
        $win = Open-Window $c.Tray
        Open-Repo $win 0
        $rows = @(Read-Skills $win)
        $text = ($rows | ForEach-Object { "$($_.Name): $($_.Tag)" }) -join "`n"
        Check 'the window lists the skills with the characters written out' ($rows.Count -ge 2 -and $text -match '\\u\{202e\}' -and -not (Has-Danger $text)) (Show-Safe ($text -replace "`n", ' | '))
        $details = @($rows | ForEach-Object { [string]$_.Detail + [string]$_.Facts })
        $unsafeDetails = @($details | Where-Object { Has-Danger $_ })
        $missing = @($rows | Where-Object { (-not $_.Facts -and -not $_.Detail) -or ($_.Tag -eq 'Edited on this PC' -and (-not $_.Facts -or -not $_.Detail)) } | ForEach-Object { $_.Name })
        Check 'each native row has safe summary text; edited copies have both facts and explanation' ($rows.Count -ge 2 -and $unsafeDetails.Count -eq 0 -and $missing.Count -eq 0) ("$($rows.Count) row(s); $($unsafeDetails.Count) with a control or direction character; missing text: " + (Show-Safe ($missing -join ', ')))
        Note ('what each skill says: ' + (Show-Safe (($rows | ForEach-Object { "$($_.Name): " + (([string]$_.Detail + ' ' + [string]$_.Facts).Trim() -replace "\s+", ' ') }) -join ' || ')))

        # No command is printed for such a name, so this window is the way to settle that skill.
        $rlo = @($rows | Where-Object { $_.Name -like 'rlo-*' })[0]
        $use = @($rlo.Buttons | Where-Object { $_.Text -eq 'Use the GitHub version' })
        Check 'the edited skill with the override character offers "Use the GitHub version"' ($use.Count -eq 1) (($rlo.Buttons | ForEach-Object { $_.Text }) -join ' | ')
        $resolved = Get-MarkCount $c.Report 'job-resolve'
        if ($use.Count -eq 1) {
            Click-Ui $win $UiPanel.Page $use[0].Id
            [void](Wait-Live { (Get-MarkCount $c.Report 'job-resolve') -gt $resolved } 'the replace to be done' 30)
        }
        $now = [IO.File]::ReadAllText((Join-Path (Join-Path $c.Skills $rloName) 'SKILL.md'))
        Check '"Use the GitHub version" on the override-character skill puts the upstream text back' ($now -notmatch 'my edit' -and $now -match 'right-to-left override') ''
        # engine.lock is skipped: the app holds it shut while a job runs, such as the check it makes after start.
        $saved = @(Get-ChildItem -LiteralPath $c.Root -Recurse -File -Force -ErrorAction SilentlyContinue | Where-Object { $_.FullName -notlike "$($c.Skills)\*" -and $_.FullName -notlike "$($c.Root)\bin\*" -and $_.FullName -notlike "$($c.Root)\out\*" -and $_.Name -ne 'engine.lock' } | Select-String -SimpleMatch 'my edit' -List)
        Check 'and my edit was saved in a backup first' ($saved.Count -ge 1) (($saved | ForEach-Object { Show-Safe $_.Path.Substring($c.Root.Length) }) -join ', ')
        Close-Window $c.Tray
    } finally { Close-Env $c }
}

# ---------------------------------------------------------------- failures

function Test-Failures {
    $c = New-Env 'failures' -WithProxy
    try {
        Add-Repo $c
        $r = Tss $c @('check')
        Check 'installed through the proxy first' ($r.Code -eq 0 -and (Compare-WithUpstream $c.Skills $c.Repo $c.Ref 'skills').Count -eq 0) "exit $($r.Code)"
        $good = Get-DiskStamp $c.Skills
        $stateFile = Join-Path $c.Home 'state.json'
        $stateBefore = if (Test-Path -LiteralPath $stateFile) { Get-BlobId $stateFile } else { '' }

        # The listing fails. Each answer GitHub (or the network) can give wrongly: the folder must not change, nothing
        # may be deleted, and the app must say what happened.
        $listing = @(
            @{ Mode = 'close'; Word = 'No connection' }, @{ Mode = 'hang:40000'; Word = 'No connection' },
            @{ Mode = '401'; Word = 'Access refused' }, @{ Mode = '403'; Word = 'Access refused' }, @{ Mode = 'badauth'; Word = 'Access refused' },
            @{ Mode = 'limit'; Word = 'Rate limited' }, @{ Mode = '429'; Word = 'Rate limited' },
            @{ Mode = '404'; Word = 'Not found' },
            @{ Mode = '500'; Word = 'GitHub is having problems' }, @{ Mode = '503'; Word = 'GitHub is having problems' },
            @{ Mode = 'garbage'; Word = 'Unexpected answer' }, @{ Mode = 'redirect'; Word = 'Repository moved' })
        foreach ($m in $listing) {
            $c.Proxy.SetMode('api', $m.Mode)
            $r = Tss $c @('check')
            $same = (Get-DiskStamp $c.Skills) -eq $good
            Check "the listing fails ($($m.Mode)): says '$($m.Word)', exits with an error, deletes and changes nothing" ($r.Code -ge 2 -and $r.Text -match [regex]::Escape($m.Word) -and $r.Text -match 'Nothing is deleted because a check failed' -and $same) "exit $($r.Code); folder unchanged: $same"
        }
        # The source's folder is still there, with nothing in it.
        $c.Proxy.SetMode('api', 'empty-tree:skills')
        $r = Tss $c @('check')
        $same = (Get-DiskStamp $c.Skills) -eq $good
        Check 'a listing that is suddenly empty deletes nothing, and the app says the removals are held' ($r.Code -ne 0 -and $r.Text -match 'lists no skills at all' -and $same) "exit $($r.Code); folder unchanged: $same"
        $c.Proxy.SetMode('api', 'pass')
        $r = Tss $c @('check')
        Check 'when GitHub answers properly again, the next check is fine' ($r.Code -eq 0 -and (Get-DiskStamp $c.Skills) -eq $good) "exit $($r.Code)"
        $stateAfter = if (Test-Path -LiteralPath $stateFile) { Get-BlobId $stateFile } else { '' }
        Note ('the saved state file after all of that is ' + $(if ($stateAfter -eq $stateBefore) { 'byte for byte what it was' } else { 'rewritten (the check times changed)' }))

        # A download fails, with two skills waiting to change.
        [void](Push-Upstream $c.Repo $c.Branch @(
                @{ Path = 'skills/alpha/references/guide.md'; Text = "# Guide`n`nnew words`n" },
                @{ Path = 'skills/beta/SKILL.md'; Text = "---`nname: beta`ndescription: beta is newer`n---`n" }) 'live: two skills change')
        $downloads = @('close', 'hang:40000', '404', '500', 'truncated', 'corrupt')
        foreach ($mode in $downloads) {
            $c.Proxy.SetMode('raw', $mode)
            $r = Tss $c @('check')
            $same = (Get-DiskStamp $c.Skills) -eq $good
            Check "a download fails ($mode): exits with an error, and no skill is half updated" ($r.Code -ne 0 -and $same) "exit $($r.Code); folder unchanged: $same"
        }
        $c.Proxy.SetMode('raw', 'pass')
        $r = Tss $c @('check')
        $diff = Compare-WithUpstream $c.Skills $c.Repo $c.Ref 'skills'
        Check 'once downloads work again, both skills update and the folder equals upstream' ($r.Code -eq 0 -and $diff.Count -eq 0) "exit $($r.Code); $($diff.Count) difference(s)"
        Note ('the proxy answered ' + @($c.Proxy.Entries()).Count + ' request(s) in all')
    } finally { Close-Env $c }
}

# ---------------------------------------------------------------- stale

function Test-Stale {
    $c = New-Env 'stale' -WithProxy
    try {
        # From the first answer on, the commit of the branch is the one the install saw, however much is pushed later;
        # the listing is always fresh. This is GitHub's cache being behind for one of its two answers.
        $c.Proxy.SetMode('api', 'freeze:/commits/')
        Add-Repo $c
        $r = Tss $c @('check')
        Check 'installed' ($r.Code -eq 0 -and (Compare-WithUpstream $c.Skills $c.Repo $c.Ref 'skills').Count -eq 0) "exit $($r.Code)"
        $good = Get-DiskStamp $c.Skills

        # A file the listing names that the old commit does not have: GitHub answers "not found" for it, which is a
        # change under way, never a missing or private repository.
        [void](Push-Upstream $c.Repo $c.Branch @(@{ Path = 'skills/alpha/references/added.md'; Text = "# Added`n`nafter the install`n" }) 'live: alpha gains a file')
        [void](Wait-Live { (Get-PublicFiles $c.Repo $c.Branch 'skills').Contains('alpha/references/added.md') } 'the listing without a token to show the pushed file' 90 15000)
        $r = Tss $c @('check')
        $same = (Get-DiskStamp $c.Skills) -eq $good
        Check 'a listed file the old commit does not have: "Changed while checking", not "not found" or "private", nothing changed' ($r.Code -ne 0 -and $r.Text -match 'Changed while checking' -and $r.Text -notmatch 'not found|private' -and $same) "exit $($r.Code); folder unchanged: $same"

        [void](Push-Upstream $c.Repo $c.Branch @(@{ Path = 'skills/alpha/references/guide.md'; Text = "# Guide`n`nchanged after the install`n" }) 'live: alpha changes')
        $r = Tss $c @('check')
        $replayed = @($c.Proxy.Entries() | Where-Object { $_ -match 'REPLAYED AN EARLIER ANSWER' })
        Check 'the proxy really gave an old commit together with the new listing' ($replayed.Count -ge 1) "$($replayed.Count) replayed answer(s)"
        $same = (Get-DiskStamp $c.Skills) -eq $good
        Check 'the app noticed (the download did not match the listing): "Changed while checking", nothing changed, exit not 0' ($r.Code -ne 0 -and $r.Text -match 'Changed while checking' -and $same) "exit $($r.Code); folder unchanged: $same"

        $c.Proxy.Thaw()
        $r = Tss $c @('check')
        $diff = Compare-WithUpstream $c.Skills $c.Repo $c.Ref 'skills'
        Check 'once the old answer is gone, the change arrives and the folder equals upstream' ($r.Code -eq 0 -and $diff.Count -eq 0 -and (Read-Skill $c 'alpha\references\guide.md') -match 'changed after the install' -and (Read-Skill $c 'alpha\references\added.md') -match 'after the install') "exit $($r.Code); $($diff.Count) difference(s)"
    } finally { Close-Env $c }
}

# ---------------------------------------------------------------- empty

function Test-Empty {
    $c = New-Env 'empty' -NoBranch
    try {
        # A whole repository finds skills in any subfolder now, so the empty source is a folder that holds none.
        Add-Repo $c @('--use-token', '--every', '6h') (Get-Address $c 'docs')
        $r = Tss $c @('check')
        Check 'a folder with no skills in it: "No skills found", needs attention' ($r.Code -eq 1 -and $r.Text -match 'No skills found') "exit $($r.Code)"
        Check 'it says which folder it read and what to look at' ($r.Text.Contains("No skills were found in the folder 'docs' of"))
        Check 'and the output is plain ASCII' (-not ($r.Text -match '[^\x00-\x7f]'))
        Check 'nothing was installed' (@(Get-ChildItem -LiteralPath $c.Skills -Force).Count -eq 0)

        [void](Start-Tray $c)
        [void](Wait-Live { (Get-MarkCount $c.Report 'job-startup') -ge 1 } 'the start-up look' 30)
        $win = Open-Window $c.Tray
        $nav = @(Read-Nav $win)
        # The record says the last listing was empty, so this needs no check of its own.
        Check 'after a restart, before any check, the source list already says "Nothing found" for the docs folder' ($nav.Count -ge 1 -and $nav[0].Sub -eq 'Nothing found' -and $nav[0].Folder -eq 'docs' -and -not $nav[0].Kinds) (($nav | ForEach-Object { "$($_.Label) | $($_.Sub)" }) -join ' ;; ')
        [void](Invoke-TrayCheck $c.Tray $c.Report)
        Start-Sleep -Milliseconds 800
        $nav = @(Read-Nav $win)
        Check 'after "Sync now", the source list says "Nothing found"' ($nav.Count -ge 1 -and $nav[0].Sub -eq 'Nothing found' -and $nav[0].Folder -eq 'docs') (($nav | ForEach-Object { "$($_.Label) | $($_.Sub)" }) -join ' ;; ')
        $hero = Read-Hero $win
        Check 'and the top of the window says the source needs attention' ($hero.Title -eq '1 source needs your attention') "$($hero.Title) | $($hero.Sub)"
        Open-Repo $win 0
        $lead = Read-Ui $win $UiPanel.Page $UiId.InfoLead
        $detail = Read-Ui $win $UiPanel.Page $UiId.InfoText
        Check 'its page says "Nothing found." and names the source and folder it read' ($lead -eq 'Nothing found.' -and $detail -ceq "Nothing to sync was found in $($c.Repo)@$($c.Ref) : docs. Check the branch and folder.") ("$lead " + ($detail -replace "\s+", ' '))
        Check 'with a "Try again" button' ($null -ne (Read-Ui $win $UiPanel.Page $UiId.Retry))
        Close-Window $c.Tray
    } finally { Close-Env $c }
}

# ---------------------------------------------------------------- ui

# Like Wait-Live, but a condition that does not come true gives $null, so that the scenario can record a failed check
# and go on instead of stopping.
function Wait-Maybe([scriptblock]$Until, [int]$TimeoutSec = 10, [int]$EveryMs = 150) {
    $sw = [Diagnostics.Stopwatch]::StartNew()
    do {
        try { $r = & $Until } catch { $r = $null }
        if ($r) { return $r }
        Start-Sleep -Milliseconds $EveryMs
    } while ($sw.Elapsed.TotalSeconds -lt $TimeoutSec)
    $null
}

function Get-Config($c) {
    try { [IO.File]::ReadAllText((Join-Path $c.Home 'config.json')) | ConvertFrom-Json } catch { $null }
}

# A picture of a window of the app, saved in the screenshots folder: a copy of the screen, as the person at the computer
# sees the window. If another window is on top of it, that would be in the picture, so the window is taken with
# PrintWindow instead (which is not to be trusted for what the window has drawn; see TssLive.Capture).
# Returns where the picture is and whether it is a copy of the screen.
function Save-Shot([IntPtr]$Window, [string]$Name) {
    New-Item -ItemType Directory -Force $Shots | Out-Null
    $path = Join-Path $Shots "$Name.png"
    # A picture taken at once can show controls not drawn yet, or a question that just closed still fading out.
    [void](Wait-Maybe { if (-not [TssLive]::Pending($Window)) { $true } } 3)
    Start-Sleep -Milliseconds 300
    [void][TssLive]::DwmFlush()
    $over = [TssLive]::CoveredBy($Window)
    if ($over -ne '') {
        # A previous window can still be in front just after navigation. Raise only the fixture being captured.
        [void][TssLive]::SetWindowPos($Window, [IntPtr]::Zero, 0, 0, 0, 0, 0x13)
        [void](Wait-Maybe { [TssLive]::CoveredBy($Window) -eq '' } 2)
        $over = [TssLive]::CoveredBy($Window)
        if ($over -ne '') {
            # Another app's active window stays in front of a window that is only raised; bring the fixture forward.
            [void][TssLive]::Foreground($Window)
            [void](Wait-Maybe { [TssLive]::CoveredBy($Window) -eq '' } 2)
            [void][TssLive]::DwmFlush()
            $over = [TssLive]::CoveredBy($Window)
        }
    }
    try {
        if ($over -eq '') { [void][TssLive]::CaptureScreen($Window, $path, 0) }
        else { [void][TssLive]::Capture($Window, $path); Note "${Name}: a window ($over) is on top of this one, so its picture was taken with PrintWindow" }
    } catch { Note "no picture for ${Name}: $($_.Exception.Message)"; return $null }
    [pscustomobject]@{ Path = $path; Screen = ($over -eq '') }
}

# What the window has drawn: nothing is left waiting to be painted, and in the picture each of the given controls (pairs
# of a panel and an id) is more than one flat colour. A control that was not drawn would be a single colour; one that
# was has its text, glyph or border in it.
function Test-Painted($Shot, [IntPtr]$Window, [string]$State, [object[]]$Parts) {
    $quiet = Wait-Maybe { if (-not [TssLive]::Pending($Window)) { $true } } 3
    Check "${State}: nothing is left waiting to be painted" ($null -ne $quiet) ('waiting: ' + [TssLive]::Pending($Window))
    if (-not $Shot) { Check "${State}: a picture of the window was taken" $false; return }
    if (-not $Shot.Screen) { Check "${State}: the painted controls can be checked on screen" $false 'obstructed'; return }
    $w = ([TssLive]::Bounds($Window)) -split ','
    $seen = @(foreach ($part in $Parts) {
            $h = Find-Ui $Window $part[0] $part[1]
            if ($h -eq [IntPtr]::Zero) { [pscustomobject]@{ Name = "$($part[0])/$($part[1])"; Contrast = -1 }; continue }
            $b = ([TssLive]::Bounds($h)) -split ','
            $x = [int]$b[0] - [int]$w[0]; $y = [int]$b[1] - [int]$w[1]
            [pscustomobject]@{ Name = "$($part[0])/$($part[1])"; Contrast = [TssLive]::Contrast($Shot.Path, $x, $y, [int]$b[2] - [int]$b[0], [int]$b[3] - [int]$b[1]) }
        })
    $bare = @($seen | Where-Object { $_.Contrast -lt 40 })
    Check "${State}: the picture shows each control looked at drawn" ($bare.Count -eq 0) (($seen | ForEach-Object { "$($_.Name) varies by $($_.Contrast)" }) -join '; ')
}

# Whether a control (a pair of a panel and an id) looks the same in two pictures of the window, taken before and after
# something else in the window painted again. Controls do not clip each other, so one that another covers loses the
# part covered whenever that other one paints again by itself.
function Test-Unchanged($Before, $After, [IntPtr]$Window, [string]$State, [object[]]$Part, [string]$What) {
    if (-not $Before -or -not $After) { Check "${State}: pictures of the window were taken" $false; return }
    if (-not ($Before.Screen -and $After.Screen)) { Check "${State}: $What can be compared on screen" $false 'obstructed'; return }
    $h = Find-Ui $Window $Part[0] $Part[1]
    if ($h -eq [IntPtr]::Zero) { Check "${State}: $What is there" $false "no control $($Part[1]) on panel $($Part[0])"; return }
    $w = ([TssLive]::Bounds($Window)) -split ','
    $b = ([TssLive]::Bounds($h)) -split ','
    $n = [TssLive]::Differ($Before.Path, $After.Path, [int]$b[0] - [int]$w[0], [int]$b[1] - [int]$w[1], [int]$b[2] - [int]$b[0], [int]$b[3] - [int]$b[1])
    Check "${State}: $What looks the same as before" ($n -eq 0) $(if ($n -lt 0) { 'the two pictures are not the same size' } else { "$n pixels of $($Part[0])/$($Part[1]) changed" })
}

# Sample the clear sky in the narrow gap between the logo (or the Back button) and the lettering, where no glyph can fit,
# the far hill, and the content just below the band: 6 DIPs down in the diff's gap, or the strip above the first source.
function Test-Band($Shot, [IntPtr]$Window, [string]$State, [object[]]$Left, [string]$Mode, [bool]$HighContrast) {
    $what = "${State}: the header band"
    $l = Find-Ui $Window $Left[0] $Left[1]
    if ($l -eq [IntPtr]::Zero) { Check $what $false "no control $($Left[1]) on panel $($Left[0])"; return }
    $panel = [TssLive]::GetDlgItem($Window, $Left[0])
    $pb = [int[]](([TssLive]::Bounds($panel)) -split ',')
    $dpi = [int][TssLive]::GetDpiForWindow($panel)
    if ($dpi -le 0) { Check $what $false "cannot measure panel $($Left[0]): DPI is $dpi"; return }
    $px = { param([int]$dip) [int][math]::Floor(($dip * $dpi + 48) / 96) } # win::ui::scale
    $height = & $px 90
    $bottom = $pb[1] + $height
    # The hero ends at the band; the diff Head also contains a 12-DIP gap and 41-DIP card headers.
    # Scale the entire panel once: at fractional scale its rounded parts need not add up.
    $hero = $Left[0] -eq $UiPanel.Hero
    $expected = if ($hero) { $height } else { & $px (90 + 12 + 41) }
    $actual = $pb[3] - $pb[1]
    Check "${State}: the panel fits a 90-DIP band" ($actual -eq $expected) "panel $($Left[0]): $actual px, expected $expected at $dpi DPI"
    if ($actual -ne $expected -or $HighContrast) { return }
    if (-not $Shot) { Check "${State}: a picture of the window was taken" $false; return }
    if (-not $Shot.Screen) { Check $what $false 'obstructed'; return }

    $w = [int[]](([TssLive]::Bounds($Window)) -split ',')
    $lb = [int[]](([TssLive]::Bounds($l)) -split ',')
    $size = [math]::Max(2, (& $px 4))
    $margin = & $px 6
    $x = $pb[0] + $margin
    # Middle of the gap between the logo (right edge 64 DIPs) and the lettering (from 78), or between Back (right edge 44)
    # and the lettering (from 56): too narrow for a glyph and the gap it keeps, so only bare sky is there.
    $gapX = $pb[0] + (& $px $(if ($hero) { 71 } else { 50 }))
    $below = if ($hero) { [TssLive]::GetDlgItem($Window, $UiPanel.Nav) } else { $panel }
    # The source rows run from edge to edge, so under the main window's band the only clear content is the strip above
    # the first source. Measure it: at fractional DPI a fixed swatch 6 DIPs down can reach the row.
    if ($hero) {
        $top = [int](([TssLive]::Bounds($below) -split ',')[1])
        $row = Get-Ui $Window $UiPanel.Nav $UiId.NavRepo
        $clear = [int](([TssLive]::Bounds($row) -split ',')[1]) - $top
        $paperX = $x
        $paperY = $top + [int][math]::Floor($clear / 2)
        $paperH = [math]::Min($size, $clear)
        if ($paperH -lt 1) { Check $what $false "no clear strip above the first source ($clear px)"; return }
    } else {
        $paperX = $pb[0] + [int][math]::Floor((& $px 12) / 2)
        $paperY = $bottom + $margin
        $paperH = $size
    }
    # At 14 DIPs from the right, paint::hill puts the first two ridges about 5 and 37 DIPs down.
    # The 4-DIP swatch at 20 is between them and outside even the narrow diff's rightmost button.
    $spots = @(
        [pscustomobject]@{ Name = 'sky'; X = $gapX; Y = [int][math]::Floor(($lb[1] + $lb[3]) / 2); H = $size; Panel = $panel },
        [pscustomobject]@{ Name = 'content'; X = $paperX; Y = $paperY; H = $paperH; Panel = $below },
        [pscustomobject]@{ Name = 'hill'; X = $pb[2] - (& $px 14); Y = $pb[1] + (& $px 20); H = $size; Panel = $panel },
        [pscustomobject]@{ Name = 'last band row'; X = $x; Y = $bottom - 1; H = 1; Panel = $panel },
        [pscustomobject]@{ Name = 'first content row'; X = $paperX; Y = $bottom; H = 1; Panel = $below }
    )
    foreach ($s in $spots) {
        $sw = $size
        $sx = $s.X - [int][math]::Floor($sw / 2)
        $sy = $s.Y - [int][math]::Floor($s.H / 2)
        $box = [int[]](([TssLive]::Bounds($s.Panel)) -split ',')
        if ($sx -lt $box[0] -or $sx + $sw -gt $box[2] -or $sy -lt $box[1] -or $sy + $s.H -gt $box[3] -or
            $sx -lt $w[0] -or $sx + $sw -gt $w[2] -or $sy -lt $w[1] -or $sy + $s.H -gt $w[3] -or
            ($s.Name -in 'sky', 'hill' -and $sy + $s.H -gt $bottom)) {
            Check $what $false "$($s.Name) sample outside its area: $sx,$sy"; return
        }
        foreach ($o in (Get-Layout $s.Panel | Where-Object { $_.Shown })) {
            $cx = $box[0] + $o.X
            $cy = $box[1] + $o.Y
            if ($sx -lt $cx + $o.W -and $sx + $sw -gt $cx -and $sy -lt $cy + $o.H -and $sy + $s.H -gt $cy) {
                Check $what $false "$($s.Name) sample overlaps control $($o.Id)"; return
            }
        }
        $leftPx = $sx - $w[0]
        $topPx = $sy - $w[1]
        $s | Add-Member -NotePropertyName Rgb -NotePropertyValue ([TssLive]::Mean($Shot.Path, $leftPx, $topPx, $sw, $s.H))
        $s | Add-Member -NotePropertyName Varies -NotePropertyValue ([TssLive]::Contrast($Shot.Path, $leftPx, $topPx, $sw, $s.H))
        $s | Add-Member -NotePropertyName At -NotePropertyValue "$leftPx,$topPx"
    }
    $sky, $content, $hill, $last, $first = $spots
    $apart = 0
    $ink = 0
    for ($k = 0; $k -lt 3; $k++) {
        $apart += [math]::Abs($sky.Rgb[$k] - $content.Rgb[$k])
        $ink += [math]::Abs($sky.Rgb[$k] - $hill.Rgb[$k])
    }
    $flat = @($spots | Where-Object { $_.Varies -lt 0 -or $_.Varies -gt 12 -or $_.Rgb[0] -lt 0 }).Count -eq 0
    $seen = ($spots | ForEach-Object { "$($_.Name) rgb($($_.Rgb -join ',')) at $($_.At), varies by $($_.Varies)" }) -join '; '
    # White sky against the light diff layer (#F9F9F9) differs by just 18 across all three channels.
    $minApart = if (-not $hero -and $Mode -eq 'light') { 18 } else { 24 }
    Check "${what} stands apart from the content" ($flat -and $apart -ge $minApart -and $ink -ge 24) "$seen; content from sky by $apart, hill by $ink"
    $paper = $content.Rgb -join ','
    Check "${State}: the painted band ends at exactly 90 DIPs" (
        ($last.Rgb -join ',') -ne $paper -and ($first.Rgb -join ',') -eq $paper
    ) "at $height px: last band row $($last.Rgb -join ','), first content row $($first.Rgb -join ','), content $paper"
    $neutral = if ($Mode -eq 'light') { '255,255,255' } else { '0,0,0' }
    Check "${State}: the sky is solid rgb($neutral)" ($sky.Varies -eq 0 -and ($sky.Rgb -join ',') -eq $neutral) "sky rgb($($sky.Rgb -join ',')), varies by $($sky.Varies)"
    $r, $g, $b = $hill.Rgb
    if ($Mode -eq 'light') {
        Check "${State}: the far hill is gold" ($r -gt $g -and $g -gt $b -and $r - $b -ge 16) "hill rgb($r,$g,$b)"
    } else {
        Check "${State}: the far hill is vivid iris" ($b -gt $r -and $r -gt $g -and $b - $g -ge 48 -and $b -ge 96) "hill rgb($r,$g,$b)"
    }
}

# Each part of the window shown is inside it and none is over another; inside each part, every control that can be
# used is inside it from left to right (the pages scroll, so up and down is not checked), and no control, whether Tab
# visits it or not, is over another. Controls are sibling windows that do not clip each other, so one that paints again
# by itself (under the mouse, say) would draw over the part of another that it covers.
function Test-Layout([IntPtr]$Window, [string]$State) {
    $name = { param($b) "$($b.Class)#$($b.Id) at $($b.X),$($b.Y) $($b.W)x$($b.H)" }
    $overlaps = {
        param($boxes)
        $boxes = @($boxes | Where-Object { $_.W -gt 0 -and $_.H -gt 0 })
        for ($i = 0; $i -lt $boxes.Count; $i++) {
            for ($j = $i + 1; $j -lt $boxes.Count; $j++) {
                $a = $boxes[$i]; $b = $boxes[$j]
                if ($a.X -lt $b.X + $b.W -and $b.X -lt $a.X + $a.W -and $a.Y -lt $b.Y + $b.H -and $b.Y -lt $a.Y + $a.H) { (& $name $a) + ' over ' + (& $name $b) }
            }
        }
    }
    $size = ([TssLive]::Client($Window)) -split ','
    $panels = @(Get-Layout $Window | Where-Object { $_.Shown })
    $outside = New-Object System.Collections.Generic.List[string]
    foreach ($p in $panels) {
        if ($p.X -lt 0 -or $p.Y -lt 0 -or $p.X + $p.W -gt [int]$size[0] -or $p.Y + $p.H -gt [int]$size[1]) { $outside.Add('panel ' + (& $name $p)) }
    }
    $over = New-Object System.Collections.Generic.List[string]
    foreach ($o in @(& $overlaps $panels)) { $over.Add('panels: ' + $o) }
    foreach ($p in $panels) {
        $width = [int](([TssLive]::Client($p.Handle)) -split ',')[0]
        $boxes = @(Get-Layout $p.Handle | Where-Object { $_.Shown })
        foreach ($b in @($boxes | Where-Object { $_.Tab })) { if ($b.X -lt 0 -or $b.X + $b.W -gt $width) { $outside.Add("in $($p.Id): " + (& $name $b)) } }
        foreach ($o in @(& $overlaps $boxes)) { $over.Add("in $($p.Id): " + $o) }
    }
    Check "${State}: every part and control is inside the window" ($outside.Count -eq 0) ($outside -join '; ')
    Check "${State}: no control is over another" ($over.Count -eq 0) ($over -join '; ')
}

# Tab must go through each part of the window in reading order, not jump about: each control it visits is no higher
# than the one before (give or take a few pixels), and one beside the one before is to its right.
function Test-TabOrder([IntPtr]$Window, [string]$State) {
    $back = New-Object System.Collections.Generic.List[string]
    $order = New-Object System.Collections.Generic.List[string]
    foreach ($p in @(Get-Layout $Window | Where-Object { $_.Shown })) {
        $tabs = @(Get-Layout $p.Handle | Where-Object { $_.Tab -and $_.Shown -and $_.On })
        $order.Add("$($p.Id): " + (($tabs | ForEach-Object { $_.Id }) -join ' '))
        for ($i = 1; $i -lt $tabs.Count; $i++) {
            $a = $tabs[$i - 1]; $b = $tabs[$i]
            $up = $b.Y + 12 -lt $a.Y
            $left = [math]::Abs($b.Y - $a.Y) -le 12 -and $b.X -lt $a.X
            if ($up -or $left) { $back.Add("in $($p.Id): $($a.Id) then $($b.Id)") }
        }
    }
    Check "${State}: Tab visits the controls in reading order" ($back.Count -eq 0) (($order -join '; ') + $(if ($back.Count) { '; goes back at ' + ($back -join ', ') } else { '' }))
}

# The texts of the controls in a part of a window, joined, to read in a report or match.
function Read-Panel([IntPtr]$Window, [int]$Panel) {
    $p = [TssLive]::GetDlgItem($Window, $Panel)
    if ($p -eq [IntPtr]::Zero) { return '' }
    (@(Get-Layout $p | Where-Object { $_.Shown } | ForEach-Object { [TssLive]::Text($_.Handle) -replace "`n", ' / ' }) | Where-Object { $_ }) -join ' | '
}

function Show-Nav([IntPtr]$Window) { (@(Read-Nav $Window) | ForEach-Object { "$($_.Label) / $($_.Sub)" }) -join ' ;; ' }

function Get-Width([IntPtr]$Handle) { $b = ([TssLive]::Bounds($Handle)) -split ','; [int]$b[2] - [int]$b[0] }

# Scrolls the page from its top just far enough that the control is wholly in view, as a person scrolling to it would.
function Show-PageControl([IntPtr]$Window, [int]$Id) {
    $pane = [TssLive]::GetDlgItem($Window, $UiPanel.Page)
    [void][TssLive]::SendMessageW($pane, 0x115, [IntPtr]6, [IntPtr]::Zero) # WM_VSCROLL, SB_TOP
    $bottom = ([int[]]([TssLive]::Bounds($pane) -split ','))[3]
    for ($i = 0; $i -lt 80 -and ([int[]]([TssLive]::Bounds((Get-Ui $Window $UiPanel.Page $Id)) -split ','))[3] -gt $bottom; $i++) {
        [void][TssLive]::SendMessageW($pane, 0x115, [IntPtr]1, [IntPtr]::Zero) # SB_LINEDOWN
        Start-Sleep -Milliseconds 30
    }
    Start-Sleep -Milliseconds 300
}

function Move-Pointer([IntPtr]$Handle) {
    $b = ([TssLive]::Bounds($Handle)) -split ','
    [void][TssLive]::SetCursorPos([int](([int]$b[0] + [int]$b[2]) / 2), [int](([int]$b[1] + [int]$b[3]) / 2))
}

# The fixed strip's panel and control IDs, kept here with the splitter probe.
$splitPanel = 107
$splitId = 304

function Read-WindowSizeFile($c) {
    # ReadAllText shares only for reading, so a poll that overlaps the app's write would make that write fail
    $stream = $null
    try {
        $stream = [IO.File]::Open((Join-Path $c.Home 'window.txt'), [IO.FileMode]::Open, [IO.FileAccess]::Read, ([IO.FileShare]::ReadWrite -bor [IO.FileShare]::Delete))
        $reader = New-Object IO.StreamReader($stream)
        $reader.ReadToEnd().Trim()
    } catch { '' } finally { if ($null -ne $stream) { $stream.Dispose() } }
}

function Test-ListSplitter($c, [IntPtr]$Window, [switch]$Diff) {
    $state = if ($Diff) { 'the diff file list' } else { 'the source list' }
    $over = [TssLive]::CoveredBy($Window)
    if ($over -ne '' -or -not [TssLive]::Foreground($Window)) { Check "${state}: the fixture window can receive input" $false $over; return }
    $listPanel = if ($Diff) { $UiPanel.Files } else { $UiPanel.Nav }
    $pagePanel = if ($Diff) { $UiPanel.Code } else { $UiPanel.Page }
    $entry = if ($Diff) { $UiId.File + 4 } else { $UiId.NavRepo }
    $nav = [TssLive]::GetDlgItem($Window, $listPanel)
    $pane = [TssLive]::GetDlgItem($Window, $pagePanel)
    $splitter = Get-Ui $Window $splitPanel $splitId
    $dpi = [int][TssLive]::GetDpiForWindow($Window)
    $was = ([TssLive]::CursorAt()) -split ','
    try {
        if ($Diff) {
            Click-Ui $Window $listPanel $entry
            Start-Sleep -Milliseconds 100
            # Both panes can scroll; changing their widths should not lose the place.
            [void][TssLive]::SendMessageW($nav, 0x115, [IntPtr]1, [IntPtr]::Zero)
            [void][TssLive]::SendMessageW($pane, 0x115, [IntPtr]1, [IntPtr]::Zero)
        }
        $listScroll = [TssLive]::GetScrollPos($nav, 1)
        $pageScroll = [TssLive]::GetScrollPos($pane, 1)
        Move-Pointer $pane
        Start-Sleep -Milliseconds 400
        $before = Get-Width $nav
        $pageBefore = Get-Width $pane
        $oldSize = Read-WindowSizeFile $c
        if ($Diff) {
            $saved = $oldSize -split '\s+'
            Check 'Show changes uses the list width set in the main view' ($saved.Count -eq 3 -and [math]::Abs($before - [int]$saved[2] * $dpi / 96) -le 1) "list $before px at $dpi dpi; window.txt: $oldSize"
        }
        Move-Pointer (Get-Ui $Window $listPanel $entry)
        Start-Sleep -Milliseconds 500
        $overList = Get-Width $nav
        Move-Pointer $pane
        Start-Sleep -Milliseconds 500
        Check "${state}: hovering and leaving do not change its width" ($before -eq $overList -and $before -eq (Get-Width $nav)) "list $before, $overList, $(Get-Width $nav) px"

        $size = [TssLive]::Client($splitter) -split ','
        $thin = [TssLive]::DividerWidth($splitter)
        Move-Pointer $splitter
        $maxThin = [math]::Ceiling($dpi / 96)
        $lit = Wait-Maybe { $ink = [TssLive]::DividerWidth($splitter); if ($ink -gt $maxThin) { $ink } } 3
        Check "${state}: the whole divider widens on hover, with no resting grip or change of list width" (
            $thin -ge 1 -and $thin -le $maxThin -and $lit -gt $maxThin -and (Get-Width $nav) -eq $before
        ) "continuous centred width: rest $thin; hover $lit"
        Move-Pointer $pane
        $x = [int]([int]$size[0] / 2)
        $y = [int]([int]$size[1] / 2) -shl 16
        $press = [IntPtr]($y -bor $x)
        # lParam is relative to the splitter's old position until the move is handled.
        $move = [IntPtr]($y -bor ($x + [int](24 * $dpi / 96)))
        [void][TssLive]::SendMessageW($splitter, $WM_LBUTTONDOWN, [IntPtr]1, $press)
        try {
            [void][TssLive]::SendMessageW($splitter, 0x200, [IntPtr]1, $move) # WM_MOUSEMOVE with the left button held
            $after = Get-Width $nav
            $pageAfter = Get-Width $pane
            Check "${state}: dragging changes both panes live within their bounds" (
                $after -gt $before -and $after -ge [math]::Floor(160 * $dpi / 96) -and $pageAfter -ge [math]::Floor(360 * $dpi / 96) -and
                $after + $pageAfter -eq $before + $pageBefore
            ) "list $before to $after px, page $pageBefore to $pageAfter px at $dpi dpi"
            Check "${state}: dragging has not written window.txt yet" ((Read-WindowSizeFile $c) -eq $oldSize)
        } finally {
            # Release at the grip in its new position.
            [void][TssLive]::SendMessageW($splitter, $WM_LBUTTONUP, [IntPtr]::Zero, $press)
        }
        $dragDip = [int][math]::Round($after * 96 / $dpi)
        $dragSaved = Read-WindowSizeFile $c
        Check "${state}: releasing the splitter saves the new list width" ($dragSaved -match "^\d+ \d+ $dragDip$") "window.txt: $dragSaved"

        if ($Diff) {
            Check 'resizing the diff keeps both scroll positions' (
                $listScroll -gt 0 -and $pageScroll -gt 0 -and [TssLive]::GetScrollPos($nav, 1) -eq $listScroll -and [TssLive]::GetScrollPos($pane, 1) -eq $pageScroll
            ) "files $listScroll, code $pageScroll"
        }

        $focused = [TssLive]::Focused($Window) -eq $splitter
        $tabbedBack = $false
        if ($focused) {
            Send-FocusedKeys $Window $splitter '{TAB}'
            $next = Wait-Maybe { $h = [TssLive]::Focused($Window); if ($h -ne [IntPtr]::Zero -and $h -ne $splitter) { $h } } 3
            if ($next) {
                Send-FocusedKeys $Window $next '+{TAB}'
                $tabbedBack = Wait-Maybe { [TssLive]::Focused($Window) -eq $splitter } 3
            }
        }
        Check "${state}: Tab reaches the splitter, named Resize list" ($tabbedBack -and [TssLive]::Text($splitter) -ceq 'Resize list')
        if ($tabbedBack) {
            Send-FocusedKeys $Window $splitter '{LEFT}'
            $keyDip = $dragDip - 8
            $keySaved = Wait-Maybe { $t = Read-WindowSizeFile $c; if ($t -match "^\d+ \d+ $keyDip$") { $t } } 3
            $keyWidth = Get-Width $nav
            Check "${state}: Left changes the focused splitter width by 8 DIP and saves it" (
                $null -ne $keySaved -and [math]::Abs(($after - $keyWidth) - 8 * $dpi / 96) -le 1
            ) "list $after to $keyWidth px at $dpi dpi; window.txt: $(Read-WindowSizeFile $c)"
        }

        $pic = Save-Shot $Window $(if ($Diff) { '09b-diff-splitter' } else { '05b-source-splitter' })
        $painted = if ($Diff) { @(@($UiPanel.Files, $entry), @($UiPanel.Head, $UiId.Title), @($splitPanel, $splitId)) } else { @(@($UiPanel.Nav, $entry), @($UiPanel.Page, $UiId.Title), @($splitPanel, $splitId)) }
        Test-Painted $pic $Window "${state} after resizing" $painted
        Test-Layout $Window "${state} after resizing"
    } finally {
        [void][TssLive]::SetCursorPos([int]$was[0], [int]$was[1])
    }
}

# Send pointer input to the row itself; BM_CLICK would bypass its hit testing.
function Click-RowAt([IntPtr]$Row, [int]$X) {
    $size = [TssLive]::Client($Row) -split ','
    $lp = [IntPtr](([int]([int]$size[1] / 2) -shl 16) -bor $X)
    [void][TssLive]::PostMessageW($Row, $WM_LBUTTONDOWN, [IntPtr]1, $lp)
    [void][TssLive]::PostMessageW($Row, $WM_LBUTTONUP, [IntPtr]::Zero, $lp)
}

# Send real chords only on the dedicated UI desktop, and only while this fixture owns keyboard focus.
function Send-FocusedKeys([IntPtr]$Window, [IntPtr]$Control, [string]$Keys) {
    if ($Control -eq [IntPtr]::Zero -or [TssLive]::GetForegroundWindow() -ne $Window -or [TssLive]::Focused($Window) -ne $Control) {
        throw "Cannot send $Keys safely: the fixture control does not have foreground keyboard focus."
    }
    [System.Windows.Forms.SendKeys]::SendWait($Keys)
}

function Choose-RowAction($c, [IntPtr]$Window, [int]$Id, [int]$Key, [string]$Action) {
    $row = Get-Ui $Window $UiPanel.Page $Id
    Click-RowAt $row 5 # focus the flat row before using the keyboard
    Send-Key $row $Key
    $menu = Wait-Menu $c.Tray
    if ($menu -eq [IntPtr]::Zero) { throw "Row key $Key did not open the actions menu for $Action" }
    $items = @([TssLive]::MenuItems($menu) | ForEach-Object { ($_ -replace '&', '') -replace ' \(default\)$', '' })
    $common = @('Open folder', 'Preview', 'Copy path', 'Copy GitHub link', 'Open on GitHub')
    Check 'the row menu labels every available everyday action' (@($common | Where-Object { $_ -notin $items }).Count -eq 0) ($items -join ' | ')
    $index = [array]::IndexOf($items, $Action)
    if ($index -lt 0) { Send-Key $menu $VK_ESCAPE; throw "Missing row menu item: $Action" }
    Choose-MenuItem $menu $index
    [void](Wait-Live { (Find-LiveWindow $c.Tray.Id $MENU_CLASS -Visible) -eq [IntPtr]::Zero } 'the row menu to close' 5)
}

function Test-BodyTip($c, $Row) {
    $parts = @($Row.Facts, $Row.Detail | Where-Object { $_ } | ForEach-Object { $_ -replace "`r`n", "`n" })
    $tip = Wait-Maybe {
        $t = Find-LiveWindow $c.Tray.Id 'tooltips_class32' -Visible
        if ($t -eq [IntPtr]::Zero) { return }
        $label = [TssLive]::Text($t, 256 + 2 * ($parts -join '').Length) -replace "`r`n", "`n"
        if ($parts.Count -and @($parts | Where-Object { -not $label.Contains($_) }).Count -eq 0) { $label }
    } 5 50
    Check "hovering over the body of $($Row.Name) shows its facts and explanation when present" ($null -ne $tip) ($parts -join ' / ')
}

# The Sync now in a source's schedule card checks only that source, and its tip says so (the one at the top of the window
# checks every enabled source).
function Test-StripTip($c, [IntPtr]$Window) {
    $over = [TssLive]::CoveredBy($Window)
    if ($over -ne '') { Check 'the strip''s Sync now has an unobstructed view' $false $over; return }
    $was = ([TssLive]::CursorAt()) -split ','
    try {
        Move-Pointer (Get-Ui $Window $UiPanel.Page $UiId.SyncSource)
        $tip = Wait-Maybe {
            $t = Find-LiveWindow $c.Tray.Id 'tooltips_class32' -Visible
            if ($t -ne [IntPtr]::Zero -and ($label = [TssLive]::Text($t, 256)) -match '^Checks only this source now\.') { $label }
        } 5 50
        Check 'hovering the Sync now in the schedule card says it checks only this source' ($null -ne $tip -and $tip -notmatch 'every enabled') $tip
    } finally { [void][TssLive]::SetCursorPos([int]$was[0], [int]$was[1]) }
}

# Read the flat row before interacting; exercise both its keyboard menu and its painted pointer targets.
function Test-SkillRow($c, [IntPtr]$Window) {
    $dot = [string][char]0x00B7
    # A file of my own in beta: it is mine, so it changes nothing and Preview does not show it.
    $mine = Join-Path $c.Skills 'beta\my-beta-notes.md'
    [IO.File]::WriteAllText($mine, "my notes`n")
    Wait-Settled $c
    try {
        $row = @(Read-Skills $Window | Where-Object { $_.Name -eq 'beta' })
        if ($row.Count -ne 1) { Check 'beta is listed' $false; return }
        $id = $row[0].Id
        $beta = $row[0]
        $files = @((Get-UpstreamFiles $c.Repo $c.Ref 'skills').Keys | Where-Object { $_ -like 'beta/*' } | ForEach-Object { $_.Substring(5) } | Sort-Object)
        $commit = ([string](Invoke-Gh @('api', "repos/$($c.Repo)/git/ref/heads/$($c.Branch)", '--jq', '.object.sha'))).Trim().ToLowerInvariant()
        $count = if ($files.Count -eq 1) { '1 file' } else { "$($files.Count) files" }
        $facts = if ($beta) { [string]$beta.Facts } else { '' }
        Check 'the installed row includes its version, file count, size and update time' ($facts -match "^Version $($commit.Substring(0, 7)) $dot $count, \d+(\.\d)? (bytes?|KB|MB) $dot Updated .+") "$facts (GitHub: $($commit.Substring(0, 7)), $count)"
        Check 'the installed row has no separate action buttons' ($beta.Buttons.Count -eq 0)
        $pane = [TssLive]::GetDlgItem($Window, $UiPanel.Page)
        [void][TssLive]::SendMessageW($pane, 0x115, [IntPtr]7, [IntPtr]::Zero) # SB_BOTTOM
        $pic = Save-Shot $Window '05c-flat-skill'
        Test-Painted $pic $Window 'a flat installed skill' (,@($UiPanel.Page, $id))

        # ---- Copy path and Copy GitHub link
        $clipWas = Get-Clipboard -Raw -ErrorAction SilentlyContinue
        try {
            $path = Join-Path $c.Skills 'beta'
            Choose-RowAction $c $Window $id $VK_RETURN 'Copy path'
            $copied = Wait-Maybe { if ((Get-Clipboard -Raw) -eq $path) { $true } } 5
            $said = Wait-Maybe { $s = (Read-Hero $Window).Sub; if ($s -like 'Copied: *') { $s } } 5
            Check 'Copy path puts the folder of the skill on the clipboard, and says so' ($copied -and $said -eq "Copied: $path") "clipboard: $(Get-Clipboard -Raw) / $((Read-Hero $Window).Sub)"
            $link = "https://github.com/$($c.Repo)/tree/$($c.Ref)/skills/beta"
            Choose-RowAction $c $Window $id $VK_APPS 'Copy GitHub link'
            $copied = Wait-Maybe { if ((Get-Clipboard -Raw) -eq $link) { $true } } 5
            Check 'Copy GitHub link puts the address of the skill''s folder on GitHub on the clipboard' ($null -ne $copied) "clipboard: $(Get-Clipboard -Raw)"
        } finally {
            if ($clipWas) { Set-Clipboard -Value $clipWas } else { [void][TssLive]::ClearClipboard() }
        }

        # ---- Preview, and back
        Choose-RowAction $c $Window $id $VK_RETURN 'Preview'
        [void](Wait-Maybe { Read-Ui $Window $UiPanel.Files $UiId.File } 15)
        $entries = @(for ($i = 0; $i -lt 500; $i++) { $t = Read-Ui $Window $UiPanel.Files ($UiId.File + $i); if ($null -eq $t) { break }; $t })
        $names = @($entries | ForEach-Object { ($_ -split "`n", 2)[0] } | Sort-Object)
        $odd = @($entries | Where-Object { ($_ -split "`n", 2)[1] -notmatch '^(1 line|\d+ lines|Empty|Not text)$' })
        Check 'Preview lists the files GitHub put in the skill, each with how many lines it has, and not my own file' ($entries.Count -gt 0 -and ($names -join '|') -eq ($files -join '|') -and $odd.Count -eq 0) (($entries -join ' / ') -replace "`n", ' - ')
        $head = Read-Panel $Window $UiPanel.Head
        Check 'it names the skill, says it shows the files as they are on this PC without mine, and offers no choice' ((Read-Ui $Window $UiPanel.Head $UiId.Title) -eq 'beta' -and $head -match 'Files you added are not shown' -and $head -notmatch 'Use the GitHub version|Keep my version') $head
        $pic = Save-Shot $Window '05d-preview'
        Test-Painted $pic $Window 'a Preview' @(@($UiPanel.Head, $UiId.Back), @($UiPanel.Head, $UiId.Title), @($UiPanel.Files, $UiId.File))
        if ($pic -and $pic.Screen) {
            # The lines are drawn by the code panel itself, not by controls in it.
            $wb = ([TssLive]::Bounds($Window)) -split ','
            $cb = ([TssLive]::Bounds([TssLive]::GetDlgItem($Window, $UiPanel.Code))) -split ','
            $contrast = [TssLive]::Contrast($pic.Path, [int]$cb[0] - [int]$wb[0], [int]$cb[1] - [int]$wb[1], [int]$cb[2] - [int]$cb[0], [int]$cb[3] - [int]$cb[1])
            Check 'a Preview: the picture shows the lines of the first file drawn' ($contrast -ge 40) "the code panel varies by $contrast"
        }
        Test-Layout $Window 'a Preview'
        Send-Key (Get-Ui $Window $UiPanel.Head $UiId.Back) $VK_ESCAPE
        $back = Wait-Maybe { if ([TssLive]::Shown([TssLive]::GetDlgItem($Window, $UiPanel.Page)) -and -not [TssLive]::Shown([TssLive]::GetDlgItem($Window, $UiPanel.Head))) { $true } } 5
        $differs = @(Compare-Skill $c 'beta')
        Check 'Esc goes back to the page, and Preview changed nothing: my file is still there, the rest as on GitHub' ($back -and ($differs -join ', ') -eq 'unexpected: beta/my-beta-notes.md') ($differs -join ', ')

        # ---- hit the controls the row actually painted, rather than calculating their positions from the status pill
        $over = [TssLive]::CoveredBy($Window)
        if ($over -ne '') { Check 'the row probes have an unobstructed view' $false $over; return }
        $was = ([TssLive]::CursorAt()) -split ','
        $opened = $null
        $dpi = [int][TssLive]::GetDpiForWindow($Window)
        $px = { param([int]$Dips) [int][math]::Round($Dips * $dpi / 96) }
        $original = [int[]]([TssLive]::Bounds($Window) -split ',')
        $width = $original[2] - $original[0]; $height = $original[3] - $original[1]
        $probe = {
            param($mode)
            $wb = ([TssLive]::Bounds($Window)) -split ','
            Move-Pointer ([TssLive]::GetDlgItem($Window, $UiPanel.Hero))
            # Preview returned focus to beta. Give focus to a different flat row for the unadorned picture.
            Click-RowAt (Get-Ui $Window $UiPanel.Page $UiId.Skill) 5
            Start-Sleep -Milliseconds 300
            $pane = [TssLive]::GetDlgItem($Window, $UiPanel.Page)
            [void][TssLive]::SendMessageW($pane, 0x115, [IntPtr]7, [IntPtr]::Zero) # SB_BOTTOM: beta and gamma into view
            $rowH = Get-Ui $Window $UiPanel.Page $id
            $away = Save-Shot $Window "05e-$mode-row-mouse-away"
            $at = [TssLive]::Bounds($rowH)
            $rb = $at -split ','
            $cy = [int](([int]$rb[1] + [int]$rb[3]) / 2)
            $w = [int]$rb[2] - [int]$rb[0]; $h = [int]$rb[3] - [int]$rb[1]
            $x = [int]$rb[0] - [int]$wb[0]; $y = [int]$rb[1] - [int]$wb[1]
            [void][TssLive]::SetCursorPos([int]$rb[0] + (& $px 48), $cy) # over beta's name, before its action icons
            $onRow = Save-Shot $Window "05f-$mode-row-hovered"
            Test-BodyTip $c (Read-Skills $Window | Where-Object Id -eq $id)
            $icons = @(if ($away.Screen -and $onRow.Screen -and [TssLive]::Bounds($rowH) -eq $at) {
                [TssLive]::NewGlyphs($away.Path, $onRow.Path, $x, $y, $w, $h, (& $px 6))
            })
            $counts = if ($mode -eq 'compact') { 2..5 } else { 5 }
            Check "${mode}: hover reveals the expected targets after the name" ($icons.Count -in $counts -and $icons[0] -lt ($w / 2)) "expected $($counts -join '/'); new glyph centres: $($icons -join ', ') in $w px"
            if ($icons.Count -notin $counts) { return }

            $tips = @("Open this skill$([char]0x2019)s folder in File Explorer.", 'Preview', 'Copy path', 'Copy GitHub link', 'Open on GitHub')
            for ($i = 0; $i -lt $icons.Count; $i++) {
                $expected = if ($i -eq $icons.Count - 1 -and $icons.Count -lt 5) { 'More actions' } else { $tips[$i] }
                [void][TssLive]::SetCursorPos([int]$rb[0] + $icons[$i], $cy)
                $tip = Wait-Maybe {
                    $t = Find-LiveWindow $c.Tray.Id 'tooltips_class32' -Visible
                    if ($t -ne [IntPtr]::Zero -and ($label = [TssLive]::Text($t)) -ceq $expected) { $label }
                } 5 50
                Check "inline target $($i + 1) is labeled $expected on hover" ($null -ne $tip) $tip
                if (-not $tip) { return } # never activate an unidentified painted target
            }

            $next = Get-Ui $Window $UiPanel.Page ($id + $UiId.SkillStride)
            $nextAt = [TssLive]::Bounds($next)
            Click-RowAt $rowH (& $px 8)
            Move-Pointer ([TssLive]::GetDlgItem($Window, $UiPanel.Hero))
            [void](Wait-Maybe { [TssLive]::Focused($Window) -eq $rowH } 2)
            $menu = Find-LiveWindow $c.Tray.Id $MENU_CLASS -Visible
            $flat = @(Read-Skills $Window | Where-Object Name -eq 'beta')
            Check 'clicking the flat body neither opens a menu nor expands the row' ($menu -eq [IntPtr]::Zero -and $flat.Count -eq 1 -and $flat[0].Buttons.Count -eq 0 -and $flat[0].Facts -and [TssLive]::Bounds($next) -eq $nextAt)
            if ($menu -ne [IntPtr]::Zero) { Send-Key $menu $VK_ESCAPE; return }
            $alpha = Get-Ui $Window $UiPanel.Page $UiId.Skill
            Click-RowAt $alpha 5
            [void](Wait-Live { [TssLive]::Focused($Window) -eq $alpha } 'alpha to have keyboard focus' 3)
            Send-FocusedKeys $Window $alpha '{TAB}'
            $tabbed = Wait-Maybe { [TssLive]::Focused($Window) -eq $rowH } 3
            Check 'Tab moves keyboard focus from alpha to beta' $tabbed
            if (-not $tabbed) { return }
            $focus = Save-Shot $Window "05g-$mode-flat-row-tab-focused"
            $focused = @(if ($focus.Screen -and [TssLive]::Bounds($rowH) -eq $at) {
                [TssLive]::NewGlyphs($away.Path, $focus.Path, $x, $y, $w, $h, (& $px 6))
            })
            Check 'focus keeps the same actions visible when the pointer leaves' ($focused.Count -ge $icons.Count -and ($focused[0..($icons.Count - 1)] -join ',') -eq ($icons -join ','))
            if ($mode -eq 'wide') {
                Send-FocusedKeys $Window $rowH '+{F10}'
                $shortcut = Wait-Menu $c.Tray
                Check 'Shift+F10 on the Tab-focused row opens its actions' ($shortcut -ne [IntPtr]::Zero)
                if ($shortcut -ne [IntPtr]::Zero) {
                    $labels = [TssLive]::MenuItems($shortcut) -join ' | '
                    Check 'the keyboard menu belongs to the skill' ($labels -match 'Copy path' -and $labels -match 'Copy GitHub link') $labels
                    Send-Key $shortcut $VK_ESCAPE
                    [void](Wait-Live { (Find-LiveWindow $c.Tray.Id $MENU_CLASS -Visible) -eq [IntPtr]::Zero } 'the keyboard menu to close' 5)
                }
            }
            if ($icons.Count -lt 5) {
                Click-RowAt $rowH $icons[-1]
                $more = Wait-Menu $c.Tray
                Check 'on a narrow row the last painted target opens More' ($more -ne [IntPtr]::Zero)
                if ($more -ne [IntPtr]::Zero) {
                    $labels = [TssLive]::MenuItems($more) -join ' | '
                    Check 'More includes the hidden GitHub action' ($labels -match 'Open on GitHub') $labels
                    Send-Key $more $VK_ESCAPE
                    [void](Wait-Live { (Find-LiveWindow $c.Tray.Id $MENU_CLASS -Visible) -eq [IntPtr]::Zero } 'More to close' 5)
                }
            }
            [pscustomobject]@{ Handle = $rowH; Icons = $icons }
        }
        try {
            [void][TssLive]::Foreground($Window)
            $frame = $width - [int](([TssLive]::Client($Window) -split ',')[0])
            # The supported minimum client width, at this window's DPI. Keep the height and desktop position.
            [void][TssLive]::SetWindowPos($Window, [IntPtr]::Zero, 0, 0, ((& $px 640) + $frame), $height, 0x16)
            [void](& $probe 'compact')
            $area = [System.Windows.Forms.Screen]::FromHandle($Window).WorkingArea
            $wide = [math]::Min([math]::Max($width, ((& $px 980) + $frame)), $area.Width)
            $left = [math]::Max($area.Left, [math]::Min($original[0], $area.Right - $wide))
            [void][TssLive]::SetWindowPos($Window, [IntPtr]::Zero, $left, $original[1], $wide, $height, 0x14)
            $strip = & $probe 'wide'
            if (-not $strip) { return }
            Click-RowAt $strip.Handle $strip.Icons[0]
            $target = [TssLive]::LongPath($path)
            $shell = New-Object -ComObject Shell.Application
            $opened = Wait-Maybe { foreach ($w in @($shell.Windows())) { try { if ([TssLive]::LongPath($w.Document.Folder.Self.Path) -eq $target) { $w } } catch { } } } 10 300
            Check 'Open folder opens the installed skill directory in File Explorer' ($null -ne $opened) $target
        } finally {
            if ($opened) { foreach ($w in @($opened)) { try { $w.Quit() } catch { } } }
            [void][TssLive]::SetWindowPos($Window, [IntPtr]::Zero, $original[0], $original[1], $width, $height, 0x14)
            [void][TssLive]::SetCursorPos([int]$was[0], [int]$was[1])
        }
    } finally {
        Remove-Item -LiteralPath $mine -Force -ErrorAction SilentlyContinue
        Wait-Settled $c
    }
}

function Test-Ui {
    Add-Type -AssemblyName System.Windows.Forms
    $c = New-Env 'ui' -WithProxy
    $keys = Get-StartupKeys $c.Home
    $uiEntry = "`"$([TssLive]::LongPath((Join-Path $c.Root 'bin\tiny-skill-sync.exe')))`" --background"
    try {
        $area = [System.Windows.Forms.Screen]::PrimaryScreen.WorkingArea
        $tray = $null
        $dot = [string][char]0x00B7

        # Stage the second source before the first preview can cache the run branch's root listing.
        $longFolder = 'a-folder-with-a-rather-long-name-for-the-layout/and-a-second-level-that-keeps-on-going'
        $longSkill = 'a-skill-whose-name-is-long-as-well'
        $longPath = "$longFolder/$longSkill/SKILL.md"
        [void](Push-Upstream $c.Repo $c.Branch @(@{ Path = $longPath; Text = "---`nname: $longSkill`ndescription: Layout fixture`n---`nFixture skill.`n" }) 'long-name layout fixture')
        [void](Wait-Live { (Get-PublicFiles $c.Repo $c.Branch '').Contains($longPath) } 'the public branch-root listing to show the long-name fixture' 150 15000)

        # ---- the first start: nothing is set up, so the window opens by itself, on the welcome page
        $clock = [Diagnostics.Stopwatch]::StartNew()
        $tray = Start-Tray $c
        $win = Wait-Maybe { $w = Find-LiveWindow $tray.Id $WINDOW_CLASS -Visible; if ($w -ne [IntPtr]::Zero) { $w } } 10 25
        $opened = $clock.ElapsedMilliseconds
        Check 'with nothing set up, the window opens by itself' ($null -ne $win) "visible $opened ms after the start"
        if ($null -eq $win) { return }
        # Keep this throwaway window visible even when the installed app is open too.
        [void][TssLive]::SetWindowPos($win, [IntPtr](-1), 0, 0, 0, 0, 0x13)
        Start-Sleep -Milliseconds 800
        $b = ([TssLive]::Bounds($win)) -split ','
        Check 'the window is on the screen' ([int]$b[0] -ge $area.Left - 16 -and [int]$b[1] -ge $area.Top -and [int]$b[2] -le $area.Right + 16 -and [int]$b[3] -le $area.Bottom + 16) ("window $($b -join ',') in the work area $($area.Left),$($area.Top),$($area.Right),$($area.Bottom)")
        $ping = [TssLive]::Ping($win, 2000)
        Check 'the window answers at once' ($ping -ge 0 -and $ping -lt 200) "$ping ms"
        $hero = Read-Hero $win
        Check 'the top of the window says what to do' ($hero.Title -eq 'Add a source to start') "$($hero.Title) / $($hero.Sub)"
        Check 'the list of sources is empty, and the page offers Add source' (@(Read-Nav $win).Count -eq 0 -and $null -ne (Read-Ui $win $UiPanel.Page $UiId.WelcomeAdd)) (Read-Panel $win $UiPanel.Page)
        Check 'Sync now is greyed out, as there is nothing to sync' (-not [TssLive]::IsWindowEnabled((Get-Ui $win $UiPanel.Hero $UiId.Sync)))
        $pic = Save-Shot $win '01-first-start'
        Test-Painted $pic $win 'first start' @(@($UiPanel.Hero, $UiId.HeroTitle), @($UiPanel.Nav, $UiId.NavAdd), @($UiPanel.Nav, $UiId.NavSettings), @($UiPanel.Page, $UiId.WelcomeAdd))
        Test-Layout $win 'first start'
        Test-TabOrder $win 'first start'

        # ---- Settings
        Click-Ui $win $UiPanel.Nav $UiId.NavSettings
        $folder = Wait-Maybe { Read-Ui $win $UiPanel.Page $UiId.SkillsDir } 5
        Check 'Settings shows the skills folder the app was given' ($folder -eq $c.Skills) $folder
        $default = Read-Ui $win $UiPanel.Page $UiId.DefaultEvery
        Check 'the default Sync every interval is 1 day' ($default -match '^Sync every\r?\n1 day$') $default
        # Inspect the isolated copy's sign-in row without changing its credential.
        $token = Read-Ui $win $UiPanel.Page $UiId.TokenText
        $signIn = Read-Ui $win $UiPanel.Page $UiId.SignInSettings
        $delete = Read-Ui $win $UiPanel.Page $UiId.DeleteToken
        $agrees = ($token -match 'No token is saved, so your GitHub CLI sign-in is used' -and $null -eq $delete) -or ($token -match 'Your token is saved' -and $delete -eq 'Delete token')
        Check 'it offers sign-in and only offers deletion for a saved token' ($signIn -eq "Sign in$([char]0x2026)" -and $agrees) "$token / $signIn / $delete"
        $switch = Find-Ui $win $UiPanel.Page $UiId.Startup
        $startNote = Read-Ui $win $UiPanel.Page $UiId.StartupText
        $offSwitch = $switch -ne [IntPtr]::Zero -and [TssLive]::IsWindowEnabled($switch) -and -not (Get-Checked $win $UiPanel.Page $UiId.Startup)
        Check 'it has a Start with Windows switch, off and ready to turn on, and says what it does' ($offSwitch -and $startNote -eq 'Starts in the tray when you sign in to Windows, without opening its window.') $startNote
        $globals = @(0..3 | ForEach-Object { '{0}={1}' -f (Read-Ui $win $UiPanel.Page ($UiId.GlobalType + $_)), (Get-Checked $win $UiPanel.Page ($UiId.GlobalType + $_)) }) -join ', '
        Check 'its Sources group has the four type switches, all on' (
            (Read-Ui $win $UiPanel.Page $UiId.SourcesHeading) -eq 'Sources' -and
            $globals -eq 'Sync skills by default=True, Sync agents by default=True, Sync instruction files by default=True, Sync plugins by default=True'
        ) $globals
        $ignored = Read-Ui $win $UiPanel.Page $UiId.IgnoredText
        Check 'repository-specific items are off, and the default ignored folders are listed with an Edit button' (
            (Read-Ui $win $UiPanel.Page $UiId.GlobalRepoItems) -eq 'Include repo-specific skills and agents' -and -not (Get-Checked $win $UiPanel.Page $UiId.GlobalRepoItems) -and
            $ignored -eq 'Folders with these names are skipped in every source: sample, example, samples, examples, test, tests.' -and
            (Read-Ui $win $UiPanel.Page $UiId.IgnoredEdit) -eq "Edit$([char]0x2026)"
        ) $ignored
        $pic = Save-Shot $win '02-settings'
        Test-Painted $pic $win 'Settings' @(@($UiPanel.Page, $UiId.DefaultEvery), @($UiPanel.Page, $UiId.GlobalType))
        $pagePane = [TssLive]::GetDlgItem($win, $UiPanel.Page)
        $pageBottom = ([int[]]([TssLive]::Bounds($pagePane) -split ','))[3]
        for ($i = 0; $i -lt 60 -and ([int[]]([TssLive]::Bounds((Get-Ui $win $UiPanel.Page $UiId.IgnoredEdit)) -split ','))[3] -gt $pageBottom; $i++) {
            [void][TssLive]::SendMessageW($pagePane, 0x115, [IntPtr]1, [IntPtr]::Zero) # WM_VSCROLL, SB_LINEDOWN
            Start-Sleep -Milliseconds 30
        }
        Start-Sleep -Milliseconds 300
        $pic = Save-Shot $win '02b-settings-sources'
        Test-Painted $pic $win 'Settings, its Sources group' @(@($UiPanel.Page, ($UiId.GlobalType + 3)), @($UiPanel.Page, $UiId.GlobalRepoItems), @($UiPanel.Page, $UiId.IgnoredEdit))
        Test-Layout $win 'Settings, its Sources group'
        Show-PageControl $win $UiId.SignInSettings
        $pic = Save-Shot $win '02c-settings-startup-token'
        Test-Painted $pic $win 'Settings, Start with Windows and the token' @(@($UiPanel.Page, $UiId.Startup), @($UiPanel.Page, $UiId.SkillsDir), @($UiPanel.Page, $UiId.SignInSettings))
        [void][TssLive]::SendMessageW($pagePane, 0x115, [IntPtr]6, [IntPtr]::Zero) # SB_TOP
        Start-Sleep -Milliseconds 300
        Test-Layout $win 'Settings'
        Test-TabOrder $win 'Settings'

        # ---- add a source through its question and its preview, the answers slowed down so that the check can be watched
        Click-Ui $win $UiPanel.Nav $UiId.NavAdd
        $ask = Wait-Maybe { $d = Find-Ask $tray; if ($d -ne [IntPtr]::Zero) { $d } } 8
        Check 'Add source asks for the source' ($null -ne $ask)
        if ($null -eq $ask) { return }
        Start-Sleep -Milliseconds 400
        $said = Read-Panel $ask $AskPanel
        Note "the question: $said"
        $note = Read-Ui $ask $AskPanel $AskId.Note
        Check 'it has no box for a token; a note says private repositories work by themselves' (
            $note -ceq 'Private repositories work automatically once you are signed in to GitHub. Settings shows the ways to sign in.' -and
            $said -notmatch 'Use my token|Private repository$') $note
        Check 'it asks for the location only: no type picker, as the app finds every type' ($null -eq (Read-Ui $ask $AskPanel $AskId.Choice) -and (Read-Ui $ask $AskPanel $AskId.Label) -eq 'GitHub repository, branch or folder') (Read-Ui $ask $AskPanel $AskId.Label)
        Check 'the Add question names the schedule and its current value' (
            (Read-Ui $ask $AskPanel $AskId.ComboLabel) -ceq 'Sync every' -and
            (Read-Ui $ask $AskPanel $AskId.Combo) -cmatch '^Sync every\r?\nDefault \(1 day\)$'
        ) (Read-Ui $ask $AskPanel $AskId.Combo)
        Set-UiText (Get-Ui $ask $AskPanel $AskId.Edit) (Get-Address $c)
        $hint = Wait-Maybe { $t = Read-Ui $ask $AskPanel $AskId.Hint; if ($t -eq "$($c.Repo) $dot $($c.Ref)/skills (GitHub tells where the branch name ends)") { $t } } 5
        Check 'as the address is typed, the question says what it reads it as' ($null -ne $hint) (Read-Ui $ask $AskPanel $AskId.Hint)
        $askArea = [System.Windows.Forms.Screen]::FromHandle($ask).WorkingArea
        $askBox = [int[]]([TssLive]::Bounds($ask) -split ',')
        Check 'the Add source question fits in the work area' (
            $askBox[0] -ge $askArea.Left -and $askBox[2] -le $askArea.Right -and $askBox[1] -ge $askArea.Top -and $askBox[3] -le $askArea.Bottom
        ) "window $($askBox -join ','); work area $askArea"
        $pane = [TssLive]::GetDlgItem($ask, $AskPanel)
        $paneBox = [int[]]([TssLive]::Bounds($pane) -split ',')
        $labelBox = [int[]]([TssLive]::Bounds((Get-Ui $ask $AskPanel $AskId.ComboLabel)) -split ',')
        $comboBox = [int[]]([TssLive]::Bounds((Get-Ui $ask $AskPanel $AskId.Combo)) -split ',')
        Check 'the schedule label and choice are aligned and do not overlap' (
            $labelBox[0] -eq $comboBox[0] -and $labelBox[3] -le $comboBox[1] -and
            $labelBox[0] -ge $paneBox[0] -and $labelBox[2] -le $paneBox[2] -and $comboBox[2] -le $paneBox[2]
        ) "label $($labelBox -join ','); choice $($comboBox -join ',')"
        $shows = { param($id)
            $box = [int[]]([TssLive]::Bounds((Get-Ui $ask $AskPanel $id)) -split ',')
            $box[1] -ge $paneBox[1] -and $box[3] -le $paneBox[3]
        }
        $pic = Save-Shot $ask '03-add'
        $top = @(@($AskPanel, $AskId.Heading), @($AskPanel, $AskId.Edit), @($AskPanel, $AskId.Hint))
        $foot = @(@($AskPanel, $AskId.Ok), @($AskPanel, $AskId.Cancel))
        if (-not (& $shows $AskId.Ok)) {
            Test-Painted $pic $ask 'the Add question at the top' $top
            [void][TssLive]::SendMessageW($pane, 0x115, [IntPtr]7, [IntPtr]::Zero) # WM_VSCROLL, SB_BOTTOM
            Check 'scrolling the Add question brings Preview and Cancel into view' ((& $shows $AskId.Ok) -and (& $shows $AskId.Cancel))
            $pic = Save-Shot $ask '03a-add-footer'
            Test-Painted $pic $ask 'the Add question at the bottom' $foot
        } else {
            Test-Painted $pic $ask 'the Add question' ($top + ,@($AskPanel, $AskId.Note) + $foot)
        }
        Test-Layout $ask 'the Add question'
        Test-TabOrder $ask 'the Add question'
        Click-Ui $ask $AskPanel $AskId.Ok
        Check 'the question closed once Preview was clicked' ($null -ne (Wait-Maybe { if ((Find-Ask $tray) -eq [IntPtr]::Zero) { $true } } 5))
        $preview = Wait-Maybe {
            if ((Read-Ui $win $UiPanel.Page $UiId.ConfirmSource) -eq 'Add and keep in sync') { Read-SourcePage $win }
        } 60
        $previewRows = @(Read-Skills $win)
        Note "the preview: $($preview -replace '\s+', ' ')"
        Check 'the shared source page shows the location and detected counts, starts paused, and saves and installs nothing' (
            $preview -match [regex]::Escape($c.Repo) -and $preview -match [regex]::Escape($c.Ref) -and $preview -match 'the skills folder' -and
            $preview -match 'Skills \(3\), expanded\.' -and $preview -match 'Agents \(0\), expanded\.' -and
            $preview -match 'Instructions \(0\), expanded\.' -and $preview -match 'Plugins \(0\), expanded\.' -and
            $preview -match 'Preview only\. Nothing has been saved or installed\.' -and
            (Read-Ui $win $UiPanel.Page $UiId.ConfirmSource) -eq 'Add and keep in sync' -and
            -not (Get-Checked $win $UiPanel.Page $UiId.Enabled) -and
            (Test-SourceSettingsEditable $win) -and
            $previewRows.Count -eq 3 -and @($previewRows | Where-Object { $_.Tag -ne 'Preview' -or $_.Buttons.Count }).Count -eq 0 -and
            ($previewRows.Name -join ',') -eq 'alpha,beta,gamma' -and
            $null -eq (Read-Ui $win $UiPanel.Page $UiId.More) -and $null -eq (Read-Ui $win $UiPanel.Page $UiId.SyncSource) -and
            (Get-Entries $c.Skills) -eq '' -and @(Read-Nav $win).Count -eq 0
        ) "$(Get-Entries $c.Skills); $(@(Read-Nav $win).Count) source(s)"
        Check 'the preview switch text says Keep in sync: Off' (
            (Read-Ui $win $UiPanel.Page $UiId.Enabled) -eq 'Keep in sync: Off'
        ) (Read-Ui $win $UiPanel.Page $UiId.Enabled)
        $pic = Save-Shot $win '03b-preview'
        Test-Painted $pic $win 'the preview' @(@($UiPanel.Page, $UiId.Title), @($UiPanel.Page, $UiId.InfoText), @($UiPanel.Page, $UiId.ConfirmSource), @($UiPanel.Page, $UiId.CancelSource))
        Test-Layout $win 'the preview'
        Test-TabOrder $win 'the preview'
        $c.Proxy.SetMode('api', 'slow:2500')
        Click-Ui $win $UiPanel.Page $UiId.ConfirmSource
        $seen = New-Object System.Collections.Generic.List[string]
        $sample = { $t = Read-Ui $win $UiPanel.Hero $UiId.HeroSub; if ($t -and -not $seen.Contains($t)) { $seen.Add($t) } }

        # ---- the first repository added: the offer to start with Windows comes over the window while the check goes on
        $offer = Wait-Maybe { & $sample; $d = Find-Ask $tray; if ($d -ne [IntPtr]::Zero -and (Read-Ui $d $AskPanel $AskId.Heading) -eq 'Start with Windows?') { $d } } 10
        Check 'adding the first repository offers to start with Windows' ($null -ne $offer)
        if ($null -ne $offer) {
            $said = Read-Ui $offer $AskPanel $AskId.Text
            $yes = Read-Ui $offer $AskPanel $AskId.Ok
            $no = Read-Ui $offer $AskPanel $AskId.Cancel
            $plainly = $said -match 'start in the tray when you sign in' -and $said -match 'does not slow your sign-in down' -and $said -match 'change this in Settings'
            Check 'it says it starts in the tray, does not slow sign-in down and can be changed in Settings, with Turn on and Not now' ($plainly -and $yes -eq 'Turn on' -and $no -eq 'Not now') "$said / $yes / $no"
            $pic = Save-Shot $offer '04a-start-with-windows'
            Test-Painted $pic $offer 'the offer to start with Windows' @(@($AskPanel, $AskId.Heading), @($AskPanel, $AskId.Text), @($AskPanel, $AskId.Ok), @($AskPanel, $AskId.Cancel))
            Test-Layout $offer 'the offer to start with Windows'
            Test-TabOrder $offer 'the offer to start with Windows'
            Click-Ui $offer $AskPanel $AskId.Cancel
            $closed = Wait-Maybe { & $sample; if ((Find-Ask $tray) -eq [IntPtr]::Zero) { $true } } 5
            Check '"Not now" closes it and writes no entry' ($closed -and $null -eq (Read-StartupEntry $keys)) "entry: $(Read-StartupEntry $keys)"
        }
        $worst = 0
        $watch = [Diagnostics.Stopwatch]::StartNew()
        $done = $false
        $pic = $null
        while ($watch.Elapsed.TotalSeconds -lt 40 -and -not $done) {
            $t = Read-Ui $win $UiPanel.Hero $UiId.HeroSub
            if ($t -and -not $seen.Contains($t)) { $seen.Add($t) }
            if ($t -match 'Checking for updates' -and -not $pic) { $pic = Save-Shot $win '04-checking' }
            $answer = [TssLive]::Ping($win, 3000)
            $worst = [math]::Max($worst, $(if ($answer -lt 0) { 3000 } else { $answer }))
            $nav = @(Read-Nav $win)
            if ($nav.Count -ge 1 -and $nav[0].Sub -eq 'Up to date') { $done = $true }
            Start-Sleep -Milliseconds 100
        }
        $c.Proxy.SetMode('api', 'pass')
        Check 'while it checked, the top of the window said "Checking for updates"' (@($seen | Where-Object { $_ -match 'Checking for updates' }).Count -ge 1) ($seen -join ' / ')
        Check 'the window kept answering while it checked' ($worst -lt 500) "slowest answer $worst ms over $([int]$watch.Elapsed.TotalSeconds) s"
        Check 'the check ends with the source''s row saying its folder, branch, "Skills 3" and "Up to date"' (
            $done -and ($n0 = @(Read-Nav $win)[0]) -and $n0.Repo -eq $c.Repo -and $n0.Branch -eq $c.Ref -and $n0.Folder -eq 'skills' -and $n0.Kinds -eq 'Skills 3' -and $n0.Sub -eq 'Up to date'
        ) (Show-Nav $win)
        $title = Read-Ui $win $UiPanel.Page $UiId.Title
        $sub = Read-Ui $win $UiPanel.Page $UiId.Sub
        Note "the page: $title / $sub"
        Check 'the page of the new source is shown: public, its folder and branch, when it was checked' ($title -eq $c.Repo -and $sub -match "^Public $dot the skills folder on $([regex]::Escape($c.Ref)) $dot checked ") "$title / $sub"
        Check 'the saved source starts with What to sync collapsed and its skills visible' (
            (Read-Ui $win $UiPanel.Page $UiId.SectionWhat) -match '^What to sync, collapsed\.' -and
            (Read-Ui $win $UiPanel.Page $UiId.SectionKind) -eq 'Skills (3), expanded.' -and
            $null -ne (Read-Ui $win $UiPanel.Page $UiId.Skill)
        )
        $head = [int[]]([TssLive]::Bounds((Get-Ui $win $UiPanel.Page $UiId.SectionWhat)) -split ',')
        Check 'the collapsed section is a full card row' ([math]::Abs($head[3] - $head[1] - 56 * [TssLive]::GetDpiForWindow($win) / 96) -le 1)
        Expand-SourceSections $win
        $types = @(0..3 | ForEach-Object { (Read-Ui $win $UiPanel.Page ($UiId.SourceType + $_)) -replace "`r?`n", ' / ' })
        Check 'its What to sync card follows Settings for every type, repo-specific items and folder rules' (
            ($types -join ' ;; ') -eq 'Sync skills / Default (On) ;; Sync agents / Default (On) ;; Sync instruction files / Default (On) ;; Sync plugins / Default (On)' -and
            (Read-Ui $win $UiPanel.Page $UiId.RepoItems) -match '^Repository-specific skills and agents\r?\nDefault \(skip\)$' -and
            (Read-Ui $win $UiPanel.Page $UiId.FolderRules) -eq "Folder rules$([char]0x2026)" -and
            (Read-Ui $win $UiPanel.Page $UiId.FolderRulesText) -eq 'Skips the ignored folders set in Settings.'
        ) (($types -join ' ;; ') + ' | ' + (Read-Ui $win $UiPanel.Page $UiId.RepoItems) + ' | ' + (Read-Ui $win $UiPanel.Page $UiId.FolderRulesText))
        $skills = @(Read-Skills $win)
        Note ('the skills: ' + (($skills | ForEach-Object { "$($_.Name) / $($_.Tag)" }) -join ' ;; '))
        Check 'alpha, beta and gamma each show installed status and facts without repair buttons' ((($skills | ForEach-Object { $_.Name }) -join ',') -eq 'alpha,beta,gamma' -and @($skills | Where-Object { $_.Tag -notmatch '^(Installed|Up to date)$' -or -not $_.Facts -or $_.Buttons.Count }).Count -eq 0)
        Check 'the skills are on disk, equal to upstream' ((Compare-WithUpstream $c.Skills $c.Repo $c.Ref 'skills').Count -eq 0)
        Check 'Sync every shows the default, and Keep in sync is on' (
            (Read-Ui $win $UiPanel.Page $UiId.Every) -match '^Sync every\r?\nDefault \(1 day\)$' -and
            (Get-Checked $win $UiPanel.Page $UiId.Enabled)
        ) (Read-Ui $win $UiPanel.Page $UiId.Every)
        $hero = Wait-Maybe { $h = Read-Hero $win; if ($h.Title -eq 'All skills are up to date') { $h } } 8
        Check 'the top of the window says all skills are up to date, and how the check the user asked for ended' ($null -ne $hero -and $hero.Sub -like 'Checked: skills were updated*') $(if ($hero) { "$($hero.Title) / $($hero.Sub)" } else { (Read-Hero $win).Title })
        $pic = Save-Shot $win '05-installed'
        $sourceBox = [int[]](([TssLive]::Bounds((Get-Ui $win $UiPanel.Nav $UiId.NavRepo))) -split ',')
        $sourceDpi = [int][TssLive]::GetDpiForWindow($win)
        $listBox = [int[]]([TssLive]::Bounds([TssLive]::GetDlgItem($win, $UiPanel.Nav)) -split ',')
        Check 'the first source is a single navigation row with no heading above it' (
            [math]::Abs(($sourceBox[3] - $sourceBox[1]) - 36 * $sourceDpi / 96) -le 1 -and
            [math]::Abs(($sourceBox[1] - $listBox[1]) - 5 * $sourceDpi / 96) -le 1
        ) "$($sourceBox[3] - $sourceBox[1]) px at $sourceDpi dpi"
        Test-Painted $pic $win 'a repository added' @(@($UiPanel.Hero, $UiId.HeroTitle), @($UiPanel.Hero, $UiId.Sync), @($UiPanel.Nav, $UiId.NavRepo), @($UiPanel.Nav, $UiId.NavSettings), @($UiPanel.Page, $UiId.Title), @($UiPanel.Page, $UiId.Every))
        # With What to sync open, its Destinations card puts the skills below the bottom of the window.
        Show-PageControl $win $UiId.Skill
        Test-Painted (Save-Shot $win '05a-installed-skills') $win 'a repository added, scrolled to its skills' (,@($UiPanel.Page, $UiId.Skill))
        Show-PageControl $win $UiId.Title
        Test-Layout $win 'a repository added'
        Test-TabOrder $win 'a repository added'
        Test-ListSplitter $c $win
        $mainSplitter = Get-Ui $win $splitPanel $splitId
        Test-SkillRow $c $win
        Click-Ui $win $UiPanel.Nav $UiId.NavActivity
        $notes = Wait-Maybe { $t = Read-Ui $win $UiPanel.Page $UiId.Note; if ($t) { $t } } 5
        Check 'Activity tells what was done' ($notes -match 'alpha' -or $notes -match 'nstalled') (Read-Panel $win $UiPanel.Page)
        [void](Save-Shot $win '06-activity')

        # ---- Sync every, of the repository and the default
        Open-Repo $win 0
        Choose-Ui $win $UiPanel.Page $UiId.Every '12 hours'
        $cfg = Wait-Maybe { $x = Get-Config $c; if ($x -and $x.sources[0].interval -eq '12h') { $x } } 8
        # The window shows a choice once its save is done, a moment after the file is written.
        $shown = Wait-Maybe { $t = Read-Ui $win $UiPanel.Page $UiId.Every; if ($t -match '^Sync every\r?\n12 hours$') { $t } } 5
        Check 'choosing 12 hours in "Sync every" is saved for that repository, and shown' ($null -ne $cfg -and $null -ne $shown) (Read-Ui $win $UiPanel.Page $UiId.Every)
        $hero = Wait-Maybe { $h = Read-Hero $win; if ($h.Sub -like "3 skills from 1 source $dot checked * $dot next check in *") { $h } } 5
        Check 'once the user does something else, the top of the window sums up: the skills, when they were checked, the next check' ($null -ne $hero) ((Read-Hero $win).Sub)
        Click-Ui $win $UiPanel.Nav $UiId.NavSettings
        [void](Wait-Maybe { Read-Ui $win $UiPanel.Page $UiId.DefaultEvery } 5)
        Choose-Ui $win $UiPanel.Page $UiId.DefaultEvery '6 hours'
        $cfg = Wait-Maybe { $x = Get-Config $c; if ($x -and $x.default_interval -eq '6h') { $x } } 8
        Check 'choosing 6 hours as the default in Settings is saved, and the repository keeps its own' ($null -ne $cfg -and $cfg.sources[0].interval -eq '12h') ('default ' + $(if ($cfg) { $cfg.default_interval } else { '-' }))

        # ---- Start with Windows, in Settings
        Click-Ui $win $UiPanel.Page $UiId.Startup
        $on = Wait-Maybe { if ((Read-StartupEntry $keys) -and (Get-Checked $win $UiPanel.Page $UiId.Startup)) { $true } } 8
        $now = Read-StartupEntry $keys
        Check 'turning Start with Windows on writes an entry that starts this copy with --background' ($on -and $now -eq $uiEntry) $now
        [void](Save-Shot $win '07a-startup-on')
        Set-StartupMark $keys
        Click-Ui $win $UiPanel.Nav $UiId.NavActivity
        [void](Wait-Maybe { if ((Find-Ui $win $UiPanel.Page $UiId.Startup) -eq [IntPtr]::Zero) { $true } } 5)
        Click-Ui $win $UiPanel.Nav $UiId.NavSettings
        $said = Wait-Maybe { $t = Read-Ui $win $UiPanel.Page $UiId.StartupText; if ($t -match 'turned off in Windows' -and -not (Get-Checked $win $UiPanel.Page $UiId.Startup)) { $t } } 8
        Check 'switched off in Task Manager, Settings shows the switch off, says so, and how to start it again' ($said -match 'Turn it on here to start it again') (Read-Ui $win $UiPanel.Page $UiId.StartupText)
        Show-PageControl $win $UiId.StartupText
        $pic = Save-Shot $win '07b-off-in-windows'
        Test-Painted $pic $win 'Start with Windows switched off in Windows' @(@($UiPanel.Page, $UiId.Startup), @($UiPanel.Page, $UiId.StartupText))
        Click-Ui $win $UiPanel.Page $UiId.Startup
        $back = Wait-Maybe { if ($null -eq (Read-StartupMark $keys) -and (Get-Checked $win $UiPanel.Page $UiId.Startup)) { $true } } 8
        Check 'turning it on there deletes Windows'' mark and keeps the entry' ($back -and (Read-StartupEntry $keys) -eq $uiEntry) "mark: $(Read-StartupMark $keys)"
        Click-Ui $win $UiPanel.Page $UiId.Startup
        $off = Wait-Maybe { if ($null -eq (Read-StartupEntry $keys) -and -not (Get-Checked $win $UiPanel.Page $UiId.Startup)) { $true } } 8
        Check 'turning it off deletes the entry' ($null -ne $off) "entry: $(Read-StartupEntry $keys)"

        Open-Repo $win 0
        Choose-Ui $win $UiPanel.Page $UiId.Every 'Default (6 hours)'
        $cfg = Wait-Maybe { $x = Get-Config $c; if ($x -and -not $x.sources[0].interval) { $x } } 8
        $shown = Wait-Maybe { $t = Read-Ui $win $UiPanel.Page $UiId.Every; if ($t -match '^Sync every\r?\nDefault \(6 hours\)$') { $t } } 5
        Check 'choosing "Default (6 hours)" makes the repository follow the default' ($null -ne $cfg -and $null -ne $shown) (Read-Ui $win $UiPanel.Page $UiId.Every)

        # ---- Keep in sync
        $checks = Get-MarkCount $c.Report 'job-check'
        Click-Ui $win $UiPanel.Page $UiId.Enabled
        $paused = Wait-Maybe { $n = @(Read-Nav $win); if ($n.Count -ge 1 -and $n[0].Sub -eq 'Disabled') { $true } } 8
        $cfg = Get-Config $c
        Check 'turning Keep in sync off is saved, and the list says Disabled' ($paused -and $cfg.sources[0].enabled -eq $false) (Show-Nav $win)
        $hero = Read-Hero $win
        Check 'the top of the window says every repository is paused, and Sync now is greyed out' ($hero.Title -eq 'Every repository is paused' -and -not [TssLive]::IsWindowEnabled((Get-Ui $win $UiPanel.Hero $UiId.Sync))) "$($hero.Title) / $($hero.Sub)"
        [void](Save-Shot $win '07-paused')
        Click-Ui $win $UiPanel.Page $UiId.Enabled
        $again = Wait-Maybe { if ((Get-MarkCount $c.Report 'job-check') -gt $checks) { $true } } 30
        Check 'turning it on again checks the repository at once' ($again -and (Get-Checked $win $UiPanel.Page $UiId.Enabled))
        [void](Wait-Maybe { $n = @(Read-Nav $win); if ($n.Count -ge 1 -and $n[0].Sub -eq 'Up to date') { $true } } 20)
        Wait-Settled $c

        # ---- What to sync: a type turned off keeps its items as they are and shows them as "Sync off"
        $before = Get-DiskFiles $c.Skills
        Choose-Ui $win $UiPanel.Page $UiId.SourceType 'Off'
        $cfg = Wait-Maybe { $x = Get-Config $c; if ($x -and $x.sources[0].types -and $x.sources[0].types.skills -eq $false) { $x } } 8
        $offRows = Wait-Maybe { $r = @(Read-Skills $win); if ($r.Count -eq 3 -and @($r | Where-Object { $_.Tag -ne 'Sync off' }).Count -eq 0) { $r } } 15
        $nav = @(Read-Nav $win)
        Check 'turning Skills off for the source is saved, its row says "Skills: Sync off", and the list keeps the source' (
            $null -ne $cfg -and $nav.Count -eq 1 -and $nav[0].Kinds -eq 'Skills: Sync off' -and
            ((Read-Ui $win $UiPanel.Page $UiId.SourceType) -replace "`r?`n", ' / ') -eq 'Sync skills / Off'
        ) (Show-Nav $win)
        Check 'and the switch in the Skills header says Off and is off, the same as the list' (
            (Read-Ui $win $UiPanel.Page $UiId.KindSwitch) -ceq 'Sync skills: Off' -and -not (Get-Checked $win $UiPanel.Page $UiId.KindSwitch)
        ) (Read-Ui $win $UiPanel.Page $UiId.KindSwitch)
        Check 'its three skills show "Sync off", say they are kept as they are, offer no repair, and are untouched on disk' (
            $null -ne $offRows -and @($offRows | Where-Object { $_.Detail -ne 'Sync off: Skills are not synced from this source, so it is kept as it is.' -or $_.Buttons.Count }).Count -eq 0 -and
            ((Get-DiskFiles $c.Skills) | ConvertTo-Json -Compress) -eq ($before | ConvertTo-Json -Compress)
        ) ((@(Read-Skills $win) | ForEach-Object { "$($_.Name) / $($_.Tag) / $($_.Detail)" }) -join ' ;; ')
        Show-PageControl $win $UiId.Skill
        $pic = Save-Shot $win '07c-skills-sync-off'
        Test-Painted $pic $win 'a type turned off' @(@($UiPanel.Nav, $UiId.NavRepo), @($UiPanel.Page, $UiId.SourceType), @($UiPanel.Page, $UiId.Skill))
        Test-Layout $win 'a type turned off'
        Test-TabOrder $win 'a type turned off'
        # A lane turned back on shows its last check's "Up to date" while its new check runs, and settings cannot be
        # changed until that check ends; it is slow when the anonymous limit is used up and it falls back to the token.
        $checks = Get-MarkCount $c.Report 'job-check'
        Choose-Ui $win $UiPanel.Page $UiId.SourceType 'Default (On)'
        $cfg = Wait-Maybe { $x = Get-Config $c; if ($x -and -not ($x.sources[0].types -and $x.sources[0].types.PSObject.Properties['skills'])) { $x } } 8
        $back = Wait-Maybe { $n = @(Read-Nav $win); if ($n.Count -eq 1 -and $n[0].Kinds -eq 'Skills 3' -and $n[0].Sub -eq 'Up to date' -and (Get-MarkCount $c.Report 'job-check') -gt $checks) { $true } } 30
        Check 'choosing "Default (On)" again follows Settings, and the skills are up to date again' ($null -ne $cfg -and $null -ne $back) (Show-Nav $win)
        Check 'and the switch in the Skills header says On and is on again' (
            (Read-Ui $win $UiPanel.Page $UiId.KindSwitch) -ceq 'Sync skills: On' -and (Get-Checked $win $UiPanel.Page $UiId.KindSwitch)
        ) (Read-Ui $win $UiPanel.Page $UiId.KindSwitch)

        # ---- the switch in a type's header makes the same change as the type's choice in What to sync
        Click-Ui $win $UiPanel.Page $UiId.KindSwitch
        $cfg = Wait-Maybe { $x = Get-Config $c; if ($x -and $x.sources[0].types -and $x.sources[0].types.skills -eq $false) { $x } } 8
        $both = Wait-Maybe {
            if (((Read-Ui $win $UiPanel.Page $UiId.SourceType) -replace "`r?`n", ' / ') -eq 'Sync skills / Off' -and
                (Read-Ui $win $UiPanel.Page $UiId.KindSwitch) -ceq 'Sync skills: Off' -and -not (Get-Checked $win $UiPanel.Page $UiId.KindSwitch)) { $true }
        } 10
        Check 'turning the Skills header switch off is saved for the source, and the list in What to sync follows it' (
            $null -ne $cfg -and $null -ne $both
        ) ((Read-Ui $win $UiPanel.Page $UiId.SourceType) + ' / ' + (Read-Ui $win $UiPanel.Page $UiId.KindSwitch))
        $checks = Get-MarkCount $c.Report 'job-check'
        Click-Ui $win $UiPanel.Page $UiId.KindSwitch
        $cfg = Wait-Maybe { $x = Get-Config $c; if ($x -and $x.sources[0].types -and $x.sources[0].types.skills -eq $true) { $x } } 8
        $back = Wait-Maybe { $n = @(Read-Nav $win); if ($n.Count -eq 1 -and $n[0].Kinds -eq 'Skills 3' -and $n[0].Sub -eq 'Up to date' -and (Get-MarkCount $c.Report 'job-check') -gt $checks) { $true } } 30
        $both = Wait-Maybe {
            if (((Read-Ui $win $UiPanel.Page $UiId.SourceType) -replace "`r?`n", ' / ') -eq 'Sync skills / On' -and
                (Read-Ui $win $UiPanel.Page $UiId.KindSwitch) -ceq 'Sync skills: On' -and (Get-Checked $win $UiPanel.Page $UiId.KindSwitch)) { $true }
        } 10
        Check 'turning it on again is saved as On, the list and the switch both say On, and the skills are up to date again' (
            $null -ne $cfg -and $null -ne $back -and $null -ne $both
        ) (Show-Nav $win)
        Choose-Ui $win $UiPanel.Page $UiId.SourceType 'Default (On)'
        $cfg = Wait-Maybe { $x = Get-Config $c; if ($x -and -not ($x.sources[0].types -and $x.sources[0].types.PSObject.Properties['skills'])) { $x } } 8
        Check 'choosing "Default (On)" again removes the choice the switch saved' ($null -ne $cfg) (Read-Ui $win $UiPanel.Page $UiId.SourceType)
        Wait-Settled $c

        # ---- repository-specific items and folder rules of one source
        Choose-Ui $win $UiPanel.Page $UiId.RepoItems 'Include'
        $cfg = Wait-Maybe { $x = Get-Config $c; if ($x -and $x.sources[0].include_repo_items -eq $true) { $x } } 8
        $shown = Wait-Maybe { $t = Read-Ui $win $UiPanel.Page $UiId.RepoItems; if ($t -match '\nInclude$') { $t } } 5
        Check 'choosing Include for repository-specific items is saved for that source' ($null -ne $cfg -and $null -ne $shown) (Read-Ui $win $UiPanel.Page $UiId.RepoItems)
        Click-Ui $win $UiPanel.Page $UiId.SectionWhat
        $whatCollapsed = Wait-Maybe {
            $t = Read-Ui $win $UiPanel.Page $UiId.SectionWhat
            if ($t -match '^What to sync, collapsed\.') { $t }
        } 5
        $whatControlsHidden = $null -eq (Read-Ui $win $UiPanel.Page $UiId.SourceType) -and
            $null -eq (Read-Ui $win $UiPanel.Page $UiId.RepoItems) -and $null -eq (Read-Ui $win $UiPanel.Page $UiId.FolderRules)
        Check 'collapsing What to sync hides its settings controls' ($null -ne $whatCollapsed -and $whatControlsHidden) $whatCollapsed
        Click-Ui $win $UiPanel.Page $UiId.SectionWhat
        $whatExpanded = Wait-Maybe {
            $t = Read-Ui $win $UiPanel.Page $UiId.SectionWhat
            if ($t -match '^What to sync, expanded\.' -and
                (Read-Ui $win $UiPanel.Page $UiId.SourceType) -and
                (Read-Ui $win $UiPanel.Page $UiId.RepoItems) -and
                (Read-Ui $win $UiPanel.Page $UiId.FolderRules)) { $t }
        } 5
        Check 'reopening What to sync restores its controls and the Include choice' (
            $null -ne $whatExpanded -and (Read-Ui $win $UiPanel.Page $UiId.RepoItems) -match '\nInclude$'
        ) (Read-Ui $win $UiPanel.Page $UiId.RepoItems)
        $skillRow = Read-Ui $win $UiPanel.Page $UiId.Skill
        Click-Ui $win $UiPanel.Page $UiId.SectionKind
        $skillsCollapsed = Wait-Maybe {
            $t = Read-Ui $win $UiPanel.Page $UiId.SectionKind
            if ($t -match '^Skills \(\d+\), collapsed\.' -and $null -eq (Read-Ui $win $UiPanel.Page $UiId.Skill)) { $t }
        } 5
        Check 'collapsing Skills hides its item row' ($null -ne $skillsCollapsed -and $null -ne $skillRow) $skillsCollapsed
        Click-Ui $win $UiPanel.Page $UiId.SectionKind
        $skillsExpanded = Wait-Maybe {
            $t = Read-Ui $win $UiPanel.Page $UiId.SectionKind
            if ($t -match '^Skills \(\d+\), expanded\.' -and (Read-Ui $win $UiPanel.Page $UiId.Skill) -match '^alpha\r?\n') {
                Read-Ui $win $UiPanel.Page $UiId.Skill
            }
        } 5
        Check 'reopening Skills restores its item row' ($null -ne $skillsExpanded) $skillsExpanded
        Choose-Ui $win $UiPanel.Page $UiId.RepoItems 'Default (skip)'
        $cfg = Wait-Maybe { $x = Get-Config $c; if ($x -and -not $x.sources[0].PSObject.Properties['include_repo_items']) { $x } } 8
        Check 'choosing "Default (skip)" removes the source''s own choice' ($null -ne $cfg) (Read-Ui $win $UiPanel.Page $UiId.RepoItems)
        $answerFolders = {
            param([string]$Heading, [string]$Names)
            $d = Wait-Maybe { $q = Find-Ask $tray; if ($q -ne [IntPtr]::Zero -and (Read-Ui $q $AskPanel $AskId.Heading) -eq $Heading) { $q } } 8
            if ($null -eq $d) { return $false }
            Set-UiText (Get-Ui $d $AskPanel $AskId.Edit) $Names
            Start-Sleep -Milliseconds 200
            Click-Ui $d $AskPanel $AskId.Ok
            if ($null -ne (Wait-Maybe { if ((Find-Ask $tray) -ne $d) { $true } } 5)) { return $true }
            # Refused: close it so the rest of the scenario can go on.
            Note "the question '$Heading' refused '$Names': $(Read-Ui $d $AskPanel $AskId.Hint)"
            [void][TssLive]::PostMessageW($d, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero) # WM_CLOSE
            [void](Wait-Maybe { if ((Find-Ask $tray) -ne $d) { $true } } 5)
            $false
        }
        Click-Ui $win $UiPanel.Page $UiId.FolderRules
        $asked = (& $answerFolders 'Also skip these folders' 'drafts') -and (& $answerFolders 'Never skip these folders' 'tests')
        $cfg = Wait-Maybe { $x = Get-Config $c; if ($x -and (@($x.sources[0].ignore_add) -join ',') -eq 'drafts' -and (@($x.sources[0].ignore_allow) -join ',') -eq 'tests') { $x } } 8
        $rulesText = Wait-Maybe { $t = Read-Ui $win $UiPanel.Page $UiId.FolderRulesText; if ($t -eq 'Also skips: drafts. Never skips: tests.') { $t } } 5
        Check 'Folder rules asks for folders to also skip, then folders never to skip, saves both and says so' ($asked -and $null -ne $cfg -and $null -ne $rulesText) (Read-Ui $win $UiPanel.Page $UiId.FolderRulesText)
        [void](Save-Shot $win '07d-folder-rules')
        Click-Ui $win $UiPanel.Page $UiId.FolderRules
        $asked = (& $answerFolders 'Also skip these folders' '') -and (& $answerFolders 'Never skip these folders' '')
        $cfg = Wait-Maybe { $x = Get-Config $c; if ($x -and -not $x.sources[0].PSObject.Properties['ignore_add'] -and -not $x.sources[0].PSObject.Properties['ignore_allow']) { $x } } 8
        $rulesText = Wait-Maybe { $t = Read-Ui $win $UiPanel.Page $UiId.FolderRulesText; if ($t -eq 'Skips the ignored folders set in Settings.') { $t } } 5
        Check 'emptying both lists removes the folder rules' ($asked -and $null -ne $cfg -and $null -ne $rulesText) (Read-Ui $win $UiPanel.Page $UiId.FolderRulesText)
        [void](Wait-Maybe { $n = @(Read-Nav $win); if ($n.Count -ge 1 -and $n[0].Sub -eq 'Up to date') { $true } } 20)
        Wait-Settled $c

        # ---- the Sources settings every source follows
        Click-Ui $win $UiPanel.Nav $UiId.NavSettings
        [void](Wait-Live { (Find-Ui $win $UiPanel.Page $UiId.GlobalType) -ne [IntPtr]::Zero } 'the Sources switches in Settings' 10)
        Click-Ui $win $UiPanel.Page $UiId.GlobalType
        $cfg = Wait-Maybe { $x = Get-Config $c; if ($x -and $x.global -and $x.global.types -and $x.global.types.skills -eq $false) { $x } } 8
        $nav = Wait-Maybe { $n = @(Read-Nav $win); if ($n.Count -eq 1 -and $n[0].Kinds -eq 'Skills: Sync off') { $n[0] } } 15
        Check 'turning "Sync skills by default" off is saved, and the source that follows it stops syncing its skills' ($null -ne $cfg -and $null -ne $nav -and -not (Get-Checked $win $UiPanel.Page $UiId.GlobalType)) (Show-Nav $win)
        $checks = Get-MarkCount $c.Report 'job-check'
        Click-Ui $win $UiPanel.Page $UiId.GlobalType
        $cfg = Wait-Maybe { $x = Get-Config $c; if ($x -and -not ($x.global -and $x.global.types -and $x.global.types.PSObject.Properties['skills'])) { $x } } 8
        $back = Wait-Maybe { $n = @(Read-Nav $win); if ($n.Count -eq 1 -and $n[0].Kinds -eq 'Skills 3' -and $n[0].Sub -eq 'Up to date' -and (Get-MarkCount $c.Report 'job-check') -gt $checks) { $true } } 30
        Check 'turning it on again is saved, and the skills are up to date again' ($null -ne $cfg -and $null -ne $back -and (Get-Checked $win $UiPanel.Page $UiId.GlobalType)) (Show-Nav $win)
        Click-Ui $win $UiPanel.Page $UiId.GlobalRepoItems
        $cfg = Wait-Maybe { $x = Get-Config $c; if ($x -and $x.global -and $x.global.include_repo_items -eq $true) { $x } } 8
        $switched = Wait-Maybe { if (Get-Checked $win $UiPanel.Page $UiId.GlobalRepoItems) { $true } } 5
        Check 'the repo-specific switch is saved for every source' ($null -ne $cfg -and $null -ne $switched)
        Click-Ui $win $UiPanel.Page $UiId.GlobalRepoItems
        $cfg = Wait-Maybe { $x = Get-Config $c; if ($x -and -not ($x.global -and $x.global.include_repo_items)) { $x } } 8
        $switched = Wait-Maybe { if (-not (Get-Checked $win $UiPanel.Page $UiId.GlobalRepoItems)) { $true } } 5
        Check 'switching it off again is saved' ($null -ne $cfg -and $null -ne $switched)
        $defaultIgnored = Read-Ui $win $UiPanel.Page $UiId.IgnoredText
        Click-Ui $win $UiPanel.Page $UiId.IgnoredEdit
        $asked = & $answerFolders 'Ignored folders' 'drafts, sample'
        $cfg = Wait-Maybe { $x = Get-Config $c; if ($x -and $x.global -and (@($x.global.ignore_folders) -join ',') -eq 'drafts,sample') { $x } } 8
        $ignored = Wait-Maybe { $t = Read-Ui $win $UiPanel.Page $UiId.IgnoredText; if ($t -eq 'Folders with these names are skipped in every source: drafts, sample.') { $t } } 5
        Check 'editing the ignored folders saves the list and shows it' ($asked -and $null -ne $cfg -and $null -ne $ignored) (Read-Ui $win $UiPanel.Page $UiId.IgnoredText)
        Click-Ui $win $UiPanel.Page $UiId.IgnoredEdit
        $asked = & $answerFolders 'Ignored folders' ''
        $cfg = Wait-Maybe { $x = Get-Config $c; if ($x -and $x.global -and $x.global.PSObject.Properties['ignore_folders'] -and @($x.global.ignore_folders).Count -eq 0) { $x } } 8
        $ignored = Wait-Maybe { $t = Read-Ui $win $UiPanel.Page $UiId.IgnoredText; if ($t -eq 'No folder is skipped. Every folder in a source is searched.') { $t } } 5
        Check 'emptying it is saved as no ignored folder at all, and says so' ($asked -and $null -ne $cfg -and $null -ne $ignored) (Read-Ui $win $UiPanel.Page $UiId.IgnoredText)
        Click-Ui $win $UiPanel.Page $UiId.IgnoredEdit
        $asked = & $answerFolders 'Ignored folders' 'sample, example, samples, examples, test, tests'
        $ignored = Wait-Maybe { $t = Read-Ui $win $UiPanel.Page $UiId.IgnoredText; if ($t -eq $defaultIgnored) { $t } } 5
        $cfg = Wait-Maybe { $x = Get-Config $c; if ($x -and -not ($x.global -and $x.global.PSObject.Properties['ignore_folders'])) { $x } } 8
        Check 'typing the default list back shows the defaults again and saves nothing of its own' ($asked -and $null -ne $ignored -and $null -ne $cfg) (Read-Ui $win $UiPanel.Page $UiId.IgnoredText)
        Open-Repo $win 0
        [void](Wait-Maybe { $n = @(Read-Nav $win); if ($n.Count -ge 1 -and $n[0].Sub -eq 'Up to date') { $true } } 20)
        Wait-Settled $c

        # ---- a local edit appears by itself, with what can be done about it
        [IO.File]::AppendAllText((Join-Path $c.Skills 'alpha\SKILL.md'), "`nmy own words`n")
        Remove-Item -LiteralPath (Join-Path $c.Skills 'alpha\scripts\hello.ps1')
        # A file of my own in the skill: it is mine, so it is not an edit and is never shown.
        [IO.File]::WriteAllText((Join-Path $c.Skills 'alpha\my-notes.md'), "my notes`n")
        $edited = Wait-Maybe { $r = @(Read-Skills $win | Where-Object { $_.Name -eq 'alpha' -and $_.Tag -eq 'Edited on this PC' }); if ($r.Count -ge 1) { $r[0] } } 40
        Check 'an edit made to a skill shows as "Edited on this PC" without anyone asking' ($null -ne $edited) ((@(Read-Skills $win) | ForEach-Object { "$($_.Name) / $($_.Tag)" }) -join ' ;; ')
        $nav = Wait-Maybe { $n = @(Read-Nav $win); if ($n.Count -ge 1 -and $n[0].Sub -eq 'Needs attention (1)' -and $n[0].Kinds -eq 'Skills 3 (1 needs attention)') { $n[0] } } 10
        $hero = Read-Hero $win
        Check 'the list says the repository needs you, and the top of the window says a skill does' ($null -ne $nav -and $hero.Title -eq '1 skill needs your attention') ((Show-Nav $win) + " / $($hero.Title)")
        if ($null -eq $edited) { return }
        $texts = @($edited.Buttons | ForEach-Object { $_.Text })
        Check 'its row opens by itself, says what changed (not my own file), and offers Show changes, Use the GitHub version and Keep my version' ($edited.Detail -match '^Edited locally' -and $edited.Detail -notmatch 'my-notes' -and $texts -contains 'Show changes' -and $texts -contains 'Use the GitHub version' -and $texts -contains 'Keep my version') ("$($edited.Detail) / " + ($texts -join ', '))
        $editedRow = Get-Ui $win $UiPanel.Page $edited.Id
        [void][TssLive]::Foreground($win)
        # Enter/Space must reach the row through normal keyboard navigation, not a notification to the panel.
        for ($i = 0; $i -lt 32; $i++) {
            $current = [TssLive]::Focused($win)
            if ($current -eq $editedRow) { break }
            Send-FocusedKeys $win $current '{TAB}'
            [void](Wait-Maybe { [TssLive]::Focused($win) -ne $current } 1 25)
        }
        Send-FocusedKeys $win $editedRow '{ENTER}'
        $folded = Wait-Maybe {
            Read-Skills $win | Where-Object { $_.Name -eq 'alpha' -and -not $_.Buttons.Count -and $_.Facts -and $_.Detail -eq $edited.Detail }
        } 5
        Check 'Enter closes the repair choices but retains the facts and edit explanation' ($null -ne $folded)
        if ($folded) {
            $was = [TssLive]::CursorAt() -split ','
            try {
                $b = [int[]]([TssLive]::Bounds((Get-Ui $win $UiPanel.Page $edited.Id)) -split ',')
                $nameX = $b[0] + [int](48 * [TssLive]::GetDpiForWindow($win) / 96)
                [void][TssLive]::SetCursorPos($nameX, [int](($b[1] + $b[3]) / 2))
                Test-BodyTip $c $folded
            } finally { [void][TssLive]::SetCursorPos([int]$was[0], [int]$was[1]) }
        }
        Send-FocusedKeys $win (Get-Ui $win $UiPanel.Page $edited.Id) ' '
        $reopened = Wait-Maybe { Read-Ui $win $UiPanel.Page ($edited.Id + 2) } 5
        Check 'Space opens the choices again and restores Show changes' ($reopened -eq 'Show changes')
        [void][TssLive]::Repaint((Get-Ui $win $UiPanel.Page ($edited.Id + 2)))
        $pic = Save-Shot $win '08-skill-edited'
        Test-Painted $pic $win 'an edited skill' @(@($UiPanel.Hero, $UiId.HeroTitle), @($UiPanel.Page, $edited.Id), @($UiPanel.Page, ($edited.Id + 2)))
        Test-Layout $win 'an edited skill'
        Test-TabOrder $win 'an edited skill'
        # Repainting the row must not cover the repair choices beneath it.
        [void][TssLive]::Repaint((Get-Ui $win $UiPanel.Page $edited.Id))
        $again = Save-Shot $win '08b-skill-row-repainted'
        Test-Unchanged $pic $again $win 'an edited skill whose row painted again' @($UiPanel.Page, ($edited.Id + 2)) 'the Show changes button'
        # A collapsed type that needs the user says so after its title; opening it again brings back the row as it was.
        # Expand-SourceSections reopens it, so the regex it uses for a collapsed header must accept that warning.
        Click-Ui $win $UiPanel.Page $UiId.SectionKind
        $needsYou = Wait-Maybe {
            $t = Read-Ui $win $UiPanel.Page $UiId.SectionKind
            if ($t -match '^Skills \(\d+\), collapsed\. Needs your attention\.$' -and $null -eq (Read-Ui $win $UiPanel.Page $edited.Id)) { $t }
        } 5
        Check 'collapsing Skills while a skill needs attention says so on its header' ($null -ne $needsYou) (Read-Ui $win $UiPanel.Page $UiId.SectionKind)
        Show-PageControl $win $UiId.SectionKind
        $pic = Save-Shot $win '08c-collapsed-attention'
        Test-Painted $pic $win 'a collapsed Skills header' (,@($UiPanel.Page, $UiId.SectionKind))
        Expand-SourceSections $win
        $skillsBack = Wait-Maybe {
            $t = Read-Ui $win $UiPanel.Page $UiId.SectionKind
            if ($t -match '^Skills \(\d+\), expanded\.$' -and (Read-Ui $win $UiPanel.Page ($edited.Id + 2)) -eq 'Show changes') { $t }
        } 5
        Check 'reopening Skills drops the warning and shows the edited skill with its choices again' ($null -ne $skillsBack) (Read-Ui $win $UiPanel.Page $UiId.SectionKind)

        # ---- Show changes, and back
        # Meanwhile GitHub gives alpha a library of 32 reference files and removes its guide; the edit holds that update.
        $library = @(foreach ($i in 1..32) { @{ Path = ('skills/alpha/references/library/component-{0:00}-guide.md' -f $i); Text = ((1..80 | ForEach-Object { "component $i, line $_" }) -join "`n") + "`n" } })
        [void](Push-Upstream $c.Repo $c.Branch ($library + @(@{ Delete = $true; Path = 'skills/alpha/references/guide.md' })) 'live: alpha gains a library and loses its guide')
        [void](Wait-Live { $up = Get-UpstreamFiles $c.Repo $c.Branch; $up.Contains('skills/alpha/references/library/component-32-guide.md') -and -not $up.Contains('skills/alpha/references/guide.md') } 'GitHub to list the pushed change' 30)
        # This repository was added without a token, so the app sees the change only once GitHub's servers do. It asks
        # for the branch's commit and for its listing separately, and each answer may be up to a minute old on its own.
        $head = ([string](Invoke-Gh @('api', "repos/$($c.Repo)/git/ref/heads/$($c.Branch)", '--jq', '.object.sha'))).Trim().ToLowerInvariant()
        [void](Wait-Live { (Get-PublicCommit $c.Repo $c.Branch) -eq $head -and ($up = Get-PublicFiles $c.Repo $c.Branch 'skills').Contains('alpha/references/library/component-32-guide.md') -and -not $up.Contains('alpha/references/guide.md') } 'the answers without a token to show the pushed change' 150 15000)
        Click-Ui $win $UiPanel.Page ($edited.Id + 2)
        $file = Wait-Maybe { $t = Read-Ui $win $UiPanel.Files $UiId.File; if ($t) { $t } } 15
        $inPlace = [TssLive]::Shown([TssLive]::GetDlgItem($win, $UiPanel.Head)) -and -not [TssLive]::Shown([TssLive]::GetDlgItem($win, $UiPanel.Page)) -and -not [TssLive]::Shown([TssLive]::GetDlgItem($win, $UiPanel.Nav))
        Check 'Show changes shows the differences in place of the pages' $inPlace
        $library1 = Read-Ui $win $UiPanel.Files ($UiId.File + 1)
        $script = Read-Ui $win $UiPanel.Files ($UiId.File + 33)
        $skillFile = Read-Ui $win $UiPanel.Files ($UiId.File + 34)
        $past = Read-Ui $win $UiPanel.Files ($UiId.File + 35)
        # The changes read as what taking GitHub's version would do here: my added line and the guide would go, the
        # library and the deleted script would come. My own file sorts first if it is listed, and it is not.
        Check 'the guide GitHub removed, the 32 files it added, the script deleted here and the edited SKILL.md are listed, from this PC to GitHub; my own file is not' ($file -match '^references/guide\.md\nOnly on this PC$' -and $library1 -match '^references/library/component-01-guide\.md\nOnly on GitHub$' -and $script -match '^scripts/hello\.ps1\nOnly on GitHub$' -and $skillFile -match "^SKILL\.md`nChanged $dot 0 added, 1 removed$" -and $null -eq $past) ((@($file, $library1, $script, $skillFile, $past) -join ' / ') -replace "`n", ' / ')
        $head = Read-Panel $win $UiPanel.Head
        Check 'it names the skill, says nothing changes until a choice is made, and offers the choices' ((Read-Ui $win $UiPanel.Head $UiId.Title) -eq 'alpha' -and $head -match 'Nothing changes until you choose' -and $head -match 'Use the GitHub version' -and $head -match 'Keep my version') $head
        $pic = Save-Shot $win '09-changes'
        Test-Painted $pic $win 'the changes of a skill' @(@($UiPanel.Head, $UiId.Back), @($UiPanel.Head, $UiId.Title), @($UiPanel.Head, $UiId.DiffAction), @($UiPanel.Files, $UiId.File))
        Test-Layout $win 'the changes of a skill'
        Click-Ui $win $UiPanel.Files ($UiId.File + 33)
        Start-Sleep -Milliseconds 400
        $pic = Save-Shot $win '09c-only-on-github'
        Test-Painted $pic $win 'a file only on GitHub' @(@($UiPanel.Head, $UiId.Back), @($UiPanel.Head, $UiId.Title))
        Test-ListSplitter $c $win -Diff
        $diffWidth = Get-Width ([TssLive]::GetDlgItem($win, $UiPanel.Files))
        Check 'Show changes uses the same splitter control' ((Get-Ui $win $splitPanel $splitId) -eq $mainSplitter)
        if ([TssLive]::Shown([TssLive]::GetDlgItem($win, $UiPanel.Head))) {
            Send-Key (Get-Ui $win $UiPanel.Head $UiId.Back) $VK_ESCAPE
        }
        $back = Wait-Maybe { if ([TssLive]::Shown([TssLive]::GetDlgItem($win, $UiPanel.Page)) -and -not [TssLive]::Shown([TssLive]::GetDlgItem($win, $UiPanel.Head))) { $true } } 5
        Check 'Esc goes back to the page of the repository, and nothing changed' ($back -and (Read-Skill $c 'alpha\SKILL.md') -match 'my own words')
        Check 'returning to the main view keeps the list width set in Show changes' ($back -and (Get-Width ([TssLive]::GetDlgItem($win, $UiPanel.Nav))) -eq $diffWidth)

        # ---- More, then Remove source: it asks first
        Click-Ui $win $UiPanel.Page $UiId.More
        $menu = Wait-Menu $tray
        Check 'More opens a menu' ($menu -ne [IntPtr]::Zero)
        if ($menu -ne [IntPtr]::Zero) {
            $items = @([TssLive]::MenuItems($menu))
            Check 'it offers Sync now, Open on GitHub, Open skills folder and Remove source' (($items -join ' | ') -ceq "Sync now | Open on GitHub | Open skills folder | - | Remove source$([char]0x2026)") ($items -join ' | ')
            New-Item -ItemType Directory -Force $Shots | Out-Null
            [void][TssLive]::CaptureScreen($menu, (Join-Path $Shots '10-more-menu.png'), 24)
            Choose-MenuItem $menu ([array]::IndexOf($items, "Remove source$([char]0x2026)"))
            $ask = Wait-Maybe { $d = Find-Ask $tray; if ($d -ne [IntPtr]::Zero) { $d } } 8
            Check 'Remove source asks before it does anything' ($null -ne $ask)
            if ($null -ne $ask) {
                Start-Sleep -Milliseconds 400
                [void](Save-Shot $ask '11-remove-asks')
                Note ('the question: ' + (Read-Panel $ask $AskPanel))
                $one = Read-Ui $ask $AskPanel $AskId.Choice
                $two = Read-Ui $ask $AskPanel ($AskId.Choice + 1)
                Check 'it offers two choices, and the one that keeps the skills installed is chosen to start with' ($one -ceq 'Leave its files installed; they become yours' -and $two -ceq 'Delete its skills too; skills you edited are kept' -and (Get-Checked $ask $AskPanel $AskId.Choice) -and -not (Get-Checked $ask $AskPanel ($AskId.Choice + 1))) "$one / $two"
                Send-Key (Get-Ui $ask $AskPanel $AskId.Cancel) $VK_ESCAPE
                $gone = Wait-Maybe { if ((Find-Ask $tray) -eq [IntPtr]::Zero) { $true } } 5
                Check 'Esc cancels the question; the repository and its skills are still there' ($gone -and @(Read-Nav $win).Count -eq 1 -and (Test-Path -LiteralPath (Join-Path $c.Skills 'alpha\SKILL.md')))
            } else { Send-Key $menu $VK_ESCAPE }
        }

        # ---- failed checks: what the window says about each
        $c.Proxy.SetMode('api', 'close')
        Check 'Sync now is on the saved source page' ((Read-Ui $win $UiPanel.Page $UiId.SyncSource) -ceq 'Sync now')
        Click-Ui $win $UiPanel.Page $UiId.SyncSource
        $nav = Wait-Maybe { $n = @(Read-Nav $win); if ($n.Count -ge 1 -and $n[0].Sub -eq 'No connection') { $n[0] } } 30
        Check 'with the network down, Sync now ends with the source saying "No connection"' ($null -ne $nav) (Show-Nav $win)
        $hero = Read-Hero $win
        Check 'the top of the window says the source can not be read, and why' ($hero.Title -match '^1 source can.t be read$' -and $hero.Sub -match 'connection') "$($hero.Title) / $($hero.Sub)"
        $lead = Read-Ui $win $UiPanel.Page $UiId.InfoLead
        $why = Read-Ui $win $UiPanel.Page $UiId.InfoText
        Check 'its page says it can not be read and why, with Open Settings and Try again' ($lead -match '^Can.t read this repository\.$' -and $why -match 'connection' -and $null -ne (Read-Ui $win $UiPanel.Page $UiId.Retry) -and $null -ne (Read-Ui $win $UiPanel.Page $UiId.OpenSettings)) "$lead $why"
        Check 'the skills are still listed and on disk' (@(Read-Skills $win).Count -eq 3 -and @(Get-SkillNames $c).Count -eq 3)
        # The message is at the top of the page, which earlier steps left scrolled down.
        Show-PageControl $win $UiId.Retry
        $pic = Save-Shot $win '12-no-connection'
        Test-Painted $pic $win 'a failed check' @(@($UiPanel.Hero, $UiId.HeroTitle), @($UiPanel.Page, $UiId.InfoLead), @($UiPanel.Page, $UiId.InfoText), @($UiPanel.Page, $UiId.Retry))
        Test-Layout $win 'a failed check'
        Test-TabOrder $win 'a failed check'
        foreach ($case in @(@('404', 'Not found'), @('redirect', 'Repository moved'))) {
            $before = $c.Proxy.Entries().Length
            $c.Proxy.SetMode('api', $case[0])
            $status = $case[1]
            Click-Ui $win $UiPanel.Page $UiId.Retry
            $nav = Wait-Maybe { $n = @(Read-Nav $win); if ($n.Count -ge 1 -and $n[0].Sub -eq $status) { $n[0] } } 30
            Check "when GitHub answers $($case[0]), Try again ends with the list saying `"$status`"" ($null -ne $nav) (Show-Nav $win)
            if ($case[0] -eq '404') {
                $wizard = Wait-Maybe { $d = Find-TokenWizard $c.Tray; if ($d -ne [IntPtr]::Zero) { $d } } 2
                $authenticated = @($c.Proxy.Entries() | Select-Object -Skip $before | Where-Object { $_ -match '\[404\] -> 404 .*\bauth=yes\b' }).Count -gt 0
                $evidence = if (-not $authenticated) { 'The proxy did not see an authenticated 404.' }
                    elseif ($wizard) { 'The sign-in window opened for an authenticated 404.' }
                    else { 'The proxy saw an authenticated 404 and no sign-in window opened.' }
                Check 'a 404 while a token is in use does not open the sign-in window' ($authenticated -and -not $wizard) $evidence
                if ($wizard) {
                    Click-Ui $wizard $AskPanel $WizardId.CANCEL
                    Wait-WizardClosed $c
                }
            }
            Start-Sleep -Milliseconds 400
            Note ("the page ($status): " + (Read-Ui $win $UiPanel.Page $UiId.InfoLead) + ' ' + ((Read-Ui $win $UiPanel.Page $UiId.InfoText) -replace '\s+', ' '))
        }
        $c.Proxy.SetMode('api', 'pass')
        Click-Ui $win $UiPanel.Page $UiId.Retry
        # Alpha is still edited, so a repository that is well again needs the user for that.
        $healed = Wait-Maybe { $n = @(Read-Nav $win); if ($n.Count -ge 1 -and $n[0].Sub -eq 'Needs attention (1)' -and $n[0].Kinds -eq 'Skills 3 (1 needs attention)') { $n[0] } } 30
        Check 'when GitHub answers again, Try again clears the failure, and the edited skill is what the repository needs you for' ($null -ne $healed -and $null -eq (Read-Ui $win $UiPanel.Page $UiId.InfoLead)) (Show-Nav $win)

        # ---- the tray menu
        $menu = Show-TrayMenu $tray
        Check 'the tray menu opens' ($menu -ne [IntPtr]::Zero)
        if ($menu -ne [IntPtr]::Zero) {
            $items = @([TssLive]::MenuItems($menu))
            Check 'the menu offers Open Tiny Skill Sync (the default), Sync now, and Quit after a separator' (($items -join ' | ') -eq 'Open Tiny Skill Sync (default) | Sync now | - | Quit') ($items -join ' | ')
            New-Item -ItemType Directory -Force $Shots | Out-Null
            [void][TssLive]::CaptureScreen($menu, (Join-Path $Shots '13-tray-menu.png'), 24)
            Hide-TrayMenu $tray
            $closed = Wait-Maybe { if ((Find-LiveWindow $tray.Id $MENU_CLASS -Visible) -eq [IntPtr]::Zero) { $true } } 4
            Check 'the menu goes away when it is dismissed' $closed
        }

        # ---- the window keeps its size and its splitter setting
        $dpi = [int][TssLive]::GetDpiForWindow($win)
        $listDips = [int][math]::Round((Get-Width ([TssLive]::GetDlgItem($win, $UiPanel.Nav))) * 96 / $dpi)
        [void][TssLive]::SetWindowPos($win, [IntPtr]::Zero, 0, 0, [int](860 * $dpi / 96), [int](600 * $dpi / 96), 0x16)
        [void][TssLive]::PostMessageW($win, $WM_EXITSIZEMOVE, [IntPtr]::Zero, [IntPtr]::Zero)
        $client = ([TssLive]::Client($win)) -split ','
        $want = '{0} {1} {2}' -f [math]::Floor([int]$client[0] * 96 / $dpi), [math]::Floor([int]$client[1] * 96 / $dpi), $listDips
        $saved = Wait-Maybe { $t = Read-WindowSizeFile $c; if ($t -eq $want) { $t } } 5
        Check 'the window saves its new size without losing the third value, the list width in DIP' ($null -ne $saved) "window.txt: $(Read-WindowSizeFile $c); wanted $want at $dpi dpi"
        Show-PageControl $win $UiId.More
        $pic = Save-Shot $win '14-smaller'
        Test-Painted $pic $win 'a smaller window' @(@($UiPanel.Hero, $UiId.Sync), @($UiPanel.Nav, $UiId.NavSettings), @($UiPanel.Page, $UiId.More))
        Test-Layout $win 'a smaller window'
        Test-TabOrder $win 'a smaller window'

        # ---- closing, and starting the app a second time
        Send-Key (Get-Ui $win $UiPanel.Nav $UiId.NavAdd) $VK_ESCAPE
        $closed = Wait-Maybe { if ((Find-LiveWindow $tray.Id $WINDOW_CLASS) -eq [IntPtr]::Zero) { $true } } 5
        Check 'Esc closes the window, and the app keeps running' ($closed -and -not $tray.HasExited)
        $second = Start-E2eTray $c @() @{ TSS_BENCH_REPORT = $c.Report }
        $ended = $second.WaitForExit(8000)
        if (-not $ended) { Stop-Process -Id $second.Id -Force }
        $win = Wait-Maybe { $w = Find-LiveWindow $tray.Id $WINDOW_CLASS -Visible; if ($w -ne [IntPtr]::Zero) { $w } } 8
        Check 'starting the app a second time ends the new copy and opens the window of the running one' ($ended -and $null -ne $win) "the second copy ended: $ended"
        if ($null -ne $win) {
            Start-Sleep -Milliseconds 500
            $client = ([TssLive]::Client($win)) -split ','
            $dpi = [int][TssLive]::GetDpiForWindow($win)
            $now = @([math]::Floor([int]$client[0] * 96 / $dpi), [math]::Floor([int]$client[1] * 96 / $dpi))
            $was = @($want -split ' ' | ForEach-Object { [int]$_ })
            Check 'it opens at the size it was given, with the repository still there' ([math]::Abs($now[0] - $was[0]) -le 1 -and [math]::Abs($now[1] - $was[1]) -le 1 -and @(Read-Nav $win).Count -eq 1) ("$($now -join ' ') for $want; " + (Show-Nav $win))

            $reopenedList = Get-Width ([TssLive]::GetDlgItem($win, $UiPanel.Nav))
            Check 'reopening restores the list width from window.txt' ([math]::Abs($reopenedList - $was[2] * $dpi / 96) -le 1) "list $reopenedList px at $dpi dpi; wanted $($was[2]) DIP"

            # ---- bad input in the Add question
            Click-Ui $win $UiPanel.Nav $UiId.NavAdd
            $ask = Wait-Maybe { $d = Find-Ask $tray; if ($d -ne [IntPtr]::Zero) { $d } } 8
            Check 'Add source asks again' ($null -ne $ask)
            if ($null -ne $ask) {
                $edit = Get-Ui $ask $AskPanel $AskId.Edit
                Set-UiText $edit 'not a repo'
                $hint = Wait-Maybe { $t = Read-Ui $ask $AskPanel $AskId.Hint; if ($t -and $t -notlike 'owner/name*') { $t } } 5
                Click-Ui $ask $AskPanel $AskId.Ok
                Start-Sleep -Milliseconds 600
                Check 'an address that is not a repository is refused: the question stays, says why, and keeps what was typed' ($null -ne $hint -and (Find-Ask $tray) -ne [IntPtr]::Zero -and [TssLive]::Text($edit) -eq 'not a repo' -and @(Read-Nav $win).Count -eq 1) $hint
                Set-UiText $edit (Get-Address $c)
                [void](Wait-Maybe { $t = Read-Ui $ask $AskPanel $AskId.Hint; if ($t -match '\(GitHub tells where the branch name ends\)') { $t } } 5)
                Click-Ui $ask $AskPanel $AskId.Ok
                $saved = Get-Config $c
                $expected = if ($saved -and @($saved.sources).Count -eq 1) { "This source is already set up. Its ID is '$($saved.sources[0].id)'." }
                $told = Wait-Maybe { $t = Read-Ui $win $UiPanel.Page $UiId.InfoText; if ($t -and $t -ceq $expected) { $t } } 5
                Check 'the Add source page refuses the duplicate and shows its full ID, not in the header' (
                    $null -ne $told -and (Read-Ui $win $UiPanel.Page $UiId.Title) -eq $c.Repo -and
                    (Read-Hero $win).Sub -notlike '*already set up*' -and (Find-Ask $tray) -eq [IntPtr]::Zero -and
                    @(Read-Nav $win).Count -eq 1 -and $null -eq (Read-Ui $win $UiPanel.Page $UiId.ConfirmSource)
                ) "page: $(Read-Ui $win $UiPanel.Page $UiId.InfoText); header: $((Read-Hero $win).Sub)"
                $pic = Save-Shot $win '15-refused'
                Test-Painted $pic $win 'a duplicate source refusal' @(@($UiPanel.Page, $UiId.InfoText), @($UiPanel.Page, $UiId.EditSource), @($UiPanel.Page, $UiId.CancelSource))
                Test-Layout $win 'a duplicate source refusal'
            }

            # ---- a folder with nothing to sync in it: the preview says so and offers no way to add it
            Click-Ui $win $UiPanel.Nav $UiId.NavAdd
            $ask = Wait-Maybe { $d = Find-Ask $tray; if ($d -ne [IntPtr]::Zero) { $d } } 8
            if ($null -ne $ask) {
                $edit = Get-Ui $ask $AskPanel $AskId.Edit
                Check 'Add source opens again with what was typed' ([TssLive]::Text($edit) -eq (Get-Address $c)) ([TssLive]::Text($edit))
                Set-UiText $edit (Get-Address $c 'skills/alpha/scripts')
                [void](Wait-Maybe { $t = Read-Ui $ask $AskPanel $AskId.Hint; if ($t -match 'alpha/scripts \(GitHub tells where the branch name ends\)') { $t } } 5)
                Click-Ui $ask $AskPanel $AskId.Ok
                $why = Wait-Maybe {
                    $t = Read-SourcePage $win
                    if (($t -match 'skills/alpha/scripts') -and
                        ([regex]::Matches($t, '(?:Skills|Agents|Instructions|Plugins) \(0\), expanded\.')).Count -eq 4 -and
                        $t -like '*No syncable items were found. Change the location or folder rules before adding this source.*') { $t }
                } 40
                Check 'the next preview does not show the duplicate refusal' ((Read-Hero $win).Sub -notlike '*already set up*' -and $why -notlike '*already set up*') ((Read-Hero $win).Sub)
                Note "the preview: $($why -replace '\s+', ' ')"
                $offered = @($UiId.ConfirmSource, $UiId.RetrySource, $UiId.EditSource, $UiId.CancelSource | Where-Object { $null -ne (Read-Ui $win $UiPanel.Page $_) }) -join ','
                $want = "$($UiId.RetrySource),$($UiId.EditSource),$($UiId.CancelSource)"
                Check 'a folder with nothing to sync shows zero counts and offers Retry, Edit and Cancel, not Add' (
                    $null -ne $why -and $offered -eq $want -and
                    (Read-Ui $win $UiPanel.Page $UiId.ConfirmSource) -eq $null -and
                    -not (Get-Checked $win $UiPanel.Page $UiId.Enabled) -and @(Read-Nav $win).Count -eq 1
                ) "buttons $offered"
                $pic = Save-Shot $win '16-nothing-found'
                Test-Painted $pic $win 'a preview with nothing to sync' @(@($UiPanel.Page, $UiId.InfoText), @($UiPanel.Page, $UiId.RetrySource), @($UiPanel.Page, $UiId.EditSource), @($UiPanel.Page, $UiId.CancelSource))
                Test-Layout $win 'a preview with nothing to sync'
                Click-Ui $win $UiPanel.Page $UiId.CancelSource
                $gone = Wait-Maybe { if ($null -eq (Read-Ui $win $UiPanel.Page $UiId.CancelSource)) { $true } } 5
                Check 'Cancel closes the preview and keeps only the first source' ($null -ne $gone -and @(Read-Nav $win).Count -eq 1) (Show-Nav $win)
            } else {
                Check 'Add source opens again with what was typed' $false 'the question did not open'
            }

            # ---- a second source with a long folder name, in a narrow and a wide window
            Click-Ui $win $UiPanel.Nav $UiId.NavAdd
            $ask = Wait-Maybe { $d = Find-Ask $tray; if ($d -ne [IntPtr]::Zero) { $d } } 8
            if ($null -ne $ask) {
                Set-UiText (Get-Ui $ask $AskPanel $AskId.Edit) (Get-Address $c $longFolder)
                $combo = Get-Ui $ask $AskPanel $AskId.Combo
                Click-RowAt $combo ([int]((Get-Width $combo) / 2))
                $menu = Wait-Menu $tray
                if ($menu -eq [IntPtr]::Zero) { throw 'The Add schedule menu did not open.' }
                $index = [array]::IndexOf(@([TssLive]::MenuItems($menu)), '12 hours')
                if ($index -lt 0) { Send-Key $menu $VK_ESCAPE; throw 'The Add schedule menu is missing 12 hours.' }
                Choose-MenuItem $menu $index
                $chosen = Wait-Maybe { [TssLive]::Focused($ask) -eq $combo -and [TssLive]::Text($combo) -cmatch '^Sync every\r?\n12 hours$' } 5
                Check 'the focused schedule keeps its purpose and new value after a native menu choice' ($null -ne $chosen)
                Click-Ui $ask $AskPanel $AskId.Ok
                $offer = Wait-Maybe { if ((Read-Ui $win $UiPanel.Page $UiId.ConfirmSource) -eq 'Add and keep in sync') { $true } } 40
                Check 'the long folder preview offers Add and keep in sync, with Keep in sync initially off' (
                    $null -ne $offer -and -not (Get-Checked $win $UiPanel.Page $UiId.Enabled)
                ) ((Read-SourcePage $win) -replace '\s+', ' ')
                Check 'the preview uses the interval selected in the Add question' ((Read-Ui $win $UiPanel.Page $UiId.Every) -cmatch '^Sync every\r?\n12 hours$')
                if ($null -ne $offer) { Click-Ui $win $UiPanel.Page $UiId.ConfirmSource }
                $two = Wait-Maybe { $n = @(Read-Nav $win); if ($n.Count -eq 2 -and @($n | Where-Object { $_.Folder -eq $longFolder -and $_.Kinds -eq 'Skills 1' -and $_.Sub -eq 'Up to date' }).Count -eq 1) { $n } } 60
                Check 'the list has one row per source, and the long one keeps its whole folder and branch in its accessible name' (
                    $null -ne $two -and @($two | Where-Object { $_.Branch -ne $c.Ref }).Count -eq 0
                ) (Show-Nav $win)
                Check 'the long source''s skill is installed' (Test-Path -LiteralPath (Join-Path $c.Skills "$longSkill\SKILL.md"))
                if ($null -eq $two) { throw 'the long source has no row, so its window sizes can not be looked at' }
                $rowHeights = @(0, 1 | ForEach-Object { $r = [int[]]([TssLive]::Bounds((Get-Ui $win $UiPanel.Nav ($UiId.NavRepo + $_))) -split ','); $r[3] - $r[1] })
                Check 'both rows have one line of type chips, so they are the same height' ($rowHeights[0] -gt 0 -and $rowHeights[0] -eq $rowHeights[1]) ($rowHeights -join ', ')
                Wait-Settled $c
                $dpi = [int][TssLive]::GetDpiForWindow($win)
                foreach ($size in @(@('narrow', 640, 560), @('wide', [math]::Min(1400, [int]($area.Width * 96 / $dpi) - 40), [math]::Min(860, [int]($area.Height * 96 / $dpi) - 40)))) {
                    [void][TssLive]::SetWindowPos($win, [IntPtr]::Zero, 0, 0, [int]($size[1] * $dpi / 96), [int]($size[2] * $dpi / 96), 0x16)
                    [void][TssLive]::PostMessageW($win, $WM_EXITSIZEMOVE, [IntPtr]::Zero, [IntPtr]::Zero)
                    Start-Sleep -Milliseconds 600
                    Open-Repo $win (@($two | Where-Object { $_.Folder -eq $longFolder })[0].Index)
                    Start-Sleep -Milliseconds 400
                    $client = ([TssLive]::Client($win)) -split ','
                    Note ("$($size[0]) window: client $([math]::Floor([int]$client[0] * 96 / $dpi))x$([math]::Floor([int]$client[1] * 96 / $dpi)) DIP, list $([int]((Get-Width ([TssLive]::GetDlgItem($win, $UiPanel.Nav))) * 96 / $dpi)) DIP")
                    $pic = Save-Shot $win "17-long-names-$($size[0])"
                    $parts = @(@($UiPanel.Nav, $UiId.NavRepo), @($UiPanel.Nav, ($UiId.NavRepo + 1)), @($UiPanel.Page, $UiId.Title))
                    if ($size[0] -eq 'wide') { $parts += , @($UiPanel.Page, $UiId.Skill) }
                    Test-Painted $pic $win "a $($size[0]) window with a long folder name" $parts
                    Test-Layout $win "a $($size[0]) window with a long folder name"
                    Test-TabOrder $win "a $($size[0]) window with a long folder name"
                    $comboBox = [int[]]([TssLive]::Bounds((Get-Ui $win $UiPanel.Page $UiId.Every)) -split ',')
                    $switchBox = [int[]]([TssLive]::Bounds((Get-Ui $win $UiPanel.Page $UiId.Enabled)) -split ',')
                    $syncBox = [int[]]([TssLive]::Bounds((Get-Ui $win $UiPanel.Page $UiId.SyncSource)) -split ',')
                    $nextBox = [int[]]([TssLive]::Bounds((Get-Ui $win $UiPanel.Page $UiId.SectionWhat)) -split ',')
                    # The centred 32-DIP control starts 12 DIPs into the card; the following section has a 12-DIP gap.
                    $cardHeight = ($nextBox[1] - $comboBox[1]) * 96 / $dpi
                    if ($size[0] -eq 'wide') {
                        Check 'the wide schedule is a single 56-DIP row, with Sync now at its right end' (
                            $comboBox[1] -eq $switchBox[1] -and $comboBox[2] -le $switchBox[0] -and [math]::Abs($cardHeight - 56) -le 1 -and
                            $syncBox[1] -eq $comboBox[1] -and $syncBox[0] -ge $switchBox[2]
                        ) "$cardHeight DIPs"
                    } else {
                        # Two or three 56-DIP rows with 1-DIP dividers: Sync now is beside the interval in the first row
                        # when that leaves the interval room for its longest choice, else it has a row of its own.
                        $rows = [math]::Round(($cardHeight + 1) / 57)
                        $syncRow = [math]::Round(($syncBox[1] - $comboBox[1]) * 96 / $dpi / 57)
                        Check 'the narrow schedule stacks its rows with dividers, and Sync now is at the right of the first or the last one' (
                            [math]::Abs(($switchBox[1] - $comboBox[1]) * 96 / $dpi - 57) -le 1 -and
                            ($rows -eq 2 -or $rows -eq 3) -and [math]::Abs($cardHeight - (57 * $rows - 1)) -le 1 -and
                            (($rows -eq 2 -and $syncRow -eq 0) -or ($rows -eq 3 -and $syncRow -eq 2)) -and
                            [math]::Abs($syncBox[2] - $switchBox[2]) -le 2
                        ) "$cardHeight DIPs, Sync now in row $($syncRow + 1)"
                    }
                    if ($size[0] -eq 'narrow') {
                        # The skill is below the fold of a narrow window; scroll it into view and look again.
                        Show-PageControl $win $UiId.Skill
                        $pic = Save-Shot $win '17-long-names-narrow-items'
                        Test-Painted $pic $win 'a narrow window scrolled to the long skill' @(@($UiPanel.Nav, ($UiId.NavRepo + 1)), @($UiPanel.Page, $UiId.Skill))
                        Test-Layout $win 'a narrow window scrolled to the long skill'
                    }
                }
                Show-PageControl $win $UiId.SyncSource
                Test-StripTip $c $win
                $other = @($two | Where-Object { $_.Folder -eq 'skills' })[0]
                $c.Proxy.SetMode('api', 'close')
                try {
                    Show-PageControl $win $UiId.SyncSource
                    $button = Get-Ui $win $UiPanel.Page $UiId.SyncSource
                    Click-RowAt $button ([int]((Get-Width $button) / 2))
                    $failed = Wait-Maybe { @(Read-Nav $win | Where-Object { $_.Folder -eq $longFolder -and $_.Sub -eq 'No connection' }).Count -eq 1 } 30
                    $after = @(Read-Nav $win)
                    Check 'clicking Sync now fails only the selected source while offline' (
                        $null -ne $failed -and $after.Count -eq 2 -and $other.Sub -ne 'No connection' -and
                        @($after | Where-Object { $_.Text -ceq $other.Text }).Count -eq 1
                    ) (Show-Nav $win)
                } finally { $c.Proxy.SetMode('api', 'pass') }
            } else {
                Check 'Add source asks for the second source' $false 'the question did not open'
            }
        }

        $box = Find-LiveWindow $tray.Id '#32770'
        Check 'the app showed no error box' ($box -eq [IntPtr]::Zero)
        Send-LiveCommand $tray $CMD_QUIT
        Check 'Quit ends the app' ($tray.WaitForExit(5000))

        # ---- the band at the top, in the light and the dark theme
        # The pictures above follow this PC's theme and accent. Here the hills must be gold on white in light mode
        # and vivid iris on black in dark mode. High contrast uses system colours and draws no hills.
        $highContrast = [System.Windows.Forms.SystemInformation]::HighContrast
        if ($highContrast) { Note 'high contrast is on, so the band has the window colour and its colour is not checked' }
        $gold = 'FFEFD5,FFDCA0,FFC75E,FFB900,E0A203,986D02,5C4001'
        $iris = 'E3D4FE,C2A6EF,A079D8,8764B8,7755A5,513279,321352'
        foreach ($theme in @(@('light', '18', $gold), @('dark', '19', $iris))) {
            $mode = $theme[0]
            Stop-LiveTray $tray
            $started = Get-MarkCount $c.Report 'job-startup'
            $tray = Start-Tray $c @{ TSS_THEME = $mode; TSS_ACCENT = $theme[2] }
            $up = Wait-Maybe { (Get-MarkCount $c.Report 'job-startup') -gt $started } 30
            Check "the $mode theme: the app starts" ($null -ne $up) "job-startup marks: $(Get-MarkCount $c.Report 'job-startup'), $started before"
            $win = Open-Window $tray
            [void][TssLive]::SetWindowPos($win, [IntPtr](-1), 0, 0, 0, 0, 0x13)
            $first = @(Read-Nav $win | Where-Object { $_.Folder -eq 'skills' })
            Open-Repo $win $(if ($first.Count) { $first[0].Index } else { 0 })
            Wait-Settled $c
            $again = Wait-Maybe { @(Read-Nav $win | Where-Object { $_.Folder -eq 'skills' -and $_.Sub -eq 'Needs attention (1)' }).Count -eq 1 } 20
            Check "the $mode theme: the edited skill needs attention again" ($null -ne $again) (Show-Nav $win)
            $pic = Save-Shot $win "$($theme[1])-band-$mode"
            Test-Painted $pic $win "the $mode theme" @(@($UiPanel.Hero, $UiId.HeroTitle), @($UiPanel.Hero, $UiId.Sync))
            Test-Layout $win "the $mode theme"
            Test-Band $pic $win "the $mode theme" @($UiPanel.Hero, $UiId.HeroTitle) $mode $highContrast

            # Show changes heads its view with the same band, as tall as the hero panel.
            $show = Wait-Maybe { @(@(Read-Skills $win | Where-Object { $_.Name -eq 'alpha' }) | ForEach-Object { $_.Buttons } | Where-Object { $_.Text -eq 'Show changes' })[0] } 10
            Check "the $mode theme: the edited skill still offers Show changes" ($null -ne $show)
            if ($null -eq $show) { continue }
            Click-Ui $win $UiPanel.Page $show.Id
            $file = Wait-Maybe { $t = Read-Ui $win $UiPanel.Files $UiId.File; if ($t) { $t } } 15
            $inDiff = $null -ne $file -and [TssLive]::Shown([TssLive]::GetDlgItem($win, $UiPanel.Head))
            Check "the $mode theme: Show changes opens" $inDiff
            if (-not $inDiff) { continue }
            $pic = Save-Shot $win "$($theme[1])b-band-$mode-changes"
            Test-Painted $pic $win "Show changes in the $mode theme" @(@($UiPanel.Head, $UiId.Back), @($UiPanel.Head, $UiId.Title), @($UiPanel.Head, $UiId.DiffAction), @($UiPanel.Files, $UiId.File))
            Test-Layout $win "Show changes in the $mode theme"
            Test-Band $pic $win "Show changes in the $mode theme" @($UiPanel.Head, $UiId.Title) $mode $highContrast

            # The narrowest window the app allows, where the line under the title has the least room. Restore its saved
            # size afterwards so the next theme opens as wide as this one did.
            $dpi = [int][TssLive]::GetDpiForWindow($win)
            if ($dpi -le 0) { Check "the $mode theme: the narrow window can be measured" $false "DPI is $dpi"; continue }
            $wide = [int[]](([TssLive]::Bounds($win)) -split ',')
            $framePx = $wide[2] - $wide[0] - [int](([TssLive]::Client($win) -split ',')[0])
            $targetClientPx = [int](640 * $dpi / 96)
            [void][TssLive]::SetWindowPos($win, [IntPtr]::Zero, 0, 0, $targetClientPx + $framePx, $wide[3] - $wide[1], 0x16)
            [void][TssLive]::PostMessageW($win, $WM_EXITSIZEMOVE, [IntPtr]::Zero, [IntPtr]::Zero)
            Start-Sleep -Milliseconds 600
            $narrow = "a narrow Show changes in the $mode theme"
            $clientPx = [int](([TssLive]::Client($win) -split ',')[0])
            Check "${narrow}: the client is 640 DIPs wide" ([math]::Abs($clientPx - $targetClientPx) -le 1) "client $clientPx px, expected $targetClientPx px at $dpi DPI"
            $pic = Save-Shot $win "$($theme[1])c-band-$mode-changes-narrow"
            Test-Painted $pic $win $narrow @(@($UiPanel.Head, $UiId.Back), @($UiPanel.Head, $UiId.Title), @($UiPanel.Head, $UiId.Sub))
            Test-Layout $win $narrow
            Test-Band $pic $win $narrow @($UiPanel.Head, $UiId.Title) $mode $highContrast
            if ($mode -eq 'dark') {
                Check "${narrow}: the title repaints on its own" ([TssLive]::Repaint((Get-Ui $win $UiPanel.Head $UiId.Title)))
                $repainted = Save-Shot $win '19d-band-dark-changes-narrow-repainted'
                Test-Unchanged $pic $repainted $win $narrow @($UiPanel.Head, $UiId.Title) 'the repainted title'
            }
            [void][TssLive]::SetWindowPos($win, [IntPtr]::Zero, 0, 0, $wide[2] - $wide[0], $wide[3] - $wide[1], 0x16)
            [void][TssLive]::PostMessageW($win, $WM_EXITSIZEMOVE, [IntPtr]::Zero, [IntPtr]::Zero)
            $restored = Wait-Maybe {
                $now = [int]((([TssLive]::Client($win)) -split ',')[0])
                $saved = (Read-WindowSizeFile $c) -split ' '
                if ([TssLive]::Bounds($win) -eq ($wide -join ',') -and [math]::Abs([int]$saved[0] - [math]::Floor($now * 96 / $dpi)) -le 1) { $true }
            } 5
            Check "the $mode theme: the window goes back to its size after the narrow picture, and saves it" ($null -ne $restored) "window $([TssLive]::Bounds($win)), was $($wide -join ','); window.txt: $(Read-WindowSizeFile $c)"
        }
        Stop-LiveTray $tray
    } finally {
        if (-not $Keep) { try { Remove-StartupKeys $keys } catch { Note "could not delete $($keys.Root): $_" } }
        Close-Env $c
    }
}

# ---------------------------------------------------------------- signin

# Start with Windows. A copy started with TSS_HOME keeps its entry in keys of its own under $TestKeyRoot, never in
# Windows' keys, and the scenario starts the app from that entry the way Windows does when the user signs in: the
# command line exactly as written, from System32. Windows' own keys are read before and after, to prove they were not
# touched. Copies in deep folders show how a path too long for Windows to start is named by its short (8.3) form.
function Test-Signin {
    $c = New-Env 'signin' -NoBranch
    $keys = Get-StartupKeys $c.Home
    $running = New-Object System.Collections.Generic.List[object]
    try {
        $real = Get-RealStartup
        $mainTray = [TssLive]::LongPath((Join-Path $c.Root 'bin\tiny-skill-sync.exe'))
        $entry = "`"$mainTray`" --background"
        $quiet = Get-EnvOf $c @{ TSS_HOME = $c.Home; TSS_SKILLS_DIR = $c.Skills; TSS_AGENTS_DIR = (Join-Path $c.Root 'agents'); TSS_INSTRUCTIONS_DIR = (Join-Path $c.Root 'instructions'); TSS_BENCH_REPORT = $null }
        $plain = 'Starts in the tray when you sign in to Windows, without opening its window.'
        $other = { param([string]$Path) "Windows starts another copy when you sign in: $Path. Run 'tss startup on' to start this copy instead." }
        # What tss startup printed: exit 0, the state in a few words, then the note.
        $says = {
            param($r, [string]$Summary, [string]$Said)
            $lines = @($r.Text -split "`r?`n" | Where-Object { $_.Trim() })
            $r.Code -eq 0 -and $lines.Count -eq 2 -and $lines[0] -eq "Start with Windows: $Summary" -and $lines[1] -eq $Said
        }
        $inTray = { param([Diagnostics.Process]$P) Wait-Maybe { if ((Find-LiveWindow $P.Id $TRAY_CLASS) -ne [IntPtr]::Zero) { $true } } 10 }

        # ---- the entry, through tss startup
        $r = Tss $c @('startup')
        Check 'at first tss startup says off, and what turning it on does; looking writes nothing' ((& $says $r 'off' $plain) -and -not (Test-Path -LiteralPath "HKCU:\$($keys.Root)")) ''
        $r = Tss $c @('startup', 'on')
        $now = Read-StartupEntry $keys
        Check 'tss startup on: on, and the entry starts this copy''s tray app with --background' ((& $says $r 'on' $plain) -and $now -eq $entry -and $null -eq (Read-StartupMark $keys)) $now
        Set-StartupMark $keys
        $r = Tss $c @('startup')
        Check 'switched off in Task Manager: tss startup says off, and how to start it again' (& $says $r 'off' "It is turned off in Windows' startup apps (Task Manager or Settings). Run 'tss startup on' to start it again.") ''
        $r = Tss $c @('startup', 'on')
        Check 'tss startup on then deletes Windows'' mark and keeps the entry' ((& $says $r 'on' $plain) -and $null -eq (Read-StartupMark $keys) -and (Read-StartupEntry $keys) -eq $entry) "mark: $(Read-StartupMark $keys)"

        # ---- started from the entry with nothing set up yet: the tray only
        $p = Get-EntryProcess (Start-Entry $entry $quiet)
        $running.Add($p)
        $tray = & $inTray $p
        Start-Sleep -Seconds 3
        Check 'started from the entry with nothing set up, the app is in the tray and opens no window' ($tray -and -not $p.HasExited -and (Find-LiveWindow $p.Id $WINDOW_CLASS -Visible) -eq [IntPtr]::Zero) "pid $($p.Id)"
        Stop-LiveTray $p
        Check 'and quits when asked' ($p.HasExited -and $p.ExitCode -eq 0) "exit code $($p.ExitCode)"

        # ---- started from the entry with a repository: for 30 s it neither looks at the skills folder nor checks
        # GitHub, so that Windows can finish starting; then it looks, and checks
        Add-Repo $c
        Remove-Item -LiteralPath $c.Report -Force -ErrorAction SilentlyContinue
        $withReport = $quiet.Clone()
        $withReport['TSS_BENCH_REPORT'] = $c.Report
        $clock = [Diagnostics.Stopwatch]::StartNew()
        $c.Tray = Get-EntryProcess (Start-Entry $entry $withReport)
        $rest = 15000 - $clock.ElapsedMilliseconds
        if ($rest -gt 0) { Start-Sleep -Milliseconds $rest }
        $jobs = @(Read-Marks $c.Report | Where-Object { $_.Mark -like 'job-*' } | ForEach-Object { $_.Mark })
        $settingsLoads = @($jobs | Where-Object { $_ -eq 'job-settings' })
        $workJobs = @($jobs | Where-Object { $_ -ne 'job-settings' })
        $names = @(Get-SkillNames $c)
        Check 'for its first 15 s it loads settings but does not look at the skills folder or check GitHub' ($settingsLoads.Count -eq 1 -and $workJobs.Count -eq 0 -and $names.Count -eq 0) "jobs: $($jobs -join ','); skills: $($names -join ',')"
        [void](Wait-Live { (Get-MarkCount $c.Report 'job-startup') -ge 1 } 'the first look at the skills folder' 75)
        $look = @(Read-Marks $c.Report | Where-Object { $_.Mark -eq 'job-startup' })[0]
        Check ('its first look at the skills folder came after that wait: it ended {0:N1} s after the start' -f ($look.AtMs / 1000)) ($look.AtMs -ge 29000 -and $look.AtMs -lt 60000) 'between 29 and 60 s'
        [void](Wait-Live { (Get-MarkCount $c.Report 'job-poll') -ge 1 } 'the first check of GitHub' 75)
        $poll = @(Read-Marks $c.Report | Where-Object { $_.Mark -eq 'job-poll' })[0]
        Check ('then it checked GitHub: the check ended {0:N1} s after the start' -f ($poll.AtMs / 1000)) ($poll.AtMs -gt $look.AtMs -and $poll.AtMs -lt 90000) 'after the look, within 90 s'
        Wait-Settled $c
        Note ('app marks: ' + ((@(Read-Marks $c.Report) | ForEach-Object { '{0} at {1:N0} ms' -f $_.Mark, $_.AtMs }) -join ', '))
        $diff = Compare-WithUpstream $c.Skills $c.Repo $c.Ref 'skills'
        $names = (Get-SkillNames $c) -join ','
        Check 'then it installed alpha, beta and gamma, equal to upstream' ($diff.Count -eq 0 -and $names -eq 'alpha,beta,gamma') "$names; $(($diff | Select-Object -First 4) -join '; ')"
        Check 'and it still has no window open' ((Find-LiveWindow $c.Tray.Id $WINDOW_CLASS -Visible) -eq [IntPtr]::Zero) ''

        # ---- started from the entry again while it runs: the second copy ends at once, quietly
        $again = Start-Entry $entry $quiet
        try {
            $code = [TssLive]::Exited($again.Handle, 8000)
            if ($code -lt 0) { [void][TssLive]::TerminateProcess($again.Handle, 1) }
        } finally { [void][TssLive]::CloseHandle($again.Handle) }
        Check 'started from the entry again while it runs, the second copy ends at once with 0 and shows nothing' ($code -eq 0 -and (Find-LiveWindow $c.Tray.Id $WINDOW_CLASS -Visible) -eq [IntPtr]::Zero) "exit code $code"

        # ---- started by hand while it runs: the running copy opens its window
        $byHand = Start-E2eTray $c
        $running.Add($byHand)
        $ended = $byHand.WaitForExit(8000)
        $win = Wait-Maybe { $w = Find-LiveWindow $c.Tray.Id $WINDOW_CLASS -Visible; if ($w -ne [IntPtr]::Zero) { $w } } 10
        Check 'started by hand while it runs, the second copy ends with 0 and the running copy opens its window' ($ended -and $byHand.ExitCode -eq 0 -and $null -ne $win) "ended: $ended"
        Close-Window $c.Tray
        Stop-LiveTray $c.Tray
        Check 'the copy started at sign-in quits when asked' ($c.Tray.HasExited -and $c.Tray.ExitCode -eq 0) "exit code $($c.Tray.ExitCode)"

        # ---- started from the entry, then by hand while it waits: someone is there to see the window, so it looks at
        # once; checking GitHub still waits for the network
        Remove-Item -LiteralPath $c.Report -Force -ErrorAction SilentlyContinue
        $c.Tray = Get-EntryProcess (Start-Entry $entry $withReport)
        [void](& $inTray $c.Tray)
        $byHand = Start-E2eTray $c
        $running.Add($byHand)
        $ended = $byHand.WaitForExit(8000)
        $win = Wait-Maybe { $w = Find-LiveWindow $c.Tray.Id $WINDOW_CLASS -Visible; if ($w -ne [IntPtr]::Zero) { $w } } 10
        [void](Wait-Live { (Get-MarkCount $c.Report 'job-startup') -ge 1 } 'the first look once the window opened' 20)
        $look = @(Read-Marks $c.Report | Where-Object { $_.Mark -eq 'job-startup' })[0]
        $polls = Get-MarkCount $c.Report 'job-poll'
        Check ('started by hand while the copy started at sign-in waits, its window opens and it looks at once ({0:N1} s after its start), and checks nothing yet' -f ($look.AtMs / 1000)) ($ended -and $byHand.ExitCode -eq 0 -and $null -ne $win -and $look.AtMs -lt 15000 -and $polls -eq 0) "ended: $ended; window: $($null -ne $win); checks: $polls"
        Close-Window $c.Tray
        Stop-LiveTray $c.Tray

        # ---- settings that cannot be read: the window opens even at sign-in, as nothing is checked until they are fixed
        $cfgFile = Join-Path $c.Home 'config.json'
        $saved = [IO.File]::ReadAllText($cfgFile)
        try {
            [IO.File]::WriteAllText($cfgFile, '{ not json')
            $p = Get-EntryProcess (Start-Entry $entry $quiet)
            $running.Add($p)
            $win = Wait-Maybe { $w = Find-LiveWindow $p.Id $WINDOW_CLASS -Visible; if ($w -ne [IntPtr]::Zero) { $w } } 10
            $hero = if ($null -ne $win) { Read-Hero $win } else { $null }
            Check 'with settings that cannot be read, a start from the entry opens the window to say so' ($null -ne $win) $(if ($hero) { "$($hero.Title) / $($hero.Sub)" } else { '' })
            Stop-LiveTray $p
        } finally { [IO.File]::WriteAllText($cfgFile, $saved) }

        # ---- a copy in a folder whose path is longer than Windows starts a program from: its entry names it by its short
        # (8.3) path
        $deep = "$($c.Root)\sf"
        for ($i = 1; ($deep.Length + '\tiny-skill-sync.exe'.Length) -le 262; $i++) { $deep += ('\a-rather-long-folder-name-{0:d2}' -f $i) }
        Copy-AppTo $c $deep
        $deepTray = [TssLive]::LongPath("$deep\tiny-skill-sync.exe")
        $shortTray = [TssLive]::ShortPath($deepTray)
        $shortTss = [TssLive]::ShortPath("$deep\tss.exe")
        Note ('a copy whose tray app is at a path of {0} characters; its short path has {1}' -f $deepTray.Length, $(if ($shortTray) { $shortTray.Length } else { 'none' }))
        if (-not $shortTray -or -not $shortTss -or $shortTray -eq $deepTray) {
            Note 'this volume keeps no short (8.3) names, so a copy in a long folder cannot be started at sign-in; not checked'
        } else {
            $r = Tss $c @('startup') -Exe $shortTss
            Check 'a copy in a long folder: tss startup there says off, and names the copy Windows starts' (& $says $r 'off' (& $other $mainTray)) ''
            $r = Tss $c @('startup', 'on') -Exe $shortTss
            $now = Read-StartupEntry $keys
            $fits = $now -eq "`"$shortTray`" --background" -and $now.Length -le 260 -and [TssLive]::LongPath($shortTray) -eq $deepTray
            Check 'tss startup on there writes an entry that names it by its short path, which fits' ((& $says $r 'on' $plain) -and $fits) "$($now.Length) characters: $now"
            $r = Tss $c @('startup')
            Check 'and this copy''s tss startup names the other copy by that path' (& $says $r 'off' (& $other $shortTray)) ''

            $p = Get-EntryProcess (Start-Entry $now $quiet)
            $running.Add($p)
            $tray = & $inTray $p
            Start-Sleep -Seconds 2
            $ran = try { [TssLive]::LongPath($p.MainModule.FileName) } catch { "unknown: $($_.Exception.Message)" }
            Check 'Windows can start that copy from its entry: it is in the tray, with no window' ($tray -and -not $p.HasExited -and (Find-LiveWindow $p.Id $WINDOW_CLASS -Visible) -eq [IntPtr]::Zero) "running $ran"
            Stop-LiveTray $p
            Check 'and it quits when asked' ($p.HasExited -and $p.ExitCode -eq 0) "exit code $($p.ExitCode)"

            $r = Tss $c @('startup', 'on')
            Check 'tss startup on in this copy takes the entry back' ((& $says $r 'on' $plain) -and (Read-StartupEntry $keys) -eq $entry) (Read-StartupEntry $keys)
            $r = Tss $c @('startup', 'off') -Exe $shortTss
            Check 'tss startup off in the other copy leaves this copy''s entry alone' ((& $says $r 'off' (& $other $mainTray)) -and (Read-StartupEntry $keys) -eq $entry) (Read-StartupEntry $keys)
        }

        # ---- a copy in a folder so deep that even its short path is too long for an entry: the folder's short path
        # leaves room for tss.exe (259 characters at most) but not for the entry (260)
        $tl = "$($c.Root)\tl"
        [void][IO.Directory]::CreateDirectory($tl)
        $levels = [math]::Max(0, [math]::Ceiling((233 - ([TssLive]::ShortPath($tl)).Length) / 9))
        $dir = $tl + ('\dddddddd' * $levels)
        Copy-AppTo $c $dir
        $shortDir = [TssLive]::ShortPath($dir)
        $shortCommand = "`"$([TssLive]::ShortPath("$dir\tiny-skill-sync.exe"))`" --background"
        Note ('a copy in a folder whose short path has {0} characters; its entry would have {1}' -f $shortDir.Length, $shortCommand.Length)
        if ($shortDir.Length -lt 233 -or $shortDir.Length -gt 251 -or $shortCommand.Length -le 260) { throw "the too-deep folder is not as intended: its short path has $($shortDir.Length) characters" }
        $deepTss = "$shortDir\tss.exe"
        $r = Tss $c @('startup') -Exe $deepTss
        Check 'a copy in a folder too deep for an entry: tss startup there says not possible, and why' (& $says $r 'not possible' 'This copy is in a folder whose path is too long for Windows to start it. Move it to a shorter folder to use this.') ''
        $r = Tss $c @('startup', 'on') -Exe $deepTss
        $lines = @($r.Text -split "`r?`n" | Where-Object { $_.Trim() })
        $refused = $r.Code -eq 2 -and $lines.Count -eq 1 -and $lines[0] -eq "tss: Start with Windows could not be turned on: this copy's path is too long for Windows to start it"
        Check 'and tss startup on there fails with exit 2, says why, and leaves the entry as it was' ($refused -and (Read-StartupEntry $keys) -eq $entry) "exit $($r.Code)"

        # ---- off
        $r = Tss $c @('startup', 'off')
        Check 'tss startup off: off, with no entry and no mark left' ((& $says $r 'off' $plain) -and $null -eq (Read-StartupEntry $keys) -and $null -eq (Read-StartupMark $keys)) ''
        $after = Get-RealStartup
        Check 'Windows'' own startup keys were not touched' ($after -eq $real) $after
    } finally {
        foreach ($p in $running) { try { Stop-LiveTray $p } catch { } }
        if (-not $Keep) { try { Remove-StartupKeys $keys } catch { Note "could not delete $($keys.Root): $_" } }
        Close-Env $c
    }
}

# Copies the app's two programs into a folder at any depth, which Windows PowerShell makes only through \\?\.
function Copy-AppTo($c, [string]$Dir) {
    [void][IO.Directory]::CreateDirectory('\\?\' + $Dir)
    foreach ($exe in 'tiny-skill-sync.exe', 'tss.exe') { [IO.File]::Copy('\\?\' + (Join-Path $c.Root "bin\$exe"), "\\?\$Dir\$exe") }
}

# ---------------------------------------------------------------- plugins

function Test-Plugins {
    $exe = Get-LiveCopilotExe
    if (-not $exe) {
        Log '  SKIP: GitHub Copilot CLI not found. Set TSS_COPILOT_CLI to the full path of copilot.exe.' 'Yellow'
        $script:Skipped += 'plugins'
        return
    }
    $c = New-Env 'plugins' -NoBranch -Repo 'AngelosP/tiny-skill-sync-fixtures-public'
    $c.Ref = "e2e-$stamp-plugins"
    $created = $false
    try {
        $isolated = @{
            TSS_COPILOT_CLI = $exe
            COPILOT_HOME = (Join-Path $c.Root 'copilot-home')
            COPILOT_CACHE_HOME = (Join-Path $c.Root 'copilot-cache')
            COPILOT_AUTO_UPDATE = 'false'; NO_COLOR = '1'
            TSS_AGENTS_DIR = (Join-Path $c.Root 'agents')
            TSS_INSTRUCTIONS_DIR = (Join-Path $c.Root 'instructions')
            TSS_API_BASE = $null; TSS_RAW_BASE = $null
        }
        $child = New-LiveStartInfo $c.Root 'tss.exe' @() $isolated
        Assert-LiveCopilotEnv $c.Root $child.EnvironmentVariables
        foreach ($slot in 'COPILOT_HOME', 'COPILOT_CACHE_HOME', 'TSS_AGENTS_DIR', 'TSS_INSTRUCTIONS_DIR') {
            New-Item -ItemType Directory -Force -Path $isolated[$slot] | Out-Null
        }
        Check 'both Copilot directories are isolated before either app starts' $true
        [void](Invoke-Gh @('api', 'user', '--jq', '.login'))
        New-RunBranch $c.Repo 'main' $c.Ref
        $created = $true
        $market = 'tss-e2e-plugins'
        $publisher = 'TSS Fixture'
        $alpha = 'tss-alpha'
        $beta = 'tss-beta'
        $makeMarket = {
            param([string[]]$names)
            @{ name = $market; owner = @{ name = $publisher }; plugins = @($names | ForEach-Object {
                @{ name = $_; source = "./e2e-pack/$_"; description = 'Inert test fixture' }
            }) } | ConvertTo-Json -Depth 5 -Compress
        }
        $manifest = {
            param($name, $version)
            @{ name = $name; version = $version; author = @{ name = $publisher }; description = 'Inert test fixture' } | ConvertTo-Json -Compress
        }
        $changes = @(@{ Path = 'marketplace.json'; Text = (& $makeMarket @($alpha, $beta)) })
        foreach ($name in $alpha, $beta) {
            $changes += @{ Path = "e2e-pack/$name/.plugin/plugin.json"; Text = (& $manifest $name '1.0.0') }
            $changes += @{ Path = "e2e-pack/$name/skills/$name/SKILL.md"; Text = "---`nname: $name`ndescription: Inert test fixture`n---`nFixture text only.`n" }
        }
        $pin = Push-Upstream $c.Repo $c.Ref $changes 'inert live plugin fixtures'
        $url = Get-Address $c 'e2e-pack'
        $add = @('add', $url, '--use-token', '--every', '6h')
        $matchesPreview = {
            param($text)
            $text -match "(?m)^  $alpha\b.*: will sync after you approve it\r?$" -and $text -match "(?m)^  $beta\b.*: will sync after you approve it\r?$" -and
            ([regex]::Matches($text, 'Publisher: TSS Fixture\. Version: 1\.0\.0\.')).Count -eq 2
        }
        # The window shows the same read-only preview lines as tss add --preview (board.rs, preview_lines).
        $emptyHomes = { (Get-Entries $isolated.COPILOT_HOME) -eq '' -and (Get-Entries $isolated.COPILOT_CACHE_HOME) -eq '' }
        $preview = Tss $c ($add + '--preview') $isolated
        Check 'tss preview shows both plugins and does not start Copilot or save settings' (
            $preview.Code -eq 0 -and (& $matchesPreview $preview.Text) -and $preview.Text.Contains('Plugins can run programs on this PC.') -and
            $null -eq (Get-Config $c) -and (& $emptyHomes))
        if ($preview.Code -ne 0) { throw 'Cannot continue without a valid plugin preview.' }

        # The window's preview reads anonymously (with the token once that limit is used up). Wait for the public view
        # once; subsequent reads use the token.
        [void](Wait-Live { (Get-PublicCommit $c.Repo $c.Ref) -eq $pin } 'the public plugin fixture commit' 65 6000)
        $marketBlob = (Get-UpstreamFiles $c.Repo $pin)['marketplace.json'].Id
        [void](Wait-Live { (Get-PublicFiles $c.Repo $c.Ref '')['marketplace.json'] -eq $marketBlob } 'the public plugin fixture listing' 65 6000)
        [IO.File]::WriteAllText((Join-Path $c.Home 'startup-offer-seen'), "seen`n")
        [void](Start-Tray $c $isolated)
        $win = Open-Window $c.Tray
        Click-Ui $win $UiPanel.Nav $UiId.NavAdd
        $ask = Wait-Live { $d = Find-Ask $c.Tray; if ($d -ne [IntPtr]::Zero) { $d } } 'the Add source question' 10
        Set-UiText (Get-Ui $ask $AskPanel $AskId.Edit) $url
        Check 'Add source asks for the location only, with no type picker' ($null -eq (Read-Ui $ask $AskPanel $AskId.Choice)) (Read-Panel $ask $AskPanel)
        Click-Ui $ask $AskPanel $AskId.Ok
        [void](Wait-Live { (Read-Ui $win $UiPanel.Page $UiId.ConfirmSource) -or (Read-Ui $win $UiPanel.Page $UiId.RetrySource) -eq 'Retry' } 'the tray plugin preview' 60)
        $previewText = Read-SourcePage $win
        $previewRows = @(Read-Skills $win)
        Check 'the shared page lists both plugins and their metadata, starts paused, and leaves approval separate' (
            $previewRows.Count -eq 2 -and @($previewRows | Where-Object { $_.Tag -ne 'Preview' -or $_.Buttons.Count }).Count -eq 0 -and
            $previewRows[0].Name -eq $alpha -and $previewRows[0].Facts -match '1\.0\.0.*TSS Fixture' -and
            $previewRows[1].Name -eq $beta -and $previewRows[1].Facts -match '1\.0\.0.*TSS Fixture' -and
            $previewText -match 'Plugin installation requires the separate approval action' -and
            (Read-Ui $win $UiPanel.Page $UiId.ConfirmSource) -eq 'Add and keep in sync' -and
            (Read-Ui $win $UiPanel.Page $UiId.ApproveSource) -eq 'Add and approve plugins' -and
            -not (Get-Checked $win $UiPanel.Page $UiId.Enabled) -and
            (Test-SourceSettingsEditable $win) -and
            $null -eq (Read-Ui $win $UiPanel.Page $UiId.More) -and
            (& $emptyHomes)) ($previewText -replace '\s+', ' ')
        Test-Layout $win 'plugin preview'
        $shot = Save-Shot $win 'plugins-preview'
        Check 'saved the plugin preview screenshot' ($null -ne $shot) $shot.Path
        Click-Ui $win $UiPanel.Page $UiId.CancelSource
        Stop-LiveTray $c.Tray
        $c.Tray = $null

        $installed = {
            (@(Get-LivePluginList $c.Root $isolated | Where-Object { $_.marketplace -eq $market -and $_.source -eq 'installed' } |
                ForEach-Object { "$($_.name)@$($_.marketplace)=$($_.version)" } | Sort-Object) -join ',')
        }
        $a = "$alpha@$market=1.0.0"
        $b = "$beta@$market=1.0.0"
        $r = Tss $c ($add + '--approve-plugins' + '--yes') $isolated
        if ($r.Code -ne 0 -or $r.Text -notmatch "as '([^']+)'") { throw 'tss did not save the previewed plugin source.' }
        $c.Id = $Matches[1]
        Check 'tss add --approve-plugins approves both plugins it showed' ($r.Text.Contains("Approved 2 plugins: $alpha, $beta"))
        $r = Tss $c @('sync', $c.Id) $isolated
        $list = & $installed
        Check 'add then sync installs both declared name@marketplace versions' ($r.Code -eq 0 -and $list -eq "$a,$b") $list
        if ($r.Code -ne 0) { throw 'Cannot continue after an install failed.' }

        [void](Push-Upstream $c.Repo $c.Ref @(@{ Path = "e2e-pack/$beta/.plugin/plugin.json"; Text = (& $manifest $beta '2.0.0') }) 'bump plugin version')
        $r = Tss $c @('sync', $c.Id) $isolated
        $b = "$beta@$market=2.0.0"
        $list = & $installed
        Check 'sync installs a new version and leaves the other plugin alone' ($r.Code -eq 0 -and $list -eq "$a,$b") $list

        [void](Push-Upstream $c.Repo $c.Ref @(
            @{ Path = 'marketplace.json'; Text = (& $makeMarket @($beta)) }
            @{ DeleteFolder = "e2e-pack/$alpha" }
        ) 'drop one plugin from the marketplace')
        $r = Tss $c @('sync', $c.Id) $isolated
        $list = & $installed
        $gone = 'GitHub no longer lists this plugin. Uninstall removes it from Copilot; Forget stops tracking it and leaves it installed.'
        Check 'an upstream removal needs attention, explains the choices and does not uninstall the plugin' (
            $r.Code -eq 1 -and $r.Text.Contains("${alpha}: Removed from GitHub. $gone") -and $list -eq "$a,$b") $list

        [void](Start-Tray $c $isolated)
        $win = Open-Window $c.Tray
        [void](Open-Repo $win)
        [void](Wait-Live { @(Read-Skills $win | Where-Object { $_.Tag -eq 'Removed from GitHub' }).Count -eq 1 } 'the plugin rows in the tray' 90)
        $rows = @(Read-Skills $win)
        Check 'tray plugin rows show the version, publisher, and explain the removal choices' (
            $rows.Count -eq 2 -and $rows[0].Name -eq $alpha -and $rows[0].Facts -match '1.0.0.*TSS Fixture' -and $rows[0].Detail -eq $gone -and
            ($rows[0].Buttons.Text -join ',') -eq 'Uninstall,Forget' -and $rows[1].Name -eq $beta -and $rows[1].Facts -match '2.0.0.*TSS Fixture')
        $nav = @(Read-Nav $win)
        Check 'the source has one row in the list, showing only its plugins' ($nav.Count -eq 1 -and $nav[0].Kinds -match '^Plugins \d') (Show-Nav $win)
        Test-Layout $win 'plugin rows'
        $shot = Save-Shot $win 'plugins-rows'
        Check 'saved the plugin rows screenshot' ($null -ne $shot) $shot.Path

        $uninstall = ($rows[0].Buttons | Where-Object { $_.Text -eq 'Uninstall' }).Id
        $askUninstall = {
            Click-Ui $win $UiPanel.Page $uninstall
            Wait-Live { $d = Find-Ask $c.Tray; if ($d -ne [IntPtr]::Zero) { $d } } 'the Uninstall question' 10
        }
        $resolved = Get-MarkCount $c.Report 'job-resolve'
        $ask = & $askUninstall
        Check 'the tray asks before uninstalling a plugin' (
            (Read-Ui $ask $AskPanel $AskId.Heading) -eq "Uninstall $alpha from Copilot?" -and
            (Read-Ui $ask $AskPanel $AskId.Text) -eq 'GitHub no longer lists it, so this source cannot install it again.' -and
            (Read-Ui $ask $AskPanel $AskId.Ok) -eq 'Uninstall' -and (Read-Ui $ask $AskPanel $AskId.Cancel) -eq 'Cancel')
        $shot = Save-Shot $ask 'plugins-uninstall-asks'
        Check 'saved the plugin uninstall question screenshot' ($null -ne $shot) $shot.Path
        Click-Ui $ask $AskPanel $AskId.Cancel
        [void](Wait-Live { (Find-Ask $c.Tray) -eq [IntPtr]::Zero } 'the Uninstall question to close' 5)
        $list = & $installed
        Check 'Cancel leaves both plugins installed and starts no resolve job' ($list -eq "$a,$b" -and (Get-MarkCount $c.Report 'job-resolve') -eq $resolved) $list

        $ask = & $askUninstall
        Click-Ui $ask $AskPanel $AskId.Ok
        [void](Wait-Live { (Get-MarkCount $c.Report 'job-resolve') -gt $resolved } 'the tray to finish uninstalling' 240)
        $feedback = Wait-Maybe { if ((Read-Hero $win).Sub -eq "${alpha}: Uninstalled.") { $true } } 5
        $list = & $installed
        Check 'confirming uninstalls only the plugin gone from GitHub and names it in the feedback' ($list -eq $b -and $null -ne $feedback) $list
        Stop-LiveTray $c.Tray
        $c.Tray = $null
        $r = Tss $c @('remove', $c.Id) $isolated
        $list = & $installed
        Check 'plain remove says plugins stay in Copilot and leaves the other plugin installed' (
            $r.Code -eq 0 -and $r.Text.Contains('Plugins stay installed in Copilot.') -and $list -eq $b -and @((Get-Config $c).sources | Where-Object { $_ }).Count -eq 0) $list

        $r = Tss $c ($add + '--approve-plugins' + '--yes') $isolated
        if ($r.Code -ne 0 -or $r.Text -notmatch "as '([^']+)'") { throw 'tss could not add the source again.' }
        $c.Id = $Matches[1]
        $r = Tss $c @('sync', $c.Id) $isolated
        if ($r.Code -ne 0) { throw 'Could not track the remaining plugin again.' }
        $r = Tss $c @('remove', $c.Id, '--uninstall-plugins') $isolated
        Check 'explicit remove verifies uninstall and then drops the source' (
            $r.Code -eq 0 -and $r.Text.Contains('Uninstalled 1 plugin') -and (& $installed) -eq '' -and @((Get-Config $c).sources | Where-Object { $_ }).Count -eq 0)
    } finally {
        try { Close-Env $c } finally {
            if ($created) {
                try {
                    Remove-RunBranch $c.Repo $c.Ref
                    Check 'deleted the disposable fixture branch' $true
                } catch { Check 'deleted the disposable fixture branch' $false "Could not delete $($c.Ref)." }
            }
        }
    }
}

# ---------------------------------------------------------------- autodetect

# One branch holds skills at several depths, an agent, an instructions file, a plugin listed by a branch-root
# marketplace, a plugin no marketplace lists, and items the folder rules leave out. 'tss add' of the bare branch finds
# each kind, installs what it may, and leaves the plugin for approval; a folder location sees only its subtree.
function Test-Autodetect {
    $exe = Get-LiveCopilotExe
    $c = New-Env 'autodetect'
    $k = $null
    try {
        $isolated = @{
            COPILOT_HOME = (Join-Path $c.Root 'copilot-home')
            COPILOT_CACHE_HOME = (Join-Path $c.Root 'copilot-cache')
            COPILOT_AUTO_UPDATE = 'false'; NO_COLOR = '1'
            TSS_AGENTS_DIR = (Join-Path $c.Root 'agents')
            TSS_INSTRUCTIONS_DIR = (Join-Path $c.Root 'instructions')
            TSS_API_BASE = $null; TSS_RAW_BASE = $null
        }
        if ($exe) { $isolated.TSS_COPILOT_CLI = $exe }
        $child = New-LiveStartInfo $c.Root 'tss.exe' @() $isolated
        Assert-LiveCopilotEnv $c.Root $child.EnvironmentVariables
        foreach ($slot in 'COPILOT_HOME', 'COPILOT_CACHE_HOME', 'TSS_AGENTS_DIR', 'TSS_INSTRUCTIONS_DIR') {
            New-Item -ItemType Directory -Force -Path $isolated[$slot] | Out-Null
        }
        $emptyHomes = { (Get-Entries $isolated.COPILOT_HOME) -eq '' -and (Get-Entries $isolated.COPILOT_CACHE_HOME) -eq '' }

        $market = 'tss-e2e-autodetect'
        $publisher = 'TSS Fixture'
        $plugin = 'tss-auto'
        $loose = 'tss-loose'
        $skill = { param($name) "---`nname: $name`ndescription: Inert test fixture`n---`nFixture text only.`n" }
        $manifest = { param($name) @{ name = $name; version = '1.0.0'; author = @{ name = $publisher }; description = 'Inert test fixture' } | ConvertTo-Json -Compress }
        $changes = @(
            @{ Path = 'kit/topskill/SKILL.md'; Text = (& $skill 'topskill') }
            @{ Path = 'mixed/deep/nested/deepskill/SKILL.md'; Text = (& $skill 'deepskill') }
            @{ Path = 'mixed/deep/nested/deepskill/references/notes.md'; Text = "Deep notes.`n" }
            @{ Path = 'agents/review.agent.md'; Text = "---`ndescription: Inert test fixture`n---`nReview text only.`n" }
            @{ Path = 'rules/style.instructions.md'; Text = "---`napplyTo: '**'`n---`nStyle text only.`n" }
            @{ Path = 'tests/fixture-skill/SKILL.md'; Text = (& $skill 'fixture-skill') }
            @{ Path = '.github/skills/repo-only/SKILL.md'; Text = (& $skill 'repo-only') }
            @{ Path = 'AGENTS.md'; Text = "Repository notes for agents.`n" }
            @{ Path = '.github/plugin/marketplace.json'; Text = (@{ name = $market; owner = @{ name = $publisher }; plugins = @(
                @{ name = $plugin; source = "./e2e-pack/$plugin"; description = 'Inert test fixture' }) } | ConvertTo-Json -Depth 5 -Compress) }
            @{ Path = "e2e-pack/$plugin/.plugin/plugin.json"; Text = (& $manifest $plugin) }
            @{ Path = "e2e-pack/$plugin/skills/$plugin/SKILL.md"; Text = (& $skill $plugin) }
            @{ Path = "loose/$loose/.plugin/plugin.json"; Text = (& $manifest $loose) }
        )
        $pin = Push-Upstream $c.Repo $c.Ref $changes 'mixed tree for autodetect'
        $upstream = Get-UpstreamFiles $c.Repo $pin
        $location = "https://github.com/$($c.Repo)/tree/$($c.Ref)"
        $add = @('add', $location, '--use-token', '--every', '6h')

        $r = Tss $c ($add + '--preview') $isolated
        $t = $r.Text
        Check 'the preview names the repository, the branch and the whole repository' (
            $r.Code -eq 0 -and $t.Contains("Read-only preview of $($c.Repo)") -and $t -match "(?m)^Branch: $([regex]::Escape($c.Ref))\r?$" -and
            $t.Contains('Folder: the whole repository')) "exit $($r.Code)"
        Check 'it turns on all four kinds' ((@('Skills', 'Agents', 'Instructions', 'Plugins') | Where-Object { $t -notmatch "(?m)^${_}: Sync on\r?$" }).Count -eq 0)
        $want = [ordered]@{ alpha = 'skills/alpha'; beta = 'skills/beta'; gamma = 'skills/gamma'; topskill = 'kit/topskill'; deepskill = 'mixed/deep/nested/deepskill' }
        $missing = @($want.Keys | Where-Object { $t -notmatch "(?m)^  $_ \($([regex]::Escape($want[$_]))\): will sync\r?$" })
        Check 'it lists the skills at every depth' ($missing.Count -eq 0) ($missing -join ', ')
        Check 'it lists the agent and the instructions file' (
            $t -match '(?m)^  review\.agent\.md\b.*: will sync\r?$' -and $t -match '(?m)^  style\.instructions\.md\b.*: will sync\r?$')
        Check 'the marketplace plugin waits for approval and the unlisted one cannot be installed' (
            $t -match "(?m)^  $plugin\b.*: will sync after you approve it\r?$" -and
            $t -match "(?m)^  $loose\b.*: cannot be installed: Copilot CLI can install a plugin from a branch only through a marketplace that lists it")
        Check 'tests and .github are left out by folder rules, and their items are not listed' (
            $t -match "Skipped 1 by a folder rule: 'tests' is an ignored folder\." -and $t -match "Skipped 1 by a folder rule: '\.github' is a repository-specific folder" -and
            $t -notmatch 'fixture-skill' -and $t -notmatch 'repo-only')
        Check 'the skill bundled in the plugin is not listed as a skill of its own' ($t -notmatch "e2e-pack/$plugin/skills")
        Check 'AGENTS.md is listed as never synced' ($t -match '(?m)^Never synced:\r?$' -and $t -match '(?m)^  AGENTS\.md: ')
        $nothing = { (Get-Entries $c.Skills) -eq '' -and (Get-Entries $isolated.TSS_AGENTS_DIR) -eq '' -and (Get-Entries $isolated.TSS_INSTRUCTIONS_DIR) -eq '' }
        Check 'the preview saved and installed nothing' ($t.Contains('Nothing was saved or installed.') -and $null -eq (Get-Config $c) -and (& $nothing) -and (& $emptyHomes))

        $r = Tss $c ($add + '--yes') $isolated
        if ($r.Code -ne 0 -or $r.Text -notmatch "as '([^']+)'") { throw 'tss did not save the mixed source.' }
        $c.Id = $Matches[1]
        Check 'add without --approve-plugins leaves the plugin waiting' ($r.Text.Contains("Its plugins wait for your approval: $plugin.") -and (& $emptyHomes))
        $cfg = Get-Config $c
        $lanes = @($cfg.sources)[0].lanes
        Check 'one source with all four kinds on' (@($cfg.sources).Count -eq 1 -and $lanes.skills -and $lanes.agents -and $lanes.instructions -and $lanes.plugins) ($lanes | ConvertTo-Json -Compress)
        $r = Tss $c @('check', $c.Id) $isolated

        Check 'the skills folder holds exactly the five skills' ((Get-Entries $c.Skills) -eq 'alpha,beta,deepskill,gamma,topskill') (Get-Entries $c.Skills)
        $diff = New-Object System.Collections.Generic.List[string]
        foreach ($name in $want.Keys) {
            $prefix = $want[$name] + '/'
            $have = Get-DiskFiles (Join-Path $c.Skills $name)
            $up = [ordered]@{}
            foreach ($p in $upstream.Keys) { if ($p.StartsWith($prefix)) { $up[$p.Substring($prefix.Length)] = $upstream[$p].Id } }
            foreach ($p in $up.Keys) { if ($have[$p] -ne $up[$p]) { $diff.Add("${name}/${p}") } }
            foreach ($p in $have.Keys) { if (-not $up.Contains($p)) { $diff.Add("unexpected ${name}/${p}") } }
        }
        Check 'each skill is byte-equal to upstream' ($diff.Count -eq 0) (($diff | Select-Object -First 4) -join '; ')
        $agents = Get-DiskFiles $isolated.TSS_AGENTS_DIR
        $rules = Get-DiskFiles $isolated.TSS_INSTRUCTIONS_DIR
        Check 'the agent is in the agents folder, byte-equal to upstream' (
            @($agents.Keys) -join ',' -eq 'review.agent.md' -and $agents['review.agent.md'] -eq $upstream['agents/review.agent.md'].Id) (@($agents.Keys) -join ',')
        Check 'the instructions file is in the instructions folder, byte-equal to upstream' (
            @($rules.Keys) -join ',' -eq 'style.instructions.md' -and $rules['style.instructions.md'] -eq $upstream['rules/style.instructions.md'].Id) (@($rules.Keys) -join ',')
        $stray = @('fixture-skill', 'repo-only', $plugin, 'AGENTS.md') | Where-Object {
            (Test-Path -LiteralPath (Join-Path $c.Skills $_)) -or (Test-Path -LiteralPath (Join-Path $isolated.TSS_AGENTS_DIR $_)) -or
            (Test-Path -LiteralPath (Join-Path $isolated.TSS_INSTRUCTIONS_DIR $_))
        }
        Check 'ignored, repository-specific, bundled and never-synced items are not on disk' (@($stray).Count -eq 0) (@($stray) -join ', ')
        Check 'the check says the plugin needs approval and did not start Copilot' ($r.Text -match "$plugin" -and $r.Text -match 'approv' -and (& $emptyHomes)) "exit $($r.Code)"

        if ($exe) {
            $r = Tss $c @('resolve', $c.Id, $plugin, 'approve', $publisher) $isolated
            Check 'tss resolve ... approve approves the waiting plugin' ($r.Code -eq 0) "exit $($r.Code)"
            $r = Tss $c @('check', $c.Id) $isolated
            $list = @(Get-LivePluginList $c.Root $isolated | Where-Object { $_.marketplace -eq $market -and $_.source -eq 'installed' } | ForEach-Object { "$($_.name)=$($_.version)" }) -join ','
            Check 'after approval a check installs the plugin into the throwaway Copilot home' ($list -eq "$plugin=1.0.0") $list
        } else {
            Note 'GitHub Copilot CLI not found (set TSS_COPILOT_CLI); the approval and install steps were not run.'
        }

        $k = New-Env 'autodetect' -NoBranch
        $k.Ref = $c.Ref
        $kitEnv = @{}
        foreach ($key in $isolated.Keys) { $kitEnv[$key] = $isolated[$key] }
        $kitEnv.TSS_AGENTS_DIR = Join-Path $k.Root 'agents'
        $kitEnv.TSS_INSTRUCTIONS_DIR = Join-Path $k.Root 'instructions'
        $kitEnv.COPILOT_HOME = Join-Path $k.Root 'copilot-home'
        $kitEnv.COPILOT_CACHE_HOME = Join-Path $k.Root 'copilot-cache'
        foreach ($slot in 'COPILOT_HOME', 'COPILOT_CACHE_HOME', 'TSS_AGENTS_DIR', 'TSS_INSTRUCTIONS_DIR') { New-Item -ItemType Directory -Force -Path $kitEnv[$slot] | Out-Null }
        $kit = Get-Address $k 'kit'
        $r = Tss $k @('add', $kit, '--use-token', '--preview') $kitEnv
        $t = $r.Text
        $items = @(($t -split "`r?`n") | Where-Object { $_ -match ': (will sync|cannot be installed|not synced)' })
        Check 'a folder location sees only its subtree' (
            $r.Code -eq 0 -and $t.Contains('Folder: kit') -and $items.Count -eq 1 -and $items[0] -match '^  topskill \(kit/topskill\): will sync\r?$') ($items -join ' ;; ')
        $r = Tss $k @('add', $kit, '--use-token', '--yes') $kitEnv
        if ($r.Code -ne 0 -or $r.Text -notmatch "as '([^']+)'") { throw 'tss did not save the folder source.' }
        $k.Id = $Matches[1]
        $r = Tss $k @('check', $k.Id) $kitEnv
        $files = Get-DiskFiles (Join-Path $k.Skills 'topskill')
        Check 'and installs only that skill' (
            (Get-Entries $k.Skills) -eq 'topskill' -and $files['SKILL.md'] -eq $upstream['kit/topskill/SKILL.md'].Id -and
            (Get-Entries $kitEnv.TSS_AGENTS_DIR) -eq '' -and (Get-Entries $kitEnv.TSS_INSTRUCTIONS_DIR) -eq '') (Get-Entries $k.Skills)
    } finally {
        try { Close-Env $k } finally { Close-Env $c }
    }
}

# ---------------------------------------------------------------- token-wizard

function Wait-WizardPage($c, [string]$Heading) {
    Wait-Live {
        $w = Find-TokenWizard $c.Tray
        if ($w -ne [IntPtr]::Zero -and (Read-Ui $w $AskPanel $WizardId.HEADING) -ceq $Heading) { $w }
    } "the wizard page '$Heading'" 10 80
}

function Wait-WizardStatus([IntPtr]$Wizard, [string]$Prefix) {
    Wait-Live {
        $status = Read-Ui $Wizard $AskPanel $WizardId.STATUS
        if ($status -like "$Prefix*") { $status }
    } "the wizard status '$Prefix'" 10 80
}

function Wait-WizardClosed($c) {
    [void](Wait-Live { (Find-TokenWizard $c.Tray) -eq [IntPtr]::Zero } 'the sign-in wizard to close' 5 80)
}

function Focus-WizardControl([IntPtr]$Wizard, [int]$Id) {
    $target = Get-Ui $Wizard $AskPanel $Id
    if (-not [TssLive]::Foreground($Wizard)) { throw 'Could not bring the fixture wizard to the front for keyboard input.' }
    for ($i = 0; $i -lt 16; $i++) {
        $focus = [TssLive]::Focused($Wizard)
        if ($focus -eq $target) { return $target }
        Send-FocusedKeys $Wizard $focus '{TAB}'
        Start-Sleep -Milliseconds 50
    }
    throw "Tab did not reach wizard control $Id."
}

function Send-WizardKey([IntPtr]$Wizard, [int]$Id, [string]$Key) {
    Send-FocusedKeys $Wizard (Focus-WizardControl $Wizard $Id) $Key
}

function Read-WizardLabel([IntPtr]$Wizard, [int]$Id) { Read-Ui $Wizard $AskPanel $Id }

function Save-WizardProof($c, [IntPtr]$Wizard, [string]$Page) {
    $panel = [TssLive]::GetDlgItem($Wizard, $AskPanel)
    $labels = @(foreach ($control in (Get-Layout $panel | Where-Object { $_.Shown })) {
        if ($control.Id -eq $WizardId.TOKEN) {
            if (-not ($control.Style -band 0x20)) { throw 'The token edit is not password-masked; no screenshot taken.' }
        } else { [TssLive]::Text($control.Handle) }
    })
    $c.Printed.Add(($labels -join "`n"))
    Assert-SignInCanaryAbsent -Canary $c.Canary -Text $labels
    Assert-SignInCanaryAbsent -Canary $c.Wrong -Text $labels
    $shot = Save-Shot $Wizard "token-wizard-$($c.Theme)-$Page"
    $height = [TssLive]::VisibleHeight($Wizard)
    $dpi = [TssLive]::GetDpiForWindow($Wizard)
    $checkHeight = $dpi -eq 96 -and (Read-WizardLabel $Wizard $WizardId.STEP) -cne 'Step 1 of 2'
    $limit = if ($checkHeight) { '; limit: 520 px' } else { '; report only' }
    Check "$($c.Label): screenshot $Page" ($null -ne $shot -and $height -gt 0 -and $dpi -gt 0 -and (-not $checkHeight -or $height -le 520)) (
        "$($shot.Path); visible height: $height px at $dpi DPI$limit")
}

function Save-WizardContextProof($c, [IntPtr]$Window, [int]$Panel, [int]$Id, [string]$Expected, [string]$Page) {
    $labels = Read-Panel $Window $Panel
    Assert-SignInCanaryAbsent -Canary $c.Canary -Text $labels
    Assert-SignInCanaryAbsent -Canary $c.Wrong -Text $labels
    $c.Printed.Add($labels)
    $h = Get-Ui $Window $Panel $Id
    $bounds = [int[]]([TssLive]::Bounds($h) -split ',')
    $pane = [int[]]([TssLive]::Bounds([TssLive]::GetDlgItem($Window, $Panel)) -split ',')
    $visible = [TssLive]::Shown($h) -and $bounds[0] -ge $pane[0] -and $bounds[1] -ge $pane[1] -and $bounds[2] -le $pane[2] -and $bounds[3] -le $pane[3]
    $shot = Save-Shot $Window "token-wizard-$($c.Theme)-$Page"
    Check "$($c.Label): screenshot $Page shows the sign-in entry or note" ($null -ne $shot -and $visible -and [TssLive]::Text($h) -ceq $Expected) $shot.Path
}

function Wizard-Flag($c, [string]$Name, [string]$Value = '') {
    [IO.File]::WriteAllText((Join-Path $c.Fixture $Name), $Value)
}

function Clear-WizardFlag($c, [string]$Name) {
    Remove-Item -LiteralPath (Join-Path $c.Fixture $Name) -ErrorAction SilentlyContinue
}

function Read-WizardChild($c, [string]$Command, [string]$Exe) {
    $file = Join-Path $c.Fixture "$Command.pid"
    $pidText = Wait-Live { if (Test-Path -LiteralPath $file) { [IO.File]::ReadAllText($file) } } "the fake $Command child to start" 5 50
    $p = [Diagnostics.Process]::GetProcessById([int]$pidText)
    if ($p.MainModule.FileName -ne (Join-Path $c.Root "bin\$Exe.exe")) { throw 'The fixture child did not run from the isolated bin folder.' }
    $c.Children.Add($p)
    $p
}

function Check-WizardCredential($c, [bool]$Saved, [string]$When) {
    Check "$($c.Label): $When" (($c.Credential -cin [TssScripts.TestCredential]::Names()) -eq $Saved)
}

function Check-WizardSettings($c, [IntPtr]$Window, [bool]$Saved) {
    Click-Ui $Window $UiPanel.Nav $UiId.NavSettings
    $text = Wait-Live { Read-Ui $Window $UiPanel.Page $UiId.TokenText } 'the Settings sign-in row' 8 80
    $delete = Read-Ui $Window $UiPanel.Page $UiId.DeleteToken
    $c.Printed.Add($text)
    Assert-SignInCanaryAbsent -Canary $c.Canary -Text $text
    Assert-SignInCanaryAbsent -Canary $c.Wrong -Text $text
    $expected = if ($Saved) { 'Your token is saved in Windows Credential Manager on this PC.' } else { 'No token is saved, so your GitHub CLI sign-in is used if you have one.' }
    $buttonOK = if ($Saved) { $delete -eq 'Delete token' } else { $null -eq $delete }
    Check "$($c.Label): Settings reports the expected sign-in" ($text.Contains($expected) -and $buttonOK) (($text -replace [char]0x2019, "'") + "; Delete token: $($null -ne $delete)")
}

function Open-WizardButton($c, [IntPtr]$Window, [int]$Button) {
    if ($Button -eq $UiId.SignInSettings) { Show-PageControl $Window $Button }
    Click-Ui $Window $UiPanel.Page $Button
    $w = Wait-WizardPage $c 'Sign in to GitHub'
    Check "$($c.Label): button opens Step 1 with Cancel" ((Read-WizardLabel $w $WizardId.STEP) -eq 'Step 1 of 2' -and (Read-WizardLabel $w $WizardId.CANCEL) -eq 'Cancel')
    $w
}

function Choose-WizardWay($c, [IntPtr]$Wizard, [int]$Way, [string]$Heading) {
    [void](Wait-Live { [TssLive]::IsWindowEnabled((Get-Ui $Wizard $AskPanel $Way)) } 'the sign-in way to be detected' 8 80)
    Click-Ui $Wizard $AskPanel $Way
    [void](Wait-Live { Get-Checked $Wizard $AskPanel $Way } 'the selected sign-in way' 5 80)
    Send-WizardKey $Wizard $Way '{ENTER}'
    Wait-WizardPage $c $Heading
}

function Finish-TokenWizard($c, [bool]$Saved, [string]$Name, [switch]$GitHubCli) {
    $w = Wait-WizardPage $c 'Signed in as octocat'
    $note = Read-WizardLabel $w $WizardId.NOTE
    Assert-SignInCanaryAbsent -Canary $c.Canary -Text $note
    Assert-SignInCanaryAbsent -Canary $c.Wrong -Text $note
    $expected = if ($Saved -and $GitHubCli) { 'The GitHub CLI keeps this sign-in. Tiny Skill Sync still uses the saved token first.' }
        elseif ($Saved) { 'Saved in Windows Credential Manager.' }
        else { 'The GitHub CLI keeps this sign-in. Tiny Skill Sync saved nothing.' }
    Check "$($c.Label): Finish says where sign-in is kept" ($note -ceq $expected) $note
    if ($Name) { Save-WizardProof $c $w "$Name-finish" }
    Send-WizardKey $w $WizardId.PRIMARY '{ENTER}'
    Wait-WizardClosed $c
    Check-WizardCredential $c $Saved 'credential state matches the chosen way'
}

function Submit-WizardPreview($c, [IntPtr]$Window, [switch]$CaptureAdd) {
    if (-not [TssLive]::Foreground($Window)) { throw 'Could not bring the fixture window to the front for Preview.' }
    Click-Ui $Window $UiPanel.Nav $UiId.NavAdd
    $add = Wait-Live { $a = Find-Ask $c.Tray; if ($a -ne [IntPtr]::Zero) { $a } } 'the Add source question' 10 80
    Set-UiText (Get-Ui $add $AskPanel $AskId.Edit) $c.Repo
    [void](Wait-Live { [TssLive]::GetForegroundWindow() -eq $add } 'the Add source question to be in front' 5 80)
    if ($CaptureAdd) {
        Save-WizardContextProof $c $add $AskPanel $AskId.Note `
            'Private repositories work automatically once you are signed in to GitHub. Settings shows the ways to sign in.' '03-add'
    }
    Click-Ui $add $AskPanel $AskId.Ok
}

function Start-WizardPreview($c, [IntPtr]$Window, [switch]$CaptureAdd) {
    Submit-WizardPreview $c $Window -CaptureAdd:$CaptureAdd
    try { Wait-WizardPage $c 'Sign in to GitHub' } catch {
        $shown = Read-Panel $Window $UiPanel.Page
        $evidence = "main window in front: $([TssLive]::GetForegroundWindow() -eq $Window); $shown; $($c.Proxy.Entries() -join ' | ')"
        Assert-SignInCanaryAbsent -Canary $c.Canary -Text $evidence
        Assert-SignInCanaryAbsent -Canary $c.Wrong -Text $evidence
        Check "$($c.Label): foreground Preview opens the wizard on page 1" $false $evidence
        $shot = Save-Shot $Window "token-wizard-$($c.Theme)-$($c.Method)-no-wizard"
        if ($shot) { Note "Evidence: $($shot.Path)" }
        throw
    }
}

function Wait-WizardInstall($c) {
    $file = Join-Path $c.Skills 'wizard-skill\SKILL.md'
    [void](Wait-Live { Test-Path -LiteralPath $file } 'the pinned fixture skill to install' 15 100)
    $expected = "---`nname: wizard-skill`ndescription: A sign-in fixture.`n---`nUse this fixture to check sign-in.`n"
    Check "$($c.Label): installed the pinned fixture without reopening the wizard" (([IO.File]::ReadAllText($file) -ceq $expected) -and (Find-TokenWizard $c.Tray) -eq [IntPtr]::Zero)
}

function Release-WizardDevice($c, [IntPtr]$Wizard) {
    $w = Choose-WizardWay $c $Wizard $WizardId.WAY_GH 'Sign in with the GitHub CLI'
    [void](Wait-Live { (Read-WizardLabel $w $WizardId.CODE) -eq 'ABCD-1234' } 'the fake device code' 8 80)
    Wizard-Flag $c 'gh-release' 'ok'
}

function Test-WizardComparison($c, [IntPtr]$Window) {
    Open-Repo $Window
    $file = Join-Path $c.Skills 'wizard-skill\SKILL.md'
    [IO.File]::AppendAllText($file, "`nLocal words for the sign-in comparison.`n")
    $edited = Get-DiskStamp $c.Skills
    $show = Wait-Live {
        Read-Skills $Window | ForEach-Object { $_.Buttons } | Where-Object { $_.Text -eq 'Show changes' } | Select-Object -First 1
    } 'Show changes on the edited fixture skill' 12 100

    Clear-WizardFlag $c 'gh-signed-in'
    if (-not [TssLive]::Foreground($Window)) { throw 'Could not bring the fixture comparison window to the front.' }
    Click-Ui $Window $UiPanel.Page $show.Id
    $w = Wait-WizardPage $c 'Sign in to GitHub'
    Release-WizardDevice $c $w
    Finish-TokenWizard $c $false ''
    $diff = Wait-Live {
        $change = Read-Ui $Window $UiPanel.Files $UiId.File
        if ($change -like '*SKILL.md*') { $change }
    } 'the interrupted comparison to show SKILL.md after Finish' 12 100
    Check "$($c.Label): Finish retries the comparison without opening the wizard again" ((Find-TokenWizard $c.Tray) -eq [IntPtr]::Zero) (($diff -replace [char]0x00b7, '/') -replace "`n", ' / ')

    Clear-WizardFlag $c 'gh-signed-in'
    $resolve = Get-MarkCount $c.Report 'job-resolve'
    $replace = @(Get-Layout ([TssLive]::GetDlgItem($Window, $UiPanel.Head)) | Where-Object {
        $_.Shown -and $_.Id -ge $UiId.DiffAction -and [TssLive]::Text($_.Handle) -eq 'Use the GitHub version'
    }) | Select-Object -First 1
    if (-not $replace) { throw 'The verified comparison did not offer Use the GitHub version.' }
    Click-Ui $Window $UiPanel.Head $replace.Id
    $w = Wait-WizardPage $c 'Sign in to GitHub'
    Release-WizardDevice $c $w
    Finish-TokenWizard $c $false ''
    [void](Wait-Quiet $c.Report 2 10)
    Check "$($c.Label): Finish never replays the failed Resolve" (
        (Get-MarkCount $c.Report 'job-resolve') -eq ($resolve + 1) -and (Get-DiskStamp $c.Skills) -eq $edited -and (Find-TokenWizard $c.Tray) -eq [IntPtr]::Zero)
}

function Test-OldWizardGh($c, [IntPtr]$Window) {
    Clear-WizardFlag $c 'gh-signed-in'
    Wizard-Flag $c 'gh-old'
    $argsFile = Join-Path $c.Fixture 'gh-login-args.txt'
    Click-Ui $Window $UiPanel.Nav $UiId.NavSettings
    $w = Open-WizardButton $c $Window $UiId.SignInSettings
    $w = Choose-WizardWay $c $w $WizardId.WAY_GH 'Sign in with the GitHub CLI'
    $result = Wait-Live {
        if ((Read-WizardLabel $w $WizardId.CODE) -eq 'ABCD-1234') { 'code' }
        elseif ((Read-WizardLabel $w $WizardId.STATUS) -like '*closed before a sign-in finished*') { 'rejected' }
    } 'the old gh device code or failure' 8 80
    if ($result -eq 'code') {
        Wizard-Flag $c 'gh-release' 'ok'
        Finish-TokenWizard $c $false ''
        Check "$($c.Label): old gh still reaches the device code and finishes" $true ([IO.File]::ReadAllLines($argsFile) -join ' | ')
        return
    }
    $first = [IO.File]::ReadAllLines($argsFile)
    $status = Read-WizardLabel $w $WizardId.STATUS
    $primary = Read-WizardLabel $w $WizardId.PRIMARY
    Save-WizardProof $c $w 'old-gh'
    if ($primary -eq 'Try again') {
        Click-Ui $w $AskPanel $WizardId.PRIMARY
        [void](Wait-Live { [IO.File]::ReadAllLines($argsFile).Length -gt $first.Length } 'the Try again invocation of old gh' 6 80)
    }
    $all = [IO.File]::ReadAllLines($argsFile)
    Check "$($c.Label): old gh still reaches the device code and finishes" $false (
        "$status [$primary]; automatic attempts: $($first.Length); argv including Try again: $($all -join ' | ')")
    Click-Ui $w $AskPanel $WizardId.CANCEL
    Wait-WizardClosed $c
}

function Test-WizardChooseKeys($c, [IntPtr]$Wizard) {
    [void](Wait-Live {
        [TssLive]::IsWindowEnabled((Get-Ui $Wizard $AskPanel $WizardId.WAY_GIT)) -and
            [TssLive]::IsWindowEnabled((Get-Ui $Wizard $AskPanel $WizardId.WAY_GH))
    } 'the button-opened wizard to find both sign-in tools' 8 80)
    $gh = Get-Ui $Wizard $AskPanel $WizardId.WAY_GH
    Check "$($c.Label): opening with a button focuses the selected GitHub CLI row" (
        (Get-Checked $Wizard $AskPanel $WizardId.WAY_GH) -and [TssLive]::Focused($Wizard) -eq $gh)

    $git = Focus-WizardControl $Wizard $WizardId.WAY_GIT
    $stillGh = (Get-Checked $Wizard $AskPanel $WizardId.WAY_GH) -and -not (Get-Checked $Wizard $AskPanel $WizardId.WAY_GIT)
    Send-FocusedKeys $Wizard $git ' '
    $selected = Wait-Maybe {
        (Read-WizardLabel $Wizard $WizardId.STEP) -ceq 'Step 1 of 2' -and (Get-Checked $Wizard $AskPanel $WizardId.WAY_GIT)
    } 3 80
    Check "$($c.Label): Space selects the focused Git row without leaving Step 1" ($stillGh -and $selected)
    if ((Read-WizardLabel $Wizard $WizardId.STEP) -eq 'Step 2 of 2') {
        Send-WizardKey $Wizard $WizardId.BACK '{ENTER}'
        [void](Wait-WizardPage $c 'Sign in to GitHub')
    }

    Click-Ui $Wizard $AskPanel $WizardId.WAY_GH
    [void](Wait-Live { Get-Checked $Wizard $AskPanel $WizardId.WAY_GH } 'the GitHub CLI row to be selected again' 5 80)
    $git = Focus-WizardControl $Wizard $WizardId.WAY_GIT
    $stillGh = (Get-Checked $Wizard $AskPanel $WizardId.WAY_GH) -and -not (Get-Checked $Wizard $AskPanel $WizardId.WAY_GIT)
    Send-FocusedKeys $Wizard $git '{ENTER}'
    $heading = Wait-Maybe {
        if ((Read-WizardLabel $Wizard $WizardId.STEP) -ceq 'Step 2 of 2') { Read-WizardLabel $Wizard $WizardId.HEADING }
    } 5 80
    Assert-SignInCanaryAbsent -Canary $c.Canary -Text $heading
    Assert-SignInCanaryAbsent -Canary $c.Wrong -Text $heading
    Check "$($c.Label): Enter opens the focused Git row, not the selected GitHub CLI row" (
        $stillGh -and $heading -ceq 'Sign in through Git') $heading
    if ($heading) {
        Send-WizardKey $Wizard $WizardId.BACK '{ENTER}'
        [void](Wait-WizardPage $c 'Sign in to GitHub')
    }
}

function Check-WizardPrimaryFocus($c, [IntPtr]$Wizard, [string]$Page) {
    $focus = [TssLive]::Focused($Wizard)
    $primary = Get-Ui $Wizard $AskPanel $WizardId.PRIMARY
    $back = Get-Ui $Wizard $AskPanel $WizardId.BACK
    Check "$($c.Label): the $Page primary gets focus when it becomes enabled" (
        $focus -eq $primary -and $focus -ne $back -and [TssLive]::IsWindowEnabled($primary))
}

function Test-WizardCli($c, [IntPtr]$Window) {
    $w = Start-WizardPreview $c $Window -CaptureAdd
    [void](Wait-Live { (Read-WizardLabel $w $WizardId.WAY_GH) -like '*Found on this PC.*' } 'both fake tools to be detected' 8 80)
    Check "$($c.Label): foreground Preview opens once with Not now, gh selected and Git offered" (
        (Read-WizardLabel $w $WizardId.CANCEL) -eq 'Not now' -and (Get-Checked $w $AskPanel $WizardId.WAY_GH) -and
        (Read-WizardLabel $w $WizardId.WAY_GIT) -like '*Git Credential Manager found*')
    $focused = $false
    if ($c.Theme -eq 'light') {
        $link = Get-Ui $w $AskPanel $WizardId.CHECK_AGAIN
        $focused = [TssLive]::Focused($w) -eq $link
        Check "$($c.Label): automatic opening leaves focus on Check again" $focused
    }
    Save-WizardProof $c $w 'choose'
    if ($c.Theme -eq 'light') {
        if ($focused) {
            Wizard-Flag $c 'git-no-helper'
            try {
                Send-FocusedKeys $w $link '{ENTER}'
                $redetected = Wait-Maybe { (Read-WizardLabel $w $WizardId.WAY_GIT) -like '*Git has no sign-in helper on this PC.*' } 8 80
                Check "$($c.Label): Enter after automatic opening only checks again, without starting GitHub CLI sign-in" (
                    $redetected -and (Read-WizardLabel $w $WizardId.STEP) -ceq 'Step 1 of 2' -and
                    -not (Test-Path -LiteralPath (Join-Path $c.Fixture 'gh-login.pid')))
            } finally { Clear-WizardFlag $c 'git-no-helper' }
        }
    }
    Send-WizardKey $w $WizardId.CANCEL '{ENTER}'
    Wait-WizardClosed $c
    Check-WizardCredential $c $false 'Enter on Not now closed without saving'
    [void](Wait-Live { (Read-Ui $Window $UiPanel.Page $UiId.SignInPreview) -ceq "Sign in$([char]0x2026)" } 'the failed Preview sign-in button to be visible' 5 80)
    Show-PageControl $Window $UiId.SignInPreview
    Save-WizardContextProof $c $Window $UiPanel.Page $UiId.SignInPreview "Sign in$([char]0x2026)" 'preview-failure'

    $before = $c.Proxy.Entries().Length
    Click-Ui $Window $UiPanel.Page $UiId.RetrySource
    [void](Wait-Live { $c.Proxy.Entries().Length -gt $before -and (Read-Ui $Window $UiPanel.Page $UiId.SignInPreview) -eq "Sign in$([char]0x2026)" } 'the same Preview to fail again' 10 80)
    Check "$($c.Label): the same foreground failure does not auto-open twice" ((Find-TokenWizard $c.Tray) -eq [IntPtr]::Zero)

    $w = Open-WizardButton $c $Window $UiId.SignInPreview
    if ($c.Theme -eq 'light') { Test-WizardChooseKeys $c $w }
    Wizard-Flag $c 'git-no-helper'
    Send-WizardKey $w $WizardId.CHECK_AGAIN '{ENTER}'
    [void](Wait-Live {
        (Read-WizardLabel $w $WizardId.WAY_GIT) -like '*Git has no sign-in helper on this PC.*' -and
            -not [TssLive]::IsWindowEnabled((Get-Ui $w $AskPanel $WizardId.WAY_GIT))
    } 'Check again to disable Git with no helper' 8 80)
    Clear-WizardFlag $c 'git-no-helper'
    Send-WizardKey $w $WizardId.CHECK_AGAIN '{ENTER}'
    [void](Wait-Live { [TssLive]::IsWindowEnabled((Get-Ui $w $AskPanel $WizardId.WAY_GIT)) } 'Check again to restore Git' 8 80)
    Check "$($c.Label): Enter on Check again re-detects without leaving Step 1" ((Read-WizardLabel $w $WizardId.STEP) -eq 'Step 1 of 2')

    $w = Choose-WizardWay $c $w $WizardId.WAY_GH 'Sign in with the GitHub CLI'
    [void](Wait-Live {
        (Read-WizardLabel $w $WizardId.CODE) -eq 'ABCD-1234' -and [TssLive]::IsWindowEnabled((Get-Ui $w $AskPanel $WizardId.PRIMARY))
    } 'the fake device code and its enabled primary button' 8 80)
    if ($c.Theme -eq 'light') { Check-WizardPrimaryFocus $c $w 'device code' }
    $child = Read-WizardChild $c 'gh-login' 'gh'
    Save-WizardProof $c $w 'gh-device'
    Send-WizardKey $w $WizardId.BACK '{ENTER}'
    $w = Wait-WizardPage $c 'Sign in to GitHub'
    Check "$($c.Label): Enter on Back leaves the device page and stops gh" ($child.WaitForExit(5000))
    Check-WizardCredential $c $false 'Back from the device page saves nothing'

    $w = Choose-WizardWay $c $w $WizardId.WAY_GH 'Sign in with the GitHub CLI'
    [void](Wait-Live { (Read-WizardLabel $w $WizardId.CODE) -eq 'ABCD-1234' } 'the fake device code to return' 8 80)
    Wizard-Flag $c 'gh-release' 'fail'
    [void](Wait-WizardStatus $w 'The GitHub CLI closed before a sign-in finished.')
    Check-WizardCredential $c $false 'failed gh login saves nothing'
    Click-Ui $w $AskPanel $WizardId.PRIMARY
    [void](Wait-Live { (Read-WizardLabel $w $WizardId.CODE) -eq 'ABCD-1234' } 'the device code after Try again' 8 80)
    Wizard-Flag $c 'gh-release' 'ok'
    [void](Wait-WizardPage $c 'Signed in as octocat')
    # Lose the fake sign-in after the successful probe but before the wizard's own Preview retry.
    Clear-WizardFlag $c 'gh-signed-in'
    $previewCount = Get-MarkCount $c.Report 'job-source-preview'
    Finish-TokenWizard $c $false 'gh'
    [void](Wait-Live {
        (Get-MarkCount $c.Report 'job-source-preview') -gt $previewCount -and (Read-Ui $Window $UiPanel.Page $UiId.SignInPreview) -eq "Sign in$([char]0x2026)"
    } 'the wizard retry to fail after gh lost its sign-in' 12 100)
    $quiet = (Find-TokenWizard $c.Tray) -eq [IntPtr]::Zero
    Check "$($c.Label): the wizard does not reopen for its own failed retry" $quiet
    if (-not $quiet) { throw 'The wizard reopened for its own retry.' }

    Wizard-Flag $c 'gh-signed-in'
    $w = Open-WizardButton $c $Window $UiId.SignInPreview
    $w = Choose-WizardWay $c $w $WizardId.WAY_GH "Use the GitHub CLI's sign-in"
    [void](Wait-Live {
        (Read-WizardLabel $w $WizardId.PRIMARY) -eq "Use octocat's sign-in" -and [TssLive]::IsWindowEnabled((Get-Ui $w $AskPanel $WizardId.PRIMARY))
    } 'the account verified by the fake GitHub API' 8 80)
    if ($c.Theme -eq 'light') { Check-WizardPrimaryFocus $c $w 'GitHub CLI account' }
    Save-WizardProof $c $w 'gh-account'
    if (-not [TssLive]::Foreground($w) -or -not [TssLive]::FocusFrame($w)) { throw 'Could not focus the foreground wizard frame.' }
    Send-FocusedKeys $w $w '{ENTER}'
    Finish-TokenWizard $c $false ''
    Check "$($c.Label): Enter on the wizard frame invokes the primary action" $true
    [void](Wait-Live { (Read-Ui $Window $UiPanel.Page $UiId.ConfirmSource) -eq 'Add and keep in sync' } 'the interrupted Preview to succeed' 12 100)
    Check "$($c.Label): Finish re-tries Preview without another wizard" ((Find-TokenWizard $c.Tray) -eq [IntPtr]::Zero)
    Click-Ui $Window $UiPanel.Page $UiId.ConfirmSource
    Wait-WizardInstall $c
    Check-WizardSettings $c $Window $false
    $log = $c.Proxy.Entries() -join "`n"
    Check "$($c.Label): anonymous 404, then authenticated viewer and repository probes" (
        $log -match '(tree|repository) -> 404 .*auth=no canary=no' -and $log -match 'viewer -> 200 .*auth=yes canary=yes' -and $log -match 'repository -> 200 .*auth=yes canary=yes')
    Test-WizardComparison $c $Window
    if ($c.Theme -eq 'light') { Test-OldWizardGh $c $Window }
}

function Test-WizardGit($c, [IntPtr]$Window) {
    Open-Repo $Window
    [void](Wait-Live { (Read-Ui $Window $UiPanel.Page $UiId.SignInSource) -eq "Sign in$([char]0x2026)" } 'the saved source sign-in button' 10 80)
    Show-PageControl $Window $UiId.SignInSource
    Save-WizardContextProof $c $Window $UiPanel.Page $UiId.SignInSource "Sign in$([char]0x2026)" 'saved-source-error'
    $w = Open-WizardButton $c $Window $UiId.SignInSource
    Wizard-Flag $c 'git-hold'
    foreach ($action in 'Back', 'Cancel') {
        Clear-WizardFlag $c 'git-fill.pid'
        $w = Choose-WizardWay $c $w $WizardId.WAY_GIT 'Sign in through Git'
        Click-Ui $w $AskPanel $WizardId.PRIMARY
        [void](Wait-WizardStatus $w 'Waiting for you to sign in in the Git Credential Manager window')
        $child = Read-WizardChild $c 'git-fill' 'git'
        if ($action -eq 'Back') {
            Save-WizardProof $c $w 'git'
            Send-WizardKey $w $WizardId.BACK '{ENTER}'
            $w = Wait-WizardPage $c 'Sign in to GitHub'
        } else {
            Send-WizardKey $w $WizardId.CANCEL '{ENTER}'
            Wait-WizardClosed $c
        }
        Check "$($c.Label): Enter on $action stops the exact fake Git child" ($child.WaitForExit(5000))
        Check-WizardCredential $c $false "$action from the Git page saves nothing"
    }
    Clear-WizardFlag $c 'git-hold'
    Wizard-Flag $c 'git-fail'
    $w = Open-WizardButton $c $Window $UiId.SignInSource
    $w = Choose-WizardWay $c $w $WizardId.WAY_GIT 'Sign in through Git'
    Click-Ui $w $AskPanel $WizardId.PRIMARY
    [void](Wait-WizardStatus $w 'Git Credential Manager closed before a sign-in finished.')
    Check-WizardCredential $c $false 'failed Git sign-in saves nothing'
    Clear-WizardFlag $c 'git-fail'
    Click-Ui $w $AskPanel $WizardId.PRIMARY
    Finish-TokenWizard $c $true 'git'
    Wait-WizardInstall $c
    Check-WizardSettings $c $Window $true
}

function Test-WizardEnvironment($c, [IntPtr]$Window) {
    Click-Ui $Window $UiPanel.Nav $UiId.NavSettings
    $w = Open-WizardButton $c $Window $UiId.SignInSettings
    [void](Wait-Live { (Read-WizardLabel $w $WizardId.WAY_ENV) -like '*You can use another environment variable.*' } 'the alternative variable option' 8 80)
    if ((Find-Ui $w $AskPanel $WizardId.ENV_LINK) -ne [IntPtr]::Zero) {
        Send-WizardKey $w $WizardId.ENV_LINK '{ENTER}'
        $w = Wait-WizardPage $c 'Use an environment variable'
    } else { $w = Choose-WizardWay $c $w $WizardId.WAY_ENV 'Use an environment variable' }
    $edit = Get-Ui $w $AskPanel $WizardId.NAME
    $before = $c.Proxy.Entries().Length
    $cleared = $null
    try {
        # Send one edit change; do not use the clipboard or photograph the field until the canary is gone.
        Set-UiText $edit $c.Wrong
        $cleared = Wait-Maybe {
            $empty = [TssLive]::SendMessageW($edit, 0xE, [IntPtr]::Zero, [IntPtr]::Zero) -eq [IntPtr]::Zero # WM_GETTEXTLENGTH
            $empty -and (Read-WizardLabel $w $WizardId.STATUS) -ceq 'That looks like a GitHub token. Use Paste a token instead.'
        } 5 80
    } finally {
        if (-not $cleared) { Set-UiText $edit '' }
    }
    Check "$($c.Label): a token entered as a variable name is refused, cleared and not sent" (
        $cleared -and $c.Proxy.Entries().Length -eq $before)
    Send-WizardKey $w $WizardId.NAME '^a'
    $typed = ''
    foreach ($letter in $c.Variable.ToCharArray()) {
        Send-FocusedKeys $w $edit ([string]$letter)
        $typed += $letter
        $position = $typed.Length
        [void](Wait-Live {
            $caret = Edit-Selection $edit
            ([TssLive]::Focused($w) -eq $edit) -and [TssLive]::Text($edit) -ceq $typed -and
                ($caret -band 0xffff) -eq $position -and (($caret -shr 16) -band 0xffff) -eq $position
        } "the variable edit to retain the text and caret at character $position" 2 50)
    }
    Check "$($c.Label): typed the complete variable name without a focus or caret jump" $true "$($typed.Length) characters"
    [void](Wait-WizardStatus $w 'Found a token in ')
    Save-WizardProof $c $w 'environment'
    Check "$($c.Label): entering the name does not save it" (-not (Get-Config $c).token_env)
    Send-FocusedKeys $w $edit '{ENTER}'
    Finish-TokenWizard $c $true 'environment'
    Check "$($c.Label): the local settings remember the name only after success" ((Get-Config $c).token_env -ceq $c.Variable)
    Wait-WizardInstall $c
    Check-WizardSettings $c $Window $true
}

function Test-WizardPaste($c, [IntPtr]$Window) {
    Click-Ui $Window $UiPanel.Nav $UiId.NavSettings
    foreach ($dismiss in '{ESC}', '%{F4}', '') {
        $w = Open-WizardButton $c $Window $UiId.SignInSettings
        $w = Choose-WizardWay $c $w $WizardId.WAY_PASTE 'Paste a token'
        if (-not $dismiss) { break }
        Send-WizardKey $w $WizardId.TOKEN $dismiss
        Wait-WizardClosed $c
        Check-WizardCredential $c $false 'Esc or closing the window saves nothing'
    }
    $edit = Get-Ui $w $AskPanel $WizardId.TOKEN
    $before = $c.Proxy.Entries().Length
    Set-UiText $edit 'not-a-token'
    Send-WizardKey $w $WizardId.TOKEN '{ENTER}'
    [void](Wait-WizardStatus $w 'That does not look like a GitHub token.')
    Check "$($c.Label): invalid shape is rejected locally" ($c.Proxy.Entries().Length -eq $before)
    Set-UiText $edit $c.Wrong
    Save-WizardProof $c $w 'paste-masked'
    Send-WizardKey $w $WizardId.TOKEN '{ENTER}'
    [void](Wait-WizardStatus $w 'GitHub did not accept that token.')
    Check-WizardCredential $c $false 'a rejected token is not saved'
    $focus = [TssLive]::Focused($w)
    $focused = if ($focus -eq $edit) { 'Token edit' }
        elseif ($focus -eq (Get-Ui $w $AskPanel $WizardId.TOKEN_LINK)) { 'Open the token page on GitHub' }
        elseif ($focus -eq (Get-Ui $w $AskPanel $WizardId.PRIMARY)) { 'Save and check' }
        else { 'another control' }
    Check "$($c.Label): rejected token returns focus to the edit" ($focus -eq $edit) $focused
    Save-WizardProof $c $w 'paste-rejected'
    Set-UiText $edit $c.Canary
    Send-WizardKey $w $WizardId.TOKEN '{ENTER}'
    Finish-TokenWizard $c $true 'paste'
    Check-WizardSettings $c $Window $true
}

function Test-WizardSavedToken($c, [IntPtr]$Window) {
    # Use different credentials for the saved entry and fake gh, so keeping the entry cannot look like replacing it.
    $savedCanary = $c.Wrong
    $c.Proxy.SetSignInAlternateCanary($savedCanary)
    Click-Ui $Window $UiPanel.Nav $UiId.NavSettings
    $w = Open-WizardButton $c $Window $UiId.SignInSettings
    $w = Choose-WizardWay $c $w $WizardId.WAY_PASTE 'Paste a token'
    Set-UiText (Get-Ui $w $AskPanel $WizardId.TOKEN) $savedCanary
    Send-WizardKey $w $WizardId.TOKEN '{ENTER}'
    Finish-TokenWizard $c $true ''
    Wizard-Flag $c 'gh-signed-in'

    foreach ($acceptAgain in $true, $false) {
        $c.Proxy.SetSignInAlternateCanary('')
        $w = Start-WizardPreview $c $Window
        $w = Choose-WizardWay $c $w $WizardId.WAY_GH "Use the GitHub CLI's sign-in"
        [void](Wait-Live { (Read-WizardLabel $w $WizardId.PRIMARY) -eq "Use octocat's sign-in" } 'the fake gh account to be verified' 8 80)
        Check-WizardCredential $c $true 'the saved token is still present before consent'

        # Replay the same 401 with and without a still-valid reason to remove the credential.
        if ($acceptAgain) { $c.Proxy.SetSignInAlternateCanary($savedCanary) }
        $before = $c.Proxy.Entries().Length
        Send-WizardKey $w $WizardId.PRIMARY '{ENTER}'
        Finish-TokenWizard $c $acceptAgain '' -GitHubCli
        [void](Wait-Live { (Read-Ui $Window $UiPanel.Page $UiId.ConfirmSource) -eq 'Add and keep in sync' } 'the interrupted Preview to succeed' 12 100)
        $expectedStatus = if ($acceptAgain) { 200 } else { 401 }
        $probe = ($c.Proxy.Entries() | Select-Object -Skip $before) -match "viewer -> $expectedStatus .*auth=yes canary=no"
        Check "$($c.Label): continuing with GitHub CLI rechecks the saved token (HTTP $expectedStatus)" ([bool]$probe)
        $label = if ($acceptAgain) { 'a saved token GitHub accepts is kept' } else { 'a saved token GitHub still refuses is removed after consent' }
        Check-WizardCredential $c $acceptAgain $label
        Check-WizardSettings $c $Window $acceptAgain
    }
}

function Test-WizardWindowGates($c, [IntPtr]$Window) {
    $findWizard = { $w = Find-TokenWizard $c.Tray; if ($w -ne [IntPtr]::Zero) { $w } }
    foreach ($position in 'minimized', 'behind another window') {
        $cover = $null
        try {
            Clear-WizardFlag $c 'gh-token.pid'
            Wizard-Flag $c 'gh-token-hold'
            $before = Get-MarkCount $c.Report 'job-source-preview'
            Submit-WizardPreview $c $Window
            $probe = Read-WizardChild $c 'gh-token' 'gh'
            [void](Wait-Live {
                [TssLive]::GetForegroundWindow() -eq $Window -and (Find-Ask $c.Tray) -eq [IntPtr]::Zero
            } 'the foreground Preview to return to the main window' 3 50)

            if ($position -eq 'minimized') {
                [void][TssLive]::ShowWindowAsync($Window, $SW_MINIMIZE)
                $inPosition = { [TssLive]::IsIconic($Window) }
            } else {
                $cover = New-Object System.Windows.Forms.Form
                $cover.Text = 'Sign-in fixture foreground window'
                $cover.ShowInTaskbar = $false
                $cover.Show()
                [void][TssLive]::Foreground($cover.Handle)
                $inPosition = { [TssLive]::GetForegroundWindow() -eq $cover.Handle -and [TssLive]::Shown($Window) -and -not [TssLive]::IsIconic($Window) }
            }
            [void](Wait-Live $inPosition "the main window to be $position" 3 50)
            if ($probe.HasExited -or (Get-MarkCount $c.Report 'job-source-preview') -ne $before) {
                throw 'The held Preview completed before the window changed position.'
            }
            Wizard-Flag $c 'gh-token-release' 'fail'
            [void](Wait-Live {
                $probe.HasExited -and (Get-MarkCount $c.Report 'job-source-preview') -gt $before -and [TssLive]::Ping($Window, 500) -ge 0
            } "the Preview job to finish while the main window is $position" 10 80)
            # A minimized window does not lay out the failure card until it is restored.
            if ($position -ne 'minimized') {
                [void](Wait-Live { (Read-Ui $Window $UiPanel.Page $UiId.SignInPreview) -ceq "Sign in$([char]0x2026)" } 'the failed Preview card behind the other window' 5 80)
            }
            $opened = Wait-Maybe $findWizard 1 50
            Check "$($c.Label): a failed Preview does not open the wizard while the window is $position" ((& $inPosition) -and -not $opened)
            if ($opened) { Click-Ui $opened $AskPanel $WizardId.CANCEL; Wait-WizardClosed $c }

            if ($cover) { $cover.Hide() }
            if ([TssLive]::IsIconic($Window)) { [void][TssLive]::ShowWindowAsync($Window, $SW_RESTORE) }
            [void](Wait-Live {
                -not [TssLive]::IsIconic($Window) -and (Read-Ui $Window $UiPanel.Page $UiId.SignInPreview) -ceq "Sign in$([char]0x2026)" -and
                    ((Find-TokenWizard $c.Tray) -ne [IntPtr]::Zero -or [TssLive]::Foreground($Window))
            } 'the failed Preview card to return to the foreground' 5 80)
            $opened = Wait-Maybe $findWizard 1 50
            Check "$($c.Label): bringing the window back from $position does not open a deferred wizard" (-not $opened)
            if ($opened) { Click-Ui $opened $AskPanel $WizardId.CANCEL; Wait-WizardClosed $c }

            Clear-WizardFlag $c 'gh-token-hold'
            $w = Open-WizardButton $c $Window $UiId.SignInPreview
            Click-Ui $w $AskPanel $WizardId.CANCEL
            Wait-WizardClosed $c
            Click-Ui $Window $UiPanel.Page $UiId.CancelSource
            [void](Wait-Live { -not (Read-Ui $Window $UiPanel.Page $UiId.SignInPreview) } 'the failed Preview card to close' 5 80)
        } finally {
            if ($cover) { $cover.Dispose() }
            if ([TssLive]::IsIconic($Window)) { [void][TssLive]::ShowWindowAsync($Window, $SW_RESTORE) }
            Clear-WizardFlag $c 'gh-token-hold'
        }
    }
}

function Test-WizardNothingFound($c, [IntPtr]$Window) {
    Click-Ui $Window $UiPanel.Nav $UiId.NavSettings
    [void](Wait-Live { (Read-Ui $Window $UiPanel.Page $UiId.SignInSettings) -ceq "Sign in$([char]0x2026)" } 'the Settings sign-in button' 5 80)
    Show-PageControl $Window $UiId.SignInSettings
    Save-WizardContextProof $c $Window $UiPanel.Page $UiId.SignInSettings "Sign in$([char]0x2026)" '02c-settings-startup-token'
    $w = Open-WizardButton $c $Window $UiId.SignInSettings
    [void](Wait-Live {
        $text = Read-WizardLabel $w $WizardId.WAY_ENV
        $text -and $text -notlike '*Checking this PC*'
    } 'the wizard to finish looking for sign-in methods' 8 80)
    $rows = @(
        @{ Id = $WizardId.WAY_GH; Title = 'Sign in with the GitHub CLI'; Caption = 'Not found on this PC.'; Enabled = $false },
        @{ Id = $WizardId.WAY_GIT; Title = 'Sign in through Git'; Caption = 'Git is not installed on this PC.'; Enabled = $false },
        @{ Id = $WizardId.WAY_ENV; Title = 'Use the token in GITHUB_TOKEN'; Caption = 'Not set on this PC. You can use another environment variable.'; Enabled = $true },
        @{ Id = $WizardId.WAY_PASTE; Title = 'Paste a token'; Caption = 'Create one on GitHub and paste it here.'; Enabled = $true }
    )
    foreach ($row in $rows) {
        $text = (Read-WizardLabel $w $row.Id) -replace "`r", ''
        $enabled = [TssLive]::IsWindowEnabled((Get-Ui $w $AskPanel $row.Id))
        $selected = Get-Checked $w $AskPanel $row.Id
        Check "$($c.Label): $($row.Title) shows the expected text and state" (
            $text -ceq "$($row.Title)`n$($row.Caption)" -and $enabled -eq $row.Enabled -and $selected -eq ($row.Id -eq $WizardId.WAY_PASTE))
    }
    Save-WizardProof $c $w 'choose-nothing-found'

    # Keep both pinned overrides; only the fake gh now exists at its specified path.
    Copy-Item -LiteralPath $c.FakeGh -Destination (Join-Path $c.Root 'bin\gh.exe')
    Send-WizardKey $w $WizardId.CHECK_AGAIN '{ENTER}'
    [void](Wait-Live { [TssLive]::IsWindowEnabled((Get-Ui $w $AskPanel $WizardId.WAY_GH)) } 'Check again to find the newly available fake GitHub CLI' 8 80)
    Check "$($c.Label): Check again finds the GitHub CLI, leaves Git disabled and keeps Paste selected" (
        ((Read-WizardLabel $w $WizardId.WAY_GH) -replace "`r", '') -ceq "Sign in with the GitHub CLI`nFound on this PC. You approve on GitHub with a code." -and
        -not [TssLive]::IsWindowEnabled((Get-Ui $w $AskPanel $WizardId.WAY_GIT)) -and
        (Get-Checked $w $AskPanel $WizardId.WAY_PASTE) -and (Read-WizardLabel $w $WizardId.STEP) -ceq 'Step 1 of 2')
    Click-Ui $w $AskPanel $WizardId.CANCEL
    Wait-WizardClosed $c
}

function Test-WizardModalPriority($c, [IntPtr]$Window) {
    Wizard-Flag $c 'gh-token-hold'
    if (-not [TssLive]::Foreground($Window)) { throw 'Could not bring the fixture window to the front for Preview.' }
    Click-Ui $Window $UiPanel.Nav $UiId.NavAdd
    $add = Wait-Live { $a = Find-Ask $c.Tray; if ($a -ne [IntPtr]::Zero) { $a } } 'the Add source question' 8 50
    Set-UiText (Get-Ui $add $AskPanel $AskId.Edit) $c.Repo
    Click-Ui $add $AskPanel $AskId.Ok
    $probe = Read-WizardChild $c 'gh-token' 'gh'
    Click-Ui $Window $UiPanel.Nav $UiId.NavAdd
    $another = Wait-Live {
        $a = Find-Ask $c.Tray
        if ($a -ne [IntPtr]::Zero -and (Read-Ui $a $AskPanel $AskId.Heading) -eq 'Add source') { $a }
    } 'the other Add source dialog' 3 50
    Wizard-Flag $c 'gh-token-release' 'fail'
    [void](Wait-Live { (Get-MarkCount $c.Report 'job-source-preview') -gt 0 } 'the first Preview to finish behind the Add source dialog' 6 80)
    Check "$($c.Label): failing foreground Preview does not take over another dialog" (
        $probe.HasExited -and (Find-Ask $c.Tray) -eq $another -and (Find-TokenWizard $c.Tray) -eq [IntPtr]::Zero)
    Click-Ui $another $AskPanel $AskId.Cancel
    [void](Wait-Live { (Find-Ask $c.Tray) -eq [IntPtr]::Zero } 'the second Add source question to close' 5 80)
    Check "$($c.Label): closing the other dialog did not queue a sign-in prompt" ((Find-TokenWizard $c.Tray) -eq [IntPtr]::Zero)
    Clear-WizardFlag $c 'gh-token-hold'

    Wizard-Flag $c 'gh-signed-in'
    Click-Ui $Window $UiPanel.Page $UiId.RetrySource
    [void](Wait-Live { (Read-Ui $Window $UiPanel.Page $UiId.ConfirmSource) -eq 'Add and keep in sync' } 'a successful private preview before adding the first source' 10 80)
    Click-Ui $Window $UiPanel.Page $UiId.ConfirmSource
    $offer = Wait-Live {
        $a = Find-Ask $c.Tray
        if ($a -ne [IntPtr]::Zero -and (Read-Ui $a $AskPanel $AskId.Heading) -eq 'Start with Windows?') { $a }
    } 'the Start with Windows offer after adding the first source' 10 80
    Clear-WizardFlag $c 'gh-signed-in'
    $before = $c.Proxy.Entries().Length
    [void](Invoke-TrayCheck $c.Tray $c.Report 12)
    $new = ($c.Proxy.Entries() | Select-Object -Skip $before) -join ' | '
    Check "$($c.Label): Start with Windows stays on top through a failed tray check" (
        $new -match '-> 404 .*auth=no' -and (Find-Ask $c.Tray) -eq $offer -and (Find-TokenWizard $c.Tray) -eq [IntPtr]::Zero) $new
    Click-Ui $offer $AskPanel $AskId.Cancel
    [void](Wait-Live { (Find-Ask $c.Tray) -eq [IntPtr]::Zero } 'the startup offer to close' 5 80)
    Check "$($c.Label): declining the startup offer does not open a deferred wizard" ((Find-TokenWizard $c.Tray) -eq [IntPtr]::Zero)
}

function Test-TokenWizard {
    Add-Type -AssemblyName System.Windows.Forms
    Use-TestCredentialApi
    $canary = New-SignInCanary
    $wrong = New-SignInCanary
    $variable = New-SignInFixtureVariableName
    $repo = [TssProxy]::SignInRepo
    $tools = New-Env 'token-wizard-tools' $repo -NoBranch
    $methods = [ordered]@{ gh = 'Test-WizardCli'; git = 'Test-WizardGit'; environment = 'Test-WizardEnvironment'; paste = 'Test-WizardPaste' }
    $methods['saved-token'] = 'Test-WizardSavedToken'
    $methods['modal'] = 'Test-WizardModalPriority'
    $methods['window-gates'] = 'Test-WizardWindowGates'
    $methods['nothing-found'] = 'Test-WizardNothingFound'
    try {
        Build-SignInFixtureTools $tools.Root
        foreach ($theme in 'light', 'dark') {
            foreach ($method in $methods.Keys) {
                if ($method -in 'modal', 'saved-token', 'window-gates' -and $theme -eq 'dark') { continue }
                $c = New-Env "token-wizard-$method" $repo -NoBranch
                $c | Add-Member -NotePropertyMembers @{
                    Method = $method; Theme = $theme; Label = "$theme / $method"
                    Canary = $canary; Wrong = $wrong; Variable = $variable
                    Fixture = (Join-Path $c.Root 'fixture')
                    FakeGh = (Join-Path $tools.Root 'bin\gh.exe')
                    Credential = "tiny-skill-sync-test:github-token-$([TssLive]::InstanceTag($c.Home))"
                    Printed = (New-Object 'System.Collections.Generic.List[string]')
                    Children = (New-Object 'System.Collections.Generic.List[Diagnostics.Process]')
                }
                $stdout = $stderr = $null
                try {
                    $c.Proxy = Start-ChaosProxy -SignInCanary $canary
                    New-Item -ItemType Directory -Path $c.Fixture | Out-Null
                    if ($method -ne 'nothing-found') {
                        foreach ($exe in 'gh.exe', 'git.exe') {
                            Copy-Item -LiteralPath (Join-Path $tools.Root "bin\$exe") -Destination (Join-Path $c.Root "bin\$exe")
                        }
                    }
                    if ($method -ne 'modal') {
                        [IO.File]::WriteAllText((Join-Path $c.Home 'startup-offer-seen'), "seen`n")
                    }
                    $savedSource = $method -in 'git', 'environment'
                    if ($savedSource) {
                        $config = @{
                            version = 3; default_interval = '6h'; global = @{ types = @{ plugins = $false } }
                            sources = @(@{ id = 'private-skills'; repo = $repo; branch = ''; path = '' })
                        }
                        [IO.File]::WriteAllText((Join-Path $c.Home 'config.json'), ($config | ConvertTo-Json -Depth 6))
                    }
                    [void][TssScripts.TestCredential]::Delete($c.Credential)
                    $psi = New-SignInFixtureLaunch $c.Root $c.Proxy $canary $variable $theme $c.Report
                    Assert-LiveCopilotEnv $c.Root $psi.EnvironmentVariables
                    if ($psi.EnvironmentVariables['TSS_HOME'] -ne $c.Home -or $psi.EnvironmentVariables['TSS_SKILLS_DIR'] -ne $c.Skills) {
                        throw 'Refusing wizard launch without the isolated credential and skills folders.'
                    }
                    if ($method -eq 'nothing-found') {
                        $psi.EnvironmentVariables.Remove($variable)
                        if ($psi.EnvironmentVariables.ContainsKey('GITHUB_TOKEN') -or $psi.EnvironmentVariables['TSS_NO_SAVED_TOKEN'] -ne '1') {
                            throw 'Nothing found requires an unset default variable and no saved-token lookup.'
                        }
                        foreach ($tool in 'gh', 'git') {
                            $toolPath = Join-Path $c.Root "bin\$tool.exe"
                            if ($psi.EnvironmentVariables["TSS_$($tool.ToUpperInvariant())_EXE"] -ne $toolPath -or (Test-Path -LiteralPath $toolPath)) {
                                throw 'Nothing found requires explicit missing GitHub CLI and Git paths.'
                            }
                        }
                    } else { $psi.EnvironmentVariables.Remove('TSS_NO_SAVED_TOKEN') }
                    $c.Tray = [Diagnostics.Process]::Start($psi)
                    $stdout = $c.Tray.StandardOutput.ReadToEndAsync()
                    $stderr = $c.Tray.StandardError.ReadToEndAsync()
                    if ($savedSource) {
                        [void](Wait-Live { (Get-MarkCount $c.Report 'job-poll') -gt 0 } 'the automatic saved-source poll to fail' 20 100)
                        Check "$($c.Label): an automatic poll fails without opening the wizard" (
                            (Find-TokenWizard $c.Tray) -eq [IntPtr]::Zero -and ($c.Proxy.Entries() -join ' ') -match 'tree -> 404 ')
                        [void](Invoke-TrayCheck $c.Tray $c.Report 12)
                        Check "$($c.Label): tray-only Sync now does not open the wizard" ((Find-TokenWizard $c.Tray) -eq [IntPtr]::Zero)
                    }
                    $win = Open-Window $c.Tray
                    [void](Wait-Live { (Get-MarkCount $c.Report 'job-settings') -gt 0 } 'the starting settings to load' 10 80)
                    [void](Wait-Quiet $c.Report 1 8)
                    & $methods[$method] $c $win
                } catch {
                    $message = $_.Exception.Message
                    Assert-SignInCanaryAbsent -Canary $canary -Text $message
                    Assert-SignInCanaryAbsent -Canary $wrong -Text $message
                    Check "$($c.Label): the sign-in flow ran to the end" $false "$message (line $($_.InvocationInfo.ScriptLineNumber))"
                } finally {
                    try {
                        if ($c.Tray) {
                            $window = Find-LiveWindow $c.Tray.Id $WINDOW_CLASS -Visible
                            if ($window -ne [IntPtr]::Zero) {
                                foreach ($panel in 'Hero', 'Nav', 'Page', 'Head', 'Files', 'Code') { $c.Printed.Add((Read-Panel $window $UiPanel[$panel])) }
                            }
                            Stop-LiveTray $c.Tray
                            if (-not $c.Tray.WaitForExit(5000)) { throw 'The sign-in fixture app did not stop.' }
                            foreach ($capture in $stdout, $stderr) { if ($capture) { $c.Printed.Add($capture.Result) } }
                            $c.Tray.Dispose()
                            $c.Tray = $null
                        }
                        foreach ($child in $c.Children) {
                            if (-not $child.HasExited) { Stop-Process -Id $child.Id -Force; [void]$child.WaitForExit(5000) }
                            $child.Dispose()
                        }
                        if ($c.Proxy) { $c.Proxy.Stop(); $c.Printed.Add(($c.Proxy.Entries() -join "`n")); $c.Proxy = $null }
                        foreach ($secret in $canary, $wrong) {
                            Assert-SignInCanaryAbsent -Canary $secret -Text ($c.Printed.ToArray()) -Files $script:LogPath -Roots $c.Root
                        }
                        Check "$($c.Label): no canary in app text, scenario files, report or proxy log" $true
                    } finally {
                        try { [void][TssScripts.TestCredential]::Delete($c.Credential) } finally { Close-Env $c }
                    }
                }
            }
        }
    } finally { Close-Env $tools }
}

# ---------------------------------------------------------------- destinations

# What a Preview's file list says under a text file's name: how many lines it has, counted as the app counts them
# (text.rs, numbered_lines; page.rs, summary), where a line break at the very end makes no line.
function Get-PreviewSummary([string]$Path) {
    $text = [IO.File]::ReadAllText($Path)
    $n = 0
    if ($text.Length -gt 0) {
        if ($text.EndsWith("`n")) { $text = $text.Substring(0, $text.Length - 1) }
        $n = $text.Split([char]10).Count
    }
    if ($n -eq 0) { 'Empty' } elseif ($n -eq 1) { '1 line' } else { "$n lines" }
}

# Hovers a row that groups the copies of one item (a line per destination) and reads what it paints: the icons that
# appear after its name, and the tip of each, which must be the label naming the copy it acts on. Returns the row, its
# icons (from the row's left edge), their tips and the row's middle on screen; $null when a check failed, so that
# nothing unidentified is clicked.
function Test-GroupedRowHover($c, [IntPtr]$Window, [int]$Id, [string[]]$Labels, [string]$Shot) {
    [void][TssLive]::Foreground($Window)
    if (-not (Wait-Maybe { [TssLive]::CoveredBy($Window) -eq '' } 2)) {
        Check "${Shot}: the row has an unobstructed view" $false ([TssLive]::CoveredBy($Window))
        return $null
    }
    $dpi = [int][TssLive]::GetDpiForWindow($Window)
    $px = { param([int]$Dips) [int][math]::Round($Dips * $dpi / 96) }
    Show-PageControl $Window $Id
    Move-Pointer ([TssLive]::GetDlgItem($Window, $UiPanel.Hero))
    $rowH = Get-Ui $Window $UiPanel.Page $Id
    $focused = [TssLive]::Focused($Window) -eq $rowH
    $wb = ([TssLive]::Bounds($Window)) -split ','
    $away = Save-Shot $Window "$Shot-row-away"
    $at = [TssLive]::Bounds($rowH)
    $rb = $at -split ','
    $cy = [int](([int]$rb[1] + [int]$rb[3]) / 2)
    $w = [int]$rb[2] - [int]$rb[0]; $h = [int]$rb[3] - [int]$rb[1]
    $x = [int]$rb[0] - [int]$wb[0]; $y = [int]$rb[1] - [int]$wb[1]
    [void][TssLive]::SetCursorPos([int]$rb[0] + (& $px 48), $cy) # over the name, before the icons
    $onRow = Save-Shot $Window "$Shot-row-hovered"
    $icons = @(if ($away -and $onRow -and $away.Screen -and $onRow.Screen -and [TssLive]::Bounds($rowH) -eq $at) {
            [TssLive]::NewGlyphs($away.Path, $onRow.Path, $x, $y, $w, $h, (& $px 6))
        })
    $least = [math]::Min(2, $Labels.Count)
    $fits = $icons.Count -ge $least -and $icons.Count -le $Labels.Count
    Check "${Shot}: hovering the row shows its icons after its name" ($fits -and $icons[0] -lt ($w / 2)) "expected $least to $($Labels.Count); new glyph centres: $($icons -join ', ') in $w px; the row had keyboard focus: $focused"
    if (-not $fits) { return $null }
    $tips = @(for ($i = 0; $i -lt $icons.Count; $i++) { if ($i -eq $icons.Count - 1 -and $icons.Count -lt $Labels.Count) { 'More actions' } else { $Labels[$i] } })
    $last = @{ Tip = '' }
    for ($i = 0; $i -lt $icons.Count; $i++) {
        $expected = $tips[$i]
        [void][TssLive]::SetCursorPos([int]$rb[0] + $icons[$i], $cy)
        $tip = Wait-Maybe {
            $t = Find-LiveWindow $c.Tray.Id 'tooltips_class32' -Visible
            if ($t -ne [IntPtr]::Zero) { $last.Tip = [TssLive]::Text($t); if ($last.Tip -ceq $expected) { $last.Tip } }
        } 5 50
        Check "${Shot}: icon $($i + 1) is labeled $expected on hover" ($null -ne $tip) $(if ($tip) { $tip } else { "the last tip read: $($last.Tip)" -replace '[^\x20-\x7E]', '-' })
        if (-not $tip) { return $null } # never click an icon that was not identified
    }
    [pscustomobject]@{ Handle = $rowH; Icons = $icons; Tips = $tips; Left = [int]$rb[0]; Cy = $cy }
}

# One source delivered to Copilot, Claude Code, Codex and a custom folder. Each copy is owned and held on its own: an
# edit to the Codex copy holds only that copy while the others update, a decision about it touches nothing else, and
# turning a destination off deletes nothing there.
function Test-Destinations {
    $c = New-Env 'destinations'
    try {
        $claude = Join-Path $c.Root 'claude-skills'
        $codex = Join-Path $c.Root 'codex-skills'
        $team = Join-Path $c.Root 'team-skills'
        New-Item -ItemType Directory -Force $team | Out-Null
        $same = { param([string]$Dir) @(Compare-WithUpstream $Dir $c.Repo $c.Ref 'skills') }

        $r = Tss $c @('destination', 'add', 'Team library', '--skills', $team)
        $teamId = if ($r.Text -match '(custom-\d+)') { $Matches[1] } else { $null }
        Check 'a custom destination is added with its own ID' ($r.Code -eq 0 -and $teamId) "exit $($r.Code)"
        if (-not $teamId) { throw 'no custom destination ID' }
        $r = Tss $c @('destination', 'claude', 'default', 'skills=on')
        Check 'Claude Code skills can be turned on in Settings' ($r.Code -eq 0) ''
        $r = Tss $c @('destination', $teamId, 'default', 'skills=on')
        Check 'the custom destination can be turned on in Settings' ($r.Code -eq 0) ''
        $r = Tss $c @('destination')
        Check 'tss destination lists Copilot, Claude Code, Codex and Team library' ($r.Code -eq 0 -and $r.Text -match 'Copilot' -and $r.Text -match 'Claude Code' -and $r.Text -match 'Codex' -and $r.Text -match 'Team library') ''

        # ---- The window before the source exists. Settings lists every destination, and neither the Add custom
        # destination pop-up nor a source preview saves or copies anything.
        $settingsFile = Join-Path $c.Home 'config.json'
        $sourcesFile = Join-Path $c.Root 'bin\tiny-skill-sync.sources.json'
        $written = {
            $saved = @($settingsFile, $sourcesFile | ForEach-Object { if (Test-Path -LiteralPath $_) { Get-BlobId $_ } else { '-' } }) -join ','
            "$saved|$(Get-Entries $c.Skills)|$(Get-Entries $claude)|$(Get-Entries $codex)|$(Get-Entries $team)"
        }
        $readRows = { param([IntPtr]$Window, [int]$First) @(for ($i = 0; $i -lt 20; $i++) { $t = Read-Ui $Window $UiPanel.Page ($First + $i); if ($null -eq $t) { break }; $t -replace '\r?\n', ' / ' }) }
        # The average colour of the text a control draws, in a picture of its window, as { R, G, B }; $null when it
        # cannot be told.
        $inkOf = {
            param($Shot, [IntPtr]$Window, [int]$Panel, [int]$Id)
            $h = Find-Ui $Window $Panel $Id
            if (-not $Shot -or -not $Shot.Screen -or $h -eq [IntPtr]::Zero) { return $null }
            $w = [int[]](([TssLive]::Bounds($Window)) -split ',')
            $b = [int[]](([TssLive]::Bounds($h)) -split ',')
            $m = [TssLive]::InkMean($Shot.Path, $b[0] - $w[0], $b[1] - $w[1], $b[2] - $b[0], $b[3] - $b[1])
            if ($m[0] -lt 0) { return $null }
            , $m
        }
        # How much redder than green and blue that colour is. In both themes grey text measures about 0 and the
        # error red 50 or more, so 25 tells them apart.
        $redness = { param($Ink) if ($null -eq $Ink) { $null } else { $Ink[0] - [Math]::Max($Ink[1], $Ink[2]) } }
        [void](Start-Tray $c)
        $win = Open-Window $c.Tray
        Click-Ui $win $UiPanel.Nav $UiId.NavSettings
        [void](Wait-Live { (Find-Ui $win $UiPanel.Page $UiId.DestRow) -ne [IntPtr]::Zero } 'the Destinations list in Settings' 10)
        $destRows = & $readRows $win $UiId.DestRow
        $listed = $destRows -join ' | '
        Check 'Settings lists each destination on its own row: Copilot, Claude Code on, Codex off, Team library on' (
            $destRows.Count -eq 4 -and $destRows[0] -match '^Copilot / .* / Follows type switches$' -and $listed -match 'Claude Code / [^|]* / On by default' -and
            $listed -match 'Codex / [^|]* / Off by default' -and $listed -match 'Team library \(Custom\) / Skills / On by default') $listed
        $pagePane = [TssLive]::GetDlgItem($win, $UiPanel.Page)
        $pageBottom = ([int[]]([TssLive]::Bounds($pagePane) -split ','))[3]
        $lastRow = $UiId.DestRow + $destRows.Count - 1
        for ($i = 0; $i -lt 80 -and ([int[]]([TssLive]::Bounds((Get-Ui $win $UiPanel.Page $lastRow)) -split ','))[3] -gt $pageBottom; $i++) {
            [void][TssLive]::SendMessageW($pagePane, 0x115, [IntPtr]1, [IntPtr]::Zero) # WM_VSCROLL, SB_LINEDOWN
            Start-Sleep -Milliseconds 30
        }
        Start-Sleep -Milliseconds 300
        $pic = Save-Shot $win 'destinations-settings'
        Test-Painted $pic $win 'the Destinations list in Settings' @(@($UiPanel.Page, $UiId.AddDestination), @($UiPanel.Page, $UiId.DestRow), @($UiPanel.Page, $lastRow))
        $before = & $written
        Click-Ui $win $UiPanel.Page $UiId.AddDestination
        $dlg = Wait-Live { $d = Find-LiveWindow $c.Tray.Id $DEST_CLASS -Visible; if ($d -ne [IntPtr]::Zero) { $d } } 'the Add custom destination pop-up' 10
        Check 'Add custom destination opens as a pop-up with a Name box' ($null -ne (Read-Ui $dlg $AskPanel $DestId.Name)) (Read-Ui $dlg $AskPanel $DestId.Heading)
        $addShot = Save-Shot $dlg 'destinations-add-dialog'
        $hint = [string](Read-Ui $dlg $AskPanel $DestId.Status)
        $hintInk = & $inkOf $addShot $dlg $AskPanel $DestId.Status
        $hintRed = & $redness $hintInk
        Check 'the empty pop-up says what to do first in grey, not as an error in red' (
            $hint -ceq 'Enter a name for this destination.' -and $null -ne $hintRed -and $hintRed -lt 25) "$hint (text colour $($hintInk -join ','), redness $hintRed)"
        Click-Ui $dlg $AskPanel $DestId.Cancel
        [void](Wait-Live { (Find-LiveWindow $c.Tray.Id $DEST_CLASS -Visible) -eq [IntPtr]::Zero } 'the pop-up to close' 10)
        Check 'cancelling the pop-up saves nothing' ((& $written) -eq $before) ''

        Click-Ui $win $UiPanel.Nav $UiId.NavAdd
        $ask = Wait-Live { $d = Find-Ask $c.Tray; if ($d -ne [IntPtr]::Zero) { $d } } 'the Add source question' 10
        Set-UiText (Get-Ui $ask $AskPanel $AskId.Edit) (Get-Address $c)
        Click-Ui $ask $AskPanel $AskId.Ok
        [void](Wait-Live { (Read-Ui $win $UiPanel.Page $UiId.ConfirmSource) -eq 'Add and keep in sync' } 'the read-only source preview' 60)
        $previewRows = & $readRows $win $UiId.SourceDestRow
        Check 'the preview lists every destination for this source, each following Settings' ($previewRows.Count -eq 4 -and ($previewRows -join ' | ') -match 'Codex / .* / Follows Settings') ($previewRows -join ' | ')
        [void](Save-Shot $win 'destinations-preview')
        # This source's own choice for Codex, still in the preview: Default follows Settings, On overrides it for this
        # source alone, and Reset to defaults puts it back. The Cancel check below proves none of it was saved.
        $codexAt = [array]::IndexOf([string[]]@($previewRows | ForEach-Object { ($_ -split ' / ')[0] }), 'Codex')
        if ($codexAt -ge 0) {
            Click-Ui $win $UiPanel.Page ($UiId.SourceDestRow + $codexAt)
            [void](Wait-Live { (Read-Ui $win $UiPanel.Page $UiId.SourceDestHeading) -ceq 'Codex' } "the preview's choices for Codex" 10)
            $skillsChoice = { "$(Read-Ui $win $UiPanel.Page $UiId.SourceDestKind)" -replace '\r?\n', ' / ' }
            $wasDefault = & $skillsChoice
            Choose-Ui $win $UiPanel.Page $UiId.SourceDestKind 'On'
            $nowOn = Wait-Maybe { $t = & $skillsChoice; if ($t -match 'on for this source / On$') { $t } } 5
            $resetOn = Wait-Maybe { $h = Find-Ui $win $UiPanel.Page $UiId.SourceDestReset; if ($h -ne [IntPtr]::Zero -and [TssLive]::IsWindowEnabled($h)) { $true } } 5
            Check "the preview offers Codex's Skills as Default (Off), On or Off, and On turns them on for this source alone" (
                $wasDefault -match 'Settings default: Off / Default \(Off\)$' -and $nowOn -and $resetOn) "before: $wasDefault; after: $(& $skillsChoice); Reset to defaults enabled: $([bool]$resetOn)"
            Test-Painted (Save-Shot $win 'destinations-preview-codex') $win "the preview's choices for Codex" @(@($UiPanel.Page, $UiId.SourceDestHeading), @($UiPanel.Page, $UiId.SourceDestKind), @($UiPanel.Page, $UiId.SourceDestReset))
            Click-Ui $win $UiPanel.Page $UiId.SourceDestReset
            $back = Wait-Maybe { $t = & $skillsChoice; if ($t -match 'Settings default: Off / Default \(Off\)$') { $t } } 5
            Click-Ui $win $UiPanel.Page $UiId.SourceDestBack
            $row = Wait-Maybe { $t = Read-Ui $win $UiPanel.Page ($UiId.SourceDestRow + $codexAt); if ($t) { $t -replace '\r?\n', ' / ' } } 5
            Check 'Reset to defaults puts Codex back to following Settings, and Back returns to the Destinations card' ($null -ne $back -and $row -match '^Codex / .* / Follows Settings$') "row: $row"
        } else { Check 'the preview lists Codex' $false ($previewRows -join ' | ') }
        Click-Ui $win $UiPanel.Page $UiId.CancelSource
        [void](Wait-Live { $null -eq (Read-Ui $win $UiPanel.Page $UiId.ConfirmSource) } 'the preview to close')
        Check 'the preview and Cancel save nothing and copy nothing into any destination' ((& $written) -eq $before) ''

        # ---- The destination screens from the keyboard: a destination's page in Settings, its default switch, Esc back
        # to its row, and the custom destination window (Tab, Enter, the Windows folder picker, Cancel, Esc, a rename).
        # The picker is only ever cancelled: Windows remembers its folder and size by program name, which this copy
        # shares with an installed app.
        Add-Type -AssemblyName System.Windows.Forms
        $cfgText = {
            $stream = $null
            try {
                $stream = [IO.File]::Open($settingsFile, [IO.FileMode]::Open, [IO.FileAccess]::Read, ([IO.FileShare]::ReadWrite -bor [IO.FileShare]::Delete))
                (New-Object IO.StreamReader($stream)).ReadToEnd()
            } catch { '' } finally { if ($null -ne $stream) { $stream.Dispose() } }
        }
        $usage = { $p = Get-Process -Id $c.Tray.Id; [pscustomobject]@{ Handles = $p.HandleCount; Threads = $p.Threads.Count; Private = $p.PrivateMemorySize64; Working = $p.WorkingSet64 } }
        # The DLLs loaded in the app, in lower case. The folder picker's Windows code (ExplorerFrame.dll and what it
        # brings) belongs in the picker's own process.
        $modules = { @((Get-Process -Id $c.Tray.Id).Modules | ForEach-Object { $_.ModuleName.ToLowerInvariant() } | Sort-Object -Unique) }
        # What wakes the app: its CPU cycles, I/O operations and page faults, and each thread's context switches.
        $counters = {
            $p = Get-Process -Id $c.Tray.Id
            [uint64]$cy = 0
            [void][TssLive]::QueryProcessCycleTime($p.Handle, [ref]$cy)
            $q = Get-CimInstance -ClassName Win32_PerfRawData_PerfProc_Process -Filter ('IDProcess={0}' -f $c.Tray.Id)
            $t = @{}
            foreach ($x in @(Get-CimInstance -ClassName Win32_PerfRawData_PerfProc_Thread -Filter ('IDProcess={0}' -f $c.Tray.Id))) { $t[[int]$x.IDThread] = [int64]$x.ContextSwitchesPersec }
            [pscustomobject]@{
                Cycles = [int64]$cy; Faults = [int64]$q.PageFaultsPersec; Switches = $t
                Io = [int64]$q.IOReadOperationsPersec + [int64]$q.IOWriteOperationsPersec + [int64]$q.IOOtherOperationsPersec
            }
        }
        # What woke the app between two readings of $counters.
        $woke = {
            param($Before, $After)
            $n = [int64]0
            $busy = 0
            foreach ($thread in $After.Switches.Keys) {
                $d = $After.Switches[$thread] - $(if ($Before.Switches.ContainsKey($thread)) { $Before.Switches[$thread] } else { 0 })
                if ($d -ne 0) { $n += $d; $busy++ }
            }
            [pscustomobject]@{
                Switches = $n; Busy = $busy; Threads = $After.Switches.Count; Cycles = $After.Cycles - $Before.Cycles
                Io = $After.Io - $Before.Io; Faults = $After.Faults - $Before.Faults
            }
        }
        # The app's use 40 s after its window closed, once it is quiet, then what woke it in the next 30 s: what the
        # folder picker leaves behind shows as the difference between an app that opened it and one that never did.
        # Returns the use.
        $closedUsage = {
            param([string]$Who)
            [void](Wait-Maybe { (Find-LiveWindow $c.Tray.Id $WINDOW_CLASS -Visible) -eq [IntPtr]::Zero } 5)
            [void](Wait-Quiet $c.Report 3 60)
            Start-Sleep -Seconds 40
            $u = & $usage
            Note ('40 s after the window closed, {0}: {1} handles, {2} threads, {3:N1} MB private, {4:N1} MB working set' -f $Who, $u.Handles, $u.Threads, ($u.Private / 1MB), ($u.Working / 1MB))
            $before = & $counters
            Start-Sleep -Seconds 30
            $w = & $woke $before (& $counters)
            Note ('then in 30 s idle, {0}: {1} context switches in {2} of {3} threads, {4:N0} CPU cycles, {5} I/O operations, {6} page faults' -f $Who, $w.Switches, $w.Busy, $w.Threads, $w.Cycles, $w.Io, $w.Faults)
            $u
        }
        # Waits until a save has changed the settings file and the app has finished the job that saved it.
        $waitSaved = {
            param([string]$Was, [int]$Plans)
            $ok = $null -ne (Wait-Maybe { (& $cfgText) -cne $Was -and (Get-MarkCount $c.Report 'job-plan') -gt $Plans } 15)
            [void](Wait-Quiet $c.Report 2 20)
            $ok
        }
        # What Windows remembers about its pickers for this program name, as hashes: never what is in it.
        $readMru = {
            param([string]$Leaf)
            $found = New-Object System.Collections.Generic.List[string]
            $key = $null
            try {
                $key = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey("Software\Microsoft\Windows\CurrentVersion\Explorer\ComDlg32\$Leaf", $false)
                if ($null -ne $key) {
                    $sha = [Security.Cryptography.SHA256]::Create()
                    foreach ($n in $key.GetValueNames()) {
                        $v = $key.GetValue($n)
                        if ($v -isnot [byte[]] -or $v.Length -lt 40 -or $v[38] -ne 0 -or $v[39] -ne 0) { continue }
                        if ([Text.Encoding]::Unicode.GetString($v, 0, 38) -ine 'tiny-skill-sync.exe') { continue }
                        $found.Add("$n=" + [BitConverter]::ToString($sha.ComputeHash($v)))
                    }
                    $sha.Dispose()
                }
            } catch { } finally { if ($null -ne $key) { $key.Close() } }
            [pscustomobject]@{ Count = $found.Count; Key = (@($found | Sort-Object) -join ';') }
        }
        $wCodexRow = $UiId.DestRow + 2
        $wTeamRow = $UiId.DestRow + 3
        $wCodexSrc = $UiId.SourceDestRow + 2
        $wTeamSrc = $UiId.SourceDestRow + 3
        $focusId = { param([IntPtr]$Window) [TssLive]::IdOf([TssLive]::Focused($Window)) }
        $openDest = {
            param([int]$Row, [string]$Name)
            [void](Wait-Live { (Find-Ui $win $UiPanel.Page $Row) -ne [IntPtr]::Zero } "the row of $Name" 10)
            Click-Ui $win $UiPanel.Page $Row
            [void](Wait-Live { (Read-Ui $win $UiPanel.Page $UiId.DestHeading) -ceq $Name } "the page of $Name" 10)
            Start-Sleep -Milliseconds 300
        }
        # Esc on the focused control of a destination's page: true once Settings shows with the keyboard on the row.
        $escBack = {
            param([int]$Row)
            if (-not [TssLive]::Foreground($win)) { return $false }
            try { Send-FocusedKeys $win ([TssLive]::Focused($win)) '{ESC}' } catch { return $false }
            $null -ne (Wait-Maybe { $null -eq (Read-Ui $win $UiPanel.Page $UiId.DestHeading) -and (& $focusId $win) -eq $Row } 10)
        }
        # Clicks a default switch: true once the settings file changed and the switch shows the new state.
        $flip = {
            param([int]$Id, [bool]$On)
            $was = & $cfgText
            $plans = Get-MarkCount $c.Report 'job-plan'
            Click-Ui $win $UiPanel.Page $Id
            (& $waitSaved $was $plans) -and (Get-Checked $win $UiPanel.Page $Id) -eq $On
        }
        $waitDest = { Wait-Live { $d = Find-LiveWindow $c.Tray.Id $DEST_CLASS -Visible; if ($d -ne [IntPtr]::Zero) { $d } } 'the custom destination window' 10 }
        $openEdit = {
            [void](Wait-Maybe { [TssLive]::IsWindowEnabled($win) } 5)
            Click-Ui $win $UiPanel.Page $UiId.DestFolders
            $d = & $waitDest
            Start-Sleep -Milliseconds 300
            $d
        }
        $destGone = { $null -ne (Wait-Maybe { (Find-LiveWindow $c.Tray.Id $DEST_CLASS -Visible) -eq [IntPtr]::Zero } 5) }
        # A long page makes its controls only near what it shows, so scroll down from the top until the control is made
        # and wholly in view. True when it is there.
        $reveal = {
            param([int]$Id)
            $pane = [TssLive]::GetDlgItem($win, $UiPanel.Page)
            $bottom = ([int[]]([TssLive]::Bounds($pane) -split ','))[3]
            [void][TssLive]::SendMessageW($pane, 0x115, [IntPtr]6, [IntPtr]::Zero) # WM_VSCROLL, SB_TOP
            for ($i = 0; $i -lt 200; $i++) {
                $h = Find-Ui $win $UiPanel.Page $Id
                if ($h -ne [IntPtr]::Zero -and ([int[]]([TssLive]::Bounds($h) -split ','))[3] -le $bottom) { break }
                [void][TssLive]::SendMessageW($pane, 0x115, [IntPtr]1, [IntPtr]::Zero) # SB_LINEDOWN
                Start-Sleep -Milliseconds 30
            }
            Start-Sleep -Milliseconds 300
            (Find-Ui $win $UiPanel.Page $Id) -ne [IntPtr]::Zero
        }
        # After a failure: cancel a folder picker and close the custom destination window, if either is open.
        $recover = {
            try {
                $p = Find-FolderPicker ([IntPtr]::Zero) $c.Tray.Id
                if ($p -ne [IntPtr]::Zero) { [void](Close-FolderPicker $p) }
                $d = Find-LiveWindow $c.Tray.Id $DEST_CLASS -Visible
                if ($d -ne [IntPtr]::Zero) { [void][TssLive]::PostMessageW($d, $WM_CLOSE, [IntPtr]::Zero, [IntPtr]::Zero); [void](& $destGone) }
            } catch { Note "could not close the destination windows: $($_.Exception.Message)" }
        }

        $wPart = 'the destination screens from the keyboard'
        $wReadings = $null
        try {
            Click-Ui $win $UiPanel.Nav $UiId.NavSettings
            & $openDest $wCodexRow 'Codex'
            [void][TssLive]::Foreground($win)
            $wKinds = @(for ($k = 0; $k -lt 4; $k++) { [string](Read-Ui $win $UiPanel.Page ($UiId.DestKind + $k)) })
            Check 'the Codex page offers a default only for Skills, off, and says the other types are not available' (
                $wKinds[0] -ceq 'Default sync for Skills: Off' -and -not (Get-Checked $win $UiPanel.Page $UiId.DestKind) -and
                @($wKinds[1..3] | Where-Object { $_ -match 'not available$' }).Count -eq 3) (($wKinds -join ' | ') -replace '[^\x20-\x7E]', '-')
            $wFolder = [string](Read-Ui $win $UiPanel.Page $UiId.DestFoldersText) -replace '[\s\u200B]', ''
            Check 'the Codex page names the folder it delivers to' ($wFolder -ieq (('Skills:' + $codex) -replace '[\s\u200B]', '')) $wFolder
            Check 'opening a destination page puts the keyboard on Back' ((& $focusId $win) -eq $UiId.DestBack) "focus on $(& $focusId $win)"
            $wShot = Save-Shot $win 'destinations-codex'
            Test-Painted $wShot $win 'the Codex page' @(@($UiPanel.Page, $UiId.DestBack), @($UiPanel.Page, $UiId.DestHeading), @($UiPanel.Page, $UiId.DestKind))
            Test-Layout $win 'the Codex page'

            Check 'turning Codex Skills on by default saves at once' (& $flip $UiId.DestKind $true) (Read-Ui $win $UiPanel.Page $UiId.DestKind)
            $r = Tss $c @('destination', 'codex')
            Check 'the command line agrees that Codex Skills are on by default' ($r.Code -eq 0 -and $r.Text -match 'Skills: on by default') "exit $($r.Code)"
            Check 'Esc goes back to Settings with the keyboard on the Codex row' (& $escBack $wCodexRow) "focus on $(& $focusId $win)"
            & $openDest $wCodexRow 'Codex'
            Check 'turning it off again saves at once' (& $flip $UiId.DestKind $false) (Read-Ui $win $UiPanel.Page $UiId.DestKind)
            $r = Tss $c @('destination', 'codex')
            Check 'the command line agrees that Codex Skills are off by default' ($r.Code -eq 0 -and $r.Text -match 'Skills: off by default') "exit $($r.Code)"
            Check 'Esc goes back to the Codex row a second time' (& $escBack $wCodexRow) "focus on $(& $focusId $win)"

            & $openDest $wTeamRow 'Team library'
            $wBase = & $usage
            $wPidl = & $readMru 'LastVisitedPidlMRU'
            $wSize = & $readMru 'CIDSizeMRU'
            $wCfg = & $cfgText
            $wSame = & $written
            $wDlg = & $openEdit
            $wPath = [string](Read-Ui $wDlg $AskPanel $DestId.SkillsPath)
            $wHead = [string](Read-Ui $wDlg $AskPanel $DestId.Heading)
            $wOk = [string](Read-Ui $wDlg $AskPanel $DestId.Ok)
            Check 'Folders... opens the edit window filled in: the name, the Skills folder, its switch on, and Save' (
                $wHead -ceq 'Edit custom destination' -and (Read-Ui $wDlg $AskPanel $DestId.Name) -ceq 'Team library' -and $wPath -ieq $team -and
                (Get-Checked $wDlg $AskPanel $DestId.SkillsSwitch) -and $wOk -ceq 'Save') "$wHead / $wPath / $wOk"
            Check 'the edit window opens with the keyboard in the Name box' ((& $focusId $wDlg) -eq $DestId.Name) "focus on $(& $focusId $wDlg)"
            $wShot = Save-Shot $wDlg 'destinations-custom-edit'
            Test-Painted $wShot $wDlg 'the edit window' @(@($AskPanel, $DestId.Name), @($AskPanel, $DestId.SkillsPath), @($AskPanel, $DestId.SkillsSwitch), @($AskPanel, $DestId.Ok))
            Test-Layout $wDlg 'the edit window'
            Test-TabOrder $wDlg 'the edit window'

            # Tab from Name must visit what the window draws, in the order it draws it, and come back to Name.
            $wTabs = @(Get-Layout ([TssLive]::GetDlgItem($wDlg, $AskPanel)) | Where-Object { $_.Tab -and $_.Shown -and $_.On } | ForEach-Object { $_.Id })
            $wAt = -1
            for ($k = 0; $k -lt $wTabs.Count; $k++) { if ($wTabs[$k] -eq $DestId.Name) { $wAt = $k; break } }
            $wOrder = if ($wAt -le 0) { $wTabs } else { @($wTabs[$wAt..($wTabs.Count - 1)]) + @($wTabs[0..($wAt - 1)]) }
            [void](Focus-WizardControl $wDlg $DestId.Name)
            $wWalk = New-Object System.Collections.Generic.List[int]
            $wWalk.Add((& $focusId $wDlg))
            for ($k = 0; $k -lt 12; $k++) {
                Send-FocusedKeys $wDlg ([TssLive]::Focused($wDlg)) '{TAB}'
                Start-Sleep -Milliseconds 80
                $wId = & $focusId $wDlg
                if ($wId -eq $DestId.Name) { break }
                $wWalk.Add($wId)
            }
            Check 'Tab goes through the edit window in the order it is drawn and comes back to Name' (($wWalk -join ' ') -ceq ($wOrder -join ' ')) "Tab: $($wWalk -join ' '); drawn: $($wOrder -join ' ')"

            $wWas = & $cfgText
            Send-WizardKey $wDlg $DestId.SkillsSwitch '{ENTER}'
            $wFlipped = Wait-Maybe { -not (Get-Checked $wDlg $AskPanel $DestId.SkillsSwitch) } 3
            Check 'Enter on a switch flips only the switch: the window stays open and nothing is saved' ($null -ne $wFlipped -and [TssLive]::Shown($wDlg) -and (& $cfgText) -ceq $wWas) "shown: $([TssLive]::Shown($wDlg))"
            Send-WizardKey $wDlg $DestId.SkillsSwitch '{ENTER}'
            Check 'Enter again turns it back on' ($null -ne (Wait-Maybe { Get-Checked $wDlg $AskPanel $DestId.SkillsSwitch } 3)) ''

            $wReadings = New-Object System.Collections.Generic.List[object]
            $wClosedAt = Get-Date
            $wOwned = $true
            $wApart = 0
            $wFront = 0
            $wEnded = 0
            $wBack = 0
            $wAfter = New-Object System.Collections.Generic.List[string]
            $wOpen = $null
            $wShownMs = New-Object System.Collections.Generic.List[long]
            $wFirst = & $usage
            $wModsBefore = & $modules
            for ($k = 0; $k -lt 3; $k++) {
                # How long the user waits for the picker: from Enter on Choose folder until it shows over the window.
                $wKey = Focus-WizardControl $wDlg $DestId.SkillsPick
                $wSw = [Diagnostics.Stopwatch]::StartNew()
                Send-FocusedKeys $wDlg $wKey '{ENTER}'
                while ([TssLive]::Owned($wDlg, '#32770').Length -eq 0 -and $wSw.ElapsedMilliseconds -lt 15000) { Start-Sleep -Milliseconds 15 }
                $wShownMs.Add($wSw.ElapsedMilliseconds)
                $wPick = Wait-FolderPicker $wDlg $c.Tray.Id
                if ($wPick -eq [IntPtr]::Zero) { break }
                if ([TssLive]::OwnerOf($wPick) -ne $wDlg) { $wOwned = $false }
                if ([TssLive]::GetForegroundWindow() -eq $wPick) { $wFront++ }
                $wHelperId = [int][TssLive]::ProcessOf($wPick)
                $wHelper = $null
                if ($wHelperId -ne $c.Tray.Id -and @(Get-PickerHelpers $c.Tray.Id) -contains $wHelperId) {
                    $wApart++
                    # An open handle keeps the exit code readable once the helper has ended.
                    try { $wHelper = Get-Process -Id $wHelperId -ErrorAction Stop; [void]$wHelper.Handle } catch { $wHelper = $null }
                }
                if ($k -eq 2) {
                    $wA = & $counters
                    Start-Sleep -Seconds 3
                    $wOpen = & $woke $wA (& $counters)
                }
                $wClosed = Close-FolderPicker $wPick
                $wClosedAt = Get-Date
                if (-not $wClosed) { break }
                if ($null -ne $wHelper -and $wHelper.WaitForExit(5000) -and $wHelper.ExitCode -eq 1) { $wEnded++ }
                [void](Wait-Maybe { [TssLive]::IsWindowEnabled($wDlg) -and [TssLive]::Shown($wDlg) } 5)
                # Windows gives the window back the foreground and the keyboard a moment after the helper has gone.
                [void](Wait-Maybe { [TssLive]::GetForegroundWindow() -eq $wDlg -and (& $focusId $wDlg) -eq $DestId.SkillsPick } 3 50)
                $wInFront = [TssLive]::GetForegroundWindow() -eq $wDlg
                $wKeys = & $focusId $wDlg
                if ($wInFront -and $wKeys -eq $DestId.SkillsPick) { $wBack++ }
                $wAfter.Add(('{0} in front, keyboard on {1}' -f $(if ($wInFront) { 'edit window' } else { 'another window' }), $wKeys))
                $wPause = 1500 - ((Get-Date) - $wClosedAt).TotalMilliseconds
                if ($wPause -gt 0) { Start-Sleep -Milliseconds ([int]$wPause) }
                $wReadings.Add((& $usage))
            }
            Check 'Enter on Choose folder opens the Windows folder picker over the edit window, and Cancel closes it, three times' ($wReadings.Count -eq 3 -and $wOwned) "$($wReadings.Count) of 3; owned by the edit window: $wOwned"
            Check 'the picker runs in a helper process the app started, and comes to the front' ($wApart -eq 3 -and $wFront -eq 3) "$wApart of 3 in a helper; $wFront of 3 in front"
            Check 'each helper ends as soon as its picker is cancelled' ($wEnded -eq 3) "$wEnded of 3 ended within 5 s, reporting a cancel"
            Check 'after each picker closes, the edit window is in front with the keyboard back on Choose folder' ($wBack -eq 3) ('{0} (Choose folder is {1})' -f ($wAfter -join '; '), $DestId.SkillsPick)
            if ($null -ne $wOpen) {
                Note ('while the third picker was open, in 3 s: the app had {0} context switches in {1} of {2} threads and {3:N0} CPU cycles' -f $wOpen.Switches, $wOpen.Busy, $wOpen.Threads, $wOpen.Cycles)
            }
            if ($wShownMs.Count -gt 0) { Note ('the folder picker showed {0} ms after Enter on Choose folder' -f ($wShownMs -join ', ')) }
            Check 'cancelling the picker changes neither the folder shown nor the settings' ((Read-Ui $wDlg $AskPanel $DestId.SkillsPath) -ceq $wPath -and (& $cfgText) -ceq $wWas) ''
            if ($wReadings.Count -eq 3) {
                $wModsAfter = & $modules
                $wNewMods = @($wModsAfter | Where-Object { $wModsBefore -notcontains $_ })
                Check "the picker's Windows code never loads into the app" ($wModsAfter -notcontains 'explorerframe.dll') $(if ($wNewMods.Count) { 'loaded meanwhile: ' + ($wNewMods -join ', ') } else { 'nothing new loaded' })
                $wGrowH = $wReadings[2].Handles - $wFirst.Handles
                $wGrowT = $wReadings[2].Threads - $wFirst.Threads
                $wGrowMb = ($wReadings[2].Private - $wFirst.Private) / 1MB
                Check 'using the picker three times leaves the app as it was' ($wGrowH -le 30 -and $wGrowT -le 3 -and $wGrowMb -le 1) ('{0:+0;-0;0} handles, {1:+0;-0;0} threads, {2:+0.0;-0.0;0.0} MB private, 1.5 s after the third picker closed' -f $wGrowH, $wGrowT, $wGrowMb)
            }

            Set-UiText (Get-Ui $wDlg $AskPanel $DestId.Name) 'Changed name'
            Send-WizardKey $wDlg $DestId.Cancel '{ENTER}'
            Check 'Enter on Cancel closes the window and saves nothing' ((& $destGone) -and (& $cfgText) -ceq $wCfg -and (Read-Ui $win $UiPanel.Page $UiId.DestHeading) -ceq 'Team library') ''

            $wDlg = & $openEdit
            Set-UiText (Get-Ui $wDlg $AskPanel $DestId.Name) 'Changed name'
            Send-WizardKey $wDlg $DestId.Name '{ESC}'
            $wGone = & $destGone
            Check 'Esc closes the edit window and saves nothing' ($wGone -and (& $cfgText) -ceq $wCfg) ''
            if (-not $wGone) { & $recover }

            $wDlg = & $openEdit
            $wWas = & $cfgText
            $wPlans = Get-MarkCount $c.Report 'job-plan'
            Set-UiText (Get-Ui $wDlg $AskPanel $DestId.Name) 'Team library 2'
            Send-WizardKey $wDlg $DestId.Name '{ENTER}'
            $wGone = & $destGone
            $wSaved = & $waitSaved $wWas $wPlans
            $wNamed = Wait-Maybe { (Read-Ui $win $UiPanel.Page $UiId.DestHeading) -ceq 'Team library 2' } 10
            $r = Tss $c @('destination', $teamId)
            Check 'Enter in the Name box saves a new name, shown on the page and by the command line' ($wGone -and $wSaved -and $null -ne $wNamed -and $r.Text -match "(?m)^Team library 2 \[$teamId\]\s*$") "page: $(Read-Ui $win $UiPanel.Page $UiId.DestHeading)"

            $wDlg = & $openEdit
            $wWas = & $cfgText
            $wPlans = Get-MarkCount $c.Report 'job-plan'
            Set-UiText (Get-Ui $wDlg $AskPanel $DestId.Name) 'Team library'
            Click-Ui $wDlg $AskPanel $DestId.Ok
            $wGone = & $destGone
            $wSaved = & $waitSaved $wWas $wPlans
            $wNow = & $cfgText
            $wHow = if ($wNow -ceq $wCfg) { 'byte for byte' } else {
                try { if (($wNow | ConvertFrom-Json | ConvertTo-Json -Depth 30 -Compress) -ceq ($wCfg | ConvertFrom-Json | ConvertTo-Json -Depth 30 -Compress)) { 'the same settings, written differently' } else { '' } } catch { '' }
            }
            Check 'renaming it back restores the settings' ($wGone -and $wSaved -and $wHow) $(if ($wHow) { $wHow } else { 'the settings differ' })
            Check 'none of this copied anything into a folder' ((((& $written) -split '\|', 2)[1]) -eq (($wSame -split '\|', 2)[1])) ''

            $wLeft = 30 - ((Get-Date) - $wClosedAt).TotalSeconds
            if ($wLeft -gt 0) { Start-Sleep -Milliseconds ([int]($wLeft * 1000)) }
            $wLate = & $usage
            Note ('the app before the picker, then 30 s after it last closed: {0} -> {1} handles, {2} -> {3} threads, {4:N1} -> {5:N1} MB private' -f $wBase.Handles, $wLate.Handles, $wBase.Threads, $wLate.Threads, ($wBase.Private / 1MB), ($wLate.Private / 1MB))
            $wPidl2 = & $readMru 'LastVisitedPidlMRU'
            $wSize2 = & $readMru 'CIDSizeMRU'
            Check "cancelling the picker left Windows' last chosen folder for this program unchanged" ($wPidl2.Key -ceq $wPidl.Key) "$($wPidl.Count) -> $($wPidl2.Count) entries"
            Note ("Windows' remembered picker size for this program: {0} ({1} -> {2} entries)" -f $(if ($wSize2.Key -ceq $wSize.Key) { 'unchanged' } else { 'changed' }), $wSize.Count, $wSize2.Count)
            Check 'Esc from the Team library page goes back to its row' (& $escBack $wTeamRow) "focus on $(& $focusId $win)"
        } catch {
            Check "$wPart ran to the end" $false "$($_.Exception.Message) at line $($_.InvocationInfo.ScriptLineNumber)"
            & $recover
        }
        Close-Window $c.Tray
        $wOpenedIdle = $null
        if ($wReadings.Count -gt 0) { $wOpenedIdle = & $closedUsage 'the app that opened the folder picker' }

        # ---- Quit from the tray while the folder picker is open: the picker closes, its helper ends, the app quits and
        # nothing is saved.
        $wPart = 'Quit while the folder picker is open'
        try {
            $win = Open-Window $c.Tray
            Click-Ui $win $UiPanel.Nav $UiId.NavSettings
            & $openDest $wTeamRow 'Team library'
            $wCfg = & $cfgText
            $wDlg = & $openEdit
            Send-WizardKey $wDlg $DestId.SkillsPick '{ENTER}'
            $wPick = Wait-FolderPicker $wDlg $c.Tray.Id
            if ($wPick -eq [IntPtr]::Zero) { throw 'the folder picker did not show' }
            $wHelper = Get-Process -Id ([int][TssLive]::ProcessOf($wPick))
            [void]$wHelper.Handle
            Send-LiveCommand $c.Tray $CMD_QUIT
            $wQuit = $c.Tray.WaitForExit(10000)
            $wHelperGone = $wHelper.WaitForExit(5000)
            Check 'Quit while the picker is open closes the picker, ends its helper and quits, saving nothing' (
                $wQuit -and $wHelperGone -and -not [TssLive]::IsWindow($wPick) -and (& $cfgText) -ceq $wCfg) "app quit: $wQuit; helper ended: $wHelperGone"
        } catch {
            Check "$wPart ran to the end" $false "$($_.Exception.Message) at line $($_.InvocationInfo.ScriptLineNumber)"
            & $recover
        }
        Stop-LiveTray $c.Tray
        $c.Tray = $null

        # ---- A custom destination whose folder cannot be used: tss, its row in Settings, its page and its edit window
        # all say why, in the same words, and it can still be edited and removed. Remove asks first and deletes nothing.
        $wPart = 'a custom destination with a problem'
        $bDir = Join-Path $c.Root 'broken-skills'
        $bId = $null
        try {
            $r = Tss $c @('destination', 'add', 'Broken folder', '--skills', $bDir)
            $bId = if ($r.Text -match '(custom-\d+)') { $Matches[1] } else { $null }
            if ($r.Code -ne 0 -or -not $bId) { throw "tss destination add exited $($r.Code)" }
            # A file where its folder should be: the app cannot use that folder.
            if (Test-Path -LiteralPath $bDir -PathType Container) { Remove-Item -LiteralPath $bDir -Recurse -Force }
            [IO.File]::WriteAllText($bDir, 'not a folder')
            $r = Tss $c @('destination', $bId)
            $bProblem = if ($r.Text -match '(?m)^  Problem: (.+?)\r?$') { $Matches[1] } else { '' }
            Check 'tss destination says why the folder of a custom destination cannot be used' ($bProblem -match 'broken-skills\) cannot be checked: ') $bProblem
            [void](Start-Tray $c)
            $win = Open-Window $c.Tray
            Click-Ui $win $UiPanel.Nav $UiId.NavSettings
            # The row shows the destination at once, and its problem once the app has looked at its folders.
            $bExpect = "Broken folder (Custom) / $bProblem / Off by default"
            $bAt = Wait-Maybe { $i = [array]::IndexOf([string[]]@(& $readRows $win $UiId.DestRow), $bExpect); if ($i -ge 0) { "$i" } } 15
            Check 'Settings shows the problem in place of what the destination receives, and it stays off by default' ($null -ne $bAt) ((& $readRows $win $UiId.DestRow) -join ' | ')
            if ($null -eq $bAt) { throw 'the row of Broken folder never showed its problem' }
            $bRow = $UiId.DestRow + [int]$bAt
            [void](& $reveal $bRow)
            Test-Painted (Save-Shot $win 'destinations-problem-settings') $win 'a destination with a problem in Settings' (, @($UiPanel.Page, $bRow))

            & $openDest $bRow 'Broken folder'
            $bPage = [string](Wait-Maybe { Read-Ui $win $UiPanel.Page $UiId.DestProblem } 5)
            Check "the destination's page says the same at its top" (($bPage -replace '[\s\u200B]', '') -ceq ($bProblem -replace '[\s\u200B]', '')) $bPage
            Test-Painted (Save-Shot $win 'destinations-problem-page') $win "the page of a destination with a problem" @(@($UiPanel.Page, $UiId.DestHeading), @($UiPanel.Page, $UiId.DestProblem))

            $bCfg = & $cfgText
            [void](& $reveal $UiId.DestFolders)
            $bDlg = & $openEdit
            $bStatus = [string](Read-Ui $bDlg $AskPanel $DestId.Status)
            $bSave = Find-Ui $bDlg $AskPanel $DestId.Ok
            $bShot = Save-Shot $bDlg 'destinations-problem-edit'
            $bInk = & $inkOf $bShot $bDlg $AskPanel $DestId.Status
            $bRed = & $redness $bInk
            Check 'its edit window opens showing the problem in red, with Save still enabled' (
                ($bStatus -replace '[\s\u200B]', '') -ceq ($bProblem -replace '[\s\u200B]', '') -and $bSave -ne [IntPtr]::Zero -and [TssLive]::IsWindowEnabled($bSave) -and
                $null -ne $bRed -and $bRed -ge 25) "$bStatus (text colour $($bInk -join ','), redness $bRed; Save enabled: $($bSave -ne [IntPtr]::Zero -and [TssLive]::IsWindowEnabled($bSave)))"
            Test-Painted $bShot $bDlg 'the edit window of a destination with a problem' @(@($AskPanel, $DestId.Status), @($AskPanel, $DestId.Ok))
            Test-Layout $bDlg 'the edit window of a destination with a problem'
            Click-Ui $bDlg $AskPanel $DestId.Cancel
            Check 'Cancel closes it and saves nothing' ((& $destGone) -and (& $cfgText) -ceq $bCfg) ''

            [void](& $reveal $UiId.RemoveDestination)
            $bWas = & $cfgText
            $bPlans = Get-MarkCount $c.Report 'job-plan'
            Click-Ui $win $UiPanel.Page $UiId.RemoveDestination
            $bAsk = Wait-Live { $d = Find-Ask $c.Tray; if ($d -ne [IntPtr]::Zero) { $d } } 'the question before Remove' 10
            $bAsked = @($AskId.Heading, $AskId.Text, $AskId.Ok | ForEach-Object { "$(Read-Ui $bAsk $AskPanel $_)" -replace '\s+', ' ' }) -join ' / '
            Check 'Remove destination asks first, and says that files already copied there stay' ($bAsked -ceq 'Remove Broken folder? / Files already copied there stay where they are. / Remove') $bAsked
            [void](Save-Shot $bAsk 'destinations-remove-question')
            Click-Ui $bAsk $AskPanel $AskId.Ok
            [void](Wait-Maybe { (Find-Ask $c.Tray) -eq [IntPtr]::Zero } 5)
            $bSaved = & $waitSaved $bWas $bPlans
            $bBack = Wait-Maybe { $null -eq (Read-Ui $win $UiPanel.Page $UiId.DestHeading) -and (& $focusId $win) -eq $UiId.AddDestination } 10
            $bLeft = @(& $readRows $win $UiId.DestRow)
            $r = Tss $c @('destination')
            Check 'Remove takes the destination out of Settings and the settings file, and puts the keyboard on Add custom destination' (
                $bSaved -and $null -ne $bBack -and -not ($bLeft -match '^Broken folder') -and $r.Text -notmatch 'Broken folder' -and $r.Text -notmatch "\[$bId\]") (
                'rows: {0}; keyboard on {1}' -f ($bLeft -join ' | '), (& $focusId $win))
            Check 'Remove deletes nothing' ((Test-Path -LiteralPath $bDir -PathType Leaf) -and [IO.File]::ReadAllText($bDir) -ceq 'not a folder') ''
        } catch {
            Check "$wPart ran to the end" $false "$($_.Exception.Message) at line $($_.InvocationInfo.ScriptLineNumber)"
            & $recover
            if ($null -ne $c.Tray) {
                $a = Find-Ask $c.Tray
                if ($a -ne [IntPtr]::Zero) { [void][TssLive]::PostMessageW($a, $WM_CLOSE, [IntPtr]::Zero, [IntPtr]::Zero) }
            }
        }
        if ($null -ne $c.Tray) {
            Close-Window $c.Tray
            Stop-LiveTray $c.Tray
            $c.Tray = $null
        }
        if ($bId -and (Tss $c @('destination')).Text -match "\[$bId\]") { [void](Tss $c @('destination', 'remove', $bId)) }
        Remove-Item -LiteralPath $bDir -Force -ErrorAction SilentlyContinue

        # Put back what the keyboard checks changed, in case they stopped half way.
        $r = Tss $c @('destination', 'codex', 'default', 'skills=default')
        Check 'Codex Skills go back to the built-in default (off)' ($r.Code -eq 0) "exit $($r.Code)"
        $r = Tss $c @('destination', $teamId)
        if ($r.Text -notmatch "(?m)^Team library \[$teamId\]") { [void](Tss $c @('destination', $teamId, 'rename', 'Team library')) }

        Start-Installed $c
        foreach ($d in @(@{ Name = 'Claude Code'; Dir = $claude }, @{ Name = 'Team library'; Dir = $team })) {
            [void](Wait-Live { Test-Path -LiteralPath (Join-Path $d.Dir 'alpha\scripts\hello.ps1') } "the first install into $($d.Name)" 60)
        }
        Wait-Settled $c
        foreach ($d in @(@{ Name = 'Copilot'; Dir = $c.Skills }, @{ Name = 'Claude Code'; Dir = $claude }, @{ Name = 'Team library'; Dir = $team })) {
            $diff = & $same $d.Dir
            Check "$($d.Name) received exactly the skills on GitHub" ($diff.Count -eq 0) ($diff -join '; ')
        }
        Check 'Codex is off by default and received nothing' ((Get-Entries $codex) -eq '') (Get-Entries $codex)
        Check 'no work folder or record lands inside a destination folder' ((Get-Entries $claude) -eq 'alpha,beta,gamma' -and (Get-Entries $team) -eq 'alpha,beta,gamma') "claude: $(Get-Entries $claude); team: $(Get-Entries $team)"

        # ---- A destination switch pressed while a check runs is refused: the switch stays off and nothing is saved.
        $wPart = 'a destination switch during a check'
        $wCfg = $null
        try {
            $win = Open-Window $c.Tray
            Click-Ui $win $UiPanel.Nav $UiId.NavSettings
            & $openDest $wCodexRow 'Codex'
            [void](Wait-Quiet $c.Report 3 60)
            $wCfg = & $cfgText
            $wChecks = Get-MarkCount $c.Report 'job-check'
            $wHeroBefore = Read-Hero $win
            $wSwitch = Get-Ui $win $UiPanel.Page $UiId.DestKind
            # The tray and the window share one thread, which takes posted messages in order: the check is queued
            # before the click arrives.
            Send-LiveCommand $c.Tray $CMD_CHECK
            [void][TssLive]::PostMessageW($wSwitch, $BM_CLICK, [IntPtr]::Zero, [IntPtr]::Zero)
            Start-Sleep -Milliseconds 400
            $wHero = Read-Hero $win
            $wOnDuring = Get-Checked $win $UiPanel.Page $UiId.DestKind
            $wEnabled = [TssLive]::IsWindowEnabled((Find-Ui $win $UiPanel.Page $UiId.DestKind))
            [void](Save-Shot $win 'destinations-refused-during-check')
            [void](Wait-Live { (Get-MarkCount $c.Report 'job-check') -gt $wChecks } 'the check to finish' 120)
            [void](Wait-Quiet $c.Report 3 60)
            $wAsk = Find-Ask $c.Tray
            if ($wAsk -ne [IntPtr]::Zero) {
                Note "a question showed after the refused switch: $(Read-Panel $wAsk $AskPanel)"
                [void][TssLive]::PostMessageW($wAsk, $WM_CLOSE, [IntPtr]::Zero, [IntPtr]::Zero)
            }
            $wOnAfter = Get-Checked $win $UiPanel.Page $UiId.DestKind
            $r = Tss $c @('destination', 'codex')
            Check 'a destination switch pressed while a check runs is refused: it stays off and nothing is saved' (
                -not $wOnDuring -and -not $wOnAfter -and (& $cfgText) -ceq $wCfg -and $r.Text -match 'Skills: off by default') "during: $wOnDuring; after: $wOnAfter"
            Note (("during the check the switch was {0}; the heading read '{1} / {2}' (before: '{3} / {4}')" -f $(if ($wEnabled) { 'enabled' } else { 'disabled' }), $wHero.Title, $wHero.Sub, $wHeroBefore.Title, $wHeroBefore.Sub) -replace '[^\x20-\x7E]', '-')
        } catch {
            Check "$wPart ran to the end" $false "$($_.Exception.Message) at line $($_.InvocationInfo.ScriptLineNumber)"
        }
        if ($null -eq $wCfg -or (& $cfgText) -cne $wCfg) {
            $r = Tss $c @('destination', 'codex', 'default', 'skills=default')
            Check 'Codex Skills go back to the built-in default after the check' ($r.Code -eq 0) "exit $($r.Code)"
        }

        # ---- The destination screens in the smallest window the app allows (640 by 480): the Codex page, the
        # Destinations list in Settings and a source's Destinations card, each drawn whole with nothing over anything.
        $wPart = 'the destination screens in the smallest window'
        $wWide = $null
        try {
            $win = Open-Window $c.Tray
            if ((Read-Ui $win $UiPanel.Page $UiId.DestHeading) -cne 'Codex') {
                Click-Ui $win $UiPanel.Nav $UiId.NavSettings
                & $openDest $wCodexRow 'Codex'
            }
            $wDpi = [int][TssLive]::GetDpiForWindow($win)
            if ($wDpi -le 0) { throw "the window's DPI is $wDpi" }
            $wWide = [TssLive]::Bounds($win)
            $wB = [int[]]($wWide -split ',')
            $wC = [int[]](([TssLive]::Client($win)) -split ',')
            $wW = [int](640 * $wDpi / 96)
            $wH = [int](480 * $wDpi / 96)
            [void][TssLive]::SetWindowPos($win, [IntPtr]::Zero, 0, 0, $wW + ($wB[2] - $wB[0] - $wC[0]), $wH + ($wB[3] - $wB[1] - $wC[1]), 0x16)
            [void][TssLive]::PostMessageW($win, $WM_EXITSIZEMOVE, [IntPtr]::Zero, [IntPtr]::Zero)
            Start-Sleep -Milliseconds 600
            $wNow = [int[]](([TssLive]::Client($win)) -split ',')
            Check 'the window goes down to its smallest size, 640 by 480' ([math]::Abs($wNow[0] - $wW) -le 1 -and [math]::Abs($wNow[1] - $wH) -le 1) ('client {0} x {1} px, expected {2} x {3} px at {4} DPI ({5}%)' -f $wNow[0], $wNow[1], $wW, $wH, $wDpi, ([int]($wDpi * 100 / 96)))
            $wShot = Save-Shot $win 'destinations-codex-narrow'
            Test-Painted $wShot $win 'the Codex page in the smallest window' @(@($UiPanel.Page, $UiId.DestBack), @($UiPanel.Page, $UiId.DestHeading), @($UiPanel.Page, $UiId.DestKind))
            Test-Layout $win 'the Codex page in the smallest window'
            if (& $reveal $UiId.DestFoldersText) {
                $wShot = Save-Shot $win 'destinations-codex-narrow-folder'
                Test-Painted $wShot $win 'the Codex folder line in the smallest window' @(, @($UiPanel.Page, $UiId.DestFoldersText))
            } else { Check 'the Codex page in the smallest window shows its folder line' $false '' }
            Check 'Esc from the Codex page in the smallest window goes back to its row' (& $escBack $wCodexRow) "focus on $(& $focusId $win)"
            if (& $reveal $wTeamRow) {
                $wShot = Save-Shot $win 'destinations-settings-narrow'
                Test-Painted $wShot $win 'the Destinations list in the smallest window' @(, @($UiPanel.Page, $wTeamRow))
                Test-Layout $win 'Settings in the smallest window'
            } else { Check 'Settings in the smallest window shows the Team library row' $false '' }
            Open-Repo $win 0
            Expand-SourceSections $win
            if (& $reveal $wTeamSrc) {
                $wShot = Save-Shot $win 'destinations-source-card-narrow'
                Test-Painted $wShot $win "a source's Destinations card in the smallest window" @(@($UiPanel.Page, $wCodexSrc), @($UiPanel.Page, $wTeamSrc))
                Test-Layout $win "a source's page in the smallest window"
            } else { Check "a source's page in the smallest window shows its Destinations card" $false '' }
        } catch {
            Check "$wPart ran to the end" $false "$($_.Exception.Message) at line $($_.InvocationInfo.ScriptLineNumber)"
        } finally {
            if ($wWide) {
                $wB = [int[]]($wWide -split ',')
                [void][TssLive]::SetWindowPos($win, [IntPtr]::Zero, 0, 0, $wB[2] - $wB[0], $wB[3] - $wB[1], 0x16)
                [void][TssLive]::PostMessageW($win, $WM_EXITSIZEMOVE, [IntPtr]::Zero, [IntPtr]::Zero)
                $wBack = Wait-Maybe {
                    $now = [int]((([TssLive]::Client($win)) -split ',')[0])
                    $saved = (Read-WindowSizeFile $c) -split ' '
                    if ([TssLive]::Bounds($win) -eq $wWide -and [math]::Abs([int]$saved[0] - [math]::Floor($now * 96 / $wDpi)) -le 1) { $true }
                } 5
                Check 'the window goes back to its size after the smallest-window pictures, and saves it' ($null -ne $wBack) "window $([TssLive]::Bounds($win)), was $wWide; window.txt: $(Read-WindowSizeFile $c)"
            }
            Close-Window $c.Tray
        }
        $wNeverIdle = & $closedUsage 'an app that never opened the folder picker'
        if ($null -ne $wOpenedIdle -and $null -ne $wNeverIdle) {
            $wDiffH = $wOpenedIdle.Handles - $wNeverIdle.Handles
            $wDiffT = $wOpenedIdle.Threads - $wNeverIdle.Threads
            $wDiffMb = ($wOpenedIdle.Private - $wNeverIdle.Private) / 1MB
            Check 'an app that used the folder picker settles like one that never did' ($wDiffH -le 60 -and $wDiffT -le 3 -and $wDiffMb -le 1.5) (
                '{0:+0;-0;0} handles, {1:+0;-0;0} threads, {2:+0.0;-0.0;0.0} MB private, 40 s after the window closed' -f $wDiffH, $wDiffT, $wDiffMb)
        }

        $r = Tss $c @('source', $c.Id, 'destination', 'codex', 'skills=on')
        Check 'one source can turn Codex on for itself' ($r.Code -eq 0) ''
        $tries = 0
        do { $tries++; [void](Invoke-TrayCheck $c.Tray $c.Report); $there = Test-Path -LiteralPath (Join-Path $codex 'alpha\scripts\hello.ps1'); if (-not $there) { Start-Sleep 3 } } while (-not $there -and $tries -lt 4)
        Wait-Settled $c
        $diff = & $same $codex
        Check 'the next check delivers to Codex as well' ($there -and $diff.Count -eq 0) ($diff -join '; ')

        $codexMd = Join-Path $codex 'alpha\SKILL.md'
        $codexGuide = Join-Path $codex 'alpha\references\guide.md'
        $guideBefore = Get-BlobId $codexGuide
        [IO.File]::AppendAllText($codexMd, "`nmy Codex line`n")
        [void](Push-Upstream $c.Repo $c.Branch @(@{ Path = 'skills/alpha/references/guide.md'; Text = "# Guide`n`nupstream moved on`n" }) 'live: alpha changes')
        $tries = 0
        do {
            $tries++; [void](Invoke-TrayCheck $c.Tray $c.Report)
            $moved = @($c.Skills, $claude, $team | Where-Object { [IO.File]::ReadAllText((Join-Path $_ 'alpha\references\guide.md')) -match 'moved on' }).Count -eq 3
            if (-not $moved) { Start-Sleep 5 }
        } while (-not $moved -and $tries -lt 4)
        Check 'Copilot, Claude Code and Team library took the update' $moved "$tries check(s)"
        Check 'the edited Codex copy kept the edit and was not half updated' ([IO.File]::ReadAllText($codexMd) -match 'my Codex line' -and (Get-BlobId $codexGuide) -eq $guideBefore) ''
        $r = Tss $c @('status')
        $at = $r.Text.IndexOf(' in Codex [codex]:')
        $copilotPart = if ($at -ge 0) { $r.Text.Substring(0, $at) } else { $r.Text }
        $codexPart = if ($at -ge 0) { $r.Text.Substring($at) } else { '' }
        $named = $codexPart -match 'alpha \(Codex\): (Update held: )?edited locally' -and $codexPart -match "tss resolve $($c.Id) alpha replace --destination codex"
        Check 'status names only the Codex copy of alpha and offers its way out' ($r.Code -eq 1 -and $named -and $copilotPart -notmatch 'Edited locally') "exit $($r.Code)"

        $win = Open-Window $c.Tray
        Open-Repo $win 0
        $alphaRow = Wait-Maybe { $rows = @(Read-Skills $win | Where-Object { $_.Name -eq 'alpha' -and $_.Tag -match 'Codex' }); if ($rows.Count) { $rows[0] } } 10
        $texts = @($alphaRow.Buttons | ForEach-Object { $_.Text })
        $alphaCount = @(Read-Skills $win | Where-Object { $_.Name -eq 'alpha' }).Count
        # A grouped row's choices name the copy they act on, as the comparison page does.
        Check 'the source page lists alpha once, names the Codex copy, and offers its choices' ($null -ne $alphaRow -and $alphaCount -eq 1 -and $texts -contains 'Show changes' -and $texts -contains 'Use GitHub for Codex' -and $texts -contains 'Keep Codex copy') ("$($alphaRow.Tag) / $($texts -join ', ')" -replace '[^\x20-\x7E]', '-')
        # The row has one line per copy ("Codex: edited on this PC ..."): only the Codex one may say it needs you.
        $lines = @("$($alphaRow.Detail)" -split '\r?\n')
        $copyLine = @{}
        foreach ($n in 'Copilot', 'Claude Code', 'Codex', 'Team library') { $copyLine[$n] = @($lines | Where-Object { $_ -match ('^' + [regex]::Escape($n) + '( \(Custom\))?: ') }) -join ' ' }
        $fine = @('Copilot', 'Claude Code', 'Team library' | Where-Object { $copyLine[$_] -and $copyLine[$_] -notmatch 'edited|held|attention|missing' }).Count -eq 3
        Check 'the alpha row marks only its Codex copy; Copilot, Claude Code and Team library read as fine' ($copyLine['Codex'] -match 'edited|held' -and $fine) (($lines -join ' | ') -replace '[^\x20-\x7E]', '-')
        $hero = Wait-Maybe { $h = Read-Hero $win; if ($h.Sub -match 'Codex') { $h } } 10
        Check 'the window heading names the Codex copy and says the other destinations are up to date' ($hero.Sub -match 'Codex: alpha was edited locally' -and $hero.Sub -match 'other destinations are up to date') "$($hero.Title) / $($hero.Sub)"
        if ($alphaRow) {
            # Scrolled to the row, so the picture shows its copy lines and choices, not just the heading.
            Show-PageControl $win ($alphaRow.Id + 2)
            Test-Painted (Save-Shot $win 'destinations-held') $win 'the alpha row with its held Codex copy' @(@($UiPanel.Page, $alphaRow.Id), @($UiPanel.Page, ($alphaRow.Id + 2)))
        } else { [void](Save-Shot $win 'destinations-held') }
        if ($alphaRow) {
            Click-Ui $win $UiPanel.Page ($alphaRow.Id + 2)
            $head = Wait-Maybe { $t = Read-Panel $win $UiPanel.Head; if ($t -match 'Keep Codex copy') { $t } } 15
            $crumb = [string][char]0x203A
            $named = $head -match [regex]::Escape("Skills $crumb alpha $crumb Codex") -and $head -match 'Comparing GitHub with your Codex copy' -and $head -match 'Use GitHub for Codex'
            Check 'Show changes compares only the Codex copy and names Codex in both choices' $named ("$head" -replace '[^\x20-\x7E]', '-')
            [void](Save-Shot $win 'destinations-compare')
            Send-Key (Get-Ui $win $UiPanel.Head $UiId.Back) $VK_ESCAPE
        }
        if ($alphaRow) {
            # The row's own actions act on one copy and say which: here the Codex copy, the one that needs attention.
            # Each icon's tip, the menu and Copy path name it, and Preview shows that copy's files, not Copilot's.
            $gWas = ([TssLive]::CursorAt()) -split ','
            $gClip = Get-Clipboard -Raw -ErrorAction SilentlyContinue
            try {
                $gBack = Wait-Maybe { if ([TssLive]::Shown([TssLive]::GetDlgItem($win, $UiPanel.Page)) -and -not [TssLive]::Shown([TssLive]::GetDlgItem($win, $UiPanel.Head))) { $true } } 5
                Check 'Esc leaves the comparison for the source page' ($null -ne $gBack) ''
                $gLabels = @('Open Codex folder', 'Preview Codex copy', 'Copy Codex path', 'Copy GitHub link', 'Open on GitHub')
                $gRow = Test-GroupedRowHover $c $win $alphaRow.Id $gLabels 'destinations-alpha'
                if ($gRow) {
                    $gPath = Join-Path $codex 'alpha'
                    $gPaths = @($gPath, [TssLive]::LongPath($gPath) | Where-Object { $_ })
                    [void][TssLive]::ClearClipboard()
                    $gAt = [array]::IndexOf([string[]]$gRow.Tips, 'Copy Codex path')
                    if ($gAt -ge 0) {
                        [void][TssLive]::SetCursorPos($gRow.Left + $gRow.Icons[$gAt], $gRow.Cy)
                        Click-RowAt $gRow.Handle $gRow.Icons[$gAt]
                    } else {
                        # A narrow row keeps Copy path under More.
                        Click-RowAt $gRow.Handle $gRow.Icons[-1]
                        $gMenu = Wait-Menu $c.Tray
                        if ($gMenu -eq [IntPtr]::Zero) { throw 'More did not open its menu' }
                        $gItems = @([TssLive]::MenuItems($gMenu) | ForEach-Object { ($_ -replace '&', '') -replace ' \(default\)$', '' })
                        $gIndex = [array]::IndexOf([string[]]$gItems, 'Copy Codex path')
                        if ($gIndex -lt 0) { throw "More has no Copy Codex path: $($gItems -join ' | ')" }
                        Choose-MenuItem $gMenu $gIndex
                        [void](Wait-Live { (Find-LiveWindow $c.Tray.Id $MENU_CLASS -Visible) -eq [IntPtr]::Zero } 'More to close' 5)
                    }
                    $gCopied = Wait-Maybe { $t = Get-Clipboard -Raw; if ($gPaths -ccontains $t) { $t } } 5
                    $gSaid = Wait-Maybe { $s = (Read-Hero $win).Sub; if ($s -like 'Copied: *') { $s } } 5
                    Check 'Copy Codex path puts the Codex copy''s folder on the clipboard, and says so' ($gCopied -and $gSaid -ceq "Copied: $gCopied") "clipboard: $(Get-Clipboard -Raw) / $gSaid"

                    # The menu key lists the same actions, named the same way, in the same order.
                    $gRowH = Get-Ui $win $UiPanel.Page $alphaRow.Id
                    $gFocus = Wait-Maybe { [TssLive]::Focused($win) -eq $gRowH } 3
                    Send-Key $gRowH $VK_APPS
                    $gMenu = Wait-Menu $c.Tray
                    $gItems = @(if ($gMenu -ne [IntPtr]::Zero) { [TssLive]::MenuItems($gMenu) | ForEach-Object { ($_ -replace '&', '') -replace ' \(default\)$', '' } })
                    Check 'the row''s menu lists the same actions as its icons, each naming the Codex copy' (($gItems -join ' | ') -ceq ($gLabels -join ' | ')) "$($gItems -join ' | '); the row had keyboard focus: $([bool]$gFocus)"
                    $gIndex = [array]::IndexOf([string[]]$gItems, 'Preview Codex copy')
                    if ($gMenu -ne [IntPtr]::Zero -and $gIndex -ge 0) {
                        Choose-MenuItem $gMenu $gIndex
                        [void](Wait-Live { (Find-LiveWindow $c.Tray.Id $MENU_CLASS -Visible) -eq [IntPtr]::Zero } 'the row menu to close' 5)
                        $gHead = Wait-Maybe { $t = Read-Panel $win $UiPanel.Head; if ($t.Contains('The files GitHub put in the Codex copy. Files you added are not shown.')) { $t } } 15
                        $gTitle = Read-Ui $win $UiPanel.Head $UiId.Title
                        $gCrumb = [string][char]0x203A
                        $gEntries = @(for ($gi = 0; $gi -lt 500; $gi++) { $gt = Read-Ui $win $UiPanel.Files ($UiId.File + $gi); if ($null -eq $gt) { break }; $gt })
                        $gSkill = @($gEntries | Where-Object { ($_ -split "`n", 2)[0] -ceq 'SKILL.md' } | ForEach-Object { ($_ -split "`n", 2)[1] })
                        $gCodexLines = Get-PreviewSummary $codexMd
                        $gCopilotLines = Get-PreviewSummary (Join-Path $c.Skills 'alpha\SKILL.md')
                        Check 'Preview Codex copy shows the Codex copy of alpha: its SKILL.md has my extra lines' ($gHead -and $gTitle -ceq "Skills $gCrumb alpha $gCrumb Codex" -and $gSkill.Count -eq 1 -and $gSkill[0] -ceq $gCodexLines -and $gCodexLines -cne $gCopilotLines) (
                            ("title '$gTitle'; SKILL.md: $($gSkill -join ', ') (the Codex copy has $gCodexLines, Copilot's $gCopilotLines); $gHead") -replace '[^\x20-\x7E]', '-')
                        $gPic = Save-Shot $win 'destinations-alpha-preview'
                        Test-Painted $gPic $win 'the Preview of the Codex copy' @(@($UiPanel.Head, $UiId.Title), @($UiPanel.Files, $UiId.File))
                        Send-Key (Get-Ui $win $UiPanel.Head $UiId.Back) $VK_ESCAPE
                        $gBack = Wait-Maybe { if ([TssLive]::Shown([TssLive]::GetDlgItem($win, $UiPanel.Page)) -and -not [TssLive]::Shown([TssLive]::GetDlgItem($win, $UiPanel.Head))) { $true } } 5
                        Check 'Esc goes back to the source page from the Preview' ($null -ne $gBack) ''
                    }
                }
            } catch {
                Check 'the checks of the alpha row ran to the end' $false "$($_.Exception.Message) (line $($_.InvocationInfo.ScriptLineNumber))"
            } finally {
                $gMenu = Find-LiveWindow $c.Tray.Id $MENU_CLASS -Visible
                if ($gMenu -ne [IntPtr]::Zero) { Send-Key $gMenu $VK_ESCAPE }
                if ($gClip) { Set-Clipboard -Value $gClip } else { [void][TssLive]::ClearClipboard() }
                [void][TssLive]::SetCursorPos([int]$gWas[0], [int]$gWas[1])
            }
        }
        Close-Window $c.Tray

        $r = Tss $c @('resolve', $c.Id, 'alpha', 'keep', '--destination', 'codex')
        Check 'keep the Codex copy as mine: ok' ($r.Code -eq 0) ''
        [void](Push-Upstream $c.Repo $c.Branch @(@{ Path = 'skills/alpha/references/guide.md'; Text = "# Guide`n`nupstream again`n" }) 'live: alpha changes again')
        $tries = 0
        do { $tries++; [void](Invoke-TrayCheck $c.Tray $c.Report); $moved = [IO.File]::ReadAllText((Join-Path $c.Skills 'alpha\references\guide.md')) -match 'again'; if (-not $moved) { Start-Sleep 5 } } while (-not $moved -and $tries -lt 4)
        Check 'keeping the Codex copy does not stop the Copilot copy updating' $moved "$tries check(s)"
        Check 'the kept Codex copy is never touched' ([IO.File]::ReadAllText($codexMd) -match 'my Codex line' -and (Get-BlobId $codexGuide) -eq $guideBefore) ''

        $r = Tss $c @('resolve', $c.Id, 'alpha', 'manage', '--destination', 'codex')
        Check 'hand the Codex copy back: ok' ($r.Code -eq 0) ''
        $r = Tss $c @('resolve', $c.Id, 'alpha', 'replace', '--destination', 'codex')
        Check 'replace the Codex copy with GitHub''s: ok' ($r.Code -eq 0) ''
        $diff = & $same $codex
        Check 'the Codex copy now equals GitHub' ($diff.Count -eq 0) ($diff -join '; ')
        $saved = @(Get-ChildItem -LiteralPath $c.Root -Recurse -File -Force -ErrorAction SilentlyContinue | Where-Object { $_.FullName -notlike "$codex\*" -and $_.FullName -notlike "$($c.Root)\bin\*" -and $_.FullName -notlike "$($c.Root)\out\*" -and $_.Name -ne 'engine.lock' } | Select-String -SimpleMatch 'my Codex line' -List)
        Check 'the replaced Codex edit was saved in a backup' ($saved.Count -ge 1) (($saved | ForEach-Object { $_.Path.Substring($c.Root.Length) }) -join ', ')

        $r = Tss $c @('resolve', $c.Id, 'alpha', 'keep', '--destination', 'nowhere')
        Check 'an unknown destination is refused as a usage error and names the real ones' ($r.Code -eq 3 -and $r.Text -match 'codex') "exit $($r.Code)"

        $codexStamp = Get-DiskStamp $codex
        $r = Tss $c @('source', $c.Id, 'destination', 'codex', 'skills=off')
        Check 'Codex can be turned off for this source' ($r.Code -eq 0 -and $r.Text -match 'deletes nothing') ''
        [void](Push-Upstream $c.Repo $c.Branch @(@{ Path = 'skills/beta/SKILL.md'; Text = "---`nname: beta`ndescription: beta moved on`n---`n" }) 'live: beta changes')
        $tries = 0
        do { $tries++; [void](Invoke-TrayCheck $c.Tray $c.Report); $moved = (Read-Skill $c 'beta\SKILL.md') -match 'moved on'; if (-not $moved) { Start-Sleep 5 } } while (-not $moved -and $tries -lt 4)
        Check 'after Codex is turned off, the other copies still update' $moved "$tries check(s)"
        Check 'turning Codex off deleted and changed nothing there' ((Get-DiskStamp $codex) -eq $codexStamp) ''

        # Codex is now off for its only source. Its record still says what the source left there, alpha included (kept
        # above, then handed back), so status and the window list every copy there as off for this source, and the
        # window says the same after the app restarts.
        $offNames = @(Get-ChildItem -LiteralPath $codex -Directory -Force | Where-Object { -not $_.Name.StartsWith('.') } | Sort-Object Name | ForEach-Object { $_.Name })
        Wait-Settled $c
        $r = Tss $c @('status')
        $heads = @([regex]::Matches($r.Text, '(?m)^.* \[[^\]\r\n]+\] in .+ \[(claude|codex|custom-\d+)\]: .*$'))
        $offHead = @($heads | Where-Object { $_.Groups[1].Value -eq 'codex' }) | Select-Object -First 1
        $offPart = ''
        if ($offHead) {
            $next = @($heads | Where-Object { $_.Index -gt $offHead.Index }) | Select-Object -First 1
            $offPart = if ($next) { $r.Text.Substring($offHead.Index, $next.Index - $offHead.Index) } else { $r.Text.Substring($offHead.Index) }
        }
        $offListed = @($offNames | Where-Object { $offPart.Contains("$_ (Codex): Installed") })
        Check 'status lists every copy Codex holds, alpha included, as off for this source, with no command' (
            $r.Code -eq 0 -and $offNames -contains 'alpha' -and $null -ne $offHead -and $offHead.Value -match ': Off for this source' -and $offListed.Count -eq $offNames.Count -and
            $offPart -notmatch 'tss resolve') "exit $($r.Code); Codex holds $($offNames -join ', '); listed $($offListed -join ', ')"
        $offShown = {
            param([IntPtr]$Window)
            $rows = @(Read-Skills $Window | Where-Object { $offNames -ccontains $_.Name })
            $off = @($rows | Where-Object { @("$($_.Detail)" -split '\r?\n') -ccontains 'Codex: Off for this source' -and $_.Tag -ceq 'Up to date; Codex is off for this source' })
            if ($rows.Count -eq $offNames.Count -and $off.Count -eq $offNames.Count) { $true }
        }
        $offSeen = { param([IntPtr]$Window) ((@(Read-Skills $Window) | ForEach-Object { "$($_.Name) / $($_.Tag) / $($_.Detail)" }) -join ' ;; ') -replace '[^\x20-\x7E]', '-' }
        # The alpha row scrolled into view and pictured, then hovered: a row with nothing to repair does not open, so
        # its tip is where a person reads its line per copy.
        $offPicture = {
            param([IntPtr]$Window, [string]$Shot, [string]$State)
            $row = @(Read-Skills $Window | Where-Object { $_.Name -ceq 'alpha' }) | Select-Object -First 1
            if (-not $row) { [void](Save-Shot $Window $Shot); return }
            Show-PageControl $Window $row.Id
            Test-Painted (Save-Shot $Window $Shot) $Window $State (, @($UiPanel.Page, $row.Id))
            [void][TssLive]::Foreground($Window)
            $was = [TssLive]::CursorAt() -split ','
            try {
                $b = [int[]]([TssLive]::Bounds((Get-Ui $Window $UiPanel.Page $row.Id)) -split ',')
                [void][TssLive]::SetCursorPos($b[0] + [int](48 * [TssLive]::GetDpiForWindow($Window) / 96), [int](($b[1] + $b[3]) / 2))
                $last = @{ Tip = '' }
                $tip = Wait-Maybe {
                    $t = Find-LiveWindow $c.Tray.Id 'tooltips_class32' -Visible
                    if ($t -ne [IntPtr]::Zero) { $last.Tip = [TssLive]::Text($t, 1024); if ($last.Tip.Contains('Codex: Off for this source')) { $last.Tip } }
                } 5 50
                Check "${State}: hovering over its name shows a tip with the line Codex: Off for this source" ($null -ne $tip) ($last.Tip -replace '[^\x20-\x7E]', '-')
                [void](Save-Shot $Window "$Shot-tip")
            } finally { [void][TssLive]::SetCursorPos([int]$was[0], [int]$was[1]) }
        }
        $win = Open-Window $c.Tray
        Open-Repo $win 0
        $offOk = Wait-Maybe { & $offShown $win } 15
        Check 'the window lists every copy Codex holds, alpha included, as "Codex: Off for this source"' ($null -ne $offOk) (& $offSeen $win)
        & $offPicture $win 'destinations-off' 'the alpha row with its Codex copy off for this source'
        Close-Window $c.Tray
        $startups = Get-MarkCount $c.Report 'job-startup'
        Stop-LiveTray $c.Tray
        [void](Start-Tray $c)
        [void](Wait-Live { (Get-MarkCount $c.Report 'job-startup') -gt $startups } 'the start-up job after the restart' 60)
        [void](Wait-Quiet $c.Report)
        $win = Open-Window $c.Tray
        Open-Repo $win 0
        $offOk = Wait-Maybe { & $offShown $win } 15
        Check 'after a restart, the window still lists every copy Codex holds as off for this source' ($null -ne $offOk) (& $offSeen $win)
        & $offPicture $win 'destinations-off-restarted' 'after a restart, the alpha row with its Codex copy off for this source'
        Close-Window $c.Tray

        # ---- Agents in a custom folder. A custom destination takes Agents once it has a folder for them, and its copy
        # of an agent file is owned and held on its own, as a skill's copy is.
        $teamAgents = Join-Path $c.Root 'team-agents'
        New-Item -ItemType Directory -Force $teamAgents | Out-Null
        $copilotAgent = Join-Path $c.Root 'agents\review.agent.md'
        $teamAgent = Join-Path $teamAgents 'review.agent.md'
        $agentV1 = "---`ndescription: Destinations live fixture`n---`nReview v1.`n"
        $agentV2 = "---`ndescription: Destinations live fixture`n---`nReview v2.`n"
        $mine = "Mine, in the Team library.`n"
        $readText = { param([string]$Path) if (Test-Path -LiteralPath $Path) { [IO.File]::ReadAllText($Path) } }
        [void](Push-Upstream $c.Repo $c.Branch @(@{ Path = 'skills/review.agent.md'; Text = $agentV1 }) 'live: an agent file')
        $r = Tss $c @('destination', $teamId, 'folder', 'agents', $teamAgents)
        Check 'the custom destination can be given an Agents folder' ($r.Code -eq 0) "exit $($r.Code)"
        $r = Tss $c @('destination', $teamId, 'default', 'agents=on')
        Check 'its Agents can be turned on in Settings' ($r.Code -eq 0) "exit $($r.Code)"
        $r = Tss $c @('source', $c.Id, 'types', 'agents=on')
        $agentsLane = [string](@((Get-Config $c).sources) | Where-Object { $_.id -eq $c.Id } | Select-Object -First 1).lanes.agents
        Check 'the source has its Agents on' ($r.Code -eq 0 -and $agentsLane) "exit $($r.Code); lane '$agentsLane'"
        $tries = 0
        do {
            $tries++; [void](Invoke-TrayCheck $c.Tray $c.Report)
            $there = (& $readText $copilotAgent) -ceq $agentV1 -and (& $readText $teamAgent) -ceq $agentV1
            if (-not $there) { Start-Sleep 5 }
        } while (-not $there -and $tries -lt 4)
        Check 'the agent file reaches Copilot and the custom Agents folder, equal to GitHub' $there "$tries check(s)"
        Check 'no work folder or record lands inside the custom Agents folder' ((Get-Entries $teamAgents) -eq 'review.agent.md') (Get-Entries $teamAgents)

        [IO.File]::WriteAllText($teamAgent, $mine)
        [void](Push-Upstream $c.Repo $c.Branch @(@{ Path = 'skills/review.agent.md'; Text = $agentV2 }) 'live: the agent file changes')
        $tries = 0
        do {
            $tries++; [void](Invoke-TrayCheck $c.Tray $c.Report)
            $moved = (& $readText $copilotAgent) -ceq $agentV2
            if (-not $moved) { Start-Sleep 5 }
        } while (-not $moved -and $tries -lt 4)
        Check 'Copilot''s copy of the agent takes the update' $moved "$tries check(s)"
        Check 'the edited Team library copy of the agent keeps the edit' ((& $readText $teamAgent) -ceq $mine) ''
        Wait-Settled $c
        $r = Tss $c @('status')
        $teamHead = "[$agentsLane] in Team library [$teamId]: "
        $at = $r.Text.IndexOf($teamHead, [StringComparison]::Ordinal)
        $teamPart = if ($at -ge 0) { $r.Text.Substring($at) } else { '' }
        $firstCopy = [regex]::Match($r.Text, '(?m)^.* \[[^\]\r\n]+\] in .+ \[(claude|codex|custom-\d+)\]: ')
        $copilotPart = if ($firstCopy.Success) { $r.Text.Substring(0, $firstCopy.Index) } else { $r.Text }
        $named = $teamPart.StartsWith("$($teamHead)Needs attention", [StringComparison]::Ordinal) -and $teamPart -match 'review\.agent\.md \(Team library\): (Update held: )?edited locally' -and
            $teamPart.Contains("tss resolve $agentsLane review.agent.md replace --destination $teamId")
        Check 'status names only the Team library copy of the agent and offers its way out' ($r.Code -eq 1 -and $named -and $copilotPart -notmatch 'Edited locally') "exit $($r.Code)"

        # The window lists the agent once, with a line per copy. Its one action, Preview, names the Team library copy
        # (the one that needs attention), shows that copy as it is on this PC, and changes nothing.
        $agWas = ([TssLive]::CursorAt()) -split ','
        try {
            $agWin = Open-Window $c.Tray
            Open-Repo $agWin 0
            $agRow = Wait-Maybe { $rows = @(Read-Skills $agWin | Where-Object { $_.Name -ceq 'review.agent.md' }); if ($rows.Count -eq 1) { $rows[0] } } 10
            if (-not $agRow) { throw "the source page has no single row for review.agent.md: $((@(Read-Skills $agWin) | ForEach-Object { $_.Name }) -join ', ')" }
            $agLines = @("$($agRow.Detail)" -split '\r?\n')
            $agCopilot = @($agLines | Where-Object { $_ -match '^Copilot: ' }) -join ' '
            $agTeam = @($agLines | Where-Object { $_ -match '^Team library( \(Custom\))?: ' }) -join ' '
            Check 'the agent row has a line per copy, and only the Team library one is marked' ($agCopilot -and $agCopilot -notmatch 'edited|held|attention|missing' -and $agTeam -match 'edited|held') (($agLines -join ' | ') -replace '[^\x20-\x7E]', '-')
            $agHover = Test-GroupedRowHover $c $agWin $agRow.Id @('Preview Team library copy') 'destinations-agent'
            if ($agHover) {
                Click-RowAt $agHover.Handle $agHover.Icons[0]
                $agHead = Wait-Maybe { $t = Read-Panel $agWin $UiPanel.Head; if ($t.Contains('The installed file in Team library. Nothing is changed.')) { $t } } 15
                $agTitle = Read-Ui $agWin $UiPanel.Head $UiId.Title
                $agCrumb = [string][char]0x203A
                $agEntries = @(for ($agI = 0; $agI -lt 50; $agI++) { $agT = Read-Ui $agWin $UiPanel.Files ($UiId.File + $agI); if ($null -eq $agT) { break }; $agT })
                $agTeamLines = Get-PreviewSummary $teamAgent
                $agCopilotLines = Get-PreviewSummary $copilotAgent
                Check 'its Preview shows the Team library copy of the agent, as it is on this PC' ($agHead -and $agTitle -ceq "Agents $agCrumb review.agent.md $agCrumb Team library" -and $agEntries.Count -eq 1 -and $agEntries[0] -ceq "review.agent.md`n$agTeamLines" -and $agTeamLines -cne $agCopilotLines) (
                    ("title '$agTitle'; entries: $(($agEntries -join ' / ') -replace "`n", ' - ') (the Team library copy has $agTeamLines, Copilot's $agCopilotLines); $agHead") -replace '[^\x20-\x7E]', '-')
                $agPic = Save-Shot $agWin 'destinations-agent-preview'
                Test-Painted $agPic $agWin 'the Preview of the Team library copy of the agent' @(@($UiPanel.Head, $UiId.Title), @($UiPanel.Files, $UiId.File))
                Send-Key (Get-Ui $agWin $UiPanel.Head $UiId.Back) $VK_ESCAPE
                $agBack = Wait-Maybe { if ([TssLive]::Shown([TssLive]::GetDlgItem($agWin, $UiPanel.Page)) -and -not [TssLive]::Shown([TssLive]::GetDlgItem($agWin, $UiPanel.Head))) { $true } } 5
                Check 'Esc goes back to the source page from the agent''s Preview' ($null -ne $agBack) ''

                # Back on the page, the row has keyboard focus again, and its menu offers the same one action.
                $agRowH = Get-Ui $agWin $UiPanel.Page $agRow.Id
                $agFocus = Wait-Maybe { [TssLive]::Focused($agWin) -eq $agRowH } 3
                Send-Key $agRowH $VK_APPS
                $agMenu = Wait-Menu $c.Tray
                $agItems = @(if ($agMenu -ne [IntPtr]::Zero) { [TssLive]::MenuItems($agMenu) | ForEach-Object { ($_ -replace '&', '') -replace ' \(default\)$', '' } })
                Check 'the agent row''s menu offers the same one action, naming the Team library copy' (($agItems -join ' | ') -ceq 'Preview Team library copy') "$($agItems -join ' | '); the row had keyboard focus: $([bool]$agFocus)"
                if ($agMenu -ne [IntPtr]::Zero) {
                    Send-Key $agMenu $VK_ESCAPE
                    [void](Wait-Live { (Find-LiveWindow $c.Tray.Id $MENU_CLASS -Visible) -eq [IntPtr]::Zero } 'the row menu to close' 5)
                }
            }
            Check 'looking at the agent in the window changed nothing: the Team library copy keeps my edit' ((& $readText $teamAgent) -ceq $mine) ''
        } catch {
            Check 'the checks of the agent row ran to the end' $false "$($_.Exception.Message) (line $($_.InvocationInfo.ScriptLineNumber))"
        } finally {
            $agMenu = Find-LiveWindow $c.Tray.Id $MENU_CLASS -Visible
            if ($agMenu -ne [IntPtr]::Zero) { Send-Key $agMenu $VK_ESCAPE }
            [void][TssLive]::SetCursorPos([int]$agWas[0], [int]$agWas[1])
            Close-Window $c.Tray
        }

        $copilotBlob = Get-BlobId $copilotAgent
        $r = Tss $c @('resolve', $agentsLane, 'review.agent.md', 'replace', '--destination', $teamId)
        $backup = if ($r.Text -match '(?m)^Backup: (.+?)\r?$') { $Matches[1].Trim() } else { '' }
        Check 'replace the Team library copy of the agent with GitHub''s: ok, with a backup' ($r.Code -eq 0 -and $backup) "exit $($r.Code)"
        Check 'the Team library copy of the agent now equals GitHub, and Copilot''s was not touched' ((& $readText $teamAgent) -ceq $agentV2 -and (Get-BlobId $copilotAgent) -eq $copilotBlob) ''
        $kept = $backup -and (Test-Path -LiteralPath $backup) -and
            @(Get-ChildItem -LiteralPath $backup -Recurse -File -Force -ErrorAction SilentlyContinue | Select-String -SimpleMatch $mine.Trim() -List).Count -ge 1
        $outside = $backup -and -not $backup.StartsWith("$teamAgents\", [StringComparison]::OrdinalIgnoreCase)
        Check 'the replaced edit is in a backup outside the Agents folder, which holds only the agent' ($kept -and $outside -and (Get-Entries $teamAgents) -eq 'review.agent.md') $backup
        [void](Invoke-TrayCheck $c.Tray $c.Report)
        Wait-Settled $c
        $r = Tss $c @('status')
        Check 'after the next check, the Team library copy of the agent is up to date' ($r.Text.Contains("$($teamHead)Up to date")) "exit $($r.Code)"
    } finally { Close-Env $c }
}

# ---- more scenarios go above this line

# ---------------------------------------------------------------- run

$scenarios = [ordered]@{
    'install'      = 'Test-Install'
    'places'       = 'Test-Places'
    'portable'     = 'Test-Portable'
    'mixed'        = 'Test-Mixed'
    'plugins'      = 'Test-Plugins'
    'autodetect'   = 'Test-Autodetect'
    'changes'      = 'Test-Changes'
    'local-edit'   = 'Test-LocalEdit'
    'destinations' = 'Test-Destinations'
    'converged'    = 'Test-Converged'
    'edit-stopped' = 'Test-EditStopped'
    'holds'        = 'Test-Holds'
    'unmanaged'    = 'Test-Unmanaged'
    'private'      = 'Test-Private'
    'hostile'      = 'Test-Hostile'
    'names'        = 'Test-Names'
    'failures'     = 'Test-Failures'
    'stale'        = 'Test-Stale'
    'empty'        = 'Test-Empty'
    'signin'       = 'Test-Signin'
    'token-wizard' = 'Test-TokenWizard'
    'ui'           = 'Test-Ui'
}

$names = if ($Only.Count) { @($Only | ForEach-Object { $_ -split ',' } | ForEach-Object { $_.Trim() } | Where-Object { $_ }) } else { @($scenarios.Keys) }
foreach ($name in $names) { if (-not $scenarios.Contains($name)) { throw "Unknown scenario '$name'. The scenarios are: $($scenarios.Keys -join ', ')" } }
if (-not $SkipBuild) { & "$PSScriptRoot\build.ps1" | Out-Host }
if (@($names | Where-Object { $_ -notin 'portable', 'plugins', 'token-wizard' }).Count -gt 0) { [void](Invoke-Gh @('api', 'user', '--jq', '.login')) }

$tokenToolsRoot = $null
try {
    if (@($names | Where-Object { $_ -notin 'places', 'token-wizard' }).Count -gt 0) {
        $tokenToolsRoot = Join-Path $TempRoot ('tss-e2e-' + [guid]::NewGuid().ToString('N').Substring(0, 8))
        New-Item -ItemType Directory -Path $tokenToolsRoot | Out-Null
        $script:E2eTokenTools = New-LiveTokenToolEnv $tokenToolsRoot
    }
    Log "e2e ${stamp}: $($names -join ', ')" 'Cyan'
    foreach ($name in $names) {
        $script:Scenario = $name
        Log ''
        Log "== $name" 'Cyan'
        try { & $scenarios[$name] } catch { Check 'the scenario ran to the end' $false ("$($_.Exception.Message) (line $($_.InvocationInfo.ScriptLineNumber))") }
    }
} finally {
    if ($Keep -and $tokenToolsRoot) { Note "kept: $tokenToolsRoot" } else { Remove-LiveRoot $tokenToolsRoot }
}

Log ''
Log '== Summary' 'Cyan'
foreach ($skip in $script:Skipped) { Log ('  {0,-14} SKIP (no checks run)' -f $skip) 'Yellow' }
$failed = @($script:Results | Where-Object { -not $_.Pass })
foreach ($group in ($script:Results | Group-Object Scenario)) {
    $bad = @($group.Group | Where-Object { -not $_.Pass }).Count
    Log ('  {0,-14} {1,3} checks, {2} failed' -f $group.Name, $group.Count, $bad) $(if ($bad) { 'Red' } else { 'Green' })
}
if ($failed.Count) {
    Log ''
    Log 'Failed checks:' 'Red'
    foreach ($f in $failed) { Log ('  {0}: {1}  ({2})' -f $f.Scenario, $f.Check, $f.Evidence) 'Red' }
}
Log ''
Log "Saved in $script:LogPath"
exit $(if ($failed.Count) { 1 } else { 0 })
