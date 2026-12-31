use super::*;

// 只问字段是否存在，不取出路径以外的配置或资源管理器的搜索词。
pub(crate) fn has_value(key: &str, pattern: Option<&regex::Regex>, field: &str) -> bool {
    let field = HSTRING::from(field);
    let mut present = false;
    visit_keys(key, pattern, |key| {
        let mut size = 0;
        let status = unsafe {
            RegQueryValueExW(
                key.0,
                PCWSTR(field.as_ptr()),
                None,
                None,
                None,
                Some(&mut size),
            )
        };
        present |= status == ERROR_SUCCESS && size > 0;
        Some(())
    });
    present
}

// 状态未知、启动中、暂停中均不能视为服务已停止。
pub(crate) fn service_stopped(name: &str) -> bool {
    use windows::Win32::System::Services::*;
    let name = match name {
        "camsvc" => w!("camsvc"),
        "DoSvc" => w!("DoSvc"),
        _ => return false,
    };
    unsafe {
        let Ok(manager) = OpenSCManagerW(None, None, SC_MANAGER_CONNECT) else {
            return false;
        };
        let service = OpenServiceW(manager, name, SERVICE_QUERY_STATUS);
        let _ = CloseServiceHandle(manager);
        let Ok(service) = service else {
            return false;
        };
        let mut status = SERVICE_STATUS::default();
        let result = QueryServiceStatus(service, &mut status);
        let _ = CloseServiceHandle(service);
        result.is_ok() && status.dwCurrentState == SERVICE_STOPPED
    }
}

// 只查询更新安装器和重启标志，不能触发搜索、下载或安装更新。
pub(crate) fn updates_idle() -> bool {
    use windows::Win32::System::{
        Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
        UpdateAgent::*,
    };
    unsafe {
        if CoInitializeEx(None, COINIT_MULTITHREADED).is_err() {
            return false;
        }
        let query = || -> windows::core::Result<bool> {
            let info: ISystemInformation =
                CoCreateInstance(&SystemInformation, None, CLSCTX_INPROC_SERVER)?;
            let installer: IUpdateInstaller =
                CoCreateInstance(&UpdateInstaller, None, CLSCTX_INPROC_SERVER)?;
            Ok(!installer.IsBusy()?.as_bool() && !info.RebootRequired()?.as_bool())
        };
        let idle = query().unwrap_or(false);
        CoUninitialize();
        idle
    }
}

pub(crate) fn windows_version() -> Option<&'static str> {
    let build = Key::open(
        HKEY_LOCAL_MACHINE,
        w!("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion"),
        KEY_WOW64_64KEY,
    )
    .ok()?
    .text(w!("CurrentBuildNumber"))?
    .parse::<u32>()
    .ok()?;
    match build {
        22000.. => Some("win11"),
        10240..22000 => Some("win10"),
        _ => None,
    }
}

fn file_version(path: &Path) -> Option<[u32; 4]> {
    use windows::Win32::Storage::FileSystem::{
        GetFileVersionInfoSizeW, GetFileVersionInfoW, VS_FFI_SIGNATURE, VS_FIXEDFILEINFO,
        VerQueryValueW,
    };
    let path = HSTRING::from(path);
    unsafe {
        let len = GetFileVersionInfoSizeW(&path, None);
        if !(1..=1024 * 1024).contains(&len) {
            return None;
        }
        let mut info = vec![0u8; len as usize];
        GetFileVersionInfoW(&path, None, len, info.as_mut_ptr().cast()).ok()?;
        let mut ptr = std::ptr::null_mut();
        let mut size = 0;
        if !VerQueryValueW(info.as_ptr().cast(), w!("\\"), &mut ptr, &mut size).as_bool()
            || ptr.is_null()
            || (size as usize) < size_of::<VS_FIXEDFILEINFO>()
        {
            return None;
        }
        let fixed = ptr.cast::<VS_FIXEDFILEINFO>().read_unaligned();
        let (hi, lo) = (fixed.dwFileVersionMS, fixed.dwFileVersionLS);
        (fixed.dwSignature == VS_FFI_SIGNATURE as u32).then_some([
            hi >> 16,
            hi & 0xffff,
            lo >> 16,
            lo & 0xffff,
        ])
    }
}

fn edge_version(display: &str, beacon: Option<&str>, exe: [u32; 4]) -> Option<String> {
    // 更新期间三处版本可能不同，按原脚本保留其中最低版本及其后的所有版本。
    let mut lowest = exe;
    for raw in [Some(display), beacon].into_iter().flatten() {
        let parts: Vec<u32> = raw
            .split('.')
            .map(str::parse)
            .collect::<std::result::Result<_, _>>()
            .ok()?;
        lowest = lowest.min(parts.try_into().ok()?);
    }
    let [a, b, c, d] = lowest;
    Some(format!("{a}.{b}.{c}.{d}"))
}

fn uninstall_entry(catalog: &Catalog, subkey: PCWSTR) -> Option<(PathBuf, String)> {
    let key = [KEY_WOW64_32KEY, KEY_WOW64_64KEY]
        .into_iter()
        .find_map(|view| Key::open(HKEY_LOCAL_MACHINE, subkey, view).ok())?;
    let display = key.text(w!("DisplayVersion"))?;
    let installer = registry_location(&key.text(w!("UninstallString"))?, false, &catalog.roots)?;
    Some((installer, display))
}

