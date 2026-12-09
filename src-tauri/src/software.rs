use crate::model::*;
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
    pub limitations: Vec<String>,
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
        let mut kind = REG_VALUE_TYPE(0);
        let mut len = 0;
        unsafe {
            if RegQueryValueExW(self.0, name, None, Some(&mut kind), None, Some(&mut len))
                != ERROR_SUCCESS
                || !(2..=65536).contains(&len)
                || len % 2 != 0
                || kind != REG_SZ
            {
                return None;
            }
            let mut buf = vec![0u16; len as usize / 2];
            if RegQueryValueExW(
                self.0,
                name,
                None,
                Some(&mut kind),
                Some(buf.as_mut_ptr().cast()),
                Some(&mut len),
            ) != ERROR_SUCCESS
                || kind != REG_SZ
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
fn location(path: PathBuf) -> Option<PathBuf> {
    (path.is_absolute()
        && path.parent().is_some()
        && path
            .components()
            .all(|p| !matches!(p, Component::ParentDir)))
    .then_some(path)
}
pub fn collect() -> Catalog {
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
                let path = record
                    .value(w!("InstallLocation"))
                    .and_then(|raw| location(PathBuf::from(raw)));
                let subkey = String::from_utf16_lossy(&buf[..len as usize]);
                let source = format!("{user} / {label} 位 / Uninstall\\{subkey}");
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
                        .and_then(|p| location(PathBuf::from(OsString::from_wide(&p))));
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
        unsafe {
            CoUninitialize();
        }
    } else {
        catalog
            .limitations
            .push(format!("MSIX/AppX COM 初始化失败 ({:#x})", init.0));
    }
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
