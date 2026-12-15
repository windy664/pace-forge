; pace-forge 的 Windows 安装器（Inno Setup 6）。
;
; 由 .github/workflows/release.yml 在 Windows 构建后调用：
;   ISCC.exe /DAppVersion=<Cargo.toml 版本> tools\release\pace-forge.iss
; 安装源目录是 dist\staging，内容与 zip 包完全一致（两个 exe、启动脚本、文档、许可）。
; 默认装到当前用户目录，不触发 UAC；用户数据在 %USERPROFILE%\.pace-forge，
; 卸载不删除这些数据。

#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif

#define AppName "pace-forge"
#define AppPublisher "IRmsk"
#define AppUrl "https://github.com/IRmsk/pace-forge"
#define RepoRoot "..\.."
#define DesktopExe "pace-forge-desktop.exe"

[Setup]
AppId={{6F2B7C14-9E4A-4C71-9A2E-0D5B3C8F1A27}
AppName={#AppName}
AppVersion={#AppVersion}
AppVerName={#AppName} {#AppVersion}
AppPublisher={#AppPublisher}
AppPublisherURL={#AppUrl}
AppSupportURL={#AppUrl}/issues
AppUpdatesURL={#AppUrl}/releases
DefaultDirName={localappdata}\Programs\pace-forge
DefaultGroupName={#AppName}
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir={#RepoRoot}\dist
OutputBaseFilename=pace-forge-v{#AppVersion}-windows-x86_64-setup
SetupIconFile={#RepoRoot}\assets\pace-forge.ico
UninstallDisplayIcon={app}\{#DesktopExe}
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
CloseApplications=yes

[Languages]
Name: "chinese"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "创建桌面快捷方式"; GroupDescription: "附加任务："; Flags: unchecked

[Files]
Source: "{#RepoRoot}\dist\staging\*"; DestDir: "{app}"; Flags: recursesubdirs createallsubdirs ignoreversion

[Icons]
Name: "{group}\{#AppName}"; Filename: "{app}\{#DesktopExe}"
Name: "{group}\使用说明"; Filename: "{app}\docs\使用说明.md"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\{#DesktopExe}"; Tasks: desktopicon

[Run]
Filename: "{app}\{#DesktopExe}"; Description: "启动 {#AppName}"; Flags: nowait postinstall skipifsilent
