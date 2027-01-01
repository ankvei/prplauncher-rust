param(
    [ValidateSet("check", "build", "release", "test", "run")]
    [string]$Task = "build"
)

$ErrorActionPreference = "Stop"
$repository = Split-Path -Parent $PSScriptRoot
$target = "x86_64-pc-windows-msvc"
$vswhere = Join-Path ${env:ProgramFiles(x86)} "Microsoft Visual Studio\Installer\vswhere.exe"

if (-not (Test-Path -LiteralPath $vswhere)) {
    throw "vswhere.exe was not found. Install Visual Studio Build Tools 2022 with the C++ build tools workload."
}

$vsInstallation = & $vswhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
if ($LASTEXITCODE -ne 0 -or [string]::IsNullOrWhiteSpace(($vsInstallation | Select-Object -First 1))) {
    throw "No Visual Studio installation with the x64 MSVC toolchain was found."
}
$vsInstallation = ($vsInstallation | Select-Object -First 1).Trim()
$devCmd = Join-Path $vsInstallation "Common7\Tools\VsDevCmd.bat"
if (-not (Test-Path -LiteralPath $devCmd)) {
    throw "VsDevCmd.bat was not found at $devCmd"
}

$commandLine = '"' + $devCmd + '" -no_logo -arch=amd64 -host_arch=amd64 >nul && set'
$environmentLines = & $env:ComSpec /d /s /c $commandLine
if ($LASTEXITCODE -ne 0) {
    throw "Could not initialize the MSVC developer environment."
}
foreach ($line in $environmentLines) {
    $separator = $line.IndexOf('=')
    if ($separator -gt 0) {
        $name = $line.Substring(0, $separator)
        $value = $line.Substring($separator + 1)
        [Environment]::SetEnvironmentVariable($name, $value, "Process")
    }
}

$linker = Get-Command link.exe -ErrorAction SilentlyContinue
if (-not $linker) {
    throw "MSVC environment loaded, but link.exe is still unavailable."
}

$env:RUST_BACKTRACE = "full"
$env:PRP_DEBUG_LOG = "1"
$buildLogDirectory = Join-Path $env:TEMP "prplauncher-debug-builds"
New-Item -ItemType Directory -Force -Path $buildLogDirectory | Out-Null
$buildLog = Join-Path $buildLogDirectory ("{0}-{1}.log" -f $Task, (Get-Date -Format "yyyyMMdd-HHmmss"))

Write-Host "MSVC linker: $($linker.Source)"
Write-Host "Target: $target"
Write-Host "Task: $Task"
Write-Host "Build output log: $buildLog"
Write-Host "Launcher diagnostics: <MinecraftDir>\.prplauncher\logs\launcher-debug-*.log"

$cargoArguments = switch ($Task) {
    "check" { @("check", "--target", $target) }
    "build"   { @("build", "--target", $target) }
    "release" { @("build", "--release", "--target", $target) }
    "test"    { @("test", "--target", $target) }
    "run"   { @("run", "--target", $target) }
}

$cargo = (Get-Command cargo.exe -ErrorAction Stop).Source
$stderrLog = "$buildLog.stderr"
Write-Host "Build stderr log: $stderrLog"
$process = Start-Process `
    -FilePath $cargo `
    -ArgumentList $cargoArguments `
    -WorkingDirectory $repository `
    -NoNewWindow `
    -Wait `
    -PassThru `
    -RedirectStandardOutput $buildLog `
    -RedirectStandardError $stderrLog
Get-Content -LiteralPath $buildLog
if (Test-Path -LiteralPath $stderrLog) {
    Get-Content -LiteralPath $stderrLog
}
exit $process.ExitCode
