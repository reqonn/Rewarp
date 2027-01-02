# Builds with --features dev for scripted input. -ExePath must point to a dev build.
# Opens the debug build on a given screen, captures it, and closes it again.
# The window is placed off-screen and never takes focus, so this is safe to
# run while someone is using the PC. It is a Rewarp of its own with its own
# settings; it shows the clips in %TEMP%\rewarp-shot\clips, so put some there.
#
#   powershell -ExecutionPolicy Bypass -File tools/shot.ps1 -Out home.png
#   powershell -ExecutionPolicy Bypass -File tools/shot.ps1 -Out s.png -Tab settings -Settings storage
#   powershell -ExecutionPolicy Bypass -File tools/shot.ps1 -Out c.png -Clip 0
#
# See src/bin/rewarp/dev.rs for what each option does.
param(
    [Parameter(Mandatory = $true)][string]$Out,
    [string]$Tab = "",
    [string]$Settings = "",
    [string]$View = "",
    [int]$Clip = -1,
    [int]$Setup = -1,
    [string]$Popout = "",
    [switch]$Editor,
    [switch]$Hud,
    [switch]$Trim,
    [string]$Hover = "",
    [string]$Size = "",
    [string]$Full = "",
    [string]$Motion = "",
    [string]$Toast = "",
    [switch]$Zoom,
    [string]$Script = "",
    [switch]$Release,
    [string]$ExePath = "",
    [switch]$Max,
    [int]$Wait = 6
)
$root = Split-Path -Parent (Split-Path -Parent $MyInvocation.MyCommand.Path)
$exe = $ExePath
if (-not $exe) {
    $target = Join-Path $root "target\dev-tools"
    $build = @("build", "--locked", "--features", "dev", "--bin", "rewarp", "--bin", "rewarp-recorder",
               "--manifest-path", (Join-Path $root "Cargo.toml"), "--target-dir", $target)
    if ($Release) { $build += "--release" }
    cargo @build
    if ($LASTEXITCODE) { exit $LASTEXITCODE }
    $exe = Join-Path $target $(if ($Release) { "release\rewarp.exe" } else { "debug\rewarp.exe" })
}
$dir = Join-Path $env:TEMP "rewarp-shot"
New-Item -ItemType Directory -Force "$dir\data", "$dir\clips" | Out-Null
function Stop-Ours {
    Get-Process rewarp, rewarp-recorder -ErrorAction SilentlyContinue | Where-Object { $_.Path -like "$dir\*" } | Stop-Process -Force
}
Stop-Ours
foreach ($name in "rewarp.exe", "rewarp-recorder.exe") {
    for ($i = 0; $i -lt 20; $i++) {
        try { Copy-Item (Join-Path (Split-Path $exe) $name) $dir -Force -ErrorAction Stop; break } catch { Start-Sleep -Milliseconds 250 }
    }
}
$exe = "$dir\rewarp.exe"
Set-Content "$dir\portable.flag" ""
if (-not (Test-Path "$dir\data\settings.toml")) {
    [IO.File]::WriteAllText("$dir\data\config.toml", @"
clips_folder = '$dir\clips'
replay_on = false
auto_start_capture = false
mic_enabled = false
discord_rich_presence = false
onboarding_completed = true
$( 'save_clip', 'toggle_mic', 'add_bookmark', 'toggle_recording', 'toggle_replay', 'screenshot', 'push_to_talk' | ForEach-Object { "hotkey_$_ = 'None'`n" })
"@)
}

$env:REWARP_DEV_ALONE = "1"
$env:REWARP_DEV_POS = "100,4000"
$env:REWARP_DEV_TAB = $Tab
$env:REWARP_DEV_SETTINGS = $Settings
$env:REWARP_DEV_VIEW = $View
$env:REWARP_DEV_CLIP = if ($Clip -ge 0) { "$Clip" } else { "" }
$env:REWARP_DEV_POPOUT = $Popout
$env:REWARP_DEV_MAX = if ($Max) { "1" } else { "" }
$env:REWARP_DEV_SETUP = if ($Setup -ge 0) { "$Setup" } else { "" }
$env:REWARP_DEV_EDITOR = if ($Editor) { "1" } else { "" }
$env:REWARP_DEV_HOVER = $Hover
$env:REWARP_DEV_SIZE = $Size
$env:REWARP_DEV_FULL = $Full
$env:REWARP_DEV_MOTION = $Motion
$env:REWARP_DEV_TOAST = $Toast
$env:REWARP_DEV_INPUT = $Script
$env:REWARP_DEV_ZOOM = if ($Zoom) { "1" } else { "" }
$env:REWARP_DEV_TRIM = if ($Trim) { "1" } else { "" }
$env:REWARP_DEV_HUD = if ($Hud) { "1" } else { "" }
# A debug build is a console program: without this a terminal window would open.
$start = New-Object Diagnostics.ProcessStartInfo $exe
$start.UseShellExecute = $false
$start.CreateNoWindow = $true
[void][Diagnostics.Process]::Start($start)
Start-Sleep -Seconds $Wait

& (Join-Path $PSScriptRoot "screenshot.ps1") -Out $Out -ProcessPath $exe
Stop-Ours
