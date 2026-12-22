// 只在明确的产品别名之间合并。保留 +、# 等符号，避免把 C、C++ 和 C# 归为同一产品。
const PRODUCTS: &[(&str, &str, &[&str])] = &[
    (
        "microsoft.vscode",
        "Visual Studio Code",
        &[
            "vscode",
            "microsoft visual studio code",
            "microsoft visual studio code (user)",
        ],
    ),
    ("microsoft.windows", "Windows", &["microsoft windows"]),
    ("microsoft.edge", "Microsoft Edge", &["microsoftedge"]),
    ("google.chrome", "Google Chrome", &["googlechrome"]),
    (
        "tencent.wechat",
        "微信",
        &[
            "wechat",
            "weixin",
            "tencent wechat",
            "tencent weixin",
            "tencent xwechat",
        ],
    ),
    (
        "tencent.wecom",
        "企业微信",
        &["wxwork", "wecom", "tencent wxwork"],
    ),
    (
        "kingsoft.wps",
        "WPS Office",
        &[
            "wps",
            "kingsoft wps office",
            "kingsoft wps",
            "kingsoft office6",
        ],
    ),
    (
        "blackmagic.resolve",
        "DaVinci Resolve",
        &["blackmagic design davinci resolve"],
    ),
    ("jetbrains.toolbox", "JetBrains Toolbox", &[]),
    (
        "nvidia.app",
        "NVIDIA App",
        &["nvidia corporation nvidia app"],
    ),
    (
        "nvidia.geforce-experience",
        "NVIDIA GeForce Experience",
        &["nvidia corporation nvidia geforce experience"],
    ),
    ("openai.codex", "Codex", &["openai codex"]),
    (
        "docker.desktop",
        "Docker Desktop",
        &["docker desktop for windows"],
    ),
    ("apache.maven", "Apache Maven", &["maven"]),
    (
        "google.androidstudio",
        "Android Studio",
        &["google android studio"],
    ),
    (
        "anthropic.claude",
        "Claude Code",
        &["claude", "claude code", "anthropic claude"],
    ),
    ("bytedance.trae", "Trae", &["trae", "trae ide"]),
    ("alibaba.qoder", "Qoder", &["qoder", "qoder ide"]),
    ("zed.editor", "Zed", &["zed", "zed editor"]),
    (
        "discord.app",
        "Discord",
        &[
            "discord",
            "discord ptb",
            "discord canary",
            "discordptb",
            "discordcanary",
        ],
    ),
    (
        "microsoft.teams",
        "Microsoft Teams",
        &["teams", "ms-teams", "microsoft teams"],
    ),
    (
        "google.drive",
        "Google Drive",
        &["google drive", "googledrivefs", "google drivefs"],
    ),
    ("bytedance.capcut", "CapCut", &["capcut"]),
    ("kiro.ide", "Kiro", &["kiro", "kiro ide"]),
    (
        "tencent.codebuddy",
        "CodeBuddy",
        &["codebuddy", "tencent codebuddy"],
    ),
    ("gog.galaxy", "GOG Galaxy", &["gog galaxy", "galaxyclient"]),
    ("ea.app", "EA app", &["ea app", "ea desktop", "eadesktop"]),
    (
        "ubisoft.connect",
        "Ubisoft Connect",
        &["ubisoft connect", "ubisoft game launcher"],
    ),
    (
        "blizzard.battlenet",
        "Battle.net",
        &["battle.net", "battlenet"],
    ),
];

pub fn generic_path(name: &str) -> bool {
    matches!(
        name,
        "local"
            | "locallow"
            | "roaming"
            | "assembly"
            | "deleted all user packages"
            | "studio"
            | "common files"
            | "temp"
            | "tmp"
            | "public"
            | "default"
            | "programdata"
    )
}

// JetBrains 2020.1 起的配置和缓存目录使用产品代号和版本号。
// https://support.jetbrains.com/hc/en-us/articles/40501921617938
const IDES: &[(&str, &str, &[&str])] = &[
    (
        "jetbrains.idea",
        "IntelliJ IDEA",
        &[
            "intellijidea",
            "ideaic",
            "intellijideaultimateedition",
            "intellijideacommunityedition",
        ],
    ),
    ("jetbrains.webstorm", "WebStorm", &["webstorm"]),
    (
        "jetbrains.pycharm",
        "PyCharm",
        &[
            "pycharm",
            "pycharmce",
            "pycharmprofessionaledition",
            "pycharmcommunityedition",
        ],
    ),
    ("jetbrains.datagrip", "DataGrip", &["datagrip"]),
    ("jetbrains.rider", "Rider", &["rider"]),
    ("jetbrains.clion", "CLion", &["clion"]),
    ("jetbrains.goland", "GoLand", &["goland"]),
    ("jetbrains.phpstorm", "PhpStorm", &["phpstorm"]),
    ("jetbrains.rubymine", "RubyMine", &["rubymine"]),
    ("jetbrains.writerside", "Writerside", &["writerside"]),
    ("jetbrains.rustrover", "RustRover", &["rustrover"]),
    ("jetbrains.dataspell", "DataSpell", &["dataspell"]),
    ("google.androidstudio", "Android Studio", &["androidstudio"]),
];

