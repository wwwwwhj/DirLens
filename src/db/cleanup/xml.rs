use super::{Connection, Path, Rules, review};
use crate::{db, model::*};
use quick_xml::{Reader, XmlVersion, events::Event};
use rusqlite::params;
use std::{collections::BTreeMap, fs::File, io::Read};

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Kind {
    Log,
    Dump,
    Temp,
    Cache,
    SimpleCache,
}

impl Kind {
    pub(super) fn matches(self, name: &str) -> Option<&'static str> {
        match self {
            // 数字日志可能属于 LevelDB，不能仅凭扩展名判断。
            Self::Log
                if name
                    .strip_suffix(".log")
                    .is_some_and(|s| s.chars().any(char::is_alphabetic)) =>
            {
                Some("XML 匹配的应用日志")
            }
            Self::Dump if name.ends_with(".dmp") => Some("XML 匹配的崩溃转储，可能含敏感内存数据"),
            Self::Temp if name.ends_with(".tmp") => Some("XML 匹配的临时文件，可能仍在使用"),
            Self::Cache if review::block(name, None) => Some("XML 匹配的浏览器缓存块"),
            Self::SimpleCache
                if name
                    .strip_suffix("_0")
                    .is_some_and(|s| s.len() == 16 && s.bytes().all(|b| b.is_ascii_hexdigit())) =>
            {
                Some("XML 匹配的网页资源缓存")
            }
            _ => None,
        }
    }
}

type Targets = BTreeMap<String, Vec<(Kind, u8)>>;

fn add(targets: &mut Targets, path: &str, kind: Kind, depth: u8) {
    let entries = targets.entry(path.to_owned()).or_default();
    if let Some((_, old)) = entries.iter_mut().find(|(k, _)| *k == kind) {
        *old = (*old).max(depth);
    } else {
        entries.push((kind, depth));
    }
}

fn directory(rules: &Rules, attrs: &BTreeMap<String, String>, targets: &mut Targets) -> Option<()> {
    // 不理解的时间、排除、正则或前置检查条件都不能放宽为无条件匹配。
    if attrs.keys().any(|k| {
        !matches!(
            k.as_str(),
            "path" | "wildcard" | "depth" | "recursion" | "delFolder"
        )
    }) {
        return None;
    }
    let depth = match attrs.get("recursion")?.as_str() {
        "0" => 0,
        "1" => attrs.get("depth")?.parse::<u8>().ok()?.min(5),
        _ => return None,
    };
    let path = attrs.get("path")?.to_lowercase();
    let (root, relative) = path.split_once('\\')?;
    let key = match root {
        "%localappdata%" => "LocalAppData",
        "%appdata%" => "RoamingAppData",
        "%programdata%" | "%allusersprofile%" => "ProgramData",
        "%programfiles(x86)%" => "ProgramFilesX86",
        "%programfiles%" => "ProgramFiles",
        _ => return None,
    };
    let mut parts = relative.split('\\');
    let first = parts.next()?;
    if relative.len() > 512
        || relative.contains(['<', '>', '*', '?', '/', ':', '"', '|'])
        || relative.chars().any(char::is_control)
        || first.contains('%')
        || parts.any(|p| p.contains('%') && p != "%enum%")
        || relative.matches("%enum%").count() > 1
        || relative
            .split('\\')
            .any(|p| p.is_empty() || p.ends_with(['.', ' ']))
    {
        return None;
    }
    let path = rules
        .scan_root(key)?
        .join(relative)
        .to_string_lossy()
        .to_lowercase();
    let masks = attrs.get("wildcard")?.to_ascii_lowercase();
    let leaf = relative.rsplit('\\').next()?;
    let cache = matches!(
        leaf,
        "cache" | "cache_data" | "gpucache" | "shadercache" | "grshadercache"
    );
    let has_f = masks.split(';').any(|s| s == "f_*");
    for mask in masks.split(';') {
        let kind = match mask {
            "*.log" => Kind::Log,
            "*.dmp" => Kind::Dump,
            "*.tmp" => Kind::Temp,
            "data_*" if has_f => Kind::Cache,
            "*_0" if cache => Kind::SimpleCache,
            "*.*" if matches!(leaf, "log" | "logs") => Kind::Log,
            "*.*" if cache => Kind::Cache,
            _ => continue,
        };
        add(targets, &path, kind, depth);
    }
    Some(())
}

