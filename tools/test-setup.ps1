# Installs, updates and removes Rewarp with dist\Rewarp-Setup-x64.exe, and looks
# at what is there after each step. It does so in the Windows account it runs in,
# so it refuses where Rewarp is in use. Meant for a GitHub PC.
#   powershell -ExecutionPolicy Bypass -File tools/test-setup.ps1
param([string]$Log)
$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot -Parent)

# Setup does not open Rewarp for an administrator, which GitHub's user is. So
# this starts once more as a normal user and shows what that one says.
if (([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole('Administrators')) {
    $Log = Join-Path $env:TEMP "test-setup-$PID.txt"
    runas /trustlevel:0x20000 "powershell -ExecutionPolicy Bypass -File \`"$PSCommandPath\`" -Log \`"$Log\`"" | Out-Null
    for ($i = 0; $i -lt 300 -and -not (Test-Path "$Log.done"); $i++) { Start-Sleep -Seconds 1 }
    Get-Content $Log
    exit $(if (Test-Path "$Log.done") { [int](Get-Content "$Log.done") } else { 1 })
}
if ($Log) { Start-Transcript $Log | Out-Null }
function Stop-Test([int]$code) {
    if ($Log) { Stop-Transcript | Out-Null; Set-Content "$Log.done" $code }
    exit $code
}
trap { Write-Host $_ -ForegroundColor Red; Stop-Test 1 }

$setup = (Resolve-Path 'dist\Rewarp-Setup-x64.exe').Path
$version = (Get-Item 'dist\rewarp.exe').VersionInfo.FileVersion
$folder = "$env:LOCALAPPDATA\Programs\Rewarp"
$settings = "$env:APPDATA\Rewarp"
$desktop = Join-Path ([Environment]::GetFolderPath('Desktop')) 'Rewarp.lnk'
$startMenu = Join-Path ([Environment]::GetFolderPath('Programs')) 'Rewarp\Rewarp.lnk'
$snipping = Join-Path ([Environment]::GetFolderPath('Programs')) 'Rewarp\Rewarp Snipping Tool.lnk'
$runKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
$appKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Rewarp_is1'

if ((Test-Path $folder) -or (Test-Path $settings) -or (Get-Process rewarp*)) {
    Write-Host 'Rewarp is on this PC already. This would change it.'
    Stop-Test 1
}

$script:wrong = 0
function Confirm-That([string]$what, $is) {
    if ($is) { Write-Host "  ok     $what" } else { Write-Host "  WRONG  $what" -ForegroundColor Red; $script:wrong++ }
}

# Its exit code. Only waits for the program itself, not for what it starts. One
# that still waits for somebody after a minute says why in its log.
function Invoke-Program([string]$file, [string]$with) {
    $program = Start-Process $file $with -PassThru
    $null = $program.Handle
    if ($program.WaitForExit(60000)) { return $program.ExitCode }
    Write-Host '  It did not end. The end of its log:'
    Get-ChildItem $env:TEMP -Filter 'Setup Log*' | Sort-Object LastWriteTime | Select-Object -Last 1 |
        Get-Content -Tail 8 | ForEach-Object { Write-Host "    $_" }
    Get-Process Rewarp-Setup*, _unins* | Where-Object StartTime -ge $program.StartTime | Stop-Process -Force
    'it did not end'
}

function Wait-Until([scriptblock]$is) {
    for ($i = 0; $i -lt 100 -and -not (& $is); $i++) { Start-Sleep -Milliseconds 200 }
    & $is
}

function Get-Recorder([string]$in = $folder) {
    Get-Process rewarp-recorder -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq "$in\Rewarp-Recorder.exe" }
}

function Get-StartEntry { (Get-ItemProperty $runKey -ErrorAction SilentlyContinue).RewarpCaptureDaemon }

# Whether it gets into folders behind a link that somebody without administrator
# rights made. Programs that Setup starts have the same rules as Setup.
Add-Type -Namespace Windows -Name Rules -MemberDefinition ('[DllImport("kernel32.dll")] public static extern bool ' +
    'GetProcessMitigationPolicy(IntPtr process, int policy, out uint rule, IntPtr size);')
function Test-FollowsLinks($process) {
    $rule = [uint32]1
    [Windows.Rules]::GetProcessMitigationPolicy($process.Handle, 16, [ref]$rule, [IntPtr]4) -and $rule -eq 0
}

Write-Host "Installing $version"
Confirm-That 'Setup ends well' ((Invoke-Program $setup '/SILENT /SUPPRESSMSGBOXES') -eq 0)
foreach ($name in 'Rewarp.exe', 'Rewarp-Recorder.exe') {
    Confirm-That "$name is there" ((Get-Item "$folder\$name" -ErrorAction SilentlyContinue).VersionInfo.FileVersion -eq $version)
}
Confirm-That 'a desktop shortcut' (Test-Path $desktop)
Confirm-That 'a Start menu shortcut' (Test-Path $startMenu)
Confirm-That 'one for the snipping tool' (Test-Path $snipping)
Confirm-That 'starts with Windows' ((Get-StartEntry) -eq "`"$folder\Rewarp-Recorder.exe`"")
Confirm-That 'is in the list of apps' ((Get-ItemProperty $appKey).InstallLocation -eq "$folder\")
Confirm-That 'the recorder runs' (Wait-Until { Get-Recorder })
Confirm-That 'the recorder has its folder' (Wait-Until { Test-Path $settings })
Confirm-That 'the recorder follows links to folders' (Test-FollowsLinks (Get-Recorder))

Write-Host 'Updating while it runs, without the shortcut and the start with Windows'
Remove-Item $desktop, $snipping
Remove-ItemProperty $runKey RewarpCaptureDaemon
$before = (Get-Recorder).Id
Confirm-That 'Setup ends well' ((Invoke-Program $setup "/SILENT /SUPPRESSMSGBOXES /NOCANCEL --dir `"$folder`"") -eq 0)
Confirm-That 'a new recorder runs' (Wait-Until { $now = Get-Recorder; $now -and $now.Id -ne $before })
Confirm-That 'the desktop shortcut stays away' (-not (Test-Path $desktop))
Confirm-That 'the Start menu shortcut stays' (Test-Path $startMenu)
Confirm-That 'the one for the snipping tool stays away' (-not (Test-Path $snipping))
Confirm-That 'still does not start with Windows' (-not (Get-StartEntry))

# The window of Rewarp is only just opening here and can't be asked to close yet.
# The other program is in place of the hidden window those have for a while. Its
# event has a name in there, or PowerShell would close it when it tidies up.
Write-Host 'Updating as versions up to 2.5.5 do'
$before = (Get-Recorder).Id
$ready = [Threading.EventWaitHandle]::new($false, 'ManualReset', 'Local\TestSetupReady')
$hidden = Start-Process powershell ('-Command $held = [Threading.EventWaitHandle]::new($false, 0, ''Local\RewarpUiShow'');' +
    '$null = [Threading.EventWaitHandle]::OpenExisting(''Local\TestSetupReady'').Set(); Start-Sleep 8') -WindowStyle Hidden -PassThru
$null = $hidden.Handle
Confirm-That 'a hidden window is there' $ready.WaitOne(30000)
Confirm-That 'Setup goes on by itself' ((Invoke-Program $setup "--dir `"$folder`"") -eq 0)
Confirm-That 'it waited for the hidden window' $hidden.HasExited
Confirm-That 'a new recorder runs' (Wait-Until { $now = Get-Recorder; $now -and $now.Id -ne $before })

# The start with Windows leads to the old place by then, and the list of apps too.
Write-Host 'Updating after somebody moved the folder'
Set-ItemProperty $runKey RewarpCaptureDaemon "`"$folder\Rewarp-Recorder.exe`""
$moved = Join-Path $env:LOCALAPPDATA 'Programs\My apps\Rewarp'
New-Item -ItemType Directory (Split-Path $moved) -Force | Out-Null
Confirm-That 'the folder is moved' (Wait-Until { Get-Process rewarp* | Stop-Process -ErrorAction SilentlyContinue; Move-Item $folder $moved -ErrorAction SilentlyContinue; Test-Path "$moved\Rewarp.exe" })
Confirm-That 'Setup ends well' ((Invoke-Program $setup "/SILENT /SUPPRESSMSGBOXES /NOCANCEL --dir `"$moved`"") -eq 0)
Confirm-That 'nothing is at the old place' (-not (Test-Path $folder))
$folder = $moved
Confirm-That 'its recorder runs' (Wait-Until { Get-Recorder })
Confirm-That 'starts with Windows from there' ((Get-StartEntry) -eq "`"$folder\Rewarp-Recorder.exe`"")
Confirm-That 'the Start menu shortcut leads there' ((New-Object -ComObject WScript.Shell).CreateShortcut($startMenu).TargetPath -eq "$folder\Rewarp.exe")
Confirm-That 'the list of apps knows the place' ((Get-ItemProperty $appKey).InstallLocation -eq "$folder\")

Write-Host 'Removing'
Confirm-That 'it ends well' ((Invoke-Program "$folder\unins000.exe" '/SILENT /SUPPRESSMSGBOXES') -eq 0)
Confirm-That 'the folder is gone' (Wait-Until { -not (Test-Path $folder) })
Confirm-That 'nothing runs' (-not (Get-Process rewarp*))
Confirm-That 'the Start menu shortcut is gone' (-not (Test-Path (Split-Path $startMenu)))
Confirm-That 'is not in the list of apps' (-not (Test-Path $appKey))
Confirm-That 'the settings stay' (Test-Path $settings)

Write-Host 'Updating one that keeps everything in its folder'
$portable = Join-Path $env:TEMP "rewarp-portable-$PID"
New-Item -ItemType Directory $portable | Out-Null
Set-Content "$portable\rewarp.exe" 'an old one'
Set-Content "$portable\portable.flag" ''
Confirm-That 'Setup ends well' ((Invoke-Program $setup "/SILENT /SUPPRESSMSGBOXES /NOCANCEL --dir `"$portable`"") -eq 0)
Confirm-That 'it is the new one' ((Get-Item "$portable\Rewarp.exe").VersionInfo.FileVersion -eq $version)
Confirm-That 'its recorder runs' (Wait-Until { Get-Recorder $portable })
Confirm-That 'nothing is in Windows' (-not ((Test-Path $appKey) -or (Test-Path $startMenu) -or (Test-Path $desktop) -or (Get-StartEntry)))
Confirm-That 'there is nothing to remove it with' (-not (Test-Path "$portable\unins000.exe"))

Write-Host 'Updating it after a virus scanner took the app away'
Confirm-That 'the app is closed' (Wait-Until { Get-Process rewarp -ErrorAction SilentlyContinue | Where-Object Path -eq "$portable\Rewarp.exe" | Stop-Process; Remove-Item "$portable\Rewarp.exe" -ErrorAction SilentlyContinue; -not (Test-Path "$portable\Rewarp.exe") })
Confirm-That 'Setup ends well' ((Invoke-Program $setup "/SILENT /SUPPRESSMSGBOXES /NOCANCEL --dir `"$portable`"") -eq 0)
Confirm-That 'the app is there again' (Test-Path "$portable\Rewarp.exe")
Confirm-That 'nothing else was installed' (-not ((Test-Path $folder) -or (Test-Path $appKey)))

# GitHub's PCs have no graphics card, so no window can open there.
Write-Host 'Problems in the log of Rewarp:'
Get-Content "$settings\logs\rewarp.log", "$portable\logs\rewarp.log" -ErrorAction SilentlyContinue |
    Where-Object { $_ -match ' (WARN|ERROR) ' } | Select-Object -Last 20 | ForEach-Object { Write-Host "    $_" }
if ($script:wrong) { Write-Host "$script:wrong of these are wrong." -ForegroundColor Red; Stop-Test 1 }
Write-Host 'Setup works.' -ForegroundColor Green
Stop-Test 0
