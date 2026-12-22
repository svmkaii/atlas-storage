; Portable cloud-built installer. The regular Windows Tauri build also produces MSI.
; This installer does not embed or download the WebView2 Runtime. If absent, it opens
; Microsoft's download page with consent and stops before writing application files.
Unicode true
RequestExecutionLevel user
SetCompressor /SOLID lzma
SetCompressorDictSize 32
ManifestDPIAware true

!include "MUI2.nsh"
!include "LogicLib.nsh"
!include "x64.nsh"
!include "WinVer.nsh"

!ifndef ATLAS_EXE
  !error "Pass -DATLAS_EXE=<absolute executable path>"
!endif
!ifndef ATLAS_OUTPUT
  !error "Pass -DATLAS_OUTPUT=<absolute installer path>"
!endif
!ifndef ATLAS_WEBVIEW_LOADER
  !error "Pass -DATLAS_WEBVIEW_LOADER=<absolute x64 WebView2Loader.dll path>"
!endif
!ifndef ATLAS_LICENSE
  !error "Pass -DATLAS_LICENSE=<absolute LICENSE path>"
!endif
!ifndef ATLAS_WEBVIEW_NOTICES_DIR
  !define ATLAS_WEBVIEW_NOTICES_DIR "${__FILEDIR__}/licenses"
!endif
!ifndef ATLAS_ICON
  !error "Pass -DATLAS_ICON=<absolute icon path>"
!endif
!ifndef ATLAS_VERSION
  !define ATLAS_VERSION "0.1.0"
!endif

!define WEBVIEW2_GUID "{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}"
!define UNINSTALL_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\Atlas Storage"
!define MUI_ICON "${ATLAS_ICON}"
!define MUI_UNICON "${ATLAS_ICON}"
!define MUI_ABORTWARNING

Name "Atlas Storage"
OutFile "${ATLAS_OUTPUT}"
InstallDir "$LOCALAPPDATA\Atlas Storage"
VIProductVersion "${ATLAS_VERSION}.0"
VIAddVersionKey /LANG=1036 "ProductName" "Atlas Storage"
VIAddVersionKey /LANG=1036 "FileDescription" "Installation d’Atlas Storage pour cet utilisateur"
VIAddVersionKey /LANG=1036 "FileVersion" "${ATLAS_VERSION}"
VIAddVersionKey /LANG=1036 "LegalCopyright" "Atlas Storage contributors — MIT"

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_LICENSE "${ATLAS_LICENSE}"
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "French"

Var WebViewVersion

Function .onInit
  SetShellVarContext current
  ${IfNot} ${RunningX64}
    MessageBox MB_OK|MB_ICONSTOP "Atlas Storage nécessite Windows 64 bits. Aucun fichier n’a été installé."
    Abort
  ${EndIf}
  ${IfNot} ${AtLeastWin10}
    MessageBox MB_OK|MB_ICONSTOP "Atlas Storage nécessite Windows 10 ou une version ultérieure. Aucun fichier n’a été installé."
    Abort
  ${EndIf}
  ; A runtime can be installed for this user or the whole machine in either registry view.
  SetRegView 64
  ReadRegStr $0 HKCU "${UNINSTALL_KEY}" "InstallLocation"
  ${If} $0 != ""
    StrCpy $INSTDIR "$0"
    ; Tauri's regular NSIS installer can store its installation path in quotes.
    StrCpy $0 "$INSTDIR" 1
    ${If} $0 == '$\"'
      StrCpy $INSTDIR "$INSTDIR" "" 1
      StrCpy $0 "$INSTDIR" 1 -1
      ${If} $0 == '$\"'
        StrCpy $INSTDIR "$INSTDIR" -1
      ${EndIf}
    ${EndIf}
  ${EndIf}
  ReadRegStr $WebViewVersion HKCU "Software\Microsoft\EdgeUpdate\Clients\${WEBVIEW2_GUID}" "pv"
  ${If} $WebViewVersion == ""
    ReadRegStr $WebViewVersion HKLM "Software\Microsoft\EdgeUpdate\Clients\${WEBVIEW2_GUID}" "pv"
  ${EndIf}
  ${If} $WebViewVersion == ""
    SetRegView 32
    ReadRegStr $WebViewVersion HKCU "Software\Microsoft\EdgeUpdate\Clients\${WEBVIEW2_GUID}" "pv"
    ${If} $WebViewVersion == ""
      ReadRegStr $WebViewVersion HKLM "Software\Microsoft\EdgeUpdate\Clients\${WEBVIEW2_GUID}" "pv"
    ${EndIf}
  ${EndIf}
  SetRegView 64
  ${If} $WebViewVersion == ""
  ${OrIf} $WebViewVersion == "0.0.0.0"
    IfSilent WebViewMissingSilent
    MessageBox MB_YESNO|MB_ICONINFORMATION "Le composant Microsoft Edge WebView2 est nécessaire pour afficher Atlas Storage.$\r$\n$\r$\nVoulez-vous ouvrir la page officielle Microsoft pour installer le Runtime Evergreen ? Une connexion Internet est nécessaire. Relancez ensuite cet installateur.$\r$\n$\r$\nAucun fichier Atlas n’a été installé." IDNO WebViewMissingSilent
    ExecShell "open" "https://developer.microsoft.com/microsoft-edge/webview2/"
    WebViewMissingSilent:
    SetErrorLevel 1603
    Abort
  ${EndIf}
