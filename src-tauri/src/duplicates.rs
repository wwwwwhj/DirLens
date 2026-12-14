use crate::model::{Error, Result};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    fs::{File, OpenOptions, symlink_metadata},
    io::Read,
    os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};
use windows::Win32::{Foundation::HANDLE, Storage::FileSystem::*};

#[derive(Serialize, Debug, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    Identical,
    Different,
    HardLink,
}

#[derive(Default)]
pub struct Check {
    pub running: std::sync::Mutex<()>,
    pub cancel: AtomicBool,
}

fn open(path: &Path, size: u64) -> Result<(File, [u32; 3])> {
    // 跳过联接、符号链接和按需下载的占位文件，避免跨卷读取或触发下载。
    let excluded = FILE_ATTRIBUTE_REPARSE_POINT.0
        | FILE_ATTRIBUTE_OFFLINE.0
        | FILE_ATTRIBUTE_RECALL_ON_OPEN.0
        | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS.0;
    for parent in path.ancestors().skip(1) {
        if symlink_metadata(parent)?.file_attributes() & excluded != 0 {
            return Err(Error::new("file_link", "无法校验链接或离线目录中的文件"));
        }
    }
    let meta = symlink_metadata(path)?;
    if !meta.is_file() || meta.file_attributes() & excluded != 0 || meta.len() != size {
        return Err(Error::new(
            "file_changed",
            "文件大小已变，或文件是链接、离线占位项",
        ));
    }
    // 两个只读句柄保持到校验结束，拒绝与写入或替换并发。
    let file = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ.0)
        .custom_flags((FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_SEQUENTIAL_SCAN).0)
        .open(path)?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info) }
        .map_err(|_| Error::new("file_identity", "无法确认文件身份"))?;
    if info.dwFileAttributes & (excluded | FILE_ATTRIBUTE_DIRECTORY.0) != 0
        || info.nFileIndexHigh == 0 && info.nFileIndexLow == 0
        || file.metadata()?.len() != size
    {
        return Err(Error::new("file_changed", "文件已变化或无法确认文件身份"));
    }
    Ok((
        file,
        [
            info.dwVolumeSerialNumber,
            info.nFileIndexHigh,
            info.nFileIndexLow,
        ],
    ))
}

pub fn compare(
    paths: [&Path; 2],
    size: u64,
    cancel: &AtomicBool,
    progress: impl Fn(u32),
) -> Result<Verdict> {
    let (mut left, first) = open(paths[0], size)?;
    let (mut right, second) = open(paths[1], size)?;
    if first == second {
        return Ok(Verdict::HardLink);
    }
    let mut hashes = [Sha256::new(), Sha256::new()];
    let mut a = vec![0; 1024 * 1024];
    let mut b = vec![0; a.len()];
    let mut done = 0;
    let mut last = 0;
    while done < size {
        if cancel.load(Ordering::Relaxed) {
            return Err(Error::new("cancelled", "已停止文件校验"));
        }
        let len = (size - done).min(a.len() as u64) as usize;
        left.read_exact(&mut a[..len])?;
        right.read_exact(&mut b[..len])?;
        if a[..len] != b[..len] {
            return Ok(Verdict::Different);
        }
        hashes[0].update(&a[..len]);
        hashes[1].update(&b[..len]);
        done += len as u64;
        let percent = (u128::from(done) * 100 / u128::from(size)) as u32;
        if percent > last {
            progress(percent);
            last = percent;
        }
    }
    let [a, b] = hashes;
    Ok(if a.finalize() == b.finalize() {
        Verdict::Identical
    } else {
        Verdict::Different
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::TestDir;
    use std::fs;

    #[test]
    fn separates_links_copies_and_late_differences() {
        let dir = TestDir::new("duplicate-files");
        let a = dir.0.join("源.bin");
        let b = dir.0.join("副本.bin");
        let c = dir.0.join("链接.bin");
        let mut bytes = vec![7; 1024 * 1024 + 1];
        let size = bytes.len() as u64;
        fs::write(&a, &bytes).unwrap();
        fs::copy(&a, &b).unwrap();
        fs::hard_link(&a, &c).unwrap();
        let cancel = AtomicBool::new(false);
        let run = |path: &Path| compare([&a, path], size, &cancel, |_| {});
        assert_eq!(run(&c).unwrap(), Verdict::HardLink);
        assert_eq!(run(&b).unwrap(), Verdict::Identical);
        *bytes.last_mut().unwrap() = 8;
        fs::write(&b, &bytes).unwrap();
        assert_eq!(run(&b).unwrap(), Verdict::Different);
        cancel.store(true, Ordering::Relaxed);
        assert_eq!(run(&b).unwrap_err().code, "cancelled");
        fs::write(&b, [1]).unwrap();
        assert_eq!(run(&b).unwrap_err().code, "file_changed");
    }
}
