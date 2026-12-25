<#
.SYNOPSIS
Builds the Windows 1.0 release installers (NSIS) in two modes:

  - scene-vault-<version>-setup.exe     small package, no AI engine
  - scene-vault-<version>-ai-setup.exe  includes the PyInstaller sidecar,
    YuNet + SFace models and the bundled annotation font

.PARAMETER Version
Release version used for artifact names. Must match package.json,
Cargo.toml, tauri.conf.json and the Python engine.

.PARAMETER SkipAI
Build only the small package (no sidecar, no models).

.PARAMETER SignCertificatePath
Optional code-signing certificate (.pfx). When provided, the main exe,
the sidecar and the NSIS installers are signed with signtool; the PFX
password is read from the SIGN_CERT_PASSWORD environment variable.

.PARAMETER TimestampServer
Timestamp server URL used when signing (requires network at build time).

.PARAMETER SmokeTest
Runs only the release preflight: verifies unified versions and proves stale
installer cleanup removes old setup executables. It does not build, download,
tag, or write outside a temporary directory.

.EXAMPLE
./scripts/release-windows.ps1 -SkipAI
./scripts/release-windows.ps1
$env:SIGN_CERT_PASSWORD = "..." ; ./scripts/release-windows.ps1 -SignCertificatePath C:\certs\scene-vault.pfx
#>
param(
    [string]$Version = "1.0.0",
    [switch]$SkipAI,
    [string]$SignCertificatePath = "",
    [string]$TimestampServer = "http://timestamp.digicert.com",
    # Bump the unified version across the four version files before building.
    [string]$BumpVersion = "",
    # Create the annotated release tag (v<Version>) after a successful build.
    [switch]$CreateTag,
    # Publish the release announcement locally after packaging (never runs in CI).
    [switch]$Announce,
    # Optional CPU affinity mask (0 = unrestricted, use all logical CPUs).
    # Pass e.g. -AffinityMask 0x3FF when pinning build tools is desired.
    [int]$AffinityMask = 0,
    # Skip CPU pinning explicitly (kept for CLI/CI compatibility).
    [switch]$SkipAffinity,
    [switch]$SmokeTest
)

$ErrorActionPreference = "Stop"
Set-StrictMode -Version Latest

$RepoRoot = Split-Path -Parent $PSScriptRoot
Set-Location $RepoRoot

function Find-Tool([string]$Name, [string[]]$Fallbacks) {
    $cmd = Get-Command $Name -ErrorAction SilentlyContinue
    if ($cmd) { return $cmd.Source }
    foreach ($candidate in $Fallbacks) {
        if (Test-Path $candidate) { return $candidate }
    }
    throw "Required tool '$Name' was not found on PATH or in standard locations."
}

# Quote arguments that contain spaces so they survive the Start-Process
# ArgumentList round-trip.
function Quote-Arg([string]$Arg) {
    if ($Arg -match " ") { return '"' + $Arg + '"' }
    return $Arg
}

# Runs a native command through Start-Process and enforces a zero exit code.
# Output stays on the console (no redirects): in PowerShell 5.1, redirecting
# switches the child to the parent environment, whose PATH is unreliable under
# WSL-launched PowerShell, while a plain Start-Process inherits the full
# registry PATH (node/pnpm/cargo/python are all there on this machine).
# CPU affinity is inherited by every child from this PowerShell process (set
# below), so cargo -> rustc and node -> cmd chains stay on $AffinityMask.
function Run-Native([string]$FilePath, [string[]]$Arguments, [string]$LogBase) {
    $quoted = @($Arguments | ForEach-Object { Quote-Arg $_ })
    $process = Start-Process -FilePath $FilePath -ArgumentList $quoted -NoNewWindow -PassThru -Wait
    if ($process.ExitCode -ne 0) {
        $safeArguments = $Arguments.Clone()
        for ($i = 1; $i -lt $Arguments.Count; $i++) {
            if ($Arguments[$i - 1] -ieq "/p") { $safeArguments[$i] = "<REDACTED>" }
        }
        throw "Command failed (exit $($process.ExitCode)): $FilePath $($safeArguments -join ' ')"
    }
}

