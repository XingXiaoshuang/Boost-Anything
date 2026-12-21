#define AppName "Boost-Anything"
#define AppExe "Boost-Anything.exe"
#define AppVersion GetVersionNumbersString("dist\" + AppExe)

[Setup]
AppId=Boost-Anything
AppName={#AppName}
AppVersion={#AppVersion}
AppMutex=Local\Boost-Anything.UI
DefaultDirName={localappdata}\Programs\{#AppName}
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
OutputDir=dist
OutputBaseFilename=Boost-Anything-Setup-x64
SetupIconFile=Boost-Anything.ico
UninstallDisplayIcon={app}\{#AppExe}
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
VersionInfoVersion={#AppVersion}

[Languages]
Name: "zhcn"; MessagesFile: "ChineseSimplified.isl"

[Tasks]
Name: "desktopicon"; Description: "创建桌面快捷方式"; Flags: unchecked
Name: "startup"; Description: "登录 Windows 后自动启动加速球"; Flags: unchecked; Check: not AlreadyEnabled

[Files]
Source: "dist\{#AppExe}"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{userprograms}\{#AppName}"; Filename: "{app}\{#AppExe}"
Name: "{userdesktop}\{#AppName}"; Filename: "{app}\{#AppExe}"; Tasks: desktopicon

[Registry]
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "{#AppName}"; ValueData: """{app}\{#AppExe}"""; Tasks: startup

[Run]
Filename: "{app}\{#AppExe}"; Description: "运行 {#AppName}"; Flags: nowait postinstall skipifsilent

[Code]
const
  RunKey = 'Software\Microsoft\Windows\CurrentVersion\Run';

// 复用浮窗的当前用户自启项。卸载仅移除指向本安装目录的值。
function AlreadyEnabled: Boolean;
var
  Command: String;
begin
  Result := RegQueryStringValue(HKCU, RunKey, '{#AppName}', Command) and
    (CompareText(Command, '"' + ExpandConstant('{app}\{#AppExe}') + '"') = 0);
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if (CurUninstallStep = usUninstall) and AlreadyEnabled then
    RegDeleteValue(HKCU, RunKey, '{#AppName}');
end;
