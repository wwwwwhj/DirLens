use std::path::Path;
use windows::{
    Win32::{
        System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize},
        UI::Shell::{
            BHID_SFUIObject, IExtractIconW, IShellItem, SHCreateItemFromParsingName, SHFILEINFOW,
            SHGFI_SYSICONINDEX, SHGetFileInfoW, SHUpdateImageW,
        },
    },
    core::{HSTRING, PCWSTR, Result},
};

pub(super) fn refresh(exe: &Path) -> Result<bool> {
    unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()? };
    // Shell 接口必须在当前线程退出 COM 之前释放。
    let result = notify(&HSTRING::from(exe));
    unsafe { CoUninitialize() };
    result
}

fn notify(exe: &HSTRING) -> Result<bool> {
    unsafe {
        let item: IShellItem = SHCreateItemFromParsingName(exe, None)?;
        let icon: IExtractIconW = item.BindToHandler(None, &BHID_SFUIObject)?;
        // 同路径替换 EXE 后，资源管理器的图标标识可能不是资源序号 0。
        let mut location = vec![0u16; 32768];
        let (mut index, mut flags) = (0, 0);
        icon.GetIconLocation(0, &mut location, &mut index, &mut flags)?;
        let mut info = SHFILEINFOW::default();
        if location[0] == 0
            || !location.contains(&0)
            || SHGetFileInfoW(
                exe,
                Default::default(),
                Some(&mut info),
                size_of::<SHFILEINFOW>() as u32,
                SHGFI_SYSICONINDEX,
            ) == 0
            || info.iIcon <= 0
        {
            return Ok(false);
        }
        SHUpdateImageW(PCWSTR(location.as_ptr()), index, flags, info.iIcon);
        Ok(true)
    }
}

#[test]
fn shell_resolves_the_embedded_application_icon() {
    assert!(refresh(&std::env::current_exe().unwrap()).unwrap());
}