function Get-JsonValue([string]$Path, [string]$Key) {
    $json = Get-Content -Raw $Path | ConvertFrom-Json
    return $json.$Key
}

function Clear-StaleInstallers([string]$Directory, [string]$Filter = "*setup.exe") {
    if (Test-Path -LiteralPath $Directory) {
        Get-ChildItem -LiteralPath $Directory -Filter $Filter -File |
            Remove-Item -Force
        $checksums = Join-Path $Directory "SHA256SUMS.txt"
        if (Test-Path -LiteralPath $checksums -PathType Leaf) {
            Remove-Item -LiteralPath $checksums -Force
        }
    }
}

# WSL-launched PowerShell can keep reporting a running process after the child
# already finished. Run the native build tool through a lightweight wrapper
# that records the real exit code atomically only after the tool exits. A
# timeout that forces termination always fails rather than guessing from files.
function Invoke-TrackedBuild(
    [string]$FilePath,
    [string[]]$Arguments,
    [int]$TimeoutMinutes,
    [string]$Label
) {
    $runId = [guid]::NewGuid().ToString("N")
    $statusFile = Join-Path $env:TEMP "sv-build-status-$runId.txt"
    $specFile = Join-Path $env:TEMP "sv-build-spec-$runId.json"
    $wrapperFile = Join-Path $env:TEMP "sv-build-wrapper-$runId.ps1"
    $utf8NoBom = [System.Text.UTF8Encoding]::new($false)

    $specJson = @{
        filePath         = $FilePath
        arguments        = @($Arguments)
        statusFile       = $statusFile
        workingDirectory = $RepoRoot
    } | ConvertTo-Json -Depth 4
    [System.IO.File]::WriteAllText($specFile, $specJson, $utf8NoBom)

    $wrapperCode = @'
param([string]$SpecPath)
Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"
$utf8NoBom = [System.Text.UTF8Encoding]::new($false)
$spec = Get-Content -LiteralPath $SpecPath -Raw -Encoding UTF8 | ConvertFrom-Json
$code = 1
try {
    Set-Location -LiteralPath $spec.workingDirectory
    $argsList = @($spec.arguments)
    $global:LASTEXITCODE = $null
    # Native tools (PyInstaller, Cargo, Tauri CLI) write normal progress lines
    # to stderr; keep ErrorActionPreference = Continue around invocation so
    # Windows PowerShell 5.1 does not abort on native stderr output.
    $ErrorActionPreference = "Continue"
    & $spec.filePath @argsList
    $code = if ($null -ne $LASTEXITCODE) { [int]$LASTEXITCODE } else { 1 }
} catch {
    Write-Error $_
    $code = 1
} finally {
    $ErrorActionPreference = "Stop"
    $tmp = "$($spec.statusFile).tmp"
    [System.IO.File]::WriteAllText($tmp, "$code", $utf8NoBom)
    Move-Item -LiteralPath $tmp -Destination $spec.statusFile -Force
}
exit $code
'@
    [System.IO.File]::WriteAllText($wrapperFile, $wrapperCode, $utf8NoBom)

    $shellExe = (Get-Process -Id $PID).Path
    $wrapperArgs = @(
        "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass",
        "-File", (Quote-Arg $wrapperFile), (Quote-Arg $specFile)
    )
    $process = $null
    try {
        $process = Start-Process -FilePath $shellExe -ArgumentList $wrapperArgs -WorkingDirectory $RepoRoot -NoNewWindow -PassThru
        $deadline = (Get-Date).AddMinutes($TimeoutMinutes)
        while ((Get-Date) -lt $deadline) {
            if (Test-Path -LiteralPath $statusFile -PathType Leaf) {
                $rawCode = (Get-Content -LiteralPath $statusFile -Raw).Trim()
                $exitCode = 1
                if (-not [int]::TryParse($rawCode, [ref]$exitCode)) { $exitCode = 1 }
                # Give the wrapper a short grace period to exit naturally; if
                # WSL leaves the handle open after completion was recorded,
                # close the wrapper cleanly.
                $waitEnd = (Get-Date).AddSeconds(15)
                while (-not $process.HasExited -and (Get-Date) -lt $waitEnd) {
                    Start-Sleep -Milliseconds 500
                }
                if (-not $process.HasExited) {
                    Stop-Process -InputObject $process -Force -ErrorAction SilentlyContinue
                }
                if ($exitCode -ne 0) {
                    throw "$Label failed (exit $exitCode)"
                }
                return
            }
            if ($process.HasExited) {
                if (Test-Path -LiteralPath $statusFile -PathType Leaf) { continue }
                throw "$Label exited without recording completion status (exit $($process.ExitCode))"
            }
            Start-Sleep -Seconds 2
        }
        if (-not $process.HasExited) {
            # Kill the entire child tree (PyInstaller/node/cargo/makensis), not just the wrapper shell.
            $killProc = Start-Process -FilePath "taskkill.exe" -ArgumentList @("/PID", "$($process.Id)", "/T", "/F") -NoNewWindow -PassThru -Wait
            if ($killProc.ExitCode -ne 0 -and -not $process.HasExited) {
                Write-Warning "Failed to terminate timed-out process tree PID $($process.Id) (taskkill exit $($killProc.ExitCode))."
            }
        }
        throw "$Label timed out after $TimeoutMinutes minutes"
    } finally {
        foreach ($tempFile in @($statusFile, "$statusFile.tmp", $specFile, $wrapperFile)) {
            if (Test-Path -LiteralPath $tempFile) {
                Remove-Item -LiteralPath $tempFile -Force -ErrorAction SilentlyContinue
            }
        }
    }
}

