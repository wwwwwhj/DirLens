use chrono::{DateTime, Local};
use dir_lens::model::*;
pub const PURPOSE: &[(Purpose, &str)] = &[
    (Purpose::Program, "程序"),
    (Purpose::Configuration, "配置"),
    (Purpose::UserData, "用户数据"),
    (Purpose::DependencyStore, "依赖存储"),
    (Purpose::BuildOutput, "构建产物"),
    (Purpose::Cache, "缓存"),
    (Purpose::Log, "日志"),
    (Purpose::Temporary, "临时数据"),
    (Purpose::InstallerRecovery, "安装恢复"),
    (Purpose::Mixed, "混合用途"),
    (Purpose::Unknown, "未知"),
];
pub const LEVEL: &[(Level, &str)] = &[
    (Level::StrongEvidence, "强证据"),
    (Level::Supported, "有据支持"),
    (Level::Heuristic, "弱线索"),
    (Level::Conflicting, "存在冲突"),
    (Level::Unknown, "未知"),
];
pub const SYSTEM_SCOPE: &[(SystemScope, &str)] = &[
    (SystemScope::SystemCore, "系统核心"),
    (SystemScope::SystemComponent, "系统组件"),
    (SystemScope::ThirdParty, "第三方软件"),
    (SystemScope::UserContent, "用户内容"),
    (SystemScope::Unknown, "未知"),
];
pub const JUNK_CLASS: &[(JunkClass, &str)] = &[
    (JunkClass::CoreData, "核心数据"),
    (JunkClass::ProgramFiles, "程序本体"),
    (JunkClass::UserContent, "用户内容"),
    (JunkClass::Junk, "待复核（旧分类）"),
    (JunkClass::SuspectedJunk, "线索（旧分类）"),
    (JunkClass::RebuildableCache, "可重建缓存"),
    (JunkClass::LogTemp, "日志或临时文件"),
    (JunkClass::Unknown, "未知"),
];
pub const DELETABILITY: &[(Deletability, &str)] = &[
    (Deletability::DoNotDelete, "请勿删除"),
    (Deletability::Deletable, "先核对用途"),
    (Deletability::ConditionalDelete, "需核对条件"),
    (Deletability::OfficialToolOnly, "仅限官方工具"),
    (Deletability::Unknown, "待评估"),
];
pub const RISK_LEVEL: &[(RiskLevel, &str)] = &[
    (RiskLevel::None, "无"),
    (RiskLevel::Low, "低"),
    (RiskLevel::Medium, "中"),
    (RiskLevel::High, "高"),
    (RiskLevel::Critical, "严重"),
];
pub const SOFTWARE_CATEGORY: &[(SoftwareCategory, &str)] = &[
    (SoftwareCategory::System, "系统"),
    (SoftwareCategory::Browser, "浏览器"),
    (SoftwareCategory::Communication, "通讯"),
    (SoftwareCategory::Office, "办公"),
    (SoftwareCategory::Development, "开发"),
    (SoftwareCategory::Media, "影音创意"),
    (SoftwareCategory::Game, "游戏"),
    (SoftwareCategory::Driver, "驱动"),
    (SoftwareCategory::Security, "安全"),
    (SoftwareCategory::CloudDrive, "网盘"),
    (SoftwareCategory::Utility, "工具"),
    (SoftwareCategory::Other, "其他"),
    (SoftwareCategory::Unknown, "未知"),
];
pub fn evidence(key: &str) -> &str {
    match key {
        "known_folder" => "系统已知目录",
        "custom_rule" => "自定义规则",
        "path_software" => "路径识别",
        "rule" => "用途规则",
        "software" => "软件登记",
        "exe_product" => "程序版本信息",
        "shortcut" => "快捷方式目标",
        "code_signer" => "签名发布者",
        "name_hint" => "名称线索",
        "heuristic" => "路径启发式",
        "user" => "用户标注",
        _ => key,
    }
}
pub fn provider(key: &str) -> &str {
    match key {
        "reply_window" => "无法创建索引回复窗口",
        "ready" => "已连接",
        "fixture" => "开发模式 · 合成数据",
        "loading" => "索引加载中",
        "disconnected" => "默认实例未连接",
        "sdk_missing" => "SDK 资源缺失",
        "sdk_load" => "SDK 加载失败",
        "faulted" => "SDK 已隔离",
        "unsupported" => "客户端版本过低",
        "busy" => "SDK 任务进行中",
        "unavailable" => "IPC 不可用",
        _ => key,
    }
}
pub fn size(key: &str) -> &str {
    match key {
        "indexed" => "索引逻辑大小",
        "rolled_up" => "从文件索引汇总",
        "partial" => "部分估算，可能未计入全部文件",
        "not_indexed" => "大小未索引",
        _ => key,
    }
}

