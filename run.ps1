$ErrorActionPreference = 'Stop'

$projectDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$cargo = Join-Path $env:USERPROFILE '.cargo\bin\cargo.exe'
$msysBin = 'C:\msys64\mingw64\bin'
$targetDir = Join-Path $env:LOCALAPPDATA 'Temp\prplaucnher_temp\prplauncher-target'
$releaseExe = Join-Path $targetDir 'release\prplauncher.exe'

if (-not (Test-Path -LiteralPath $cargo)) {
    throw "Cargo was not found at $cargo"
}
if (-not (Test-Path -LiteralPath (Join-Path $msysBin 'gcc.exe'))) {
    throw "The MSYS2 GNU linker was not found under $msysBin"
}

$env:PATH = "$msysBin;$env:USERPROFILE\.cargo\bin;$env:PATH"
$env:CARGO_TARGET_DIR = $targetDir

if ($args.Count -eq 1 -and $args[0] -eq '--check' -and (Test-Path -LiteralPath $releaseExe)) {
    $inputs = @(
        Get-Item -Path @(
            (Join-Path $projectDir 'Cargo.toml')
            (Join-Path $projectDir 'Cargo.lock')
            (Join-Path $projectDir 'build.rs')
            (Join-Path $projectDir 'prplauncher.rc')
            (Join-Path $projectDir '.cargo\config.toml')
        )
    )
    $inputs += Get-ChildItem (Join-Path $projectDir 'src') -Recurse -File
    $latestInput = ($inputs | Sort-Object LastWriteTimeUtc -Descending | Select-Object -First 1).LastWriteTimeUtc
    if ((Get-Item -LiteralPath $releaseExe).LastWriteTimeUtc -ge $latestInput) {
        & $releaseExe --check
        exit $LASTEXITCODE
    }
}

$cargoArguments = @(
    '+stable-x86_64-pc-windows-gnu',
    'build',
    '--release',
    '--bin', 'prplauncher',
    '--manifest-path', (Join-Path $projectDir 'Cargo.toml')
)
& $cargo @cargoArguments
if ($LASTEXITCODE -ne 0) {
    exit $LASTEXITCODE
}

if (-not (Test-Path -LiteralPath $releaseExe)) {
    throw "Release launcher was not created at $releaseExe"
}
& $releaseExe @args
exit $LASTEXITCODE
