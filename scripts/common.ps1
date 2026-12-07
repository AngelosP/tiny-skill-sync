# Shared by the scripts in this folder: . "$PSScriptRoot\common.ps1"
# Works in Windows PowerShell 5.1 and PowerShell 7.

$ErrorActionPreference = 'Stop'
$RepoRoot = Split-Path -Parent $PSScriptRoot
# The scripts' own settings and skills folders. Never the real ones.
$Sandbox = Join-Path $RepoRoot '.tss-test'
# Folders the tests make in %TEMP%. A test that fails can leave its folder behind.
$TestTempPattern = '^tss-(it|apply|fsx|config|engine|state|verify|winfs)-'
# Throwaway folders these scripts make in %TEMP%. They delete them, unless stopped half way.
$ScriptTempPattern = '^tss-(dryrun|bench|e2e|soak|demo|relaunch)-'
# Files the live scripts (e2e, soak) make in %TEMP% to talk to GitHub.
$ScriptTempFilePattern = '^tss-gh-body-[0-9a-f]+\.json$'
# Where a copy started with TSS_HOME keeps its startup entry, one key per app folder (autostart::TEST_ROOT). A copy
# with an app folder of its own never writes Windows' Run key.
$TestRegistryRoot = 'HKCU:\Software\tiny-skill-sync-test'

function Select-TestCredentialTarget([string[]]$Names) {
    $Names | Where-Object { $_ -and $_.StartsWith('tiny-skill-sync-test:', [StringComparison]::Ordinal) }
}

# Only names of test generic credentials leave this API. Never read or delete the real app's target.
function Use-TestCredentialApi {
    if ('TssScripts.TestCredential' -as [type]) { return }
    Add-Type -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.ComponentModel;
using System.Runtime.InteropServices;

namespace TssScripts {
    public static class TestCredential {
        const string Prefix = "tiny-skill-sync-test:";
        const uint Generic = 1;
        const int NotFound = 1168;

        [DllImport("advapi32.dll", CharSet = CharSet.Unicode, ExactSpelling = true, SetLastError = true)]
        static extern bool CredEnumerateW(string filter, uint flags, out int count, out IntPtr entries);
        [DllImport("advapi32.dll", CharSet = CharSet.Unicode, ExactSpelling = true, SetLastError = true)]
        static extern bool CredDeleteW(string target, uint type, uint flags);
        [DllImport("advapi32.dll")]
        static extern void CredFree(IntPtr entries);

        [StructLayout(LayoutKind.Sequential)]
        struct CredentialHead {
            public uint Flags;
            public uint Type;
            public IntPtr TargetName;
        }

        public static string[] Names() {
            int count;
            IntPtr entries;
            if (!CredEnumerateW(Prefix + "*", 0, out count, out entries)) {
                int error = Marshal.GetLastWin32Error();
                if (error == NotFound) return new string[0];
                throw new Win32Exception(error);
            }
            try {
                List<string> names = new List<string>();
                for (int i = 0; i < count; i++) {
                    IntPtr cred = Marshal.ReadIntPtr(entries, i * IntPtr.Size);
                    CredentialHead head = (CredentialHead)Marshal.PtrToStructure(cred, typeof(CredentialHead));
                    if (head.Type == Generic) names.Add(Marshal.PtrToStringUni(head.TargetName));
                }
                return names.ToArray();
            } finally { CredFree(entries); }
        }

        public static bool Delete(string target) {
            if (target == null || !target.StartsWith(Prefix, StringComparison.Ordinal))
                throw new ArgumentException("Only test credentials can be deleted here.");
            if (CredDeleteW(target, Generic, 0)) return true;
            int error = Marshal.GetLastWin32Error();
            if (error == NotFound) return false;
            throw new Win32Exception(error);
        }
    }
}
'@
}

function Remove-TestCredentials {
    Use-TestCredentialApi
    $removed = 0
    foreach ($target in (Select-TestCredentialTarget ([TssScripts.TestCredential]::Names()))) {
        if ([TssScripts.TestCredential]::Delete($target)) { $removed++ }
    }
    $removed
}

