use super::{Catalog, known, path_key, registry_location};
use std::{
    collections::{BTreeMap, HashSet},
    ffi::{OsStr, OsString},
    fs,
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        fs::MetadataExt,
    },
    path::{Component, Path, PathBuf, Prefix},
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::HWND,
        Security::{
            Cryptography::{CERT_NAME_SIMPLE_DISPLAY_TYPE, CertGetNameStringW},
            WinTrust::*,
        },
        Storage::FileSystem::{
            GetDriveTypeW, GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW,
        },
        System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, IPersistFile, STGM_READ},
        UI::Shell::{
            FOLDERID_CommonPrograms, FOLDERID_Desktop, FOLDERID_Programs, FOLDERID_PublicDesktop,
            IShellLinkW, SLGP_RAWPATH, ShellLink,
        },
    },
    core::{Interface, PCWSTR},
};

#[derive(Clone, Debug)]
pub struct LocalProduct {
    pub directory: PathBuf,
    pub name: String,
    pub version: Option<String>,
    pub signer: Option<String>,
    pub executable: PathBuf,
    pub shortcut: Option<PathBuf>,
}

fn wide(value: &OsStr) -> Vec<u16> {
    value.encode_wide().chain([0]).collect()
}

// 不解析快捷方式参数，不调用 Resolve，避免定位失效链接时触发安装或搜索。
fn link_target(path: &Path) -> Option<PathBuf> {
    let file = wide(path.as_os_str());
    let mut buffer = vec![0u16; 32768];
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        let persist: IPersistFile = link.cast().ok()?;
        persist.Load(PCWSTR(file.as_ptr()), STGM_READ).ok()?;
        link.GetPath(&mut buffer, std::ptr::null_mut(), SLGP_RAWPATH.0 as u32)
            .ok()?;
    }
    let end = buffer.iter().position(|v| *v == 0)?;
    (end > 0).then(|| PathBuf::from(OsString::from_wide(&buffer[..end])))
}

fn fixed(path: &Path) -> bool {
    let Some(Component::Prefix(p)) = path.components().next() else {
        return false;
    };
    let Prefix::Disk(letter) = p.kind() else {
        return false;
    };
    let drive = [letter as u16, 58, 92, 0];
    // DRIVE_FIXED。先检查驱动器类型，再读取文件属性，避免访问网络映射盘。
    path.is_absolute() && unsafe { GetDriveTypeW(PCWSTR(drive.as_ptr())) == 3 }
}

fn ordinary(path: &Path) -> bool {
    // 跳过重解析点、离线文件以及需要云端召回的占位符。
    fs::symlink_metadata(path)
        .is_ok_and(|m| m.file_attributes() & (0x400 | 0x1000 | 0x40000 | 0x400000) == 0)
}

fn local_path(path: &Path) -> bool {
    fixed(path)
        && !path.components().any(|p| p == Component::ParentDir)
        && path
            .ancestors()
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .all(ordinary)
}

