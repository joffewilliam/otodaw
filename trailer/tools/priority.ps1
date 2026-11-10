# Gives the trailer's copy of the app and its plugin hosts high priority, so filming the page
# doesn't make a plugin miss an audio block.
$mine = [int](Get-Content (Join-Path $PSScriptRoot "..\work\app\pid.txt"))
(Get-Process -Id $mine).PriorityClass = "High"
Get-CimInstance Win32_Process | Where-Object { $_.ParentProcessId -eq $mine -and $_.Name -like "music-plughost*" } |
    ForEach-Object { (Get-Process -Id $_.ProcessId).PriorityClass = "High" }
# The page's own processes (WebView2) do the filming work: below normal, so they wait for audio.
$all = Get-CimInstance Win32_Process
$kids = @($mine)
for ($k = 0; $k -lt 4; $k++) { $kids += ($all | Where-Object { $kids -contains $_.ParentProcessId -and $kids -notcontains $_.ProcessId }).ProcessId }
$all | Where-Object { $kids -contains $_.ProcessId -and $_.Name -like "msedgewebview2*" } |
    ForEach-Object { try { (Get-Process -Id $_.ProcessId -ErrorAction Stop).PriorityClass = "BelowNormal" } catch {} }
