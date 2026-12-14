mod local;
use crate::model::*;
pub use local::LocalProduct;
use serde::Serialize;
use std::{
    collections::BTreeMap,
    ffi::OsString,
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Component, Path, PathBuf},
};
use windows::{
    Management::Deployment::PackageManager,
    Win32::{
        Foundation::{ERROR_FILE_NOT_FOUND, ERROR_NO_MORE_ITEMS, ERROR_SUCCESS},
        Globalization::{CSTR_EQUAL, CompareStringOrdinal},
        System::{
            Com::{COINIT_MULTITHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize},
            Registry::*,
        },
        UI::Shell::*,
    },
    core::{GUID, HSTRING, PCWSTR, PWSTR, w},
};

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SoftwareRecord {
    pub id: String,
    pub name: String,
    pub publisher: Option<String>,
    pub version: Option<String>,
    pub sources: Vec<String>,
    pub installation: Option<String>,
    #[serde(skip)]
    pub location: Option<PathBuf>,
}
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Catalog {
    pub observed: u64,
    pub records: Vec<SoftwareRecord>,
    #[serde(skip)]
    pub local: Vec<LocalProduct>,
    pub limitations: Vec<String>,
    #[serde(skip)]
    pub incomplete: bool,
    #[serde(skip)]
    pub roots: BTreeMap<String, PathBuf>,
}

pub fn encode(value: &Path) -> Vec<u8> {
    value
        .as_os_str()
        .encode_wide()
        .flat_map(u16::to_le_bytes)
        .collect()
}
pub fn decode(value: &[u8]) -> PathBuf {
    OsString::from_wide(
        &value
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect::<Vec<_>>(),
    )
    .into()
}
pub fn path_matches(path: &Path, rule: &Path, descendants: bool) -> bool {
    let mut parts = path.components();
    for expected in rule.components() {
        let Some(actual) = parts.next() else {
            return false;
        };
        if actual == expected {
            continue;
        }
        let units = |part: Component<'_>| part.as_os_str().encode_wide().collect::<Vec<_>>();
        if unsafe { CompareStringOrdinal(&units(actual), &units(expected), true) } != CSTR_EQUAL {
            return false;
        }
    }
    descendants || parts.next().is_none()
}

pub fn path_key(path: &Path) -> String {
    path.components()
        .collect::<PathBuf>()
        .to_string_lossy()
        .to_lowercase()
}

fn known(id: &GUID) -> Option<PathBuf> {
    unsafe {
        let value = SHGetKnownFolderPath(id, KF_FLAG_DONT_VERIFY, None).ok()?;
        let path = PathBuf::from(OsString::from_wide(value.as_wide()));
        CoTaskMemFree(Some(value.0.cast()));
        Some(path)
    }
}
struct Key(HKEY);
impl Drop for Key {
    fn drop(&mut self) {
        unsafe {
            let _ = RegCloseKey(self.0);
        }
    }
}
impl Key {
    fn open(parent: HKEY, path: PCWSTR, view: REG_SAM_FLAGS) -> std::result::Result<Self, u32> {
        let mut key = HKEY::default();
        let status = unsafe { RegOpenKeyExW(parent, path, None, KEY_READ | view, &mut key) };
        if status == ERROR_SUCCESS {
            Ok(Self(key))
        } else {
            Err(status.0)
        }
    }
    fn value(&self, name: PCWSTR) -> Option<OsString> {
        let mut len = 0;
        unsafe {
            if RegGetValueW(
                self.0,
                None,
                name,
                RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ,
                None,
                None,
                Some(&mut len),
            ) != ERROR_SUCCESS
                || !(2..=65536).contains(&len)
                || len % 2 != 0
            {
                return None;
            }
            let mut buf = vec![0u16; len as usize / 2];
            if RegGetValueW(
                self.0,
                None,
                name,
                RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ,
                None,
                Some(buf.as_mut_ptr().cast()),
                Some(&mut len),
            ) != ERROR_SUCCESS
            {
                return None;
            }
            let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
            (end > 0).then(|| OsString::from_wide(&buf[..end]))
        }
    }
    fn text(&self, name: PCWSTR) -> Option<String> {
        let text = self.value(name)?.to_string_lossy().trim().to_owned();
        (!text.is_empty()).then_some(text)
    }
}
#[derive(Default, Serialize)]
pub struct ResidueHints {
    processes: std::collections::BTreeSet<String>,
    services: std::collections::BTreeSet<String>,
    incomplete: bool,
}

