use crate::{db::Sort, model::*, rules};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    collections::HashSet,
    fs::{self, OpenOptions},
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Theme {
    Light,
    Dark,
    #[default]
    System,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub enum Unit {
    #[default]
    #[serde(rename = "auto")]
    Auto,
    GB,
    MB,
    KB,
    B,
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CleanupIconSize {
    Small,
    #[default]
    Medium,
    Large,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PercentBasis {
    #[default]
    Parent,
    Volume,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct AppSettings {
    pub theme: Theme,
    pub unit: Unit,
    pub cleanup_icon_size: CleanupIconSize,
    pub percent_basis: PercentBasis,
    pub default_sort: Sort,
    #[serde(rename = "defaultShowFiles")]
    pub show_files: bool,
    pub inspector_open: bool,
    pub snapshots_per_drive: u8,
    pub path_software_inference: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub everything_path: Option<PathBuf>,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            theme: Theme::System,
            unit: Unit::Auto,
            cleanup_icon_size: CleanupIconSize::default(),
            percent_basis: PercentBasis::Parent,
            default_sort: Sort::Largest,
            show_files: true,
            inspector_open: true,
            snapshots_per_drive: 3,
            path_software_inference: true,
            everything_path: None,
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct WindowSettings {
    pub width: u32,
    pub height: u32,
    pub centered: bool,
    pub remember_size: bool,
    pub last_size: Option<(u32, u32)>,
}

impl Default for WindowSettings {
    fn default() -> Self {
        Self {
            width: 1400,
            height: 880,
            centered: true,
            remember_size: false,
            last_size: None,
        }
    }
}

impl WindowSettings {
    pub const MIN_WIDTH: u32 = 760;
    pub const MIN_HEIGHT: u32 = 580;
    pub const MAX_SIDE: u32 = 8192;

    // 窗口创建早于数据目录初始化，且旧版会将含未知字段的 settings.json 当作损坏文件。
    pub fn load(home: &Path) -> Result<Self> {
        let mut window = read_json::<Self>(&home.join("window.json"))?.unwrap_or_default();
        window.width = window.width.clamp(Self::MIN_WIDTH, Self::MAX_SIDE);
        window.height = window.height.clamp(Self::MIN_HEIGHT, Self::MAX_SIDE);
        Ok(window)
    }

    pub fn save(&self, home: &Path) -> Result<()> {
        write_json(&home.join("window.json"), self)
    }
}

const fn enabled() -> bool {
    true
}
const fn third_party() -> SystemScope {
    SystemScope::ThirdParty
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CustomMatchType {
    RootPath,
    PathSegment,
    PathPrefix,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CustomRule {
    #[serde(default)]
    pub id: String,
    #[serde(default = "enabled")]
    pub enabled: bool,
    pub software_name: String,
    pub software_category: SoftwareCategory,
    pub match_type: CustomMatchType,
    pub root: Option<String>,
    pub pattern: String,
    #[serde(default = "enabled")]
    pub apply_to_children: bool,
    pub purpose: Purpose,
    #[serde(default = "third_party")]
    pub system_scope: SystemScope,
    pub junk_class: JunkClass,
    pub deletability: Deletability,
    pub risk_level: RiskLevel,
    pub summary: String,
    pub impact: String,
    pub precondition: Option<String>,
    #[serde(default)]
    pub updated_at: u64,
}

// The wire shape also accepts exported rules. Save and import set the timestamp on the backend.
pub type CustomRuleInput = CustomRule;

fn text(value: &mut String, field: &str, limit: usize, multiline: bool) -> Result<()> {
    *value = value.trim().to_owned();
    if value.is_empty()
        || value.chars().count() > limit
        || value
            .chars()
            .any(|c| c.is_control() && !(multiline && matches!(c, '\n' | '\r' | '\t')))
    {
        return Err(Error::new(
            "custom_rule",
            format!("{field} 必须为 1 至 {limit} 字的有效文本"),
        ));
    }
    Ok(())
}

impl CustomRule {
    fn validate(&mut self) -> Result<()> {
        self.id = self.id.trim().to_owned();
        if !self.id.is_empty() {
            text(&mut self.id, "id", 120, false)?;
        }
        text(&mut self.software_name, "softwareName", 120, false)?;
        text(&mut self.summary, "summary", 1000, true)?;
        text(&mut self.impact, "impact", 1000, true)?;
        if let Some(precondition) = &mut self.precondition {
            text(precondition, "precondition", 1000, true)?;
        }
        text(&mut self.pattern, "pattern", 1024, false)?;
        self.pattern = self.pattern.replace('\\', "/");
        if self.match_type == CustomMatchType::RootPath {
            if !self
                .root
                .as_ref()
                .is_some_and(|root| rules::ROOTS.contains(&root.as_str()))
            {
                return Err(Error::new(
                    "custom_rule",
                    "root_path 匹配需要合法的根目录标识",
                ));
            }
        } else if self.root.is_some() {
            return Err(Error::new("custom_rule", "仅 root_path 匹配可指定 root"));
        }
        let valid = match self.match_type {
            CustomMatchType::PathPrefix => valid_absolute_path(&self.pattern),
            _ => self.pattern.split('/').all(valid_path_segment),
        };
        if !valid {
            return Err(Error::new(
                "custom_rule",
                "匹配路径包含无效的路径段或缺少绝对路径前缀",
            ));
        }
        if self.system_scope == SystemScope::SystemCore
            && self.deletability != Deletability::DoNotDelete
        {
            return Err(Error::new("custom_rule", "系统核心规则必须标记为不可删除"));
        }
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Import {
    Array(Vec<CustomRuleInput>),
    Object { rules: Vec<CustomRuleInput> },
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportRulesResult {
    pub imported: u32,
    pub total: u32,
}

const MAX_RULES: usize = 2_000;
const MAX_JSON: usize = 32 * 1024 * 1024;
static SEQUENCE: AtomicU64 = AtomicU64::new(0);

pub struct Store {
    home: PathBuf,
    write: Mutex<Option<String>>,
    version: AtomicU64,
}

impl Store {
    pub fn new(home: PathBuf) -> Self {
        Self {
            home,
            write: Mutex::new(None),
            version: AtomicU64::new(0),
        }
    }

    pub fn version(&self) -> u64 {
        self.version.load(Ordering::Acquire)
    }

    pub fn rules_path(&self) -> PathBuf {
        self.home.join("user-rules.json")
    }

    pub fn settings(&self) -> Result<AppSettings> {
        let mut recovery = self.write.lock().expect("settings lock");
        let path = self.home.join("settings.json");
        // 旧版已启用的定期采集和自动补算不再生效，其他偏好仍按原有格式严格校验。
        let stored = read_json::<serde_json::Value>(&path).and_then(|value| {
            value
                .map(|mut value| {
                    if let Some(fields) = value.as_object_mut() {
                        fields.remove("schedule");
                        fields.remove("autoRollupSizes");
                        // 旧版保存设置时会写入 showFiles=false，界面从未用它保存用户选择。
                        fields.remove("showFiles");
                    }
                    serde_json::from_value::<AppSettings>(value).map_err(Error::from)
                })
                .transpose()
        });
        let mut settings: AppSettings = match stored {
            Ok(value) => value.unwrap_or_default(),
            Err(e) if matches!(e.code, "encoding" | "limits") => {
                // 先重命名损坏文件再落盘，避免对超大无效文件做全量拷贝。
                let backup = self.home.join(format!(
                    "settings.invalid-{}-{}.json",
                    now(),
                    SEQUENCE.fetch_add(1, Ordering::Relaxed)
                ));
                fs::rename(&path, &backup)?;
                let defaults = AppSettings::default();
                write_json(&path, &defaults)?;
                self.version.fetch_add(1, Ordering::Release);
                *recovery = Some(backup.to_string_lossy().into_owned());
                defaults
            }
            Err(error) => return Err(error),
        };
        if !(2..=8).contains(&settings.snapshots_per_drive) {
            settings.snapshots_per_drive = AppSettings::default().snapshots_per_drive;
        }
        Ok(settings)
    }

    pub fn recovery_backup(&self) -> Option<String> {
        self.write.lock().expect("settings lock").clone()
    }

    pub fn save_settings(&self, settings: AppSettings) -> Result<AppSettings> {
        if !(2..=8).contains(&settings.snapshots_per_drive) {
            return Err(Error::new("settings", "每个驱动器需保留 2 到 8 份完整快照"));
        }
        let _write = self.write.lock().expect("settings lock");
        write_json(&self.home.join("settings.json"), &settings)?;
        self.version.fetch_add(1, Ordering::Release);
        Ok(settings)
    }

    pub fn custom_rules(&self) -> Result<Vec<CustomRule>> {
        let _read = self.write.lock().expect("settings lock");
        self.read_rules()
    }

    fn read_rules(&self) -> Result<Vec<CustomRule>> {
        let mut rules = read_json(&self.rules_path())?.unwrap_or_else(Vec::<CustomRule>::new);
        check_rules(&mut rules, false)?;
        Ok(rules)
    }

    pub fn save_rule(&self, mut rule: CustomRuleInput) -> Result<CustomRule> {
        let _write = self.write.lock().expect("settings lock");
        let mut rules = self.read_rules()?;
        rule.validate()?;
        set_identity(
            &mut rule,
            &rules.iter().map(|rule| rule.id.clone()).collect(),
        );
        merge(&mut rules, rule.clone());
        check_rules(&mut rules, false)?;
        write_json(&self.rules_path(), &rules)?;
        self.version.fetch_add(1, Ordering::Release);
        Ok(rule)
    }

    pub fn delete_rule(&self, id: &str) -> Result<()> {
        let _write = self.write.lock().expect("settings lock");
        let mut rules = self.read_rules()?;
        let count = rules.len();
        rules.retain(|rule| rule.id != id);
        if rules.len() != count {
            write_json(&self.rules_path(), &rules)?;
            self.version.fetch_add(1, Ordering::Release);
        }
        Ok(())
    }

    pub fn import_rules(&self, json: &str, replace: bool) -> Result<ImportRulesResult> {
        if json.len() > MAX_JSON {
            return Err(Error::new("limits", "导入规则 JSON 超出大小上限"));
        }
        let mut incoming = match serde_json::from_str(json)? {
            Import::Array(rules) | Import::Object { rules } => rules,
        };
        check_rules(&mut incoming, true)?;
        let _write = self.write.lock().expect("settings lock");
        let mut rules = if replace {
            Vec::new()
        } else {
            self.read_rules()?
        };
        let imported = incoming.len() as u32;
        let mut ids: HashSet<_> = rules
            .iter()
            .chain(&incoming)
            .map(|rule| rule.id.clone())
            .collect();
        for mut rule in incoming {
            set_identity(&mut rule, &ids);
            ids.insert(rule.id.clone());
            merge(&mut rules, rule);
        }
        check_rules(&mut rules, false)?;
        write_json(&self.rules_path(), &rules)?;
        self.version.fetch_add(1, Ordering::Release);
        Ok(ImportRulesResult {
            imported,
            total: rules.len() as u32,
        })
    }

    pub fn export_rules(&self) -> Result<String> {
        Ok(serde_json::to_string_pretty(&self.custom_rules()?)?)
    }
}

fn check_rules(rules: &mut [CustomRule], allow_empty_id: bool) -> Result<()> {
    if rules.len() > MAX_RULES {
        return Err(Error::new("limits", "自定义规则最多 2000 条"));
    }
    let mut ids = HashSet::new();
    for rule in rules {
        rule.validate()?;
        if !(allow_empty_id && rule.id.is_empty())
            && (rule.id.is_empty() || !ids.insert(rule.id.as_str()))
        {
            return Err(Error::new("custom_rule", "规则 ID 必须非空且唯一"));
        }
    }
    Ok(())
}

fn set_identity(rule: &mut CustomRule, ids: &HashSet<String>) {
    rule.updated_at = now();
    if rule.id.is_empty() {
        loop {
            let seq = SEQUENCE.fetch_add(1, Ordering::Relaxed);
            rule.id = format!("custom-{}-{seq}", rule.updated_at);
            if !ids.contains(rule.id.as_str()) {
                break;
            }
        }
    }
}

fn merge(rules: &mut Vec<CustomRule>, rule: CustomRule) {
    if let Some(current) = rules.iter_mut().find(|current| current.id == rule.id) {
        *current = rule;
    } else {
        rules.push(rule);
    }
}

pub(crate) fn read_json<T: DeserializeOwned>(path: &Path) -> Result<Option<T>> {
    use std::io::Read;
    let file = match fs::File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    // Allow a concurrent same-directory replacement while holding a read handle on Windows.
    let mut contents = Vec::new();
    file.take(MAX_JSON as u64 + 1).read_to_end(&mut contents)?;
    if contents.len() > MAX_JSON {
        return Err(Error::new("limits", "本地配置 JSON 超出大小上限"));
    }
    Ok(Some(serde_json::from_slice(&contents)?))
}

pub(crate) fn write_json(path: &Path, value: &impl Serialize) -> Result<()> {
    let data = serde_json::to_vec_pretty(value)?;
    if data.len() > MAX_JSON {
        return Err(Error::new("limits", "本地配置 JSON 超出大小上限"));
    }
    write_atomic(path, &data)
}

pub(crate) fn write_atomic(path: &Path, data: &[u8]) -> Result<()> {
    let seq = SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let temp = path.with_extension(format!("{}-{}-{seq}.tmp", now(), std::process::id()));
    let mut file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&temp)?;
    let result = file.write_all(data).and_then(|()| file.sync_all());
    drop(file);
    let result = result.and_then(|()| {
        for attempt in 0..8 {
            match fs::rename(&temp, path) {
                Ok(()) => return Ok(()),
                Err(err)
                    if attempt < 7
                        && (err.kind() == ErrorKind::PermissionDenied
                            || matches!(err.raw_os_error(), Some(5 | 32 | 33))) =>
                {
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                Err(err) => return Err(err),
            }
        }
        unreachable!("rename retry loop returns on final attempt")
    });
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    Ok(result?)
}
