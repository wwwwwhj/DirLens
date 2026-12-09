use crate::{
    model::*,
    software::{Catalog, SoftwareRecord},
};
use serde::Deserialize;
use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    path::{Component, Path},
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RuleFile {
    schema_version: u32,
    rule_version: String,
    platform: String,
    rules: Vec<Rule>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Rule {
    id: String,
    root: String,
    parts: Vec<String>,
    mode: Mode,
    #[serde(default)]
    file: bool,
    #[serde(default)]
    windows_cleanup: bool,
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
#[derive(Clone, Copy, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
enum Mode {
    Exact,
    Wildcard,
    Prefix,
}
const BUILTIN: &str = include_str!("../../rules/builtin.json");
const ROOTS: &[&str] = &[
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
    "Panther",
    "DumpStack.log.tmp",
];

fn parse_rules() -> Result<RuleFile> {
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
            || (rule.mode == Mode::Wildcard) != rule.parts.iter().any(|p| p == "*")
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

#[derive(Default)]
struct Trie<'a> {
    children: HashMap<String, Self>,
    wildcard: Option<Box<Self>>,
    rules: Vec<Rule>,
    software: Vec<&'a SoftwareRecord>,
}
impl<'a> Trie<'a> {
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
        matches: &mut Matches<'r, 'a>,
    ) {
        for rule in &self.rules {
            let leaf = parts.is_empty() && rule.file == files;
            let file_parent = files && parts.len() == 1 && !rule.file;
            if leaf || file_parent || rule.mode == Mode::Prefix {
                matches.add(rule, rank, leaf);
            }
        }
        if !self.software.is_empty() {
            matches.software = Some((&self.software, parts.is_empty() && !files));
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
struct Matches<'r, 'a> {
    leaf: Option<Hit<'r>>,
    context: Option<Hit<'r>>,
    protection: Option<Hit<'r>>,
    software: Option<(&'r [&'a SoftwareRecord], bool)>,
}
impl<'r> Matches<'r, '_> {
    fn add(&mut self, rule: &'r Rule, rank: Rank, leaf: bool) {
        let slot = if leaf {
            &mut self.leaf
        } else {
            &mut self.context
        };
        if slot.is_none_or(|(old, previous)| {
            (rank, rule.mode != Mode::Prefix) > (old, previous.mode != Mode::Prefix)
        }) {
            *slot = Some((rank, rule));
        }
        if rule.system_scope == SystemScope::SystemCore
            && self.protection.is_none_or(|(old, _)| rank > old)
        {
            self.protection = Some((rank, rule));
        }
    }
}

pub struct Rules<'a> {
    version: String,
    observed: u64,
    absolute: Trie<'a>,
    drive: Trie<'a>,
    names: HashMap<String, Vec<&'a SoftwareRecord>>,
}
impl<'a> Rules<'a> {
    pub fn load(catalog: &'a Catalog) -> Result<Self> {
        let file = parse_rules()?;
        let mut result = Self {
            version: file.rule_version,
            observed: catalog.observed,
            absolute: Trie::default(),
            drive: Trie::default(),
            names: HashMap::new(),
        };
        for rule in file.rules {
            let mut node = if rule.root == "DriveRoot" {
                &mut result.drive
            } else if let Some(path) = catalog.roots.get(&rule.root) {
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
        for record in &catalog.records {
            if let Some(location) = &record.location {
                result.absolute.insert(location).software.push(record);
            }
            if record.name.chars().count() >= 4 {
                result
                    .names
                    .entry(record.name.to_lowercase())
                    .or_default()
                    .push(record);
            }
        }
        Ok(result)
    }

    pub fn explain(&self, path: &Path, attributes: Option<u32>) -> Attribution {
        self.classify(path, attributes, false)
    }
    pub fn explain_file(&self, path: &Path, attributes: Option<u32>) -> Attribution {
        self.classify(path, attributes, true)
    }
    fn classify(&self, path: &Path, attributes: Option<u32>, file: bool) -> Attribution {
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
        let mut matches = Matches::default();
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
        let mut out = Attribution::default();
        if let Some(rule) = subject {
            out.purpose_level = Level::Supported;
            out.purpose = if explicit {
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
                precondition: explicit.then(|| rule.precondition.clone()).flatten(),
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
            let level = if exact && attributes.is_some() && !special {
                Level::StrongEvidence
            } else {
                Level::Supported
            };
            for record in records.iter().take(8) {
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
                        "位于已登记的软件安装位置。",
                        &scope,
                    ));
                }
            }
            if out.classification.summary.is_empty() {
                out.classification.summary = "位于已登记的软件安装位置，具体用途需核对。".into();
                out.classification.impact = "移除可能使应用无法运行或丢失其本地数据。".into();
            }
        }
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
                for record in records.iter().take(6) {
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
                } else if out.strategy != Strategy::Protected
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
        if out.classification.summary.is_empty() {
            out.classification.summary = "现有路径证据不足以判断具体用途。".into();
            out.classification.impact = "删除影响待评估，可能丢失数据或影响应用。".into();
            out.classification.risk_level = RiskLevel::Medium;
        }
        for level in [Level::StrongEvidence, Level::Supported, Level::Heuristic] {
            let mut names = out
                .candidates
                .iter()
                .filter(|candidate| candidate.level == level)
                .map(|c| &c.name);
            if let Some(first) = names.next() {
                out.owner_level = if level != Level::Heuristic
                    && names.any(|name| !name.eq_ignore_ascii_case(first))
                {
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
        out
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
            observed: self.observed,
            explanation: explanation.into(),
            scope: scope.into(),
        }
    }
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
        assert_eq!(at.classification.deletability, Deletability::Deletable);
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
}
