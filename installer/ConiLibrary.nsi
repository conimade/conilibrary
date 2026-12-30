Unicode True
!include "MUI2.nsh"
!include "LogicLib.nsh"

; ConiLibrary & ConiReader V2.0 three-component installer.
; Components:
;   1. 公用基础组件 (Common Core)  - required, $INSTDIR\common
;   2. ConiLibrary 3D 图书馆        - optional, $INSTDIR\library
;   3. ConiReader 纯阅读软件         - optional, $INSTDIR\reader
; Staging layout is produced by scripts\build-v2.ps1 under dist\staging.

!ifndef APP_VERSION
  !define APP_VERSION "2.0.0"
!endif

!define APP_NAME "ConiLibrary"
!define URI_KEY "Software\Classes\conireader"
!define APP_PUBLISHER "ConiLibrary"
!define UNINST_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\ConiLibraryV2"
!define STAGING_DIR "..\dist\staging"

Name "ConiLibrary & ConiReader ${APP_VERSION}"
OutFile "..\dist\ConiLibrary-V2.0-Setup.exe"
InstallDir "$LOCALAPPDATA\Programs\ConiLibrary"
InstallDirRegKey HKCU "Software\ConiLibrary" "InstallDir"
RequestExecutionLevel user
SetCompressor /SOLID lzma
BrandingText "ConiLibrary V2.0 Installer"
ShowInstDetails show
ShowUninstDetails show

!define MUI_ABORTWARNING

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_COMPONENTS
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!define MUI_FINISHPAGE_RUN ""
!insertmacro MUI_PAGE_FINISH

!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES

!insertmacro MUI_LANGUAGE "English"
!insertmacro MUI_LANGUAGE "SimpChinese"

; ------------------------------------------------------------ Components
Section "公用基础组件 (Common Core)" SEC_COMMON
  SectionIn RO
  SetOutPath "$INSTDIR\common\assets"
  File /r "${STAGING_DIR}\common\assets\*.*"
  CreateDirectory "$LOCALAPPDATA\ConiLibrary\shared"
  SetOutPath "$INSTDIR"
  WriteUninstaller "$INSTDIR\Uninstall.exe"
  WriteRegStr HKCU "Software\ConiLibrary" "InstallDir" "$INSTDIR"
  WriteRegStr HKCU "${UNINST_KEY}" "DisplayName" "ConiLibrary & ConiReader"
  WriteRegStr HKCU "${UNINST_KEY}" "DisplayVersion" "${APP_VERSION}"
  WriteRegStr HKCU "${UNINST_KEY}" "Publisher" "${APP_PUBLISHER}"
  WriteRegStr HKCU "${UNINST_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINST_KEY}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
  WriteRegStr HKCU "${UNINST_KEY}" "QuietUninstallString" '"$INSTDIR\Uninstall.exe" /S'
  WriteRegDWORD HKCU "${UNINST_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINST_KEY}" "NoRepair" 1
SectionEnd

Section "ConiLibrary 3D 图书馆" SEC_LIBRARY
  SetOutPath "$INSTDIR\library"
  File "${STAGING_DIR}\library\ConiLibrary.exe"
  SetOutPath "$INSTDIR\library\models"
  File /r "${STAGING_DIR}\library\models\*.*"
  SetOutPath "$INSTDIR"

  CreateShortcut "$SMPROGRAMS\ConiLibrary 图书馆.lnk" "$INSTDIR\library\ConiLibrary.exe" "" "$INSTDIR\library\ConiLibrary.exe" 0
  CreateShortcut "$DESKTOP\ConiLibrary 图书馆.lnk" "$INSTDIR\library\ConiLibrary.exe" "" "$INSTDIR\library\ConiLibrary.exe" 0
  CreateShortcut "$SMPROGRAMS\卸载 ConiLibrary.lnk" "$INSTDIR\Uninstall.exe"

  WriteRegStr HKCU "${UNINST_KEY}" "DisplayIcon" "$INSTDIR\library\ConiLibrary.exe"
SectionEnd

