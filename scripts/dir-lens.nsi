Unicode True
RequestExecutionLevel user
ManifestDPIAware true
SetCompressor lzma
Name "DirLens 目录镜"
OutFile "${INSTALLER}"
InstallDir "$LOCALAPPDATA\Programs\DirLens"
Icon "${APP_ICON}"
UninstallIcon "${APP_ICON}"

VIProductVersion "${APP_VERSION}.0"
VIAddVersionKey "ProductName" "DirLens 目录镜"
VIAddVersionKey "FileDescription" "DirLens 目录镜安装程序"
VIAddVersionKey "CompanyName" "DirLens"
VIAddVersionKey "FileVersion" "${APP_VERSION}.0"
VIAddVersionKey "ProductVersion" "${APP_VERSION}"

!include MUI2.nsh
!include x64.nsh
!define MUI_PAGE_CUSTOMFUNCTION_LEAVE VerifyInstallDir
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "SimpChinese"

!define APP_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\DirLensDesktop"
!define WEBVIEW2_KEY "SOFTWARE\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}"
!define WEBVIEW2_CU_KEY "Software\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}"

Function CheckWebView2
    SetRegView 32
    ReadRegStr $1 HKLM "${WEBVIEW2_KEY}" "pv"
    StrCmp $1 "" check_64
    StrCmp $1 "0.0.0.0" check_64 wv_ok
check_64:
    ${If} ${RunningX64}
        SetRegView 64
        ReadRegStr $1 HKLM "${WEBVIEW2_KEY}" "pv"
        SetRegView 32
        StrCmp $1 "" check_cu
        StrCmp $1 "0.0.0.0" check_cu wv_ok
    ${EndIf}
check_cu:
    ReadRegStr $1 HKCU "${WEBVIEW2_CU_KEY}" "pv"
    StrCmp $1 "" wv_missing
    StrCmp $1 "0.0.0.0" wv_missing wv_ok
wv_missing:
    MessageBox MB_OK|MB_ICONSTOP "未检测到 Microsoft Edge WebView2 Runtime。请先安装 x64 WebView2 Runtime 后再安装 DirLens 目录镜。" /SD IDOK
    Abort
wv_ok:
FunctionEnd

Function VerifyInstallDir
    ReadRegStr $0 HKCU "${APP_KEY}" "InstallLocation"
    StrCmp $0 "" check_empty
    StrCmp $0 "$INSTDIR" dir_ok
    MessageBox MB_OK|MB_ICONSTOP "已安装于 $0。请选择原安装目录覆盖升级，或先卸载旧版本。" /SD IDOK
    Abort
check_empty:
    IfFileExists "$INSTDIR\*.*" 0 dir_ok
    MessageBox MB_OK|MB_ICONSTOP "请选择新的空文件夹作为安装目录。" /SD IDOK
    Abort
dir_ok:
FunctionEnd

Function .onInit
    Call CheckWebView2
    ReadRegStr $0 HKCU "${APP_KEY}" "InstallLocation"
    StrCmp $0 "" done
    StrCmp $INSTDIR "$LOCALAPPDATA\Programs\DirLens" 0 done
    StrCpy $INSTDIR $0
done:
FunctionEnd

!macro ProbeWriteLock FilePath ErrorMsg
    IfFileExists "${FilePath}" 0 +6
    ClearErrors
    FileOpen $1 "${FilePath}" a
    IfErrors 0 +3
    MessageBox MB_OK|MB_ICONSTOP "${ErrorMsg}" /SD IDOK
    Abort
    FileClose $1
!macroend

Section "DirLens 目录镜" SEC_MAIN
    ReadRegStr $0 HKCU "${APP_KEY}" "InstallLocation"
    StrCmp $0 "" fresh_install
    StrCmp $0 "$INSTDIR" upgrade_ready
    MessageBox MB_OK|MB_ICONSTOP "已安装于 $0。请选择原安装目录覆盖升级，或先卸载旧版本。" /SD IDOK
    Abort
fresh_install:
    IfFileExists "$INSTDIR\*.*" 0 upgrade_ready
    MessageBox MB_OK|MB_ICONSTOP "请选择新的空文件夹作为安装目录。" /SD IDOK
    Abort
