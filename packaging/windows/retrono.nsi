!define APP_NAME "Retrono"
!define APP_VERSION "0.1.2-alpha"
!define APP_EXE "retrono.exe"
!define UNINSTALL_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\Retrono"

Name "${APP_NAME} ${APP_VERSION}"
OutFile "..\..\dist\retrono-${APP_VERSION}-windows-x64-setup.exe"
InstallDir "$PROGRAMFILES64\Retrono"
InstallDirRegKey HKLM "Software\Retrono" "InstallDir"
RequestExecutionLevel admin
Unicode True
Icon "..\assets\retrono.ico"
UninstallIcon "..\assets\retrono.ico"

Page directory
Page instfiles
UninstPage uninstConfirm
UninstPage instfiles

Section "Retrono (required)"
  SectionIn RO
  SetOutPath "$INSTDIR"
  ; Overwrites ONLY application binaries on in-place upgrades.
  ; User library DB, artwork cache, OPRA cache, and config in %LOCALAPPDATA%\retrono are NEVER modified or deleted.
  File "..\..\target\release\retrono.exe"
  File "..\..\target\release\retrono-server.exe"
  File "..\..\target\release\retrono-bridge.exe"
  File "..\..\README.md"
  File "..\..\LICENSE"
  File "..\..\NOTICE"
  File "..\..\THIRD_PARTY_LICENSES.md"
  File "..\assets\retrono.ico"

  WriteRegStr HKLM "Software\Retrono" "InstallDir" "$INSTDIR"
  WriteRegStr HKLM "${UNINSTALL_KEY}" "DisplayName" "${APP_NAME}"
  WriteRegStr HKLM "${UNINSTALL_KEY}" "DisplayVersion" "${APP_VERSION}"
  WriteRegStr HKLM "${UNINSTALL_KEY}" "Publisher" "Retrono Open-Source Project"
  WriteRegStr HKLM "${UNINSTALL_KEY}" "URLInfoAbout" "https://github.com/chiay/retrono"
  WriteRegStr HKLM "${UNINSTALL_KEY}" "DisplayIcon" "$INSTDIR\retrono.ico"
  WriteRegStr HKLM "${UNINSTALL_KEY}" "UninstallString" "$\"$INSTDIR\uninstall.exe$\""
  WriteUninstaller "$INSTDIR\uninstall.exe"

  CreateDirectory "$SMPROGRAMS\${APP_NAME}"
  CreateShortcut "$SMPROGRAMS\${APP_NAME}\${APP_NAME}.lnk" "$INSTDIR\${APP_EXE}" "" "$INSTDIR\retrono.ico"
  CreateShortcut "$DESKTOP\${APP_NAME}.lnk" "$INSTDIR\${APP_EXE}" "" "$INSTDIR\retrono.ico"
SectionEnd

Section "Uninstall"
  ; Removes only installed binaries and shortcuts; preserves %LOCALAPPDATA%\retrono untouched.
  Delete "$INSTDIR\retrono.exe"
  Delete "$INSTDIR\retrono-server.exe"
  Delete "$INSTDIR\retrono-bridge.exe"
  Delete "$INSTDIR\README.md"
  Delete "$INSTDIR\LICENSE"
  Delete "$INSTDIR\NOTICE"
  Delete "$INSTDIR\THIRD_PARTY_LICENSES.md"
  Delete "$INSTDIR\retrono.ico"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
  Delete "$SMPROGRAMS\${APP_NAME}\${APP_NAME}.lnk"
  RMDir "$SMPROGRAMS\${APP_NAME}"
  Delete "$DESKTOP\${APP_NAME}.lnk"
  DeleteRegKey HKLM "${UNINSTALL_KEY}"
  DeleteRegKey HKLM "Software\Retrono"
SectionEnd