# ---------------------------------------------------------------------------
# 1. Version consistency (app 1.0.0 must be unified everywhere)
# ---------------------------------------------------------------------------
if ($BumpVersion) {
    & (Join-Path $PSScriptRoot "bump-version.ps1") -Version $BumpVersion
    $Version = $BumpVersion
    Write-Host "[0/6] Bumped unified version to $BumpVersion"
}

$Expected = @{
    "package.json"              = (Get-JsonValue "package.json" "version")
    "src-tauri/Cargo.toml"      = ((Get-Content "src-tauri/Cargo.toml" | Select-String '^version = "([^"]+)"').Matches[0].Groups[1].Value)
    "src-tauri/tauri.conf.json" = (Get-JsonValue "src-tauri/tauri.conf.json" "version")
    "python/pyproject.toml"     = ((Get-Content "python/pyproject.toml" | Select-String '^version = "([^"]+)"').Matches[0].Groups[1].Value)
}
foreach ($entry in $Expected.GetEnumerator()) {
    if ($entry.Value -ne $Version) {
        throw "Version mismatch: $($entry.Key) is $($entry.Value), expected $Version."
    }
}
Write-Host "[1/6] Versions unified at $Version"

if ($SmokeTest) {
    $smokeRoot = Join-Path ([System.IO.Path]::GetTempPath()) ("scene-vault-release-smoke-" + [guid]::NewGuid())
    try {
        New-Item -ItemType Directory -Force -Path $smokeRoot | Out-Null
        $stale = Join-Path $smokeRoot "scene-vault-stale-setup.exe"
        [System.IO.File]::WriteAllText($stale, "stale")
        Clear-StaleInstallers $smokeRoot
        if (Test-Path $stale) { throw "Stale installer cleanup smoke test failed." }
        Write-Host "Release preflight smoke test passed (version consistency + stale artifact cleanup)."
    } finally {
        Remove-Item -Recurse -Force $smokeRoot -ErrorAction SilentlyContinue
    }
    exit 0
}