pub fn label<T: PartialEq>(list: &[(T, &'static str)], key: T) -> &'static str {
    list.iter()
        .find(|(k, _)| *k == key)
        .map_or("未知", |(_, v)| *v)
}

// 类型列与大文件筛选共用扩展名表，图标只区分文件和目录。
pub const FILE_KINDS: &[(&str, &[&str])] = &[
    ("全部类型", &[]),
    ("模型", &["gguf", "safetensors", "onnx", "pt", "ckpt"]),
    ("虚拟磁盘", &["vhd", "vhdx", "vmdk", "vdi"]),
    ("安装包与镜像", &["exe", "msi", "msix", "iso"]),
    (
        "压缩包",
        &["zip", "rar", "7z", "tar", "gz", "bz2", "xz", "zst"],
    ),
    ("视频", &["mp4", "mkv", "mov", "avi", "webm", "wmv", "m4v"]),
    ("音频", &["wav", "flac", "mp3", "m4a", "ogg", "aac"]),
    (
        "图片",
        &[
            "jpg", "jpeg", "png", "webp", "heic", "gif", "svg", "bmp", "tif", "psd",
        ],
    ),
    ("文档", &["doc", "docx", "txt", "md", "rtf", "ppt", "pptx"]),
    ("PDF", &["pdf"]),
    ("表格", &["csv", "xlsx", "xls", "ods"]),
    (
        "代码",
        &[
            "rs", "js", "ts", "tsx", "py", "cpp", "cs", "java", "go", "html", "css",
        ],
    ),
    (
        "配置",
        &["json", "xml", "yml", "yaml", "toml", "ini", "cfg"],
    ),
    ("日志与转储", &["log", "dmp"]),
    ("其他", &[]),
];

pub fn file_kind(path: &str) -> usize {
    let other = FILE_KINDS.len() - 1;
    let Some((_, ext)) = path.rsplit_once('.') else {
        return other;
    };
    FILE_KINDS
        .iter()
        .position(|(_, extensions)| extensions.iter().any(|s| s.eq_ignore_ascii_case(ext)))
        .unwrap_or(other)
}

pub const STALE_HALF_YEAR_MS: i64 = 180 * 24 * 60 * 60 * 1000;

pub fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

pub fn date(value: Option<i64>) -> String {
    value.and_then(DateTime::from_timestamp_millis).map_or_else(
        || "--".into(),
        |d| d.with_timezone(&Local).format("%Y-%m-%d %H:%M").to_string(),
    )
}

pub fn short_date(value: Option<i64>) -> String {
    value.and_then(DateTime::from_timestamp_millis).map_or_else(
        || "--".into(),
        |d| d.with_timezone(&Local).format("%Y-%m-%d").to_string(),
    )
}

pub fn stale_half_years(value: Option<i64>, now_ms: i64) -> Option<u32> {
    let ts = value?;
    if ts <= 0 || now_ms.saturating_sub(ts) < STALE_HALF_YEAR_MS {
        return None;
    }
    let days = (now_ms - ts) / 86_400_000;
    if days < 365 {
        Some(1)
    } else {
        Some(((days * 2) / 365).max(2) as u32)
    }
}

pub fn stale_badge(value: Option<i64>, now_ms: i64) -> Option<String> {
    let steps = stale_half_years(value, now_ms)?;
    Some(match steps {
        1 => "半年未更".into(),
        n if n % 2 == 0 => format!("{}年未更", n / 2),
        n => format!("{}.5年未更", n / 2),
    })
}

pub fn stale_half_year(value: Option<i64>, now_ms: i64) -> Option<String> {
    let steps = stale_half_years(value, now_ms)?;
    Some(match steps {
        1 => "超过半年未更新".into(),
        n if n % 2 == 0 => format!("超过 {} 年未更新", n / 2),
        n => format!("超过 {}.5 年未更新", n / 2),
    })
}

pub fn bytes(s: Option<&str>) -> String {
    let Some(mut value) = s.and_then(|s| s.parse::<f64>().ok()) else {
        return "--".into();
    };
    if value < 1024. {
        return format!("{value:.0} B");
    }
    for unit in ["KB", "MB", "GB", "TB", "PB", "EB"] {
        value /= 1024.;
        if value < 1024. {
            return format!("{value:.2} {unit}");
        }
    }
    "--".into()
}
pub fn count(n: u32) -> String {
    if n >= 1_000_000 {
        format!("{},{:03},{:03}", n / 1_000_000, n / 1000 % 1000, n % 1000)
    } else if n >= 1000 {
        format!("{},{:03}", n / 1000, n % 1000)
    } else {
        n.to_string()
    }
}
use dir_lens::settings::Unit;
pub fn amount(value: Option<&str>, unit: &Unit) -> String {
    let Some(s) = value else { return "--".into() };
    let Some(n) = s.parse::<u128>().ok() else {
        return "--".into();
    };
    match unit {
        Unit::Auto => bytes(value),
        Unit::B => format!("{n} B"),
        Unit::KB => format!("{:.2} KB", n as f64 / 1024.),
        Unit::MB => format!("{:.2} MB", n as f64 / 1048576.),
        Unit::GB => format!("{:.2} GB", n as f64 / 1073741824.),
    }
}
