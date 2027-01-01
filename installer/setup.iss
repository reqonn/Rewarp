; Rewarp Setup, made with Inno Setup 7 (https://jrsoftware.org/isinfo.php):
;   ISCC.exe /DVersion=2.5.6 installer\setup.iss
; Takes the two programs from dist and writes dist\Rewarp-Setup-x64.exe.
;
; Rewarp updates itself with
;   Rewarp-Setup-x64.exe /SILENT /NOCANCEL --dir "<its folder>"
; and up to 2.5.5 with --dir alone. Then there is nothing to choose, and Rewarp
; opens again when it is done.

#ifndef Version
  #error Say which version it is: /DVersion=2.5.6
#endif

[Setup]
AppId=Rewarp
AppName=Rewarp
AppVersion={#Version}
AppVerName=Rewarp {#Version}
AppPublisher=reqonn
AppPublisherURL=https://rewarp.app
AppSupportURL=https://github.com/reqonn/Rewarp/issues
AppUpdatesURL=https://github.com/reqonn/Rewarp/releases
VersionInfoVersion={#Version}
VersionInfoDescription=Rewarp Setup
VersionInfoCopyright=Copyright 2026 reqonn and contributors. Parts by BioBuch. GPL-3.0-only
VersionInfoOriginalFileName=Rewarp-Setup-x64.exe
SourceDir=..
OutputDir=dist
OutputBaseFilename=Rewarp-Setup-x64
Compression=lzma2/max
SolidCompression=yes
SetupLogging=yes

; Only for this user, so Windows never asks for an administrator.
PrivilegesRequired=lowest
; It guards an administrator's Setup. Rewarp would have it too when Setup starts
; it, and not get into a clips folder behind a link.
RedirectionGuard=no
; For 64-bit Windows like Rewarp.
SetupArchitecture=x64
MinVersion=10.0.19041

DefaultDirName={code:ProgramFolder}
UsePreviousAppDir=no
DirExistsWarning=no
; It closes Rewarp itself, and nothing else.
CloseApplications=no
Uninstallable=not IsPortable
UninstallDisplayName=Rewarp
UninstallDisplayIcon={app}\Rewarp.exe

; One page before it starts and none after it, see installer\window.pas.
DisableDirPage=no
DisableProgramGroupPage=yes
DisableFinishedPage=yes

; The colours of the app.
WizardStyle=modern dark hidebevels
WizardBackColor=#0b0b0c
WizardImageFile=
WizardSmallImageFile=assets\icon.png
SetupIconFile=assets\icon.ico

[Messages]
SetupAppTitle=Rewarp Setup
SetupWindowTitle=Rewarp Setup
ErrorTitle=Rewarp Setup
ExitSetupMessage=Rewarp is not installed yet. Exit Setup?
UninstallAppTitle=Rewarp
UninstallAppFullTitle=Remove Rewarp
ConfirmUninstall=Remove Rewarp? Your clips stay on this PC.
WizardUninstalling=Removing Rewarp
UninstallStatusLabel=This takes a few seconds.
StatusUninstalling=Removing Rewarp
UninstalledAll=Rewarp is removed. Your clips are still there.

[Files]
; The app last. Until then it is the old one, which offers the update again.
Source: "dist\rewarp-recorder.exe"; DestDir: "{app}"; DestName: "Rewarp-Recorder.exe"; Flags: ignoreversion
Source: "dist\rewarp.exe"; DestDir: "{app}"; DestName: "Rewarp.exe"; Flags: ignoreversion

[Icons]
Name: "{autodesktop}\Rewarp"; Filename: "{app}\Rewarp.exe"; WorkingDir: "{app}"; Check: OnDesktop
Name: "{autoprograms}\Rewarp\Rewarp"; Filename: "{app}\Rewarp.exe"; WorkingDir: "{app}"; Check: InStartMenu
; Opens a small window. With the ID it has its own place in the taskbar. Both are in src\screenshot\app.rs too.
Name: "{autoprograms}\Rewarp\Rewarp Snipping Tool"; Filename: "{app}\Rewarp-Recorder.exe"; Parameters: "--snipping-tool"; WorkingDir: "{app}"; IconFilename: "{app}\Rewarp.exe"; AppUserModelID: "Rewarp.SnippingTool"; Check: SnippingInStartMenu

[Registry]
; The same entry as the switch in Rewarp's settings makes.
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "RewarpCaptureDaemon"; ValueData: """{app}\Rewarp-Recorder.exe"""; Check: StartsWithWindows

[Run]
Filename: "{app}\Rewarp-Recorder.exe"; Flags: nowait; Check: CanStart
Filename: "{app}\Rewarp.exe"; Flags: nowait; Check: CanStart and OpensRewarp

[UninstallDelete]
; The icon of the shortcuts up to 2.5.5.
Type: files; Name: "{app}\rewarp.ico"
Type: dirifempty; Name: "{app}"
Type: dirifempty; Name: "{autoprograms}\Rewarp"

[Code]
const
  HadSnipping = 'SnippingShortcut';
  { The window and the recorder hold these while they run. }
  WindowRuns = 'Local\RewarpUiSingleInstance';
  RecorderRuns = 'Local\RewarpCaptureDaemonSingleton';
  { The snipping tool, when it runs without the recorder. }
  ToolRuns = 'Local\RewarpSnippingTool';
  { Up to 2.5.5 a hidden window as well, which goes after 20 seconds. }
  HiddenWindowRuns = 'Local\RewarpUiShow';
  { The entry that starts the recorder with Windows, and the task up to 2.5.1. }
  StartName = 'RewarpCaptureDaemon';
  RunKey = 'Software\Microsoft\Windows\CurrentVersion\Run';
  AppsKey = 'Software\Microsoft\Windows\CurrentVersion\Uninstall\';
  { Setup starts itself with this and the folder to remove that task. }
  RemovesTask = '--remove-task';
  SetupRuns = 'Local\RewarpSetup';

  EditorIsOpen = 'The screenshot editor is open. Close it first.';
  StillRuns = 'Rewarp is still running. Right-click its icon in the taskbar and choose Quit Rewarp first.';

  EVENT_MODIFY_STATE = 2;
  WM_CLOSE = $0010;
  WM_COMMAND = $0111;

var
  { Rewarp is there already. }
  Updates: Boolean;
  { Why it can't go on. }
  Problem: String;
  { When removing: the settings go too. }
  Forgets: Boolean;
  { Never seen. The window only reacts during a wait while this page is up. }
  Closing: TOutputMarqueeProgressWizardPage;

#include "window.pas"

function OpenEvent(Access: Cardinal; Inherit: Boolean; Name: String): THandle;
  external 'OpenEventW@kernel32.dll stdcall';
function SetEvent(Event: THandle): Boolean;
  external 'SetEvent@kernel32.dll stdcall';
function CloseHandle(Handle: THandle): Boolean;
  external 'CloseHandle@kernel32.dll stdcall';
function CredDelete(Name: String; Kind, Flags: Cardinal): Boolean;
  external 'CredDeleteW@advapi32.dll stdcall uninstallonly';

{ ---- Which Rewarp it is about ---- }

function HasRewarp(Folder: String): Boolean;
begin
  Result := (Folder <> '') and FileExists(AddBackslash(Folder) + 'Rewarp.exe');
end;

{ The folder of the Rewarp that started this Setup, to be updated. }
function AskedFor: String;
var
  I: Integer;
begin
  Result := '';
  for I := 1 to ParamCount - 1 do
    if CompareText(ParamStr(I), '--dir') = 0 then
      Result := RemoveBackslashUnlessRoot(ParamStr(I + 1));
end;

{ Where the list of installed apps says that it is. }
function Registered(Key: String): String;
begin
  Result := '';
  if RegQueryStringValue(HKCU, AppsKey + Key, 'InstallLocation', Result) then
    Result := RemoveBackslashUnlessRoot(Result);
end;

{ Of the Rewarp that is there, or the usual place. The one that asks may have
  lost its programs to a virus scanner. }
function ProgramFolder(Param: String): String;
begin
  Result := AskedFor;
  if not DirExists(Result) then
    Result := Registered('Rewarp_is1');
  if not DirExists(Result) then
    Result := Registered('Rewarp');
  if not DirExists(Result) then
    Result := ExpandConstant('{autopf}\Rewarp');
end;

{ Keeps its settings in its own folder and leaves nothing in Windows. }
function IsPortable: Boolean;
begin
  Result := FileExists(AddBackslash(WizardDirValue) + 'portable.flag');
end;

{ ---- What it gets ---- }

{ An update does not bring back a shortcut somebody removed. }
function GetsShortcut(Switch: Integer; Shortcut: String): Boolean;
begin
  if IsPortable then
    Result := False
  else if Updates then
    Result := FileExists(ExpandConstant(Shortcut))
  else
    Result := IsOn[Switch];
end;

function OnDesktop: Boolean;
begin
  Result := GetsShortcut(DesktopSwitch, '{autodesktop}\Rewarp.lnk');
end;

function InStartMenu: Boolean;
begin
  Result := GetsShortcut(StartMenuSwitch, '{autoprograms}\Rewarp\Rewarp.lnk');
end;

{ Versions up to 2.5.6 did not have it, so an update from them brings it. }
function SnippingInStartMenu: Boolean;
begin
  Result := InStartMenu and ((GetPreviousData(HadSnipping, '') = '') or
    FileExists(ExpandConstant('{autoprograms}\Rewarp\Rewarp Snipping Tool.lnk')));
end;

procedure RegisterPreviousData(PreviousDataKey: Integer);
begin
  SetPreviousData(PreviousDataKey, HadSnipping, '1');
end;

{ The program in a command line. }
function ProgramOf(Command: String): String;
begin
  Result := Command;
  if Copy(Command, 1, 1) = '"' then begin
    Delete(Command, 1, 1);
    Result := Copy(Command, 1, Pos('"', Command + '"') - 1);
  end;
end;

{ An update leaves the entry as it is, unless it leads nowhere: somebody has
  moved the folder, or its drive has another letter now. }
function StartsWithWindows: Boolean;
var
  Command: String;
begin
  if IsPortable then
    Result := False
  else if Updates then
    Result := RegQueryStringValue(HKCU, RunKey, StartName, Command) and not FileExists(ProgramOf(Command))
  else
    Result := IsOn[StartupSwitch];
end;

function OpensRewarp: Boolean;
begin
  Result := not WizardSilent or (AskedFor <> '');
end;

{ Rewarp must not run as administrator only because Setup does. Where Windows
  never asks for permission, everything does. }
function CanStart: Boolean;
var
  Asks: Cardinal;
begin
  Result := not IsAdmin or
    (RegQueryDWordValue(HKLM, 'SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System', 'EnableLUA', Asks) and (Asks = 0));
end;

{ ---- Closing the Rewarp that runs ---- }

{ Whether a program holds the mutex or the event with this name. }
function IsHeld(Name: String): Boolean;
var
  Event: THandle;
begin
  Event := OpenEvent(EVENT_MODIFY_STATE, False, Name);
  if Event <> 0 then
    CloseHandle(Event);
  Result := (Event <> 0) or CheckForMutexes(Name);
end;

function IsGone(Name: String; Seconds: Integer): Boolean;
var
  Left: Integer;
begin
  Left := Seconds * 10;
  while IsHeld(Name) and (Left > 0) do begin
    if Closing <> nil then
      Closing.Animate;
    Sleep(100);
    Left := Left - 1;
  end;
  Result := not IsHeld(Name);
end;

{ False while it is only just starting, and if it runs as administrator and
  Setup does not. }
function AskToClose(Mutex: String): Boolean;
var
  Quit: THandle;
  Recorder, Tool: HWND;
begin
  if Mutex = ToolRuns then begin
    { What it shows in the corner goes too. }
    PostMessage(FindWindowByClassName('RewarpSnipCard'), WM_CLOSE, 0, 0);
    Tool := FindWindowByClassName('RewarpSnippingTool');
    Result := (Tool <> 0) and PostMessage(Tool, WM_CLOSE, 0, 0);
  end else if Mutex = WindowRuns then begin
    Quit := OpenEvent(EVENT_MODIFY_STATE, False, 'Local\RewarpUiQuit');
    Result := Quit <> 0;
    if Result then begin
      SetEvent(Quit);
      CloseHandle(Quit);
    end;
  end else begin
    Recorder := FindWindowByClassName('RewarpTrayHostWnd');
    Result := (Recorder <> 0) and PostMessage(Recorder, WM_CLOSE, 0, 0);
  end;
end;

{ Tries to ask for ten seconds, and then waits for as long as it may take. }
function CloseOne(Mutex: String; Seconds: Integer): Boolean;
var
  Asked: Boolean;
  Tries: Integer;
begin
  Tries := 10;
  repeat
    Asked := AskToClose(Mutex);
    if Asked then
      Result := IsGone(Mutex, Seconds)
    else
      Result := IsGone(Mutex, 1);
    Tries := Tries - 1;
  until Result or Asked or (Tries = 0);
end;

{ The window goes first, as it would start a new recorder. The recorder saves
  what it works on. }
function CloseAll: Boolean;
begin
  Result := CloseOne(WindowRuns, 10);
  if Result then
    Result := CloseOne(ToolRuns, 10);
  if Result then
    Result := CloseOne(RecorderRuns, 120);
  if Result then
    Result := IsGone(HiddenWindowRuns, 22);
end;

{ Looks once more at the end: a window that was only just starting holds
  nothing yet, and somebody may have opened Rewarp again. }
function CloseRewarp: Boolean;
var
  Rounds: Integer;
begin
  Rounds := 3;
  repeat
    Result := CloseAll;
    Rounds := Rounds - 1;
  until not Result or (Rounds = 0) or not (IsHeld(WindowRuns) or IsHeld(ToolRuns) or IsHeld(RecorderRuns));
end;

{ ---- The task up to 2.5.1 ---- }

{ It started Rewarp as administrator. Only an administrator can close that one
  and remove the task. }

{ Whether the program this command starts is right in the folder. }
function IsIn(Folder, Command: String): Boolean;
begin
  Result := CompareText(ExtractFileDir(ProgramOf(Command)), RemoveBackslashUnlessRoot(Folder)) = 0;
end;

function AllTasks: Variant;
var
  Service: Variant;
begin
  Service := CreateOleObject('Schedule.Service');
  Service.Connect();
  Result := Service.GetFolder('\');
end;

{ There is one for the whole PC, so it may be that of somebody else. }
function HasTask(Folder: String): Boolean;
begin
  Result := False;
  if FileExists(ExpandConstant('{sys}\Tasks\') + StartName) then
    try
      Result := IsIn(Folder, AllTasks.GetTask(StartName).Definition.Actions.Item(1).Path);
    except
      Log('The task can''t be read: ' + GetExceptionMessage);
    end;
end;

procedure RemoveTask(Folder: String);
begin
  if HasTask(Folder) and CloseRewarp then
    try
      AllTasks.DeleteTask(StartName, 0);
    except
      Log('The task stays: ' + GetExceptionMessage);
    end;
end;

{ So Setup starts once more for that, and Windows asks for permission. }
procedure RemoveTaskAsAdmin(Folder: String);
var
  Code: Integer;
begin
  if IsAdmin then
    RemoveTask(Folder)
  else begin
    SuppressibleMsgBox('Your version of Rewarp starts through a Windows task. The new one does not need it.' + #13#10#13#10 +
      'Windows will now ask for permission to remove the task.', mbInformation, MB_OK, IDOK);
    if not ShellExec('runas', ExpandConstant('{srcexe}'), RemovesTask + ' "' + Folder + '" /REDIRECTIONGUARD', '', SW_SHOW, ewWaitUntilTerminated, Code) then
      Log('No permission to remove the task: ' + SysErrorMessage(Code));
  end;
end;

{ The usual entry takes its place. It comes first, so that Rewarp starts with
  Windows whatever goes wrong. }
procedure ReplaceTask(Folder: String);
var
  Before: String;
begin
  if not RegQueryStringValue(HKCU, RunKey, StartName, Before) then
    Before := '';
  if RegWriteStringValue(HKCU, RunKey, StartName, '"' + AddBackslash(Folder) + 'Rewarp-Recorder.exe"') then begin
    RemoveTaskAsAdmin(Folder);
    if HasTask(Folder) then begin
      if Before = '' then
        RegDeleteValue(HKCU, RunKey, StartName)
      else
        RegWriteStringValue(HKCU, RunKey, StartName, Before);
    end;
  end;
end;

{ ---- Setup ---- }

function InitializeSetup: Boolean;
begin
  Result := False;
  if ParamStr(1) = RemovesTask then
    RemoveTask(ParamStr(2))
  else if CheckForMutexes(SetupRuns) then
    SuppressibleMsgBox('Rewarp Setup is already open.', mbInformation, MB_OK, IDOK)
  else if not FileExists(ExpandConstant('{sys}\mfplat.dll')) or not FileExists(ExpandConstant('{sys}\mfreadwrite.dll')) then
    SuppressibleMsgBox('Windows media features are missing on this PC.' + #13#10#13#10 +
      'Add the Media Feature Pack in the Windows settings under Optional features, then start Setup again.',
      mbError, MB_OK, IDOK)
  else begin
    CreateMutex(SetupRuns);
    Result := True;
  end;
end;

procedure InitializeWizard;
begin
  Updates := HasRewarp(WizardDirValue) or (CompareText(WizardDirValue, AskedFor) = 0);
  Closing := CreateOutputMarqueeProgressPage('', '');
  MakeWindow;
end;

{ Of the pages before it starts, the one that checks the folder, or for an
  update the last one. }
function ShouldSkipPage(PageID: Integer): Boolean;
begin
  Result := ((PageID = wpSelectDir) and Updates) or ((PageID = wpReady) and not Updates);
end;

procedure CurPageChanged(CurPageID: Integer);
begin
  case CurPageID of
    wpSelectDir, wpReady: begin
      Problem := '';
      ShowStart;
      { Rewarp asked for it, so nobody has to click. This is what a click on
        Next sends. }
      if (AskedFor <> '') and Updates and not WizardSilent then
        PostMessage(WizardForm.NextButton.Parent.Handle, WM_COMMAND, 0, WizardForm.NextButton.Handle);
    end;
    wpPreparing:
      if Problem = '' then
        ShowWork('Closing Rewarp')
      else
        ShowProblem(Problem);
    wpInstalling:
      ShowWork('This takes a few seconds');
  end;
end;

procedure CurInstallProgressChanged(CurProgress, MaxProgress: Integer);
begin
  ShowProgress(CurProgress, MaxProgress);
end;

{ Nothing is done yet, so there is nothing to ask either. }
procedure CancelButtonClick(CurPageID: Integer; var Cancel, Confirm: Boolean);
begin
  if CurPageID <> wpInstalling then
    Confirm := False;
end;

{ Whether files can be made in the folder, or in the one it will be in. }
function CanWrite(Folder: String): Boolean;
var
  Probe: String;
begin
  while not DirExists(Folder) and (ExtractFileDir(Folder) <> Folder) do
    Folder := ExtractFileDir(Folder);
  Probe := GenerateUniqueName(Folder, '.tmp');
  Result := SaveStringToFile(Probe, '', False);
  DeleteFile(Probe);
end;

{ It is a program of its own and not closed from here, as the picture in it may
  not be saved. }
function EditsPicture: Boolean;
begin
  Result := FindWindowByWindowName('Rewarp Photo') <> 0;
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  Result := '';
  if not CanWrite(WizardDirValue) then
    Result := 'Only an administrator can change this folder. Choose another one, or right-click Setup and choose "Run as administrator".'
  else if EditsPicture then
    Result := EditorIsOpen
  else begin
    Closing.Show;
    try
      if HasTask(WizardDirValue) then
        ReplaceTask(WizardDirValue);
      if not CloseRewarp then
        Result := StillRuns;
    finally
      Closing.Hide;
    end;
  end;
  Problem := Result;
end;

{ What the Setup of 2.5.5 and before left. }
procedure RemoveOldSetup;
begin
  if CompareText(Registered('Rewarp'), ExpandConstant('{app}')) = 0 then
    RegDeleteKeyIncludingSubkeys(HKCU, AppsKey + 'Rewarp');
  DeleteFile(ExpandConstant('{app}\Rewarp-Uninstall.exe'));
  DelTree(ExpandConstant('{app}\rewarp*.exe.*.replaced'), False, True, False);
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if CurStep = ssPostInstall then
    RemoveOldSetup;
  if (CurStep = ssDone) and OpensRewarp and not CanStart then
    SuppressibleMsgBox('Rewarp is installed. You can open it now.', mbInformation, MB_OK, IDOK);
end;

{ ---- Removing Rewarp ---- }

function IsOurs(Command: String): Boolean;
begin
  Result := IsIn(ExpandConstant('{app}'), Command);
end;

{ What Rewarp itself put into Windows, if it was the one in this folder. }
procedure ForgetInWindows;
var
  Command: String;
begin
  if RegQueryStringValue(HKCU, RunKey, StartName, Command) and IsOurs(Command) then
    RegDeleteValue(HKCU, RunKey, StartName);
  if RegQueryStringValue(HKCU, 'Software\Classes\Rewarp.Screenshot\shell\open\command', '', Command) and IsOurs(Command) then begin
    RegDeleteValue(HKCU, 'Software\RegisteredApplications', 'Rewarp');
    RegDeleteKeyIncludingSubkeys(HKCU, 'Software\Rewarp');
    RegDeleteKeyIncludingSubkeys(HKCU, 'Software\Classes\Rewarp.Screenshot');
  end;
end;

{ Whether the clips are in there as well, or may be: without settings that can
  be read nobody knows. No other folder is in the settings. }
function HoldsClips(Data: String): Boolean;
var
  Names, Lines: TArrayOfString;
  I, Line: Integer;
  IsKnown: Boolean;
begin
  Result := False;
  IsKnown := False;
  Names := StringSplit('settings.toml|settings.json|config.toml|config.json', ['|'], stExcludeEmpty);
  for I := 0 to GetArrayLength(Names) - 1 do
    if LoadStringsFromFile(Data + Names[I], Lines) then
      for Line := 0 to GetArrayLength(Lines) - 1 do begin
        StringChangeEx(Lines[Line], '\\', '\', True);
        StringChangeEx(Lines[Line], '/', '\', True);
        if Pos('folder', Lines[Line]) > 0 then
          IsKnown := True;
        if Pos(Lowercase(RemoveBackslash(Data)), Lowercase(Lines[Line])) > 0 then
          Result := True;
      end;
  if not IsKnown then
    Result := True;
end;

{ Only what Rewarp made. }
procedure ForgetSettings;
var
  Data: String;
  Names: TArrayOfString;
  I: Integer;
begin
  { The secret key of the cloud storage, which only Windows has. }
  CredDelete('Rewarp cloud storage', 1, 0);
  Data := ExpandConstant('{userappdata}\Rewarp\');
  if HoldsClips(Data) then
    exit;
  Names := StringSplit('edits|game_icons|logs|replay|small|sounds|text|updates', ['|'], stExcludeEmpty);
  for I := 0 to GetArrayLength(Names) - 1 do
    DelTree(Data + Names[I], True, True, True);
  { Of the videos in there only the compressed copies: Ace_7_10mb.mp4,
    Ace_7_10mb_720p.mp4, and Ace_7_10mb.1-1.tmp.mp4 if one was not finished. }
  Names := StringSplit('exports\*_*_*mb.mp4|exports\*_*_*mb_*.mp4|exports\*_*_*mb.*.mp4|settings.*|config.*|clips.db*|screenshots.json|snip.json|uploads.json*|seen_version|report_id|show_screenshots|recording-folders.txt|.fullscreen_active', ['|'], stExcludeEmpty);
  for I := 0 to GetArrayLength(Names) - 1 do
    DelTree(Data + Names[I], False, True, False);
  RemoveDir(Data + 'exports');
  RemoveDir(Data);
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usUninstall then begin
    if EditsPicture then
      Problem := EditorIsOpen
    else if not CloseRewarp then
      Problem := StillRuns;
    if Problem <> '' then begin
      SuppressibleMsgBox(Problem, mbError, MB_OK, IDOK);
      Abort;
    end;
    Forgets := not UninstallSilent and (MsgBox('Keep your settings and projects for the next time?', mbConfirmation, MB_YESNO) = IDNO);
    ForgetInWindows;
  end;
  if (CurUninstallStep = usPostUninstall) and Forgets then
    ForgetSettings;
end;