fn ide(key: &str) -> Option<(String, String)> {
    let compact = key
        .strip_prefix("jetbrains ")
        .or_else(|| key.strip_prefix("google "))
        .unwrap_or(key)
        .replace(' ', "");
    for &(id, title, aliases) in IDES {
        if (key.starts_with("google ") && !id.starts_with("google."))
            || (key.starts_with("jetbrains ") && !id.starts_with("jetbrains."))
        {
            continue;
        }
        let name = &compact;
        for alias in aliases {
            let Some(version) = name.strip_prefix(alias) else {
                continue;
            };
            // 不能把项目名、插件或安装助手当作 IDE，也不能全局剥离数字。
            let fields: Vec<_> = version.split('.').collect();
            if version.is_empty()
                || ((2..=4).contains(&fields.len())
                    && fields[0].len() == 4
                    && fields[0].starts_with("20")
                    && fields
                        .iter()
                        .all(|part| !part.is_empty() && part.bytes().all(|v| v.is_ascii_digit())))
            {
                return Some((format!("app:{id}"), title.into()));
            }
        }
    }
    None
}

pub fn vendor_only(key: &str) -> bool {
    matches!(
        key,
        "jetbrains"
            | "tencent"
            | "google"
            | "microsoft"
            | "nvidia"
            | "nvidia corporation"
            | "kingsoft"
            | "lenovo"
            | "blackmagic design"
            | "openai"
            | "adobe"
            | "autodesk"
            | "bytedance"
            | "mozilla"
            | "anthropic"
    )
}

// 旧版快照中同一个厂商标识可能覆盖不同产品，必须逐个路径核验。
pub fn scoped_vendor(source: &str, label: &str) -> Option<&'static str> {
    match (source, label) {
        ("path:blackmagicdesign", _) => Some("blackmagic design"),
        ("custom:jetbrainside" | "rule:jetbrains-local", "JetBrains IDE") => Some("jetbrains"),
        _ => None,
    }
}

pub fn scoped_product(vendor: &str, path: &str) -> Option<(String, String)> {
    if vendor == "jetbrains" {
        // 仅细分标准配置目录。其他位置保留用户明确命名的 JetBrains IDE 分组。
        for root in [r"\appdata\local\jetbrains", r"\appdata\roaming\jetbrains"] {
            if path.ends_with(root) {
                return None;
            }
            if let Some((_, rest)) = path.split_once(&format!("{root}\\")) {
                let child = rest.split('\\').next()?;
                return ide(&format!("jetbrains {child}"));
            }
        }
        return identity("custom:jetbrainside", "JetBrains IDE");
    }
    let mut parts = path.split('\\');
    parts.find(|p| *p == vendor)?;
    match (vendor, parts.next()?) {
        ("blackmagic design", "davinci resolve") => {
            identity("path:davinciresolve", "DaVinci Resolve")
        }
        _ => None,
    }
}

pub fn identity(source: &str, name: &str) -> Option<(String, String)> {
    let label = name.split_whitespace().collect::<Vec<_>>().join(" ");
    let key = label.to_lowercase();
    if key.is_empty() || (source.starts_with("path:") && generic_path(&key)) {
        return None;
    }
    // 历史快照仍保存旧版系统容器规则，保护范围不代表软件所有权。
    if source == "rule:win-users-root" {
        return None;
    }
    if source == "rule:jetbrains-toolbox" {
        return Some(("app:jetbrains.toolbox".into(), "JetBrains Toolbox".into()));
    }
    if source.starts_with("path:") && vendor_only(&key) {
        return None;
    }
    if let Some(product) = ide(&key) {
        return Some(product);
    }
    for &(id, canonical, aliases) in PRODUCTS {
        if canonical.eq_ignore_ascii_case(&key) || aliases.contains(&key.as_str()) {
            return Some((format!("app:{id}"), canonical.to_owned()));
        }
    }
    // 保留外部提供的稳定标识。登记序号、规则和路径标识只用作证据。
    if !matches!(
        source.split_once(':').map(|v| v.0),
        Some("rule" | "custom" | "path" | "uninstall" | "package" | "local")
    ) {
        return Some((source.to_owned(), label));
    }
    Some((format!("name:{key}"), label))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn versions_merge_without_swallowing_tools_or_vendors() {
        for (path, installed) in [
            ("JetBrains WebStorm2026.1", "WebStorm 2025.3.2"),
            ("JetBrains IdeaIC2024.3", "IntelliJ IDEA"),
            ("Google AndroidStudio2024.2.2", "Android Studio"),
            ("Tencent xwechat", "微信"),
            ("kingsoft wps", "WPS Office"),
        ] {
            assert_eq!(
                identity("path:fixture", path),
                identity("uninstall:1", installed)
            );
        }
        assert!(identity("path:tencent", "Tencent").is_none());
        assert!(identity("uninstall:3", "Tencent").is_some());
        assert!(ide("jetbrains webstorm2026.1 backup").is_none());
        assert!(ide("jetbrains webstorm2026.").is_none());
        assert_eq!(
            scoped_product("jetbrains", r"d:\projects\editor"),
            identity("custom:jetbrainside", "JetBrains IDE")
        );
        assert!(scoped_product("jetbrains", r"c:\appdata\roaming\jetbrains").is_none());
        assert_eq!(
            scoped_product(
                "jetbrains",
                r"c:\appdata\roaming\jetbrains\pycharm2024.3\options"
            ),
            identity("uninstall:7", "PyCharm")
        );
    }
}
