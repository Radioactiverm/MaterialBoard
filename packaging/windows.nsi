; The installer for Windows. packaging/windows.sh runs this and passes VERSION, PROGRAM, ICON and OUTPUT.
;
; It installs for the current user only, so Windows never asks for an administrator.
; The picture at the side is windows.svg:
;   rsvg-convert windows.svg | magick - -alpha off -colors 255 -type Palette -compress none BMP3:windows.bmp

Unicode true
SetCompressor /SOLID lzma
ManifestDPIAware true
RequestExecutionLevel user

!define NAME "MaterialBoard"
!define FILE "materialboard.exe"
!define PAGE "https://github.com/Radioactiverm/MaterialBoard"
!define UNINSTALL "Software\Microsoft\Windows\CurrentVersion\Uninstall\${NAME}"
!define AUTOSTART "Software\Microsoft\Windows\CurrentVersion\Run"

Name "${NAME}"
OutFile "${OUTPUT}"
InstallDir "$LOCALAPPDATA\Programs\${NAME}"
; An update goes where the last version is.
InstallDirRegKey HKCU "${UNINSTALL}" "InstallLocation"
BrandingText "${NAME} ${VERSION}"

VIProductVersion "${VERSION}.0"
VIAddVersionKey "ProductName" "${NAME}"
VIAddVersionKey "ProductVersion" "${VERSION}"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "FileDescription" "${NAME} installer"
VIAddVersionKey "LegalCopyright" "GNU GPL, version 3 or later"

!include "MUI2.nsh"
!include "LogicLib.nsh"
!include "FileFunc.nsh"
!include "WinVer.nsh"
!include "x64.nsh"

!define MUI_ICON "${ICON}"
!define MUI_UNICON "${ICON}"
!define MUI_WELCOMEFINISHPAGE_BITMAP "windows.bmp"
!define MUI_ABORTWARNING

!define MUI_WELCOMEPAGE_TITLE "Install ${NAME} ${VERSION}"
!define MUI_WELCOMEPAGE_TEXT "A soundboard and voice changer with a virtual microphone.$\r$\n$\r$\nIt is installed for you only and needs no administrator. If ${NAME} is running, it will be closed. Your sounds and settings stay as they are.$\r$\n$\r$\nIt also needs two free programs: VB-CABLE and FFmpeg. ${NAME} checks for them when it starts and tells you how to get what is missing."
!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES

!define MUI_FINISHPAGE_TITLE "${NAME} is installed"
!define MUI_FINISHPAGE_TEXT "You will find it in the Start menu.$\r$\n$\r$\nIn Discord, games and other apps, pick CABLE Output as the microphone."
!define MUI_FINISHPAGE_RUN "$INSTDIR\${FILE}"
!define MUI_FINISHPAGE_RUN_TEXT "Open ${NAME} now"
!define MUI_FINISHPAGE_SHOWREADME
!define MUI_FINISHPAGE_SHOWREADME_TEXT "Put a shortcut on the desktop"
!define MUI_FINISHPAGE_SHOWREADME_FUNCTION DesktopShortcut
!define MUI_FINISHPAGE_SHOWREADME_NOTCHECKED
!insertmacro MUI_PAGE_FINISH

!define MUI_UNCONFIRMPAGE_TEXT_TOP "${NAME} will be removed from this computer. Your sounds and settings stay in %APPDATA%\materialboard. Delete that folder too if you don't want to keep them."
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

; Windows cannot replace a program that runs. Closing the app's hidden window makes it quit
; by itself, within two seconds at most.
!macro CloseApp un
Function ${un}CloseApp
  StrCpy $1 0
  ${Do}
    FindWindow $0 "MaterialBoardShell"
    ${If} $0 = 0
      ; The window goes first and the program a moment later, so see if the file is free.
      ${IfNot} ${FileExists} "$INSTDIR\${FILE}"
        Return
      ${EndIf}
      ClearErrors
      FileOpen $2 "$INSTDIR\${FILE}" a
      ${IfNot} ${Errors}
        FileClose $2
        Return
      ${EndIf}
    ${ElseIf} $1 = 0
      DetailPrint "Closing ${NAME}"
      System::Call 'user32::PostMessageW(p r0, i ${WM_CLOSE}, p 0, p 0)'
    ${EndIf}
    IntOp $1 $1 + 1
    Sleep 100
  ${LoopUntil} $1 >= 80
  MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "${NAME} is still running. Quit it from its icon near the clock, then try again." /SD IDCANCEL IDRETRY again
  SetErrorLevel 2
  Abort "${NAME} is still running"
  again:
  Call ${un}CloseApp
FunctionEnd
!macroend
!insertmacro CloseApp ""
!insertmacro CloseApp "un."

Function .onInit
  ${IfNot} ${RunningX64}
  ${OrIfNot} ${AtLeastWin10}
    MessageBox MB_OK|MB_ICONSTOP "${NAME} needs 64-bit Windows 10 or 11." /SD IDOK
    SetErrorLevel 2
    Abort
  ${EndIf}
FunctionEnd

Function DesktopShortcut
  CreateShortcut "$DESKTOP\${NAME}.lnk" "$INSTDIR\${FILE}"
FunctionEnd

Section
  Call CloseApp
  SetOutPath "$INSTDIR"
  File "/oname=${FILE}" "${PROGRAM}"
  File "/oname=LICENSE.txt" "..\LICENSE"
  WriteUninstaller "$INSTDIR\uninstall.exe"
  CreateShortcut "$SMPROGRAMS\${NAME}.lnk" "$INSTDIR\${FILE}"

  ; Starting with Windows was maybe turned on in a copy without an installer.
  ReadRegStr $0 HKCU "${AUTOSTART}" "${NAME}"
  ${If} $0 != ""
    WriteRegStr HKCU "${AUTOSTART}" "${NAME}" '"$INSTDIR\${FILE}" --hidden'
  ${EndIf}

  WriteRegStr HKCU "${UNINSTALL}" "DisplayName" "${NAME}"
  WriteRegStr HKCU "${UNINSTALL}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINSTALL}" "DisplayIcon" "$INSTDIR\${FILE}"
  WriteRegStr HKCU "${UNINSTALL}" "Publisher" "Radioactiverm"
  WriteRegStr HKCU "${UNINSTALL}" "URLInfoAbout" "${PAGE}"
  WriteRegStr HKCU "${UNINSTALL}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTALL}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKCU "${UNINSTALL}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'
  WriteRegDWORD HKCU "${UNINSTALL}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINSTALL}" "NoRepair" 1
  ${GetSize} "$INSTDIR" "/S=0K" $0 $1 $2
  WriteRegDWORD HKCU "${UNINSTALL}" "EstimatedSize" $0
SectionEnd

Section "Uninstall"
  Call un.CloseApp
  ; Only what was installed: the folder may hold other files, such as ffmpeg.exe.
  Delete "$INSTDIR\${FILE}"
  Delete "$INSTDIR\LICENSE.txt"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
  Delete "$SMPROGRAMS\${NAME}.lnk"
  Delete "$DESKTOP\${NAME}.lnk"

  ReadRegStr $0 HKCU "${AUTOSTART}" "${NAME}"
  ${If} $0 == '"$INSTDIR\${FILE}" --hidden'
    DeleteRegValue HKCU "${AUTOSTART}" "${NAME}"
  ${EndIf}
  DeleteRegKey HKCU "${UNINSTALL}"
SectionEnd
