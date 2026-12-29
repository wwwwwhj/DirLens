use crate::model::*;
pub(crate) mod cleanup;
use serde::Serialize;
use std::{
    collections::BTreeMap,
    ffi::OsString,
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Component, Path, PathBuf},
};
use windows::{
    ApplicationModel::Package,
    Management::Deployment::PackageManager,
    Win32::{
        Foundation::{ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_NO_MORE_ITEMS, ERROR_SUCCESS},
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
    pub incomplete: bool,
    #[serde(skip)]
    pub roots: BTreeMap<String, PathBuf>,
}

pub fn encode(value: &Path) -> Vec<u8> {
    // 常见 ASCII 路径一次分配即可，非 ASCII 的实际 UTF-16 长度不超过该上限。
    let mut native = Vec::with_capacity(value.as_os_str().len() * 2);
    native.extend(value.as_os_str().encode_wide().flat_map(u16::to_le_bytes));
    native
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
        if let (Some(a), Some(b)) = (actual.as_os_str().to_str(), expected.as_os_str().to_str())
            && a.is_ascii()
            && b.is_ascii()
        {
            if !a.eq_ignore_ascii_case(b) {
                return false;
            }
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
#[serde(rename_all = "camelCase")]
pub struct ResidueHints {
    pub processes: std::collections::BTreeSet<String>,
    pub services: std::collections::BTreeSet<String>,
    pub incomplete: bool,
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ActiveProcessCheck {
    pub processes: Vec<String>,
    pub incomplete: bool,
}

fn expected_process_names(path: &Path, attribution: &Attribution) -> Vec<&'static str> {
    let lower = path.to_string_lossy().replace('/', "\\").to_lowercase();
    let mut names: Vec<&'static str> = Vec::new();
    let mut add = |list: &[&'static str]| {
        for &p in list {
            if !names.contains(&p) {
                names.push(p);
            }
        }
    };
    let cand_names: Vec<String> = attribution
        .candidates
        .iter()
        .map(|c| c.name.to_lowercase())
        .collect();
    let rule_scopes: Vec<String> = attribution
        .evidence
        .iter()
        .filter(|e| e.kind == "rule")
        .map(|e| e.scope.to_ascii_lowercase())
        .collect();
    let has_rule = |prefix: &str| {
        attribution.candidates.iter().any(|c| {
            c.id.strip_prefix("rule:")
                .is_some_and(|id| id.starts_with(prefix))
        })
    };
    let has_owner = |owner: &str| cand_names.iter().any(|n| n == owner);
    let has_scope = |needle: &str| rule_scopes.iter().any(|s| s.contains(needle));

    if has_rule("chrome-") || lower.contains("\\google\\chrome") {
        add(&["chrome"]);
    }
    if has_rule("edge-") || lower.contains("\\microsoft\\edge") {
        add(&["msedge"]);
    }
    if has_rule("brave-") || lower.contains("\\brave-browser") {
        add(&["brave"]);
    }
    if has_rule("vivaldi-") || lower.contains("\\vivaldi\\") {
        add(&["vivaldi"]);
    }
    if has_rule("firefox-") || lower.contains("\\firefox\\") {
        add(&["firefox"]);
    }
    if has_rule("opera-") || lower.contains("\\opera software\\") {
        add(&["opera"]);
    }
    if has_rule("360se-") || lower.contains("\\360se") {
        add(&["360se"]);
    }
    if has_rule("360chrome") || lower.contains("\\360chrome") {
        add(&["360chrome"]);
    }
    if has_rule("qqbrowser-") || lower.contains("\\qqbrowser") {
        add(&["qqbrowser"]);
    }
    if has_rule("quark-") || lower.contains("\\quark\\") {
        add(&["quark"]);
    }
    if has_rule("vscode-insiders") || lower.contains("\\code - insiders") {
        add(&["code - insiders"]);
    } else if has_rule("vscode-") || lower.contains("\\roaming\\code\\") {
        add(&["code"]);
    }
    if has_rule("cursor-") || lower.contains("\\cursor\\") || lower.contains("\\cursor-agent") {
        add(&["cursor", "cursor-agent"]);
    }
    if has_rule("windsurf-") || lower.contains("\\windsurf\\") {
        add(&["windsurf"]);
    }
    if has_rule("trae-") || lower.contains("\\trae\\") {
        add(&["trae"]);
    }
    if has_rule("qoder-") || lower.contains("\\qoder\\") {
        add(&["qoder", "qoder ide"]);
    }
    if has_rule("t3code-") || lower.contains("\\t3code-v2") {
        add(&["t3 code (beta)", "t3code"]);
    }
    if has_rule("zed-") || lower.contains("\\zed\\") {
        add(&["zed"]);
    }
    if has_rule("sublime-") || lower.contains("\\sublime text\\") {
        add(&["sublime_text", "plugin_host"]);
    }
    if has_rule("typescript-") || lower.contains("\\microsoft\\typescript") {
        add(&[
            "code",
            "code - insiders",
            "cursor",
            "windsurf",
            "vscodium",
            "zed",
            "trae",
            "devenv",
            "node",
        ]);
    }
    if has_rule("vscode-cpptools") || lower.contains("\\vscode-cpptools") {
        add(&["code", "code - insiders", "cpptools"]);
    }
    if has_rule("visualstudio-")
        || has_rule("nuget-")
        || has_rule("msbuild-")
        || has_owner("nuget")
        || has_owner("msbuild")
        || has_owner("visual studio")
        || has_scope("nuget")
        || has_scope("msbuild")
        || lower.contains("\\microsoft\\msbuild")
        || lower.contains("\\nuget\\")
        || lower.contains("\\.nuget\\packages")
    {
        add(&["devenv", "dotnet", "msbuild"]);
    }
    if has_rule("jetbrains-") || lower.contains("\\jetbrains\\") {
        add(&[
            "idea64",
            "pycharm64",
            "webstorm64",
            "clion64",
            "rider64",
            "goland64",
            "datagrip64",
            "phpstorm64",
            "rubymine64",
            "rustrover64",
            "dataspell64",
            "jetbrains-toolbox",
        ]);
    }
    if has_rule("android-") || lower.contains("\\androidstudio") {
        add(&["studio64"]);
    }
    if has_rule("claude-")
        || has_owner("claude code")
        || has_scope("claude")
        || lower.contains("\\.claude")
        || lower.contains("\\claude\\")
    {
        add(&["claude"]);
    }
    if has_rule("ai-codex")
        || has_rule("codex-")
        || has_owner("codex")
        || has_scope(".codex")
        || lower.contains("\\.codex")
    {
        add(&["codex"]);
    }
    if has_rule("copilot-cli")
        || has_owner("github copilot cli")
        || has_scope("copilot/pkg")
        || lower.contains("\\copilot\\pkg")
    {
        add(&["copilot"]);
    }
    if has_rule("ai-ollama")
        || has_owner("ollama")
        || has_scope("ollama")
        || lower.contains("\\.ollama")
        || lower.contains("\\ollama")
    {
        add(&["ollama", "ollama app"]);
    }
    if has_rule("docker-")
        || has_owner("docker")
        || has_scope("docker")
        || lower.contains("\\docker\\")
    {
        add(&["docker desktop", "docker", "com.docker.backend"]);
    }
    if has_rule("podman-")
        || has_owner("podman")
        || has_scope("containers")
        || lower.contains("\\share\\containers")
    {
        add(&["podman", "podman desktop"]);
    }
    if has_rule("npm-")
        || has_rule("pnpm-")
        || has_rule("yarn-")
        || has_rule("node-gyp")
        || has_rule("electron-")
        || has_owner("npm")
        || has_owner("pnpm")
        || has_owner("yarn")
        || has_scope("npm-cache")
        || has_scope("pnpm")
        || has_scope("yarn/cache")
        || lower.contains("\\npm-cache")
        || lower.contains("\\pnpm\\")
        || lower.contains("\\yarn\\")
        || lower.contains("\\node-gyp")
        || lower.contains("\\electron\\")
    {
        add(&["node", "npm", "pnpm", "yarn"]);
    }
    if has_rule("bun-") || has_owner("bun") || has_scope(".bun") || lower.contains("\\.bun") {
        add(&["bun", "bunx"]);
    }
    if has_rule("pip-")
        || has_rule("uv-")
        || has_rule("poetry-")
        || has_rule("conda-")
        || has_rule("pyenv-")
        || has_rule("pytest-")
        || has_owner("pip")
        || has_owner("uv")
        || has_owner("poetry")
        || has_owner("conda")
        || has_owner("pyenv")
        || has_owner("pytest")
        || has_scope("pip/cache")
        || has_scope("uv/cache")
        || has_scope("pypoetry")
        || has_scope("conda")
        || has_scope(".pyenv")
        || has_scope(".pytest_cache")
        || lower.contains("\\pip\\")
        || lower.contains("\\uv\\")
        || lower.contains("\\pypoetry\\")
        || lower.contains("\\conda\\")
        || lower.contains("\\.conda")
        || lower.contains("\\.pyenv")
        || lower.contains("\\.pytest_cache")
    {
        add(&["python", "pythonw", "uv", "poetry", "conda", "pytest"]);
    }
    if has_rule("go-")
        || has_owner("go")
        || has_scope("go-build")
        || has_scope("go/pkg/mod")
        || lower.contains("\\go-build")
        || lower.contains("\\go\\pkg\\mod")
    {
        add(&["go"]);
    }
    if has_rule("cargo-")
        || has_rule("rustup-")
        || has_owner("cargo")
        || has_owner("rustup")
        || has_scope(".cargo")
        || has_scope(".rustup")
        || lower.contains("\\.cargo")
        || lower.contains("\\.rustup")
    {
        add(&["cargo", "rustc", "rustup", "rust-analyzer"]);
    }
    if has_rule("gradle-")
        || has_owner("gradle")
        || has_scope(".gradle")
        || lower.contains("\\.gradle")
    {
        add(&["gradle", "java", "javaw"]);
    }
    if has_rule("office-")
        || has_rule("outlook-")
        || has_owner("microsoft office")
        || has_scope("microsoft/office/")
        || has_scope("microsoft/outlook/")
        || lower.contains("\\microsoft\\office\\")
        || lower.contains("\\microsoft\\outlook\\")
    {
        add(&["winword", "excel", "powerpnt", "outlook"]);
    }
    if has_rule("onedrive-") || lower.contains("\\onedrive") {
        add(&["onedrive"]);
    }
    if has_rule("google-drivefs") || lower.contains("\\drivefs") {
        add(&["googledrivefs"]);
    }
    if has_rule("adobe-") || lower.contains("\\adobe\\") {
        add(&[
            "adobe premiere pro",
            "afterfx",
            "adobe media encoder",
            "adobe audition",
            "audition",
            "photoshop",
        ]);
    }
    if has_rule("wechat-") || lower.contains("xwechat") || lower.contains("wechat files") {
        add(&["wechat", "weixin"]);
    }
    if has_rule("wxwork-") || lower.contains("\\wxwork") {
        add(&["wxwork"]);
    }
    if has_rule("qq-") || lower.contains("\\tencent files") || lower.contains("\\qq\\") {
        add(&["qq"]);
    }
    if has_rule("wps-") || lower.contains("\\kingsoft\\") {
        add(&["wps", "et", "wpp", "wpscloudsvr"]);
    }
    if has_rule("discord-ptb") || lower.contains("\\discordptb") {
        add(&["discordptb"]);
    } else if has_rule("discord-canary") || lower.contains("\\discordcanary") {
        add(&["discordcanary"]);
    } else if has_rule("discord-") || lower.contains("\\discord\\") {
        add(&["discord"]);
    }
    if has_rule("vesktop-") || lower.contains("\\vesktop") {
        add(&["vesktop"]);
    }
    if has_rule("slack-") || lower.contains("\\slack\\") {
        add(&["slack"]);
    }
    if has_rule("teams-") || lower.contains("msteams") {
        add(&["teams", "ms-teams"]);
    }
    if has_rule("lark-")
        || has_scope("larkshell")
        || has_scope("larkinternational")
        || lower.contains("\\larkshell")
        || lower.contains("\\larkinternational")
    {
        add(&["feishu", "lark"]);
    }
    if has_rule("steam-") || lower.contains("\\steam") {
        add(&["steam", "steamwebhelper"]);
    }
    if has_rule("epic-") || lower.contains("\\epicgameslauncher") {
        add(&["epicgameslauncher"]);
    }
    if has_rule("ea-") || lower.contains("\\ea desktop") || lower.contains("\\origin\\") {
        add(&["eadesktop", "eabackgroundservice", "origin"]);
    }
    if has_rule("gog-") || lower.contains("\\gog.com\\galaxy") {
        add(&["galaxyclient"]);
    }
    if has_rule("ubisoft-") || lower.contains("\\ubisoft game launcher") {
        add(&["upc", "ubisoftconnect"]);
    }
    if has_rule("battlenet-") || has_rule("battle-") || lower.contains("\\battle.net") {
        add(&["battle.net"]);
    }
    if has_rule("jianying-") || lower.contains("\\jianyingpro") {
        add(&["jianyingpro"]);
    }
    if has_rule("capcut-") || lower.contains("\\capcut") {
        add(&["capcut"]);
    }
    if has_rule("kiro-") || lower.contains("\\roaming\\kiro") {
        add(&["kiro"]);
    }
    if has_rule("codebuddy-") || lower.contains("\\roaming\\codebuddy") {
        add(&["codebuddy"]);
    }
    if has_rule("notion-") || lower.contains("\\roaming\\notion") {
        add(&["notion"]);
    }
    if has_rule("obsidian-") || lower.contains("\\roaming\\obsidian") {
        add(&["obsidian"]);
    }
    if has_rule("nvidia-app-") || lower.contains("\\nvidia app\\") {
        add(&["nvidia app"]);
    }
    if has_rule("wemeet-") || lower.contains("\\tencent\\wemeet") {
        add(&["wemeetapp", "wemeet"]);
    }
    if has_rule("baidunetdisk-")
        || has_rule("baidu-")
        || lower.contains("\\baiduyunguanjia")
        || lower.contains("\\baidunetdisk")
    {
        add(&["baidunetdisk", "baiduyunguanjia"]);
    }
    if has_rule("squirrel-") || has_scope("squirreltemp") || lower.contains("\\squirreltemp") {
        add(&["update", "squirrel"]);
    }
    if has_rule("obs-") || has_owner("obs studio") || lower.contains("\\obs-studio") {
        add(&["obs64", "obs32"]);
    }

    names
}

/// Returns only the currently running process names that match this entry's expected software owners.
pub fn running_processes_for_entry(path: &Path, attribution: &Attribution) -> ActiveProcessCheck {
    use windows::Win32::{Foundation::CloseHandle, System::Diagnostics::ToolHelp::*};
    let expected = expected_process_names(path, attribution);
    if expected.is_empty() {
        return ActiveProcessCheck::default();
    }
    let mut found = std::collections::BTreeSet::new();
    let mut incomplete = false;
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
            let name = String::from_utf16_lossy(&entry.szExeFile[..end]);
            let lower = name.to_lowercase();
            let stem = lower.strip_suffix(".exe").unwrap_or(&lower);
            if expected.contains(&stem) {
                found.insert(name);
            }
            next = unsafe { Process32NextW(handle, &mut entry) };
        }
        if let Err(error) = next {
            incomplete = error.code() != ERROR_NO_MORE_ITEMS.to_hresult();
        }
        unsafe {
            let _ = CloseHandle(handle);
        }
    } else {
        incomplete = true;
    }
    ActiveProcessCheck {
        processes: found.into_iter().collect(),
        incomplete,
    }
}

fn process_alias(stem: &str) -> Option<&'static str> {
    match stem {
        "chrome" => Some("app:google.chrome"),
        "msedge" => Some("app:microsoft.edge"),
        "code" => Some("app:microsoft.vscode"),
        "idea64" => Some("app:jetbrains.idea"),
        "pycharm64" => Some("app:jetbrains.pycharm"),
        "webstorm64" => Some("app:jetbrains.webstorm"),
        "clion64" => Some("app:jetbrains.clion"),
        "rider64" => Some("app:jetbrains.rider"),
        "goland64" => Some("app:jetbrains.goland"),
        "datagrip64" => Some("app:jetbrains.datagrip"),
        "phpstorm64" => Some("app:jetbrains.phpstorm"),
        "rubymine64" => Some("app:jetbrains.rubymine"),
        "rustrover64" => Some("app:jetbrains.rustrover"),
        "studio64" => Some("app:google.androidstudio"),
        "resolve" => Some("app:blackmagic.resolve"),
        "wechat" | "weixin" => Some("app:tencent.wechat"),
        "wxwork" => Some("app:tencent.wecom"),
        "wps" => Some("app:kingsoft.wps"),
        _ => None,
    }
}

