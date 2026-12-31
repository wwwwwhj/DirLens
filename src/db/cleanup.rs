use super::{directories_by_ids, files};
pub(crate) use extended::diskacc::scan as scan_diskacc;
pub(crate) use extended::diskacc::stream;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CleanupMode {
    #[default]
    System,
    Wechat,
    Qq,
    Large,
    Duplicates,
}
mod extended;
pub(crate) mod hits;
pub mod preview;
const SPECIAL: u32 = inspect::ATTR_REPARSE_POINT
    | inspect::ATTR_OFFLINE
    | inspect::ATTR_RECALL_ON_OPEN
    | inspect::ATTR_RECALL_ON_DATA_ACCESS;
mod review;
mod templates;
use crate::{inspect, model::*, rules::Rules};
use rusqlite::{Connection, OptionalExtension, params};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::{Path, PathBuf},
};

#[derive(PartialEq, serde::Serialize)]
pub(crate) struct CleanupInputs {
    // 年龄条件以快照的 finished 为基准，不能只比较目录数量或盘符。
    snapshot: Snapshot,
    pub roots: Option<BTreeMap<String, PathBuf>>,
    payload: Option<String>,
    file_count: u64,
    complete: bool,
    evidence: Vec<(i64, u32, String, Vec<u8>)>,
}

impl CleanupInputs {
    pub(crate) fn key(
        &self,
        catalog: &crate::software::Catalog,
        custom: &[crate::settings::CustomRule],
        infer: bool,
    ) -> Option<super::derived::Key> {
        // 规则数据可在同一程序版本内更新。清单的观测时间会变，匹配依据则包括未对外序列化的安装路径。
        static RULES: std::sync::OnceLock<ring::digest::Digest> = std::sync::OnceLock::new();
        let rules = RULES.get_or_init(|| {
            let mut hash = ring::digest::Context::new(&ring::digest::SHA256);
            hash.update(include_bytes!("../../rules/builtin.json"));
            hash.update(include_bytes!("../../rules/cleanup/templates.json"));
            hash.update(include_bytes!("../../rules/cleanup/retention.json"));
            hash.update(include_bytes!("../../rules/cleanup/diskacc.json"));
            hash.finish()
        });
        let kind = if catalog.observed == 0 { "cleanup-roots-v3" } else { "cleanup-v3" };
        let locations: Vec<_> = catalog.records.iter().map(|r| &r.location).collect();
        super::derived::Key::new(&self.snapshot, &self.snapshot, kind, (
            self, rules.as_ref(), custom, infer, &catalog.roots, &catalog.records,
            locations, catalog.incomplete, &catalog.limitations,
        ))
    }
}

pub(crate) fn cleanup_inputs(
    conn: &Connection,
    info: &Snapshot,
    peers: &[Snapshot],
) -> Result<CleanupInputs> {
    let id = info.id;
    info.require_current()?;
    let mut evidence = Vec::new();
    // 采集结束后才会写入状态证据，此时修订号不变。没有证据的其他卷不参与本卷匹配。
    let mut stmt = conn.prepare_cached(
        "SELECT value FROM main.snapshot_cache WHERE snapshot=?1 AND kind=?2 AND version=?3",
    )?;
    for peer in peers {
        if &super::snapshot(conn, peer.id)? != peer {
            return Err(Error::new("snapshot_stale", "快照已更新，请重新扫描。"));
        }
        let value: Option<String> = stmt
            .query_row(
                params![peer.id, extended::cache_key(), peer.revision],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(value) = value {
            let digest = ring::digest::digest(&ring::digest::SHA256, value.as_bytes());
            evidence.push((
                peer.id,
                peer.revision,
                peer.volume_id.clone(),
                digest.as_ref().to_vec(),
            ));
        }
    }
    let (file_count, complete, payload) = conn.query_row(
        "SELECT s.file_count,s.files_complete,f.identity FROM main.snapshot s
         LEFT JOIN main.snapshot_file f ON f.id=s.id AND f.ready=1 WHERE s.id=?1",
        [id],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )?;
    Ok(CleanupInputs {
        snapshot: info.clone(),
        roots: super::read_main_cache(conn, id, "cleanup_roots", 1)?,
        payload,
        file_count,
        complete,
        evidence,
    })
}

#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct CleanupScan {
    pub candidates: Vec<Directory>,
    pub candidate_files: HashMap<i64, super::RollupSize>,
    pub references: Vec<Directory>,
    pub retained: Vec<Directory>,
    pub retained_files: HashMap<String, Vec<(String, u64)>>,
    pub explorer_history: bool,
    pub protected: Vec<Directory>,
    pub files: Vec<FileEntry>,
}

