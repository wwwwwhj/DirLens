use crate::{
    model::{Error, Result},
    settings, storage,
};
use ring::signature::{ED25519, UnparsedPublicKey};
use semver::Version;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const RELEASES: &str = "https://github.com/wwwwwhj/DirLens/releases";
pub const WORK: &str = ".dirlens-update";
pub const UPDATER: &str = "dir-lens-updater.exe";
pub const MANIFEST_LIMIT: usize = 64 * 1024;
const SETUP_MARKER: &str = include_str!("../packaging/install.json");

pub fn error(detail: impl Into<String>) -> Error {
    Error::new("update", detail)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Distribution {
    Portable,
    Setup,
}

impl Distribution {
    pub fn detect(root: &Path) -> io::Result<Self> {
        let install = root.join("install.json");
        if !install.try_exists()? {
            // 首次引入发行标记之前的版本全部是便携版。
            return Ok(Self::Portable);
        }
        if root.join("portable.flag").try_exists()?
            || fs::metadata(&install)?.len() > 128
            || fs::read_to_string(install)?.trim() != SETUP_MARKER.trim()
        {
            return Err(io::Error::other(
                "发行标记无效或冲突，请检查 install.json 和 portable.flag。",
            ));
        }
        Ok(Self::Setup)
    }

    pub fn home(self, root: &Path) -> io::Result<PathBuf> {
        match self {
            Self::Portable => Ok(root.join("data")),
            Self::Setup => std::env::var_os("LOCALAPPDATA")
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .map(|p| p.join("DirLens"))
                .ok_or_else(|| io::Error::other("无法定位当前用户的本地数据目录")),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Portable => "便携版",
            Self::Setup => "安装版",
        }
    }
}

pub fn root() -> io::Result<PathBuf> {
    Ok(std::env::current_exe()?
        .parent()
        .ok_or_else(|| io::Error::other("程序目录无效"))?
        .to_owned())
}

#[derive(Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    pub automatic: bool,
    pub preview: bool,
    pub skipped: Option<String>,
    pub checked: u64,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            automatic: true,
            preview: VERSION.contains("-preview."),
            skipped: None,
            checked: 0,
        }
    }
}

impl Preferences {
    // 旧版严格校验 settings.json，更新偏好单独存放在数据指引目录。
    pub fn load(home: &Path) -> Result<Self> {
        Ok(settings::read_json(&home.join("updates.json"))?.unwrap_or_default())
    }
    pub fn save(&self, home: &Path) -> Result<()> {
        settings::write_json(&home.join("updates.json"), self)
    }
}

pub fn version(s: &str) -> Option<Version> {
    let v = Version::parse(s).ok()?;
    if !v.build.is_empty()
        || (!v.pre.is_empty() && v.pre.strip_prefix("preview.")?.parse::<u32>().ok()? == 0)
    {
        return None;
    }
    Some(v)
}

#[derive(Deserialize)]
struct Manifest {
    version: String,
    channel: String,
    notes: String,
    packages: Platforms,
}

#[derive(Deserialize)]
struct Platforms {
    #[serde(rename = "windows-x64")]
    windows: Packages,
}

#[derive(Deserialize)]
struct Packages {
    portable: Package,
    setup: Package,
}

#[derive(Deserialize, Debug)]
pub struct Package {
    pub file: String,
    pub size: usize,
    pub sha256: String,
}

#[derive(Debug)]
pub struct Release {
    pub version: String,
    pub notes: String,
    pub package: Package,
}

impl Release {
    pub fn verify(json: &[u8], sig: &[u8], mode: Distribution) -> Result<Self> {
        let key = include_str!("../packaging/update-public.hex").trim();
        let mut raw = [0; 32];
        if key.len() != 64 || !key.is_ascii() {
            return Err(error("更新公钥无效"));
        }
        for (i, byte) in raw.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&key[i * 2..i * 2 + 2], 16)
                .map_err(|_| error("更新公钥无效"))?;
        }
        UnparsedPublicKey::new(&ED25519, raw)
            .verify(json, sig)
            .map_err(|_| error("更新清单签名无效，已停止更新。"))?;
        Self::parse(json, mode)
    }

    fn parse(json: &[u8], mode: Distribution) -> Result<Self> {
        let m: Manifest = serde_json::from_slice(json)?;
        let v = version(&m.version).ok_or_else(|| error("更新版本号无效"))?;
        let (package, suffix) = match mode {
            Distribution::Portable => (m.packages.windows.portable, ".zip"),
            Distribution::Setup => (m.packages.windows.setup, "-setup.exe"),
        };
        if v <= Version::parse(VERSION).unwrap()
            || m.channel
                != if v.pre.is_empty() {
                    "stable"
                } else {
                    "preview"
                }
            || package.file != format!("dir-lens-{v}-windows-x64{suffix}")
            || !(1..=128 << 20).contains(&package.size)
            || package.sha256.len() != 64
            || !package.sha256.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(error("更新清单与版本、平台或发行方式不匹配。"));
        }
        Ok(Self {
            version: m.version,
            notes: m.notes,
            package,
        })
    }

    pub fn check(&self, bytes: &[u8]) -> Result<()> {
        if bytes.len() != self.package.size
            || !sha256(bytes).eq_ignore_ascii_case(&self.package.sha256)
        {
            return Err(error("更新包大小或 SHA-256 不匹配，已停止更新。"));
        }
        Ok(())
    }
}

