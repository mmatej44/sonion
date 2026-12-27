; Makes sonion-Setup.exe. build.sh calls this with
;   VERSION  like 0.1.0
;   FILES    the folder with what gets installed
;   OUT      the setup to write
;
; It installs for the user who starts it and never asks for an administrator. With /S it does so
; without a window. /D=C:\some\folder picks another folder, as the last argument and without quotes.

Unicode true
!include MUI2.nsh
!include LogicLib.nsh
!include WinVer.nsh
!include x64.nsh

!define UNINSTALL "Software\Microsoft\Windows\CurrentVersion\Uninstall\sonion"
; What this program was called up to version 0.1.2.
!define FORMER "RuStreamio"
!define UNINSTALL_FORMER "Software\Microsoft\Windows\CurrentVersion\Uninstall\${FORMER}"

Name "sonion"
Caption "sonion Setup"
BrandingText " "
OutFile "${OUT}"
InstallDir "$LOCALAPPDATA\Programs\sonion"
InstallDirRegKey HKCU "${UNINSTALL}" "InstallLocation"
RequestExecutionLevel user
ManifestDPIAware true
ManifestSupportedOS Win10
SetCompressor /SOLID lzma
SetCompressorDictSize 64
SetFont "Segoe UI" 9
AllowSkipFiles off
AutoCloseWindow true
ShowInstDetails nevershow
ShowUninstDetails nevershow

VIProductVersion "${VERSION}.0"
VIAddVersionKey ProductName "sonion"
VIAddVersionKey ProductVersion "${VERSION}"
VIAddVersionKey FileDescription "sonion Setup"
VIAddVersionKey FileVersion "${VERSION}"
VIAddVersionKey LegalCopyright ""

!define MUI_ICON "..\..\assets\sonion.ico"
!define MUI_UNICON "..\..\assets\sonion.ico"

Var Field
Var Box
Var IsOnDesktop
Var un.Box
Var un.WithLibrary
Var un.Farewell

Page custom ChooseFolder TakeFolder
!define MUI_PAGE_HEADER_TEXT "Installing sonion"
!define MUI_PAGE_HEADER_SUBTEXT "It opens by itself in a moment"
!define MUI_PAGE_CUSTOMFUNCTION_SHOW HideBack
!insertmacro MUI_PAGE_INSTFILES

UninstPage custom un.ChooseRest un.TakeRest
!define MUI_PAGE_HEADER_TEXT "Removing sonion"
!define MUI_PAGE_HEADER_SUBTEXT " "
!define MUI_PAGE_CUSTOMFUNCTION_SHOW un.HideBack
!define MUI_INSTFILESPAGE_FINISHHEADER_TEXT "sonion is removed"
!define MUI_INSTFILESPAGE_FINISHHEADER_SUBTEXT $un.Farewell
!insertmacro MUI_UNPAGE_INSTFILES

!insertmacro MUI_LANGUAGE "English"

!macro NAME_BUTTON TEXT
    GetDlgItem $0 $HWNDPARENT 1
    SendMessage $0 ${WM_SETTEXT} 0 "STR:${TEXT}"
!macroend

; There is no way back once it copies files.
!macro HIDE_BACK PREFIX
Function ${PREFIX}HideBack
    GetDlgItem $0 $HWNDPARENT 3
    ; Hiding is not enough, because NSIS shows the button again when it is done.
    System::Call "user32::MoveWindow(p$0, i0, i0, i0, i0, i1)"
FunctionEnd
!macroend
!insertmacro HIDE_BACK ""
!insertmacro HIDE_BACK "un."

; Closes sonion if it runs from the folder, because Windows does not replace running programs.
!macro MAKE_WAY PREFIX
Function ${PREFIX}MakeWay
    ${IfNot} ${FileExists} "$INSTDIR\sonion.exe"
        Return
    ${EndIf}
    StrCpy $1 0
    ${Do}
        ClearErrors
        FileOpen $0 "$INSTDIR\sonion.exe" a
        ${IfNot} ${Errors}
            FileClose $0
            Return
        ${EndIf}
        ${If} $1 = 0
            ; It saves the place in the film on its way out.
            ExecWait '"$INSTDIR\sonion.exe" --quit'
        ${EndIf}
        ${If} $1 >= 20
            MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "sonion is still open. Close it, then try again." /SD IDCANCEL IDRETRY again
            SetErrorLevel 2
            Quit
            again:
            StrCpy $1 -1
        ${EndIf}
        IntOp $1 $1 + 1
        Sleep 250
    ${Loop}
