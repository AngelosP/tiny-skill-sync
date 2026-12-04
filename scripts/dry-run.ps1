<#
.SYNOPSIS
  Shows what a check would change, and changes nothing.

.DESCRIPTION
  Without -Repo: 'tss check --dry-run' on the sandbox (the folders scripts\run.ps1 and scripts\tss.ps1 use).

  With -Repo: previews one repository from scratch. A throwaway settings folder and an empty skills folder are made
  in %TEMP%, the repository is added there, 'tss check --dry-run' lists what would be installed, and the throwaway
  folders are deleted. The real and sandbox settings and skills folders are not touched.

.PARAMETER Repo
  OWNER/NAME, or a GitHub URL of one folder: https://github.com/OWNER/NAME/tree/BRANCH/FOLDER

.PARAMETER UseToken
  Needs a signed-in GitHub CLI. Reads its sign-in through a read-only stand-in. The app does not read or save its
  own token and does not use Git. With -Repo, sends the token for that repository. Without -Repo, the sandbox's
  sources use it if needed or if they are set to send a token.

.PARAMETER Release
  Use the release build instead of the debug build.

.EXAMPLE
  scripts\dry-run.ps1
  scripts\dry-run.ps1 -Repo AngelosP/tiny-skill-sync-fixtures-public
  scripts\dry-run.ps1 -Repo AngelosP/tiny-skill-sync-fixtures-private -UseToken
#>
param([string]$Repo = '', [switch]$UseToken, [switch]$Release)

. "$PSScriptRoot\common.ps1"
$build = 'debug'
$cargoArgs = @('build', '--quiet', '--bin', 'tss')
if ($Release) { $build = 'release'; $cargoArgs += '--release' }
Use-Cargo
Push-Location $RepoRoot
try { Invoke-Native cargo $cargoArgs } finally { Pop-Location }
$exe = Join-Path (Get-ExeDir $build) 'tss.exe'

function Invoke-Tss([string[]]$Arguments) {
    $ErrorActionPreference = 'Continue'
    & $exe @Arguments | Out-Host
    return $LASTEXITCODE
}

function Assert-DryRunSignIn {
    $psi = New-Object Diagnostics.ProcessStartInfo
    $psi.FileName = $exe
    $psi.Arguments = 'token status'
    $psi.UseShellExecute = $false
    # Only the app reads the credential. Check its status message without printing the captured output.
    $status = Invoke-LiveConsole $psi 'Check the GitHub CLI sign-in for dry run' 15
    if ($status.Code -ne 0 -or ($status.Out -split '\r?\n') -cnotcontains 'GitHub CLI: signed in; its token is used.') {
        throw 'Dry run with -UseToken needs a signed-in GitHub CLI. Could not read its sign-in through the read-only stand-in.'
    }
}

if (-not $Repo -and -not $UseToken) {
    $code = Invoke-InSandbox { Invoke-Tss @('check', '--dry-run') }
    exit $code
}

$root = Join-Path $TempRoot ('tss-dryrun-' + [guid]::NewGuid().ToString('N').Substring(0, 8))
try {
    $tools = $null
    if ($UseToken) {
        try { $tools = New-LiveTokenToolEnv $root }
        catch { throw "Could not prepare the read-only GitHub CLI stand-in for -UseToken: $($_.Exception.Message)" }
    }
    $settingsRoot = if ($Repo) { $root } else { $Sandbox }
    $code = Invoke-InSandbox -Root $settingsRoot -ReadOnlyTools $tools -Body {
        if ($UseToken) { Assert-DryRunSignIn }
        if ($Repo) {
            $add = @('add', $Repo, '--yes')
            if ($UseToken) { $add += '--use-token' }
            $added = Invoke-Tss $add
            if ($added -ne 0) { return $added }
        }
        Invoke-Tss @('check', '--dry-run')
    }
} finally {
    if (Test-Path -LiteralPath $root) { Remove-Item -LiteralPath $root -Recurse -Force }
}
exit $code
