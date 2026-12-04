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
        Self::new("database", err.to_string())
    }
}
impl From<std::io::Error> for Error {
    fn from(err: std::io::Error) -> Self {
        Self::new("io", err.to_string())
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
    pub attributes: Option<bool>,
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
            attributes: None,
            db_loaded: None,
            instance: "default",
            error: None,
        }
    }
}
#[derive(Clone, Debug)]
pub struct NativeRow {
    pub path: PathBuf,
    pub bytes: Option<i64>,
    pub attributes: Option<u32>,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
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
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Directory {
    pub id: i64,
    pub name: String,
    pub path: String,
    pub bytes: Option<String>,
    pub size_state: &'static str,
    pub attributes: Option<u32>,
    pub has_children: bool,
    pub attribution: Attribution,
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
}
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
    pub access: &'static str,
}

pub fn checked_scope(scope: &str) -> Result<String> {
    let b = scope.as_bytes();
    if b.len() != 3 || !b[0].is_ascii_alphabetic() || &b[1..] != b":\\" {
        return Err(Error::new("scope", "范围必须是驱动器根目录，例如 C:\\"));
    }
    Ok(scope.to_ascii_uppercase())
}
// Drive letters are ASCII. Path components prevent alternate prefixes and parent traversal from entering the cache.
pub fn in_scope(root: &str, path: &Path) -> bool {
    use std::path::{Component, Prefix};
    let mut parts = path.components();
    matches!(parts.next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(d) if d.to_ascii_uppercase() == root.as_bytes()[0]))
        && matches!(parts.next(), Some(Component::RootDir))
        && parts.all(|part| matches!(part, Component::Normal(_)))
}