fn version_fields(path: PCWSTR) -> Option<(String, Option<String>)> {
    let size = unsafe { GetFileVersionInfoSizeW(path, None) };
    if size == 0 || size > 2 * 1024 * 1024 {
        return None;
    }
    let mut data = vec![0u32; (size as usize).div_ceil(4)];
    unsafe {
        GetFileVersionInfoW(path, None, size, data.as_mut_ptr().cast()).ok()?;
    }
    let query = |key: &str, binary: bool| -> Option<&[u16]> {
        let key = wide(OsStr::new(key));
        let mut ptr = std::ptr::null_mut();
        let mut len = 0;
        unsafe {
            if !VerQueryValueW(
                data.as_ptr().cast(),
                PCWSTR(key.as_ptr()),
                &mut ptr,
                &mut len,
            )
            .as_bool()
            {
                return None;
            }
            // Translation 的长度按字节返回，字符串的长度按 UTF-16 码元返回。
            let count = if binary { len / 2 } else { len } as usize;
            let start = ptr as usize;
            if count == 0
                || !start.is_multiple_of(2)
                || start < data.as_ptr() as usize
                || start.checked_add(count.checked_mul(2)?)? > data.as_ptr_range().end as usize
            {
                return None;
            }
            Some(std::slice::from_raw_parts(ptr.cast::<u16>(), count))
        }
    };
    for pair in query(r"\VarFileInfo\Translation", true)?
        .as_chunks::<2>()
        .0
        .iter()
        .take(16)
    {
        let field = |key: &str| {
            let raw = query(
                &format!(r"\StringFileInfo\{:04x}{:04x}\{key}", pair[0], pair[1]),
                false,
            )?;
            let value = String::from_utf16(raw).ok()?;
            let value = value.trim_end_matches('\0').trim();
            (!value.is_empty() && value.len() <= 240 && !value.chars().any(char::is_control))
                .then(|| value.to_owned())
        };
        if let Some(product) = field("ProductName") {
            return Some((
                product,
                field("ProductVersion").or_else(|| field("FileVersion")),
            ));
        }
    }
    None
}

fn verified_signer(path: PCWSTR) -> Option<String> {
    let mut file = WINTRUST_FILE_INFO {
        cbStruct: size_of::<WINTRUST_FILE_INFO>() as u32,
        pcwszFilePath: path,
        ..Default::default()
    };
    let mut trust = WINTRUST_DATA {
        cbStruct: size_of::<WINTRUST_DATA>() as u32,
        dwUIChoice: WTD_UI_NONE,
        dwUnionChoice: WTD_CHOICE_FILE,
        Anonymous: WINTRUST_DATA_0 { pFile: &mut file },
        dwStateAction: WTD_STATEACTION_VERIFY,
        dwProvFlags: WTD_CACHE_ONLY_URL_RETRIEVAL,
        fdwRevocationChecks: WTD_REVOKE_NONE,
        ..Default::default()
    };
    let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
    // 发布者只取自本机信任验证通过的签名证书，不采信版本资源中的 CompanyName。
    unsafe {
        let status = WinVerifyTrust(HWND::default(), &mut action, (&raw mut trust).cast());
        let result = (|| {
            if status != 0 || trust.hWVTStateData.is_invalid() {
                return None;
            }
            let data = WTHelperProvDataFromStateData(trust.hWVTStateData);
            if data.is_null() {
                return None;
            }
            let signer = WTHelperGetProvSignerFromChain(data, 0, false, 0);
            if signer.is_null() {
                return None;
            }
            let cert = WTHelperGetProvCertFromChain(signer, 0).as_ref()?.pCert;
            if cert.is_null() {
                return None;
            }
            let mut name = [0u16; 512];
            let n = CertGetNameStringW(
                cert,
                CERT_NAME_SIMPLE_DISPLAY_TYPE,
                0,
                None,
                Some(&mut name),
            ) as usize;
            if n < 2 || n >= name.len() {
                return None;
            }
            String::from_utf16(&name[..n - 1]).ok()
        })();
        // 即使验证失败，提供程序也可能已分配状态。
        trust.dwStateAction = WTD_STATEACTION_CLOSE;
        let _ = WinVerifyTrust(HWND::default(), &mut action, (&raw mut trust).cast());
        result
    }
}

fn same_product(a: &str, b: &str) -> bool {
    let compact = |text: &str| text.to_lowercase().replace([' ', '-', '_'], "");
    let key = compact(a);
    if key.chars().count() < 2 {
        return false;
    }
    key == compact(b)
        || crate::ownership::identity("path:local", a).is_some_and(|(id, _)| {
            crate::ownership::identity("path:local", b).is_some_and(|other| other.0 == id)
        })
}

