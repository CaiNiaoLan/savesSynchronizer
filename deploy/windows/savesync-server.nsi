Unicode True
!include "MUI2.nsh"

Name "SaveSync Server"
OutFile "SaveSync-Server-Setup-0.8.0.exe"
InstallDir "$PROGRAMFILES64\SaveSync"
RequestExecutionLevel admin
SetCompressor /SOLID lzma

!define MUI_ABORTWARNING
!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

Section "SaveSync Server" SecMain
  SetOutPath "$INSTDIR"
  File "..\..\dist\windows\savesync-server.exe"
  File "install-service.ps1"
  SetOutPath "$INSTDIR\admin\dist"
  File /r "..\..\admin\dist\*.*"
  ExecWait 'powershell.exe -NoProfile -ExecutionPolicy Bypass -File "$INSTDIR\install-service.ps1" -InstallDir "$INSTDIR" -AdminDir "$INSTDIR\admin\dist"' $0
  WriteUninstaller "$INSTDIR\Uninstall.exe"
SectionEnd

Section "Uninstall"
  ExecWait 'sc.exe stop SaveSync'
  ExecWait 'sc.exe delete SaveSync'
  RMDir /r "$INSTDIR\admin"
  Delete "$INSTDIR\savesync-server.exe"
  Delete "$INSTDIR\install-service.ps1"
  Delete "$INSTDIR\Uninstall.exe"
  RMDir "$INSTDIR"
SectionEnd
