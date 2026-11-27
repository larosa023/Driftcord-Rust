; Driftcord-Rust installer: per-user install, no admin needed.
Unicode true
!define APP "Driftcord"
!ifndef VERSION
  !define VERSION "0.0.0"
!endif
Name "${APP}"
OutFile "..\Driftcord-Setup.exe"
InstallDir "$LOCALAPPDATA\Programs\Driftcord-Rust"
RequestExecutionLevel user
Icon "..\assets\driftcord.ico"
UninstallIcon "..\assets\driftcord.ico"
SetCompressor /SOLID lzma

Page directory
Page instfiles
UninstPage uninstConfirm
UninstPage instfiles

Section "Install"
  ; Close a running copy so the exe can be replaced.
  nsExec::Exec 'taskkill /IM Driftcord.exe /F'
  SetOutPath "$INSTDIR"
  File "..\target\release\Driftcord.exe"
  WriteUninstaller "$INSTDIR\Uninstall.exe"
  CreateShortCut "$SMPROGRAMS\Driftcord.lnk" "$INSTDIR\Driftcord.exe"
  CreateShortCut "$DESKTOP\Driftcord.lnk" "$INSTDIR\Driftcord.exe"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Driftcord-Rust" "DisplayName" "Driftcord"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Driftcord-Rust" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Driftcord-Rust" "Publisher" "Driftcord"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Driftcord-Rust" "DisplayIcon" "$INSTDIR\Driftcord.exe"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Driftcord-Rust" "UninstallString" '"$INSTDIR\Uninstall.exe"'
  WriteRegDWORD HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Driftcord-Rust" "NoModify" 1
  WriteRegDWORD HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Driftcord-Rust" "NoRepair" 1
  Exec '"$INSTDIR\Driftcord.exe"'
SectionEnd

Section "Uninstall"
  nsExec::Exec 'taskkill /IM Driftcord.exe /F'
  Delete "$INSTDIR\Driftcord.exe"
  Delete "$INSTDIR\Driftcord.exe.old"
  Delete "$INSTDIR\Uninstall.exe"
  RMDir "$INSTDIR"
  Delete "$SMPROGRAMS\Driftcord.lnk"
  Delete "$DESKTOP\Driftcord.lnk"
  DeleteRegKey HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Driftcord-Rust"
  DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "Driftcord"
SectionEnd
