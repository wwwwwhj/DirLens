use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

pub type Result<T> = std::result::Result<T, Error>;
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Error {
    pub code: &'static str,
    pub detail: String,
}
impl Error {
    pub fn new(code: &'static str, detail: impl Into<String>) -> Self {
        Self {
            code,
            detail: detail.into(),
        }
    }
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.detail)
    }
}
impl std::error::Error for Error {}
impl From<rusqlite::Error> for Error {
    fn from(err: rusqlite::Error) -> Self {
        if err.sqlite_error_code() == Some(rusqlite::ErrorCode::DiskFull) {
            return Self::new(
                "cache_full",
                "分析缓存达到容量上限或磁盘空间不足。请在设置中移除旧快照，或释放缓存所在磁盘的空间后重试。",
            );
        }
        if matches!(
            err.sqlite_error_code(),
            Some(rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked)
        ) {
            return Self::new("database_busy", "本地快照正忙，请稍后重试");
        }
        Self::new("database", err.to_string())
    }
}
impl From<std::io::Error> for Error {
    fn from(err: std::io::Error) -> Self {
        Self::new("io", err.to_string())
    }
}
impl From<serde_json::Error> for Error {
    fn from(err: serde_json::Error) -> Self {
        Self::new("encoding", err.to_string())
    }
}
pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderStatus {
    pub state: &'static str,
    pub sdk_loaded: bool,
    pub version: Option<String>,
    pub folder_size: Option<bool>,
    pub file_size: Option<bool>,
    pub attributes: Option<bool>,
    pub date_modified: Option<bool>,
    pub db_loaded: Option<bool>,
    pub instance: &'static str,
    pub error: Option<Error>,
}
impl ProviderStatus {
    pub fn new(state: &'static str) -> Self {
        Self {
            state,
            sdk_loaded: false,
            version: None,
            folder_size: None,
            file_size: None,
            attributes: None,
            date_modified: None,
            db_loaded: None,
            instance: "default",
            error: None,
        }
    }
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DriveInfo {
    pub volume_id: String,
    pub scope: String,
    pub letter: String,
    pub label: String,
    pub drive_type: &'static str,
    pub total_bytes: Option<String>,
    pub free_bytes: Option<String>,
    pub used_bytes: Option<String>,
}
#[derive(Clone, Debug)]
pub struct NativeRow {
    pub path: PathBuf,
    pub bytes: Option<i64>,
    pub attributes: Option<u32>,
    pub modified: Option<i64>,
}
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub volume_id: String,
    pub id: i64,
    pub scope: String,
    pub started: u64,
    pub finished: Option<u64>,
    pub source: String,
    pub state: String,
    pub count: u32,
    pub revision: u32,
    pub size_indexed: bool,
    pub attributes_indexed: bool,
    pub current: bool,
    pub volume_total_bytes: Option<String>,
    pub volume_used_bytes: Option<String>,
    pub size_source: String,
    pub missing_size_count: u32,
}
impl Snapshot {
    pub fn require_current(&self) -> Result<()> {
        if self.current && self.state == "complete" && !self.volume_id.is_empty() {
            Ok(())
        } else {
            Err(Error::new(
                "snapshot_stale",
                "仅当前完整快照支持此操作，请重新选择或采集",
            ))
        }
    }
    pub fn can_rollup(&self) -> bool {
        self.require_current().is_ok()
            && (self.size_source == "none" || self.missing_size_count > 0)
    }
}
// 状态只取固定字面量，不能从临时解压缓冲区借用字符串。
type SizeState = &'static str;

