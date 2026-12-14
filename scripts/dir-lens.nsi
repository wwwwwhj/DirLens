Unicode True
RequestExecutionLevel user
ManifestDPIAware true
SetCompressor lzma
Name "DirLens 目录镜"
OutFile "${INSTALLER}"
InstallDir "$LOCALAPPDATA\Programs\DirLens"
Icon "${APP_ICON}"
UninstallIcon "${APP_ICON}"

!include MUI2.nsh
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "SimpChinese"

!define APP_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\DirLensDesktop"

Function .onInit
    ReadRegStr $0 HKCU "${APP_KEY}" "InstallLocation"
    StrCmp $0 "" done
    StrCmp $INSTDIR "$LOCALAPPDATA\Programs\DirLens" 0 done
    StrCpy $INSTDIR $0
done:
FunctionEnd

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
    SetOutPath "$INSTDIR"
    File "${RELEASE}\dir-lens.exe"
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
    SetShellVarContext current
    Delete "$SMPROGRAMS\DirLens 目录镜.lnk"
    Delete "$INSTDIR\vendor\everything\Everything64.dll"
    Delete "$INSTDIR\vendor\everything\LICENSE.txt"
    Delete "$INSTDIR\vendor\everything\NOTICE.md"
    Delete "$INSTDIR\dir-lens.exe"
    Delete "$INSTDIR\uninstall.exe"
    RMDir "$INSTDIR\vendor\everything"
    RMDir "$INSTDIR\vendor"
    RMDir "$INSTDIR"
    DeleteRegKey HKCU "${APP_KEY}"
SectionEnd