FunctionEnd
!macroend
!insertmacro MAKE_WAY ""
!insertmacro MAKE_WAY "un."

; Takes the place of the program under its former name. Everything the user has in it comes along.
Function ReplaceFormer
    ReadRegStr $2 HKCU "${UNINSTALL_FORMER}" "InstallLocation"
    ${If} $2 == ""
    ${OrIfNot} ${FileExists} "$2\uninstall.exe"
        Return
    ${EndIf}
    ; It saves the place in the film on its way out. Files that are in use cannot move.
    ExecWait '"$2\${FORMER}.exe" --quit'
    ; Its own setup deletes what was downloaded, so that moves first.
    CreateDirectory "$LOCALAPPDATA\sonion"
    Rename "$LOCALAPPDATA\${FORMER}\cache" "$LOCALAPPDATA\sonion\cache"
    ; With the last argument it does not copy itself to another folder, so there is an end to wait for.
    ExecWait '"$2\uninstall.exe" /S _?=$2'
    ${If} ${FileExists} "$2\${FORMER}.exe"
        ; It is still open. Then its library stays as well, and gets copied at the first start.
        Return
    ${EndIf}
    Delete "$2\uninstall.exe"
    RMDir "$2"
    CreateDirectory "$APPDATA\sonion"
    Rename "$APPDATA\${FORMER}\config" "$APPDATA\sonion\config"
    RMDir "$APPDATA\${FORMER}"
FunctionEnd

Function .onInit
    ${IfNot} ${RunningX64}
    ${OrIfNot} ${AtLeastWin10}
        MessageBox MB_OK|MB_ICONSTOP "sonion needs Windows 10 or 11, in the 64-bit version." /SD IDOK
        SetErrorLevel 2
        Quit
    ${EndIf}
    ; An update leaves the desktop the way it is.
    StrCpy $IsOnDesktop ${BST_CHECKED}
    ${If} ${FileExists} "$INSTDIR\sonion.exe"
    ${AndIfNot} ${FileExists} "$DESKTOP\sonion.lnk"
        StrCpy $IsOnDesktop ${BST_UNCHECKED}
    ${EndIf}
FunctionEnd

Function ChooseFolder
    ${If} ${FileExists} "$INSTDIR\sonion.exe"
        !insertmacro MUI_HEADER_TEXT "Update sonion" "To version ${VERSION}. Your library and settings stay."
        !insertmacro NAME_BUTTON "&Update"
    ${Else}
        !insertmacro MUI_HEADER_TEXT "Install sonion" "Version ${VERSION}"
    ${EndIf}
    nsDialogs::Create 1018
    Pop $0
    ${NSD_CreateLabel} 0 6u 100% 10u "Folder"
    Pop $0
    ${NSD_CreateDirRequest} 0 18u 236u 14u "$INSTDIR"
    Pop $Field
    ${NSD_CreateBrowseButton} 242u 17u 58u 16u "Change..."
    Pop $0
    ${NSD_OnClick} $0 Browse
    SectionGetSize 0 $1
    IntOp $1 $1 + 1023
    IntOp $1 $1 / 1024
    ${NSD_CreateLabel} 0 37u 100% 10u "Takes up $1 MB. It is installed only for you, so no administrator is needed."
    Pop $0
    ${NSD_CreateCheckbox} 0 62u 100% 12u "Put an icon on the desktop"
    Pop $Box
    ${NSD_SetState} $Box $IsOnDesktop
    nsDialogs::Show
FunctionEnd

Function Browse
    ${NSD_GetText} $Field $0
    nsDialogs::SelectFolderDialog "Where should sonion go?" "$0"
    Pop $0
    ${If} $0 != error
        ${NSD_SetText} $Field "$0"
    ${EndIf}
FunctionEnd

Function TakeFolder
    ${NSD_GetState} $Box $IsOnDesktop
    ${NSD_GetText} $Field $INSTDIR
    ; Finds out now whether it can write there, and not halfway through.
    ClearErrors
    CreateDirectory "$INSTDIR"
    GetTempFileName $0 "$INSTDIR"
    ${If} ${Errors}
        MessageBox MB_OK|MB_ICONEXCLAMATION "Nothing can be written to this folder. Choose another one."
        Abort
    ${EndIf}
    Delete "$0"
FunctionEnd

