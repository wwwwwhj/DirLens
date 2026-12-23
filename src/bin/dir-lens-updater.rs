#![windows_subsystem = "windows"]

use dir_lens::{model::Result, update::*};
use std::{
    fs::{self, File, OpenOptions},
    io::{Cursor, Read},
    os::windows::fs::OpenOptionsExt,
    path::Path,
    process::Command,
};
use windows::Win32::{
    Foundation::{CloseHandle, ERROR_INVALID_PARAMETER, WAIT_OBJECT_0},
    Storage::FileSystem::FILE_SHARE_READ,
    System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject},
};

fn main() {
    if let Err(e) = run() {
        rfd::MessageDialog::new()
            .set_title("DirLens 目录镜 · 更新未完成")
            .set_level(rfd::MessageLevel::Error)
            .set_description(format!(
                "{}\n请关闭目录镜和 CLI 后重试。已保留用户数据。",
                e.detail
            ))
            .show();
        std::process::exit(1);
    }
}

fn wait(pid: u32) -> Result<()> {
    unsafe {
        let process = match OpenProcess(PROCESS_SYNCHRONIZE, false, pid) {
            Ok(p) => p,
            Err(e) if e.code() == ERROR_INVALID_PARAMETER.to_hresult() => return Ok(()),
            Err(e) => return Err(error(e.to_string())),
        };
        let status = WaitForSingleObject(process, 60_000);
        let _ = CloseHandle(process);
        if status != WAIT_OBJECT_0 {
            return Err(error("等待目录镜退出超时。"));
        }
    }
    Ok(())
}

fn run() -> Result<()> {
    let work = root()?;
    if work.file_name().is_none_or(|n| n != WORK) {
        return Err(error("请在目录镜的「全局设置 → 常规设置」中检查更新。"));
    }
    check_path(&work)?;
    let app = work.parent().ok_or_else(|| error("更新目录无效"))?;
    let mut args = std::env::args_os().skip(1);
    let pid = args
        .next()
        .map(|s| s.to_string_lossy().parse::<u32>())
        .transpose()
        .map_err(|_| error("进程参数无效"))?;
    let config = work.join("home.json");
    let home: Option<std::path::PathBuf> = if config.try_exists()? {
        Some(serde_json::from_slice(&read(&config, 128 << 10)?)?)
    } else {
        None
    };
    if home
        .as_ref()
        .is_some_and(|p| !p.is_absolute() || !p.is_dir())
        || args.next().is_some()
    {
        return Err(error("数据指引目录无效"));
    }
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(work.join("lock"))?;
    lock.try_lock().map_err(|_| error("更新程序正在运行。"))?;
    if work.join("finished").try_exists()? {
        return Err(error("请重新打开目录镜。"));
    }
    let mode = Distribution::detect(app)?;
    let applying = work.join("applying");
    let interrupted = applying.try_exists()?;
    if !interrupted
        && read(&app.join(UPDATER), 64 << 20)? != read(&std::env::current_exe()?, 64 << 20)?
    {
        return Err(error("更新程序版本已变化，请在当前版本重新检查更新。"));
    }
    let json = read(&work.join("update.json"), MANIFEST_LIMIT)?;
    let sig = read(&work.join("update.json.sig"), 64)?;
    let release = Release::verify(&json, &sig, mode)?;
    let package = work.join(match mode {
        Distribution::Portable => "package.zip",
        Distribution::Setup => "package.exe",
    });
    check_path(&package)?;
    // 安装包执行前保持只读共享，避免验签后被另一进程替换。
    let guard = File::options()
        .read(true)
        .share_mode(FILE_SHARE_READ.0)
        .open(&package)?;
    let bytes = read(&package, release.package.size)?;
    release.check(&bytes)?;
    if let Some(pid) = pid {
        wait(pid)?;
    }
    if !interrupted {
        let config_dir = match &home {
            Some(dir) => dir.clone(),
            None => mode.home(app)?,
        };
        if dir_lens::storage::read_pending(&config_dir).is_some() {
            return Err(error("请先完成或取消已安排的数据迁移。"));
        }
        write(&applying, release.version.as_bytes())?;
    } else if read(&applying, 128)? != release.version.as_bytes() {
        return Err(error("中断记录与更新包不一致，请从发布页手动更新。"));
    }
    let result = match mode {
        Distribution::Portable => portable(app, &work, &release.version, &bytes, interrupted),
        Distribution::Setup => install(app, &package),
    };
    drop(guard);
    if let Err(e) = result {
        if !interrupted && e.code != "rollback" {
            fs::remove_file(applying)?;
        }
        return Err(error(format!(
            "{}\n请双击 {} 重试。",
            e.detail,
            work.join("runner.exe").display()
        )));
    }
    fs::rename(applying, work.join("finished"))?;
    drop(lock);
    let mut cmd = Command::new(app.join("dir-lens.exe"));
    if let Some(path) = home {
        cmd.arg("--data-dir").arg(path);
    }
    cmd.current_dir(app)
        .spawn()
        .map_err(|e| error(format!("更新已安装，请手动启动目录镜。{e}")))?;
    Ok(())
}

