# Opens the debug build on a given screen, captures it, and closes it again.
# The window is placed off-screen and never takes focus, so this is safe to
# run while someone is using the PC. Needs the dev daemon running (it is
# started automatically the first time).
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
$exe = Join-Path $root ($(if ($Release) { "target\release\rewarp.exe" } else { "target\debug\rewarp.exe" }))
if ($ExePath) { $exe = $ExePath }
# A private copy: the daemon accepts this name from any folder, and the
# user's own Rewarp window is left alone.
$copy = Join-Path $env:TEMP "rewarp-shot\rewarp-setup.exe"
New-Item -ItemType Directory -Force (Split-Path $copy) | Out-Null
$name = "rewarp-setup"
Get-Process $name -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $copy } | Stop-Process -Force
for ($i = 0; $i -lt 20; $i++) {
    try { Copy-Item $exe $copy -Force -ErrorAction Stop; break } catch { Start-Sleep -Milliseconds 250 }
}
$exe = $copy


$env:REWARP_DEV = "1"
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
Start-Process $exe -WindowStyle Normal
Start-Sleep -Seconds $Wait

& (Join-Path $PSScriptRoot "screenshot.ps1") -Out $Out -ProcessPath $exe
Get-Process $name -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $exe } | Stop-Process -Force
