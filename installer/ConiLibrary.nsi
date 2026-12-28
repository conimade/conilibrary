Unicode True
!include "MUI2.nsh"
!include "LogicLib.nsh"

!ifndef APP_VERSION
  !define APP_VERSION "0.1.0"
!endif

!define APP_NAME "ConiLibrary"
!define APP_EXE "ConiLibrary.exe"
!define APP_PUBLISHER "ConiLibrary"
!define UNINST_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\ConiLibrary"

Name "${APP_NAME}"
OutFile "..\dist\ConiLibrary-Setup-${APP_VERSION}.exe"
InstallDir "$LOCALAPPDATA\Programs\ConiLibrary"
InstallDirRegKey HKCU "Software\ConiLibrary" "InstallDir"
RequestExecutionLevel user
SetCompressor /SOLID lzma
BrandingText "ConiLibrary Installer"
ShowInstDetails show
ShowUninstDetails show

!define MUI_ABORTWARNING

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!define MUI_FINISHPAGE_RUN "$INSTDIR\${APP_EXE}"
!define MUI_FINISHPAGE_RUN_TEXT "Launch ConiLibrary"
!insertmacro MUI_PAGE_FINISH

!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES

!insertmacro MUI_LANGUAGE "English"
!insertmacro MUI_LANGUAGE "SimpChinese"

Section "ConiLibrary (required)" SecMain
  SectionIn RO
  SetOutPath "$INSTDIR"
  SetOverwrite on
  File "..\rust-core\target\x86_64-pc-windows-msvc\release\${APP_EXE}"

  ; T53: classifier model assets copied next to the executable by build-windows.ps1.
  SetOutPath "$INSTDIR\models"
  File "..\rust-core\target\x86_64-pc-windows-msvc\release\models\*.*"
  SetOutPath "$INSTDIR"

  WriteRegStr HKCU "Software\ConiLibrary" "InstallDir" "$INSTDIR"
  WriteUninstaller "$INSTDIR\Uninstall.exe"

  CreateDirectory "$SMPROGRAMS\ConiLibrary"
  CreateShortcut "$SMPROGRAMS\ConiLibrary\ConiLibrary.lnk" "$INSTDIR\${APP_EXE}" "" "$INSTDIR\${APP_EXE}" 0
  CreateShortcut "$SMPROGRAMS\ConiLibrary\Uninstall ConiLibrary.lnk" "$INSTDIR\Uninstall.exe"
  CreateShortcut "$DESKTOP\ConiLibrary.lnk" "$INSTDIR\${APP_EXE}" "" "$INSTDIR\${APP_EXE}" 0

  WriteRegStr HKCU "${UNINST_KEY}" "DisplayName" "ConiLibrary"
  WriteRegStr HKCU "${UNINST_KEY}" "DisplayVersion" "${APP_VERSION}"
  WriteRegStr HKCU "${UNINST_KEY}" "Publisher" "${APP_PUBLISHER}"
  WriteRegStr HKCU "${UNINST_KEY}" "DisplayIcon" "$INSTDIR\${APP_EXE}"
  WriteRegStr HKCU "${UNINST_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINST_KEY}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
  WriteRegStr HKCU "${UNINST_KEY}" "QuietUninstallString" '"$INSTDIR\Uninstall.exe" /S'
  WriteRegDWORD HKCU "${UNINST_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINST_KEY}" "NoRepair" 1
SectionEnd

Section "Uninstall"
  Delete "$INSTDIR\${APP_EXE}"
  Delete "$INSTDIR\Uninstall.exe"
  RMDir /r "$INSTDIR\models"
  RMDir "$INSTDIR"

  Delete "$SMPROGRAMS\ConiLibrary\ConiLibrary.lnk"
  Delete "$SMPROGRAMS\ConiLibrary\Uninstall ConiLibrary.lnk"
  RMDir "$SMPROGRAMS\ConiLibrary"
  Delete "$DESKTOP\ConiLibrary.lnk"

  DeleteRegKey HKCU "${UNINST_KEY}"
  DeleteRegKey HKCU "Software\ConiLibrary"
SectionEnd