if ([Environment]::OSVersion.Platform -ne [PlatformID]::Win32NT) {
    throw "This release script must run on Windows (PyInstaller and NSIS require it)."
}

$LogDir = Join-Path $RepoRoot "dist-release"
New-Item -ItemType Directory -Force -Path $LogDir | Out-Null
Clear-StaleInstallers $LogDir "scene-vault-*-setup.exe"

# Tools are discovered from PATH first, then from standard install locations,
# so the script runs on a plain machine without manual PATH setup. pnpm is
# invoked through its JS entry point (node pnpm.cjs) because npm-style .cmd
# shims break under WSL-launched PowerShell.
$Node = Find-Tool "node" @("C:\Program Files\nodejs\node.exe")
$PnpmShim = Find-Tool "pnpm" @((Join-Path $env:APPDATA "npm/pnpm.cmd"))
# pnpm.cjs lives in a different place depending on the install layout (npm
# global install vs. GitHub Actions standalone pnpm), so probe both locations
# next to the discovered shim/exe instead of assuming a single layout.
$PnpmJs = @(
    (Join-Path (Split-Path -Parent $PnpmShim) "node_modules/pnpm/bin/pnpm.cjs"),
    (Join-Path (Split-Path -Parent $PnpmShim) "pnpm.cjs")
) | Where-Object { Test-Path $_ } | Select-Object -First 1
$Cargo = Find-Tool "cargo" @((Join-Path $env:USERPROFILE ".cargo/bin/cargo.exe"))
if (-not $PnpmJs) {
    Write-Host "  WARNING: pnpm.cjs not found next to '$PnpmShim'; invoking pnpm via its command entry"
}
$NpmGlobal = ""
if ($PnpmJs) { $NpmGlobal = Split-Path -Parent (Split-Path -Parent $PnpmJs) }
$env:Path = "$(Split-Path -Parent $Node);$NpmGlobal;$(Split-Path -Parent $Cargo);" + $env:Path
# Keep a moderate build-job budget for compiler memory stability and CI
# runners: default to min(16, logical CPU count) unless already overridden.
# Cargo jobs are separate from CPU affinity and from the application's
# image-thread limit.
if (-not $env:CARGO_BUILD_JOBS) {
    $defaultJobs = [Math]::Max(1, [Math]::Min(16, [Environment]::ProcessorCount))
    $env:CARGO_BUILD_JOBS = "$defaultJobs"
}
# Keep machine-specific home paths out of dependency panic locations in the
# shipped executable. Encoded flags preserve paths containing spaces and any
# existing compiler flags using Cargo's documented precedence.
$svRustFlags = @()
if ($env:CARGO_ENCODED_RUSTFLAGS) {
    $svRustFlags = @($env:CARGO_ENCODED_RUSTFLAGS -split [char]31)
} elseif ($env:RUSTFLAGS) {
    $svRustFlags = @($env:RUSTFLAGS -split '\s+' | Where-Object { $_ })
}
$svHomeRemap = "--remap-path-prefix=$($env:USERPROFILE)=build-user"
if ($svRustFlags -notcontains $svHomeRemap) { $svRustFlags += $svHomeRemap }
$env:CARGO_ENCODED_RUSTFLAGS = $svRustFlags -join [char]31
# Pin this PowerShell process (and child processes) only when an explicit
# non-zero -AffinityMask is requested and -SkipAffinity is not set.
if (-not $SkipAffinity -and $AffinityMask -gt 0) {
    try {
        (Get-Process -Id $PID).ProcessorAffinity = $AffinityMask
    } catch {
        Write-Host "  WARNING: could not pin CPU affinity (0x$('{0:X}' -f $AffinityMask)): $_"
    }
    Write-Host "[0/6] CPU affinity 0x$('{0:X}' -f $AffinityMask), CARGO_BUILD_JOBS=$($env:CARGO_BUILD_JOBS)"
} else {
    Write-Host "[0/6] CPU affinity unrestricted, CARGO_BUILD_JOBS=$($env:CARGO_BUILD_JOBS)"
}