Section "ConiReader 纯阅读软件" SEC_READER
  SetOutPath "$INSTDIR\reader"
  File "${STAGING_DIR}\reader\ConiReader.exe"
  SetOutPath "$INSTDIR"

  CreateShortcut "$SMPROGRAMS\ConiReader 阅读器.lnk" "$INSTDIR\reader\ConiReader.exe" "" "$INSTDIR\reader\ConiReader.exe" 0
  CreateShortcut "$DESKTOP\ConiReader 阅读器.lnk" "$INSTDIR\reader\ConiReader.exe" "" "$INSTDIR\reader\ConiReader.exe" 0

  ; conireader:// protocol handler (per-user, no admin needed).
  WriteRegStr HKCU "${URI_KEY}" "" "URL:ConiReader Protocol"
  WriteRegStr HKCU "${URI_KEY}" "URL Protocol" ""
  WriteRegStr HKCU "${URI_KEY}\shell\open\command" "" '"$INSTDIR\reader\ConiReader.exe" "%1"'
  WriteRegStr HKCU "${URI_KEY}" "DefaultIcon" "$INSTDIR\reader\ConiReader.exe,0"

  ; .epub / .txt associations for standalone ConiReader.
  WriteRegStr HKCU "Software\Classes\.epub" "" "ConiReader.epub"
  WriteRegStr HKCU "Software\Classes\.epub" "Content Type" "application/epub+zip"
  WriteRegStr HKCU "Software\Classes\.epub\OpenWithProgids" "ConiReader.epub" ""
  WriteRegStr HKCU "Software\Classes\ConiReader.epub" "" "EPUB 电子书"
  WriteRegStr HKCU "Software\Classes\ConiReader.epub" "FriendlyTypeName" "EPUB 电子书"
  WriteRegStr HKCU "Software\Classes\ConiReader.epub\DefaultIcon" "" "$INSTDIR\reader\ConiReader.exe,0"
  WriteRegStr HKCU "Software\Classes\ConiReader.epub\shell\open\command" "" '"$INSTDIR\reader\ConiReader.exe" "%1"'

  WriteRegStr HKCU "Software\Classes\.txt" "" "ConiReader.txt"
  WriteRegStr HKCU "Software\Classes\.txt" "Content Type" "text/plain"
  WriteRegStr HKCU "Software\Classes\.txt\OpenWithProgids" "ConiReader.txt" ""
  WriteRegStr HKCU "Software\Classes\ConiReader.txt" "" "TXT 电子书"
  WriteRegStr HKCU "Software\Classes\ConiReader.txt" "FriendlyTypeName" "TXT 电子书"
  WriteRegStr HKCU "Software\Classes\ConiReader.txt\DefaultIcon" "" "$INSTDIR\reader\ConiReader.exe,0"
  WriteRegStr HKCU "Software\Classes\ConiReader.txt\shell\open\command" "" '"$INSTDIR\reader\ConiReader.exe" "%1"'

  ; Register ConiReader as an "Open with" app and in Default Apps capabilities.
  WriteRegStr HKCU "Software\Classes\Applications\ConiReader.exe" "FriendlyAppName" "ConiReader 阅读器"
  WriteRegStr HKCU "Software\Classes\Applications\ConiReader.exe\DefaultIcon" "" "$INSTDIR\reader\ConiReader.exe,0"
  WriteRegStr HKCU "Software\Classes\Applications\ConiReader.exe\shell\open\command" "" '"$INSTDIR\reader\ConiReader.exe" "%1"'
  WriteRegStr HKCU "Software\Classes\Applications\ConiReader.exe\SupportedTypes" ".epub" ""
  WriteRegStr HKCU "Software\Classes\Applications\ConiReader.exe\SupportedTypes" ".txt" ""
  WriteRegStr HKCU "Software\ConiReader\Capabilities" "ApplicationName" "ConiReader"
  WriteRegStr HKCU "Software\ConiReader\Capabilities" "ApplicationDescription" "ConiReader 纯阅读软件"
  WriteRegStr HKCU "Software\ConiReader\Capabilities\FileAssociations" ".epub" "ConiReader.epub"
  WriteRegStr HKCU "Software\ConiReader\Capabilities\FileAssociations" ".txt" "ConiReader.txt"
  WriteRegStr HKCU "Software\RegisteredApplications" "ConiReader" "Software\ConiReader\Capabilities"
SectionEnd

!insertmacro MUI_FUNCTION_DESCRIPTION_BEGIN
  !insertmacro MUI_DESCRIPTION_TEXT ${SEC_COMMON} "公用基础组件（必选）：共享字体、Shader 与 PBR 纹理资源，初始化共享数据目录。"
  !insertmacro MUI_DESCRIPTION_TEXT ${SEC_LIBRARY} "ConiLibrary 3D 个人图书馆：3D 书房、书籍导入分类与局域网同步。"
  !insertmacro MUI_DESCRIPTION_TEXT ${SEC_READER} "ConiReader 纯阅读软件：EPUB/TXT/PDF 原生排版阅读，注册 conireader:// 协议与 .epub/.txt 关联。"
!insertmacro MUI_FUNCTION_DESCRIPTION_END

; ------------------------------------------------------------ Uninstall
Section "Uninstall"
  ; Remove program files only; never touch %LOCALAPPDATA%\ConiLibrary\shared user data.
  Delete "$INSTDIR\library\ConiLibrary.exe"
  RMDir /r "$INSTDIR\library"
  Delete "$INSTDIR\reader\ConiReader.exe"
  RMDir /r "$INSTDIR\reader"
  RMDir /r "$INSTDIR\common"
  Delete "$INSTDIR\Uninstall.exe"
  RMDir "$INSTDIR"

  Delete "$SMPROGRAMS\ConiLibrary 图书馆.lnk"
  Delete "$SMPROGRAMS\ConiReader 阅读器.lnk"
  Delete "$SMPROGRAMS\卸载 ConiLibrary.lnk"
  Delete "$DESKTOP\ConiLibrary 图书馆.lnk"
  Delete "$DESKTOP\ConiReader 阅读器.lnk"

  DeleteRegKey HKCU "${URI_KEY}"
  DeleteRegKey HKCU "Software\Classes\ConiReader.epub"
  DeleteRegKey HKCU "Software\Classes\ConiReader.txt"
  DeleteRegValue HKCU "Software\Classes\.epub\OpenWithProgids" "ConiReader.epub"
  DeleteRegValue HKCU "Software\Classes\.txt\OpenWithProgids" "ConiReader.txt"
  DeleteRegKey HKCU "Software\Classes\Applications\ConiReader.exe"
  DeleteRegKey HKCU "Software\ConiReader"
  DeleteRegValue HKCU "Software\RegisteredApplications" "ConiReader"
  ; Only remove the default value we wrote; never delete user's existing associations.
  ReadRegStr $0 HKCU "Software\Classes\.epub" ""
  ${If} $0 == "ConiReader.epub"
    DeleteRegValue HKCU "Software\Classes\.epub" ""
  ${EndIf}
  ReadRegStr $0 HKCU "Software\Classes\.txt" ""
  ${If} $0 == "ConiReader.txt"
    DeleteRegValue HKCU "Software\Classes\.txt" ""
  ${EndIf}

  DeleteRegKey HKCU "${UNINST_KEY}"
  DeleteRegKey HKCU "Software\ConiLibrary"
SectionEnd