fn matches_folder(dir: &Path, stem: &str, product: &str) -> bool {
    let Some(name) = dir.file_name().and_then(OsStr::to_str) else {
        return false;
    };
    let key = name.to_lowercase();
    if crate::ownership::generic_path(&key)
        || crate::ownership::vendor_only(&key)
        || matches!(
            key.as_str(),
            "apps"
                | "tools"
                | "games"
                | "portable"
                | "bin"
                | "downloads"
                | "desktop"
                | "programs"
                | "common"
                | "shared"
                | "resources"
                | "utilities"
        )
    {
        return false;
    }
    same_product(name, product)
        || (same_product(name, stem)
            && product
                .to_lowercase()
                .split_whitespace()
                .any(|p| p.eq_ignore_ascii_case(stem)))
}

fn inspect(catalog: &Catalog, exe: &Path, shortcut: Option<&Path>) -> Option<LocalProduct> {
    if !exe.extension()?.eq_ignore_ascii_case("exe") || !local_path(exe) {
        return None;
    }
    let stem = exe.file_stem()?.to_str()?;
    let key = stem.to_lowercase();
    if [
        "unins", "update", "setup", "install", "crash", "launcher", "helper",
    ]
    .iter()
    .any(|s| key.starts_with(s))
    {
        return None;
    }
    let mut directory = registry_location(exe.to_str()?, true, &catalog.roots)?;
    if directory.file_name()?.eq_ignore_ascii_case("bin") {
        directory.pop();
    }
    if directory.parent()?.parent().is_none()
        || catalog
            .roots
            .values()
            .any(|p| super::path_matches(&directory, p, false))
    {
        return None;
    }
    let path = wide(exe.as_os_str());
    let path = PCWSTR(path.as_ptr());
    let (name, version) = version_fields(path)?;
    if !matches_folder(&directory, stem, &name) {
        return None;
    }
    Some(LocalProduct {
        directory,
        name,
        version,
        signer: None,
        executable: exe.to_owned(),
        shortcut: shortcut.map(Path::to_owned),
    })
}

fn entries(path: &Path, limit: usize) -> Vec<PathBuf> {
    let mut files = Vec::new();
    if let Ok(dir) = fs::read_dir(path) {
        for item in dir.take(limit).flatten() {
            files.push(item.path());
        }
    }
    files.sort();
    files
}

