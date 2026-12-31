//! 补充规则区分明确的文件命中与保留线索。动态映射仅来自编译时内置表，脚本不参与运行时扫描。
use super::{CleanupScan, Connection, HashMap, HashSet, Path, Rules, review, under_link};
use crate::{db, model::*, ownership, software};
use regex::{Regex, RegexBuilder};
use rusqlite::params;
use serde::Deserialize;
use std::{collections::BTreeMap, path::PathBuf, rc::Rc, sync::OnceLock};
pub(super) mod diskacc;
mod settings;

#[derive(Deserialize)]
struct Table {
    products: HashMap<String, Product>,
    #[serde(deserialize_with = "by_location")]
    rules: Vec<Rule>,
}

// 实时清理复用位置映射和检测条件，无需把旧快照的整张扩展规则表常驻内存。
#[derive(Deserialize)]
struct Lookups {
    selectors: HashMap<String, Selector>,
    checks: HashMap<String, SoftwareCheck>,
}

fn lookups() -> Result<&'static Lookups> {
    static LOOKUPS: OnceLock<Result<Lookups>> = OnceLock::new();
    LOOKUPS
        .get_or_init(|| {
            serde_json::from_str(include_str!("../../../rules/cleanup/retention.json"))
                .map_err(|e| Error::new("rules", e.to_string()))
        })
        .as_ref()
        .map_err(Clone::clone)
}
#[derive(Deserialize)]
struct SoftwareCheck {
    keys: Vec<[String; 3]>,
    probes: Vec<Rule>,
}
#[derive(Deserialize)]
struct Product {
    keys: Vec<[String; 2]>,
    processes: Vec<String>,
}
#[derive(Default, Deserialize)]
#[serde(default)]
struct Selector {
    kind: String,
    args: Vec<String>,
    up: usize,
    base: String,
    file: Vec<String>,
    exact: bool,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Rule {
    base: String,
    parts: Vec<String>,
    depth: u8,
    systems: String,
    mask: String,
    exclude: String,
    regular: String,
    minutes: u32,
    within: u32,
    hint: String,
    residue: String,
    check: String,
    optional: bool,
    shallow: bool,
    older: Option<Older>,
    platform_versions: bool,
    registered: Vec<String>,
    version_guard: Vec<String>,
    companion: String,
    manifests: Vec<String>,
    outside: bool,
    snapshot: bool,
    minimum: u64,
    drives: String,
    archive: bool,
    follow: Vec<Rule>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Older {
    prefix: String,
    current: String,
    marker: String,
    pending: String,
    skip: String,
    letters: bool,
    platform: bool,
}

fn version(name: &str, spec: &Older, directory: bool) -> Option<[u32; 4]> {
    let mut name = if directory {
        name.strip_prefix(&spec.prefix)?
    } else {
        name
    };
    if spec.letters {
        let numeric = name.trim_end_matches(|c: char| c.is_ascii_alphabetic());
        if directory && name == numeric {
            return None;
        }
        name = numeric;
    }
    if spec.platform {
        name = name.strip_suffix("-0").unwrap_or(name);
    }
    let mut numbers = [0; 4];
    let mut count = 0;
    for field in name.split('.') {
        if !field.bytes().all(|c| c.is_ascii_digit()) {
            return None;
        }
        *numbers.get_mut(count)? = field.parse().ok()?;
        count += 1;
    }
    (count >= 3 || spec.prefix == "battle.net.").then_some(numbers)
}

// 位置是规则组的唯一入口，快照中只保存本版表的下标，使用有序映射保持下标稳定。
fn by_location<'de, D: serde::Deserializer<'de>>(
    input: D,
) -> std::result::Result<Vec<Rule>, D::Error> {
    let groups = BTreeMap::<String, Vec<Rule>>::deserialize(input)?;
    let mut rules = Vec::new();
    for (base, mut group) in groups {
        for rule in &mut group {
            rule.base.clone_from(&base);
        }
        rules.append(&mut group);
    }
    Ok(rules)
}

fn table() -> Result<&'static Table> {
    static TABLE: OnceLock<std::result::Result<Table, String>> = OnceLock::new();
    TABLE
        .get_or_init(|| {
            serde_json::from_str(include_str!("../../../rules/cleanup/retention.json"))
                .map_err(|e| e.to_string())
        })
        .as_ref()
        .map_err(|e| Error::new("rules", e))
}

fn regex(pattern: &str) -> Result<Regex> {
    RegexBuilder::new(pattern)
        .case_insensitive(true)
        .size_limit(16 << 20)
        .build()
        .map_err(|e| Error::new("rules", format!("保留规则表达式无效：{e}")))
}

fn directory_pattern(part: &str) -> Result<Regex> {
    match part.strip_prefix('!') {
        Some(negative) => regex(negative),
        None => regex(&format!(r"\A(?:{})\z", &part[1..])),
    }
}

fn masks(text: &str) -> Result<Regex> {
    let patterns = text
        .split(';')
        .filter(|v| !v.is_empty())
        .map(|mask| {
            if mask == "*.*" {
                return ".*".to_owned();
            }
            regex::escape(mask).replace(r"\*", ".*").replace(r"\?", ".")
        })
        .collect::<Vec<_>>();
    regex(&format!(r"\A(?:{})\z", patterns.join("|")))
}

pub(super) struct Filter {
    rule: &'static Rule,
    include: Regex,
    exact: Option<HashSet<String>>,
    exclude: Option<Regex>,
    regular: Option<Regex>,
    evidence: Option<String>,
}
impl Filter {
    fn new(rule: &'static Rule) -> Result<Self> {
        Ok(Self {
            rule,
            evidence: None,
            include: masks(&rule.mask)?,
            exact: None,
            exclude: (!rule.exclude.is_empty())
                .then(|| masks(&rule.exclude))
                .transpose()?,
            regular: (!rule.regular.is_empty())
                .then(|| directory_pattern(&rule.regular))
                .transpose()?,
        })
    }
    fn matches(&self, name: &str, age: Option<u64>) -> bool {
        (self.rule.check.is_empty() || self.evidence.is_some())
            && (self.rule.minutes == 0
                || age.is_some_and(|n| n / 60_000 >= self.rule.minutes.into()))
            && (self.rule.within == 0 || age.is_some_and(|n| n / 60_000 < self.rule.within.into()))
            && self.covers(name)
            && !self.exclude.as_ref().is_some_and(|r| r.is_match(name))
            && self
                .regular
                .as_ref()
                .is_none_or(|r| r.is_match(name) != self.rule.regular.starts_with('!'))
    }

    fn restricted(&self) -> bool {
        self.rule.minutes != 0
            || self.rule.within != 0
            || !self.rule.hint.is_empty()
            || self.exclude.is_some()
            || !self.rule.check.is_empty()
            || !self.rule.residue.is_empty()
    }

    fn covers(&self, name: &str) -> bool {
        self.include.is_match(name)
            && self
                .exact
                .as_ref()
                .is_none_or(|names| names.contains(name) != self.rule.outside)
    }

    fn permits_candidate(&self, name: &str, age: Option<u64>) -> bool {
        !self.restricted()
            || !self.covers(name)
            || (self.rule.check.is_empty()
                && self.rule.hint.is_empty()
                && self.rule.residue.is_empty()
                && self.matches(name, age))
    }
}

type Probe<'a> = dyn Fn(&Path, &Filter) -> Result<bool> + 'a;

#[derive(Clone, Copy)]
enum Source<'a> {
    Stored(&'a review::ScanPaths<'a>),
    Live(&'a diskacc::stream::Directories),
}

impl<'a> Source<'a> {
    fn stored(self) -> Result<&'a review::ScanPaths<'a>> {
        match self {
            Self::Stored(lookup) => Ok(lookup),
            Self::Live(_) => Err(Error::new("rules", "刷新规则需要完整快照，无法直接匹配")),
        }
    }

