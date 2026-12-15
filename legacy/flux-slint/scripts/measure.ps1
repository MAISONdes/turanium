<#
.SYNOPSIS
  Flux'in ve tum alt sureclerinin (WebView2 dahil) CPU ve RAM kullanimini olcer.
.EXAMPLE
  .\measure.ps1 -Seconds 60
  .\measure.ps1 -ProcessName notepad -Seconds 10   # betigi denemek icin
#>
param(
    [string]$ProcessName = 'flux',
    [int]$Seconds = 30
)

function Get-Tree([int]$RootId) {
    $all = Get-CimInstance Win32_Process | Select-Object ProcessId, ParentProcessId
    $ids = [System.Collections.Generic.List[int]]::new()
    $ids.Add($RootId)
    $i = 0
    while ($i -lt $ids.Count) {
        $all | Where-Object { $_.ParentProcessId -eq $ids[$i] } | ForEach-Object {
            if (-not $ids.Contains([int]$_.ProcessId)) { $ids.Add([int]$_.ProcessId) }
        }
        $i++
    }
    return $ids
}

$root = Get-Process -Name $ProcessName -ErrorAction SilentlyContinue | Select-Object -First 1
if (-not $root) { Write-Error "'$ProcessName' calismiyor."; exit 1 }

$cores = [Environment]::ProcessorCount
$cpuSamples = @(); $ramSamples = @()

$prevCpu = $null
for ($s = 0; $s -le $Seconds; $s++) {
    $ids = Get-Tree $root.Id
    $procs = $ids | ForEach-Object { Get-Process -Id $_ -ErrorAction SilentlyContinue }
    $cpuMs = ($procs | ForEach-Object { $_.TotalProcessorTime.TotalMilliseconds } | Measure-Object -Sum).Sum
    $ramMb = ($procs | Measure-Object -Property WorkingSet64 -Sum).Sum / 1MB
    if ($null -ne $prevCpu) {
        $pct = [math]::Max(0, ($cpuMs - $prevCpu) / (1000 * $cores) * 100)
        $cpuSamples += $pct
        $ramSamples += $ramMb
        Write-Host ("{0,3}s  CPU {1,6:N2}%  RAM {2,7:N1} MB  ({3} surec)" -f $s, $pct, $ramMb, $procs.Count)
    }
    $prevCpu = $cpuMs
    if ($s -lt $Seconds) { Start-Sleep -Seconds 1 }
}

$cpuStat = $cpuSamples | Measure-Object -Average -Maximum
$ramStat = $ramSamples | Measure-Object -Average -Maximum
Write-Host ""
Write-Host ("Ortalama CPU: {0:N2}%   Tepe CPU: {1:N2}%" -f $cpuStat.Average, $cpuStat.Maximum)
Write-Host ("Ortalama RAM: {0:N1} MB  Tepe RAM: {1:N1} MB" -f $ramStat.Average, $ramStat.Maximum)
