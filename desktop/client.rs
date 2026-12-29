mod portable;
mod ui;

use dir_lens::{
    model::{Error, Result},
    service::Service,
    storage,
};
use std::{
    ffi::OsString,
    fs,
    os::windows::{ffi::OsStringExt, fs::OpenOptionsExt},
    path::{Path, PathBuf},
    process::Command,
    time::Instant,
};
use windows::{
    Win32::{
        Foundation::{CloseHandle, HWND},
        Security::WinTrust::*,
        Storage::FileSystem::{
            FILE_SHARE_READ, GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW,
        },
        System::Threading::{
            OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
        },
        UI::WindowsAndMessaging::{FindWindowW, GetWindowThreadProcessId},
    },
    core::{HSTRING, PCWSTR, PWSTR, w},
};

#[derive(Default)]
pub struct Client {
    pub path: Option<PathBuf>,
    dialog: Option<Install>,
    poll_at: Option<Instant>,
    pub(super) starting_until: Option<Instant>,
}

struct Install {
    target: PathBuf,
    start: bool,
    progress: Option<u8>,
    error: Option<String>,
}

pub(super) fn default_dir() -> std::io::Result<PathBuf> {
    Ok(std::env::current_exe()?
        .with_file_name("tools")
        .join("Everything"))
}

fn local(path: &Path) -> bool {
    path.is_absolute() && storage::local_folder(path) && !storage::has_reparse_ancestor(path)
}

fn candidate(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|n| n.eq_ignore_ascii_case("Everything.exe"))
        && local(path)
        && path.is_file()
}

fn running() -> Option<PathBuf> {
    unsafe {
        let window = FindWindowW(w!("EVERYTHING_TASKBAR_NOTIFICATION"), PCWSTR::null()).ok()?;
        let mut pid = 0;
        GetWindowThreadProcessId(window, Some(&mut pid));
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buffer = vec![0; 32768];
        let mut len = buffer.len() as u32;
        let result = QueryFullProcessImageNameW(
            process,
            Default::default(),
            PWSTR(buffer.as_mut_ptr()),
            &mut len,
        );
        let _ = CloseHandle(process);
        result.ok()?;
        Some(OsString::from_wide(&buffer[..len as usize]).into())
    }
}

pub fn detect(svc: &Service) -> Option<PathBuf> {
    let saved = svc
        .preferences
        .settings()
        .ok()
        .and_then(|p| p.everything_path);
    saved
        .filter(|p| candidate(p))
        .or_else(|| running().filter(|p| candidate(p)))
        .or_else(|| {
            let default = default_dir().ok()?.join("Everything.exe");
            candidate(&default).then_some(default)
        })
        .or_else(|| {
            ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"]
                .into_iter()
                .filter_map(std::env::var_os)
                .map(|dir| PathBuf::from(dir).join("Everything").join("Everything.exe"))
                .find(|p| candidate(p))
        })
        .or_else(|| {
            svc.catalog()
                .ok()?
                .records
                .iter()
                .filter(|r| r.name.eq_ignore_ascii_case("Everything"))
                .filter_map(|r| r.location.as_ref())
                .map(|dir| dir.join("Everything.exe"))
                .find(|p| candidate(p))
        })
}

fn trusted_signature(path: &Path) -> bool {
    let name = HSTRING::from(path);
    let mut file = WINTRUST_FILE_INFO {
        cbStruct: size_of::<WINTRUST_FILE_INFO>() as u32,
        pcwszFilePath: PCWSTR(name.as_ptr()),
        ..Default::default()
    };
    let mut data = WINTRUST_DATA {
        cbStruct: size_of::<WINTRUST_DATA>() as u32,
        dwUIChoice: WTD_UI_NONE,
        dwUnionChoice: WTD_CHOICE_FILE,
        Anonymous: WINTRUST_DATA_0 { pFile: &mut file },
        dwProvFlags: WTD_CACHE_ONLY_URL_RETRIEVAL,
        ..Default::default()
    };
    let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
    unsafe { WinVerifyTrust(HWND::default(), &mut action, (&raw mut data).cast()) == 0 }
}

// 有效的 Windows 签名并不能证明改名后的其他程序就是 Everything。
fn is_everything(path: &Path) -> bool {
    let path = HSTRING::from(path);
    unsafe {
        let len = GetFileVersionInfoSizeW(&path, None);
        if !(1..=1024 * 1024).contains(&len) {
            return false;
        }
        let mut info = vec![0u8; len as usize];
        if GetFileVersionInfoW(&path, None, len, info.as_mut_ptr().cast()).is_err() {
            return false;
        }
        let mut text = std::ptr::null_mut();
        let mut count = 0;
        VerQueryValueW(
            info.as_ptr().cast(),
            w!("\\StringFileInfo\\040904b0\\ProductName"),
            &mut text,
            &mut count,
        )
        .as_bool()
            && count == 11
            && !text.is_null()
            && std::slice::from_raw_parts(text.cast::<u16>(), 10) == w!("Everything").as_wide()
    }
}

fn checked_file(path: &Path) -> Result<fs::File> {
    if !candidate(path) {
        return Err(Error::new(
            "client",
            "请选择本机磁盘上的 Everything.exe 原文件。",
        ));
    }
    // 从校验到进程创建期间禁止替换文件。便携版也可通过固定摘要离线核验。
    let file = fs::File::options()
        .read(true)
        .share_mode(FILE_SHARE_READ.0)
        .open(path)?;
    let pinned = file.metadata()?.len() == 2_272_424
        && dir_lens::update::sha256(&fs::read(path)?) == portable::EXE_SHA256;
    if !(pinned || trusted_signature(path) && is_everything(path)) {
        return Err(Error::new(
            "client",
            "无法验证程序签名或产品信息，请选择官方 Everything.exe 或安装便携版。",
        ));
    }
    Ok(file)
}

pub enum Request {
    Select(PathBuf),
    Install { target: PathBuf, start: bool },
    Open(PathBuf),
}
pub enum Reply {
    Selected(PathBuf, bool, Option<PathBuf>),
    Opened,
}

pub fn handle(svc: &Service, request: Request, progress: impl Fn(u8)) -> Result<Reply> {
    let (path, start) = match request {
        Request::Select(path) => {
            checked_file(&path)?;
            (path, false)
        }
        Request::Install { target, start } => (portable::install(&target, progress)?, start),
        Request::Open(path) => {
            let _file = checked_file(&path)?;
            Command::new(&path)
                .current_dir(path.parent().unwrap())
                .spawn()
                .map_err(|e| {
                    Error::new("client", format!("无法启动 Everything，请手动打开。{e}"))
                })?;
            return Ok(Reply::Opened);
        }
    };
    let mut prefs = svc.preferences.settings()?;
    // 默认安装随便携目录移动，不保存指向旧副本的绝对路径。
    prefs.everything_path = (path != default_dir()?.join("Everything.exe")).then(|| path.clone());
    let saved = svc.preferences.save_settings(prefs)?;
    Ok(Reply::Selected(path, start, saved.everything_path))
}
