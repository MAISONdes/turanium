<#
.SYNOPSIS
  Flux'in her surecinin (WebView2 alt surecleri dahil) bellek dokumunu gosterir.
  WS = working set (paylasilan DLL'ler dahil), Private = surece ozel bellek (gercek maliyet).
#>
param([string]$ProcessName = 'flux')

$root = Get-Process -Name $ProcessName -ErrorAction SilentlyContinue | Select-Object -First 1
if (-not $root) { Write-Error "'$ProcessName' calismiyor."; exit 1 }

$all = Get-CimInstance Win32_Process
$ids = @($root.Id)
do {
    $n = $ids.Count
    $ids = @($ids + ($all | Where-Object { $ids -contains $_.ParentProcessId -and $ids -notcontains $_.ProcessId } | ForEach-Object ProcessId)) | Select-Object -Unique
} while ($ids.Count -gt $n)

$rows = $all | Where-Object { $ids -contains $_.ProcessId } | ForEach-Object {
    $p = Get-Process -Id $_.ProcessId -ErrorAction SilentlyContinue
    if ($p) {
        $type = if ($_.CommandLine -match '--type=([\w-]+)') { $matches[1] } else { 'main' }
        [pscustomobject]@{
            Name    = $p.Name
            Type    = $type
            WS      = [math]::Round($p.WorkingSet64 / 1MB, 1)
            Private = [math]::Round($p.PrivateMemorySize64 / 1MB, 1)
        }
    }
}
$rows | Format-Table -AutoSize | Out-String | Write-Host
"Toplam  WS: {0:N1} MB   Private: {1:N1} MB" -f ($rows | Measure-Object WS -Sum).Sum, ($rows | Measure-Object Private -Sum).Sum
