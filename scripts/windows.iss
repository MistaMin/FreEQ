; Windows installer (unsigned). Built by .github/workflows/native-builds.yml:
;   ISCC -DVersion=x.y.z -DArt=<folder holding FreEQ.{vst3,clap,lv2,exe}> scripts\windows.iss
[Setup]
AppId=com.mistamin.freeq
AppName=FreEQ
AppVersion={#Version}
AppPublisher=OpenGrid
AppPublisherURL=https://github.com/MistaMin/FreEQ
AppCopyright=Copyright (c) 2026 Marcos Quirino Deida
DefaultDirName={commonpf}\OpenGrid\FreEQ
DisableDirPage=yes
DisableProgramGroupPage=yes
LicenseFile=..\BINARY_LICENSE.txt
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
PrivilegesRequired=admin
Compression=lzma2
SolidCompression=yes
OutputDir=..\dist\release
OutputBaseFilename=FreEQ-{#Version}-windows-x64-setup

[Types]
Name: "full"; Description: "All formats"
Name: "custom"; Description: "Choose formats"; Flags: iscustom

[Components]
Name: "vst3"; Description: "VST3"; Types: full custom
Name: "clap"; Description: "CLAP"; Types: full custom
Name: "lv2"; Description: "LV2"; Types: full custom
Name: "app"; Description: "Standalone"; Types: full custom

[Files]
Source: "{#Art}\FreEQ.vst3\*"; DestDir: "{commoncf}\VST3\FreEQ.vst3"; Flags: recursesubdirs ignoreversion; Components: vst3
Source: "{#Art}\FreEQ.clap"; DestDir: "{commoncf}\CLAP"; Flags: ignoreversion; Components: clap
Source: "{#Art}\FreEQ.lv2\*"; DestDir: "{commoncf}\LV2\FreEQ.lv2"; Flags: recursesubdirs ignoreversion; Components: lv2
Source: "{#Art}\FreEQ.exe"; DestDir: "{app}"; Flags: ignoreversion; Components: app
Source: "..\LICENSE"; DestDir: "{app}"
Source: "..\BINARY_LICENSE.txt"; DestDir: "{app}"
Source: "..\THIRD_PARTY_LICENSES.md"; DestDir: "{app}"
Source: "..\README.md"; DestDir: "{app}"
Source: "{#Art}\FreEQ.vst3\Contents\Resources\VST3-SDK-LICENSE.txt"; DestDir: "{app}\Licenses"; Flags: skipifsourcedoesntexist

[Icons]
Name: "{commonprograms}\FreEQ"; Filename: "{app}\FreEQ.exe"; Components: app
