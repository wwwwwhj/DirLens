use dir_lens::model::{Error, Result};
use std::{
    ffi::c_void,
    fs,
    io::Write,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Networking::WinInet::*,
        Security::Cryptography::{BCRYPT_SHA256_ALG_HANDLE, BCryptHash},
        Storage::FileSystem::MoveFileW,
    },
    core::{HSTRING, PCWSTR, w},
};

pub const VERSION: &str = "1.4.1.1032";
pub fn download_url() -> String {
    format!("https://www.voidtools.com/Everything-{VERSION}.x64.zip")
}

const ZIP_SIZE: usize = 1_906_504;
const ZIP_SHA256: &str = "698df475ec44e638f66f1b6a32d28fea613cec78d3b6310e6abe53431eeb940c";
pub(super) const EXE_SHA256: &str =
    "f191f756996a14a11e5445fa7103d302efd510cf2fbf920e6c0c8ed51d512e36";

pub(super) fn sha256(bytes: &[u8]) -> Result<String> {
    let mut hash = [0; 32];
    unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, bytes, &mut hash) }
        .ok()
        .map_err(|e| Error::new("checksum", e.to_string()))?;
    Ok(hash.iter().map(|b| format!("{b:02x}")).collect())
}

struct Handle(*mut c_void);
impl Handle {
    fn new(raw: *mut c_void) -> windows::core::Result<Self> {
        if raw.is_null() {
            Err(windows::core::Error::from_thread())
        } else {
            Ok(Self(raw))
        }
    }
}
impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            let _ = InternetCloseHandle(self.0);
        }
    }
}

fn download(progress: impl Fn(u8)) -> Result<Vec<u8>> {
    let start = Instant::now();
    let mut bytes = Vec::with_capacity(ZIP_SIZE);
    let mut percent = 0;
    let http = |e| {
        Error::new(
            "download",
            format!("无法从 voidtools 下载，请检查网络后重试。{e}"),
        )
    };
    unsafe {
        // 桌面下载使用当前用户的 Windows 网络设置，包括手动代理和 PAC。
        let session = Handle::new(InternetOpenW(
            w!("DirLens"),
            INTERNET_OPEN_TYPE_PRECONFIG.0,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        ))
        .map_err(http)?;
        let timeout = 30_000u32;
        for option in [
            INTERNET_OPTION_CONNECT_TIMEOUT,
            INTERNET_OPTION_RECEIVE_TIMEOUT,
        ] {
            InternetSetOptionW(
                Some(session.0),
                option,
                Some((&raw const timeout).cast()),
                size_of::<u32>() as u32,
            )
            .map_err(http)?;
        }
        let url = HSTRING::from(download_url());
        let req = Handle::new(InternetOpenUrlW(
            session.0,
            &url,
            None,
            INTERNET_FLAG_RELOAD
                | INTERNET_FLAG_NO_CACHE_WRITE
                | INTERNET_FLAG_NO_COOKIES
                | INTERNET_FLAG_NO_AUTH
                | INTERNET_FLAG_NO_UI,
            None,
        ))
        .map_err(http)?;
        let mut status = 0u32;
        let mut len = size_of::<u32>() as u32;
        HttpQueryInfoW(
            req.0,
            HTTP_QUERY_STATUS_CODE | HTTP_QUERY_FLAG_NUMBER,
            Some((&raw mut status).cast()),
            &mut len,
            None,
        )
        .map_err(http)?;
        if status != 200 {
            return Err(Error::new(
                "download",
                format!("官网下载失败（HTTP {status}），请稍后重试。"),
            ));
        }
        let mut chunk = [0u8; 32768];
        loop {
            if start.elapsed() > Duration::from_secs(90) {
                return Err(Error::new("download", "下载超时，请重试。"));
            }
            let mut read = 0;
            InternetReadFile(
                req.0,
                chunk.as_mut_ptr().cast(),
                chunk.len() as u32,
                &mut read,
            )
            .map_err(http)?;
            if read == 0 {
                break;
            }
            if bytes.len() + read as usize > ZIP_SIZE {
                return Err(invalid_package());
            }
            bytes.extend_from_slice(&chunk[..read as usize]);
            let next = (bytes.len() * 100 / ZIP_SIZE) as u8;
            if next != percent {
                percent = next;
                progress(percent);
            }
        }
    }
    Ok(bytes)
}

fn invalid_package() -> Error {
    Error::new(
        "checksum",
        "便携包与已核验的官方版本不符，已停止安装。请重试或从官网下载。",
    )
}