impl CleanupScan {
    pub fn recommendation(file: &FileEntry) -> Option<bool> {
        let at = &file.attribution;
        at.candidates.first()?.id.starts_with("diskacc:").then_some(
            at.classification.deletability == Deletability::Deletable
        )
    }

    pub(crate) fn cacheable(&self) -> bool {
        self.candidates.len() + self.files.len() + self.protected.len()
            + self.references.len() + self.retained.len()
            + self.retained_files.values().map(Vec::len).sum::<usize>() <= 20_000
    }

    pub(crate) fn restore_observations(&mut self, hints: &HashSet<i64>, observed: u64) {
        // 文件、临时补充的目录解释和虚拟卷根按当前清单生成。快照原始证据及自定义规则时间不能改。
        let dirs = self.candidates.iter_mut().filter(|d| hints.contains(&d.id))
            .chain(self.retained.iter_mut().filter(|d| d.id == 0))
            .chain(self.references.iter_mut().filter(|d| d.id == 0))
            .map(|d| &mut d.attribution);
        for at in dirs.chain(self.files.iter_mut().map(|f| &mut f.attribution)) {
            for e in &mut at.evidence {
                if e.kind != "custom_rule" {
                    e.observed = observed;
                }
            }
        }
    }
}

// 部分精确缓存规则只匹配目录本身，子目录会重新继承更上层的应用保护。
// 只接受已核对的上层规则，独立保护、自定义规则和名称推断均不可穿透。
fn inherited_context(at: &Attribution, parent: &str) -> bool {
    at.purpose == Purpose::Unknown
        && at.classification.system_scope == SystemScope::ThirdParty
        && at.classification.deletability == Deletability::DoNotDelete
        && at.conflicts.is_empty()
        && at
            .evidence
            .first()
            .is_some_and(|e| e.kind == "rule" && e.scope == parent)
        && at
            .evidence
            .iter()
            .skip(1)
            .all(|e| e.kind == "path_software")
}

fn app_context(at: &Attribution) -> Option<&'static str> {
    let rule = at.evidence.first()?;
    if rule.kind != "rule"
        || !at.conflicts.is_empty()
        || at.evidence.iter().any(|e| e.kind == "custom_rule")
    {
        return None;
    }
    match rule.scope.as_str() {
        "LocalAppData/JetBrains/*/index" | "LocalAppData/JetBrains/*/log" => {
            Some("LocalAppData/JetBrains")
        }
        "LocalAppData/Microsoft/Edge/User Data/*/Code Cache" => {
            Some("LocalAppData/Microsoft/Edge/User Data")
        }
        "LocalAppData/Google/Chrome/User Data/*/Code Cache" => {
            Some("LocalAppData/Google/Chrome/User Data")
        }
        "RoamingAppData/Code/Cache" => Some("RoamingAppData/Code"),
        "RoamingAppData/Antigravity/Cache" => Some("RoamingAppData/Antigravity"),
        _ => None,
    }
}