pub(crate) fn wechat_install(catalog: &Catalog) -> Option<(PathBuf, String)> {
    let (installer, version) = uninstall_entry(
        catalog,
        w!("SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\WeChat"),
    )?;
    let app = installer.parent()?.join("WeChat");
    let windows = catalog.roots.get("Windows")?;
    (in_scope(r"C:\", windows) && in_scope(r"C:\", &app)).then_some((app, version))
}

pub(crate) fn edge_core(catalog: &Catalog) -> Option<PathBuf> {
    let (installer, display) = uninstall_entry(
        catalog,
        w!("SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\Microsoft Edge"),
    )?;
    let app = installer.parent()?.parent()?;
    if !in_scope(r"C:\", app)
        || !app
            .to_str()?
            .to_ascii_lowercase()
            .ends_with(r"\edge\application")
    {
        return None;
    }
    let beacon = Key::open(
        HKEY_CURRENT_USER,
        w!("SOFTWARE\\Microsoft\\Edge\\BLBeacon"),
        KEY_WOW64_32KEY,
    )
    .ok()
    .and_then(|key| key.text(w!("version")));
    let exe = file_version(&app.join("msedge.exe"))?;
    let version = edge_version(&display, beacon.as_deref(), exe)?;
    Some(app.parent()?.parent()?.join("EdgeCore").join(version))
}

#[test]
fn edge_uses_lowest_complete_version() {
    let pick = |display, beacon| edge_version(display, beacon, [157, 0, 1, 10]);
    assert_eq!(
        pick("157.0.1.11", Some("157.0.1.9")).as_deref(),
        Some("157.0.1.9")
    );
    assert_eq!(pick("156.0.1.1", None).as_deref(), Some("156.0.1.1"));
    assert_eq!(
        pick("158.0.1.1", Some("159.0.1.1")).as_deref(),
        Some("157.0.1.10")
    );
    assert!(pick("157.0.1", None).is_none());
}

// 仅内置的位置映射可以查询注册表。命令行参数不参与路径拼接。
pub(crate) fn locations(
    catalog: &Catalog,
    key: &str,
    value: &str,
    pattern: Option<&regex::Regex>,
    up: usize,
    component: bool,
) -> Vec<PathBuf> {
    let Some((_, subkey)) = key.split_once('\\') else {
        return vec![];
    };
    let crash = subkey == r"SYSTEM\CurrentControlSet\Control\CrashControl"
        && matches!(value, "DumpFile" | "MinidumpDir");
    let service =
        subkey == r"SYSTEM\CurrentControlSet\Services\EyooClientSVC" && value == "ImagePath";
    if !subkey.to_ascii_lowercase().starts_with("software\\") && !crash && !service {
        return vec![];
    }
    let field = HSTRING::from(value);
    let mut locations = Vec::new();
    visit_keys(key, pattern, |key| {
        let raw = key.text(PCWSTR(field.as_ptr()))?;
        if component {
            if crate::model::valid_path_segment(&raw) {
                locations.push(raw.into());
            }
            return Some(());
        }
        let (mut path, removed) = if service
            || ["UninstallString", "DisplayIcon"]
                .iter()
                .any(|v| value.eq_ignore_ascii_case(v))
        {
            (
                registry_location(
                    &raw,
                    value.eq_ignore_ascii_case("DisplayIcon"),
                    &catalog.roots,
                )?,
                1,
            )
        } else {
            let raw = raw.trim_matches('"');
            if !valid_absolute_path(raw) {
                return None;
            }
            (PathBuf::from(raw), 0)
        };
        for _ in removed..up {
            path = path.parent()?.to_owned();
        }
        locations.push(if crash {
            path
        } else {
            install_location(path, &catalog.roots)?
        });
        Some(())
    });
    locations
}

pub(crate) fn registered(key: &str) -> bool {
    let mut found = false;
    visit_keys(key, None, |_| {
        found = true;
        Some(())
    });
    found
}

pub(crate) fn absent(key: &str, pattern: Option<&regex::Regex>) -> bool {
    let mut found = false;
    let complete = visit_keys(key, pattern, |_| {
        found = true;
        Some(())
    });
    complete && !found
}

// 拒绝访问、枚举中断都不能作为软件已卸载的证据。
fn visit_keys(
    key: &str,
    pattern: Option<&regex::Regex>,
    mut read: impl FnMut(&Key) -> Option<()>,
) -> bool {
    let Some((hive, subkey)) = key.split_once('\\') else {
        return false;
    };
    let hive = match hive {
        "HKEY_LOCAL_MACHINE" => HKEY_LOCAL_MACHINE,
        "HKEY_CURRENT_USER" | "HKCU" => HKEY_CURRENT_USER,
        _ => return false,
    };
    let subkey = HSTRING::from(subkey);
    for view in [KEY_WOW64_64KEY, KEY_WOW64_32KEY] {
        let key = match Key::open(hive, PCWSTR(subkey.as_ptr()), view) {
            Ok(key) => key,
            Err(code) if code == ERROR_FILE_NOT_FOUND.0 => continue,
            Err(_) => return false,
        };
        if let Some(pattern) = pattern {
            for i in 0..=4096 {
                let mut buf = [0u16; 257];
                let mut len = 256;
                let status = unsafe {
                    RegEnumKeyExW(
                        key.0,
                        i,
                        Some(PWSTR(buf.as_mut_ptr())),
                        &mut len,
                        None,
                        None,
                        None,
                        None,
                    )
                };
                if status == ERROR_NO_MORE_ITEMS {
                    break;
                }
                if status != ERROR_SUCCESS || i == 4096 {
                    return false;
                }
                if pattern.is_match(&String::from_utf16_lossy(&buf[..len as usize])) {
                    let Ok(child) = Key::open(key.0, PCWSTR(buf.as_ptr()), view) else {
                        return false;
                    };
                    read(&child);
                }
            }
        } else {
            read(&key);
        }
    }
    true
}