    fn id(self, key: &str) -> Result<Option<i64>> {
        match self {
            Self::Stored(lookup) => Ok(lookup.ids(key)?.first().copied()),
            Self::Live(dirs) => Ok(dirs.find(key).map(|i| i as i64)),
        }
    }
}

struct Resolver<'a> {
    probe: Option<&'a Probe<'a>>,
    source: Source<'a>,
    snapshot: &'a Snapshot,
    rules: &'a Rules,
    collecting: bool,
    roots: HashMap<(String, bool), Vec<PathBuf>>,
    patterns: HashMap<String, Regex>,
    children: HashMap<PathBuf, Vec<String>>,
    links: &'a HashSet<String>,
    special: u32,
}

impl<'a> Resolver<'a> {
    fn new(
        lookup: &'a review::ScanPaths<'a>,
        rules: &'a Rules,
        links: &'a HashSet<String>,
        special: u32,
    ) -> Self {
        Self::from_source(
            Source::Stored(lookup),
            lookup.snapshot,
            rules,
            links,
            special,
        )
    }

    fn from_source(
        source: Source<'a>,
        snapshot: &'a Snapshot,
        rules: &'a Rules,
        links: &'a HashSet<String>,
        special: u32,
    ) -> Self {
        Self {
            source,
            probe: None,
            snapshot,
            rules,
            links,
            special,
            collecting: false,
            roots: HashMap::new(),
            children: HashMap::new(),
            patterns: HashMap::new(),
        }
    }