// 这些路径的用途由文件布局推断，索引不完整或混入其他文件时不统计整棵目录。
fn matches_files(
    conn: &Connection,
    id: i64,
    node: i64,
    hint: &Attribution,
    special: u32,
) -> Result<bool> {
    enum Layout {
        Dumps,
        Packages,
        Updater,
        UpdateLogs,
        BaiduLogs,
        Icons,
        MusicUpdate,
        Symbols,
        LenovoDefinitions,
    }
    let layout = match hint.evidence.first().map(|e| e.scope.as_str()) {
        Some("ProgramData/NVIDIA/Streamline/Client-Win64-Shipping") => Layout::Dumps,
        Some("ProgramData/Lenovo/LeAppStore/cicada") => Layout::Packages,
        Some("ProgramData/USOShared/Logs/System" | "ProgramData/USOShared/Logs/User") => {
            Layout::UpdateLogs
        }
        Some("RoamingAppData/BaiduYunKernel/Data") => Layout::BaiduLogs,
        Some(
            "ProgramData/Lenovo/LeAppStore/dytRepo" | "ProgramData/Lenovo/LeAppStore/defDytRepo",
        ) => Layout::Icons,
        Some("RoamingAppData/Tencent/QQMusic/QQMusicUp") => Layout::MusicUpdate,
        Some("ProgramData/Dbg/sym") => Layout::Symbols,
        Some("LocalAppData/Lenovo/devicecenter/oldvirs") => Layout::LenovoDefinitions,
        // 只有显式命中 scanOnly 规则的更新器才会进入这里。
        Some(s) if s.starts_with("LocalAppData/") && s.ends_with("-updater") => Layout::Updater,
        _ => return Ok(true),
    };
    if !super::has_files(conn, id)? {
        return Ok(false);
    }
    let root = super::decode(&super::native(conn, id, node)?);
    let (total, files) = super::subtree_files(conn, id, &root, 4096)?;
    if total == 0 || total as usize != files.len() {
        return Ok(false);
    }
    let mut primary = false;
    let valid = files.iter().all(|f| {
        if f.bytes.is_none() || f.attributes.is_some_and(|a| a & special != 0) {
            return false;
        }
        let Some(name) = f.path.file_name().and_then(|n| n.to_str()) else {
            return false;
        };
        let name = name.to_ascii_lowercase();
        let Some(parent) = f
            .path
            .parent()
            .and_then(|p| p.strip_prefix(&root).ok())
            .and_then(Path::to_str)
        else {
            return false;
        };
        match layout {
            Layout::Dumps => {
                parent.len() == 10
                    && parent.bytes().all(|c| c.is_ascii_digit())
                    && name
                        .strip_prefix("sl-sha-")
                        .and_then(|s| s.strip_suffix(".dmp"))
                        .is_some_and(|s| s.len() == 8 && s.bytes().all(|c| c.is_ascii_hexdigit()))
            }
            Layout::Updater if parent.eq_ignore_ascii_case("pending") => {
                matches!(name.as_str(), "current.blockmap" | "update-info.json")
                    || name.ends_with(".exe")
            }
            Layout::Symbols => {
                if parent.is_empty() {
                    return name == "pingme.txt";
                }
                let Some((module, version)) = parent.split_once('\\') else {
                    return false;
                };
                let module = module.to_ascii_lowercase();
                if !(module.ends_with(".pdb") || module.ends_with(".dll"))
                    || !(8..=40).contains(&version.len())
                    || !version.bytes().all(|c| c.is_ascii_hexdigit())
                {
                    return false;
                }
                primary |= name == module;
                name == module
                    || name
                        .strip_prefix("download")
                        .and_then(|n| n.strip_suffix(".error"))
                        .is_some_and(|n| n.len() == 32 && n.bytes().all(|c| c.is_ascii_hexdigit()))
            }
            _ if !parent.is_empty() => false,
            Layout::LenovoDefinitions => {
                let Some((base, time)) = name.split_at_checked(name.len().saturating_sub(6)) else {
                    return false;
                };
                primary |= base == "crithash.db";
                matches!(
                    base,
                    "crithash.db"
                        | "prop.db"
                        | "hwl.db"
                        | "pset.db"
                        | "troj.db"
                        | "wlst.db"
                        | "libvxf.vdl"
                        | "libvxf.vds"
                        | "libvxf.tdl"
                        | "libvxf.dat"
                ) && chrono::NaiveTime::parse_from_str(time, "%H%M%S").is_ok()
            }
            Layout::Updater => {
                primary |= name == "installer.exe";
                matches!(name.as_str(), "installer.exe" | "current.blockmap")
            }
            Layout::Packages => name
                .strip_suffix(".exe")
                .is_some_and(|s| s.len() == 32 && s.bytes().all(|c| c.is_ascii_hexdigit())),
            Layout::UpdateLogs => name.ends_with(".etl"),
            Layout::BaiduLogs => name.starts_with("baidukernel_") && name.ends_with(".log"),
            Layout::Icons => {
                primary |= name.ends_with(".ico");
                name.ends_with(".ico") || name == "softinfos.txt"
            }
            Layout::MusicUpdate => {
                primary |= name == "qqmusicupforceqmdl.exe";
                matches!(name.as_str(), "qqmusicupforceqmdl.exe" | "qqmusicupconfig")
            }
        }
    });
    // 单独的更新记录、图标清单或下载错误不能证明主体缓存仍存在。
    let needs_primary = matches!(
        layout,
        Layout::Updater
            | Layout::Icons
            | Layout::Symbols
            | Layout::MusicUpdate
            | Layout::LenovoDefinitions
    );
    Ok(valid && (!needs_primary || primary))
}

