# Opens ZergVOD.exe like a new user: from Downloads, on a PC without WebView2 and without ZergVOD.
# Removes WebView2 and ZergVOD's settings, so run it only on a throwaway PC.
param([Parameter(Mandatory)] [string] $Exe, [Parameter(Mandatory)] [string] $Pictures)
$ErrorActionPreference = "Stop"
if (!$env:CI) { throw "This removes WebView2. Run it only on a throwaway PC." }
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes, System.Windows.Forms, System.Drawing

$download = "$HOME\Downloads\ZergVOD.exe"
$installed = "$env:LOCALAPPDATA\Programs\ZergVOD\ZergVOD.exe"
$config = "$env:APPDATA\ZergVOD\config.json"
$shortcut = [Environment]::GetFolderPath("Desktop") + "\ZergVOD.lnk"
$null = New-Item -ItemType Directory -Force $Pictures, "$HOME\Downloads"

function Check($what, $ok) {
    if (!$ok) { Save-Picture "failed"; throw "FAILED: $what" }
    Write-Host "ok: $what"
}
function Save-Picture($name) {
    $size = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
    $picture = New-Object System.Drawing.Bitmap $size.Width, $size.Height
    [System.Drawing.Graphics]::FromImage($picture).CopyFromScreen(0, 0, 0, 0, $picture.Size)
    $picture.Save("$Pictures\$name.png")
}
function Find-Window($title, $seconds) {
    $named = New-Object System.Windows.Automation.PropertyCondition ([System.Windows.Automation.AutomationElement]::NameProperty), $title
    $until = (Get-Date).AddSeconds($seconds)
    do {
        $window = [System.Windows.Automation.AutomationElement]::RootElement.FindFirst("Children", $named)
        if ($window) { Start-Sleep -Milliseconds 500; return $window }
        Start-Sleep -Milliseconds 200
    } while ((Get-Date) -lt $until)
}
function Get-Parts($window) {
    $window.FindAll("Descendants", [System.Windows.Automation.Condition]::TrueCondition)
}
function Use-Part($window, $name, $pattern) {
    $part = Get-Parts $window | Where-Object { $_.Current.Name -eq $name } | Select-Object -First 1
    Check "the setup shows '$name'" $part
    $part.GetCurrentPattern($pattern::Pattern)
}
function Press($window, $name) { (Use-Part $window $name ([System.Windows.Automation.InvokePattern])).Invoke() }
function Get-Text($window) { (Get-Parts $window | ForEach-Object { $_.Current.Name }) -join "`n" }
function Stop-ZergVOD {
    if (Test-Path $installed) { $null = & $installed shutdown } else { $null = & $download shutdown }
    for ($i = 0; $i -lt 50 -and (Get-Process ZergVOD -ErrorAction Ignore); $i++) { Start-Sleep -Milliseconds 200 }
    Check "ZergVOD ended" (!(Get-Process ZergVOD -ErrorAction Ignore))
}
function Reset-ZergVOD {
    Remove-Item -Recurse -Force "$env:LOCALAPPDATA\ZergVOD", "$env:APPDATA\ZergVOD", (Split-Path $installed), $shortcut -ErrorAction Ignore
    Copy-Item $Exe $download -Force
}
# What the page's buttons send.
function Send-ToZergVOD($path, $body) {
    $server = Get-Content "$env:LOCALAPPDATA\ZergVOD\daemon.ipc.json" | ConvertFrom-Json
    $request = @{ Uri = "http://127.0.0.1:$($server.http_port)/api/$path"; Headers = @{ "X-ZergVOD-Token" = $server.token } }
    if ($body) { $request += @{ Method = "Post"; ContentType = "application/json"; Body = ($body | ConvertTo-Json) } }
    Invoke-RestMethod @request
}

Get-Process ZergVOD -ErrorAction Ignore | Stop-Process -Force
Get-ChildItem "${env:ProgramFiles(x86)}\Microsoft\EdgeWebView\Application\*\Installer\setup.exe" | ForEach-Object {
    Start-Process $_.FullName "--uninstall --msedgewebview --system-level --force-uninstall" -Wait
}
Reset-ZergVOD