upgrade_ready:
    !insertmacro ProbeWriteLock "$INSTDIR\dir-lens.exe" "检测到 DirLens 正在运行，请先关闭应用后再安装或覆盖升级。"
    !insertmacro ProbeWriteLock "$INSTDIR\dir-lens-cli.exe" "检测到 dir-lens-cli 正在运行，请先关闭相关进程后再安装或覆盖升级。"
    !insertmacro ProbeWriteLock "$INSTDIR\vendor\everything\Everything64.dll" "检测到 Everything64.dll 正在被占用，请先关闭相关进程后再安装或覆盖升级。"
    SetOutPath "$INSTDIR"
    File "${RELEASE}\dir-lens.exe"
    File "${RELEASE}\dir-lens-cli.exe"
    File "..\llms.txt"
    SetOutPath "$INSTDIR\skills\dir-lens"
    File "..\skills\dir-lens\SKILL.md"
    SetOutPath "$INSTDIR\skills\dir-lens\references"
    File "..\skills\dir-lens\references\windows.md"
    SetOutPath "$INSTDIR\vendor\everything"
    File "${RELEASE}\vendor\everything\Everything64.dll"
    File "${RELEASE}\vendor\everything\LICENSE.txt"
    File "${RELEASE}\vendor\everything\NOTICE.md"
    SetOutPath "$INSTDIR"
    WriteUninstaller "$INSTDIR\uninstall.exe"
    SetShellVarContext current
    CreateShortcut "$SMPROGRAMS\DirLens 目录镜.lnk" "$INSTDIR\dir-lens.exe"
    WriteRegStr HKCU "${APP_KEY}" "DisplayName" "DirLens 目录镜"
    WriteRegStr HKCU "${APP_KEY}" "DisplayVersion" "${APP_VERSION}"
    WriteRegStr HKCU "${APP_KEY}" "Publisher" "DirLens"
    WriteRegStr HKCU "${APP_KEY}" "DisplayIcon" "$INSTDIR\dir-lens.exe"
    WriteRegStr HKCU "${APP_KEY}" "InstallLocation" "$INSTDIR"
    WriteRegStr HKCU "${APP_KEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
    WriteRegDWORD HKCU "${APP_KEY}" "NoModify" 1
    WriteRegDWORD HKCU "${APP_KEY}" "NoRepair" 1
SectionEnd

Section -Post
    SectionGetSize ${SEC_MAIN} $1
    WriteRegDWORD HKCU "${APP_KEY}" "EstimatedSize" $1
SectionEnd

Section "Uninstall"
    !insertmacro ProbeWriteLock "$INSTDIR\dir-lens.exe" "检测到 DirLens 正在运行，请先关闭应用后再卸载。"
    !insertmacro ProbeWriteLock "$INSTDIR\dir-lens-cli.exe" "检测到 dir-lens-cli 正在运行，请先关闭相关进程后再卸载。"
    !insertmacro ProbeWriteLock "$INSTDIR\vendor\everything\Everything64.dll" "检测到 Everything64.dll 正在被占用，请先关闭相关进程后再卸载。"
    ClearErrors
    SetShellVarContext current
    Delete "$SMPROGRAMS\DirLens 目录镜.lnk"
    Delete "$INSTDIR\vendor\everything\Everything64.dll"
    Delete "$INSTDIR\vendor\everything\LICENSE.txt"
    Delete "$INSTDIR\vendor\everything\NOTICE.md"
    Delete "$INSTDIR\skills\dir-lens\references\windows.md"
    Delete "$INSTDIR\skills\dir-lens\SKILL.md"
    Delete "$INSTDIR\llms.txt"
    Delete "$INSTDIR\dir-lens-cli.exe"
    Delete "$INSTDIR\dir-lens.exe"
    IfErrors 0 remove_meta
    MessageBox MB_OK|MB_ICONSTOP "无法删除核心程序文件，请关闭正在运行的应用后重试卸载。" /SD IDOK
    Abort
remove_meta:
    Delete "$INSTDIR\uninstall.exe"
    RMDir "$INSTDIR\skills\dir-lens\references"
    RMDir "$INSTDIR\skills\dir-lens"
    RMDir "$INSTDIR\skills"
    RMDir "$INSTDIR\vendor\everything"
    RMDir "$INSTDIR\vendor"
    RMDir "$INSTDIR"
    DeleteRegKey HKCU "${APP_KEY}"
SectionEnd