/// 读取全量候选，不受洞察摘要每组只保留前 25 项的限制。
pub fn cleanup_candidates(conn: &Connection, id: i64, rules: &Rules) -> Result<CleanupScan> {
    cleanup_with_peers(conn, id, rules, &[])
}

// 部分索引和查询共用完整条件。内置名称或保护掩码变化后，SQLite 会自动回退到原表。
pub(super) fn cleanup_filter(include_protected: bool) -> Result<String> {
    // SQLite 的部分索引不允许参数和子查询。这里只引用编译进程序的名称，不拼接用户路径。
    let mut names = Rules::scan_names()?
        .into_iter()
        .map(|name| format!("'{}'", name.replace('\'', "''")))
        .collect::<Vec<_>>();
    names.sort_unstable();
    let names = names.join(",");
    let protected = if include_protected {
        "deletability='do_not_delete' OR "
    } else {
        ""
    };
    Ok(format!(
        "({protected}attrs & {SPECIAL} <> 0 OR deletability='official_tool_only'
           OR (system_scope<>'system_core' AND (bytes IS NULL OR bytes>0 OR size_state='partial')
             AND ((deletability IN ('deletable','conditional_delete')
               AND (junk_class IN ('junk','suspected_junk','rebuildable_cache','log_temp')
                    OR purpose IN ('dependency_store','build_output')))
               OR (deletability='unknown' AND lower(name) IN ({names})))))"
    ))
}

pub(super) fn index_cleanup(conn: &Connection) -> Result<()> {
    // 系统盘大部分目录受保护。按带分隔符的路径查子树，避免每次扫描复制并排序全部保护项。
    conn.execute_batch(&format!(
        "CREATE INDEX directory_cleanup ON directory(snapshot,id,search,deletability,attrs) WHERE {};",
        cleanup_filter(false)?
    ))?;
    if !super::has_schema_index(conn, "main", "directory_full_path")? {
        conn.execute_batch(
            r"CREATE INDEX directory_protected ON directory(snapshot,search||'\') WHERE deletability='do_not_delete';",
        )?;
    }
    Ok(())
}

pub(crate) fn cleanup_with_peers(
    conn: &Connection,
    id: i64,
    rules: &Rules,
    peers: &[Snapshot],
) -> Result<CleanupScan> {
    cleanup_with_hints(conn, id, rules, peers, &mut HashSet::new())
}

pub(crate) fn cleanup_with_hints(
    conn: &Connection,
    id: i64,
    rules: &Rules,
    peers: &[Snapshot],
    hinted: &mut HashSet<i64>,
) -> Result<CleanupScan> {
    let info = super::snapshot(conn, id)?;
    if info.scope.eq_ignore_ascii_case(r"C:\") {
        // 只按原规则选文件，目录分析不能补入整棵子树或覆盖原表的排除条件。
        return scan_diskacc(conn, &info, rules, CleanupMode::System, peers);
    }
    directory_scan(conn, id, rules, peers, hinted)
}

#[cfg(test)]
pub(super) fn directory_candidates(conn: &Connection, id: i64, rules: &Rules) -> Result<CleanupScan> {
    directory_scan(conn, id, rules, &[], &mut HashSet::new())
}