// 只返回已有软件分组的匹配标识，不保存进程列表、命令行或服务配置。
pub fn residue_hints(ids: &std::collections::HashSet<String>) -> ResidueHints {
    use windows::Win32::{Foundation::CloseHandle, System::Diagnostics::ToolHelp::*};
    let mut hints = ResidueHints::default();
    let matching = |name: &str| {
        crate::ownership::identity("local:hint", name)
            .map(|(id, _)| id)
            .filter(|id| ids.contains(id))
    };
    if let Ok(handle) = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) } {
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut next = unsafe { Process32FirstW(handle, &mut entry) };
        while next.is_ok() {
            let end = entry
                .szExeFile
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(entry.szExeFile.len());
            let name = String::from_utf16_lossy(&entry.szExeFile[..end]).to_lowercase();
            if let Some(id) = name.strip_suffix(".exe").and_then(matching) {
                hints.processes.insert(id);
            }
            next = unsafe { Process32NextW(handle, &mut entry) };
        }
        if let Err(error) = next {
            hints.incomplete = error.code() != ERROR_NO_MORE_ITEMS.to_hresult();
        }
        unsafe {
            let _ = CloseHandle(handle);
        }
    } else {
        hints.incomplete = true;
    }
    let Ok(root) = Key::open(
        HKEY_LOCAL_MACHINE,
        w!("SYSTEM\\CurrentControlSet\\Services"),
        KEY_WOW64_64KEY,
    ) else {
        hints.incomplete = true;
        return hints;
    };
    for index in 0.. {
        let mut buf = [0u16; 257];
        let mut len = 256;
        let result = unsafe {
            RegEnumKeyExW(
                root.0,
                index,
                Some(PWSTR(buf.as_mut_ptr())),
                &mut len,
                None,
                None,
                None,
                None,
            )
        };
        if result == ERROR_NO_MORE_ITEMS {
            break;
        }
        if result != ERROR_SUCCESS {
            hints.incomplete = true;
            break;
        }
        let name = String::from_utf16_lossy(&buf[..len as usize]);
        if let Some(id) = matching(&name) {
            hints.services.insert(id);
        }
        let Ok(key) = Key::open(root.0, PCWSTR(buf.as_ptr()), KEY_WOW64_64KEY) else {
            hints.incomplete = true;
            continue;
        };
        if let Some(id) = key.text(w!("DisplayName")).as_deref().and_then(matching) {
            hints.services.insert(id);
        }
    }
    hints
}

fn location(path: PathBuf) -> Option<PathBuf> {
    (path.is_absolute()
        && path.parent().is_some()
        && path
            .components()
            .all(|p| !matches!(p, Component::ParentDir)))
    .then_some(path)
}