    fn check(&mut self, key: &str) -> Result<Option<&'static str>> {
        if self.snapshot.require_current().is_err() {
            return Ok(None);
        }
        match key {
            "windowsUpdate" if self.collecting => {
                return Ok(software::cleanup::updates_idle()
                    .then_some("采集时更新安装器空闲且无待重启更新"));
            }
            "camsvc" | "DoSvc" if self.collecting => {
                return Ok(software::cleanup::service_stopped(key)
                    .then_some("采集时服务已停止，仅核对索引"));
            }
            // 卸载分支先核对历史登记、现有登记和进程，不能再要求当前已安装。
            "residue" if self.collecting => return Ok(Some("登记变化")),
            _ => {}
        }
        let Some(check) = lookups()?.checks.get(key) else {
            return Ok(None);
        };
        let catalog = self.rules.scan_catalog();
        if self.collecting
            && catalog
                .records
                .iter()
                .any(|r| r.name.eq_ignore_ascii_case(key))
        {
            return Ok(Some("采集时安装登记"));
        }
        if self.collecting {
            for [key, expr, field] in &check.keys {
                let pattern = (!expr.is_empty())
                    .then(|| directory_pattern(expr))
                    .transpose()?;
                if software::cleanup::has_value(key, pattern.as_ref(), field) {
                    return Ok(Some("登记字段存在"));
                }
            }
        }
        // 部分检测项仅依赖目录或文件。它们只证明布局吻合，不能证明软件已安装。
        for probe in &check.probes {
            for path in self.resolve(&probe.base, &probe.parts, 0)? {
                let search = path.to_string_lossy().to_lowercase();
                if under_link(&search, self.links) {
                    continue;
                }
                if let Source::Live(dirs) = self.source {
                    if !dirs.allowed(&search, self.special) {
                        continue;
                    }
                    if probe.mask.is_empty() {
                        return Ok(Some("目录检测通过"));
                    }
                    if let Some(matches) = self.probe
                        && matches(&path, &Filter::new(probe)?)?
                    {
                        return Ok(Some("文件检测通过"));
                    }
                    continue;
                }
                let conn = self.source.stored()?.conn;
                let mut dirs = conn.prepare_cached(
                    "SELECT id FROM directory WHERE snapshot=?1 AND search=?2
                     AND substr(search,-16)=substr(?2,-16) AND attrs & ?3=0 LIMIT 1",
                )?;
                let mut rows = dirs.query(params![self.snapshot.id, search, self.special])?;
                let Some(row) = rows.next()? else {
                    continue;
                };
                if probe.mask.is_empty() {
                    return Ok(Some("目录检测通过"));
                }
                let filter = Filter::new(probe)?;
                let mut files = conn.prepare_cached(
                    "SELECT name FROM file WHERE snapshot=?1 AND parent_id=?2 AND attrs & ?3=0",
                )?;
                let mut hits = files.query(params![
                    self.snapshot.id,
                    row.get::<_, i64>(0)?,
                    self.special
                ])?;
                while let Some(hit) = hits.next()? {
                    let name: String = hit.get(0)?;
                    if valid_path_segment(&name) && filter.matches(&name, None) {
                        return Ok(Some("文件检测通过"));
                    }
                }
            }
        }
        Ok(None)
    }

    fn base(&mut self, key: &str, level: usize, component: bool) -> Result<Vec<PathBuf>> {
        let cache_key = (key.to_owned(), component);
        if let Some(paths) = self.roots.get(&cache_key) {
            return Ok(paths.clone());
        }
        let info = self.snapshot;
        let catalog = self.rules.scan_catalog();
        let mut paths = Vec::new();
        if let Some(s) = lookups()?.selectors.get(key) {
            if !self.collecting
                || level > 8
                || catalog.observed == 0
                || info.require_current().is_err()
            {
                return Ok(paths);
            }
            if s.kind == "reg" {
                let pattern = (!s.args[2].is_empty())
                    .then(|| directory_pattern(&s.args[2]))
                    .transpose()?;
                paths = software::cleanup::locations(
                    catalog,
                    &s.args[0],
                    &s.args[1],
                    pattern.as_ref(),
                    s.up,
                    component,
                );
            } else if s.kind == "alternatives" {
                for alias in &s.args {
                    paths.extend(self.base(alias, level + 1, component)?);
                }
            } else {
                let files = self.resolve(&s.base, &s.file, level + 1)?;
                // 异常数量的配置目录不应导致无界的数据库读取。
                if s.exact && files.len() > 64 {
                    return Ok(paths);
                }
                for file in files {
                    paths.extend(self.read_settings(&file, s, component)?);
                }
            }
        } else {
            let base = match key {
                "@profile_file" if component => self
                    .rules
                    .scan_root("UserProfile")
                    .and_then(|p| p.file_name()?.to_str())
                    .map(|name| PathBuf::from(format!("{name}.xml"))),
                "@username" if component && self.collecting => {
                    std::env::var_os("USERNAME").map(PathBuf::from)
                }
                "SystemDrive" => self
                    .rules
                    .scan_root("Windows")
                    .and_then(Path::parent)
                    .map(Path::to_owned),
                "DriveRoot" => Some(PathBuf::from(&info.scope)),
                "C:" => Some(PathBuf::from(r"C:\")),
                "Common" => self
                    .rules
                    .scan_root("ProgramFiles")
                    .map(|p| p.join("Common Files")),
                "CommonX86" => self
                    .rules
                    .scan_root("ProgramFilesX86")
                    .map(|p| p.join("Common Files")),
                "Duba" => catalog
                    .records
                    .iter()
                    .find(|r| matches!(r.name.as_str(), "金山毒霸" | "Kingsoft Internet Security"))
                    .and_then(|r| r.location.clone()),
                _ => self.rules.scan_root(key).map(Path::to_owned),
            };
            paths.extend(base);
        }
        if component {
            paths.retain(|p| p.to_str().is_some_and(valid_path_segment));
        } else {
            let dump = lookups()?
                .selectors
                .get(key)
                .is_some_and(|s| s.kind == "reg" && s.args[1] == "DumpFile");
            paths.retain(|p| {
                p.to_str().is_some_and(valid_absolute_path)
                    && (!key.starts_with('@')
                        || (p.parent().is_some()
                            && !catalog.roots.iter().any(|(k, r)| {
                                !(dump && k == "Windows") && software::path_matches(p, r, false)
                            })))
            });
        }
        paths.sort_unstable();
        paths.dedup();
        self.roots.insert(cache_key, paths.clone());
        Ok(paths)
    }

    fn has_file(&self, path: &Path, name: &str) -> Result<bool> {
        let file = path.join(name);
        let (Some(path), Some(name)) = (file.parent(), file.file_name().and_then(|n| n.to_str()))
        else {
            return Ok(false);
        };
        if under_link(&path.to_string_lossy().to_lowercase(), self.links) {
            return Ok(false);
        }
        let mut query = self.source.stored()?.conn.prepare_cached(
            "SELECT 1 FROM directory d JOIN file f ON f.snapshot=d.snapshot AND f.parent_id=d.id
             WHERE d.snapshot=?1 AND d.search=?2 AND substr(d.search,-16)=substr(?2,-16)
             AND f.name=?3 COLLATE NOCASE LIMIT 1",
        )?;
        Ok(query.exists(params![
            self.snapshot.id,
            path.to_string_lossy().to_lowercase(),
            name
        ])?)
    }

    fn older(&mut self, paths: Vec<PathBuf>, spec: &Older) -> Result<Vec<PathBuf>> {
        if paths.is_empty() {
            return Ok(paths);
        }
        // 专用组件没有登记版本时只比较同一父目录。登记存在时必须能在快照中找到该版本。
        let active = if spec.current.is_empty() {
            None
        } else {
            let values = self.base(&spec.current, 0, true)?;
            let [value] = values.as_slice() else {
                return Ok(vec![]);
            };
            let Some(number) = value.to_str().and_then(|s| version(s, spec, false)) else {
                return Ok(vec![]);
            };
            Some(number)
        };
        let mut groups = BTreeMap::<PathBuf, Vec<_>>::new();
        for path in paths {
            if under_link(&path.to_string_lossy().to_lowercase(), self.links) {
                continue;
            }
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if let Some(number) = version(&name.to_ascii_lowercase(), spec, true) {
                groups
                    .entry(path.parent().unwrap().to_owned())
                    .or_default()
                    .push((number, path));
            }
        }
        let mut found = vec![];
        for (parent, entries) in groups {
            if entries.len() < 2
                || (!spec.pending.is_empty() && self.has_file(&parent, &spec.pending)?)
            {
                continue;
            }
            let limit = active.unwrap_or_else(|| entries.iter().map(|e| e.0).max().unwrap());
            if !entries.iter().any(|e| e.0 == limit) {
                continue;
            }
            for (number, path) in entries {
                if number < limit
                    && (spec.marker.is_empty() || self.has_file(&path, &spec.marker)?)
                {
                    found.push(path);
                }
            }
        }
        Ok(found)
    }

    fn resolve(&mut self, base: &str, parts: &[String], level: usize) -> Result<Vec<PathBuf>> {
        let mut paths = self.base(base, level, false)?;
        // 配置可以指向其他卷，展开路径、枚举通配符和版本比较必须在目标快照上进行。
        paths.retain(|p| in_scope(&self.snapshot.scope, p));
        for part in parts {
            if paths.is_empty() {
                break;
            }
            if matches!(part.as_str(), "@username" | "@profile_file")
                || lookups()?.selectors.contains_key(part)
            {
                let names = self.base(part, level + 1, true)?;
                paths = paths
                    .iter()
                    .flat_map(|p| names.iter().map(move |name| p.join(name)))
                    .collect();
                continue;
            }
            if !part.starts_with(['=', '!']) {
                if !valid_path_segment(part) {
                    return Ok(Vec::new());
                }
                for path in &mut paths {
                    path.push(part);
                }
                continue;
            }
            let mut found = Vec::new();
            for path in paths {
                let search = path.to_string_lossy().to_lowercase();
                if under_link(&search, self.links) {
                    continue;
                }
                if !self.children.contains_key(&path) {
                    let mut names = Vec::new();
                    if let Source::Live(dirs) = self.source {
                        names = dirs.children(&search);
                    } else if path.parent().is_none() {
                        let mut stmt = self.source.stored()?.conn.prepare_cached(
                            "SELECT name FROM directory WHERE snapshot=?1 AND parent_id IS NULL AND search=?2||lower(name)")?;
                        let mut rows = stmt.query(params![self.snapshot.id, search])?;
                        while let Some(row) = rows.next()? {
                            names.push(row.get(0)?);
                        }
                    } else {
                        self.source.stored()?.each_child(&search, |name| {
                            names.push(name);
                            Ok(())
                        })?;
                    }
                    self.children.insert(path.clone(), names);
                }
                let names = &self.children[&path];
                // 多数内置位置不在当前快照中，没有子目录就不必编译表达式。
                if names.is_empty() {
                    continue;
                }
                if !self.patterns.contains_key(part) {
                    self.patterns.insert(part.clone(), directory_pattern(part)?);
                }
                let expression = &self.patterns[part];
                for name in names {
                    if valid_path_segment(name)
                        && expression.is_match(name) != part.starts_with('!')
                    {
                        found.push(path.join(name));
                    }
                }
            }
            paths = found;
        }
        Ok(paths)
    }
}

fn applicable(rule: &Rule, os: Option<&str>, scope: &str) -> bool {
    if !rule.drives.is_empty()
        && !rule
            .drives
            .chars()
            .any(|c| scope.eq_ignore_ascii_case(&format!("{c}:\\")))
    {
        return false;
    }
    rule.systems.is_empty()
        || os.map_or_else(
            || {
                ["win10", "win11"]
                    .iter()
                    .all(|s| rule.systems.split('|').any(|v| &v == s))
            },
            |os| rule.systems.split('|').any(|v| v == os),
        )
}

fn missing_products(conn: &Connection, info: &Snapshot, rules: &Rules) -> Result<HashSet<String>> {
    let catalog = rules.scan_catalog();
    let mut missing = HashSet::new();
    if catalog.incomplete || catalog.observed == 0 || info.require_current().is_err() {
        return Ok(missing);
    }
    let Some(before) = db::snapshots(conn, &info.scope)?.into_iter().find(|s| {
        s.id < info.id
            && s.state == "complete"
            && s.volume_id == info.volume_id
            && s.source == info.source
    }) else {
        return Ok(missing);
    };
    let previous = db::snapshot_registered_products(conn, before.id);
    db::files::bind(conn, info.id)?;
    // 历史卷可能已离线。缺失登记证据时不展示残留线索。
    missing.extend(previous.unwrap_or_default());
    for record in &catalog.records {
        if let Some((id, _)) = ownership::identity(&record.id, &record.name) {
            missing.remove(&id);
        }
    }
    let mut products = HashMap::new();
    let mut executables = BTreeMap::<&str, Vec<String>>::new();
    for (soft, product) in &table()?.products {
        let Some((id, _)) = ownership::identity("local:cleanup", soft) else {
            continue;
        };
        if !missing.contains(&id)
            || product.keys.is_empty()
            || product.processes.iter().any(|name| !name.ends_with(".exe"))
        {
            continue;
        }
        let mut absent = true;
        for [key, expr] in &product.keys {
            let pattern = (!expr.is_empty())
                .then(|| directory_pattern(expr))
                .transpose()?;
            if !software::cleanup::absent(key, pattern.as_ref()) {
                absent = false;
                break;
            }
        }
        if absent {
            for name in &product.processes {
                executables.entry(name).or_default().push(id.clone());
            }
            products.insert(soft.clone(), id);
        }
    }
    if !products.is_empty() {
        let hints = software::residue_hints_with_names(&missing, &executables);
        products.retain(|_, id| {
            !hints.incomplete && !hints.processes.contains(id) && !hints.services.contains(id)
        });
    }
    Ok(products.into_keys().collect())
}

pub(super) type Targets = BTreeMap<String, Vec<Rc<Filter>>>;

// 卷根在索引里没有目录行，直接文件的 parent_id 为 NULL。
pub(super) fn volume(info: &Snapshot, rules: &Rules) -> Directory {
    Directory {
        id: 0,
        name: info.scope.clone(),
        path: info.scope.clone(),
        attribution: rules.explain(Path::new(&info.scope), None),
        bytes: None,
        attributes: None,
        modified: None,
        parent_id: None,
        parent_bytes: None,
        has_children: true,
        size_state: "unknown",
        path_evidence: false,
    }
}

// 只保存已在该版快照中核实的目录、任务文件名和条件结果，复核时不回读应用数据。
type Bindings = BTreeMap<String, Vec<(usize, Option<HashSet<String>>)>>;

#[derive(Default, serde::Serialize, Deserialize)]
struct Evidence {
    os: Option<String>,
    #[serde(default)]
    edge_core: Option<PathBuf>,
    #[serde(default)]
    wechat_install: Option<(PathBuf, String)>,
    #[serde(default)]
    chat: BTreeMap<String, PathBuf>,
    history: bool,
    bindings: Bindings,
    checks: HashMap<String, String>,
    #[serde(default)]
    linked: Vec<LinkedVolume>,
}

#[derive(serde::Serialize, Deserialize)]
struct LinkedVolume {
    id: i64,
    revision: u32,
    volume_id: String,
    bindings: Bindings,
}

impl Rule {
    fn dynamic(&self) -> bool {
        self.base.starts_with('@')
            || self.base == "Duba"
            || self
                .parts
                .iter()
                .any(|p| p.starts_with('@') && p != "@profile_file")
            || self.older.as_ref().is_some_and(|o| !o.current.is_empty())
            || !self.residue.is_empty()
            || !self.registered.is_empty()
            || !self.manifests.is_empty()
            || !self.version_guard.is_empty()
    }
}

pub(super) fn cache_key() -> &'static str {
    use std::hash::{DefaultHasher, Hash, Hasher};
    static KEY: OnceLock<String> = OnceLock::new();
    KEY.get_or_init(|| {
        // 条件在编译表中的位置会随版本变化，不能跨表复用下标。
        let mut hash = DefaultHasher::new();
        include_str!("../../../rules/cleanup/retention.json").hash(&mut hash);
        format!("cleanup-v1-{}", hash.finish())
    })
}

