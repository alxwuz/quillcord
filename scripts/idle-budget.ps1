# Runs `quillcord --bench-idle` and fails if, after settling, it uses 25 MB or
# more of private memory (Task Manager's "Memory" column) or more than 0.5% of
# one CPU core while idle. Run locally: ./scripts/idle-budget.ps1
param(
    [string]$Exe = "target/release/quillcord.exe",
    [double]$MaxPrivateMB = 25,
    [double]$MaxIdleCpuPercent = 0.5
)
$ErrorActionPreference = "Stop"

$process = Start-Process -FilePath $Exe -ArgumentList "--bench-idle", "90" -PassThru
Start-Sleep -Seconds 20
$process.Refresh()
if ($process.HasExited) { throw "quillcord exited early with code $($process.ExitCode)" }
$cpuStart = $process.TotalProcessorTime.TotalSeconds
Start-Sleep -Seconds 60
$process.Refresh()
$cpuEnd = $process.TotalProcessorTime.TotalSeconds
$counter = Get-Counter "\Process($($process.ProcessName))\Working Set - Private"
$privateMB = [math]::Round($counter.CounterSamples[0].CookedValue / 1MB, 1)
$workingSetMB = [math]::Round($process.WorkingSet64 / 1MB, 1)
$idleCpu = [math]::Round(($cpuEnd - $cpuStart) / 60 * 100, 2)
$process.WaitForExit(60000) | Out-Null

$report = "Idle budget: private memory $privateMB MB (limit $MaxPrivateMB), total working set $workingSetMB MB (info only), idle CPU $idleCpu% of one core (limit $MaxIdleCpuPercent%)"
Write-Output $report
if ($env:GITHUB_STEP_SUMMARY) { $report | Out-File -Append $env:GITHUB_STEP_SUMMARY }
if ($privateMB -ge $MaxPrivateMB) { throw "Private memory $privateMB MB is over the $MaxPrivateMB MB budget" }
if ($idleCpu -gt $MaxIdleCpuPercent) { throw "Idle CPU $idleCpu% is over the $MaxIdleCpuPercent% budget" }