# The long name of an existing folder. %TEMP% can be spelled with 8.3 short names (GitHub's runners use
# C:\Users\RUNNER~1\...), and the app refuses such an alias for an Agents or Instructions folder.
function Get-LongPath([string]$Path) {
    if ($Path -notmatch '~') { return $Path }
    if (-not ('TssScripts.LongPath' -as [type])) {
        Add-Type -Namespace TssScripts -Name LongPath -MemberDefinition @'
[DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
public static extern uint GetLongPathNameW(string shortPath, System.Text.StringBuilder longPath, uint size);
'@
    }
    $long = New-Object System.Text.StringBuilder 1024
    $n = [TssScripts.LongPath]::GetLongPathNameW($Path, $long, [uint32]$long.Capacity)
    if ($n -eq 0 -or $n -ge $long.Capacity) { throw "cannot find the long name of $Path" }
    $long.ToString()
}

# Where the scripts and tests make their throwaway folders.
$TempRoot = Get-LongPath $env:TEMP

function Use-Cargo {
    if (Get-Command cargo -ErrorAction SilentlyContinue) { return }
    $bin = Join-Path $env:USERPROFILE '.cargo\bin'
    if (-not (Test-Path (Join-Path $bin 'cargo.exe'))) {
        throw 'cargo was not found. Install Rust first (see CONTRIBUTING.md).'
    }
    $env:Path = "$bin;$env:Path"
}

function Build-SignInFixtureExe([string]$Output) {
    Use-Cargo
    $rustc = (Get-Command rustc.exe -CommandType Application).Source
    Invoke-Native $rustc @('--edition=2024', '-D', 'warnings', '-C', 'opt-level=s', (Join-Path $PSScriptRoot 'signin-fixture-tool.rs'), '-o', $Output)
}

# Resolve the developer's executable once. Only the path goes into the app's environment.
function Get-LiveGhExe {
    if (-not $script:LiveGhExe) {
        $gh = Get-Command gh.exe -CommandType Application -ErrorAction SilentlyContinue
        if (-not $gh -or -not [IO.Path]::IsPathRooted($gh.Source) -or -not (Test-Path -LiteralPath $gh.Source -PathType Leaf)) {
            throw 'The live GitHub checks need a signed-in GitHub CLI (gh.exe).'
        }
        $script:LiveGhExe = [IO.Path]::GetFullPath($gh.Source)
    }
    $script:LiveGhExe
}

function New-LiveTokenToolEnv([string]$Root) {
    $real = Get-LiveGhExe
    $tools = Join-Path $Root 'tools'
    New-Item -ItemType Directory -Force $tools | Out-Null
    $gh = Join-Path $tools 'gh-readonly.exe'
    $git = Join-Path $tools 'git-disabled.exe'
    Build-SignInFixtureExe $gh
    Copy-Item -LiteralPath $gh -Destination $git
    @{ TSS_GH_EXE = $gh; TSS_GIT_EXE = $git; TSS_LIVE_GH_EXE = $real }
}

# Runs a program and stops the script if it fails. Its error output is shown, not treated as a script error.
function Invoke-Native {
    param([string]$Exe, [string[]]$Arguments = @())
    $saved = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    try { & $Exe @Arguments } finally { $ErrorActionPreference = $saved }
    if ($LASTEXITCODE -ne 0) { throw "'$Exe $($Arguments -join ' ')' failed with exit code $LASTEXITCODE" }
}

# The folder of the executables for a build: 'debug' or 'release'.
function Get-ExeDir([string]$Build) {
    Join-Path $RepoRoot "target\$Build"
}

# Soak uses these same launch helpers, but has no per-scenario environment of its own.
$script:SoakTokenTools = @{}

# A fresh install, not just fresh settings: a portable export or an app update acts beside the executables.
# $Build 'debug' copies the debug pair instead (relaunch-smoke.ps1 needs its test commands).
function New-LiveRoot([string]$Prefix, [string]$Build = 'release') {
    $root = Join-Path $TempRoot ("tss-$Prefix-" + [guid]::NewGuid().ToString('N').Substring(0, 8))
    New-Item -ItemType Directory -Path $root -ErrorAction Stop | Out-Null
    try {
        foreach ($d in 'home', 'skills', 'agents', 'instructions', 'claude-skills', 'codex-skills', 'bin', 'out') { New-Item -ItemType Directory -Path (Join-Path $root $d) | Out-Null }
        $from = Get-ExeDir $Build
        foreach ($exe in 'tiny-skill-sync.exe', 'tss.exe') {
            $built = Join-Path $from $exe
            if (-not (Test-Path -LiteralPath $built -PathType Leaf)) { throw "$exe is not built. Run scripts\build.ps1$(if ($Build -eq 'debug') { ' -DebugBuild' }) first." }
            Copy-Item -LiteralPath $built -Destination (Join-Path $root 'bin')
        }
        if ($Prefix -eq 'soak') { $script:SoakTokenTools[$root] = New-LiveTokenToolEnv $root }
        $root
    } catch {
        Remove-Item -LiteralPath $root -Recurse -Force
        throw
    }
}

# No sign-in tools on a rate limit or Settings visit. The app searches its own folder and the Windows folders too.
function Get-AnonymousAppEnv([string]$Root) {
    $bin = Join-Path $Root 'bin'
    $windows = [Environment]::GetFolderPath('Windows')
    foreach ($dir in @($bin, $windows, [Environment]::SystemDirectory, (Join-Path $windows 'Sysnative'))) {
        if (Test-Path -LiteralPath (Join-Path $dir 'gh.exe')) { throw 'Cannot isolate this run from the GitHub CLI.' }
        if (Test-Path -LiteralPath (Join-Path $dir 'git.exe')) { throw 'Cannot isolate this run from Git.' }
    }
    @{
        PATH = $bin; GH_CONFIG_DIR = (Join-Path $Root 'gh')
        TSS_GH_EXE = $null; TSS_GIT_EXE = $null
        GH_TOKEN = $null; GITHUB_TOKEN = $null; GH_ENTERPRISE_TOKEN = $null; GITHUB_ENTERPRISE_TOKEN = $null
        TSS_API_BASE = $null; TSS_RAW_BASE = $null; TSS_BENCH_REPORT = $null
    }
}

function Format-Arg([string]$Text) {
    if ($Text -notmatch '[\s"]' -and $Text -ne '') { return $Text }
    '"' + ($Text -replace '(\\*)"', '$1$1\"' -replace '(\\+)$', '$1$1') + '"'
}

function New-LiveStartInfo($Root, [string]$Exe, [string[]]$AppArgs, [hashtable]$Env) {
    $psi = New-Object Diagnostics.ProcessStartInfo
    $psi.FileName = Join-Path $Root "bin\$Exe"
    $psi.Arguments = ($AppArgs | ForEach-Object { Format-Arg $_ }) -join ' '
    $psi.UseShellExecute = $false
    $psi.EnvironmentVariables['TSS_HOME'] = Join-Path $Root 'home'
    $psi.EnvironmentVariables['TSS_SKILLS_DIR'] = Join-Path $Root 'skills'
    $psi.EnvironmentVariables['TSS_AGENTS_DIR'] = Join-Path $Root 'agents'
    $psi.EnvironmentVariables['TSS_INSTRUCTIONS_DIR'] = Join-Path $Root 'instructions'
    $psi.EnvironmentVariables['TSS_CLAUDE_SKILLS_DIR'] = Join-Path $Root 'claude-skills'
    $psi.EnvironmentVariables['TSS_CODEX_SKILLS_DIR'] = Join-Path $Root 'codex-skills'
    foreach ($key in @($Env.Keys)) {
        if ($null -eq $Env[$key]) { $psi.EnvironmentVariables.Remove($key) } else { $psi.EnvironmentVariables[$key] = [string]$Env[$key] }
    }
    if ($script:SoakTokenTools.ContainsKey($Root)) {
        $tools = $script:SoakTokenTools[$Root]
        foreach ($key in $tools.Keys) { $psi.EnvironmentVariables[$key] = $tools[$key] }
    }
    # These are not scenario options. Even an inherited value or a bad override must not enable release actions.
    $psi.EnvironmentVariables['TSS_NO_APP_UPDATES'] = '1'
    $psi.EnvironmentVariables['TSS_NO_SAVED_TOKEN'] = '1'
    $psi
}

# Runs the command line on the throwaway install and returns its exit code and output. $Exe runs another
# copy of tss.exe on the same folders instead (the long-path startup test).
function Invoke-LiveTss($Root, [string[]]$TssArgs, [hashtable]$Env = @{}, [int]$TimeoutSec = 240, [string]$Exe = '', [string]$InputLine = '') {
    Assert-NotTokenChange $TssArgs
    $psi = New-LiveStartInfo $Root 'tss.exe' $TssArgs $Env
    if ($Exe) { $psi.FileName = $Exe }
    Invoke-LiveConsole $psi "tss $($TssArgs -join ' ')" $TimeoutSec $InputLine
}

function Invoke-LiveConsole($psi, [string]$Label, [int]$TimeoutSec, [string]$InputLine = '') {
    $psi.RedirectStandardInput = [bool]$InputLine
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.StandardOutputEncoding = [Text.Encoding]::UTF8
    $psi.StandardErrorEncoding = [Text.Encoding]::UTF8
    $p = [Diagnostics.Process]::Start($psi)
    $out = $p.StandardOutput.ReadToEndAsync()
    $err = $p.StandardError.ReadToEndAsync()
    if ($InputLine) { $p.StandardInput.WriteLine($InputLine); $p.StandardInput.Close() }
    if (-not $p.WaitForExit($TimeoutSec * 1000)) {
        Stop-Process -Id $p.Id -Force
        throw "$Label did not finish within $TimeoutSec s and was stopped."
    }
    $p.WaitForExit()
    [pscustomobject]@{ Code = $p.ExitCode; Out = $out.Result; Err = $err.Result; Text = ($out.Result + $err.Result).TrimEnd() }
    $p.Dispose()
}

# Sandbox children get only disposable folders and cannot update the build in target\. Sign-in tools are
# disabled unless an authenticated dry run supplies the read-only stand-ins from New-LiveTokenToolEnv.
function Invoke-InSandbox {
    param([scriptblock]$Body, [string]$Root = $Sandbox, [hashtable]$ReadOnlyTools)
    $disabledTool = Join-Path $Root 'no-sign-in-tool.exe'
    if (Test-Path -LiteralPath $disabledTool) { throw 'The sandbox path used to disable sign-in already exists.' }
    if ($ReadOnlyTools) {
        foreach ($key in 'TSS_GH_EXE', 'TSS_GIT_EXE', 'TSS_LIVE_GH_EXE') {
            if (-not [IO.Path]::IsPathRooted($ReadOnlyTools[$key]) -or -not (Test-Path -LiteralPath $ReadOnlyTools[$key] -PathType Leaf)) {
                throw 'The read-only GitHub CLI stand-in is not ready. No sign-in tools were started.'
            }
        }
    }
    $savedDirs = $env:TSS_HOME, $env:TSS_SKILLS_DIR, $env:TSS_AGENTS_DIR, $env:TSS_INSTRUCTIONS_DIR, $env:TSS_NO_APP_UPDATES
    $savedAssistants = $env:TSS_CLAUDE_SKILLS_DIR, $env:TSS_CODEX_SKILLS_DIR
    $savedTools = $env:TSS_GH_EXE, $env:TSS_GIT_EXE, $env:TSS_LIVE_GH_EXE, $env:TSS_NO_SAVED_TOKEN
    try {
        $env:TSS_HOME = Join-Path $Root 'home'
        $env:TSS_SKILLS_DIR = Join-Path $Root 'skills'
        $env:TSS_AGENTS_DIR = Join-Path $Root 'agents'
        $env:TSS_INSTRUCTIONS_DIR = Join-Path $Root 'instructions'
        $env:TSS_CLAUDE_SKILLS_DIR = Join-Path $Root 'claude-skills'
        $env:TSS_CODEX_SKILLS_DIR = Join-Path $Root 'codex-skills'
        $env:TSS_NO_APP_UPDATES = '1'
        $env:TSS_GH_EXE = $env:TSS_GIT_EXE = $disabledTool
        if ($ReadOnlyTools) {
            $env:TSS_GH_EXE = $ReadOnlyTools.TSS_GH_EXE
            $env:TSS_GIT_EXE = $ReadOnlyTools.TSS_GIT_EXE
            $env:TSS_LIVE_GH_EXE = $ReadOnlyTools.TSS_LIVE_GH_EXE
            $env:TSS_NO_SAVED_TOKEN = '1'
        }
        New-Item -ItemType Directory -Force $env:TSS_HOME | Out-Null
        & $Body
    } finally {
        $env:TSS_HOME, $env:TSS_SKILLS_DIR, $env:TSS_AGENTS_DIR, $env:TSS_INSTRUCTIONS_DIR, $env:TSS_NO_APP_UPDATES = $savedDirs
        $env:TSS_CLAUDE_SKILLS_DIR, $env:TSS_CODEX_SKILLS_DIR = $savedAssistants
        $env:TSS_GH_EXE, $env:TSS_GIT_EXE, $env:TSS_LIVE_GH_EXE, $env:TSS_NO_SAVED_TOKEN = $savedTools
    }
}

# Keep token-changing CLI commands out of the sandbox, even if it runs an older build.
function Assert-NotTokenChange([string[]]$Arguments) {
    if ($Arguments.Count -ge 2 -and $Arguments[0] -eq 'token' -and $Arguments[1] -in 'set', 'clear') {
        throw "'tss token $($Arguments[1])' is disabled by the test scripts."
    }
}
