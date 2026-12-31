use super::{Connection, Path, Rules, review};
use crate::model::*;
use rusqlite::params;
use serde::Deserialize;
use std::{collections::BTreeMap, rc::Rc};

#[derive(Deserialize)]
enum Kind {
    Log,
    LogArchive,
    LogText,
    RotatedLog,
    Trace,
    NamedLog(String),
    Dump,
    Temp,
    Cache,
    SimpleCache,
    FontCache,
}

impl Kind {
    fn matches(&self, name: &str) -> Option<&'static str> {
        match self {
            // 数字日志可能属于 LevelDB，不能仅凭扩展名判断。
            Self::Log
                if name
                    .strip_suffix(".log")
                    .is_some_and(|s| s.chars().any(char::is_alphabetic)) =>
            {
                Some("应用日志")
            }
            Self::LogArchive if name.ends_with(".log.zip") => Some("压缩日志"),
            Self::LogText if name.ends_with(".log.txt") => Some("文本日志"),
            Self::RotatedLog
                if name.rsplit_once(".log.").is_some_and(|(base, n)| {
                    base.chars().any(char::is_alphabetic)
                        && (1..=5).contains(&n.len())
                        && n.bytes().all(|b| b.is_ascii_digit())
                }) =>
            {
                Some("轮转日志")
            }
            Self::Trace if name.ends_with(".etl") => Some("事件跟踪日志"),
            Self::NamedLog(file) if file == name => Some("应用日志"),
            Self::Dump if name.ends_with(".dmp") => Some("崩溃转储，可能含敏感内存数据"),
            Self::Temp if name.ends_with(".tmp") => Some("临时文件，可能仍在使用"),
            Self::Cache if review::block(name, None) => Some("浏览器缓存块"),
            Self::SimpleCache
                if name
                    .strip_suffix("_0")
                    .is_some_and(|s| s.len() == 16 && s.bytes().all(|b| b.is_ascii_hexdigit())) =>
            {
                Some("网页资源缓存")
            }
            Self::FontCache if name == "chromedwritefontcache" => Some("浏览器字体缓存"),
            _ => None,
        }
    }
}

#[derive(Deserialize)]
pub(super) struct Template {
    depth: u8,
    kinds: Vec<Kind>,
    #[serde(default)]
    broad: bool,
    #[serde(default)]
    minutes: Option<u32>,
    #[serde(default)]
    exclude: String,
}

impl Template {
    pub(super) fn permits(&self, name: &str, age_ms: Option<u64>) -> bool {
        self.minutes
            .is_none_or(|m| age_ms.is_some_and(|age| age / 60_000 >= u64::from(m)))
            && !self.exclude.split(';').any(|mask| {
                if let Some(prefix) = mask.strip_suffix('*') {
                    name.starts_with(prefix)
                } else if let Some(suffix) = mask.strip_prefix('*') {
                    name.ends_with(suffix)
                } else {
                    name == mask
                }
            })
    }

    pub(super) fn label(&self, name: &str, age_ms: Option<u64>) -> Option<String> {
        if !self.permits(name, age_ms) {
            return None;
        }
        let kind = self.kinds.iter().find_map(|k| k.matches(name))?;
        let mut label = kind.to_owned();
        if let Some(minutes) = self.minutes {
            label.push_str(&format!("，距快照完成至少 {minutes} 分钟"));
        }
        Some(label)
    }
}

pub(super) type Targets = BTreeMap<String, Vec<Rc<Template>>>;
pub(super) fn roots(lookup: &review::ScanPaths<'_>, rules: &Rules) -> Result<Targets> {
    let mut roots = Targets::new();
    let templates: BTreeMap<String, Vec<Template>> =
        serde_json::from_str(include_str!("../../../rules/cleanup/templates.json"))
            .map_err(|e| Error::new("rules", e.to_string()))?;
    for (path, entries) in templates {
        let Some((key, relative)) = path.split_once('\\') else {
            return Err(Error::new("rules", "内置目录模板缺少根位置"));
        };
        let base = if key == "SystemDrive" {
            rules.scan_root("Windows").and_then(Path::parent)
        } else {
            rules.scan_root(key)
        };
        // 用户目录可以迁到其他盘，只在实际所属卷上展开模板。
        if let Some(base) = base.filter(|p| in_scope(&lookup.snapshot.scope, p)) {
            let path = base.join(relative).to_string_lossy().to_lowercase();
            roots
                .entry(path)
                .or_default()
                .extend(entries.into_iter().map(Rc::new));
        }
    }
    let mut conditions = roots.values().map(Vec::len).sum::<usize>();
    if conditions > 20_000 {
        return Err(Error::new(
            "limits",
            "内置目录模板超过 2 万个，请检查内置规则。",
        ));
    }
    // %enum% 只代表快照中已有的一级目录，不解释任意通配符或环境变量。
    for (pattern, filters) in roots
        .extract_if(.., |p, _| p.contains(r"\%enum%"))
        .collect::<Vec<_>>()
    {
        let (base, rest) = pattern.split_once(r"\%enum%").unwrap();
        lookup.each_child(base, |name| {
            if name.is_empty() || name.ends_with(['.', ' ']) || name.contains(['\\', '/', ':']) {
                return Ok(());
            }
            let path = format!(r"{base}\{}{rest}", name.to_lowercase());
            conditions += filters.len();
            if conditions > 40_000 {
                return Err(Error::new(
                    "limits",
                    "内置规则匹配的目录过多，请检查内置规则。",
                ));
            }
            roots
                .entry(path)
                .or_default()
                .extend(filters.iter().cloned());
            Ok(())
        })?;
    }
    Ok(roots)
}