# ---------------------------------------------------------------------------
# 2. Frontend production build
# ---------------------------------------------------------------------------
# Tools are invoked through their JS entry points with node directly. pnpm's
# lifecycle shell (cmd/sh) is unreliable in some environments (e.g. WSL-
# launched PowerShell), so `pnpm build` / `pnpm tauri build` are replaced by
# the equivalent node invocations. `pnpm install` still resolves the store.
Write-Host "[2/6] Building frontend"
$env:CI = "true"
if ($PnpmJs) {
    Run-Native $Node @($PnpmJs, "install") (Join-Path $LogDir "pnpm-install")
} else {
    Run-Native $PnpmShim @("install") (Join-Path $LogDir "pnpm-install")
}
Run-Native $Node @("node_modules/vue-tsc/bin/vue-tsc.js", "--noEmit") (Join-Path $LogDir "vue-tsc")
Run-Native $Node @("node_modules/vite/bin/vite.js", "build") (Join-Path $LogDir "vite-build")

# ---------------------------------------------------------------------------
# 3. Bundled font (shipped with its license in every installer)
# ---------------------------------------------------------------------------
$FontsDir = Join-Path $RepoRoot "src-tauri/resources/fonts"
New-Item -ItemType Directory -Force -Path $FontsDir | Out-Null
$FontFile = Join-Path $FontsDir "SmileySans-Oblique.ttf"
if (-not (Test-Path $FontFile)) {
    Write-Host "  Downloading SmileySans 得意黑 v2.0.1 (OFL-1.1)"
    $Zip = Join-Path $env:TEMP "smiley-sans-v2.0.1.zip"
    Invoke-WebRequest -UseBasicParsing `
        -Uri "https://github.com/atelier-anchor/smiley-sans/releases/download/v2.0.1/smiley-sans-v2.0.1.zip" `
        -OutFile $Zip
    Expand-Archive -Force -Path $Zip -DestinationPath $FontsDir
    Remove-Item -Force $Zip
}
if (-not (Test-Path (Join-Path $FontsDir "OFL.txt"))) {
    throw "OFL.txt is missing next to the bundled font; restore the tracked license before release."
}