Section
    SetDetailsPrint none
    Call MakeWay
    Call ReplaceFormer
    SetOutPath "$INSTDIR"
    File "${FILES}\sonion.exe"
    File "${FILES}\libmpv-2.dll"
    WriteUninstaller "$INSTDIR\uninstall.exe"
    SetOutPath "$INSTDIR\licenses"
    File "${FILES}\licenses\*"
    ; The shortcuts start the program in this folder.
    SetOutPath "$INSTDIR"

    CreateShortCut "$SMPROGRAMS\sonion.lnk" "$INSTDIR\sonion.exe"
    ${If} $IsOnDesktop = ${BST_CHECKED}
        CreateShortCut "$DESKTOP\sonion.lnk" "$INSTDIR\sonion.exe"
    ${Else}
        Delete "$DESKTOP\sonion.lnk"
    ${EndIf}

    ; For the list of apps in the settings of Windows, without what an older version wrote there.
    DeleteRegKey HKCU "${UNINSTALL}"
    WriteRegStr HKCU "${UNINSTALL}" "DisplayName" "sonion"
    WriteRegStr HKCU "${UNINSTALL}" "DisplayVersion" "${VERSION}"
    WriteRegStr HKCU "${UNINSTALL}" "DisplayIcon" "$INSTDIR\sonion.exe"
    WriteRegStr HKCU "${UNINSTALL}" "Publisher" "sonion"
    WriteRegStr HKCU "${UNINSTALL}" "InstallLocation" "$INSTDIR"
    WriteRegStr HKCU "${UNINSTALL}" "UninstallString" '"$INSTDIR\uninstall.exe"'
    WriteRegStr HKCU "${UNINSTALL}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'
    SectionGetSize 0 $0
    WriteRegDWORD HKCU "${UNINSTALL}" "EstimatedSize" $0
    WriteRegDWORD HKCU "${UNINSTALL}" "NoModify" 1
    WriteRegDWORD HKCU "${UNINSTALL}" "NoRepair" 1
SectionEnd

Function .onInstSuccess
    ${IfNot} ${Silent}
        Exec '"$INSTDIR\sonion.exe"'
    ${EndIf}
FunctionEnd

Function un.ChooseRest
    !insertmacro MUI_HEADER_TEXT "Remove sonion" "What it has downloaded so far is deleted too"
    !insertmacro NAME_BUTTON "&Remove"
    nsDialogs::Create 1018
    Pop $0
    ${NSD_CreateCheckbox} 0 6u 100% 12u "Also delete my library, add-ons and settings"
    Pop $un.Box
    nsDialogs::Show
FunctionEnd

Function un.TakeRest
    ${NSD_GetState} $un.Box $un.WithLibrary
FunctionEnd

Section "Uninstall"
    SetDetailsPrint none
    Call un.MakeWay
    ; Gives the links of add-ons back to the program that opened them before.
    ExecWait '"$INSTDIR\sonion.exe" --forget-links'
    Delete "$INSTDIR\sonion.exe"
    Delete "$INSTDIR\libmpv-2.dll"
    Delete "$INSTDIR\uninstall.exe"
    Delete "$INSTDIR\licenses\libmpv.sh"
    Delete "$INSTDIR\licenses\libmpv.sources"
    Delete "$INSTDIR\licenses\libmpv.txt"
    Delete "$INSTDIR\licenses\sonion.txt"
    RMDir "$INSTDIR\licenses"
    ; Stays if there is anything else in it.
    RMDir "$INSTDIR"
    Delete "$SMPROGRAMS\sonion.lnk"
    Delete "$DESKTOP\sonion.lnk"
    DeleteRegKey HKCU "${UNINSTALL}"

    RMDir /r "$LOCALAPPDATA\sonion\cache"
    RMDir "$LOCALAPPDATA\sonion"
    ${If} $un.WithLibrary = ${BST_CHECKED}
        RMDir /r "$APPDATA\sonion\config"
        RMDir "$APPDATA\sonion"
        ; What is left from the former name would come back with the next setup.
        ReadRegStr $0 HKCU "${UNINSTALL_FORMER}" "InstallLocation"
        ${If} $0 == ""
            RMDir /r "$APPDATA\${FORMER}\config"
            RMDir "$APPDATA\${FORMER}"
        ${EndIf}
        StrCpy $un.Farewell "So are your library, add-ons and settings"
    ${Else}
        StrCpy $un.Farewell "Your library, add-ons and settings are kept for next time"
    ${EndIf}
SectionEnd
