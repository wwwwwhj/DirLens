[Setup]
AppId=DirLens.User
AppName=DirLens 目录镜
AppVersion={#Version}
AppPublisher=DirLens
DefaultDirName={localappdata}\Programs\DirLens
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
DisableProgramGroupPage=yes
UsePreviousAppDir=yes
UninstallDisplayIcon={app}\dir-lens.exe
SetupIconFile=..\assets\icon.ico
OutputBaseFilename=dir-lens-{#Version}-windows-x64-setup
Compression=lzma2
SolidCompression=yes
CloseApplications=no
RestartApplications=no

[Languages]
Name: "chinesesimplified"; MessagesFile: "compiler:Languages\ChineseSimplified.isl"

[Files]
Source: "{#Stage}\*"; DestDir: "{app}"; Excludes: "portable.flag"; Flags: ignoreversion recursesubdirs
Source: "install.json"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{userprograms}\DirLens 目录镜"; Filename: "{app}\dir-lens.exe"

[Run]
Filename: "{app}\dir-lens.exe"; Description: "启动 DirLens 目录镜"; Flags: postinstall nowait skipifsilent

[Code]
function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  Dir: String;
  Marker: AnsiString;
begin
  Dir := ExpandConstant('{app}\');
  if FileExists(Dir + 'portable.flag') or
     (not FileExists(Dir + 'install.json') and
      (FileExists(Dir + 'dir-lens.exe') or DirExists(Dir + 'data'))) then
    Result := '此目录包含便携版或已有数据。请选择其他安装目录。'
  else if FileExists(Dir + 'install.json') and
          (not LoadStringFromFile(Dir + 'install.json', Marker) or
           (Trim(String(Marker)) <> '{"product":"DirLens","scope":"user"}')) then
    Result := '此目录包含其他安装信息，请选择其他目录。';
end;
