# Starts the trailer's own copy of the app on the left monitor, without focus, with its own
# settings and a DevTools port for the camera. Stops the copy it started before, never another.
#   powershell -File launch.ps1 [-Scale 2] [-Width 1920] [-Height 1080]
# Scale is the pixel ratio the page draws at; Width x Height is the logical size of the page.
# The camera's frames are Width*Scale x Height*Scale.
param([double]$Scale = 2, [int]$Width = 1920, [int]$Height = 1080)

$app = Join-Path $PSScriptRoot "..\work\app" | Resolve-Path
$repo = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
$exe = Join-Path $repo "editor\target\release\music-editor.exe"

# ask the running copy to close its window first, so it shuts down cleanly
$old = Join-Path $app "pid.txt"
if ((Test-Path $old) -and (Get-Process -Id ([int](Get-Content $old)) -ErrorAction SilentlyContinue)) {
    Push-Location $PSScriptRoot
    & node cdp.mjs eval "document.getElementById('winclose').click(); 'closing'" | Out-Null
    Pop-Location
    Wait-Process -Id ([int](Get-Content $old)) -Timeout 15 -ErrorAction SilentlyContinue
}
foreach ($f in "pid.txt", "scale_pid.txt") {
    $p = Join-Path $app $f
    if (Test-Path $p) {
        $id = [int](Get-Content $p)
        $proc = Get-Process -Id $id -ErrorAction SilentlyContinue
        if ($proc -and ($proc.ProcessName -eq "music-editor" -or $proc.ProcessName -eq "node")) {
            Stop-Process -Id $id -Force -Confirm:$false
            Wait-Process -Id $id -Timeout 10 -ErrorAction SilentlyContinue
        }
    }
}
Start-Sleep -Seconds 2

$env:MUSIC_SETTINGS = Join-Path $app "settings.toml"
$env:MUSIC_EDITOR_WINDOW = "-3840,0,3840,2088"
$env:MUSIC_EDITOR_OUTPUT_DB = "-90"
$env:MUSIC_EDITOR_PREVIEW_DB = "-90"
$env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = "--remote-debugging-port=9311 --force-device-scale-factor=$Scale"
$env:WEBVIEW2_USER_DATA_FOLDER = Join-Path $app "webview"
$p = Start-Process -FilePath $exe -WorkingDirectory (Join-Path $repo "editor") -PassThru `
    -RedirectStandardOutput (Join-Path $app "out.log") -RedirectStandardError (Join-Path $app "err.log")
[IO.File]::WriteAllText((Join-Path $app "pid.txt"), "$($p.Id)")

# wait for the page, then hold its logical size
for ($k = 0; $k -lt 60; $k++) {
    try { $pages = Invoke-RestMethod "http://127.0.0.1:9311/json" -TimeoutSec 2; if ($pages | Where-Object { $_.type -eq "page" }) { break } } catch {}
    Start-Sleep -Milliseconds 500
}
Start-Sleep -Seconds 3
$s = Start-Process -FilePath "node" -ArgumentList "scale.mjs", $Width, $Height, $Scale -WorkingDirectory $PSScriptRoot -WindowStyle Hidden -PassThru
[IO.File]::WriteAllText((Join-Path $app "scale_pid.txt"), "$($s.Id)")
Write-Output "app $($p.Id), scale $($s.Id)"
