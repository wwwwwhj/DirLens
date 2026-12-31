use crate::{
    model::*,
    settings::{CustomMatchType, CustomRule},
    software::Catalog,
};
use serde::{Deserialize, Serialize};
use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    path::{Component, Path},
    sync::Arc,
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RuleFile {
    schema_version: u32,
    rule_version: String,
    platform: String,
    rules: Vec<Rule>,
}
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BuiltinRuleView {
    id: String,
    root: String,
    parts: Vec<String>,
    mode: Mode,
    #[serde(default)]
    file: bool,
    #[serde(default)]
    windows_cleanup: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    scan_only: bool,
    owner: Option<String>,
    purpose: Purpose,
    strategy: Strategy,
    source: String,
    system_scope: SystemScope,
    junk_class: JunkClass,
    deletability: Deletability,
    risk_level: RiskLevel,
    software_category: SoftwareCategory,
    summary: String,
    impact: String,
    precondition: Option<String>,
    #[serde(skip)]
    scope: String,
}
type Rule = BuiltinRuleView;

#[derive(Clone, Copy, Deserialize, Serialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
enum Mode {
    Exact,
    ReparsePoint,
    Wildcard,
    Prefix,
    ExplainSubtree,
}
const BUILTIN: &str = include_str!("../rules/builtin.json");
pub const ROOTS: &[&str] = &[
    "DriveRoot",
    "Windows",
    "System",
    "ProgramFiles",
    "ProgramFilesX86",
    "ProgramData",
    "LocalAppData",
    "LocalLowAppData",
    "RoamingAppData",
    "UserProfile",
    "Public",
    "Documents",
    "Downloads",
    "Desktop",
    "Pictures",
    "Videos",
    "Music",
    "Contacts",
    "Favorites",
    "Links",
    "SavedGames",
    "SavedSearches",
    "UserProgramFiles",
    "NetHood",
    "PrintHood",
    "Recent",
    "SendTo",
    "StartMenu",
    "Templates",
    "Temp",
];
const WINDOWS_CLEANUP: &[&str] = &[
    "Temp",
    "Prefetch",
    "Minidump",
    "Logs/CBS",
    "Logs/DISM",
    "SoftwareDistribution/Download",
    "DeliveryOptimization",
    "MEMORY.DMP",
    "LiveKernelReports",
];

fn parse_rules() -> Result<&'static RuleFile> {
    // 内置 JSON 随程序编译，分页查询只需重新组合当前软件清单与用户规则。
    static BUILTINS: std::sync::OnceLock<Result<RuleFile>> = std::sync::OnceLock::new();
    BUILTINS
        .get_or_init(validate_builtin)
        .as_ref()
        .map_err(Clone::clone)
}

fn validate_builtin() -> Result<RuleFile> {
    let mut file: RuleFile =
        serde_json::from_str(BUILTIN).map_err(|e| Error::new("rules", e.to_string()))?;
    if file.schema_version != 2 || file.platform != "windows" || file.rule_version.is_empty() {
        return Err(Error::new("rules", "不支持的规则版本或平台"));
    }
    let mut ids = HashSet::new();
    let mut paths = HashSet::new();
    for rule in &mut file.rules {
        let pattern = rule.parts.join("/");
        let host = rule
            .source
            .strip_prefix("https://")
            .and_then(|url| url.split('/').next());
        if rule.id.is_empty()
            || !ids.insert(rule.id.clone())
            || !paths.insert((
                rule.root.clone(),
                pattern.to_lowercase(),
                rule.mode,
                rule.file,
            ))
            || !host.is_some_and(|host| {
                host.contains('.')
                    && host
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b".-".contains(&c))
            })
            || rule.source.chars().any(char::is_whitespace)
            || !ROOTS.contains(&rule.root.as_str())
            || rule.summary.trim().is_empty()
            || rule.impact.trim().is_empty()
            || rule
                .precondition
                .as_ref()
                .is_some_and(|p| p.trim().is_empty())
            || rule.parts.iter().any(|p| {
                p != "*"
                    && (p.is_empty()
                        || p == "."
                        || p == ".."
                        || p.contains(['\\', '/', ':', '*', '?', '\0']))
            })
            || (rule.mode == Mode::Wildcard && !rule.parts.iter().any(|p| p == "*"))
            || (rule.scan_only
                && (rule.mode != Mode::ExplainSubtree
                    || rule.strategy != Strategy::ExplainOnly
                    || !matches!(
                        rule.purpose,
                        Purpose::Cache | Purpose::Log | Purpose::Temporary | Purpose::InstallerRecovery
                    )
                    || rule.parts.last().is_none_or(|p| p == "*")))
            || (rule.mode == Mode::ReparsePoint
                && (rule.file
                    || rule.parts.is_empty()
                    || rule.strategy != Strategy::Protected
                    || rule.deletability != Deletability::DoNotDelete))
            || (!matches!(rule.mode, Mode::Wildcard | Mode::ExplainSubtree)
                && rule.parts.iter().any(|p| p == "*"))
            || (rule.mode == Mode::ExplainSubtree
                && (rule.parts.is_empty()
                    || rule.file
                    || !matches!(
                        (rule.strategy, rule.deletability),
                        (Strategy::ExplainOnly, Deletability::Unknown)
                            | (Strategy::Protected, Deletability::DoNotDelete)
                    )))
            || (rule.mode == Mode::Prefix
                && (rule.file || rule.deletability == Deletability::Deletable))
            || (rule.system_scope == SystemScope::SystemCore
                && (rule.strategy != Strategy::Protected
                    || rule.deletability != Deletability::DoNotDelete))
            || (rule.windows_cleanup
                && (rule.root != "Windows"
                    || rule.mode != Mode::Exact
                    || !WINDOWS_CLEANUP.contains(&pattern.as_str())
                    || rule.system_scope != SystemScope::SystemComponent))
            || (matches!(
                rule.deletability,
                Deletability::Deletable
                    | Deletability::ConditionalDelete
                    | Deletability::OfficialToolOnly
            ) && rule.precondition.is_none())
        {
            return Err(Error::new("rules", format!("无效的规则 {}", rule.id)));
        }
        rule.scope = if pattern.is_empty() {
            rule.root.clone()
        } else {
            format!("{}/{}", rule.root, pattern)
        };
    }
    Ok(file)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExplanationRulesPayload {
    pub builtin: &'static [BuiltinRuleView],
    pub custom: Vec<CustomRule>,
    pub user_rules_path: String,
    pub rule_version: String,
}