fn parse(text: &str, rules: &Rules) -> Result<Targets> {
    let invalid = |_| Error::new("rules", "无法解析 kclear XML，请检查文件格式。");
    let mut reader = Reader::from_str(text);
    reader.config_mut().expand_empty_elements = true;
    let mut targets = Targets::new();
    let mut depth = 0;
    let mut root = false;
    let tags = ["kclear", "softs", "item", "os", "execute", "dir"];
    loop {
        match reader.read_event().map_err(invalid)? {
            Event::Start(tag) => {
                if depth == 0 && (root || tag.name().as_ref() != "kclear") {
                    return Err(Error::new("rules", "请选择 kclear 格式的 XML 规则文件。"));
                }
                root = true;
                // 只走普通清理分支，跳过卸载残留、注册表、脚本和特殊操作。
                if tags.get(depth).copied() != Some(tag.name().as_ref()) {
                    reader.read_to_end(tag.name()).map_err(invalid)?;
                    continue;
                }
                let mut attrs = BTreeMap::new();
                for attr in tag.attributes() {
                    if attrs.len() >= 32 {
                        return Err(Error::new("limits", "XML 元素属性过多。"));
                    }
                    let attr = attr.map_err(|e| invalid(e.into()))?;
                    let key = attr.key.into_inner().to_owned();
                    attrs.insert(
                        key,
                        attr.normalized_value(XmlVersion::Implicit1_0)
                            .map_err(invalid)?
                            .into_owned(),
                    );
                }
                let allow = match depth {
                    2 => attrs.get("defsel").is_some_and(|v| v == "1"),
                    3 => attrs.get("name").is_none_or(|v| {
                        ["win10", "win11"]
                            .iter()
                            .all(|os| v.split('|').any(|s| s == *os))
                    }),
                    4 => {
                        attrs.get("level").is_none_or(|v| v == "1")
                            && attrs.keys().all(|k| {
                                matches!(k.as_str(), "name" | "subid" | "level" | "category")
                            })
                    }
                    5 => {
                        directory(rules, &attrs, &mut targets);
                        false
                    }
                    _ => true,
                };
                if allow {
                    depth += 1;
                } else {
                    reader.read_to_end(tag.name()).map_err(invalid)?;
                }
            }
            Event::End(_) => depth -= 1,
            Event::DocType(_) => return Err(Error::new("rules", "不支持带 DTD 的 XML。")),
            Event::Eof => break,
            _ => {}
        }
    }
    if depth != 0 || targets.is_empty() {
        return Err(Error::new(
            "rules",
            "规则文件不完整或没有支持的文件筛选条件。",
        ));
    }
    Ok(targets)
}

pub(super) fn load(
    conn: &Connection,
    id: i64,
    rules: &Rules,
    file: &Path,
) -> Result<(usize, Targets)> {
    let mut text = String::new();
    const LIMIT: u64 = 8 * 1024 * 1024;
    File::open(file)?
        .take(LIMIT + 1)
        .read_to_string(&mut text)?;
    if text.len() as u64 > LIMIT {
        return Err(Error::new("limits", "XML 规则文件超过 8 MiB。"));
    }
    let mut roots = parse(&text, rules)?;
    let count = roots.len();
    if count > 20_000 {
        return Err(Error::new(
            "limits",
            "XML 目录模板超过 2 万个，请缩小规则范围。",
        ));
    }
    // %enum% 只代表快照中已有的一级目录，不解释任意通配符或环境变量。
    let mut names = conn.prepare_cached(review::CHILD_NAMES)?;
    for (pattern, filters) in roots
        .extract_if(.., |p, _| p.contains(r"\%enum%"))
        .collect::<Vec<_>>()
    {
        let (base, rest) = pattern.split_once(r"\%enum%").unwrap();
        let mut rows = names.query(params![id, base])?;
        while let Some(row) = rows.next()? {
            let name: String = row.get(0)?;
            if name.is_empty() || name.ends_with(['.', ' ']) || name.contains(['\\', '/', ':']) {
                continue;
            }
            let path = format!(r"{base}\{}{rest}", name.to_lowercase());
            for &(kind, depth) in &filters {
                add(&mut roots, &path, kind, depth);
            }
            if roots.len() > 20_000 {
                return Err(Error::new("limits", "XML 匹配的目录过多，请缩小规则范围。"));
            }
        }
    }
    let paths = roots.keys().cloned().collect::<Vec<_>>();
    let mut targets = Targets::new();
    // 只沿快照内的父子关系展开，不访问 XML 指向的磁盘路径。
    let mut children = conn.prepare(
        "WITH RECURSIVE tree(node, path, level) AS (
           SELECT ?2, ?3, 0 UNION ALL
           SELECT d.id,d.search,t.level+1 FROM tree t
           JOIN directory d ON d.snapshot=?1 AND d.parent_id=t.node
           WHERE t.level<?4 AND d.deletability<>'do_not_delete' AND d.system_scope<>'system_core'
         ) SELECT path,level FROM tree",
    )?;
    for dir in db::find_directories_by_searches(conn, id, &paths)? {
        let root = dir.path.to_lowercase();
        let Some(filters) = roots.get(&root) else {
            continue;
        };
        if review::excluded(&dir.attribution)
            || review::excluded(&rules.explain(Path::new(&dir.path), dir.attributes))
        {
            continue;
        }
        let depth = filters.iter().map(|(_, n)| n).max().unwrap();
        let mut rows = children.query(params![id, dir.id, root, depth])?;
        while let Some(row) = rows.next()? {
            let path: String = row.get(0)?;
            let level: u8 = row.get(1)?;
            if !Path::new(&path).starts_with(&root) {
                continue;
            }
            for &(kind, max) in filters {
                if level <= max {
                    add(&mut targets, &path, kind, max);
                }
            }
            if targets.len() > 20_000 {
                return Err(Error::new("limits", "XML 匹配的目录过多，请缩小规则范围。"));
            }
        }
    }
    Ok((count, targets))
}
