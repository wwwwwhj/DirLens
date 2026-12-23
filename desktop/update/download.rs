use crate::http::{self, Proxy, Response};
use dir_lens::{
    model::{Error, Result},
    update::{Release, check_path, error},
};
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::{Path, PathBuf},
};
use windows::Win32::{Foundation::HANDLE, Storage::FileSystem::*};

pub fn partial(home: &Path, release: &Release) -> PathBuf {
    // 清单签名已验证。即使同版本重新打包，也不能混用不同内容的断点。
    home.join(format!(".dirlens-{}.part", release.package.sha256))
}

fn open_cache(path: &Path) -> Result<File> {
    check_path(path)?;
    let file = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .share_mode(0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(path)?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info) }
        .map_err(|e| error(format!("无法检查下载缓存，{e}")))?;
    // 续传会原地写入，不能通过硬链接改写用户的其他文件。
    if info.nNumberOfLinks != 1 || info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
        return Err(error("更新缓存包含链接，已停止下载。"));
    }
    Ok(file)
}

pub fn package(
    home: &Path,
    release: &Release,
    url: &str,
    proxy: Proxy,
    progress: impl Fn(u8),
    waiting: impl Fn(u64),
) -> Result<Vec<u8>> {
    let mut file = open_cache(&partial(home, release))?;
    let size = release.package.size;
    let mut restarted = false;
    http::retry(
        || {
            let mut start = file.seek(SeekFrom::End(0))? as usize;
            if start > size {
                file.set_len(0)?;
                file.rewind()?;
                start = 0;
            }
            progress((start * 100 / size) as u8);
            if start < size {
                // 每次从发布页重新获取跳转地址，避免复用过期的 CDN 链接。
                let response = Response::open(url, proxy, start)?;
                if start > 0 && !response.matches_range(start, size) {
                    file.set_len(0)?;
                    file.rewind()?;
                    progress(0);
                    // 200 表示服务器忽略了 Range，可以直接复用这次完整响应。
                    if response.status != 200 {
                        return Err(Error::new(
                            "transient",
                            "服务器返回的续传范围不匹配，请重新下载。",
                        ));
                    }
                    start = 0;
                }
                if response.copy(&mut file, start, size, &progress)? != size {
                    return Err(Error::new("transient", "更新包下载中断，请继续下载。"));
                }
            }
            file.rewind()?;
            let mut bytes = Vec::with_capacity(size);
            file.read_to_end(&mut bytes)?;
            if let Err(e) = release.check(&bytes) {
                file.set_len(0)?;
                // 已有断点可能在上次异常退出时损坏，仅允许一次从头恢复。
                if start > 0 && !restarted {
                    restarted = true;
                    return Err(Error::new("transient", "断点校验失败，请重新下载。"));
                }
                return Err(e);
            }
            Ok(bytes)
        },
        waiting,
    )
}