FunctionEnd

Section "Atlas Storage"
  SetShellVarContext current
  SetRegView 64
  ClearErrors
  SetOutPath "$INSTDIR"
  IfErrors InstallFailed
  ; Write only explicitly owned files. App metadata and user files are never bundled.
  File /oname=atlas-storage.exe "${ATLAS_EXE}"
  IfErrors InstallFailed
  File /oname=WebView2Loader.dll "${ATLAS_WEBVIEW_LOADER}"
  IfErrors InstallFailed
  File /oname=LICENSE.txt "${ATLAS_LICENSE}"
  IfErrors InstallFailed
  File "${ATLAS_WEBVIEW_NOTICES_DIR}/WebView2-SDK-LICENSE.txt"
  File "${ATLAS_WEBVIEW_NOTICES_DIR}/WebView2-SDK-NOTICE.txt"
  File "${ATLAS_WEBVIEW_NOTICES_DIR}/WebView2-SDK-SOURCE.txt"
  IfErrors InstallFailed
  WriteUninstaller "$INSTDIR\Uninstall.exe"
  IfErrors InstallFailed
  CreateShortcut "$SMPROGRAMS\Atlas Storage.lnk" "$INSTDIR\atlas-storage.exe"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayName" "Atlas Storage"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayVersion" "${ATLAS_VERSION}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "Publisher" "Atlas Storage contributors"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayIcon" "$INSTDIR\atlas-storage.exe"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "UninstallString" '$\"$INSTDIR\Uninstall.exe$\"'
  WriteRegStr HKCU "${UNINSTALL_KEY}" "QuietUninstallString" '$\"$INSTDIR\Uninstall.exe$\" /S'
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoRepair" 1
  Goto InstallDone
  InstallFailed:
    MessageBox MB_OK|MB_ICONSTOP "Atlas Storage n’a pas pu être installé dans cet emplacement. Fermez une instance déjà ouverte puis réessayez."
    SetErrorLevel 1603
    Abort
  InstallDone:
SectionEnd

Section "Uninstall"
  SetShellVarContext current
  SetRegView 64
  IfFileExists "$INSTDIR\atlas-storage.exe" 0 ExeRemoved
  ClearErrors
  Delete "$INSTDIR\atlas-storage.exe"
  IfErrors UninstallFailed
  ExeRemoved:
  IfFileExists "$INSTDIR\WebView2Loader.dll" 0 LoaderRemoved
  ClearErrors
  Delete "$INSTDIR\WebView2Loader.dll"
  IfErrors UninstallFailed
  LoaderRemoved:
  Delete "$INSTDIR\LICENSE.txt"
  Delete "$INSTDIR\WebView2-SDK-LICENSE.txt"
  Delete "$INSTDIR\WebView2-SDK-NOTICE.txt"
  Delete "$INSTDIR\WebView2-SDK-SOURCE.txt"
  Delete "$SMPROGRAMS\Atlas Storage.lnk"
  DeleteRegKey HKCU "${UNINSTALL_KEY}"
  Delete "$INSTDIR\Uninstall.exe"
  ; Nonrecursive: never remove files added by the user or application metadata.
  RMDir "$INSTDIR"
  Goto UninstallDone
  UninstallFailed:
    MessageBox MB_OK|MB_ICONSTOP "Atlas Storage est peut-être encore ouvert. Fermez-le, puis relancez la désinstallation. Les données d’analyse locales ont été conservées."
    SetErrorLevel 1603
    Abort
  UninstallDone:
SectionEnd
