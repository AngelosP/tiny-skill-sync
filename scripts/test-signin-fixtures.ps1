# Checks the offline sign-in fixtures without starting the app, real GitHub tools or Credential Manager.
param([string]$Root = $env:TEMP)

$ErrorActionPreference = 'Stop'
$scratch = Join-Path (Resolve-Path -LiteralPath $Root).Path ('tss-e2e-signin-fixtures-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $scratch | Out-Null
$saved = $env:TEMP, $env:TMP
$env:TEMP = $env:TMP = $scratch
$proxy = $null

function Assert-Fixture([bool]$Ok, [string]$What) {
    if (-not $Ok) { throw "Sign-in fixture check failed: $What" }
}

function Ask-Fixture([string]$Uri, [string]$Token = '', [string]$ETag = '') {
    $req = [Net.WebRequest]::CreateHttp($Uri)
    $req.Proxy = $null
    $req.AllowAutoRedirect = $false
    $req.Timeout = 5000
    $req.ReadWriteTimeout = 5000
    if ($Token) { $req.Headers['Authorization'] = 'Bearer ' + $Token }
    if ($ETag) { $req.Headers['If-None-Match'] = $ETag }
    try { $res = $req.GetResponse() } catch {
        $cause = $_.Exception.GetBaseException()
        if ($cause -isnot [Net.WebException] -or $null -eq $cause.Response) { throw 'The local sign-in proxy did not answer.' }
        $res = $cause.Response
    }
    try {
        $reader = [IO.StreamReader]::new($res.GetResponseStream())
        try { [pscustomobject]@{ Code = [int]$res.StatusCode; Body = $reader.ReadToEnd(); ETag = $res.Headers['ETag'] } }
        finally { $reader.Dispose() }
    } finally { $res.Dispose() }
}

function Read-HeldTool($StartInfo, [string]$ReleaseName, [string]$Decision, [string]$Request = '') {
    $StartInfo.RedirectStandardInput = $true
    $StartInfo.RedirectStandardOutput = $true
    $StartInfo.RedirectStandardError = $true
    $process = [Diagnostics.Process]::Start($StartInfo)
    try {
        $stdout = $process.StandardOutput.ReadToEndAsync()
        if ($Request) {
            $process.StandardInput.Write($Request)
            $process.StandardInput.Flush()
        } else {
            $code = $process.StandardError.ReadLineAsync()
            Assert-Fixture ($code.Wait(5000) -and $code.Result -match '\bABCD-1234\b') 'device code on stderr before release'
            $url = $process.StandardError.ReadLineAsync()
            Assert-Fixture ($url.Wait(5000) -and $url.Result -match 'https://github\.com/login/device') 'device URL on stderr'
        }
        $stderr = $process.StandardError.ReadToEndAsync()
        Assert-Fixture (-not $process.WaitForExit(200)) 'child waits for a release file'
        [IO.File]::WriteAllText((Join-Path $toolEnv.TSS_SIGNIN_FIXTURE_STATE $ReleaseName), $Decision)
        # Leave stdin open: credential fill must stop reading at the blank line, not at EOF.
        Assert-Fixture ($process.WaitForExit(5000)) 'child exited after release'
        [pscustomobject]@{ Code = $process.ExitCode; Out = $stdout.Result; Error = $stderr.Result }
    } finally {
        if (-not $process.HasExited) { Stop-Process -Id $process.Id -Force; [void]$process.WaitForExit(5000) }
        $process.Dispose()
    }
}

function Test-ReadOnlyGh([string]$Root) {
    $upstreamDir = Join-Path $Root 'fake installed gh'
    New-Item -ItemType Directory -Path $upstreamDir | Out-Null
    $fakeGh = Join-Path $upstreamDir 'gh.exe'
    $rustc = (Get-Command rustc.exe -CommandType Application).Source
    # Derive the canary inside the child from a non-secret seed; it is not in the compiler input or launch settings.
    @'
use std::{env, fs, io::Write, process};

fn main() {
    let seed = env::var("TSS_TEST_GH_SEED").unwrap();
    let letters = seed.chars().map(|c| (b'A' + c.to_digit(16).unwrap() as u8) as char).collect::<String>();
    let expected = format!("ghp_{letters}wXYZ");
    let case = env::var("TSS_TEST_GH_EXIT").unwrap().parse::<i32>().unwrap();
    fs::OpenOptions::new().append(true).create(true).open("invocations.txt").unwrap().write_all(b"ran\n").unwrap();
    if env::args_os().skip(1).ne(["auth", "token", "--hostname", "github.com"])
        || env::vars_os().any(|(key, value)| key.to_string_lossy().contains(&expected) || value.to_string_lossy().contains(&expected))
        || env::var_os("TSS_LIVE_GH_EXE").is_some()
        || env::var("TSS_TEST_GH_MARKER").as_deref() != Ok("preserved")
    {
        eprintln!("The fake gh received unexpected arguments or environment.");
        process::exit(91);
    }
    println!("{expected}");
    eprintln!("Fake gh diagnostic.");
    process::exit(case);
}
'@ | & $rustc --edition=2024 -D warnings --crate-name fake_gh -o $fakeGh -
    if ($LASTEXITCODE -ne 0) { throw 'Could not compile the fake installed gh.' }
    $script:LiveGhExe = $fakeGh
    try { $envForTool = New-LiveTokenToolEnv $Root } finally { Remove-Variable LiveGhExe -Scope Script }
    $startEnv = $env:TSS_GH_EXE, $env:TSS_GIT_EXE, $env:TSS_LIVE_GH_EXE, $env:TSS_NO_SAVED_TOKEN
    $authSandbox = Join-Path $Root 'auth-sandbox'
    try {
        $env:TSS_GH_EXE = $env:TSS_GIT_EXE = $env:TSS_LIVE_GH_EXE = Join-Path $Root 'caller-tool.exe'
        $env:TSS_NO_SAVED_TOKEN = $null
        $caught = $false
        try {
            Invoke-InSandbox -Root $authSandbox -ReadOnlyTools $envForTool -Body {
                $child = ([Diagnostics.ProcessStartInfo]::new()).EnvironmentVariables
                Assert-Fixture ($child['TSS_HOME'] -eq (Join-Path $authSandbox 'home') -and $child['TSS_NO_SAVED_TOKEN'] -eq '1') 'authenticated sandbox still isolates the saved app credential'
                foreach ($key in $envForTool.Keys) {
                    Assert-Fixture ($child[$key] -ceq $envForTool[$key]) "authenticated sandbox passes the read-only tool setting $key"
                }
                throw 'Fixture authenticated sandbox failure.'
            }
        } catch { $caught = $_.Exception.Message -eq 'Fixture authenticated sandbox failure.' }
        $callerPath = Join-Path $Root 'caller-tool.exe'
        Assert-Fixture ($caught -and $env:TSS_GH_EXE -eq $callerPath -and $env:TSS_GIT_EXE -eq $callerPath -and
            $env:TSS_LIVE_GH_EXE -eq $callerPath -and $null -eq $env:TSS_NO_SAVED_TOKEN) 'authenticated sandbox restores all four tool and credential variables after failure'

        $missing = $envForTool.Clone()
        [void]$missing.Remove('TSS_GH_EXE')
        $caught = $false
        try { Invoke-InSandbox -Root $authSandbox -ReadOnlyTools $missing -Body { throw 'The sandbox tried to use a missing stand-in.' } }
        catch { $caught = $_.Exception.Message -eq 'The read-only GitHub CLI stand-in is not ready. No sign-in tools were started.' }
        Assert-Fixture $caught 'an incomplete stand-in cannot fall back to the real GitHub CLI'
    } finally { $env:TSS_GH_EXE, $env:TSS_GIT_EXE, $env:TSS_LIVE_GH_EXE, $env:TSS_NO_SAVED_TOKEN = $startEnv }
    'PASS: authenticated sandbox scopes its read-only tools and fails closed if they are missing.'
    $seed = [guid]::NewGuid().ToString('N')
    $letters = -join ($seed.ToCharArray() | ForEach-Object { [char](65 + [Convert]::ToInt32([string]$_, 16)) })
    $canary = 'ghp_' + $letters + 'wXYZ'
    $envForTool.TSS_TEST_GH_SEED = $seed
    $envForTool.TSS_TEST_GH_MARKER = 'preserved'
    $envForTool.PATH = $upstreamDir
    $envForTool.GH_CONFIG_DIR = Join-Path $Root 'read-only-gh-config'
    foreach ($key in 'GH_TOKEN', 'GITHUB_TOKEN', 'GH_ENTERPRISE_TOKEN', 'GITHUB_ENTERPRISE_TOKEN', 'TSS_SIGNIN_FIXTURE_TOKEN') { $envForTool[$key] = $null }
    $allow = @('auth', 'token', '--hostname', 'github.com')
    $marker = Join-Path $upstreamDir 'invocations.txt'
    $stderr = @()
    foreach ($code in 0, 513) {
        $envForTool.TSS_TEST_GH_EXIT = [string]$code
        $psi = New-LiveStartInfo $Root 'unused.exe' $allow $envForTool
        $psi.FileName = $envForTool.TSS_GH_EXE
        $r = Invoke-LiveConsole $psi 'read-only gh fixture' 5
        Assert-Fixture ($r.Code -eq $code -and $r.Out -ceq "$canary`n" -and $r.Err -ceq "Fake gh diagnostic.`n") 'read-only gh preserves child exit code, stdout, stderr, argv and environment'
        $stderr += $r.Err
    }
    Assert-Fixture ([IO.File]::ReadAllLines($marker).Length -eq 2) 'exactly the two allowed requests reached the fake installed gh'

    $denied = @(
        @{ Name = 'no arguments'; Args = @() },
        @{ Name = 'login'; Args = @('auth', 'login', '--web', '--hostname', 'github.com') },
        @{ Name = 'refresh'; Args = @('auth', 'refresh', '--hostname', 'github.com') },
        @{ Name = 'logout'; Args = @('auth', 'logout', '--hostname', 'github.com') },
        @{ Name = 'status'; Args = @('auth', 'status', '--hostname', 'github.com') },
        @{ Name = 'api'; Args = @('api', 'user') },
        @{ Name = 'missing hostname'; Args = @('auth', 'token') },
        @{ Name = 'other hostname'; Args = @('auth', 'token', '--hostname', 'example.com') },
        @{ Name = 'case change'; Args = @('Auth', 'token', '--hostname', 'github.com') },
        @{ Name = 'extra arguments'; Args = $allow + @('--help') },
        @{ Name = 'empty extra argument'; Args = $allow + @('') }
    )
    foreach ($test in $denied) {
        $psi = New-LiveStartInfo $Root 'unused.exe' $test.Args $envForTool
        $psi.FileName = $envForTool.TSS_GH_EXE
        $r = Invoke-LiveConsole $psi 'read-only gh rejection fixture' 5
        Assert-Fixture ($r.Code -ne 0 -and -not $r.Out -and $r.Err -like 'The live fixture only allows*' -and [IO.File]::ReadAllLines($marker).Length -eq 2) "read-only gh refused $($test.Name) before starting a child"
        $stderr += $r.Err
    }
    $psi = New-LiveStartInfo $Root 'unused.exe' $allow $envForTool
    $psi.FileName = $envForTool.TSS_GIT_EXE
    $r = Invoke-LiveConsole $psi 'disabled Git fixture' 5
    Assert-Fixture ($r.Code -ne 0 -and -not $r.Out -and $r.Err -like 'Live fixtures do not use Git*') 'the Git stand-in cannot forward even the allowed gh command'
    $stderr += $r.Err

    Assert-SignInCanaryAbsent -Canary $canary -Text $stderr -Roots $Root -Files @($envForTool.TSS_GH_EXE, $envForTool.TSS_GIT_EXE, $fakeGh)
    'PASS: read-only gh forwards just the exact token request and preserves its pipes and exit code; no canary leaks.'
}

function Test-SandboxSignInIsolation([string]$Root) {
    $ghBefore, $gitBefore = $env:TSS_GH_EXE, $env:TSS_GIT_EXE
    try {
        $inheritedGh = Join-Path $scratch 'inherited-gh.exe'
        $inheritedGit = Join-Path $scratch 'inherited-git.exe'
        $env:TSS_GH_EXE, $env:TSS_GIT_EXE = $inheritedGh, $inheritedGit
        Invoke-InSandbox -Root $Root -Body {
            $child = ([Diagnostics.ProcessStartInfo]::new()).EnvironmentVariables
            foreach ($tool in 'TSS_GH_EXE', 'TSS_GIT_EXE') {
                $path = $child[$tool]
                Assert-Fixture ($path -and ($path.StartsWith("$Root\", [StringComparison]::OrdinalIgnoreCase)) -and
                    -not (Test-Path -LiteralPath $path)) "the sandbox gives its child a missing executable for $tool instead of the inherited path"
            }
        }
        Assert-Fixture ($env:TSS_GH_EXE -eq $inheritedGh -and $env:TSS_GIT_EXE -eq $inheritedGit) 'sandbox restores both inherited tool paths'
        $caught = $false
        try { Invoke-InSandbox -Root $Root -Body { throw 'Fixture sandbox failure.' } }
        catch { $caught = $_.Exception.Message -eq 'Fixture sandbox failure.' }
        Assert-Fixture ($caught -and $env:TSS_GH_EXE -eq $inheritedGh -and $env:TSS_GIT_EXE -eq $inheritedGit) 'sandbox restores both tool paths when its body fails'
        $blocked = Join-Path $Root 'no-sign-in-tool.exe'
        [IO.File]::WriteAllText($blocked, 'inert fixture')
        $caught = $false
        try { Invoke-InSandbox -Root $Root -Body { throw 'The sandbox ran with a tool present.' } }
        catch { $caught = $_.Exception.Message -eq 'The sandbox path used to disable sign-in already exists.' }
        finally { Remove-Item -LiteralPath $blocked }
        Assert-Fixture $caught 'sandbox refuses a file at its disabled tool path'
    } finally { $env:TSS_GH_EXE, $env:TSS_GIT_EXE = $ghBefore, $gitBefore }
    'PASS: the sandbox disables both sign-in tools in its child only.'
}

function Test-AnonymousSignInIsolation([string]$Root) {
    $bin = Join-Path $Root 'bin'
    New-Item -ItemType Directory -Force $bin | Out-Null
    foreach ($tool in 'gh.exe', 'git.exe') {
        $file = Join-Path $bin $tool
        [IO.File]::WriteAllText($file, 'inert fixture')
        $refused = $false
        try { [void](Get-AnonymousAppEnv $Root) }
        catch { $refused = $_.Exception.Message -like 'Cannot isolate this run from*' }
        finally { Remove-Item -LiteralPath $file }
        Assert-Fixture $refused "anonymous launch refuses a visible $tool"
    }
    $ghBefore, $gitBefore = $env:TSS_GH_EXE, $env:TSS_GIT_EXE
    try {
        $env:TSS_GH_EXE = Join-Path $scratch 'inherited-gh.exe'
        $env:TSS_GIT_EXE = Join-Path $scratch 'inherited-git.exe'
        $child = (New-LiveStartInfo $Root 'unused.exe' @() (Get-AnonymousAppEnv $Root)).EnvironmentVariables
        Assert-Fixture ($child['PATH'] -eq $bin -and -not $child.ContainsKey('TSS_GH_EXE') -and -not $child.ContainsKey('TSS_GIT_EXE')) 'anonymous launch has no inherited tool overrides or outside PATH'
    } finally { $env:TSS_GH_EXE, $env:TSS_GIT_EXE = $ghBefore, $gitBefore }
    'PASS: anonymous runs refuse visible GitHub CLI and Git and clear inherited overrides.'
}

try {
    . "$PSScriptRoot\common.ps1"
    . "$PSScriptRoot\e2e-proxy.ps1"
    . "$PSScriptRoot\e2e-signin-fixtures.ps1"
    Test-SandboxSignInIsolation (Join-Path $scratch 'sandbox')
    Test-AnonymousSignInIsolation (Join-Path $scratch 'anonymous')

    $none = 'tiny-skill-sync:github-token', 'tiny-skill-sync-test', 'other:tiny-skill-sync-test:github-token', 'Tiny-skill-sync-test:github-token', 'git:https://github.com', '', $null
    $own = 'tiny-skill-sync-test:github-token', 'tiny-skill-sync-test:github-token-deadbeef', 'tiny-skill-sync-test:another-test'
    $selected = @(Select-TestCredentialTarget ($none + $own))
    Assert-Fixture (($selected -join '|') -ceq ($own -join '|')) 'only exact test-prefix targets selected, not the real target'
    Use-TestCredentialApi # Compile the interop without calling Credential Manager.
    'PASS: test credential target filter and interop compilation.'

    $canary = New-SignInCanary
    $wrong = New-SignInCanary
    Assert-Fixture ($canary -cmatch '^ghp_[A-Za-z]{36}$' -and $canary -cne $wrong) 'fresh token-shaped canaries'
    $caught = $false
    try { Assert-SignInCanaryAbsent -Canary $canary -Text "Authorization: Bearer $canary" } catch {
        $caught = $_.Exception.Message -eq 'The sign-in canary was found in captured text.'
    }
    Assert-Fixture $caught 'canary scan finds a leak without echoing it'
    foreach ($encoding in [Text.Encoding]::UTF8, [Text.Encoding]::Unicode, [Text.Encoding]::BigEndianUnicode) {
        Assert-Fixture (Test-SignInCanaryBytes ($encoding.GetBytes("before $canary after")) $canary) 'canary scan in the file encoding'
    }
    'PASS: canary generation and scan, including UTF-16.'

    $proxy = Start-ChaosProxy -SignInCanary $canary
    $repo = $proxy.ApiBase + '/repos/' + [TssProxy]::SignInRepo
    Assert-Fixture ((Ask-Fixture $repo).Code -eq 404) 'anonymous private repository returns 404'
    Assert-Fixture ((Ask-Fixture $repo $wrong).Code -eq 401) 'wrong credential returns 401'
    $viewer = Ask-Fixture ($proxy.ApiBase + '/user') $canary
    Assert-Fixture ($viewer.Code -eq 200 -and ($viewer.Body | ConvertFrom-Json).login -eq 'octocat') 'authenticated viewer'
    $metadata = Ask-Fixture $repo $canary
    Assert-Fixture ($metadata.Code -eq 200 -and ($metadata.Body | ConvertFrom-Json).default_branch -eq 'main') 'default branch'
    $branch = Ask-Fixture ($repo + '/git/matching-refs/heads/main?per_page=100&page=1') $canary
    Assert-Fixture ($branch.Code -eq 200 -and ($branch.Body | ConvertFrom-Json).ref -eq 'refs/heads/main') 'explicit branch'
    $commit = Ask-Fixture ($repo + '/commits/HEAD') $canary
    Assert-Fixture ($commit.Code -eq 200 -and $commit.Body -match '^[0-9a-f]{40}$') 'pinned commit'
    $url = $repo + '/git/trees/HEAD%3A?recursive=1'
    $listed = Ask-Fixture $url $canary
    $tree = $listed.Body | ConvertFrom-Json
    $blob = @($tree.tree | Where-Object { $_.path -eq [TssProxy]::SignInSkill })
    Assert-Fixture ($listed.Code -eq 200 -and -not $tree.truncated -and $blob.Count -eq 1 -and $listed.ETag) 'complete listing'
    Assert-Fixture ((Ask-Fixture $url $canary $listed.ETag).Code -eq 304) 'conditional listing'
    $file = Ask-Fixture ($proxy.RawBase + '/' + [TssProxy]::SignInRepo + '/' + $commit.Body + '/' + [TssProxy]::SignInSkill) $canary
    $size = [Text.Encoding]::UTF8.GetByteCount($file.Body)
    $hash = [Security.Cryptography.SHA1]::Create()
    try { $sha = [BitConverter]::ToString($hash.ComputeHash([Text.Encoding]::UTF8.GetBytes("blob $size`0$($file.Body)"))).Replace('-', '').ToLowerInvariant() }
    finally { $hash.Dispose() }
    Assert-Fixture ($file.Code -eq 200 -and $size -eq $blob[0].size -and $sha -ceq $blob[0].sha -and $file.Body -match 'name: wizard-skill') 'raw bytes match the listed blob'
    $locked = $false
    try { $proxy.SetMode('both', 'pass') } catch { $locked = $true }
    Assert-Fixture ($locked -and (Ask-Fixture ($proxy.ApiBase + '/path-not-to-log') $canary).Code -eq 404) 'pass mode refused; unknown requests answered locally'
    $viewerUrl = $proxy.ApiBase + '/user'
    $proxy.SetSignInAlternateCanary($wrong)
    Assert-Fixture ((Ask-Fixture $viewerUrl $wrong).Code -eq 200) 'the canned proxy can accept a separate saved credential'
    $proxy.SetSignInAlternateCanary('')
    Assert-Fixture ((Ask-Fixture $viewerUrl $wrong).Code -eq 401 -and (Ask-Fixture $viewerUrl $canary).Code -eq 200) 'revoking the saved credential leaves the fake CLI credential accepted'
    for ($i = 0; $i -lt 50 -and $proxy.Entries().Length -lt 13; $i++) { Start-Sleep -Milliseconds 20 }
    $log = $proxy.Entries() -join "`n"
    Assert-Fixture ($log -match 'repository -> 404 .*auth=no canary=no' -and $log -match 'repository -> 401 .*auth=yes canary=no' -and
        $log -match 'viewer -> 200 .*auth=yes canary=yes' -and -not $log.Contains('path-not-to-log')) 'proxy logs only canned labels and auth flags'
    Assert-SignInCanaryAbsent -Canary $canary -Text $log
    Assert-SignInCanaryAbsent -Canary $wrong -Text $log
    'PASS: local proxy authentication, revocation, fixture replies and redacted log.'

    $name = New-SignInFixtureVariableName
    $psi = New-SignInFixtureLaunch $scratch $proxy $canary $name 'dark' (Join-Path $scratch 'marks.txt')
    $child = $psi.EnvironmentVariables
    Assert-Fixture ($child['TSS_HOME'] -eq (Join-Path $scratch 'home') -and $child['TSS_SKILLS_DIR'] -eq (Join-Path $scratch 'skills') -and
        $child['TSS_API_BASE'] -eq $proxy.ApiBase -and $child['TSS_RAW_BASE'] -eq $proxy.RawBase -and
        $child['TSS_NO_APP_UPDATES'] -eq '1' -and $child['TSS_NO_SAVED_TOKEN'] -eq '1') 'app paths, endpoints and guards are isolated'
    Assert-Fixture ($child['TSS_GH_EXE'] -eq (Join-Path $scratch 'bin\gh.exe') -and $child['TSS_GIT_EXE'] -eq (Join-Path $scratch 'bin\git.exe') -and
        -not $child.ContainsKey('GITHUB_TOKEN') -and -not $child.ContainsKey('GH_TOKEN') -and
        $child[$name] -ceq $canary -and $null -eq [Environment]::GetEnvironmentVariable($name, 'Process')) 'only the child receives the generated variable; no inherited GitHub tokens'
    Assert-Fixture ($child['COPILOT_HOME'] -eq (Join-Path $scratch 'copilot-home') -and $child['COPILOT_CACHE_HOME'] -eq (Join-Path $scratch 'copilot-cache') -and
        $child['COPILOT_AUTO_UPDATE'] -eq 'false') 'two disposable Copilot paths with updates off'
    $rejected = $false
    $ordinaryProxy = [TssProxy]::new($proxy.Port)
    $alternateRefused = $false
    try { $ordinaryProxy.SetSignInAlternateCanary($wrong) }
    catch { $alternateRefused = $_.Exception.GetBaseException().Message -eq 'Only the offline sign-in fixture can accept a canary.' }
    try { [void](New-SignInFixtureLaunch $scratch $ordinaryProxy $canary $name 'dark' '') }
    catch { $rejected = $_.Exception.Message -eq 'The wizard needs the offline sign-in proxy.' }
    finally { $ordinaryProxy.Stop() }
    Assert-Fixture $alternateRefused 'a forwarding proxy cannot be configured to accept a canary'
    Assert-Fixture $rejected 'the wizard refuses a proxy that can forward to GitHub'
    $proxy.Stop()
    $proxy = $null
    'PASS: isolated child launch settings (without starting the app).'

    Build-SignInFixtureTools $scratch
    $toolEnv = Get-SignInFixtureToolEnv $scratch $canary
    $tokenArgs = @('auth', 'token', '--hostname', 'github.com')
    $loginArgs = @('auth', 'login', '--web', '--clipboard=false', '--hostname', 'github.com')
    $signedOut = Invoke-LiveConsole (New-LiveStartInfo $scratch 'gh.exe' $tokenArgs $toolEnv) 'fake gh token' 5
    Assert-Fixture ($signedOut.Code -eq 1 -and -not $signedOut.Out -and $signedOut.Text -match 'not signed in') 'gh starts signed out'
    $failed = Read-HeldTool (New-LiveStartInfo $scratch 'gh.exe' $loginArgs $toolEnv) 'gh-release' 'fail'
    Assert-Fixture ($failed.Code -eq 1 -and -not (Test-Path -LiteralPath (Join-Path $toolEnv.TSS_SIGNIN_FIXTURE_STATE 'gh-signed-in'))) 'gh login failure leaves it signed out'
    $succeeded = Read-HeldTool (New-LiveStartInfo $scratch 'gh.exe' $loginArgs $toolEnv) 'gh-release' 'ok'
    $signedIn = Invoke-LiveConsole (New-LiveStartInfo $scratch 'gh.exe' $tokenArgs $toolEnv) 'fake gh token' 5
    Assert-Fixture ($succeeded.Code -eq 0 -and $signedIn.Code -eq 0 -and $signedIn.Out.Trim() -ceq $canary) 'gh login success enables token retrieval'
    'PASS: fake gh sign-out, device code, release failure and success.'

    [IO.File]::WriteAllText((Join-Path $toolEnv.TSS_SIGNIN_FIXTURE_STATE 'gh-old'), '')
    $unsupported = Invoke-LiveConsole (New-LiveStartInfo $scratch 'gh.exe' $loginArgs $toolEnv) 'old fake gh login' 5
    Assert-Fixture ($unsupported.Code -eq 1 -and $unsupported.Text -like '*unknown flag: --clipboard*Usage: gh auth login*') 'old gh rejects clipboard with usage'
    $oldArgs = @('auth', 'login', '--web', '--hostname', 'github.com')
    $supported = Read-HeldTool (New-LiveStartInfo $scratch 'gh.exe' $oldArgs $toolEnv) 'gh-release' 'ok'
    $calls = [IO.File]::ReadAllLines((Join-Path $toolEnv.TSS_SIGNIN_FIXTURE_STATE 'gh-login-args.txt'))
    Assert-Fixture ($supported.Code -eq 0 -and $calls.Length -eq 2 -and $calls[0] -eq ($loginArgs -join ' ') -and $calls[1] -eq ($oldArgs -join ' ')) 'old gh signs in with supported flags and records both calls'
    Assert-SignInCanaryAbsent -Canary $canary -Text $unsupported.Text
    'PASS: old fake gh rejects the clipboard flag and accepts supported flags.'

    $gitConfig = New-LiveStartInfo $scratch 'git.exe' @('config', '--get-regexp', '^credential') $toolEnv
    $config = Invoke-LiveConsole $gitConfig 'fake git config' 5
    Assert-Fixture ($config.Code -eq 0 -and $config.Out.Trim() -ceq 'credential.helper=manager') 'git exposes the helper name'
    $noHelper = Join-Path $toolEnv.TSS_SIGNIN_FIXTURE_STATE 'git-no-helper'
    [IO.File]::WriteAllText($noHelper, '')
    $config = Invoke-LiveConsole $gitConfig 'fake git config' 5
    Assert-Fixture ($config.Code -eq 1 -and -not $config.Out) 'git can also report no helper'
    $gitArgs = @('-c', 'core.askPass=', '-c', 'credential.helper=', '-c', 'credential.helper=manager', 'credential', 'fill')
    $request = "protocol=https`nhost=github.com`n`n"
    [IO.File]::WriteAllText((Join-Path $toolEnv.TSS_SIGNIN_FIXTURE_STATE 'git-hold'), '')
    $filled = Read-HeldTool (New-LiveStartInfo $scratch 'git.exe' $gitArgs $toolEnv) 'git-release' 'ok' $request
    Assert-Fixture ($filled.Code -eq 0 -and ($filled.Out -split '\r?\n') -ccontains "password=$canary") 'git returns the credential on release, without waiting for EOF'
    Remove-Item -LiteralPath (Join-Path $toolEnv.TSS_SIGNIN_FIXTURE_STATE 'git-hold')
    [IO.File]::WriteAllText((Join-Path $toolEnv.TSS_SIGNIN_FIXTURE_STATE 'git-fail'), '')
    $closed = Invoke-LiveConsole (New-LiveStartInfo $scratch 'git.exe' @('credential', 'fill') $toolEnv) 'fake git fill' 5 $request
    Assert-Fixture ($closed.Code -eq 128 -and -not $closed.Out) 'git failure returns no credential'
    Assert-SignInCanaryAbsent -Canary $canary -Text @($signedOut.Text, $failed.Error, $succeeded.Error, $filled.Error, $closed.Text) -Roots $scratch
    'PASS: fake git discovery and credential fill; no canary saved or reported.'
    Test-ReadOnlyGh $scratch
} finally {
    if ($proxy) { $proxy.Stop() }
    $env:TEMP, $env:TMP = $saved
    Remove-Item -LiteralPath $scratch -Recurse -Force
}