// 整目录入选会绕过逐文件排除，先检查同一路径的内置限制。
pub(super) fn check_candidates(
    conn: &Connection,
    id: i64,
    roots: &Targets,
    candidates: &mut Vec<Directory>,
    complete: bool,
    finished: Option<u64>,
    special: u32,
) -> Result<()> {
    let mut blocked = super::HashSet::new();
    for dir in candidates.iter_mut() {
        let Some(entries) = roots.get(&dir.path.to_lowercase()) else {
            continue;
        };
        let file_only = entries.iter().all(|t| !t.broad && !t.kinds.is_empty());
        if file_only || entries.iter().any(|t| t.minutes.is_some() || !t.exclude.is_empty()) {
            if !complete
                || !review::subtree_permitted(conn, id, dir, special, |parent, name, modified| {
                    let age = review::age(finished, modified);
                    let Ok(relative) = parent.strip_prefix(&dir.path) else { return false };
                    let depth = relative.components().count();
                    entries.iter().all(|t| t.permits(name, age))
                        && (!file_only || entries.iter().any(|t| {
                            depth <= t.depth as usize && t.kinds.iter().any(|k| k.matches(name).is_some())
                        }))
                })?
            {
                blocked.insert(dir.id);
                continue;
            }
        }
        annotate(dir);
    }
    candidates.retain(|d| !blocked.contains(&d.id));
    Ok(())
}

fn annotate(dir: &mut Directory) {
    dir.attribution
        .classification
        .summary
        .push_str("（符合内置目录模板）");
}

pub(super) fn expand(
    lookup: &review::ScanPaths<'_>,
    rules: &Rules,
    mut roots: Targets,
    covered: &super::HashSet<String>,
    links: &super::HashSet<String>,
) -> Result<(Targets, Vec<Directory>)> {
    roots.retain(|path, _| !super::under_link(path, covered) && !super::under_link(path, links));
    let paths = roots.keys().cloned().collect::<Vec<_>>();
    let mut targets = Targets::new();
    let mut references = Vec::new();
    let mut conditions = 0;
    // 只沿快照内的父子关系展开，不访问模板指向的磁盘路径。
    let id = lookup.snapshot.id;
    let mut children = lookup.conn.prepare(
        "WITH RECURSIVE tree(node, path, level) AS (
           SELECT ?2, ?3, 0 UNION ALL
           SELECT d.id,d.search,t.level+1 FROM tree t
           JOIN directory d ON d.snapshot=?1 AND d.parent_id=t.node
           WHERE t.level<?4 AND d.deletability<>'do_not_delete' AND d.system_scope<>'system_core'
         ) SELECT path,level FROM tree",
    )?;
    for mut dir in lookup.directories(&paths)? {
        let root = dir.path.to_lowercase();
        let Some(filters) = roots.get(&root) else {
            continue;
        };
        if review::excluded(&dir.attribution)
            || review::excluded(&rules.explain(Path::new(&dir.path), dir.attributes))
        {
            continue;
        }
        let node = dir.id;
        if filters.iter().any(|t| t.broad) && dir.bytes.as_deref().is_some_and(|b| b != "0") {
            annotate(&mut dir);
            let c = &mut dir.attribution.classification;
            c.deletability = Deletability::Unknown;
            c.precondition =
                Some("仅目录路径相符，未确认安装状态或目录内文件用途。保留原件。".into());
            references.push(dir);
        }
        let Some(depth) = filters
            .iter()
            .filter(|t| !t.kinds.is_empty())
            .map(|t| t.depth)
            .max()
        else {
            continue;
        };
        let mut rows = children.query(params![id, node, root, depth])?;
        while let Some(row) = rows.next()? {
            let path: String = row.get(0)?;
            let level: u8 = row.get(1)?;
            if !Path::new(&path).starts_with(&root) {
                continue;
            }
            conditions += filters.len();
            if conditions > 80_000 || (targets.len() >= 20_000 && !targets.contains_key(&path)) {
                return Err(Error::new(
                    "limits",
                    "内置规则匹配的目录过多，请检查内置规则。",
                ));
            }
            targets.entry(path).or_default().extend(
                filters
                    .iter()
                    .filter(|t| !t.kinds.is_empty() && level <= t.depth)
                    .cloned(),
            );
        }
    }
    Ok((targets, references))
}