fn registry_location(raw: &str, icon: bool, roots: &BTreeMap<String, PathBuf>) -> Option<PathBuf> {
    let raw = raw.trim();
    let icon_tail = |tail: &str| {
        let tail = tail.trim();
        tail.is_empty()
            || tail
                .strip_prefix(',')
                .is_some_and(|n| n.trim().parse::<i32>().is_ok())
    };
    let (file, tail) = if let Some(quoted) = raw.strip_prefix('"') {
        quoted.split_once('"')?
    } else {
        // Spaces inside an unquoted path are ambiguous unless the suffix looks like options.
        let lower = raw.to_ascii_lowercase();
        let end = lower.match_indices('.').find_map(|(start, _)| {
            [".exe", ".dll", ".ico"].into_iter().find_map(|extension| {
                let tail = lower[start..].strip_prefix(extension)?;
                let valid = if icon {
                    icon_tail(tail)
                } else {
                    extension == ".exe"
                        && (tail.is_empty()
                            || tail.starts_with(char::is_whitespace)
                                && tail.trim_start().starts_with(['/', '-']))
                };
                valid.then_some(start + extension.len())
            })
        })?;
        raw.split_at(end)
    };
    if (icon && !icon_tail(tail))
        || (!icon && !tail.is_empty() && !tail.starts_with(char::is_whitespace))
    {
        return None;
    }
    if !valid_absolute_path(file) {
        return None;
    }
    let file = Path::new(file);
    let ext = file.extension()?.to_str()?.to_ascii_lowercase();
    if ext != "exe" && !(icon && matches!(ext.as_str(), "ico" | "dll")) {
        return None;
    }
    if !matches!(file.components().next(), Some(Component::Prefix(p)) if matches!(p.kind(), std::path::Prefix::Disk(_)))
        || !file.is_absolute()
        || matches!(
            file.file_stem()?.to_str()?.to_ascii_lowercase().as_str(),
            "msiexec"
                | "cmd"
                | "powershell"
                | "powershell_ise"
                | "pwsh"
                | "rundll32"
                | "wscript"
                | "cscript"
        )
    {
        return None;
    }
    install_location(file.parent()?.to_owned(), roots)
}

fn install_location(path: PathBuf, roots: &BTreeMap<String, PathBuf>) -> Option<PathBuf> {
    let parent = location(path)?;
    if !matches!(parent.components().next(), Some(Component::Prefix(p)) if matches!(p.kind(), std::path::Prefix::Disk(_)))
    {
        return None;
    }
    if parent
        .components()
        .filter_map(|part| part.as_os_str().to_str())
        .any(|part| {
            matches!(
                part.to_ascii_lowercase().as_str(),
                "windows" | "system32" | "syswow64"
            )
        })
        || roots
            .values()
            .any(|root| path_matches(&parent, root, false))
        || ["Windows", "System"]
            .iter()
            .filter_map(|name| roots.get(*name))
            .any(|root| path_matches(&parent, root, true))
        || [
            ("LocalAppData", "Programs"),
            ("LocalAppData", "Packages"),
            ("ProgramFiles", "WindowsApps"),
            ("ProgramFiles", "Common Files"),
            ("ProgramFilesX86", "Common Files"),
        ]
        .iter()
        .filter_map(|(root, name)| roots.get(*root).map(|path| path.join(name)))
        .any(|root| path_matches(&parent, &root, false))
    {
        return None;
    }
    Some(parent)
}