pub fn sha256(bytes: &[u8]) -> String {
    ring::digest::digest(&ring::digest::SHA256, bytes)
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

pub fn read(path: &Path, max: usize) -> Result<Vec<u8>> {
    let mut data = Vec::new();
    fs::File::open(path)?
        .take(max as u64 + 1)
        .read_to_end(&mut data)?;
    if data.len() > max {
        return Err(error("更新文件超出大小限制"));
    }
    Ok(data)
}

pub fn write(path: &Path, data: &[u8]) -> Result<()> {
    let mut f = fs::File::create_new(path)?;
    f.write_all(data)?;
    f.sync_all()?;
    Ok(())
}

pub fn check_path(path: &Path) -> Result<()> {
    if !storage::local_folder(path) || storage::has_reparse_ancestor(path) {
        return Err(error(
            "更新路径包含链接或不在本机磁盘，请从发布页手动更新。",
        ));
    }
    Ok(())
}

// 只管理本次发行清单中的文件。最后替换主程序，避免新程序提前打开旧数据库。
pub const FILES: &str = include_str!("../packaging/portable-files.txt");

pub fn ensure_idle() -> Result<()> {
    if root()?.join(WORK).join("applying").try_exists()? {
        return Err(error(
            r"上次更新未完成，请关闭目录镜和 CLI，双击 .dirlens-update\runner.exe 继续更新。",
        ));
    }
    Ok(())
}

// 仅清理已完成的工作区和自己的文件，不能递归删除用户目录。
pub fn cleanup(work: &Path) -> Result<()> {
    check_path(work)?;
    if work.join("applying").try_exists()?
        || !work.join("finished").is_file()
        || read(&work.join("finished"), 128)? != VERSION.as_bytes()
    {
        return Err(error(
            r"存在未完成的更新，请双击 .dirlens-update\runner.exe 重试。",
        ));
    }
    for i in 0..FILES.lines().count() {
        for kind in ["new", "old"] {
            remove(&work.join(format!("{kind}-{i}")))?;
        }
    }
    for name in [
        "runner.exe",
        "package.exe",
        "package.zip",
        "update.json",
        "update.json.sig",
        "home.json",
        "lock",
        "finished",
    ] {
        remove(&work.join(name))?;
    }
    fs::remove_dir(work)?;
    Ok(())
}

pub fn remove(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        r => Ok(r?),
    }
}

#[test]
fn update_manifest_binds_channel_version_and_package() {
    let package = |suffix: &str| serde_json::json!({"file":format!("dir-lens-99.1.0-windows-x64{suffix}"),"size":3,"sha256":sha256(b"zip")});
    let mut manifest = serde_json::json!({"version":"99.1.0","channel":"stable","notes":"说明","packages":{"windows-x64":{"portable":package(".zip"),"setup":package("-setup.exe")}}});
    let bytes = serde_json::to_vec(&manifest).unwrap();
    assert!(Release::verify(&bytes, &[0; 64], Distribution::Portable).is_err());
    let portable = Release::parse(&bytes, Distribution::Portable).unwrap();
    assert!(portable.check(b"zip").is_ok());
    assert!(portable.check(b"bad").is_err());
    let setup = Release::parse(&bytes, Distribution::Setup).unwrap();
    assert!(setup.package.file.ends_with("-setup.exe"));
    manifest["packages"]["windows-x64"]["setup"]["file"] = "../package.exe".into();
    assert!(Release::parse(&serde_json::to_vec(&manifest).unwrap(), Distribution::Setup).is_err());
    manifest["version"] = VERSION.into();
    assert!(
        Release::parse(
            &serde_json::to_vec(&manifest).unwrap(),
            Distribution::Portable
        )
        .is_err()
    );
}