fn directory_scan(
    conn: &Connection,
    id: i64,
    rules: &Rules,
    peers: &[Snapshot],
    hinted: &mut HashSet<i64>,
) -> Result<CleanupScan> {
    let special = SPECIAL;
    let schema = files::bind(conn, id)?;
    let full = super::has_schema_index(conn, &schema, "directory_full_path")?;
    let indexed = full || super::has_schema_index(conn, &schema, "directory_protected")?;
    let mut stmt = conn.prepare(&format!(
        "SELECT id,search,deletability,attrs FROM {schema}.directory
         WHERE snapshot=?1 AND {}",
        cleanup_filter(!indexed)?
    ))?;
    let mut rows = stmt.query([id])?;
    let mut protected = Vec::new();
    let mut links = HashSet::new();
    let mut candidates = Vec::new();
    let mut hints = HashMap::new();
    let references = rules.protected_scan_paths();
    let mut reference_ids = Vec::new();
    let mut official = Vec::new();
    while let Some(row) = rows.next()? {
        let mut path: String = row.get(1)?;
        let policy: String = row.get(2)?;
        let attrs: Option<u32> = row.get(3)?;
        let special_path = attrs.is_some_and(|bits| bits & special != 0);
        let node: i64 = row.get(0)?;
        let tool_only = policy == "official_tool_only";
        if tool_only && !special_path {
            official.push((path.clone(), node));
        }
        // 只读目录同时挡住父目录全选和子目录里的文件规则。
        if special_path || tool_only {
            links.insert(path.clone());
        } else if policy == "do_not_delete" && references.contains_key(&path) {
            reference_ids.push(node);
        }
        // 路径末尾补分隔符，避免 Cache-old 排在 Cache 与它的子目录之间。
        path.push('\\');
        if special_path || tool_only || policy == "do_not_delete" {
            protected.push((path, node));
            continue;
        }
        if policy == "unknown" {
            let Some(hint) = rules.scan_hint(Path::new(&path), attrs) else {
                continue;
            };
            if hint.classification.deletability == Deletability::OfficialToolOnly {
                links.insert(path.trim_end_matches('\\').to_owned());
                protected.push((path, node));
                continue;
            }
            hints.insert(node, hint);
        }
        candidates.push((path, node));
    }
    protected.sort_unstable();
    candidates.sort_unstable();
    let mut lookup = if indexed {
        let (exact_path, subtree) = if full {
            (
                "search=?2",
                r"(search=?2 OR (search >= ?2||'\' AND search < ?3))",
            )
        } else {
            (
                r"search||'\'=?2||'\'",
                r"search||'\' >= ?2||'\' AND search||'\' < ?3",
            )
        };
        let mut exact = conn.prepare(&format!(
            "SELECT id FROM {schema}.directory WHERE snapshot=?1 AND deletability='do_not_delete'
             AND {exact_path} AND (coalesce(attrs,0) & ?3)=0"
        ))?;
        for path in references.keys() {
            let mut rows = exact.query(params![id, path, special])?;
            while let Some(row) = rows.next()? {
                reference_ids.push(row.get(0)?);
            }
        }
        reference_ids.sort_unstable();
        Some(conn.prepare(&format!(
            "SELECT id FROM {schema}.directory WHERE snapshot=?1 AND deletability='do_not_delete'
             AND {subtree} AND (coalesce(attrs,0) & ?4)=0"
        ))?)
    } else {
        None
    };
    let mut protected_below = |path: &str, limit: usize| -> Result<Vec<i64>> {
        // 旧快照的保护项和所有链接均已在初筛读入。新索引只补查当前路径及其子项。
        let start = protected.partition_point(|(p, _)| p.as_str() < path);
        let mut nodes: Vec<_> = protected[start..]
            .iter()
            .take_while(|(p, _)| p.starts_with(path))
            .take(limit)
            .map(|(_, node)| *node)
            .collect();
        if let Some(stmt) = &mut lookup
            && nodes.len() < limit
        {
            // 二进制排序中 ']' 紧跟 '\'，因此 Cache-old 和 Cache2 都不在范围内。
            let root = path.strip_suffix('\\').expect("路径已补分隔符");
            let mut rows = stmt.query(params![id, root, format!("{root}]"), special])?;
            while nodes.len() < limit
                && let Some(row) = rows.next()?
            {
                nodes.push(row.get(0)?);
            }
        }
        Ok(nodes)
    };
    let mut ids = Vec::new();
    let mut covered = None::<String>;
    for (path, node) in candidates {
        if covered
            .as_ref()
            .is_some_and(|parent| path.starts_with(parent))
        {
            continue;
        }
        // 保护项会排除包含它的父候选。链接和云占位还必须排除入口下的所有路径。
        if under_link(&path, &links) {
            continue;
        }
        if !protected_below(&path, 1)?.is_empty() {
            let current = rules.explain(Path::new(&path), None);
            let Some(context) = app_context(&current) else {
                continue;
            };
            let stored = directories_by_ids(conn, id, &[node])?;
            if stored.first().and_then(|d| app_context(&d.attribution)) != Some(context) {
                continue;
            }
            let children = protected_below(&path, usize::MAX)?;
            let items = directories_by_ids(conn, id, &children)?;
            if items.len() != children.len()
                || items.iter().any(|d| {
                    d.attributes.is_some_and(|a| a & special != 0)
                        || !inherited_context(&d.attribution, context)
                        || !inherited_context(
                            &rules.explain(Path::new(&d.path), d.attributes),
                            context,
                        )
                })
            {
                continue;
            }
        }
        if let Some(hint) = hints.get(&node)
            && !matches_files(conn, id, node, hint, special)?
        {
            continue;
        }
        covered = Some(path);
        ids.push(node);
    }
    // 旧快照可能还没有新增路径的用途说明，只在本次报告中补充。
    let mut rows = directories_by_ids(conn, id, &ids)?;
    for row in &mut rows {
        if let Some(at) = hints.remove(&row.id) {
            hinted.insert(row.id);
            row.attribution = at;
        }
    }
    let mut displayed = directories_by_ids(conn, id, &reference_ids)?;
    displayed.retain_mut(|d| {
        let path = d.path.to_lowercase();
        let Some(label) = references.get(&path) else {
            return false;
        };
        if under_link(&path, &links)
            || d.bytes.as_deref() == Some("0")
            || d.attribution.classification.deletability != Deletability::DoNotDelete
        {
            return false;
        }
        let c = &mut d.attribution.classification;
        c.summary = format!("{label}。{}", c.summary);
        c.precondition = Some("受保护，仅用于核对占用，不计入清理候选。".into());
        true
    });
    let official: Vec<_> = official.into_iter().filter_map(|(path, node)| {
        let parent = Path::new(&path).parent()?.to_str()?;
        (!under_link(parent, &links)).then_some(node)
    }).collect();
    displayed.extend(directories_by_ids(conn, id, &official)?);
    let mut report = CleanupScan {
        candidates: rows,
        protected: displayed,
        ..Default::default()
    };
    review::scan(conn, id, rules, &mut report, &links, special, peers)?;
    if report.references.is_empty() {
        return Ok(report);
    }
    // 对照目录不能包含已保护的子项或其他组已经展示的内容。
    let mut occupied = HashSet::new();
    for path in report
        .candidates
        .iter()
        .map(|d| &d.path)
        .chain(report.retained.iter().map(|d| &d.path))
        .chain(report.files.iter().map(|f| &f.path))
    {
        occupied.extend(
            Path::new(path)
                .ancestors()
                .map(|p| p.to_string_lossy().to_lowercase()),
        );
    }
    report
        .references
        .sort_by_cached_key(|d| format!("{}\\", d.path.to_lowercase()));
    let mut parent = String::new();
    for d in std::mem::take(&mut report.references) {
        let mut path = d.path.to_lowercase();
        if occupied.contains(&path) || (!parent.is_empty() && path.starts_with(&parent)) {
            continue;
        }
        path.push('\\');
        if !protected_below(&path, 1)?.is_empty() {
            continue;
        }
        parent = path;
        report.references.push(d);
    }
    Ok(report)
}

fn under_link(path: &str, links: &HashSet<String>) -> bool {
    Path::new(path)
        .ancestors()
        .any(|p| links.contains(p.to_string_lossy().as_ref()))
}