pub fn collect(infer_software: bool) -> Catalog {
    let mut catalog = Catalog {
        observed: now(),
        ..Default::default()
    };
    for (name, id) in [
        ("Windows", FOLDERID_Windows),
        ("System", FOLDERID_System),
        ("ProgramFiles", FOLDERID_ProgramFiles),
        ("ProgramFilesX86", FOLDERID_ProgramFilesX86),
        ("ProgramData", FOLDERID_ProgramData),
        ("LocalAppData", FOLDERID_LocalAppData),
        ("LocalLowAppData", FOLDERID_LocalAppDataLow),
        ("RoamingAppData", FOLDERID_RoamingAppData),
        ("UserProfile", FOLDERID_Profile),
        ("Documents", FOLDERID_Documents),
        ("Downloads", FOLDERID_Downloads),
        ("Desktop", FOLDERID_Desktop),
        ("Public", FOLDERID_Public),
        ("Pictures", FOLDERID_Pictures),
        ("Videos", FOLDERID_Videos),
        ("Music", FOLDERID_Music),
    ] {
        if let Some(path) = known(&id) {
            catalog.roots.insert(name.to_owned(), path);
        } else {
            catalog
                .limitations
                .push(format!("Known Folder {name} 不可用"));
        }
    }
    if let Some(temp) = std::env::var_os("TEMP")
        .map(PathBuf::from)
        .and_then(location)
        .or_else(|| {
            catalog
                .roots
                .get("LocalAppData")
                .map(|root| root.join("Temp"))
        })
    {
        // A custom TEMP value can name a whole drive or a shared system directory.
        if temp.file_name().is_some() {
            catalog.roots.insert("Temp".into(), temp);
        }
    }
    let uninstall = w!("SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall");
    let root_warnings = catalog.limitations.len();
    let mut records = BTreeMap::new();
    for (hive, user) in [
        (HKEY_LOCAL_MACHINE, "HKLM / 系统"),
        (HKEY_CURRENT_USER, "HKCU / 当前用户"),
    ] {
        for (view, label) in [(KEY_WOW64_64KEY, "64"), (KEY_WOW64_32KEY, "32")] {
            let key = match Key::open(hive, uninstall, view) {
                Ok(key) => key,
                Err(code) => {
                    if code != ERROR_FILE_NOT_FOUND.0 {
                        catalog
                            .limitations
                            .push(format!("{user} {label} 位视图不可读 ({code})"));
                    }
                    continue;
                }
            };
            for index in 0.. {
                let mut buf = [0u16; 256];
                let mut len = 256;
                let code = unsafe {
                    RegEnumKeyExW(
                        key.0,
                        index,
                        Some(PWSTR(buf.as_mut_ptr())),
                        &mut len,
                        None,
                        None,
                        None,
                        None,
                    )
                };
                if code == ERROR_NO_MORE_ITEMS {
                    break;
                }
                if code != ERROR_SUCCESS {
                    catalog
                        .limitations
                        .push(format!("{user} {label} 位枚举中断 ({})", code.0));
                    break;
                }
                let Ok(record) = Key::open(key.0, PCWSTR(buf.as_ptr()), view) else {
                    continue;
                };
                let Some(name) = record.text(w!("DisplayName")) else {
                    continue;
                };
                let publisher = record.text(w!("Publisher"));
                let version = record.text(w!("DisplayVersion"));
                let mut path = record.value(w!("InstallLocation")).and_then(|raw| {
                    install_location(
                        PathBuf::from(raw.to_str()?.trim().trim_matches('"')),
                        &catalog.roots,
                    )
                });
                let mut location_source = "";
                if path.is_none() {
                    for (key, label, icon) in [
                        (w!("DisplayIcon"), " / DisplayIcon", true),
                        (w!("UninstallString"), " / UninstallString", false),
                    ] {
                        if let Some(found) = record
                            .text(key)
                            .and_then(|raw| registry_location(&raw, icon, &catalog.roots))
                        {
                            path = Some(found);
                            location_source = label;
                            break;
                        }
                    }
                }
                let subkey = String::from_utf16_lossy(&buf[..len as usize]);
                let source = format!("{user} / {label} 位 / Uninstall\\{subkey}{location_source}");
                let signature = format!(
                    "{}\0{}\0{}\0{}",
                    name.to_lowercase(),
                    publisher.as_deref().unwrap_or("").to_lowercase(),
                    version.as_deref().unwrap_or(""),
                    path.as_ref()
                        .map(|p| format!("{:?}", encode(p)))
                        .unwrap_or_else(|| subkey.to_lowercase())
                );
                let entry = records.entry(signature).or_insert_with(|| SoftwareRecord {
                    id: String::new(),
                    name,
                    publisher,
                    version,
                    sources: vec![],
                    installation: path.as_ref().map(|p| p.to_string_lossy().into_owned()),
                    location: path,
                });
                if !entry.sources.contains(&source) {
                    entry.sources.push(source);
                }
            }
        }
    }
    catalog.records = records.into_values().collect();
    for (index, record) in catalog.records.iter_mut().enumerate() {
        record.id = format!("uninstall:{index}");
    }
    let init = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    if init.is_ok() {
        let packages = PackageManager::new()
            .and_then(|manager| manager.FindPackagesByUserSecurityId(&HSTRING::new()));
        match packages {
            Ok(packages) => {
                for pkg in packages {
                    let Ok(id) = pkg.Id() else {
                        continue;
                    };
                    let Ok(full) = id.FullName() else {
                        continue;
                    };
                    let Some(name) = pkg
                        .DisplayName()
                        .ok()
                        .filter(|s| !s.is_empty())
                        .or_else(|| id.Name().ok())
                    else {
                        continue;
                    };
                    let path = pkg
                        .InstalledLocation()
                        .and_then(|p| p.Path())
                        .ok()
                        .and_then(|p| {
                            install_location(PathBuf::from(OsString::from_wide(&p)), &catalog.roots)
                        });
                    catalog.records.push(SoftwareRecord {
                        id: format!("package:{full}"),
                        name: name.to_string_lossy(),
                        publisher: pkg
                            .PublisherDisplayName()
                            .ok()
                            .filter(|p| !p.is_empty())
                            .map(|p| p.to_string_lossy()),
                        version: id
                            .Version()
                            .ok()
                            .map(|v| format!("{}.{}.{}.{}", v.Major, v.Minor, v.Build, v.Revision)),
                        sources: vec![format!("MSIX/AppX / 当前用户 / {full}")],
                        installation: path.as_ref().map(|p| p.to_string_lossy().into_owned()),
                        location: path,
                    });
                }
            }
            Err(error) => catalog.limitations.push(format!(
                "当前用户 MSIX/AppX 枚举不可用 ({:#x})",
                error.code().0
            )),
        }
        if infer_software {
            catalog.local = local::collect(&catalog);
        }
        unsafe {
            CoUninitialize();
        }
    } else {
        catalog
            .limitations
            .push(format!("MSIX/AppX COM 初始化失败 ({:#x})", init.0));
    }
    catalog.incomplete = catalog.limitations.len() > root_warnings || catalog.records.is_empty();
    catalog.records.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then(a.id.cmp(&b.id))
    });
    catalog
        .limitations
        .push("仅系统登记和当前用户包。缺少登记或安装位置无法判定卸载、残留或归属。".into());
    catalog
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_fallback_extracts_application_directories_and_rejects_shared_roots() {
        let roots = BTreeMap::from([
            ("Windows".into(), PathBuf::from(r"C:\Windows")),
            ("ProgramFiles".into(), PathBuf::from(r"C:\Program Files")),
            (
                "LocalAppData".into(),
                PathBuf::from(r"C:\Profile\AppData\Local"),
            ),
        ]);
        for path in [
            r"C:\Windows",
            r"C:\Program Files",
            r"C:\Profile\AppData\Local\Programs",
            r"\\server\share\app",
        ] {
            assert!(install_location(path.into(), &roots).is_none());
        }
        for (source, icon, expected) in [
            (
                r#""C:\Program Files\Demo\demo.exe",0"#,
                true,
                r"C:\Program Files\Demo",
            ),
            (
                r"C:\Program Files\Demo\uninstall.exe /quiet",
                false,
                r"C:\Program Files\Demo",
            ),
            (r"D:\Apps\Demo\icon.dll,-3", true, r"D:\Apps\Demo"),
        ] {
            assert_eq!(
                registry_location(source, icon, &roots),
                Some(expected.into())
            );
        }
        for (source, icon) in [
            ("msiexec.exe /x {guid}", false),
            (r#""C:\Windows\System32\msiexec.exe" /x {guid}"#, false),
            (r"D:\system32\app.ico,0", true),
            (r"D:\Apps\cmd.exe /c something", false),
            (r"D:\Apps\PowerShell.exe -Command something", false),
            (r"C:\Program Files\demo.exe", true),
            (r"C:\Profile\AppData\Local\Programs\demo.exe", true),
            (r"C:\Widgets\..\demo.exe,0", true),
            (r"C:\tool.exe", false),
        ] {
            assert!(
                registry_location(source, icon, &roots).is_none(),
                "{source}"
            );
        }
    }
}