// 只返回已有软件分组的匹配标识，不保存进程列表、命令行或服务配置。
pub fn residue_hints(ids: &std::collections::HashSet<String>) -> ResidueHints {
    residue_hints_with_names(ids, &BTreeMap::new())
}

pub(crate) fn residue_hints_with_names(
    ids: &std::collections::HashSet<String>,
    executables: &BTreeMap<&str, Vec<String>>,
) -> ResidueHints {
    use windows::Win32::{Foundation::CloseHandle, System::Diagnostics::ToolHelp::*};
    let mut hints = ResidueHints::default();
    let matching = |name: &str| {
        if let Some(alias) = process_alias(name)
            && ids.contains(alias)
        {
            return Some(alias.to_owned());
        }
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
            if let Some(products) = executables.get(name.as_str()) {
                hints.processes.extend(products.iter().cloned());
            }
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

fn package_records(packages: &[Package], roots: &BTreeMap<String, PathBuf>) -> Vec<SoftwareRecord> {
    let mut records = Vec::with_capacity(packages.len());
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
        // 优先读取登记的路径字符串。仅在旧系统缺少 IPackage8 时使用原有包登记接口。
        let path = pkg
            .InstalledPath()
            .or_else(|error| {
                if error.code() == windows::Win32::Foundation::E_NOINTERFACE {
                    pkg.InstalledLocation()?.Path()
                } else {
                    Err(error)
                }
            })
            .ok()
            .and_then(|p| install_location(PathBuf::from(OsString::from_wide(&p)), roots));
        records.push(SoftwareRecord {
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
    records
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
        ("Contacts", FOLDERID_Contacts),
        ("Favorites", FOLDERID_Favorites),
        ("Links", FOLDERID_Links),
        ("SavedGames", FOLDERID_SavedGames),
        ("SavedSearches", FOLDERID_SavedSearches),
        ("UserProgramFiles", FOLDERID_UserProgramFiles),
        ("NetHood", FOLDERID_NetHood),
        ("PrintHood", FOLDERID_PrintHood),
        ("Recent", FOLDERID_Recent),
        ("SendTo", FOLDERID_SendTo),
        ("StartMenu", FOLDERID_StartMenu),
        ("Templates", FOLDERID_Templates),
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
                let mut buf = [0u16; 257];
                let mut len = buf.len() as u32;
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
                if code == ERROR_MORE_DATA {
                    catalog.incomplete = true;
                    catalog
                        .limitations
                        .push(format!("{user} {label} 位子键名称过长已跳过"));
                    continue;
                }
                if code != ERROR_SUCCESS {
                    catalog.incomplete = true;
                    catalog
                        .limitations
                        .push(format!("{user} {label} 位枚举中断 ({})", code.0));
                    break;
                }
                let record = match Key::open(key.0, PCWSTR(buf.as_ptr()), view) {
                    Ok(record) => record,
                    Err(code) => {
                        if code != ERROR_FILE_NOT_FOUND.0 {
                            catalog.incomplete = true;
                            catalog
                                .limitations
                                .push(format!("{user} {label} 位子键读取受限 ({code})"));
                        }
                        continue;
                    }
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
                        .map(|p| path_key(p))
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
                let packages: Vec<_> = packages.into_iter().collect();
                let roots = &catalog.roots;
                // 读取本地化显示名可能阻塞。最多四组，按原枚举顺序合并，失败的组在当前 MTA 重试。
                std::thread::scope(|scope| {
                    let groups = packages.chunks(packages.len().div_ceil(4).max(1));
                    let workers = groups
                        .map(|group| {
                            let worker =
                                std::thread::Builder::new().spawn_scoped(scope, move || {
                                    unsafe {
                                        CoInitializeEx(None, COINIT_MULTITHREADED).ok().ok()?
                                    };
                                    let records = package_records(group, roots);
                                    unsafe { CoUninitialize() };
                                    Some(records)
                                });
                            (group, worker)
                        })
                        .collect::<Vec<_>>();
                    for (group, worker) in workers {
                        let records = worker
                            .ok()
                            .and_then(|w| w.join().ok())
                            .flatten()
                            .unwrap_or_else(|| package_records(group, roots));
                        catalog.records.extend(records);
                    }
                });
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

    #[test]
    fn expected_process_names_match_via_real_rules() {
        let mut catalog = Catalog::default();
        catalog.roots.insert(
            "LocalAppData".into(),
            PathBuf::from(r"C:\Users\Demo\AppData\Local"),
        );
        catalog.roots.insert(
            "RoamingAppData".into(),
            PathBuf::from(r"C:\Users\Demo\AppData\Roaming"),
        );
        catalog
            .roots
            .insert("UserProfile".into(), PathBuf::from(r"C:\Users\Demo"));
        let rules = crate::rules::Rules::load(&catalog).unwrap();

        let cpptools_path = Path::new(r"C:\Users\Demo\AppData\Local\Microsoft\vscode-cpptools");
        let cpptools_procs =
            expected_process_names(cpptools_path, &rules.explain(cpptools_path, None));
        assert!(cpptools_procs.contains(&"cpptools"));

        let pnpm_path = Path::new(r"C:\Users\Demo\AppData\Local\pnpm\store");
        let pnpm_procs = expected_process_names(pnpm_path, &rules.explain(pnpm_path, None));
        assert!(pnpm_procs.contains(&"pnpm"));

        let uv_path = Path::new(r"C:\Users\Demo\AppData\Local\uv\cache");
        let uv_procs = expected_process_names(uv_path, &rules.explain(uv_path, None));
        assert!(uv_procs.contains(&"uv"));

        let discord_ptb = Path::new(r"C:\Users\Demo\AppData\Roaming\discordptb\Cache");
        let discord_procs = expected_process_names(discord_ptb, &rules.explain(discord_ptb, None));
        assert!(discord_procs.contains(&"discordptb"));

        let claude_ver = Path::new(r"C:\Users\Demo\.local\share\claude\versions");
        let claude_procs = expected_process_names(claude_ver, &rules.explain(claude_ver, None));
        assert!(claude_procs.contains(&"claude"));

        let ollama_path = Path::new(r"C:\Users\Demo\.ollama\models");
        let ollama_procs = expected_process_names(ollama_path, &rules.explain(ollama_path, None));
        assert!(ollama_procs.contains(&"ollama"));

        let go_path = Path::new(r"C:\Users\Demo\AppData\Local\go-build");
        assert!(expected_process_names(go_path, &rules.explain(go_path, None)).contains(&"go"));

        let cargo_path = Path::new(r"C:\Users\Demo\.cargo\registry");
        assert!(
            expected_process_names(cargo_path, &rules.explain(cargo_path, None)).contains(&"cargo")
        );

        let gradle_path = Path::new(r"C:\Users\Demo\.gradle\caches");
        assert!(
            expected_process_names(gradle_path, &rules.explain(gradle_path, None))
                .contains(&"gradle")
        );

        let office_path = Path::new(r"C:\Users\Demo\AppData\Local\Microsoft\Office\16.0\Wef");
        assert!(
            expected_process_names(office_path, &rules.explain(office_path, None))
                .contains(&"winword")
        );
    }
}