fn read_size_state<'de, D: serde::Deserializer<'de>>(de: D) -> std::result::Result<SizeState, D::Error> {
    match String::deserialize(de)?.as_str() {
        "indexed" => Ok("indexed"),
        "rolled_up" => Ok("rolled_up"),
        "partial" => Ok("partial"),
        "not_indexed" => Ok("not_indexed"),
        "unknown" => Ok("unknown"),
        _ => Err(serde::de::Error::custom("未知的大小状态")),
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Directory {
    pub path_evidence: bool,
    pub id: i64,
    pub parent_id: Option<i64>,
    pub parent_bytes: Option<String>,
    pub name: String,
    pub path: String,
    pub bytes: Option<String>,
    #[serde(deserialize_with = "read_size_state")]
    pub size_state: SizeState,
    pub attributes: Option<u32>,
    pub modified: Option<i64>,
    pub has_children: bool,
    pub attribution: Attribution,
}
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum FileSort {
    SizeDesc,
    SizeAsc,
    NameAsc,
    NameDesc,
    DateModifiedDesc,
    DateModifiedAsc,
}
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LargeFileItem {
    pub path: String,
    pub bytes: String,
    pub modified: Option<i64>,
    pub attributes: Option<u32>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileEntry {
    pub name: String,
    pub path: String,
    pub bytes: Option<String>,
    #[serde(deserialize_with = "read_size_state")]
    pub size_state: SizeState,
    pub attributes: Option<u32>,
    pub modified: Option<i64>,
    pub attribution: Attribution,
}
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FilePage {
    pub parent_path: String,
    pub total_count: u32,
    pub page_bytes: Option<String>,
    pub rows: Vec<FileEntry>,
    pub next_offset: Option<u32>,
}
#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Attribution {
    pub owner_level: Level,
    pub purpose_level: Level,
    pub purpose: Purpose,
    pub strategy: Strategy,
    pub candidates: Vec<Candidate>,
    pub evidence: Vec<Evidence>,
    pub conflicts: Vec<String>,
    #[serde(flatten, default)]
    pub classification: Classification,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Classification {
    pub system_scope: SystemScope,
    pub junk_class: JunkClass,
    pub deletability: Deletability,
    pub risk_level: RiskLevel,
    pub software_category: SoftwareCategory,
    pub summary: String,
    pub impact: String,
    pub precondition: Option<String>,
}

macro_rules! classification_enum {
    ($name:ident, $default:ident $(, $variant:ident)*) => {
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
        #[serde(rename_all = "snake_case")]
        pub enum $name {
            #[default]
            $default,
            $($variant),*
        }
    };
}
classification_enum!(
    SystemScope,
    Unknown,
    SystemCore,
    SystemComponent,
    ThirdParty,
    UserContent
);
classification_enum!(
    JunkClass,
    Unknown,
    CoreData,
    ProgramFiles,
    UserContent,
    Junk,
    SuspectedJunk,
    RebuildableCache,
    LogTemp
);
classification_enum!(
    Deletability,
    Unknown,
    DoNotDelete,
    Deletable,
    ConditionalDelete,
    OfficialToolOnly
);
classification_enum!(RiskLevel, None, Low, Medium, High, Critical);
classification_enum!(
    SoftwareCategory,
    Unknown,
    System,
    Browser,
    Communication,
    Office,
    Development,
    Media,
    Game,
    Driver,
    Security,
    CloudDrive,
    Utility,
    Other
);
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    StrongEvidence,
    Supported,
    Heuristic,
    Conflicting,
    #[default]
    Unknown,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Purpose {
    Program,
    Configuration,
    UserData,
    DependencyStore,
    BuildOutput,
    Cache,
    Log,
    Temporary,
    InstallerRecovery,
    Mixed,
    #[default]
    Unknown,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Strategy {
    Protected,
    OfficialToolOnly,
    ManualReview,
    #[default]
    ExplainOnly,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Evidence {
    pub kind: String,
    pub source: String,
    pub version: Option<String>,
    pub observed: u64,
    pub explanation: String,
    pub scope: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Candidate {
    pub id: String,
    pub name: String,
    pub level: Level,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Annotation {
    pub note: String,
    pub owner: String,
    pub purpose: Option<Purpose>,
    pub ignored: bool,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedAnnotation {
    pub annotation: Annotation,
    pub revision: u32,
    pub observed: u64,
    pub needs_confirmation: bool,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Detail {
    pub directory: Directory,
    pub annotation: Option<SavedAnnotation>,
    pub observed: u64,
}

pub fn checked_scope(scope: &str) -> Result<String> {
    let b = scope.as_bytes();
    if b.len() != 3 || !b[0].is_ascii_alphabetic() || &b[1..] != b":\\" {
        return Err(Error::new("scope", "范围必须是驱动器根目录，例如 C:\\"));
    }
    Ok(scope.to_ascii_uppercase())
}

pub fn valid_path_segment(part: &str) -> bool {
    !part.is_empty()
        && part != "."
        && part != ".."
        && !part.ends_with(['.', ' '])
        && !part.contains(['\\', '/', ':', '*', '?', '"', '<', '>', '|'])
        && !part.chars().any(char::is_control)
}

pub fn valid_absolute_path(path: &str) -> bool {
    let normalized = path.replace('/', "\\");
    let bytes = normalized.as_bytes();
    if bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && &bytes[1..3] == b":\\" {
        let rest = normalized[3..].trim_end_matches('\\');
        rest.is_empty() || rest.split('\\').all(valid_path_segment)
    } else if let Some(unc) = normalized.strip_prefix("\\\\") {
        let mut parts = unc.trim_end_matches('\\').split('\\');
        parts.clone().count() >= 2 && parts.all(valid_path_segment)
    } else {
        false
    }
}

// Drive letters are ASCII. Path components prevent alternate prefixes and parent traversal from entering the cache.
pub fn in_scope(root: &str, path: &Path) -> bool {
    use std::path::{Component, Prefix};
    let mut parts = path.components();
    matches!(parts.next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(d) if root.as_bytes().first().is_some_and(|&r| d.eq_ignore_ascii_case(&r))))
        && matches!(parts.next(), Some(Component::RootDir))
        && parts.all(|part| matches!(part, Component::Normal(_)))
}

#[cfg(test)]
#[path = "test_dir.rs"]
mod test_dir;
#[cfg(test)]
pub use test_dir::TestDir;