fn resolve_roots(
    resolver: &mut Resolver<'_>,
    os: Option<&str>,
    roots: &mut Bindings,
    mut approved: Option<&mut Vec<usize>>,
) -> Result<()> {
    let (info, rules) = (resolver.snapshot, resolver.rules);
    let missing = if resolver.collecting {
        missing_products(resolver.source.stored()?.conn, info, rules)?
    } else {
        HashSet::new()
    };
    for (index, rule) in table()?.rules.iter().enumerate() {
        if !applicable(rule, os, &info.scope) || rule.dynamic() != resolver.collecting {
            continue;
        }
        if !rule.residue.is_empty() && !missing.contains(&rule.residue) {
            continue;
        }
        if !rule.registered.is_empty()
            && (rules.scan_catalog().observed == 0
                || info.require_current().is_err()
                || !rule
                    .registered
                    .iter()
                    .any(|k| software::cleanup::registered(k)))
        {
            continue;
        }
        if !rule.version_guard.is_empty() {
            let mut versions = vec![];
            for key in &rule.version_guard {
                versions.extend(resolver.base(key, 0, true)?);
            }
            // 优酷这个版本的缓存布局与其他版本不同。
            if versions.is_empty() || versions.iter().any(|v| v == Path::new("8.0.0.7060")) {
                continue;
            }
        }
        if let Some(indices) = approved.as_mut()
            && rule.residue.is_empty()
        {
            indices.push(index);
        }
        bind_rule(resolver, roots, index, rule)?;
    }
    Ok(())
}