Write-Host "`n1. Not now"
Start-Process $download
$setup = Find-Window "ZergVOD setup" 30
Check "the setup opens" $setup
Save-Picture "1-setup"
Get-Text $setup
Start-Process $download -Wait
$dialogs = [System.Windows.Automation.AutomationElement]::RootElement.FindAll("Children", [System.Windows.Automation.Condition]::TrueCondition)
Check "a second double-click opens no second setup" (@($dialogs | Where-Object { $_.Current.Name -eq "ZergVOD setup" }).Count -eq 1)
Check "it names WebView2" ((Get-Text $setup) -match "WebView2")
Check "it does not name the Media Feature Pack" ((Get-Text $setup) -notmatch "Media Feature Pack")
Press $setup "Not now"
Start-Sleep 2
Check "ZergVOD ended" (!(Get-Process ZergVOD -ErrorAction Ignore))
Check "nothing is on the Desktop" (!(Test-Path $shortcut))

Write-Host "`n2. Install what is missing"
Start-Process $download
$setup = Find-Window "ZergVOD setup" 30
$clock = [Diagnostics.Stopwatch]::StartNew()
Press $setup "Install"
Start-Sleep 2
Save-Picture "2-installing"
$window = Find-Window "ZergVOD" 300
Check "ZergVOD's window opens after $([int]$clock.Elapsed.TotalSeconds) s" $window
Start-Sleep 3
Save-Picture "2-welcome"
Check "Microsoft's installer is gone" (!(Test-Path "$env:LOCALAPPDATA\ZergVOD\MicrosoftEdge*"))

Write-Host "`n3. The welcome installs ZergVOD"
$first = (Get-Process ZergVOD | Where-Object { $_.Path -eq $download }).Id
$answer = Send-ToZergVOD "setup" @{ player_name = ""; server = "europe"; autostart = $false; install = $true }
Check "it starts again from its own folder" $answer.restarts
for ($i = 0; $i -lt 100 -and (Get-Process -Id $first -ErrorAction Ignore); $i++) { Start-Sleep -Milliseconds 200 }
Check "ZergVOD's window opens" (Find-Window "ZergVOD" 30)
Start-Sleep 3
Save-Picture "3-installed"
Check "it runs from its own folder" ((Get-Process ZergVOD).Path -notcontains $download)
Check "ZergVOD is on the Desktop" (Test-Path $shortcut)
$target = (New-Object -ComObject WScript.Shell).CreateShortcut($shortcut).TargetPath
Check "the icon starts the installed ZergVOD" ($target -eq $installed)
Stop-ZergVOD

Write-Host "`n4. The Desktop icon"
Remove-Item $download
Start-Process $shortcut
Check "ZergVOD's window opens" (Find-Window "ZergVOD" 30)
Check "nothing is asked again" (!(Find-Window "ZergVOD setup" 1))

Write-Host "`n5. A newer download while ZergVOD records, and while it is only open"
$before = (Get-Process ZergVOD).Id
Copy-Item $Exe $download
(Get-Item $download).LastWriteTime = Get-Date
# There is no Albion on this PC, so the main screen is recorded.
$null = Send-ToZergVOD "config" @{ capture_target = @{ mode = "primary_monitor" } }
$null = & $installed record start
Start-Sleep 2
Start-Process $download -Wait
$saved = & $installed record stop | Out-String | ConvertFrom-Json
Check "the recording went on ($($saved.data.duration_ms) ms)" ($saved.data.duration_ms -gt 1500)
Check "the installed ZergVOD is still the old one" ((Get-Item $installed).LastWriteTime -lt (Get-Item $download).LastWriteTime)
Start-Process $download
for ($i = 0; $i -lt 100 -and (Get-Process -Id $before -ErrorAction Ignore); $i++) { Start-Sleep -Milliseconds 200 }
Check "the old ZergVOD ended" (!(Get-Process -Id $before -ErrorAction Ignore))
Check "ZergVOD's window opens" (Find-Window "ZergVOD" 30)
Check "the installed ZergVOD is the new one" ((Get-Item $installed).LastWriteTime -eq (Get-Item $download).LastWriteTime)
Check "it runs from its own folder" ((Get-Process ZergVOD).Path -notcontains $download)
Stop-ZergVOD

Write-Host "`n6. A start with Windows never asks"
Reset-ZergVOD
Start-Process $download "--background"
Check "no setup opens" (!(Find-Window "ZergVOD setup" 5))
Check "ZergVOD runs" (Get-Process ZergVOD)
Stop-ZergVOD
