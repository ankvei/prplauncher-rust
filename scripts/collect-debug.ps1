param(
    [string]$MinecraftDir = (Join-Path $env:APPDATA ".minecraft"),
    [string]$OutputPath
)

$ErrorActionPreference = "Stop"
if (-not (Test-Path -LiteralPath $MinecraftDir -PathType Container)) {
    throw "Minecraft folder was not found: $MinecraftDir"
}

$timestamp = Get-Date -Format "yyyyMMdd-HHmmss"
if ([string]::IsNullOrWhiteSpace($OutputPath)) {
    $OutputPath = Join-Path $env:TEMP "PRPLauncher-debug-$timestamp.zip"
}
$OutputPath = [System.IO.Path]::GetFullPath($OutputPath)
$staging = Join-Path $env:TEMP "prplauncher-debug-$PID-$timestamp"
New-Item -ItemType Directory -Force -Path $staging | Out-Null

try {
    $report = [System.Collections.Generic.List[string]]::new()
    $report.Add("PRP Launcher diagnostic bundle")
    $report.Add("Collected: $(Get-Date -Format o)")
    $report.Add("Windows: $([System.Environment]::OSVersion.VersionString)")
    $report.Add("Architecture: $([System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture)")
    $report.Add("Minecraft directory: $MinecraftDir")
    $report.Add("")
    $report.Add("Rust toolchain:")
    $report.Add((rustc --version 2>&1 | Out-String).Trim())
    $report.Add((cargo --version 2>&1 | Out-String).Trim())
    $report.Add("")
    $repository = Split-Path -Parent $PSScriptRoot
    $report.Add("Repository state:")
    $report.Add((git -C $repository status --short 2>&1 | Out-String).Trim())
    $report | Set-Content -LiteralPath (Join-Path $staging "diagnostic-info.txt") -Encoding utf8

    $candidates = [System.Collections.Generic.List[System.IO.FileInfo]]::new()
    $buildLogDirectory = Join-Path $env:TEMP "prplauncher-debug-builds"
    if (Test-Path -LiteralPath $buildLogDirectory -PathType Container) {
        Get-ChildItem -LiteralPath $buildLogDirectory -File |
            Sort-Object LastWriteTime -Descending |
            Select-Object -First 10 |
            ForEach-Object { $candidates.Add($_) }
    }

    $launcherLogs = Join-Path $MinecraftDir ".prplauncher\logs"
    if (Test-Path -LiteralPath $launcherLogs -PathType Container) {
        Get-ChildItem -LiteralPath $launcherLogs -File -Filter "launcher-debug-*.log" |
            Sort-Object LastWriteTime -Descending |
            Select-Object -First 5 |
            ForEach-Object { $candidates.Add($_) }
    }

    $gameDirectories = [System.Collections.Generic.List[string]]::new()
    $gameDirectories.Add($MinecraftDir)
    $versionsDirectory = Join-Path $MinecraftDir "versions"
    if (Test-Path -LiteralPath $versionsDirectory -PathType Container) {
        Get-ChildItem -LiteralPath $versionsDirectory -Directory |
            ForEach-Object { $gameDirectories.Add($_.FullName) }
    }
    foreach ($gameDirectory in $gameDirectories) {
        $logsDirectory = Join-Path $gameDirectory "logs"
        $crashDirectory = Join-Path $gameDirectory "crash-reports"
        if (Test-Path -LiteralPath $logsDirectory -PathType Container) {
            $latest = Join-Path $logsDirectory "latest.log"
            if (Test-Path -LiteralPath $latest -PathType Leaf) {
                $candidates.Add((Get-Item -LiteralPath $latest))
            }
        }
        if (Test-Path -LiteralPath $crashDirectory -PathType Container) {
            Get-ChildItem -LiteralPath $crashDirectory -File -Filter "*.txt" |
                Sort-Object LastWriteTime -Descending |
                Select-Object -First 3 |
                ForEach-Object { $candidates.Add($_) }
        }
        Get-ChildItem -LiteralPath $gameDirectory -File -Filter "hs_err_pid*.log" -ErrorAction SilentlyContinue |
            ForEach-Object { $candidates.Add($_) }
    }

    $index = 0
    foreach ($file in ($candidates | Sort-Object FullName -Unique)) {
        $index++
        $destination = Join-Path $staging ("{0:D2}-{1}" -f $index, $file.Name)
        Copy-Item -LiteralPath $file.FullName -Destination $destination
    }

    if ($candidates.Count -eq 0) {
        "No launcher, Minecraft, crash-report, or JVM error logs were found." |
            Set-Content -LiteralPath (Join-Path $staging "no-logs-found.txt") -Encoding utf8
    }

    $parent = Split-Path -Parent $OutputPath
    if (-not (Test-Path -LiteralPath $parent -PathType Container)) {
        New-Item -ItemType Directory -Force -Path $parent | Out-Null
    }
    Compress-Archive -Path (Join-Path $staging "*") -DestinationPath $OutputPath -Force
    Write-Host "Diagnostic bundle created: $OutputPath"
    Write-Host "Review the files before sharing; logs may contain usernames, local paths, server addresses, or chat."
}
finally {
    Remove-Item -LiteralPath $staging -Recurse -Force -ErrorAction SilentlyContinue
}