fn install(app: &Path, package: &Path) -> Result<()> {
    let status = Command::new(package)
        .args([
            "/SP-",
            "/SILENT",
            "/SUPPRESSMSGBOXES",
            "/NORESTART",
            "/NOCLOSEAPPLICATIONS",
            "/NORESTARTAPPLICATIONS",
        ])
        .arg(format!("/DIR={}", app.display()))
        .current_dir(app)
        .status()?;
    if !status.success() {
        return Err(error(format!("安装程序退出，{status}。")));
    }
    Ok(())
}

fn portable(app: &Path, work: &Path, version: &str, bytes: &[u8], interrupted: bool) -> Result<()> {
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).map_err(|e| error(e.to_string()))?;
    let mut files = Vec::new();
    let mut remaining = 256u64 << 20;
    for (i, name) in FILES.lines().enumerate() {
        let dest = app.join(name);
        check_path(&dest)?;
        let member = format!("dir-lens-{version}-windows-x64/{name}");
        let entry = zip
            .by_name(&member)
            .map_err(|_| error(format!("便携包缺少 {name}")))?;
        let mut content = Vec::new();
        entry.take(remaining + 1).read_to_end(&mut content)?;
        remaining = remaining
            .checked_sub(content.len() as u64)
            .ok_or_else(|| error("便携包解压超出限制"))?;
        let new = work.join(format!("new-{i}"));
        let old = work.join(format!("old-{i}"));
        remove(&new)?;
        write(&new, &content)?;
        fs::create_dir_all(dest.parent().unwrap())?;
        if !interrupted {
            remove(&old)?;
            if dest.try_exists()? {
                let mut original = File::open(&dest)?;
                let mut backup = File::create_new(&old)?;
                std::io::copy(&mut original, &mut backup)?;
                backup.sync_all()?;
            }
        }
        files.push((dest, new, old));
    }
    for (i, (dest, new, _)) in files.iter().enumerate() {
        if let Err(e) = fs::rename(new, dest) {
            // 断电后的重试只向前完成已验签的版本，不从未写完的副本恢复。
            if !interrupted {
                for (dest, _, old) in files[..i].iter().rev() {
                    let restore = if old.exists() {
                        fs::rename(old, dest)
                    } else {
                        fs::remove_file(dest)
                    };
                    if let Err(err) = restore {
                        return Err(dir_lens::model::Error::new(
                            "rollback",
                            format!("恢复 {} 失败，{err}", dest.display()),
                        ));
                    }
                }
            }
            return Err(error(format!("无法替换 {}，{e}", dest.display())));
        }
    }
    Ok(())
}

#[test]
fn update_portable_rolls_back_locked_cli_then_finishes_interrupted_upgrade() {
    use std::io::Write;
    let app = root().unwrap().join(format!(
        "升级验收-{}-{}",
        std::process::id(),
        dir_lens::model::now()
    ));
    let work = app.join(WORK);
    fs::create_dir_all(&work).unwrap();
    assert_eq!(
        Distribution::detect(&app).unwrap().home(&app).unwrap(),
        app.join("data")
    );
    let user_files = [
        "data/storage.json",
        "data/analysis/inventory.sqlite3",
        "data/settings.json",
        "data/user-rules.json",
        "tools/Everything/Everything.exe",
        "supplemental-rules.json",
        "用户笔记.txt",
    ];
    for name in user_files {
        let dest = app.join(name);
        fs::create_dir_all(dest.parent().unwrap()).unwrap();
        fs::write(dest, b"keep").unwrap();
    }
    let snapshot = File::options()
        .read(true)
        .share_mode(FILE_SHARE_READ.0)
        .open(app.join(user_files[1]))
        .unwrap();
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for name in FILES.lines().chain(user_files).chain(["../outside"]) {
        zip.start_file(
            format!("dir-lens-9.0.0-windows-x64/{name}"),
            zip::write::SimpleFileOptions::default(),
        )
        .unwrap();
        zip.write_all(b"new").unwrap();
    }
    let zip = zip.finish().unwrap().into_inner();
    let cli = app.join("dir-lens-cli.exe");
    fs::write(&cli, b"old").unwrap();
    fs::write(app.join("README.md"), b"old").unwrap();
    let lock = File::options()
        .read(true)
        .share_mode(FILE_SHARE_READ.0)
        .open(&cli)
        .unwrap();
    let failure = portable(&app, &work, "9.0.0", &zip, false).unwrap_err();
    assert!(failure.detail.contains("dir-lens-cli.exe"), "{failure}");
    assert_eq!(fs::read(app.join("README.md")).unwrap(), b"old");
    assert!(!app.join("portable.flag").exists());
    drop(lock);
    fs::write(work.join("new-0"), b"torn write").unwrap();
    portable(&app, &work, "9.0.0", &zip, true).unwrap();
    for name in FILES.lines() {
        assert_eq!(fs::read(app.join(name)).unwrap(), b"new");
    }
    for name in user_files {
        assert_eq!(fs::read(app.join(name)).unwrap(), b"keep");
    }
    assert!(!app.join("outside").exists());
    fs::write(
        app.join("install.json"),
        include_str!("../../packaging/install.json"),
    )
    .unwrap();
    assert!(Distribution::detect(&app).is_err());
    fs::remove_file(app.join("portable.flag")).unwrap();
    assert_eq!(Distribution::detect(&app).unwrap(), Distribution::Setup);
    drop(snapshot);
    fs::remove_dir_all(app).unwrap();
}
