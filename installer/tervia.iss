[Setup]
AppId=com.aethryonlabs.terviaconnect
AppName=Tervia Connect
AppVersion={#AppVer}
AppPublisher=Aethryon Labs
AppCopyright=Md. Shakil Hossain, Aethryon Labs
DefaultDirName={autopf}\Tervia Connect
DefaultGroupName=Tervia Connect
PrivilegesRequired=lowest
LicenseFile=..\LICENSE
InfoBeforeFile=..\NOTICE
OutputDir=..\dist
OutputBaseFilename=TerviaConnect-Setup-{#AppVer}

[Files]
Source: "..\target\release\tervia-connect.exe"; DestDir: "{app}"
Source: "..\LICENSE"; DestDir: "{app}"
Source: "..\NOTICE"; DestDir: "{app}"

[Icons]
Name: "{group}\Tervia Connect"; Filename: "{app}\tervia-connect.exe"

Name: "{group}\Tervia Connect (Tailscale)"; Filename: "{app}\tervia-connect.exe"; Parameters: "--tailscale"
Name: "{group}\Tervia Connect (Terminal)"; Filename: "{app}\tervia-connect.exe"; Parameters: "--cli"

[Code]
function HasOptions: Boolean;
begin
  Result := ExpandConstant('{param:OPTIONS|}') <> '';
end;

[Run]
Filename: "{app}\tervia-connect.exe"; Parameters: "--save-options {param:OPTIONS|}"; Flags: runhidden; Check: HasOptions
Filename: "{app}\tervia-connect.exe"; Description: "Start Tervia Connect"; Flags: nowait postinstall skipifsilent
