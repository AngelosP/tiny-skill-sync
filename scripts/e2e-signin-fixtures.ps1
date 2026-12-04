# Offline sign-in fixture helpers. Dot-source after common.ps1 and e2e-proxy.ps1.

function New-SignInCanary {
    $letters = 'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz'
    $bytes = New-Object byte[] 36
    $rng = [Security.Cryptography.RandomNumberGenerator]::Create()
    try { $rng.GetBytes($bytes) } finally { $rng.Dispose() }
    'ghp_' + (-join ($bytes | ForEach-Object { $letters[$_ % $letters.Length] }))
}

function New-SignInFixtureVariableName {
    'TSS_WIZARD_TEST_' + [guid]::NewGuid().ToString('N').Substring(0, 20)
}

function Build-SignInFixtureTools([string]$Root) {
    $bin = Join-Path $Root 'bin'
    New-Item -ItemType Directory -Force $bin, (Join-Path $Root 'fixture') | Out-Null
    $gh = Join-Path $bin 'gh.exe'
    Build-SignInFixtureExe $gh
    Copy-Item -LiteralPath $gh -Destination (Join-Path $bin 'git.exe')
}

# Only in the fake children's environment. No file contains the canary.
function Get-SignInFixtureToolEnv([string]$Root, [string]$Canary) {
    @{
        GITHUB_TOKEN = $null; GH_TOKEN = $null; GITHUB_ENTERPRISE_TOKEN = $null; GH_ENTERPRISE_TOKEN = $null
        TSS_LIVE_GH_EXE = $null
        PATH = (Join-Path $Root 'bin'); GH_CONFIG_DIR = (Join-Path $Root 'gh-config')
        TSS_GH_EXE = (Join-Path $Root 'bin\gh.exe'); TSS_GIT_EXE = (Join-Path $Root 'bin\git.exe')
        TSS_COPILOT_CLI = (Join-Path $Root 'bin\no-copilot.exe')
        TSS_SIGNIN_FIXTURE_TOKEN = $Canary
        TSS_SIGNIN_FIXTURE_STATE = Join-Path $Root 'fixture'
    }
}

function New-SignInFixtureLaunch([string]$Root, [TssProxy]$Proxy, [string]$Canary, [string]$VariableName, [string]$Theme, [string]$Report) {
    if (-not $Proxy.SignInOnly) { throw 'The wizard needs the offline sign-in proxy.' }
    if ($VariableName -cnotmatch '\ATSS_WIZARD_TEST_[a-f0-9]{20}\z') { throw 'The wizard needs a generated variable name.' }
    $child = Get-SignInFixtureToolEnv $Root $Canary
    $child[$VariableName] = $Canary
    $child.TSS_API_BASE = $Proxy.ApiBase
    $child.TSS_RAW_BASE = $Proxy.RawBase
    $child.TSS_BENCH_REPORT = $Report
    $child.TSS_THEME = $Theme
    $child.COPILOT_HOME = Join-Path $Root 'copilot-home'
    $child.COPILOT_CACHE_HOME = Join-Path $Root 'copilot-cache'
    $child.COPILOT_AUTO_UPDATE = 'false'

    $psi = New-LiveStartInfo $Root 'tiny-skill-sync.exe' @() $child
    foreach ($name in 'COPILOT_HOME', 'COPILOT_CACHE_HOME') {
        if ($psi.EnvironmentVariables[$name] -notmatch '^[A-Za-z]:\\[^~]*$') { throw "$name needs a long, local path." }
    }
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.StandardOutputEncoding = [Text.Encoding]::UTF8
    $psi.StandardErrorEncoding = [Text.Encoding]::UTF8
    $psi
}

# The canary is ASCII; look for its bytes both in ordinary text and in Windows Unicode text.
function Test-SignInCanaryBytes([byte[]]$Bytes, [string]$Canary) {
    $latin1 = [Text.Encoding]::GetEncoding(28591)
    $text = $latin1.GetString($Bytes)
    foreach ($encoding in [Text.Encoding]::ASCII, [Text.Encoding]::Unicode, [Text.Encoding]::BigEndianUnicode) {
        if ($text.Contains($latin1.GetString($encoding.GetBytes($Canary)))) { return $true }
    }
    $false
}

# Check before reporting captured text, and again after the app stops and closes its files. The error deliberately
# contains neither the matched text nor a name obtained from it.
function Assert-SignInCanaryAbsent {
    param([string]$Canary, [string[]]$Text = @(), [string[]]$Files = @(), [string[]]$Roots = @())
    if ($Canary -cnotmatch '\Aghp_[A-Za-z]{36}\z') { throw 'Expected a generated sign-in canary.' }
    foreach ($value in $Text) {
        if ($null -ne $value -and $value.Contains($Canary)) { throw 'The sign-in canary was found in captured text.' }
    }
    $dirs = New-Object 'System.Collections.Generic.Queue[string]'
    foreach ($root in $Roots) { $dirs.Enqueue($root) }
    $paths = New-Object 'System.Collections.Generic.List[string]'
    foreach ($file in $Files) { $paths.Add($file) }
    while ($dirs.Count) {
        try { $entries = @(Get-ChildItem -LiteralPath ($dirs.Dequeue()) -Force -ErrorAction Stop) }
        catch { throw 'Could not list the sign-in scenario files to scan them.' }
        foreach ($entry in $entries) {
            if ($entry.Name.Contains($Canary)) { throw 'The sign-in canary was found in a file or folder name.' }
            if ($entry.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'Unexpected link in the sign-in scenario folder.' }
            if ($entry.PSIsContainer) { $dirs.Enqueue($entry.FullName) }
            elseif ($entry.Extension -notin '.exe', '.pdb') { $paths.Add($entry.FullName) }
        }
    }
    foreach ($file in $paths) {
        if ($file.Contains($Canary)) { throw 'The sign-in canary was found in a file name.' }
        try { $bytes = [IO.File]::ReadAllBytes($file) }
        catch { throw 'Could not read a sign-in scenario file to scan it.' }
        if (Test-SignInCanaryBytes $bytes $Canary) { throw 'The sign-in canary was found in a scenario file.' }
    }
}