// 只解压已校验的固定发行包中的两个 Deflate 条目，不把归档中的路径交给文件系统。
fn entry(zip: &mut &[u8], name: &[u8], limit: usize) -> Result<Vec<u8>> {
    let header = zip.get(..30).ok_or_else(invalid_package)?;
    let length = u32::from_le_bytes(header[18..22].try_into().unwrap()) as usize;
    if &header[..4] != b"PK\x03\x04"
        || header[8..10] != [8, 0]
        || header[26..28] != (name.len() as u16).to_le_bytes()
        || header[28..30] != [0, 0]
    {
        return Err(invalid_package());
    }
    let data = zip[30..].strip_prefix(name).ok_or_else(invalid_package)?;
    let (compressed, rest) = data.split_at_checked(length).ok_or_else(invalid_package)?;
    *zip = rest;
    miniz_oxide::inflate::decompress_to_vec_with_limit(compressed, limit)
        .map_err(|_| invalid_package())
}

fn unpack(target: &Path, mut zip: &[u8]) -> Result<PathBuf> {
    if zip.len() != ZIP_SIZE || sha256(zip)? != ZIP_SHA256 {
        return Err(invalid_package());
    }
    let exe = entry(&mut zip, b"everything.exe", 4 << 20)?;
    let lang = entry(&mut zip, b"Everything.lng", 2 << 20)?;
    if sha256(&exe)? != EXE_SHA256 {
        return Err(invalid_package());
    }
    let parent = target.parent().ok_or_else(invalid_package)?;
    fs::create_dir_all(parent)?;
    let id = unsafe { windows::Win32::System::Com::CoCreateGuid() }
        .map_err(|e| Error::new("install", e.to_string()))?;
    let stage = parent.join(format!(".dir-lens-{id:?}"));
    fs::create_dir(&stage)?;
    let write = || -> Result<()> {
        for (name, bytes) in [("Everything.exe", exe), ("Everything.lng", lang)] {
            fs::File::create_new(stage.join(name))?.write_all(&bytes)?;
        }
        // 目录选择后目标仍可能被其他进程创建。最终发布也必须拒绝覆盖。
        unsafe { MoveFileW(&HSTRING::from(stage.as_path()), &HSTRING::from(target)) }
            .map_err(|e| Error::new("install", format!("无法创建安装目录，请选择其他位置。{e}")))
    };
    if let Err(err) = write() {
        for file in ["Everything.exe", "Everything.lng"] {
            let _ = fs::remove_file(stage.join(file));
        }
        let _ = fs::remove_dir(stage);
        return Err(err);
    }
    Ok(target.join("Everything.exe"))
}

pub fn install(target: &Path, progress: impl Fn(u8)) -> Result<PathBuf> {
    if !super::local(target) {
        return Err(Error::new("install", "请选择本机磁盘上的文件夹。"));
    }
    if target.try_exists()? {
        return Err(Error::new(
            "install",
            "目标目录已存在。请选择其他位置，或取消后选择已有程序。",
        ));
    }
    unpack(target, &download(progress)?)
}

#[test]
fn reject_changed_archive_and_occupied_directory() {
    let target = std::env::current_exe()
        .unwrap()
        .with_file_name("invalid-everything-archive");
    assert_eq!(
        unpack(&target, &vec![0; ZIP_SIZE]).unwrap_err().code,
        "checksum"
    );
    assert!(!target.exists());
    let occupied = std::env::current_exe().unwrap();
    assert_eq!(
        install(occupied.parent().unwrap(), |_| panic!("不应下载"))
            .unwrap_err()
            .code,
        "install"
    );
    assert!(occupied.is_file());
}

#[test]
#[ignore = "requires DIR_LENS_EVERYTHING_ZIP pointing to the pinned portable archive"]
fn verified_portable_archive() {
    use super::{Reply, Request, checked_file, detect, handle};
    use std::sync::Arc;
    let archive = fs::read(std::env::var_os("DIR_LENS_EVERYTHING_ZIP").unwrap()).unwrap();
    let home = std::env::current_exe()
        .unwrap()
        .with_file_name(format!("dir-lens-portable-{}", dir_lens::model::now()));
    fs::create_dir(&home).unwrap();
    let svc = crate::worker::prepare(home.clone(), true, Arc::new(|_| {})).unwrap();
    let target = home.join("自选目录/Everything");
    let exe = unpack(&target, &archive).unwrap();
    let reply = handle(&svc, Request::Select(exe), |_| panic!("不应下载")).unwrap();
    let Reply::Selected(path, false, Some(saved)) = reply else {
        panic!("应记住自选路径")
    };
    assert_eq!(saved, path);
    assert_eq!(path, target.join("Everything.exe"));
    assert_eq!(detect(&svc), Some(path.clone()));
    assert!(checked_file(&path).is_ok());
    assert!(super::is_everything(&path));
    assert_eq!(
        sha256(&fs::read(target.join("Everything.lng")).unwrap()).unwrap(),
        "84e0ae09a9e268424ce85a85135c704c534ff60f92e150413b9df05a88979be7"
    );
    assert!(install(&target, |_| panic!("不应覆盖")).is_err());
    drop(svc);
    // SQLite 后台连接可能仍在释放文件句柄，测试目录位于 Cargo 的临时产物内。
    let _ = fs::remove_dir_all(home);
}
