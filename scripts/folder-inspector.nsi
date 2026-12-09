Unicode True
RequestExecutionLevel user
ManifestDPIAware true
SetCompressor lzma
Name "目录说明器"
OutFile "${INSTALLER}"
InstallDir "$LOCALAPPDATA\Programs\Folder Inspector"
Icon "${APP_ICON}"
UninstallIcon "${APP_ICON}"

!include MUI2.nsh
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "SimpChinese"

!define APP_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\FolderInspectorDesktop"

Section "目录说明器"
    ReadRegStr $0 HKCU "${APP_KEY}" "InstallLocation"
    StrCmp $0 "" +3
    MessageBox MB_OK|MB_ICONSTOP "请先卸载当前用户已经安装的目录说明器。" /SD IDOK
    Abort
    IfFileExists "$INSTDIR\*.*" 0 +3
    MessageBox MB_OK|MB_ICONSTOP "请选择新的空文件夹作为安装目录。" /SD IDOK
    Abort
    SetOutPath "$INSTDIR"
    File "${RELEASE}\folder-inspector.exe"
    SetOutPath "$INSTDIR\vendor\everything"
    File "${RELEASE}\vendor\everything\Everything64.dll"
    File "${RELEASE}\vendor\everything\LICENSE.txt"
    File "${RELEASE}\vendor\everything\NOTICE.md"
    SetOutPath "$INSTDIR"
    WriteUninstaller "$INSTDIR\uninstall.exe"
    SetShellVarContext current
    CreateShortcut "$SMPROGRAMS\目录说明器.lnk" "$INSTDIR\folder-inspector.exe"
    WriteRegStr HKCU "${APP_KEY}" "DisplayName" "目录说明器"
    WriteRegStr HKCU "${APP_KEY}" "DisplayVersion" "${APP_VERSION}"
    WriteRegStr HKCU "${APP_KEY}" "DisplayIcon" "$INSTDIR\folder-inspector.exe"
    WriteRegStr HKCU "${APP_KEY}" "InstallLocation" "$INSTDIR"
    WriteRegStr HKCU "${APP_KEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
    WriteRegDWORD HKCU "${APP_KEY}" "NoModify" 1
    WriteRegDWORD HKCU "${APP_KEY}" "NoRepair" 1
SectionEnd

Section "Uninstall"
    SetShellVarContext current
    Delete "$SMPROGRAMS\目录说明器.lnk"
    Delete "$INSTDIR\vendor\everything\Everything64.dll"
    Delete "$INSTDIR\vendor\everything\LICENSE.txt"
    Delete "$INSTDIR\vendor\everything\NOTICE.md"
    Delete "$INSTDIR\folder-inspector.exe"
    Delete "$INSTDIR\uninstall.exe"
    RMDir "$INSTDIR\vendor\everything"
    RMDir "$INSTDIR\vendor"
    RMDir "$INSTDIR"
    DeleteRegKey HKCU "${APP_KEY}"
SectionEnd
