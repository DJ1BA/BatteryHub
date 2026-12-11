param(
    [Parameter(Mandatory)] [string] $Exe,
    [ValidateRange(60, 900)] [int] $Seconds = 125,
    [ValidateRange(5, 120)] [int] $WarmupSeconds = 15,
    [string] $Output
)

$ErrorActionPreference = 'Stop'

function Measure-Widget($Process, [string] $StatusFile) {
    $snapshot = Get-Content -LiteralPath $StatusFile -Raw | ConvertFrom-Json
    if (-not $snapshot.widget_running -or ($snapshot.n9.auto -and -not $snapshot.n9.paused)) {
        throw 'Expected a running BatteryHub widget with hardware automation disabled in the benchmark profile.'
    }
    $Process.Refresh()
    $cpuStart = $Process.TotalProcessorTime.TotalSeconds
    $samples = [Collections.Generic.List[object]]::new()
    $clock = [Diagnostics.Stopwatch]::StartNew()
    while ($clock.Elapsed.TotalSeconds -lt $Seconds) {
        $Process.Refresh()
        if ($Process.HasExited) { throw 'BatteryHub exited during the sample.' }
        $samples.Add([pscustomobject]@{
            private_mib = $Process.PrivateMemorySize64 / 1MB
            working_mib = $Process.WorkingSet64 / 1MB
            handles = $Process.HandleCount
            threads = $Process.Threads.Count
        })
        Start-Sleep -Seconds 1
    }
    $Process.Refresh()
    $elapsed = $clock.Elapsed.TotalSeconds
    $cpu = ($Process.TotalProcessorTime.TotalSeconds - $cpuStart) / $elapsed * 100
    $finalSnapshot = Get-Content -LiteralPath $StatusFile -Raw | ConvertFrom-Json
    if (-not $finalSnapshot.widget_running -or ($finalSnapshot.n9.auto -and -not $finalSnapshot.n9.paused)) {
        throw 'BatteryHub did not remain in the isolated benchmark state.'
    }
    [pscustomobject]@{
        scenario = 'widget'
        seconds = [math]::Round($elapsed, 2)
        samples = $samples.Count
        cpu_percent_one_core = [math]::Round($cpu, 4)
        private_average_mib = [math]::Round(($samples.private_mib | Measure-Object -Average).Average, 2)
        private_peak_mib = [math]::Round(($samples.private_mib | Measure-Object -Maximum).Maximum, 2)
        working_average_mib = [math]::Round(($samples.working_mib | Measure-Object -Average).Average, 2)
        working_peak_mib = [math]::Round(($samples.working_mib | Measure-Object -Maximum).Maximum, 2)
        handles_peak = ($samples.handles | Measure-Object -Maximum).Maximum
        handles_delta = $samples[-1].handles - $samples[0].handles
        threads_peak = ($samples.threads | Measure-Object -Maximum).Maximum
        devices_reported = @($finalSnapshot.devices).Count
    }
}

$binary = Get-Item -LiteralPath $Exe
$run = [guid]::NewGuid().ToString('N')
$reports = $Output
if ($reports) { $reports = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Output) }
$profile = Join-Path ([IO.Path]::GetTempPath()) "batteryhub-runtime-$run"
$registry = "Software\BatteryHubBench\$run"
$registryFull = "HKCU:\$registry"
$temporarySettings = Join-Path $registryFull 'Software\BatteryHub\Taskbar'
$statusFile = Join-Path $profile 'BatteryHub\Taskbar\status.json'
$process = $null
try {
    New-Item -ItemType Directory -Path $profile | Out-Null
    New-Item -Path $temporarySettings -Force | Out-Null
    New-ItemProperty -LiteralPath $temporarySettings -Name RefreshMinutes -PropertyType DWord -Value 1 | Out-Null
    New-ItemProperty -LiteralPath $temporarySettings -Name N9AutomationPaused -PropertyType DWord -Value 1 | Out-Null
    $info = [Diagnostics.ProcessStartInfo]::new($binary.FullName)
    $info.UseShellExecute = $false
    $info.EnvironmentVariables['BH_SECOND_INSTANCE'] = '1'
    $info.EnvironmentVariables['BH_REG_ROOT'] = $registry
    $info.EnvironmentVariables['LOCALAPPDATA'] = $profile
    $info.EnvironmentVariables.Remove('BH_DEBUG')
    $process = [Diagnostics.Process]::Start($info)
    Start-Sleep -Seconds $WarmupSeconds
    if ($process.HasExited -or -not (Test-Path -LiteralPath $statusFile)) { throw 'BatteryHub did not finish starting in the isolated benchmark profile.' }

    $result = [pscustomobject]@{
        version = $binary.VersionInfo.ProductVersion
        windows_build = [Environment]::OSVersion.Version.Build
        refresh_minutes = 1
        warmup_seconds = $WarmupSeconds
        results = @(Measure-Widget $process $statusFile)
    } | ConvertTo-Json -Depth 4
    if ($reports) { Set-Content -LiteralPath $reports -Value $result -Encoding UTF8 }
    $result
} finally {
    if ($process -and -not $process.HasExited) { Stop-Process -InputObject $process; $process.WaitForExit() }
    # These are uniquely named per run and the script creates both roots before use.
    if (Test-Path -LiteralPath $registryFull) { Remove-Item -LiteralPath $registryFull -Recurse }
    $expectedProfile = Join-Path ([IO.Path]::GetFullPath([IO.Path]::GetTempPath())) "batteryhub-runtime-$run"
    if ([IO.Path]::GetFullPath($profile) -eq $expectedProfile -and (Test-Path -LiteralPath $profile)) {
        Remove-Item -LiteralPath $profile -Recurse
    }
}
