$ErrorActionPreference = 'Stop'

$projectDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$cargo = Join-Path $env:USERPROFILE '.cargo\bin\cargo.exe'
$msysBin = 'C:\msys64\mingw64\bin'
$targetDir = Join-Path $env:LOCALAPPDATA 'Temp\prplaucnher_temp\prplauncher-target'

if (-not (Test-Path $cargo)) {
    throw "Cargo was not found at $cargo"
}
if (-not (Test-Path (Join-Path $msysBin 'gcc.exe'))) {
    throw "The MSYS2 GNU linker was not found under $msysBin"
}

$env:PATH = "$msysBin;$env:USERPROFILE\.cargo\bin;$env:PATH"
$env:CARGO_TARGET_DIR = $targetDir

if ($args.Count -eq 1 -and $args[0] -eq '--check') {
    $existingExe = Join-Path $targetDir 'debug\prplauncher.exe'
    if (Test-Path $existingExe) {
        $inputs = @(Get-Item (Join-Path $projectDir 'Cargo.toml'), (Join-Path $projectDir 'Cargo.lock'))
        $inputs += Get-ChildItem (Join-Path $projectDir 'src') -Recurse -File -Filter '*.rs'
        $latestInput = ($inputs | Sort-Object LastWriteTimeUtc -Descending | Select-Object -First 1).LastWriteTimeUtc
        if ((Get-Item $existingExe).LastWriteTimeUtc -ge $latestInput) {
            & $existingExe --check
            exit $LASTEXITCODE
        }
    }
}

$commandArgs = @('+stable-x86_64-pc-windows-gnu', 'run', '--manifest-path', (Join-Path $projectDir 'Cargo.toml'), '--') + $args
& $cargo @commandArgs
exit $LASTEXITCODE