fn bind_rule(
    resolver: &mut Resolver<'_>,
    roots: &mut Bindings,
    index: usize,
    rule: &Rule,
) -> Result<()> {
    let links = resolver.links;
    let mut paths = resolver.resolve(&rule.base, &rule.parts, 0)?;
    if let Some(spec) = &rule.older {
        if paths.is_empty()
            && resolver.collecting
            && !spec.current.is_empty()
            && resolver
                .roots
                .get(&(rule.base.clone(), false))
                .is_some_and(|p| !p.is_empty())
        {
            resolver.base(&spec.current, 0, true)?;
        }
        paths = resolver.older(paths, spec)?;
    }
    if lookups()?
        .selectors
        .get(&rule.base)
        .is_some_and(|s| s.exact)
    {
        // 数据库只证明具体文件名。禁止把同目录下同后缀的其他文件一并纳入。
        let mut grouped = HashMap::<String, HashSet<String>>::new();
        for path in paths {
            let (Some(parent), Some(name)) =
                (path.parent(), path.file_name().and_then(|n| n.to_str()))
            else {
                continue;
            };
            let parent = parent.to_string_lossy().to_lowercase();
            if valid_path_segment(name) && !under_link(&parent, links) {
                grouped
                    .entry(parent)
                    .or_default()
                    .insert(name.to_lowercase());
            }
        }
        for (parent, names) in grouped {
            roots.entry(parent).or_default().push((index, Some(names)));
        }
    } else {
        for path in paths {
            let path = path.to_string_lossy().to_lowercase();
            if !under_link(&path, links) {
                roots.entry(path).or_default().push((index, None));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
fn indexed_bindings(resolver: &mut Resolver<'_>, mut roots: Bindings) -> Result<Bindings> {
    let (info, conn, special) = (
        resolver.snapshot,
        resolver.source.stored()?.conn,
        resolver.special,
    );
    let mut bindings = Bindings::new();
    let table = table()?;
    let keys = roots.keys().cloned().collect::<Vec<_>>();
    let mut files = conn.prepare_cached(
        "SELECT name FROM file WHERE snapshot=?1 AND parent_id IS ?2 AND attrs & ?3=0 AND bytes>0",
    )?;
    let mut dirs = resolver.source.stored()?.directories(&keys)?;
    if roots.contains_key(&info.scope.to_lowercase()) {
        dirs.push(volume(info, resolver.rules));
    }
    for dir in dirs {
        let path = dir.path.to_lowercase();
        let Some(entries) = roots.remove(&path) else {
            continue;
        };
        let mut indexed = HashSet::new();
        if entries.iter().any(|(_, names)| names.is_some()) {
            for name in files.query_map(
                params![
                    info.id,
                    Path::new(&dir.path).parent().map(|_| dir.id),
                    special
                ],
                |r| r.get::<_, String>(0),
            )? {
                indexed.insert(name?.to_lowercase());
            }
        }
        for (index, mut exact) in entries {
            if let Some(names) = &mut exact {
                names.retain(|n| indexed.contains(n));
                if names.is_empty() {
                    continue;
                }
            }
            let rule = &table.rules[index];
            if !rule.manifests.is_empty() {
                let mut names = HashSet::new();
                let mut complete = true;
                for key in &rule.manifests {
                    let found = resolver.base(key, 0, true)?;
                    complete &= !found.is_empty();
                    names.extend(found.iter().map(|v| v.to_string_lossy().to_lowercase()));
                }
                // 单份清单即可证明收录，缺失的清单不能证明未收录。
                if names.is_empty() || (rule.outside && !complete) {
                    continue;
                }
                exact = Some(names);
            }

            bindings
                .entry(path.clone())
                .or_default()
                .push((index, exact));
        }
    }
    Ok(bindings)
}

fn special_paths(conn: &Connection, id: i64, mask: u32) -> Result<HashSet<String>> {
    db::files::bind(conn, id)?;
    Ok(conn
        .prepare("SELECT search FROM directory WHERE snapshot=?1 AND attrs & ?2<>0")?
        .query_map(params![id, mask], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}

#[cfg(test)]
fn linked_bindings(
    resolver: &Resolver<'_>,
    peer: &Snapshot,
    approved: &[usize],
    os: Option<&str>,
) -> Result<Bindings> {
    let (conn, rules, table) = (resolver.source.stored()?.conn, resolver.rules, table()?);
    let links = special_paths(conn, peer.id, super::SPECIAL)?;
    let lookup = review::ScanPaths::new(conn, peer)?;
    let mut target = Resolver::new(&lookup, rules, &links, super::SPECIAL);
    target.roots = resolver.roots.clone();
    let mut roots = Bindings::new();
    for &index in approved {
        let rule = &table.rules[index];
        if applicable(rule, os, &peer.scope) {
            bind_rule(&mut target, &mut roots, index, rule)?;
        }
    }
    indexed_bindings(&mut target, roots)
}

pub(super) fn targets(
    lookup: &review::ScanPaths<'_>,
    rules: &Rules,
    links: &HashSet<String>,
    special: u32,
    peers: &[Snapshot],
) -> Result<(Targets, bool)> {
    let (conn, info) = (lookup.conn, lookup.snapshot);
    let mut data: Evidence =
        db::read_main_cache(conn, info.id, cache_key(), info.revision)?.unwrap_or_default();
    let mut roots = data.bindings;
    for source in peers
        .iter()
        .filter(|s| s.id != info.id && s.require_current().is_ok())
    {
        let current = db::snapshot(conn, source.id)?;
        if current.require_current().is_err()
            || current.revision != source.revision
            || current.volume_id != source.volume_id
        {
            continue;
        }
        let Some(other) =
            db::read_main_cache::<Evidence>(conn, source.id, cache_key(), source.revision)?
        else {
            continue;
        };
        for link in other.linked {
            if link.id != info.id
                || link.revision != info.revision
                || link.volume_id != info.volume_id
            {
                continue;
            }
            for (path, entries) in link.bindings {
                if in_scope(&info.scope, Path::new(&path)) && !under_link(&path, links) {
                    roots.entry(path).or_default().extend(entries);
                }
            }
        }
        // 跨盘的软件检测只提供正向安装证据，不继承卸载、更新和服务状态。
        for (key, state) in other.checks {
            if lookups()?.checks.contains_key(&key) {
                data.checks.entry(key).or_insert(state);
            }
        }
    }
    let os = data.os.as_deref();
    let mut resolver = Resolver::new(lookup, rules, links, special);
    let table = table()?;
    resolve_roots(&mut resolver, os, &mut roots, None)?;
    let mut targets = Targets::new();
    let mut states = HashMap::new();
    let mut shared = HashMap::new();
    let keys = roots.keys().cloned().collect::<Vec<_>>();
    let mut dirs = lookup.directories(&keys)?;
    if roots.contains_key(&info.scope.to_lowercase()) {
        dirs.push(volume(info, rules));
    }
    let mut tree = conn.prepare(
        "WITH RECURSIVE tree(node,path,level) AS (
         SELECT ?2,?3,0 UNION ALL SELECT d.id,d.search,t.level+1 FROM tree t
         JOIN directory d ON d.parent_id IS t.node AND d.snapshot=?1
         WHERE t.level<?4 AND (d.deletability<>'do_not_delete' OR ?6) AND d.system_scope<>'system_core'
         AND (coalesce(d.attrs,0) & ?5)=0)
         SELECT path,level FROM tree",
    )?;
    for dir in dirs {
        let path = dir.path.to_lowercase();
        let Some(entries) = roots.remove(&path) else {
            continue;
        };
        let Some(protected) = review::review_scope(&dir, rules) else {
            continue;
        };
        let mut filters = Vec::new();
        for (index, exact) in entries {
            let Some(rule) = table.rules.get(index) else {
                continue;
            };
            if !applicable(rule, os, &info.scope)
                || (exact.is_none()
                    && (!rule.manifests.is_empty()
                        || lookups()?
                            .selectors
                            .get(&rule.base)
                            .is_some_and(|s| s.exact)))
            {
                continue;
            }
            // 同一条下载记录可以支持多种保留理由。只共享已核实的文件名，彼此不继承时间阈值。
            if let Some(names) = &exact {
                for follow in &rule.follow {
                    if follow.snapshot && applicable(follow, os, &info.scope) {
                        let mut filter = Filter::new(follow)?;
                        filter.exact = Some(names.clone());
                        filters.push(Rc::new(filter));
                    }
                }
            }
            if protected && !rule.snapshot {
                continue;
            }
            // 同一规则可展开到多个目录；带文件名单或伴随组件的证据只属于当前目录。
            if exact.is_none()
                && let Some(filter) = shared.get(&index)
            {
                filters.push(Rc::clone(filter));
                continue;
            }
            let mut filter = Filter::new(rule)?;
            filter.exact = exact;
            if !rule.companion.is_empty() {
                // 只有同名 DLL 仍在快照中时才核对备份。
                let mut stmt = conn.prepare_cached(
                    "SELECT name FROM file WHERE snapshot=?1 AND parent_id=?2 AND attrs & ?3=0 AND bytes>0 AND name LIKE 'api-%.dll'")?;
                let names = stmt
                    .query_map(params![info.id, dir.id, special], |row| {
                        let name: String = row.get(0)?;
                        Ok(name.to_lowercase() + &rule.companion)
                    })?
                    .collect::<rusqlite::Result<HashSet<_>>>()?;
                filter.exact = Some(names);
            }
            if !rule.check.is_empty() {
                if !states.contains_key(&rule.check) {
                    let found = if let Some(state) = data.checks.get(&rule.check) {
                        Some(state.as_str())
                    } else {
                        resolver.check(&rule.check)?
                    };
                    states.insert(&rule.check, found);
                }
                // 检测失败时仍保留限制，避免整目录候选绕过检查。
                filter.evidence = states[&rule.check].map(str::to_owned);
            }
            let filter = Rc::new(filter);
            if filter.exact.is_none() {
                shared.insert(index, Rc::clone(&filter));
            }
            filters.push(filter);
        }
        if filters.is_empty() {
            continue;
        }
        let depth = filters
            .iter()
            .map(|t| t.rule.depth)
            .max()
            .unwrap_or_default();
        let node = Path::new(&path).parent().map(|_| dir.id);
        let mut rows = tree.query(params![info.id, node, path, depth, special, protected])?;
        while let Some(row) = rows.next()? {
            let child: String = row.get(0)?;
            let level: u8 = row.get(1)?;
            if Path::new(&child)
                .strip_prefix(&path)
                .is_ok_and(|rest| rest.components().count() == level as usize)
                && !under_link(&child, links)
            {
                targets.entry(child.clone()).or_default().extend(
                    filters
                        .iter()
                        .filter(|f| {
                            f.rule.depth >= level
                                && f.rule.older.as_ref().is_none_or(|spec| {
                                    spec.skip.is_empty()
                                        || !Path::new(&child)
                                            .starts_with(Path::new(&path).join(&spec.skip))
                                })
                        })
                        .cloned(),
                );
            }
        }
    }
    Ok((targets, data.history))
}

// 旧目录候选可能覆盖某条扩展规则的子目录。只复查含实际限制的交集。
pub(super) fn check_candidates(
    conn: &Connection,
    info: &Snapshot,
    targets: &Targets,
    candidates: &mut Vec<Directory>,
    special: u32,
) -> Result<()> {
    let restricted: HashSet<_> = targets
        .iter()
        .filter(|(_, entries)| entries.iter().any(|f| f.restricted()))
        .flat_map(|(path, _)| Path::new(path).ancestors().filter_map(Path::to_str))
        .collect();
    let mut blocked = HashSet::new();
    for dir in candidates.iter() {
        if !restricted.contains(dir.path.to_lowercase().as_str()) {
            continue;
        }
        if !review::subtree_permitted(conn, info.id, dir, special, |parent, name, modified| {
            let age = review::age(info.finished, modified);
            targets
                .get(&parent.to_string_lossy().to_lowercase())
                .is_none_or(|entries| entries.iter().all(|f| f.permits_candidate(name, age)))
        })? {
            blocked.insert(dir.id);
        }
    }
    candidates.retain(|d| !blocked.contains(&d.id));
    Ok(())
}

#[derive(Default)]
pub(super) struct Matches {
    files: Vec<(String, u64)>,
    bytes: u64,
    reasons: std::collections::BTreeSet<String>,
    peers: HashSet<String>,
    protected: bool,
}

impl Matches {
    pub(super) fn prepare(
        &mut self,
        conn: &Connection,
        id: i64,
        parent: Option<i64>,
        special: u32,
        protected: bool,
        filters: &[Rc<Filter>],
    ) -> Result<()> {
        self.protected = protected;
        if !filters.iter().any(|f| f.rule.archive) {
            return Ok(());
        }
        // 快照没有压缩包目录表。同名、非空、非链接的兄弟目录只构成保留线索。
        let mut query = conn.prepare_cached(
            "SELECT d.name FROM directory d
             WHERE d.snapshot=?1 AND d.parent_id IS ?2 AND d.attrs & ?3=0 AND d.system_scope<>'system_core'
             AND EXISTS (SELECT 1 FROM file f WHERE f.snapshot=d.snapshot AND f.parent_id=d.id
                         AND f.bytes>0 AND f.attrs & ?3=0)")?;
        let names = query.query_map(params![id, parent, special], |r| r.get::<_, String>(0))?;
        for name in names {
            let name = name?;
            if valid_path_segment(&name) {
                self.peers.insert(name.to_lowercase());
            }
        }
        Ok(())
    }

    pub(super) fn match_file(
        &mut self,
        filters: &[Rc<Filter>],
        name: &str,
        original: &str,
        age: Option<u64>,
        bytes: u64,
        permitted: impl FnOnce() -> bool,
    ) -> Option<String> {
        // 推断路径的证据较弱，不可以通过另一条规则重新纳入已明确排除的文件。
        let mut matches = filters
            .iter()
            .filter(|f| {
                (!self.protected || f.rule.snapshot)
                    && bytes >= f.rule.minimum
                    && f.matches(name, age)
                    && (!f.rule.archive
                        || name
                            .rsplit_once('.')
                            .is_some_and(|(stem, _)| !stem.is_empty() && self.peers.contains(stem)))
                    && (f.rule.hint.is_empty()
                        || !filters.iter().any(|other| {
                            other.covers(name)
                                && other.exclude.as_ref().is_some_and(|r| r.is_match(name))
                        }))
            })
            .peekable();
        if matches.peek().is_none() || !permitted() {
            return None;
        }
        for filter in matches {
            let rule = filter.rule;
            // 仅位置、下载记录和推断线索不能把整个目录变成可清理文件。
            if !self.protected
                && !rule.snapshot
                && !rule.optional
                && !rule.archive
                && rule.hint.is_empty()
                && rule.residue.is_empty()
                && filter.exact.is_none()
                && (filter.regular.is_some() || !matches!(rule.mask.as_str(), "*" | "*.*" | ""))
            {
                return Some(format!("命中内置文件规则（{}）", rule.mask));
            }
            let reason = if !rule.residue.is_empty() {
                "登记变化"
            } else if let Some(evidence) = filter.evidence.as_deref() {
                evidence
            } else if !rule.hint.is_empty() {
                rule.hint.as_str()
            } else if rule.optional {
                "非默认或高等级"
            } else if rule.shallow {
                "仅直接文件"
            } else {
                "目录和文件名匹配"
            };
            self.reasons.insert(reason.to_owned());
        }
        self.files.push((original.to_owned(), bytes));
        self.bytes = self.bytes.saturating_add(bytes);
        None
    }

    pub(super) fn finish(mut self, mut dir: Directory, report: &mut CleanupScan) {
        if self.files.is_empty() {
            return;
        }
        let reasons = self.reasons.into_iter().collect::<Vec<_>>().join("、");
        dir.bytes = Some(self.bytes.to_string());
        dir.size_state = "indexed";
        dir.attribution.strategy = Strategy::Protected;
        let c = &mut dir.attribution.classification;
        c.summary = format!(
            "本目录有 {} 个直接文件符合保留条件。{reasons}。",
            self.files.len()
        );
        c.impact = "可能包含下载、备份、聊天资料、安装组件或正在使用的文件。请保留原件。".into();
        c.precondition = Some(
            "仅统计命中文件的逻辑大小。目录与文件检测不能证明已安装，登记变化也不能证明已卸载。"
                .into(),
        );
        c.deletability = Deletability::DoNotDelete;
        c.risk_level = RiskLevel::High;
        // 扩展规则只匹配部分直接文件，不能用整个目录的文件替代命中明细。
        self.files
            .sort_by_key(|(_, bytes)| std::cmp::Reverse(*bytes));
        report.retained_files.insert(dir.path.clone(), self.files);
        report.retained.push(dir);
    }
}

#[test]
fn cleanup_all_bundled_matchers_compile() {
    let table = table().unwrap();
    let lookup = lookups().unwrap();
    let mut masks_seen = HashSet::new();
    let mut segments = HashSet::new();
    let mut names = HashSet::new();
    for check in lookup.checks.values() {
        for [_, pattern, _] in &check.keys {
            if !pattern.is_empty() {
                segments.insert(pattern);
            }
        }
    }
    for rule in table.rules.iter().filter(|r| !r.follow.is_empty()) {
        assert!(lookup.selectors.get(&rule.base).is_some_and(|s| s.exact));
        assert!(
            rule.follow
                .iter()
                .all(|f| f.snapshot && f.depth == 0 && f.follow.is_empty())
        );
    }
    for r in table
        .rules
        .iter()
        .flat_map(|r| std::iter::once(r).chain(&r.follow))
        .chain(lookup.checks.values().flat_map(|c| &c.probes))
    {
        for mask in [&r.mask, &r.exclude] {
            if !mask.is_empty() && masks_seen.insert(mask) {
                masks(mask).unwrap();
            }
        }
        if !r.regular.is_empty() && names.insert(&r.regular) {
            directory_pattern(&r.regular).unwrap();
        }
        segments.extend(&r.parts);
        assert!(!r.base.starts_with('@') || lookup.selectors.contains_key(&r.base));
        assert!(r.residue.is_empty() || table.products.contains_key(&r.residue));
        assert!(
            matches!(
                r.check.as_str(),
                "" | "windowsUpdate" | "DoSvc" | "camsvc" | "residue"
            ) || lookup.checks.contains_key(&r.check)
        );
    }
    for product in table.products.values() {
        for [_, expr] in &product.keys {
            if !expr.is_empty() {
                segments.insert(expr);
            }
        }
    }
    for s in lookup.selectors.values() {
        segments.extend(&s.file);
        if s.kind == "reg" {
            segments.insert(&s.args[2]);
        }
    }
    for part in segments {
        if part.starts_with(['=', '!']) {
            directory_pattern(part).unwrap();
        }
    }
    assert!(
        directory_pattern("!^profile")
            .unwrap()
            .is_match("Profile 2")
    );
    assert!(!directory_pattern("=profile").unwrap().is_match("Profile 2"));
    let temp = Filter::new(
        table
            .rules
            .iter()
            .find(|r| {
                r.base == "LocalAppData" && r.parts == ["temp"] && r.exclude.contains("*.lnk")
            })
            .unwrap(),
    )
    .unwrap();
    assert!(!temp.permits_candidate("keep.LNK", None));
    assert!(!temp.permits_candidate("unleash-1.tmp", None));
    assert!(temp.permits_candidate("plain.tmp", None));
}

#[test]
fn cleanup_downloads_require_confirmation_and_exclude_shortcut_clues() {
    let downloads = r"C:\Profile\Downloads";
    let sibling = r"C:\Profile\Downloads\project";
    let shortcut = r"C:\Profile\Desktop";
    let (_home, mut conn, id) = db::size_tests::populate(
        "snapshot-clues",
        &[
            (downloads, Some(100)),
            (sibling, Some(10)),
            (shortcut, Some(10)),
            (r"C:\Profile\Downloads\empty", Some(0)),
            (r"C:\Profile\Downloads\linked", Some(10)),
        ],
    );
    conn.execute(
        "UPDATE directory SET attrs=CASE WHEN name='linked' THEN 1040 ELSE 16 END",
        [],
    )
    .unwrap();
    let day = 86_400_000;
    let mb = 1024 * 1024;
    let row = |dir: &str, name: &str, bytes, modified| db::StoredFile {
        parent_id: Some(db::find_directory(&conn, id, dir).unwrap().id),
        name: name.into(),
        bytes: Some(bytes),
        modified,
        attrs: Some(32),
    };
    let files = [
        row(downloads, "Project.ZIP", 100, None),
        row(sibling, "readme.txt", 10, None),
        row(downloads, "other.zip", 100, None),
        row(downloads, "empty.7z", 100, None),
        row(downloads, "linked.rar", 100, None),
        row(r"C:\Profile\Downloads\linked", "note.txt", 10, None),
        row(downloads, "package.msi", 7 * mb, Some(day)),
        row(downloads, "small.exe", 7 * mb - 1, Some(day)),
        row(downloads, "recent.exe", 8 * mb, Some(day + 1)),
        row(downloads, "unknown.exe", 8 * mb, None),
        row(shortcut, "聚划算.lnk", 100, None),
        row(shortcut, "个人文档.lnk", 100, None),
    ];
    db::insert_files(&mut conn, id, &files, true).unwrap();
    db::finish(&mut conn, id, "complete").unwrap();
    conn.execute(
        "UPDATE snapshot SET finished=?1 WHERE id=?2",
        params![31 * day, id],
    )
    .unwrap();
    let mut catalog = software::Catalog::default();
    for (key, path) in [
        ("UserProfile", r"C:\Profile"),
        ("Downloads", downloads),
        ("Desktop", shortcut),
    ] {
        catalog.roots.insert(key.into(), path.into());
    }
    let rules = Rules::load(&catalog).unwrap();
    let scan = super::cleanup_candidates(&conn, id, &rules).unwrap();
    assert!(scan.candidates.is_empty() && scan.candidate_files.is_empty());
    assert!(scan.retained.is_empty() && scan.retained_files.is_empty());
    assert!(scan.files.iter().any(|f| f.name == "package.msi"));
    assert!(
        scan.files
            .iter()
            .all(|f| CleanupScan::recommendation(f) == Some(false)
                && !matches!(f.name.as_str(), "note.txt" | "unknown.exe" | "Project.ZIP"))
    );
    assert!(!scan.files.iter().any(|f| f.name.ends_with(".lnk")));
    let root = table()
        .unwrap()
        .rules
        .iter()
        .find(|r| {
            r.base == "DriveRoot" && r.parts.is_empty() && r.drives == "DEFG" && r.mask == "*.exe"
        })
        .unwrap();
    let filter = Filter::new(root).unwrap();
    assert!(!applicable(root, Some("win11"), r"C:\"));
    assert!(applicable(root, Some("win11"), r"D:\"));
    assert!(!applicable(root, Some("win11"), r"H:\"));
    assert!(filter.matches("WeChatSetup.exe", Some(30 * day as u64)));
    assert!(!filter.matches("setup.exe", Some(30 * day as u64)));
    assert!(!filter.matches("uninstall.exe", Some(30 * day as u64)));
    assert_eq!(root.minimum, 20 * 1024 * 1024 + 1);
    for r in table().unwrap().rules.iter().filter(|r| r.systems == "xp") {
        assert!(!applicable(r, Some("win11"), r"C:\") && !applicable(r, None, r"C:\"));
    }
}

#[test]
fn cleanup_task_bindings_follow_snapshot_revision_and_exact_file() {
    let path = r"C:\Transfer";
    let unpacked = r"C:\Transfer\build";
    let other = r"C:\Transfer\private";
    let (_home, mut conn, id) = db::size_tests::populate(
        "task-snapshot",
        &[(path, Some(40)), (unpacked, Some(10)), (other, Some(10))],
    );
    conn.execute("UPDATE directory SET attrs=16", []).unwrap();
    let files = [
        (path, "build.zip"),
        (path, "private.zip"),
        (unpacked, "log.txt"),
        (other, "keep.txt"),
    ]
    .map(|(dir, name)| db::StoredFile {
        parent_id: Some(db::find_directory(&conn, id, dir).unwrap().id),
        name: name.into(),
        bytes: Some(10),
        modified: None,
        attrs: Some(32),
    });
    db::insert_files(&mut conn, id, &files, true).unwrap();
    let info = db::finish(&mut conn, id, "complete").unwrap();
    let rules = Rules::load(&Default::default()).unwrap();
    let table = table().unwrap();
    let index = table
        .rules
        .iter()
        .position(|r| {
            r.follow.iter().any(|f| f.archive)
                && lookups()
                    .unwrap()
                    .selectors
                    .get(&r.base)
                    .is_some_and(|s| s.exact && s.file == ["Profiles", "TaskDb.dat"])
        })
        .unwrap();
    let mut data = Evidence {
        history: true,
        ..Default::default()
    };
    data.bindings.insert(
        path.to_lowercase(),
        vec![(index, Some(HashSet::from(["build.zip".into()])))],
    );
    db::write_main_cache(&conn, &info, cache_key(), info.revision, &data);
    let scan = super::directory_candidates(&conn, id, &rules).unwrap();
    assert!(scan.explorer_history && scan.candidates.is_empty());
    assert_eq!(scan.retained_files[path], [("build.zip".into(), 10)]);
    assert!(
        scan.retained[0]
            .attribution
            .classification
            .summary
            .contains("未确认解压")
    );
    // D 盘的任务记录指向 C 盘。缺少来源、没有被下载的同目录文件和旧快照均不应命中。
    let other_id = db::begin(&mut conn, r"D:\", "test", true, true, None).unwrap();
    db::insert_files(&mut conn, other_id, &[], true).unwrap();
    let source = db::finish(&mut conn, other_id, "complete").unwrap();
    let links = HashSet::new();
    let lookup = review::ScanPaths::new(&conn, &source).unwrap();
    let mut resolver = Resolver::new(&lookup, &rules, &links, super::SPECIAL);
    resolver.roots.insert(
        (table.rules[index].base.clone(), false),
        vec![
            Path::new(path).join("build.zip"),
            Path::new(path).join("missing.zip"),
            PathBuf::from(r"E:\other.zip"),
        ],
    );
    let bindings = linked_bindings(&resolver, &info, &[index], None).unwrap();
    assert_eq!(bindings.len(), 1);
    assert_eq!(
        bindings[&path.to_lowercase()][0].1.as_ref().unwrap().len(),
        1
    );
    let mut cross = Evidence::default();
    cross.linked.push(LinkedVolume {
        id,
        revision: info.revision,
        volume_id: info.volume_id.clone(),
        bindings,
    });
    let peers = [info.clone(), source.clone()];
    let before = super::cleanup_inputs(&conn, &info, &peers).unwrap();
    db::write_main_cache(&conn, &source, cache_key(), source.revision, &cross);
    let after = super::cleanup_inputs(&conn, &info, &peers).unwrap();
    assert!(before != after);
    assert!(before == super::cleanup_inputs(&conn, &info, &peers[..1]).unwrap());
    db::write_main_cache(
        &conn,
        &info,
        cache_key(),
        info.revision,
        &Evidence::default(),
    );
    assert!(
        super::directory_candidates(&conn, id, &rules)
            .unwrap()
            .retained_files
            .is_empty()
    );
    let linked = super::directory_scan(&conn, id, &rules, &peers, &mut HashSet::new()).unwrap();
    assert_eq!(linked.retained_files[path], [("build.zip".into(), 10)]);
    assert!(linked.candidates.is_empty() && linked.files.is_empty());
    conn.execute(
        "UPDATE snapshot SET revision=revision+1 WHERE id=?1",
        [other_id],
    )
    .unwrap();
    assert!(
        matches!(super::cleanup_inputs(&conn, &info, &peers), Err(e) if e.code == "snapshot_stale")
    );
    assert!(
        super::directory_scan(&conn, id, &rules, &peers, &mut HashSet::new())
            .unwrap()
            .retained_files
            .is_empty()
    );
    db::write_main_cache(&conn, &info, cache_key(), info.revision, &data);
    conn.execute("UPDATE snapshot SET revision=revision+1 WHERE id=?1", [id])
        .unwrap();
    let changed = super::directory_candidates(&conn, id, &rules).unwrap();
    assert!(!changed.explorer_history && changed.retained_files.is_empty());
}

#[test]
fn cleanup_drive_installer_requires_direct_indexed_file() {
    let (_home, mut conn, _) = db::size_tests::populate("drive-installer", &[]);
    let id = db::begin(&mut conn, r"D:\", "test", true, false, None).unwrap();
    let limit = 20 * 1024 * 1024;
    let files = [
        ("WeChatSetup.exe", limit + 1),
        ("QQSetup.exe", limit),
        ("setup.exe", limit + 1),
    ]
    .map(|(name, bytes)| db::StoredFile {
        parent_id: None,
        name: name.into(),
        bytes: Some(bytes),
        modified: Some(1),
        attrs: Some(32),
    });
    db::insert_files(&mut conn, id, &files, true).unwrap();
    db::finish(&mut conn, id, "complete").unwrap();
    let rules = Rules::load(&Default::default()).unwrap();
    let scan = super::cleanup_candidates(&conn, id, &rules).unwrap();
    assert!(scan.candidates.is_empty());
    assert_eq!(
        scan.retained_files.get(r"D:\"),
        Some(&vec![("WeChatSetup.exe".into(), limit as u64 + 1)])
    );
}

#[test]
fn cleanup_script_versions_and_downloads_are_retained_only() {
    let root = r"C:\Local\DCBrowser\User Data\WidevineCdm";
    let paths =
        ["1.9.0", "1.10.0", "1.10.0.0", "1.8.0-backup", "1.8.0"].map(|v| format!(r"{root}\{v}"));
    let mut dirs = vec![(root, Some(50))];
    dirs.extend(paths.iter().map(|p| (p.as_str(), Some(10))));
    let (_home, mut conn, id) = db::size_tests::populate("script-versions", &dirs);
    let files: Vec<_> = paths
        .iter()
        .enumerate()
        .map(|(n, path)| db::StoredFile {
            parent_id: Some(db::find_directory(&conn, id, path).unwrap().id),
            name: "module.dll".into(),
            bytes: Some(10),
            modified: None,
            attrs: Some(if n == 4 { 0x400 } else { 32 }),
        })
        .collect();
    db::insert_files(&mut conn, id, &files, true).unwrap();
    let mut catalog = software::Catalog::default();
    catalog
        .roots
        .insert("LocalAppData".into(), r"C:\Local".into());
    let rules = Rules::load(&catalog).unwrap();
    // 同一套内置规则先扫描只有 1.9.0 的快照，再扫描包含新版本的快照。
    let (_old_home, mut old, first) =
        db::size_tests::populate("script-before", &[(root, Some(10)), (&paths[0], Some(10))]);
    let node = db::find_directory(&old, first, &paths[0]).unwrap().id;
    db::insert_files(
        &mut old,
        first,
        &[db::StoredFile {
            parent_id: Some(node),
            name: "module.dll".into(),
            bytes: Some(10),
            modified: None,
            attrs: Some(32),
        }],
        true,
    )
    .unwrap();
    assert!(
        super::directory_candidates(&old, first, &rules)
            .unwrap()
            .retained_files
            .is_empty()
    );
    let report = super::directory_candidates(&conn, id, &rules).unwrap();
    assert!(report.candidates.is_empty());
    assert_eq!(report.retained_files.len(), 1);
    assert_eq!(
        report.retained_files[&paths[0]],
        [("module.dll".into(), 10)]
    );
    assert_eq!(
        report.retained[0].attribution.classification.deletability,
        Deletability::DoNotDelete
    );
    let table = table().unwrap();
    let rule = table
        .rules
        .iter()
        .find(|r| {
            r.hint == "下载记录核对"
                && lookups()
                    .unwrap()
                    .selectors
                    .get(&r.base)
                    .is_some_and(|s| s.file == ["Google", "Chrome", "User Data", "History"])
        })
        .unwrap();
    let mut filter = Filter::new(rule).unwrap();
    filter.exact = Some(HashSet::from(["setup.exe".into(), "photo.jpg".into()]));
    let age = Some(10 * 86400000);
    assert!(filter.matches("setup.exe", age));
    assert!(!filter.matches("setup.exe", None));
    assert!(!filter.matches("other.exe", age));
    assert!(!filter.matches("photo.jpg", age));
    assert!(!filter.permits_candidate("setup.exe", age));
}

#[test]
fn cleanup_probe_requires_indexed_file_and_limits_root_enumeration() {
    let downloads = r"C:\Fixture\Downloads";
    let (_home, mut conn, id) = db::size_tests::populate(
        "cleanup-probes",
        &[
            (downloads, Some(1)),
            (r"C:\FOUND.003", Some(1)),
            (r"C:\FOUND.010", Some(1)),
            (r"C:\FOUND.003-old", Some(1)),
        ],
    );
    let node = db::find_directory(&conn, id, downloads).unwrap().id;
    conn.execute("UPDATE directory SET attrs=16", []).unwrap();
    db::insert_files(
        &mut conn,
        id,
        &[db::StoredFile {
            parent_id: Some(node),
            name: "archive.zip".into(),
            bytes: Some(1),
            modified: None,
            attrs: Some(0x400),
        }],
        true,
    )
    .unwrap();
    let info = db::finish(&mut conn, id, "complete").unwrap();
    let mut catalog = software::Catalog::default();
    catalog.observed = 1;
    catalog
        .roots
        .insert("UserProfile".into(), r"C:\Fixture".into());
    let rules = Rules::load(&catalog).unwrap();
    let links = HashSet::new();
    let lookup = review::ScanPaths::new(&conn, &info).unwrap();
    let mut resolver = Resolver::new(&lookup, &rules, &links, 0x400);
    assert!(resolver.check("下载目录").unwrap().is_none());
    conn.execute("UPDATE file SET attrs=32", []).unwrap();
    assert_eq!(resolver.check("下载目录").unwrap(), Some("文件检测通过"));
    let fragments = table()
        .unwrap()
        .rules
        .iter()
        .find(|r| r.base == "DriveRoot" && r.mask == "*.chk" && r.hint == "分类推断")
        .unwrap();
    assert_eq!(
        resolver
            .resolve(&fragments.base, &fragments.parts, 0)
            .unwrap(),
        [PathBuf::from(r"C:\FOUND.003")]
    );
    let filter = Filter::new(fragments).unwrap();
    assert!(filter.matches("FILE0001.CHK", None));
    assert!(!filter.matches("photo.jpg", None));
    assert!(!filter.permits_candidate("FILE0001.CHK", None));
}

#[test]
fn cleanup_state_checks_hold_unknowns_and_split_download_age() {
    let table = table().unwrap();
    let lookup = lookups().unwrap();
    let rule = |recent: bool| {
        table
            .rules
            .iter()
            .find(|r| {
                r.check == "下载目录"
                    && r.parts == ["downloads"]
                    && r.mask.starts_with("*.zip;")
                    && (r.within > 0) == recent
            })
            .unwrap()
    };
    let mut before = Filter::new(rule(false)).unwrap();
    let mut recent = Filter::new(rule(true)).unwrap();
    let month = 43_200 * 60_000u64;
    for filter in [&mut before, &mut recent] {
        assert!(!filter.matches("archive.zip", Some(month)));
        assert!(!filter.permits_candidate("archive.zip", Some(month)));
        filter.evidence = Some("文件检测通过".into());
        assert!(!filter.matches("archive.zip", None));
        assert!(!filter.permits_candidate("archive.zip", Some(month - 1)));
    }
    assert!(before.matches("archive.zip", Some(month)));
    assert!(!recent.matches("archive.zip", Some(month)));
    assert!(!before.matches("archive.zip", Some(month - 1)));
    assert!(recent.matches("archive.zip", Some(month - 1)));
    let game_sections: HashSet<_> = table
        .rules
        .iter()
        .filter(|r| {
            lookup.selectors.get(&r.base).is_some_and(|s| {
                s.file == ["gamesettings.ini"] && s.args.last().is_some_and(|a| a == "InstallPath")
            })
        })
        .map(|r| lookup.selectors[&r.base].args[0].as_str())
        .collect();
    assert!(game_sections.contains("100") && game_sections.contains("10"));
    let music = Filter::new(
        table
            .rules
            .iter()
            .find(|r| r.hint == "同步助手传输文件推断" && r.base == "Documents")
            .unwrap(),
    )
    .unwrap();
    assert!(music.matches("song.mp3.tb", None));
    assert!(!music.matches("song.mp3", None));
    assert!(!music.permits_candidate("song.mp3.tb", None));
}