# ---------------------------------------------------------------------------
# 4. AI package: sidecar + models (skipped with -SkipAI)
# ---------------------------------------------------------------------------
$SidecarExe = Join-Path $RepoRoot "src-tauri/binaries/scene-vault-ai-x86_64-pc-windows-msvc.exe"
if (-not $SkipAI) {
    $Python = Find-Tool "python" @(
        (Join-Path $env:LOCALAPPDATA "Programs/Python/Python312/python.exe"),
        (Join-Path $env:LOCALAPPDATA "Programs/Python/Python311/python.exe")
    )
    Write-Host "[3/6] Building AI sidecar (PyInstaller)"

    $ModelsDir = Join-Path $RepoRoot "src-tauri/resources/models"
    New-Item -ItemType Directory -Force -Path $ModelsDir | Out-Null
    $ModelUrls = @{
        "face_detection_yunet_2023mar.onnx"   = "https://github.com/opencv/opencv_zoo/raw/main/models/face_detection_yunet/face_detection_yunet_2023mar.onnx"
        "face_recognition_sface_2021dec.onnx" = "https://github.com/opencv/opencv_zoo/raw/main/models/face_recognition_sface/face_recognition_sface_2021dec.onnx"
    }
    foreach ($name in $ModelUrls.Keys) {
        $target = Join-Path $ModelsDir $name
        if (-not (Test-Path $target)) {
            Write-Host "  Downloading model $name"
            Invoke-WebRequest -UseBasicParsing -Uri $ModelUrls[$name] -OutFile $target
        }
    }

    $BuildVenv = Join-Path $env:TEMP "sv-ai-build-venv"
    $VenvPython = Join-Path $BuildVenv "Scripts/python.exe"
    $VenvCfg = Join-Path $BuildVenv "pyvenv.cfg"
    $VenvHealthy = $false
    if ((Test-Path -LiteralPath $VenvPython -PathType Leaf) -and (Test-Path -LiteralPath $VenvCfg -PathType Leaf)) {
        try {
            $probe = Start-Process -FilePath $VenvPython -ArgumentList @("-m", "pip", "--version") -NoNewWindow -PassThru -Wait
            $VenvHealthy = ($probe.ExitCode -eq 0)
        } catch {
            $VenvHealthy = $false
        }
    }
    if (-not $VenvHealthy) {
        if (Test-Path -LiteralPath $BuildVenv) {
            Write-Host "  Removing incomplete AI build venv at $BuildVenv"
            Remove-Item -LiteralPath $BuildVenv -Recurse -Force
            if (Test-Path -LiteralPath $BuildVenv) {
                throw "Failed to remove incomplete AI build venv at $BuildVenv"
            }
        }
        Run-Native $Python @("-m", "venv", $BuildVenv) (Join-Path $LogDir "venv-create")
    }
    Run-Native $VenvPython @("-m", "pip", "install", "--quiet", "--upgrade", "pip") (Join-Path $LogDir "pip-upgrade")
    Run-Native $VenvPython @("-m", "pip", "install", "--quiet", "-e", "./python[vision,packaging]") (Join-Path $LogDir "pip-install")

    New-Item -ItemType Directory -Force -Path (Split-Path -Parent $SidecarExe) | Out-Null
    $DistPath = Join-Path $env:TEMP "sv-ai-dist"
    # Remove stale artifacts from earlier runs so the poll cannot mistake them
    # for the fresh build (this bug shipped an old installer once).
    $sidecarPath = Join-Path $DistPath "scene-vault-ai.exe"
    if (Test-Path -LiteralPath $sidecarPath) { Remove-Item -LiteralPath $sidecarPath -Force }
    Invoke-TrackedBuild $VenvPython @(
        "-m", "PyInstaller", "--noconfirm", "--clean",
        "--onefile", "--name", "scene-vault-ai",
        "--distpath", $DistPath,
        "python/sidecar.py"
    ) 30 "PyInstaller sidecar build"
    if (-not (Test-Path -LiteralPath $sidecarPath -PathType Leaf) -or (Get-Item -LiteralPath $sidecarPath).Length -le 0) {
        throw "PyInstaller exited cleanly but did not produce a non-empty scene-vault-ai.exe"
    }
    Copy-Item -Force $sidecarPath $SidecarExe
    Write-Host "  Sidecar -> $SidecarExe"
} else {
    Write-Host "[3/6] Skipping AI sidecar and models (-SkipAI)"
}

# ---------------------------------------------------------------------------
# 5. Tauri builds (NSIS) - small package, then AI variant via config merge
# ---------------------------------------------------------------------------
function Build-Installer([string]$ConfigArg, [string]$OutputName) {
    # beforeBuildCommand is empty in tauri.conf.json: PATH resolution is
    # unreliable in some environments (WSL-launched PowerShell), so the
    # frontend is built explicitly in step 2 and cargo is passed by absolute
    # path through --runner.
    $arguments = @("node_modules/@tauri-apps/cli/tauri.js", "build", "--bundles", "nsis", "--runner", $Cargo)
    if ($ConfigArg) { $arguments += @("--config", $ConfigArg) }
    Write-Host "[4/6] tauri build $ConfigArg"

    $nsis = Join-Path $RepoRoot "src-tauri/target/release/bundle/nsis"
    # Remove stale installers from earlier runs so only the installer produced
    # by THIS build can be picked up.
    Clear-StaleInstallers $nsis
    Invoke-TrackedBuild $Node $arguments 60 "Tauri NSIS build ($OutputName)"

    $installer = Get-ChildItem -LiteralPath $nsis -Filter "*setup.exe" -File -ErrorAction SilentlyContinue |
        Sort-Object LastWriteTime -Descending | Select-Object -First 1
    if (-not $installer -or $installer.Length -le 0) {
        throw "Tauri NSIS build exited cleanly but no non-empty installer was found under $nsis"
    }
    $output = Join-Path $LogDir $OutputName
    Copy-Item -Force $installer.FullName $output
    Write-Host "  $OutputName ($([math]::Round($installer.Length / 1MB, 1)) MB)"
    return $output
}