pub fn collect(catalog: &Catalog) -> Vec<LocalProduct> {
    let started = Instant::now();
    let expired = || started.elapsed() >= Duration::from_secs(3);
    let mut targets = BTreeMap::new();
    let mut links = 0;
    let mut folders = 0;
    for (id, subfolders) in [
        (FOLDERID_Desktop, false),
        (FOLDERID_PublicDesktop, false),
        (FOLDERID_Programs, true),
        (FOLDERID_CommonPrograms, true),
    ] {
        let Some(root) = known(&id).filter(|p| local_path(p)) else {
            continue;
        };
        let mut dirs = vec![root];
        while let Some(dir) = dirs.pop() {
            folders += 1;
            if expired() || folders > 160 || links >= 320 {
                break;
            }
            for file in entries(&dir, 256) {
                if expired() || links >= 320 {
                    break;
                }
                if !ordinary(&file) {
                    continue;
                }
                if subfolders && file.is_dir() && dirs.len() < 160 {
                    dirs.push(file);
                } else if file
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("lnk"))
                {
                    links += 1;
                    if let Some(exe) = link_target(&file) {
                        targets.entry(exe).or_insert(Some(file));
                    }
                }
            }
        }
    }
    // 只检查应用容器的直接子目录及 bin，避免递归遍历用户的数据目录。
    let mut roots = Vec::new();
    if let Some(local) = catalog.roots.get("LocalAppData") {
        roots.push(local.join("Programs"));
    }
    for drive in b'A'..=b'Z' {
        let root = PathBuf::from(format!("{}:\\Apps", drive as char));
        if fixed(&root) {
            roots.push(root);
        }
    }
    for root in roots {
        if expired() || !local_path(&root) {
            continue;
        }
        for dir in entries(&root, 96) {
            if expired() || targets.len() >= 480 {
                break;
            }
            if !ordinary(&dir) || !dir.is_dir() {
                continue;
            }
            for folder in [dir.clone(), dir.join("bin")] {
                if !ordinary(&folder) {
                    continue;
                }
                for exe in entries(&folder, 64) {
                    if exe
                        .extension()
                        .is_some_and(|x| x.eq_ignore_ascii_case("exe"))
                        && exe.file_stem().is_some_and(|stem| {
                            dir.file_name()
                                .is_some_and(|name| name.eq_ignore_ascii_case(stem))
                        })
                    {
                        targets.entry(exe).or_insert(None);
                    }
                }
            }
        }
    }
    let mut seen = HashSet::new();
    let mut found = BTreeMap::<String, Option<LocalProduct>>::new();
    for (exe, shortcut) in targets {
        if expired() {
            break;
        }
        if !seen.insert(path_key(&exe)) {
            continue;
        }
        let Some(item) = inspect(catalog, &exe, shortcut.as_deref()) else {
            continue;
        };
        let key = path_key(&item.directory);
        // 共享目录出现不同产品时，不让枚举顺序决定归属。
        found
            .entry(key)
            .and_modify(|old| {
                if old
                    .as_ref()
                    .is_some_and(|p| !same_product(&p.name, &item.name))
                {
                    *old = None;
                }
            })
            .or_insert(Some(item));
    }
    // 签名验证的耗时受文件大小和证书缓存影响，不能阻塞其他程序的版本读取。
    let mut products: Vec<_> = found.into_values().flatten().collect();
    products.sort_by_cached_key(|item| {
        catalog.records.iter().any(|record| {
            record
                .location
                .as_ref()
                .is_some_and(|root| super::path_matches(&item.directory, root, true))
        })
    });
    for item in products.iter_mut().take(40) {
        if expired() {
            break;
        }
        if local_path(&item.executable)
            && fs::metadata(&item.executable).is_ok_and(|m| m.len() <= 256 * 1024 * 1024)
        {
            let path = wide(item.executable.as_os_str());
            item.signer = verified_signer(PCWSTR(path.as_ptr()));
        }
    }
    products
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "读取本机软件清单，只输出覆盖数量和总耗时"]
    fn local_evidence_coverage() {
        let baseline = Instant::now();
        let _ = super::super::collect(false);
        println!("registration_only={:?}", baseline.elapsed());
        let start = Instant::now();
        let catalog = super::super::collect(true);
        let links = catalog
            .local
            .iter()
            .filter(|p| p.shortcut.is_some())
            .count();
        let signed = catalog.local.iter().filter(|p| p.signer.is_some()).count();
        let versions = catalog.local.iter().filter(|p| p.version.is_some()).count();
        let extra = catalog
            .local
            .iter()
            .filter(|p| {
                !catalog.records.iter().any(|r| {
                    r.location
                        .as_ref()
                        .is_some_and(|loc| super::super::path_matches(&p.directory, loc, true))
                })
            })
            .count();
        println!(
            "local={} links={links} signed={signed} versions={versions} outside_registered_roots={extra} elapsed={:?}",
            catalog.local.len(),
            start.elapsed()
        );
    }

    #[test]
    fn product_boundaries_and_windows_version_resources() {
        assert!(matches_folder(
            Path::new(r"D:\Apps\Example Tool"),
            "example",
            "Example Tool"
        ));
        assert!(!matches_folder(Path::new(r"D:\Apps"), "apps", "Apps"));
        assert!(!matches_folder(
            Path::new(r"D:\Apps\Example Backup"),
            "example",
            "Example"
        ));
        assert!(!fixed(Path::new(r"\\server\share\app.exe")));
        let exe =
            PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join(r"System32\notepad.exe");
        let path = wide(exe.as_os_str());
        let (product, version) = version_fields(PCWSTR(path.as_ptr())).unwrap();
        assert!(!product.is_empty() && version.is_some());
    }
}