pub fn explanation_rules(
    custom: Vec<CustomRule>,
    user_rules_path: String,
) -> Result<ExplanationRulesPayload> {
    let file = parse_rules()?;
    Ok(ExplanationRulesPayload {
        builtin: &file.rules,
        custom,
        user_rules_path,
        rule_version: file.rule_version.clone(),
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Container {
    Software,
    Profile,
    Package,
}

#[derive(Default)]
struct Trie {
    children: HashMap<String, Self>,
    wildcard: Option<Box<Self>>,
    rules: Vec<&'static Rule>,
    software: Vec<usize>,
    custom: Vec<CustomRule>,
    container: Option<Container>,
}
impl Trie {
    fn insert(&mut self, path: &Path) -> &mut Self {
        path.components().fold(self, |node, component| {
            node.children
                .entry(component.as_os_str().to_string_lossy().to_lowercase())
                .or_default()
        })
    }
    fn walk<'r>(
        &'r self,
        parts: &[Option<Cow<'_, str>>],
        files: bool,
        mut rank: Rank,
        matches: &mut Matches<'r>,
    ) {
        for rule in &self.rules {
            let leaf = parts.is_empty() && rule.file == files;
            // 兼容入口可能与普通目录同名，子文件的属性也不能证明父目录是链接。
            if rule.mode == Mode::ReparsePoint && !(leaf && matches.reparse_point) {
                continue;
            }
            let file_parent = files && parts.len() == 1 && !rule.file;
            if leaf || file_parent || matches!(rule.mode, Mode::Prefix | Mode::ExplainSubtree) {
                matches.add(rule, rank, leaf);
            }
        }
        if !self.software.is_empty() {
            matches.software = Some((&self.software, parts.is_empty() && !files));
        }
        if let Some(container) = self.container
            && matches
                .container
                .is_none_or(|(old_depth, _)| rank.depth > old_depth)
        {
            matches.container = Some((rank.depth, container));
        }
        for rule in &self.custom {
            if parts.is_empty() || rule.apply_to_children {
                matches.add_custom(rule, parts.is_empty(), rank.depth);
            }
        }
        if let Some((part, rest)) = parts.split_first() {
            rank.depth += 1;
            if let Some(node) = &self.wildcard {
                node.walk(rest, files, rank, matches);
            }
            if let Some(node) = part.as_deref().and_then(|key| self.children.get(key)) {
                rank.literals += 1;
                node.walk(rest, files, rank, matches);
            }
        }
    }
}
#[derive(Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
struct Rank {
    depth: usize,
    literals: usize,
}
type Hit<'a> = (Rank, &'a Rule);
#[derive(Default)]
struct Matches<'r> {
    reparse_point: bool,
    leaf: Option<Hit<'r>>,
    context: Option<Hit<'r>>,
    protection: Option<Hit<'r>>,
    software: Option<(&'r [usize], bool)>,
    container: Option<(usize, Container)>,
    custom: Option<((bool, usize, bool), &'r CustomRule)>,
    custom_protection: bool,
}
impl<'r> Matches<'r> {
    fn add(&mut self, rule: &'r Rule, rank: Rank, leaf: bool) {
        let slot = if leaf {
            &mut self.leaf
        } else {
            &mut self.context
        };
        let specificity = |mode| match mode {
            Mode::Prefix => 0,
            Mode::ExplainSubtree => 1,
            _ => 2,
        };
        if slot.is_none_or(|(old, previous)| {
            (rank, specificity(rule.mode)) > (old, specificity(previous.mode))
        }) {
            *slot = Some((rank, rule));
        }
        if rule.system_scope == SystemScope::SystemCore
            && self.protection.is_none_or(|(old, _)| rank > old)
        {
            self.protection = Some((rank, rule));
        }
    }

    fn add_custom(&mut self, rule: &'r CustomRule, exact: bool, depth: usize) {
        let rank = (
            exact,
            depth,
            rule.match_type != CustomMatchType::PathSegment,
        );
        if self.custom.is_none_or(|(previous, other)| {
            (rank, rule.updated_at, &rule.id) > (previous, other.updated_at, &other.id)
        }) {
            self.custom = Some((rank, rule));
        }
        self.custom_protection |= rule.system_scope == SystemScope::SystemCore;
    }
}

pub struct Rules {
    pub(crate) has_custom: bool,
    version: String,
    catalog: Arc<Catalog>,
    absolute: Trie,
    drive: Trie,
    names: HashMap<String, Vec<usize>>,
    normalized_names: HashMap<String, Vec<usize>>,
    segments: HashMap<String, Vec<(Vec<String>, CustomRule)>>,
}
impl Rules {
    #[cfg(test)]
    pub fn load(catalog: &Catalog) -> Result<Self> {
        Self::with_custom(Arc::new(catalog.clone()), Vec::new(), true)
    }

    fn empty(catalog: Arc<Catalog>) -> Self {
        Self {
            has_custom: false,
            version: String::new(),
            catalog,
            absolute: Trie::default(),
            drive: Trie::default(),
            names: HashMap::new(),
            normalized_names: HashMap::new(),
            segments: HashMap::new(),
        }
    }

    pub(crate) fn for_cleanup(catalog: Arc<Catalog>, custom: Vec<CustomRule>) -> Result<Self> {
        // 没有自定义排除项时，清理只需要目录位置和安装清单，无需构建目录分析的规则树。
        if custom.iter().any(|r| r.enabled) {
            Self::with_custom(catalog, custom, false)
        } else {
            Ok(Self::empty(catalog))
        }
    }

    pub fn with_custom(
        catalog: Arc<Catalog>,
        custom: Vec<CustomRule>,
        infer_software: bool,
    ) -> Result<Self> {
        let file = parse_rules()?;
        let mut result = Self::empty(catalog);
        result.has_custom = custom.iter().any(|r| r.enabled);
        result.version = file.rule_version.clone();
        for rule in &file.rules {
            let mut node = if rule.root == "DriveRoot" {
                &mut result.drive
            } else if let Some(path) = result.catalog.roots.get(&rule.root) {
                result.absolute.insert(path)
            } else {
                continue;
            };
            for part in &rule.parts {
                node = if part == "*" {
                    node.wildcard.get_or_insert_with(Box::default)
                } else {
                    node.children.entry(part.to_lowercase()).or_default()
                };
            }
            node.rules.push(rule);
        }
        for rule in custom.into_iter().filter(|rule| rule.enabled) {
            match rule.match_type {
                CustomMatchType::PathSegment => {
                    let parts: Vec<_> = rule.pattern.split('/').map(str::to_lowercase).collect();
                    result
                        .segments
                        .entry(parts[0].clone())
                        .or_default()
                        .push((parts, rule));
                }
                CustomMatchType::PathPrefix => {
                    result
                        .absolute
                        .insert(Path::new(&rule.pattern.replace('/', "\\")))
                        .custom
                        .push(rule);
                }
                CustomMatchType::RootPath => {
                    let mut node = match rule.root.as_deref() {
                        Some("DriveRoot") => &mut result.drive,
                        Some(root) if result.catalog.roots.contains_key(root) => {
                            result.absolute.insert(&result.catalog.roots[root])
                        }
                        _ => continue,
                    };
                    for part in rule.pattern.split('/') {
                        node = node.children.entry(part.to_lowercase()).or_default();
                    }
                    node.custom.push(rule);
                }
            }
        }
        if infer_software {
            for (root, kind) in [
                ("ProgramFiles", Container::Software),
                ("ProgramFilesX86", Container::Software),
                ("ProgramData", Container::Software),
                ("LocalAppData", Container::Software),
                ("LocalLowAppData", Container::Software),
                ("RoamingAppData", Container::Software),
                ("UserProfile", Container::Profile),
            ] {
                if let Some(path) = result.catalog.roots.get(root) {
                    result.absolute.insert(path).container = Some(kind);
                }
            }
            for (root, child, kind) in [
                ("ProgramFiles", "WindowsApps", Container::Package),
                ("LocalAppData", "Packages", Container::Package),
                ("LocalAppData", "Programs", Container::Software),
                (
                    "ProgramFiles",
                    r"Steam\steamapps\common",
                    Container::Software,
                ),
                (
                    "ProgramFilesX86",
                    r"Steam\steamapps\common",
                    Container::Software,
                ),
            ] {
                if let Some(path) = result.catalog.roots.get(root) {
                    result.absolute.insert(&path.join(child)).container = Some(kind);
                }
            }
            for path in [
                r"SteamLibrary\steamapps\common",
                r"Steam\steamapps\common",
                "XboxGames",
                "Games",
                "Apps",
            ] {
                result.drive.insert(Path::new(path)).container = Some(Container::Software);
            }
        }
        for (index, record) in result.catalog.records.iter().enumerate() {
            if let Some(location) = &record.location {
                result.absolute.insert(location).software.push(index);
            }
            if record.name.chars().count() >= 4 {
                result
                    .names
                    .entry(record.name.to_lowercase())
                    .or_default()
                    .push(index);
            }
            let name = normalized_name(&record.name);
            if !name.is_empty() {
                result.normalized_names.entry(name).or_default().push(index);
            }
        }
        Ok(result)
    }

    pub fn explain(&self, path: &Path, attributes: Option<u32>) -> Attribution {
        self.classify(path, attributes, false).0
    }
    pub fn explain_file(&self, path: &Path, attributes: Option<u32>) -> Attribution {
        self.classify(path, attributes, true).0
    }
    pub(crate) fn scan_root(&self, key: &str) -> Option<&Path> {
        self.catalog.roots.get(key).map(|p| p.as_path())
    }
    pub(crate) fn scan_catalog(&self) -> &Catalog {
        &self.catalog
    }
    pub(crate) fn protected_scan_paths(&self) -> HashMap<String, &'static str> {
        // 这些位置也会出现在磁盘工具的结果页，仅展示实际占用，不能作为清理候选。
        let roots = &self.catalog.roots;
        let mut paths = HashMap::new();
        for (root, relative, label) in [
            ("Windows", r"assembly\NativeImages_v4.0.30319_32", ".NET Framework 32 位原生映像"),
            ("Windows", r"assembly\NativeImages_v4.0.30319_64", ".NET Framework 64 位原生映像"),
            ("ProgramFilesX86", r"Common Files\VMware\InstallerCache", "VMware 安装修复包"),
            ("Downloads", "", "个人下载目录"),
        ] {
            if let Some(base) = roots.get(root) {
                let path = base.join(relative);
                paths.insert(path.to_string_lossy().trim_end_matches('\\').to_lowercase(), label);
            }
        }
        if let Some(root) = roots.get("Windows").and_then(|w| w.parent()) {
            let path = root.join(r"Recovery\Customizations");
            paths.insert(path.to_string_lossy().to_lowercase(), "Windows 一键还原定制包");
        }
        paths
    }
    pub(crate) fn scan_names() -> Result<HashSet<String>> {
        Ok(parse_rules()?
            .rules
            .iter()
            .filter(|r| r.scan_only)
            .filter_map(|r| r.parts.last().map(|p| p.to_lowercase()))
            .collect())
    }
    pub(crate) fn scan_hint(&self, path: &Path, attributes: Option<u32>) -> Option<Attribution> {
        let (at, matched) = self.classify(path, attributes, false);
        matched.then_some(at)
    }
    fn classify(&self, path: &Path, attributes: Option<u32>, file: bool) -> (Attribution, bool) {
        let parts: Vec<_> = path
            .components()
            .map(|component| {
                component.as_os_str().to_str().map(|part| {
                    if part
                        .bytes()
                        .any(|c| c.is_ascii_uppercase() || !c.is_ascii())
                    {
                        Cow::Owned(part.to_lowercase())
                    } else {
                        Cow::Borrowed(part)
                    }
                })
            })
            .collect();
        let mut matches = Matches {
            reparse_point: attributes
                .is_some_and(|bits| bits & crate::inspect::ATTR_REPARSE_POINT != 0),
            ..Matches::default()
        };
        self.absolute
            .walk(&parts, file, Rank::default(), &mut matches);
        let mut components = path.components();
        if matches!(components.next(), Some(Component::Prefix(p)) if matches!(p.kind(), std::path::Prefix::Disk(_)))
            && matches!(components.next(), Some(Component::RootDir))
        {
            self.drive.walk(
                &parts[2..],
                file,
                Rank {
                    depth: 2,
                    literals: 2,
                },
                &mut matches,
            );
        }
        if !self.segments.is_empty() {
            for (start, part) in path.components().enumerate() {
                if !matches!(part, Component::Normal(_)) {
                    continue;
                }
                let Some(patterns) = parts[start]
                    .as_deref()
                    .and_then(|key| self.segments.get(key))
                else {
                    continue;
                };
                for (pattern, rule) in patterns {
                    let end = start + pattern.len();
                    if (end == parts.len() || rule.apply_to_children)
                        && parts.get(start..end).is_some_and(|actual| {
                            actual.iter().zip(pattern).all(|(actual, expected)| {
                                actual.as_deref() == Some(expected.as_str())
                            })
                        })
                    {
                        matches.add_custom(rule, end == parts.len(), end);
                    }
                }
            }
        }
        let leaf = matches.leaf.map(|(_, rule)| rule);
        let context = matches.context.map(|(_, rule)| rule);
        let protection = matches.protection.map(|(_, rule)| rule);
        let approved = leaf.is_some_and(|rule| rule.windows_cleanup)
            && protection.is_some_and(|rule| {
                matches!(rule.id.as_str(), "win-windows" | "win-windows-drive")
            });
        let protected = protection.is_some() && !approved;
        let subject = if protected {
            let (rank, core) = matches.protection.expect("matched core");
            matches
                .leaf
                .or(matches.context)
                .filter(|(candidate_rank, rule)| *candidate_rank > rank && rule.root == "Windows")
                .map_or(Some(core), |(_, rule)| Some(rule))
        } else {
            leaf.or(context)
        };
        let explicit =
            subject.is_some() && subject.map(|r| r.id.as_str()) == leaf.map(|r| r.id.as_str());
        let explained_subtree = subject.is_some_and(|rule| rule.mode == Mode::ExplainSubtree);
        let mut out = Attribution::default();
        if let Some(rule) = subject {
            out.purpose_level = Level::Supported;
            out.purpose = if explicit || explained_subtree {
                rule.purpose
            } else {
                Purpose::Unknown
            };
            out.strategy = match (explicit, rule.strategy) {
                (true, strategy) => strategy,
                (false, Strategy::Protected) => Strategy::Protected,
                _ => Strategy::ExplainOnly,
            };
            out.classification = Classification {
                system_scope: rule.system_scope,
                junk_class: if explicit || !is_candidate(rule.deletability) {
                    rule.junk_class
                } else {
                    JunkClass::Unknown
                },
                deletability: if explicit || rule.deletability == Deletability::DoNotDelete {
                    rule.deletability
                } else {
                    Deletability::Unknown
                },
                risk_level: rule.risk_level,
                software_category: rule.software_category,
                summary: rule.summary.clone(),
                impact: rule.impact.clone(),
                precondition: (explicit || explained_subtree)
                    .then(|| rule.precondition.clone())
                    .flatten(),
            };
            out.evidence.push(self.evidence(
                "rule",
                &rule.source,
                Some(&self.version),
                &rule.summary,
                &rule.scope,
            ));
            if let Some(owner) = &rule.owner {
                add_candidate(
                    &mut out,
                    format!("rule:{}", rule.id),
                    owner,
                    Level::Supported,
                );
            }
        }
        if protected {
            out.classification.system_scope = SystemScope::SystemCore;
            out.classification.junk_class = JunkClass::CoreData;
            out.classification.deletability = Deletability::DoNotDelete;
            out.classification.risk_level = RiskLevel::Critical;
            out.strategy = Strategy::Protected;
        }
        let special = attributes.is_some_and(|flags| flags & (0x400 | 0x1000) != 0);
        if let Some((records, exact)) = matches.software {
            if matches!(out.classification.system_scope, SystemScope::Unknown) {
                out.classification.system_scope = SystemScope::ThirdParty;
            }
            for record in records
                .iter()
                .take(8)
                .map(|&idx| &self.catalog.records[idx])
            {
                let registered = record.sources.iter().any(|source| !registry_hint(source));
                let level = if exact && attributes.is_some() && !special && registered {
                    Level::StrongEvidence
                } else {
                    Level::Supported
                };
                add_candidate(&mut out, record.id.clone(), &record.name, level);
                for source in record.sources.iter().take(2) {
                    let scope = record
                        .location
                        .as_ref()
                        .map(|p| p.to_string_lossy())
                        .unwrap_or_default();
                    out.evidence.push(self.evidence(
                        "software",
                        source,
                        record.version.as_deref(),
                        if registry_hint(source) {
                            "位于注册表图标或卸载程序指向的目录。"
                        } else {
                            "位于已登记的软件安装位置。"
                        },
                        &scope,
                    ));
                }
            }
            if out.classification.summary.is_empty() {
                out.classification.summary = "位于已登记的软件安装位置，具体用途需核对。".into();
                out.classification.impact = "移除可能使应用无法运行或丢失其本地数据。".into();
            }
        }
        let inferred = if protected || matches.custom.is_some() {
            None
        } else {
            matches.container.and_then(|(depth, container)| {
                self.infer_owner(&mut out, path, &parts, depth, container, file)
            })
        };
        let git = !protected && parts.iter().any(|part| part.as_deref() == Some(".git"));
        if git {
            out.purpose = Purpose::UserData;
            out.purpose_level = Level::Heuristic;
            out.strategy = Strategy::Protected;
            out.classification = Classification {
                system_scope: SystemScope::UserContent,
                junk_class: JunkClass::CoreData,
                deletability: Deletability::DoNotDelete,
                risk_level: RiskLevel::High,
                software_category: SoftwareCategory::Development,
                summary: "通常是 Git 版本库元数据或工作树指针。".into(),
                impact: "删除可能丢失未推送的历史、索引和仓库配置。".into(),
                precondition: None,
            };
            out.evidence.push(self.evidence(
                "heuristic",
                "https://git-scm.com/docs/gitrepository-layout",
                None,
                &out.classification.summary,
                ".git",
            ));
        }
        if let Some(name) = parts.last().and_then(|part| part.as_deref()) {
            if out.candidates.is_empty()
                && let Some(records) = self.names.get(name)
            {
                for record in records
                    .iter()
                    .take(6)
                    .map(|&idx| &self.catalog.records[idx])
                {
                    add_candidate(&mut out, record.id.clone(), &record.name, Level::Heuristic);
                    if let Some(source) = record.sources.first() {
                        out.evidence.push(self.evidence(
                            "name_hint",
                            source,
                            record.version.as_deref(),
                            "名称与软件登记相同，可能是同名项目。",
                            name,
                        ));
                    }
                }
            }
            if protection.is_none() && !explicit && !git {
                if file && name == "ext4.vhdx" {
                    out.purpose = Purpose::UserData;
                    out.purpose_level = Level::Heuristic;
                    out.strategy = Strategy::Protected;
                    out.classification = Classification {
                        system_scope: SystemScope::UserContent,
                        junk_class: JunkClass::CoreData,
                        deletability: Deletability::DoNotDelete,
                        risk_level: RiskLevel::Critical,
                        software_category: SoftwareCategory::Development,
                        summary: "通常是 WSL 发行版的虚拟磁盘，可能装有完整 Linux 文件系统。"
                            .into(),
                        impact: "删除通常会丢失该发行版内的软件、设置和用户文件。".into(),
                        precondition: Some("管理前先确认发行版归属并通过 WSL 导出备份。".into()),
                    };
                    out.evidence.push(self.evidence(
                        "heuristic",
                        "https://learn.microsoft.com/windows/wsl/disk-space",
                        None,
                        &out.classification.summary,
                        name,
                    ));
                } else if file && name == "desktop.ini" {
                    out.purpose = Purpose::Configuration;
                    out.purpose_level = Level::Heuristic;
                    out.classification.system_scope = SystemScope::SystemComponent;
                    out.classification.junk_class = JunkClass::CoreData;
                    out.classification.deletability = Deletability::DoNotDelete;
                    out.classification.risk_level = RiskLevel::Medium;
                    out.classification.summary =
                        "通常是 Windows 资源管理器的文件夹显示配置。".into();
                    out.classification.impact = "移除可能还原文件夹的自定义图标和显示名称。".into();
                    out.evidence.push(self.evidence("heuristic", "https://learn.microsoft.com/windows/win32/shell/how-to-customize-folders-with-desktop-ini", None, &out.classification.summary, name));
                } else if !explained_subtree
                    && out.strategy != Strategy::Protected
                    && let Some((purpose, summary, impact)) = heuristic(name, file)
                {
                    out.purpose = purpose;
                    out.purpose_level = Level::Heuristic;
                    out.strategy = Strategy::ManualReview;
                    out.classification.junk_class = if purpose == Purpose::UserData {
                        JunkClass::Unknown
                    } else {
                        JunkClass::SuspectedJunk
                    };
                    out.classification.deletability = Deletability::Unknown;
                    out.classification.risk_level = RiskLevel::Medium;
                    out.classification.summary = summary.into();
                    out.classification.impact = impact.into();
                    out.classification.precondition =
                        Some("核对所属应用、活动状态和保留价值后再考虑清理。".into());
                    out.evidence.push(self.evidence(
                        "heuristic",
                        "组件名或扩展名",
                        None,
                        summary,
                        "",
                    ));
                }
            }
        }
        if let Some((_, rule)) = matches.custom {
            let protected_fields = (
                out.classification.system_scope,
                out.classification.junk_class,
                out.classification.deletability,
                out.classification.risk_level,
                out.strategy,
            );
            out.purpose = rule.purpose;
            out.purpose_level = Level::Supported;
            out.strategy = match rule.deletability {
                Deletability::DoNotDelete => Strategy::Protected,
                Deletability::OfficialToolOnly => Strategy::OfficialToolOnly,
                Deletability::ConditionalDelete | Deletability::Deletable => Strategy::ManualReview,
                Deletability::Unknown => Strategy::ExplainOnly,
            };
            out.classification = Classification {
                system_scope: rule.system_scope,
                junk_class: rule.junk_class,
                deletability: rule.deletability,
                risk_level: rule.risk_level,
                software_category: rule.software_category,
                summary: rule.summary.clone(),
                impact: rule.impact.clone(),
                precondition: rule.precondition.clone(),
            };
            out.candidates.clear();
            let key = normalized_name(&rule.software_name);
            let key = if key.is_empty() {
                rule.software_name.as_str()
            } else {
                &key
            };
            add_candidate(
                &mut out,
                format!("custom:{key}"),
                &rule.software_name,
                Level::Supported,
            );
            out.evidence.insert(
                0,
                Evidence {
                    observed: rule.updated_at,
                    ..self.evidence("custom_rule", &rule.id, None, &rule.summary, &rule.pattern)
                },
            );
            if protected || matches.custom_protection {
                out.classification.system_scope = SystemScope::SystemCore;
                out.classification.junk_class = JunkClass::CoreData;
                out.classification.deletability = Deletability::DoNotDelete;
                out.classification.risk_level = RiskLevel::Critical;
                out.strategy = Strategy::Protected;
            } else if (approved && rule.deletability != Deletability::DoNotDelete)
                || git
                || (file
                    && protected_fields.2 == Deletability::DoNotDelete
                    && matches!(
                        parts.last().and_then(Option::as_deref),
                        Some("ext4.vhdx" | "desktop.ini")
                    ))
            {
                (
                    out.classification.system_scope,
                    out.classification.junk_class,
                    out.classification.deletability,
                    out.classification.risk_level,
                    out.strategy,
                ) = protected_fields;
            }
        }
        if special
            && !matches!(
                out.classification.deletability,
                Deletability::DoNotDelete | Deletability::Unknown
            )
        {
            out.classification.deletability = Deletability::DoNotDelete;
            out.classification.risk_level = RiskLevel::High;
            out.classification.precondition =
                Some("该项带有重解析或离线属性，请先核对目标和同步状态。".into());
            out.strategy = Strategy::Protected;
        }
        if let Some(name) = inferred.filter(|_| out.purpose == Purpose::Unknown) {
            out.classification.summary =
                format!("属于 {name} 的程序或数据目录，内部子项用途可逐步补充。");
        }
        if out.classification.summary.is_empty() {
            out.classification.summary = "现有路径证据不足以判断具体用途。".into();
        }
        if out.classification.impact.is_empty() {
            out.classification.impact = "删除影响待评估，可能丢失数据或影响应用。".into();
            out.classification.risk_level = RiskLevel::Medium;
        }
        for level in [Level::StrongEvidence, Level::Supported, Level::Heuristic] {
            let mut candidates = out
                .candidates
                .iter()
                .filter(|candidate| candidate.level == level);
            if let Some(first) = candidates.next() {
                // 登记和规则可能使用不同别名，保留两份证据，仅比较归一后的产品。
                out.owner_level = if level != Level::Heuristic
                    && candidates.any(|other| {
                        !other.name.eq_ignore_ascii_case(&first.name)
                            && crate::ownership::identity(&first.id, &first.name).map(|v| v.0)
                                != crate::ownership::identity(&other.id, &other.name).map(|v| v.0)
                    }) {
                    out.conflicts
                        .push("多个同等级的软件候选需要人工核对".into());
                    Level::Conflicting
                } else {
                    level
                };
                break;
            }
        }
        if (special || out.owner_level == Level::Conflicting)
            && out.strategy == Strategy::ExplainOnly
        {
            out.strategy = Strategy::ManualReview;
        }
        // 归属只补充说明，不改变风险、清理策略和证据等级。
        if out.purpose_level == Level::Heuristic
            && out.owner_level != Level::Conflicting
            && let Some(owner) = out.candidates.iter().find(|c| c.level == out.owner_level)
            && let Some((_, name)) = crate::ownership::identity(&owner.id, &owner.name)
        {
            let relation = if owner.level == Level::Heuristic {
                "可能属于"
            } else {
                "关联软件为"
            };
            out.classification.summary =
                format!("{relation} {name}。{}", out.classification.summary);
        }
        // 子目录可以继承用途说明，扫描边界只取规则本身，且不能覆盖用户规则。
        let scan_only = explicit
            && subject.is_some_and(|r| r.scan_only)
            && matches.custom.is_none()
            && out.strategy == Strategy::ExplainOnly;
        (out, scan_only)
    }

    fn infer_owner(
        &self,
        out: &mut Attribution,
        path: &Path,
        parts: &[Option<Cow<'_, str>>],
        depth: usize,
        container: Container,
        file: bool,
    ) -> Option<String> {
        let dirs = parts.get(depth..parts.len() - usize::from(file && !parts.is_empty()))?;
        let first = dirs.first()?.as_deref()?;
        let second = dirs.get(1).and_then(|part| part.as_deref());
        let noise = |part: &str| {
            heuristic(part, false).is_some()
                || matches!(
                    part,
                    "common files"
                        | "squirreltemp"
                        | "application data"
                        | "appdata"
                        | "packages"
                        | "programs"
                        | "users"
                        | "public"
                        | "default"
                        | "default user"
                        | "all users"
                        | "windows"
                        | "windowsapps"
                        | "system32"
                        | "syswow64"
                        | "windows defender"
                        | "user data"
                        | "data"
                        | "config"
                        | "configuration"
                        | "settings"
                        | "bin"
                        | "lib"
                        | "logs"
                        | "dump"
                        | "crash reports"
                        | "extensions"
                        | "plugins"
                        | "updates"
                        | "shared"
                        | "common"
                        | "content"
                        | "resources"
                        | ".git"
                )
        };
        if noise(first)
            || crate::ownership::generic_path(first)
            || (first == "microsoft" && second == Some("windows"))
        {
            return None;
        }
        let mut original = path.components().skip(depth).map(|part| part.as_os_str());
        let head = original.next()?.to_str()?;
        let next = original.next().and_then(|part| part.to_str());
        let (name, alias, matched) = match container {
            Container::Profile if matches!(first, ".config" | ".cache") => {
                let product = next.filter(|_| second.is_some_and(|part| !noise(part)))?;
                (product.to_owned(), None, format!("{head}\\{product}"))
            }
            Container::Profile => {
                let raw = head.strip_prefix('.')?;
                let name = match first {
                    ".vscode" => "Visual Studio Code",
                    ".cursor" => "Cursor",
                    ".codex" => "Codex",
                    ".claude" => "Claude Code",
                    ".gemini" => "Gemini",
                    ".cargo" => "Cargo",
                    ".npm" => "npm",
                    ".gradle" => "Gradle",
                    ".m2" => "Maven",
                    ".docker" => "Docker",
                    ".ollama" => "Ollama",
                    ".android" => "Android",
                    ".conda" => "Conda",
                    ".rustup" => "rustup",
                    ".kube" => "Kubernetes",
                    ".pyenv" => "pyenv",
                    ".pytest_cache" => "pytest",
                    ".hex" => "Hex (Elixir)",
                    ".mix" => "Elixir Mix",
                    ".stack" => "Haskell Stack",
                    ".opam" => "OCaml Opam",
                    _ => raw,
                };
                (name.to_owned(), Some(raw.to_owned()), head.to_owned())
            }
            Container::Package => {
                let identity = head.split_once('_').map_or(head, |(name, _)| name);
                let alias = identity
                    .split_once('.')
                    .map(|(_, product)| package_name(product));
                (package_name(identity), alias, head.to_owned())
            }
            Container::Software
                if VENDORS.contains(&first) && second.is_some_and(|part| !noise(part)) =>
            {
                let product = next?;
                (
                    format!("{head} {product}"),
                    Some(product.to_owned()),
                    format!("{head}\\{product}"),
                )
            }
            Container::Software
                if first == "code"
                    && depth > 0
                    && parts[depth - 1].as_deref() == Some("roaming") =>
            {
                ("Visual Studio Code".to_owned(), None, head.to_owned())
            }
            _ => (head.to_owned(), None, head.to_owned()),
        };
        if crate::ownership::generic_path(&name.to_lowercase())
            || crate::ownership::vendor_only(&name.to_lowercase())
        {
            return None;
        }
        let key = normalized_name(&name);
        if key.is_empty() {
            return None;
        }
        let alias_key = alias.as_deref().map(normalized_name);
        let records = self.normalized_names.get(&key).or_else(|| {
            alias_key
                .as_ref()
                .and_then(|key| self.normalized_names.get(key))
        });
        let corroborates = |candidate: &Candidate| {
            let known = normalized_name(&candidate.name);
            known == key
                || alias_key.as_ref() == Some(&known)
                || (key == "tencentwechat" && known == "微信")
        };
        if out.candidates.iter().any(|candidate| {
            !candidate.id.starts_with("rule:")
                || !(corroborates(candidate)
                    || records.is_some_and(|items| {
                        items.iter().any(|&idx| {
                            normalized_name(&self.catalog.records[idx].name)
                                == normalized_name(&candidate.name)
                        })
                    })
                    || first == "jetbrains" && candidate.name == "JetBrains IDE"
                    || container == Container::Package && candidate.name == "Windows")
        }) {
            return None;
        }
        out.candidates.clear();
        let name = if let Some(records) = records {
            for record in records
                .iter()
                .take(6)
                .map(|&idx| &self.catalog.records[idx])
            {
                add_candidate(out, record.id.clone(), &record.name, Level::Supported);
            }
            self.catalog.records[records[0]].name.clone()
        } else {
            let source = format!("path:{key}");
            let name = crate::ownership::identity(&source, &name)
                .filter(|(id, _)| {
                    id.starts_with("app:jetbrains.")
                        || id == "app:google.androidstudio"
                        || id == "app:blackmagic.resolve"
                })
                .map_or(name, |(_, title)| title);
            add_candidate(out, source, &name, Level::Heuristic);
            name
        };
        if out.classification.system_scope == SystemScope::Unknown {
            out.classification.system_scope = SystemScope::ThirdParty;
        }
        let evidence = if records.is_some() {
            format!("路径段「{matched}」与软件清单中的「{name}」匹配。")
        } else {
            format!("根据软件容器下的路径段「{matched}」推断所属软件为「{name}」。")
        };
        out.evidence.push(self.evidence(
            "path_software",
            "软件容器路径",
            None,
            &evidence,
            &matched,
        ));
        Some(name)
    }

    fn evidence(
        &self,
        kind: &str,
        source: &str,
        version: Option<&str>,
        explanation: &str,
        scope: &str,
    ) -> Evidence {
        Evidence {
            kind: kind.into(),
            source: source.into(),
            version: version.map(str::to_owned),
            observed: self.catalog.observed,
            explanation: explanation.into(),
            scope: scope.into(),
        }
    }
}

const VENDORS: &[&str] = &[
    "blackmagic design",
    "lenovo",
    "nvidia",
    "google",
    "microsoft",
    "adobe",
    "jetbrains",
    "tencent",
    "bytedance",
    "mozilla",
    "apple",
    "oracle",
    "valve",
    "epic games",
    "riot games",
    "nvidia corporation",
    "amd",
    "intel",
    "autodesk",
    "kingsoft",
    "baidu",
    "alibaba",
    "netease",
    "mihoyo",
    "hoyoverse",
    "electronic arts",
    "ubisoft",
    "blizzard entertainment",
    "asus",
    "logitech",
    "razer",
    "huawei",
    "xiaomi",
    "360",
    "sogou",
    "feishu",
    "lark",
    "anthropic",
    "openai",
];

fn normalized_name(name: &str) -> String {
    name.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn package_name(identity: &str) -> String {
    let mut name = String::new();
    let mut previous = ' ';
    for c in identity.chars() {
        if c == '.' || c.is_uppercase() && previous.is_lowercase() {
            name.push(' ');
        }
        if c != '.' {
            name.push(c);
        }
        previous = c;
    }
    name
}

fn registry_hint(source: &str) -> bool {
    source.ends_with(" / DisplayIcon") || source.ends_with(" / UninstallString")
}

fn is_candidate(value: Deletability) -> bool {
    matches!(
        value,
        Deletability::Deletable | Deletability::ConditionalDelete | Deletability::OfficialToolOnly
    )
}
fn add_candidate(out: &mut Attribution, id: String, name: &str, level: Level) {
    if !out.candidates.iter().any(|c| c.id == id) {
        out.candidates.push(Candidate {
            id,
            name: name.into(),
            level,
        });
    }
}
fn heuristic(name: &str, file: bool) -> Option<(Purpose, &'static str, &'static str)> {
    if file {
        return match name.rsplit_once('.').map(|(_, ext)| ext) {
            Some("db") if name == "thumbs.db" => Some((
                Purpose::Cache,
                "通常是资源管理器生成的本地缩略图数据库。",
                "再次浏览时可能重新生成缩略图。",
            )),
            Some("dmp" | "mdmp") => Some((
                Purpose::Log,
                "按扩展名推测为崩溃转储，需核对生成程序。",
                "移除会丢失这次故障的进程或系统诊断线索。",
            )),
            Some("tmp" | "temp") => Some((
                Purpose::Temporary,
                "按扩展名推测为临时文件，可能仍被程序使用。",
                "移除可能打断写入或丢失未完成任务。",
            )),
            Some("log") => Some((
                Purpose::Log,
                "按扩展名推测为运行日志。",
                "移除会丢失历史记录，后续运行只能产生新日志。",
            )),
            Some("bak" | "old") => Some((
                Purpose::UserData,
                "按扩展名推测为备份或旧版本，保留价值需人工判断。",
                "移除可能丢失唯一可恢复的历史版本。",
            )),
            _ => None,
        };
    }
    match name {
        "gpucache" | "code cache" | "shadercache" | "dawncache" | "dawngraphitecache"
        | "dawnwebgpucache" | "grshadercache" | "cachestorage" | "cacheddata" | "cache"
        | "caches" => Some((
            Purpose::Cache,
            "按目录名推测为缓存。",
            "移除可能触发重新下载、编译或建立索引，也可能丢失离线内容。",
        )),
        "temp" | "tmp" => Some((
            Purpose::Temporary,
            "按目录名推测为临时工作目录。",
            "移除活动文件可能中断安装、下载或任务。",
        )),
        "crashpad" | "crashdumps" | "logs" | "log" | "logfiles" | "minidumps" => Some((
            Purpose::Log,
            "按目录名推测为日志或崩溃诊断目录。",
            "移除会丢失历史排障记录。",
        )),
        "node_modules" | ".venv" | "venv" => Some((
            Purpose::DependencyStore,
            "按目录名推测为项目依赖或虚拟环境。",
            "重建需要可用的包源和环境定义，本地补丁可能丢失。",
        )),
        "__pycache__" | ".pytest_cache" | ".mypy_cache" | ".ruff_cache" | "target" | "dist"
        | "build" | ".next" | ".nuxt" | ".turbo" | ".vite" | ".parcel-cache" => Some((
            Purpose::BuildOutput,
            "按目录名推测为构建产物或工具缓存。",
            "重建会耗费时间，目录也可能含发布文件或手工内容。",
        )),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::software::SoftwareRecord;
    use std::{
        hint::black_box,
        time::{Duration, Instant},
    };

    fn catalog() -> Catalog {
        let mut catalog = Catalog::default();
        for (root, path) in [
            ("Windows", r"C:\Windows"),
            ("System", r"C:\Windows\System32"),
            ("LocalAppData", r"C:\Profile\Local"),
            ("RoamingAppData", r"C:\Profile\Roaming"),
            ("Temp", r"C:\Windows\System32\DriverStore\Temp"),
            ("UserProfile", r"C:\Profile"),
        ] {
            catalog.roots.insert(root.into(), path.into());
        }
        for (id, name) in [("1", "Test App"), ("2", "Other App")] {
            catalog.records.push(SoftwareRecord {
                id: id.into(),
                name: name.into(),
                publisher: None,
                version: None,
                installation: None,
                sources: vec!["fixture".into()],
                location: Some(r"E:\App".into()),
            });
        }
        catalog
    }
    #[test]
    fn schema_and_trie_match_components_and_keep_safe_context() {
        let file = parse_rules().unwrap();
        assert!(file.rules.len() >= 180);
        let catalog = catalog();
        let rules = Rules::load(&catalog).unwrap();
        let classify = |path: &str| rules.explain(Path::new(path), None);
        let cache = r"C:\PROFILE\Local\Google\Chrome\User Data\Default\Cache";
        let at = classify(cache);
        assert_eq!(
            at.classification.deletability,
            Deletability::ConditionalDelete
        );
        assert_eq!(
            classify(&format!(r"{cache}\Cache_Data"))
                .classification
                .deletability,
            at.classification.deletability
        );
        assert_eq!(
            at.classification.software_category,
            SoftwareCategory::Browser
        );
        assert_ne!(
            classify(&format!(r"{cache}\child"))
                .classification
                .deletability,
            Deletability::Deletable
        );
        assert_ne!(
            classify(r"C:\Profile\Local\Google\Chrome\User Data\a\b\Cache")
                .classification
                .deletability,
            Deletability::Deletable
        );
        assert_eq!(
            classify(r"C:\Profile\Local\Google\Chrome\User Database")
                .classification
                .software_category,
            SoftwareCategory::Unknown
        );
        assert_eq!(
            rules
                .explain(Path::new(cache), Some(0x400))
                .classification
                .deletability,
            Deletability::DoNotDelete
        );
        let installed = classify(r"E:\App\LogFiles");
        assert_eq!(installed.owner_level, Level::Conflicting);
        assert_eq!(installed.purpose_level, Level::Heuristic);
        assert_eq!(
            installed.classification.system_scope,
            SystemScope::ThirdParty
        );
        assert_eq!(
            installed.classification.junk_class,
            JunkClass::SuspectedJunk
        );
        assert_eq!(classify(r"E:\Application").owner_level, Level::Unknown);
        assert_eq!(classify(r"C:\Profile\.m2").purpose, Purpose::Mixed);
        assert_eq!(
            classify(r"C:\Profile\.m2\settings.xml").purpose,
            Purpose::Unknown
        );
        assert_eq!(
            classify(r"E:\project\.git\Cache")
                .classification
                .deletability,
            Deletability::DoNotDelete
        );
    }

    #[test]
    fn profile_rules_respect_redirected_folders_and_indexed_link_attributes() {
        let mut catalog = catalog();
        catalog.roots.insert("Documents".into(), r"D:\Docs".into());
        catalog
            .roots
            .insert("SavedGames".into(), r"D:\Saves".into());
        let rules = Rules::load(&catalog).unwrap();
        let classify = |path: &str, attrs| rules.explain(Path::new(path), attrs);
        assert_eq!(classify(r"D:\Saves", None).purpose, Purpose::UserData);
        assert_eq!(
            classify(r"C:\Profile\Saved Games", None).purpose,
            Purpose::Unknown
        );
        for path in [
            r"C:\Profile\「开始」菜单",
            r"C:\Profile\Application Data",
            r"C:\Profile\Local\History",
            r"D:\Docs\My Pictures",
        ] {
            let link = classify(path, Some(0x2416));
            assert_eq!(link.purpose, Purpose::Configuration, "{path}");
            assert_eq!(link.classification.deletability, Deletability::DoNotDelete);
            for attrs in [None, Some(0x16), Some(0x1010)] {
                assert_ne!(classify(path, attrs).purpose, Purpose::Configuration);
            }
            let child = Path::new(path).join("item");
            assert_ne!(
                rules.explain_file(&child, Some(0x400)).purpose,
                Purpose::Configuration
            );
        }
        assert_eq!(
            classify(r"D:\Project\Recent", Some(0x400)).purpose,
            Purpose::Unknown
        );
    }

    #[test]
    fn profile_secrets_inherit_protection_without_classifying_unrelated_paths() {
        let rules = Rules::load(&catalog()).unwrap();
        for path in [
            r"C:\Profile\.SSH\id_ed25519",
            r"C:\Profile\.aws\credentials",
            r"C:\Profile\.kube\config",
            r"C:\Profile\.dirlens-signing\update.pem",
            r"C:\Profile\Local\Microsoft\TokenBroker\Cache\item",
            r"C:\Profile\Roaming\Microsoft\Protect\example\item",
        ] {
            let at = rules.explain_file(Path::new(path), None);
            assert_eq!(at.classification.risk_level, RiskLevel::Critical, "{path}");
            assert_eq!(at.classification.deletability, Deletability::DoNotDelete);
            assert_eq!(at.strategy, Strategy::Protected);
        }
        let dir = |path: &str| rules.explain(Path::new(path), None);
        assert_eq!(dir(r"C:\Profile\AppData").purpose, Purpose::Mixed);
        for path in [
            r"C:\Profile\AppData\Unregistered",
            r"C:\Profile\project\.ssh",
            r"C:\Profile\.aws-old",
            r"C:\Profile\Local\Other\Credentials",
        ] {
            assert_ne!(dir(path).strategy, Strategy::Protected, "{path}");
        }
        assert_eq!(
            dir(r"C:\Profile\Local\Packages\Example\LocalCache").strategy,
            Strategy::Protected
        );
    }

    #[test]
    fn shared_profile_roots_keep_product_rules_and_unknown_neighbors_separate() {
        let rules = Rules::load(&catalog()).unwrap();
        let home = Path::new(r"C:\Profile");
        let dir = |path: &str| rules.explain(&home.join(path), None);
        for root in [
            ".cache",
            ".config",
            ".local",
            r".local\share",
            r".local\state",
        ] {
            let at = dir(root);
            assert_eq!(at.purpose, Purpose::Mixed, "{root}");
            assert_eq!(at.strategy, Strategy::Protected);
            assert!(at.candidates.is_empty(), "{root}");
            let child = dir(&format!(r"{root}\unregistered"));
            assert_eq!(child.purpose, Purpose::Unknown);
            assert_ne!(child.strategy, Strategy::Protected);
        }
        for (path, purpose) in [
            (
                r".cache\codex-runtimes\codex-primary-runtime\dependencies\native\git",
                Purpose::Program,
            ),
            (
                r".config\Magpie\trash\codex-provider\example",
                Purpose::UserData,
            ),
            (r".cache\magpie\bun\1.2.3", Purpose::DependencyStore),
            (
                r".local\share\gem\ruby\3.2.0\gems",
                Purpose::DependencyStore,
            ),
            (
                r".local\share\opencode\storage\session_diff",
                Purpose::UserData,
            ),
        ] {
            let at = dir(path);
            assert_eq!(at.purpose, purpose, "{path}");
            assert_eq!(at.classification.deletability, Deletability::DoNotDelete);
        }
        let lists = dir(r".cache\magpie\models");
        assert_eq!(lists.purpose, Purpose::Cache);
        assert_eq!(lists.strategy, Strategy::ExplainOnly);
        assert_eq!(lists.classification.deletability, Deletability::Unknown);
        let auth = home.join(r".local\share\opencode\auth.json");
        assert_eq!(rules.explain(&auth, None).purpose, Purpose::Unknown);
        let file = rules.explain_file(&auth, None);
        assert_eq!(file.classification.risk_level, RiskLevel::Critical);
        assert_eq!(file.strategy, Strategy::Protected);
        assert_eq!(
            dir(r".local\share\claude\versions")
                .classification
                .deletability,
            Deletability::ConditionalDelete
        );
        for path in [
            r".config\magpie-copy\trash",
            r"project\.cache\magpie\models",
        ] {
            assert_eq!(dir(path).purpose, Purpose::Unknown, "{path}");
        }
    }

    #[test]
    fn profile_tools_distinguish_local_work_from_downloads_and_shared_names() {
        let rules = Rules::load(&catalog()).unwrap();
        let home = Path::new(r"C:\Profile");
        let dir = |path: &str| rules.explain(&home.join(path), None);
        for (path, purpose) in [
            (r".codex\plugins\cache\vendor\tool", Purpose::Program),
            (r".codex\worktrees\job\src", Purpose::UserData),
            (r".gemini\tmp\project\chats", Purpose::UserData),
            (r".gemini\antigravity\brain\job", Purpose::UserData),
            (r"WPSDrive\account\WPS云盘\work", Purpose::UserData),
            (r".cline\data\settings", Purpose::Configuration),
        ] {
            let at = dir(path);
            assert_eq!(at.purpose, purpose, "{path}");
            assert_eq!(at.strategy, Strategy::Protected, "{path}");
            assert_eq!(at.classification.deletability, Deletability::DoNotDelete);
        }
        let history = r".codex\thread_history_1.sqlite";
        let file = rules.explain_file(&home.join(history), None);
        assert_eq!(file.purpose, Purpose::UserData);
        assert_ne!(dir(history).purpose, file.purpose);
        assert_eq!(
            dir(r".gradle\wrapper\dists").strategy,
            Strategy::OfficialToolOnly
        );
        let version = dir(r".gradle\wrapper\dists\gradle-example");
        assert_eq!(version.strategy, Strategy::ExplainOnly);
        assert_eq!(version.classification.deletability, Deletability::Unknown);
        for path in [
            r"tools\other\bin",
            r"logs\other",
            r"project\.cline\data\db",
            r".gemini\tmp\a\b\chats",
            r".cargo\registry\src-copy",
        ] {
            let at = dir(path);
            assert!(
                at.candidates
                    .iter()
                    .all(|c| !c.id.starts_with("rule:home-")),
                "{path}"
            );
        }
    }

    #[test]
    fn appdata_subtree_rules_explain_only_the_documented_boundaries() {
        let catalog = catalog();
        let rules = Rules::load(&catalog).unwrap();
        let yarn = r"C:\Profile\Local\Yarn\Cache\v6";
        let plugins = r"C:\Profile\Roaming\JetBrains\PyCharm2024.3\plugins";
        for suffix in ["", r"\package\node_modules\package\dist"] {
            let out = rules.explain(Path::new(&format!("{yarn}{suffix}")), Some(0));
            assert_eq!(out.purpose, Purpose::DependencyStore);
            assert_eq!(out.classification.junk_class, JunkClass::Unknown);
            assert_eq!(out.classification.deletability, Deletability::Unknown);
            assert_eq!(out.strategy, Strategy::ExplainOnly);
            assert!(
                out.classification
                    .precondition
                    .unwrap()
                    .contains("yarn cache dir")
            );
        }
        for suffix in ["", r"\my-plugin\lib"] {
            let out = rules.explain(Path::new(&format!("{plugins}{suffix}")), Some(0x400));
            assert_eq!(out.purpose, Purpose::Program);
            assert_eq!(out.classification.deletability, Deletability::DoNotDelete);
        }
        for path in [
            r"C:\Profile\Local\Yarn\Cache\v60\package",
            r"C:\Profile\Local\Yarn\Data\global-old",
            r"C:\Profile\Roaming\JetBrains\PyCharm2024.3\plugins-old\lib",
            r"C:\Profile\Roaming\JetBrains\PyCharm2024.3\options-old",
            r"C:\Profile\Local\wsl\unregistered-instance",
        ] {
            assert_eq!(
                rules.explain(Path::new(path), Some(0)).purpose,
                Purpose::Unknown,
                "{path}"
            );
        }
        let git = rules.explain(Path::new(&format!(r"{yarn}\package\.git\objects")), Some(0));
        assert_eq!(git.classification.deletability, Deletability::DoNotDelete);
        let disk = rules.explain_file(Path::new(&format!(r"{yarn}\package\ext4.vhdx")), Some(0));
        assert_eq!(disk.classification.deletability, Deletability::DoNotDelete);
    }

    #[test]
    fn appdata_distinguishes_work_and_runtime_files_from_caches() {
        let mut catalog = catalog();
        catalog
            .roots
            .insert("LocalLowAppData".into(), r"C:\Low".into());
        catalog
            .roots
            .insert("UserProgramFiles".into(), r"D:\Apps".into());
        let rules = Rules::load(&catalog).unwrap();
        let dir = |path: &str| rules.explain(Path::new(path), None);
        for (path, purpose) in [
            (
                r"C:\Profile\Local\Yarn\Data\global",
                Purpose::DependencyStore,
            ),
            (
                r"C:\Profile\Roaming\JetBrains\PyCharm2024.3\options",
                Purpose::Configuration,
            ),
            (
                r"C:\Profile\Local\JetBrains\IDE2026.2\LocalHistory",
                Purpose::UserData,
            ),
            (
                r"C:\Profile\Local\JetBrains\IDE2026.2\plugins",
                Purpose::DependencyStore,
            ),
            (
                r"C:\Profile\Roaming\JetBrains\IDE2026.2\plugins",
                Purpose::Program,
            ),
            (r"C:\Profile\Local\Steam\htmlcache\Default", Purpose::Mixed),
            (
                r"C:\Profile\Local\Example\EBWebView\Default",
                Purpose::UserData,
            ),
            (
                r"C:\Profile\Local\Microsoft\WinGet\Packages\Tool",
                Purpose::Program,
            ),
            (r"C:\Profile\Roaming\Tencent\xwechat\radium", Purpose::Mixed),
            (r"D:\Apps\Magpie", Purpose::Program),
        ] {
            let at = dir(path);
            assert_eq!(at.purpose, purpose, "{path}");
            assert_eq!(
                at.classification.deletability,
                Deletability::DoNotDelete,
                "{path}"
            );
        }
        for path in [
            r"C:\Profile\Roaming\Tencent\xwechat\log",
            r"C:\Profile\Local\pnpm-cache\v11\metadata",
            r"C:\Low\NVIDIA\GLCache",
        ] {
            let at = dir(path);
            assert_eq!(at.strategy, Strategy::ExplainOnly, "{path}");
            assert_eq!(
                at.classification.deletability,
                Deletability::Unknown,
                "{path}"
            );
        }
        let disk = Path::new(r"C:\Profile\Local\wsl\instance\ext4.vhdx");
        let file = rules.explain_file(disk, None);
        assert_eq!(file.purpose_level, Level::Supported);
        assert_eq!(file.classification.risk_level, RiskLevel::Critical);
        assert_eq!(dir(disk.to_str().unwrap()).purpose, Purpose::Unknown);
        assert_eq!(
            dir(r"C:\Profile\Local\Other\Default").purpose,
            Purpose::Unknown
        );
        assert_eq!(
            dir(r"C:\Profile\Local\Packages\Example\TempState").strategy,
            Strategy::ManualReview
        );
    }

    #[test]
    fn nested_appdata_rules_keep_profiles_separate_from_cached_resources() {
        let catalog = catalog();
        let rules = Rules::load(&catalog).unwrap();
        let wps = r"Roaming\Kingsoft\wps\addons\data\win-i386\cef\2\cache";
        let wx = r"Roaming\Tencent\xwechat\radium\users\account\applet\local\app";
        let codex = r"Local\Packages\OpenAI.Codex_2p2nqsd0c76g0\LocalCache\Roaming\Codex\web\Codex\Default\Partitions\browser";
        let root = Path::new(r"C:\Profile");
        for (parent, child, purpose) in [
            (wps, "", Purpose::Mixed),
            (wps, r"Cache\Cache_Data", Purpose::Cache),
            (wps, "Network", Purpose::UserData),
            (wx, "usr", Purpose::UserData),
            (wx, r"usr\temp", Purpose::UserData),
            (wx, "temp", Purpose::Temporary),
            (codex, r"Code Cache\js", Purpose::Cache),
            (codex, "IndexedDB", Purpose::UserData),
            (codex, r"custom\Cache", Purpose::Mixed),
            (r"Local\JetBrains\IDE\index", "stubs", Purpose::Cache),
            (r"Roaming\JetBrains\IDE\plugins", "Kotlin", Purpose::Program),
        ] {
            let path = root.join(parent).join(child);
            let at = rules.explain(&path, None);
            let expected = match purpose {
                Purpose::Cache | Purpose::Temporary => Deletability::Unknown,
                _ => Deletability::DoNotDelete,
            };
            assert_eq!(at.purpose, purpose, "{path:?}");
            assert_eq!(at.classification.deletability, expected, "{path:?}");
        }
        let bundle = root.join(r"Roaming\Kingsoft\wps\addons\pool\win-i386\plugin_1\download.7z");
        assert_eq!(
            rules.explain_file(&bundle, None).purpose,
            Purpose::DependencyStore
        );
        assert_eq!(rules.explain(&bundle, None).purpose, Purpose::Program);
    }

    #[test]
    fn app_resources_and_session_files_keep_their_own_risk_boundaries() {
        let rules = Rules::load(&catalog()).unwrap();
        let root = Path::new(r"C:\Profile");
        let wef = r"Local\Microsoft\Office\16.0\Wef\webview2\account\1\EBWebView\Default";
        let chrome = r"Local\Google\Chrome\User Data\Default";
        let tools = r"Local\微信开发者工具\User Data\profile";
        for (parent, name, expected) in [
            (wef, "IndexedDB", Deletability::DoNotDelete),
            (wef, "Cache", Deletability::Unknown),
            (
                chrome,
                "Local Extension Settings",
                Deletability::DoNotDelete,
            ),
            (chrome, r"Cache\Cache_Data", Deletability::ConditionalDelete),
            (tools, "WeappApplication", Deletability::DoNotDelete),
            (
                tools,
                r"WeappCache\WeappCompileCache",
                Deletability::Unknown,
            ),
            (
                r"Local\CapCut\User Data\Cache",
                "SmartCrop",
                Deletability::DoNotDelete,
            ),
            (
                r"Roaming\webcast_mate\gecko_cache\resources\group",
                "asr",
                Deletability::DoNotDelete,
            ),
            (r"Local\pnpm\store\v11", "files", Deletability::Unknown),
            (r"Local\pnpm", "store", Deletability::OfficialToolOnly),
        ] {
            let path = root.join(parent).join(name);
            assert_eq!(
                rules.explain(&path, None).classification.deletability,
                expected,
                "{path:?}"
            );
        }
        let wal = root.join(r"Roaming\Devin\cli\sessions.db-wal");
        let at = rules.explain_file(&wal, None);
        assert_eq!(at.purpose, Purpose::UserData);
        assert_eq!(at.classification.deletability, Deletability::DoNotDelete);
        assert_ne!(rules.explain(&wal, None).purpose, Purpose::UserData);
    }

    #[test]
    fn packaged_app_data_and_embedded_browsers_respect_path_boundaries() {
        let rules = Rules::load(&catalog()).unwrap();
        let dir = |path: &str| rules.explain(&Path::new(r"C:\Profile").join(path), None);
        for (path, purpose) in [
            (r"Roaming\iTransfar\account\DBFiles", Purpose::UserData),
            (
                r"Roaming\iTransfar\account\EAppFiles\download",
                Purpose::DependencyStore,
            ),
            (
                r"Roaming\secoresdk\360se6\Application\15.2\installer",
                Purpose::InstallerRecovery,
            ),
            (
                r"Roaming\greencore\softmgr\secore\Chrome-bin",
                Purpose::Program,
            ),
            (
                r"Local\Packages\Microsoft.WindowsNotepad_8wekyb3d8bbwe\LocalState\TabState",
                Purpose::UserData,
            ),
            (
                r"Local\Packages\MicrosoftWindows.Client.CBS_cw5n1h2txyewy\AppData\CacheStorage",
                Purpose::Mixed,
            ),
        ] {
            let at = dir(path);
            assert_eq!(at.purpose, purpose, "{path}");
            assert_eq!(
                at.classification.deletability,
                Deletability::DoNotDelete,
                "{path}"
            );
        }
        let clip = dir(
            r"Local\Packages\Clipchamp.Clipchamp_yxz26nhyzhsrt\LocalState\EBWebView\Default\IndexedDB",
        );
        assert!(
            clip.candidates
                .iter()
                .any(|c| c.name == "Microsoft Clipchamp")
        );
        assert_eq!(clip.classification.deletability, Deletability::DoNotDelete);
        let generic = dir(r"Local\Packages\Other\LocalState\EBWebView\Default\Cache");
        assert_eq!(generic.strategy, Strategy::ExplainOnly);
        assert_eq!(generic.purpose, Purpose::Cache);
        assert_eq!(dir(r"Roaming\iTransfar\DBFiles").purpose, Purpose::Unknown);
        assert_eq!(
            dir(r"Roaming\Other\softmgr\secore\Chrome-bin").purpose,
            Purpose::Unknown
        );
    }

    #[test]
    fn ai_rules_preserve_state_and_route_model_management_to_official_tools() {
        let catalog = catalog();
        let rules = Rules::load(&catalog).unwrap();
        let builtin = parse_rules().unwrap();
        let ai_rules: Vec<_> = builtin
            .rules
            .iter()
            .filter(|rule| rule.id.starts_with("ai-"))
            .collect();
        assert_eq!(ai_rules.len(), 28);
        for rule in ai_rules {
            assert!(
                matches!(
                    rule.deletability,
                    Deletability::DoNotDelete | Deletability::OfficialToolOnly
                ),
                "{}",
                rule.id
            );
            assert!(rule.precondition.is_some(), "{}", rule.id);
        }

        for (path, owner, purpose, deletability) in [
            (
                r"C:\Profile\.codex\sessions",
                "Codex",
                Purpose::UserData,
                Deletability::DoNotDelete,
            ),
            (
                r"C:\Profile\.codex\archived_sessions",
                "Codex",
                Purpose::UserData,
                Deletability::DoNotDelete,
            ),
            (
                r"C:\Profile\.ollama\models",
                "Ollama",
                Purpose::DependencyStore,
                Deletability::OfficialToolOnly,
            ),
            (
                r"C:\Profile\.ollama\models\blobs",
                "Ollama",
                Purpose::DependencyStore,
                Deletability::DoNotDelete,
            ),
            (
                r"C:\Profile\Local\Programs\Ollama",
                "Ollama",
                Purpose::Program,
                Deletability::DoNotDelete,
            ),
            (
                r"C:\Profile\.cache\huggingface\hub",
                "Hugging Face",
                Purpose::DependencyStore,
                Deletability::OfficialToolOnly,
            ),
            (
                r"C:\Profile\.cache\huggingface\hub\models--org--name\snapshots",
                "Hugging Face",
                Purpose::DependencyStore,
                Deletability::DoNotDelete,
            ),
            (
                r"C:\Profile\.cache\huggingface\xet",
                "Hugging Face",
                Purpose::Mixed,
                Deletability::DoNotDelete,
            ),
            (
                r"C:\Profile\Local\ms-playwright",
                "Playwright",
                Purpose::DependencyStore,
                Deletability::OfficialToolOnly,
            ),
            (
                r"C:\Profile\.cache\torch\hub\checkpoints",
                "PyTorch",
                Purpose::DependencyStore,
                Deletability::DoNotDelete,
            ),
            (
                r"C:\Profile\.cache\whisper",
                "OpenAI Whisper",
                Purpose::DependencyStore,
                Deletability::DoNotDelete,
            ),
            (
                r"C:\Profile\.cache\modelscope\hub",
                "ModelScope",
                Purpose::DependencyStore,
                Deletability::DoNotDelete,
            ),
        ] {
            let at = rules.explain(Path::new(path), None);
            assert!(
                at.candidates
                    .iter()
                    .any(|c| normalized_name(&c.name) == normalized_name(owner)),
                "{path}"
            );
            assert_eq!(at.purpose, purpose, "{path}");
            assert_eq!(at.purpose_level, Level::Supported, "{path}");
            assert_eq!(at.classification.deletability, deletability, "{path}");
            assert_eq!(
                at.strategy,
                if deletability == Deletability::OfficialToolOnly {
                    Strategy::OfficialToolOnly
                } else {
                    Strategy::Protected
                },
                "{path}"
            );
            assert!(
                at.classification
                    .precondition
                    .as_deref()
                    .is_some_and(|s| !s.is_empty()),
                "{path}"
            );
        }
        for (path, risk) in [
            (r"C:\Profile\.codex\config.toml", RiskLevel::High),
            (r"C:\Profile\.codex\auth.json", RiskLevel::Critical),
            (r"C:\Profile\.cache\huggingface\token", RiskLevel::Critical),
        ] {
            let at = rules.explain_file(Path::new(path), None);
            assert_eq!(at.purpose, Purpose::Configuration, "{path}");
            assert_eq!(at.classification.risk_level, risk, "{path}");
            assert_eq!(at.classification.deletability, Deletability::DoNotDelete);
        }
        // Descendant names such as Cache and logs must not turn persistent state into cleanup advice.
        for path in [
            r"C:\Profile\.codex\sessions\Cache",
            r"C:\Profile\.codex\archived_sessions\logs",
            r"C:\Profile\.cache\huggingface\xet\Cache",
            r"C:\Profile\.cache\torch\hub\checkpoints\Cache",
            r"C:\Profile\Roaming\Cursor\User\workspaceStorage\Cache",
        ] {
            let at = rules.explain(Path::new(path), None);
            assert_eq!(at.strategy, Strategy::Protected, "{path}");
            assert_eq!(at.classification.deletability, Deletability::DoNotDelete);
        }
        for path in [
            r"C:\Profile\.codex-backup",
            r"C:\Profile\.ollama-old\models",
            r"C:\Profile\.cache\huggingface-copy\hub",
            r"C:\Profile\Local\ms-playwright-other",
        ] {
            let at = rules.explain(Path::new(path), None);
            assert!(
                at.candidates.iter().all(|c| !c.id.starts_with("rule:ai-")),
                "{path}"
            );
        }
        assert_eq!(
            rules
                .explain(
                    Path::new(r"C:\Profile\.cache\huggingface\hub\org\repo\snapshots"),
                    None
                )
                .purpose,
            Purpose::Unknown
        );
        let redirected = rules.explain(Path::new(r"C:\Profile\Local\ms-playwright"), Some(0x400));
        assert_eq!(redirected.strategy, Strategy::Protected);
        assert_eq!(
            redirected.classification.deletability,
            Deletability::DoNotDelete
        );
    }

    #[test]
    fn core_protection_beats_cleanup_rules_and_file_hints() {
        let catalog = catalog();
        let rules = Rules::load(&catalog).unwrap();
        for path in [
            r"C:\Windows",
            r"C:\Windows\System32\DriverStore\Temp",
            r"C:\Windows\WinSxS\logs",
            r"C:\Windows\Installer\Cache",
            r"D:\System Volume Information\tmp",
            r"F:\Windows\Temp",
        ] {
            let at = rules.explain(Path::new(path), None);
            assert_eq!(
                at.classification.system_scope,
                SystemScope::SystemCore,
                "{path}"
            );
            assert_eq!(
                at.classification.deletability,
                Deletability::DoNotDelete,
                "{path}"
            );
            assert_eq!(at.strategy, Strategy::Protected, "{path}");
        }
        let temp = rules.explain(Path::new(r"C:\Windows\Temp"), None);
        assert_eq!(
            temp.classification.deletability,
            Deletability::ConditionalDelete
        );
        assert_eq!(
            rules
                .explain(Path::new(r"C:\Windows\Temp\Cache"), None)
                .classification
                .deletability,
            Deletability::DoNotDelete
        );
        let file = |path| rules.explain_file(Path::new(path), None);
        assert_eq!(
            file(r"C:\hiberfil.sys").classification.system_scope,
            SystemScope::SystemCore
        );
        assert_eq!(
            file(r"C:\Windows\System32\trace.dmp").strategy,
            Strategy::Protected
        );
        let dump = file(r"C:\trace.dmp");
        assert_eq!(dump.purpose_level, Level::Heuristic);
        assert_eq!(dump.classification.junk_class, JunkClass::SuspectedJunk);
        assert_eq!(
            file(r"E:\Vm\ext4.vhdx").classification.deletability,
            Deletability::DoNotDelete
        );
        assert_eq!(
            file(r"C:\Profile\Local\Packages\Linux\LocalState\ext4.vhdx").purpose_level,
            Level::Supported
        );
        assert_eq!(
            file(r"E:\App\history.log").classification.system_scope,
            SystemScope::ThirdParty
        );
        let log = file(r"C:\Profile\Local\npm-cache\_logs\run.log");
        assert!(log.candidates.iter().any(|owner| owner.name == "npm"));
        assert_eq!(log.classification.deletability, Deletability::Unknown);
        assert_eq!(
            file(r"E:\App\desktop.ini").classification.deletability,
            Deletability::DoNotDelete
        );
    }

    #[test]
    fn software_container_ownership_inherits_to_directories_and_files() {
        let mut catalog = catalog();
        catalog
            .roots
            .insert("ProgramFiles".into(), r"C:\Program Files".into());
        catalog
            .roots
            .insert("LocalAppData".into(), r"C:\Profile\AppData\Local".into());
        catalog.roots.insert(
            "RoamingAppData".into(),
            r"C:\Profile\AppData\Roaming".into(),
        );
        catalog.records.push(SoftwareRecord {
            id: "installed:webstorm".into(),
            name: "JetBrains WebStorm".into(),
            publisher: None,
            version: None,
            sources: vec!["fixture".into()],
            installation: None,
            location: None,
        });
        let rules = Rules::load(&catalog).unwrap();
        for (path, expected_name, expected_id, level) in [
            (
                r"C:\Program Files\JetBrains\WebStorm\bin",
                "JetBrains WebStorm",
                "installed:webstorm",
                Level::Supported,
            ),
            (
                r"C:\Profile\AppData\Local\Google\Chrome\User Data\Default\Cache",
                "Google Chrome",
                "path:googlechrome",
                Level::Heuristic,
            ),
            (
                r"C:\Profile\AppData\Roaming\Tencent\WeChat\WeChat Files",
                "Tencent WeChat",
                "path:tencentwechat",
                Level::Heuristic,
            ),
            (
                r"C:\Profile\.cursor\extensions",
                "Cursor",
                "path:cursor",
                Level::Heuristic,
            ),
            (
                r"C:\Program Files\WindowsApps\Microsoft.WindowsTerminal_8wekyb3d8bbwe\bin",
                "Microsoft Windows Terminal",
                "path:microsoftwindowsterminal",
                Level::Heuristic,
            ),
            (
                r"C:\Profile\AppData\Local\Packages\Microsoft.WindowsTerminal_8wekyb3d8bbwe\TempState",
                "Microsoft Windows Terminal",
                "path:microsoftwindowsterminal",
                Level::Heuristic,
            ),
            (
                r"D:\SteamLibrary\steamapps\common\Example Game\bin",
                "Example Game",
                "path:examplegame",
                Level::Heuristic,
            ),
        ] {
            let file = Path::new(path).join("persisted.bin");
            for out in [
                rules.explain(Path::new(path), None),
                rules.explain_file(&file, None),
            ] {
                assert_eq!(out.owner_level, level, "{path}: {:?}", out.candidates);
                assert_eq!(out.candidates[0].name, expected_name);
                assert_eq!(out.candidates[0].id, expected_id);
                assert!(
                    out.evidence
                        .iter()
                        .any(|evidence| evidence.kind == "path_software")
                );
            }
        }
        for noise in [
            r"C:\Program Files\Common Files\Shared",
            r"C:\Profile\AppData\Local\Temp\SquirrelTemp",
            r"C:\Profile\AppData\Local\Microsoft\Windows\Logs",
            r"C:\Profile\AppData\Local\Packages",
            r"C:\Profile\.cache",
        ] {
            let at = rules.explain(Path::new(noise), None);
            assert!(
                !at.candidates
                    .iter()
                    .any(|owner| owner.id.starts_with("path:")),
                "{noise}"
            );
        }
        let inferred = rules.explain(Path::new(r"C:\Profile\.cursor\extensions"), None);
        assert_eq!(
            inferred.classification.system_scope,
            SystemScope::ThirdParty
        );
        assert!(inferred.classification.summary.contains("Cursor"));
    }

    #[test]
    fn custom_matching_respects_component_boundaries_and_system_protection() {
        use crate::settings::Store;
        use serde_json::json;

        let temp = TestDir::new("custom-matching");
        let store = Store::new(temp.0.clone());
        let mut input = json!({
            "id": "segment", "softwareName": "测试软件", "softwareCategory": "utility",
            "matchType": "path_segment", "pattern": "Vendor/Tool", "applyToChildren": false,
            "purpose": "cache", "junkClass": "rebuildable_cache", "deletability": "deletable",
            "riskLevel": "low", "summary": "自定义缓存", "impact": "缓存会重建",
        });
        store
            .save_rule(serde_json::from_value(input.clone()).unwrap())
            .unwrap();
        input["matchType"] = json!("path_prefix");
        input["pattern"] = json!(r"C:\Profile\Local\Google\Chrome\User Data");
        input["id"] = json!("browser");
        store
            .save_rule(serde_json::from_value(input.clone()).unwrap())
            .unwrap();
        input["pattern"] = json!(r"C:\Windows");
        input["id"] = json!("prefix");
        input["applyToChildren"] = json!(true);
        store
            .save_rule(serde_json::from_value(input.clone()).unwrap())
            .unwrap();
        input["id"] = json!("invalid_core");
        input["systemScope"] = json!("system_core");
        assert!(
            store
                .save_rule(serde_json::from_value(input).unwrap())
                .is_err()
        );
        let catalog = catalog();
        let rules =
            Rules::with_custom(Arc::new(catalog), store.custom_rules().unwrap(), true).unwrap();
        let classify = |path: &str| rules.explain(Path::new(path), None);
        assert_eq!(
            classify(r"D:\Work\VENDOR\tool").candidates[0].name,
            "测试软件"
        );
        assert!(classify(r"D:\Work\Vendor\ToolBox").candidates.is_empty());
        assert!(
            rules
                .explain_file(Path::new(r"D:\Work\Vendor\Tool\index.bin"), None)
                .candidates
                .is_empty()
        );
        let protected = classify(r"C:\Windows\System32\Example");
        assert_eq!(protected.candidates[0].name, "测试软件");
        assert_eq!(
            protected.classification.system_scope,
            SystemScope::SystemCore
        );
        assert_eq!(
            protected.classification.deletability,
            Deletability::DoNotDelete
        );
        assert_eq!(protected.strategy, Strategy::Protected);
        assert!(classify(r"C:\WindowsExtra").candidates.is_empty());
        let browser = classify(r"C:\Profile\Local\Google\Chrome\User Data");
        assert_eq!(browser.classification.deletability, Deletability::Deletable);
        assert_eq!(
            browser.classification.software_category,
            SoftwareCategory::Utility
        );
    }

    #[test]
    fn attributes_one_hundred_thousand_paths() {
        let catalog = catalog();
        let rules = Rules::load(&catalog).unwrap();
        let paths: Vec<_> = (0..100_000)
            .map(|n| match n % 4 {
                0 => format!(r"C:\Windows\WinSxS\sample_{n}\Cache"),
                1 => format!(r"C:\Profile\Local\Google\Chrome\User Data\Profile {n}\GPUCache"),
                2 => format!(r"E:\App\module_{n}\node_modules"),
                _ => format!(r"E:\Sandbox\folder_{n}\unmarked"),
            })
            .collect();
        let start = Instant::now();
        let explained = paths
            .iter()
            .filter(|path| {
                !black_box(rules.explain(Path::new(path), None))
                    .evidence
                    .is_empty()
            })
            .count();
        assert_eq!(explained, 75_000);
        let elapsed = start.elapsed();
        eprintln!(
            "100000 directory attributions elapsed_ms={}",
            elapsed.as_millis()
        );
        assert!(elapsed < Duration::from_secs(if cfg!(debug_assertions) { 15 } else { 3 }));
    }

    #[test]
    fn mole_absorbed_rules_preserve_protected_roots_and_classify_caches() {
        let mut catalog = catalog();
        catalog
            .roots
            .insert("ProgramFilesX86".into(), r"C:\Program Files (x86)".into());
        catalog
            .roots
            .insert("ProgramData".into(), r"C:\ProgramData".into());
        let rules = Rules::load(&catalog).unwrap();
        // Protected AI / Dev / Cloud / Mole-protected roots
        for (path, expected_del) in [
            (r"C:\Profile\.claude", Deletability::DoNotDelete),
            (
                r"C:\Profile\.claude\projects\demo\Cache",
                Deletability::DoNotDelete,
            ),
            (r"C:\Profile\Roaming\Trae", Deletability::DoNotDelete),
            (r"C:\Profile\Roaming\GitHub CLI", Deletability::DoNotDelete),
            (
                r"C:\Profile\Local\Google\DriveFS",
                Deletability::DoNotDelete,
            ),
            (r"C:\Profile\.mix\archives", Deletability::DoNotDelete),
            (r"C:\Profile\.stack\snapshots", Deletability::DoNotDelete),
            (
                r"C:\Profile\Local\Packages\MSTeams_8wekyb3d8bbwe\LocalCache\Microsoft\MSTeams\EBWebView",
                Deletability::DoNotDelete,
            ),
            (r"C:\Profile\Local\cursor-agent", Deletability::DoNotDelete),
            (
                r"C:\Profile\Local\Microsoft\MSBuild",
                Deletability::DoNotDelete,
            ),
            (
                r"C:\Program Files (x86)\Steam\appcache",
                Deletability::DoNotDelete,
            ),
            (
                r"C:\Profile\Local\JianyingPro\User Data\Cache",
                Deletability::DoNotDelete,
            ),
            (
                r"C:\Profile\Local\CapCut\User Data\Cache",
                Deletability::DoNotDelete,
            ),
            (
                r"C:\Profile\Local\pypoetry\Cache\virtualenvs\demo",
                Deletability::DoNotDelete,
            ),
            (
                r"C:\Profile\.local\share\containers",
                Deletability::OfficialToolOnly,
            ),
            (
                r"C:\Profile\.local\share\containers\storage",
                Deletability::Unknown,
            ),
        ] {
            let at = rules.explain(Path::new(path), None);
            assert_eq!(at.classification.deletability, expected_del, "{path}");
        }
        // Conditional / Deletable caches, versions & Mole-verified paths
        for (path, expected_del) in [
            (
                r"C:\Profile\.local\share\claude\versions",
                Deletability::ConditionalDelete,
            ),
            (
                r"C:\Profile\.codex\packages\standalone",
                Deletability::ConditionalDelete,
            ),
            (
                r"C:\Profile\Local\copilot\pkg\win32-x64",
                Deletability::ConditionalDelete,
            ),
            (
                r"C:\Profile\Local\cursor-agent\versions",
                Deletability::ConditionalDelete,
            ),
            (
                r"C:\Profile\Roaming\Trae\Cache",
                Deletability::ConditionalDelete,
            ),
            (
                r"C:\Profile\Roaming\Qoder\CachedData",
                Deletability::ConditionalDelete,
            ),
            (
                r"C:\Profile\Roaming\t3code-v2\Partitions\t3code-preview-1\Cache",
                Deletability::ConditionalDelete,
            ),
            (
                r"C:\Profile\Local\Zed\cache",
                Deletability::ConditionalDelete,
            ),
            (
                r"C:\Profile\Local\Microsoft\TypeScript",
                Deletability::ConditionalDelete,
            ),
            (
                r"C:\Profile\Local\Microsoft\vscode-cpptools",
                Deletability::ConditionalDelete,
            ),
            (
                r"C:\Profile\Local\node-gyp\Cache",
                Deletability::ConditionalDelete,
            ),
            (
                r"C:\Profile\Local\electron\Cache",
                Deletability::ConditionalDelete,
            ),
            (r"C:\Profile\.pytest_cache", Deletability::Deletable),
            (
                r"C:\Profile\Local\pypoetry\Cache\artifacts",
                Deletability::ConditionalDelete,
            ),
            (
                r"C:\Profile\.cargo\registry\cache",
                Deletability::ConditionalDelete,
            ),
            (
                r"C:\Profile\.rustup\downloads",
                Deletability::ConditionalDelete,
            ),
            (
                r"C:\Profile\go\pkg\mod\cache",
                Deletability::ConditionalDelete,
            ),
            (
                r"C:\Profile\Local\Google\Chrome Beta\User Data\Default\Cache",
                Deletability::ConditionalDelete,
            ),
            (
                r"C:\Profile\Local\Microsoft\Office\16.0\Wef",
                Deletability::DoNotDelete,
            ),
            (
                r"C:\Profile\Local\SquirrelTemp",
                Deletability::ConditionalDelete,
            ),
            (
                r"C:\Profile\Local\Microsoft\DirectX Shader Cache",
                Deletability::ConditionalDelete,
            ),
            (
                r"C:\Profile\Local\VulkanCache",
                Deletability::ConditionalDelete,
            ),
            (r"C:\NVIDIA\DisplayDriver", Deletability::ConditionalDelete),
            (
                r"C:\Profile\Local\Microsoft\Windows\WER\ReportArchive",
                Deletability::ConditionalDelete,
            ),
            (
                r"C:\Profile\Local\Packages\MSTeams_8wekyb3d8bbwe\LocalCache\Microsoft\MSTeams\EBWebView\Default\Cache",
                Deletability::ConditionalDelete,
            ),
            (
                r"C:\Profile\Local\Steam\htmlcache",
                Deletability::DoNotDelete,
            ),
            (
                r"C:\Profile\Local\JianyingPro\User Data\CEF\Cache\Cache",
                Deletability::ConditionalDelete,
            ),
            (
                r"C:\Profile\Roaming\discordptb\Code Cache",
                Deletability::ConditionalDelete,
            ),
            (
                r"C:\Profile\Roaming\vesktop\sessionData\GPUCache",
                Deletability::ConditionalDelete,
            ),
        ] {
            let at = rules.explain(Path::new(path), None);
            assert_eq!(at.classification.deletability, expected_del, "{path}");
        }
    }
}