$SmallInstaller = Build-Installer "" "scene-vault-$Version-setup.exe"
$AiInstaller = $null
if (-not $SkipAI) {
    $AiInstaller = Build-Installer "src-tauri/tauri.ai.conf.json" "scene-vault-$Version-ai-setup.exe"
}

# ---------------------------------------------------------------------------
# 6. Optional code signing (only when a certificate is provided)
# ---------------------------------------------------------------------------
if ($SignCertificatePath) {
    $Signtool = Find-Tool "signtool" @(
        (Get-ChildItem "C:\Program Files (x86)\Windows Kits\10\bin\*\x64\signtool.exe" -ErrorAction SilentlyContinue |
            Sort-Object FullName -Descending | Select-Object -First 1 -ExpandProperty FullName)
    )
    $Password = $env:SIGN_CERT_PASSWORD
    $Common = @("sign", "/fd", "SHA256", "/f", $SignCertificatePath, "/tr", $TimestampServer, "/td", "SHA256")
    if ($Password) { $Common += @("/p", $Password) }
    foreach ($file in @($SmallInstaller, $AiInstaller)) {
        if ($file -and (Test-Path $file)) {
            Run-Native $Signtool ($Common + $file) (Join-Path $LogDir "sign")
        }
    }
    if (-not $SkipAI) {
        Run-Native $Signtool ($Common + $SidecarExe) (Join-Path $LogDir "sign-sidecar")
        $MainExe = Join-Path $RepoRoot "src-tauri/target/release/scene_vault.exe"
        if (Test-Path $MainExe) { Run-Native $Signtool ($Common + $MainExe) (Join-Path $LogDir "sign-main") }
    }
}

# Hash the final signed bytes of this run's installers only.
$checksumLines = @($SmallInstaller, $AiInstaller) | Where-Object { $_ } |
    Sort-Object { [System.IO.Path]::GetFileName($_) } | ForEach-Object {
        $hash = (Get-FileHash -LiteralPath $_ -Algorithm SHA256).Hash.ToLowerInvariant()
        "$hash  $([System.IO.Path]::GetFileName($_))"
    }
[System.IO.File]::WriteAllText(
    (Join-Path $LogDir "SHA256SUMS.txt"),
    ($checksumLines -join "`n") + "`n",
    [System.Text.UTF8Encoding]::new($false)
)

if ($CreateTag) {
    git tag -a "v$Version" -m "Scene Vault $Version"
    Write-Host "  Created tag v$Version (push with: git push github v$Version)"
}

if ($Announce) {
    if ($env:CI -eq "true" -or $env:GITHUB_ACTIONS -eq "true") {
        Write-Host "  Skipping -Announce inside CI environment."
    } else {
        Write-Host "  Publishing release announcement for v$Version..."
        Run-Native $Node @("scripts/announce-release.mjs", "--version", "v$Version") (Join-Path $LogDir "announce")
    }
}

Write-Host "[5/6] Done. Artifacts:"
Get-ChildItem $LogDir -Filter "scene-vault-*-setup.exe" | ForEach-Object {
    Write-Host ("  {0}  {1} MB" -f $_.Name, [math]::Round($_.Length / 1MB, 1))
}
Write-Host "[6/6] Next: install on a clean Windows machine and run the Windows acceptance checklist (see docs/CAPTURE_WORKFLOW.md)."
