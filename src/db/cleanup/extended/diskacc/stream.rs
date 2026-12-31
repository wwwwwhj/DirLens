//! 目录只用于本卷的路径展开。文件按 Everything 页匹配，未命中的行不进入数据库。
use super::*;
use crate::db::hits;
use CleanupMode::*;

// 大文件和疑似重复两张规则表的最低门槛。更小的文件只有目录规则可能命中。
pub(crate) const SIZE_MIN: i64 = 2 << 20;

const SPECIAL: u32 = super::super::super::SPECIAL;

pub(crate) type Children<'a> = dyn Fn(&Path, &mut dyn FnMut(NativeRow) -> bool) -> Result<()> + 'a;

pub(super) fn settings_paths(
    children: &Children<'_>,
    dir: &Path,
    kind: &str,
) -> Result<Vec<PathBuf>> {
    let selector = Selector {
        kind: kind.into(),
        ..Default::default()
    };
    let mut paths = Vec::new();
    let mut remaining = 64;
    children(dir, &mut |row| {
        let Some(name) = row.path.file_name().and_then(|s| s.to_str()) else {
            return false;
        };
        let wanted = if kind == "qq" {
            name.eq_ignore_ascii_case("UserDataInfo.ini")
        } else {
            name.to_ascii_lowercase().ends_with(".ini")
        };
        if !wanted || !valid_path_segment(name) {
            return false;
        }
        if let (Some(size @ 1..=4194304), Some(modified @ 1..), Some(attrs)) =
            (row.bytes, row.modified, row.attributes)
            && attrs & SPECIAL == 0
        {
            paths.extend(settings::indexed_values(
                &row.path,
                size as u64,
                modified as u64,
                &selector,
                false,
            ));
        }
        remaining -= 1;
        kind == "qq" || remaining == 0
    })?;
    Ok(paths)
}

// Everything 按父路径分页，连续目录通常共享很长的前缀。每块只存一次前缀，排序只移动偏移量。
struct Paths {
    text: String,
    prefix: usize,
}

struct Entry {
    block: u32,
    start: u32,
    end: u32,
    attrs: u32,
}

impl Entry {
    fn parts<'a>(&self, blocks: &'a [Paths]) -> (&'a str, &'a str) {
        let block = &blocks[self.block as usize];
        (
            &block.text[..block.prefix],
            &block.text[self.start as usize..self.end as usize],
        )
    }
}

// 块边界可能落在不同层级，比较时必须按拼接后的完整路径排序。
fn compare((a, b): (&str, &str), (c, d): (&str, &str)) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    fn joined(head: &[u8], tail: &[u8], flat: &[u8]) -> Ordering {
        let n = head.len().min(flat.len());
        head[..n].cmp(&flat[..n]).then_with(|| {
            if n < head.len() {
                Ordering::Greater
            } else {
                tail.cmp(&flat[n..])
            }
        })
    }
    let (a, c) = (a.as_bytes(), c.as_bytes());
    let n = a.len().min(c.len());
    a[..n]
        .cmp(&c[..n])
        .then_with(|| match a.len().cmp(&c.len()) {
            Ordering::Equal => b.cmp(d),
            Ordering::Greater => joined(&a[n..], b.as_bytes(), d.as_bytes()),
            Ordering::Less => joined(&c[n..], d.as_bytes(), b.as_bytes()).reverse(),
        })
}

#[derive(Default)]
pub(crate) struct Directories {
    paths: Vec<Entry>,
    blocks: Vec<Paths>,
    links: HashSet<String>,
    pub(super) chat: Vec<String>,
}

impl Directories {
    pub(crate) fn reserve(&mut self, total: u32) {
        if self.paths.is_empty() {
            self.paths.reserve_exact(total as usize);
        }
    }

    fn block(&mut self, rows: &[(String, Option<u32>)]) {
        let Some((first, _)) = rows.first() else {
            return;
        };
        let mut n = first.len();
        let mut size = 0;
        for (path, _) in rows {
            size += path.len();
            n = first.as_bytes()[..n]
                .iter()
                .zip(path.as_bytes())
                .take_while(|(a, b)| a == b)
                .count();
        }
        while !first.is_char_boundary(n) {
            n -= 1;
        }
        let mut text = String::with_capacity(size - n * (rows.len() - 1));
        text.push_str(&first[..n]);
        for (key, attrs) in rows {
            let start = text.len() as u32;
            text.push_str(&key[n..]);
            self.paths.push(Entry {
                block: self.blocks.len() as u32,
                start,
                end: text.len() as u32,
                attrs: attrs.unwrap_or(u32::MAX),
            });
        }
        self.blocks.push(Paths { text, prefix: n });
    }

    pub(crate) fn add(&mut self, info: &Snapshot, rows: Vec<NativeRow>, excluded: &[&Path]) {
        const BLOCK: usize = 16;
        let mut keys: [(String, Option<u32>); BLOCK] = Default::default();
        let mut len = 0;
        for row in rows {
            let Some(path) = row.path.to_str() else {
                continue;
            };
            if path.len() <= info.scope.len()
                || !in_scope(&info.scope, &row.path)
                || !valid_absolute_path(path)
                || excluded
                    .iter()
                    .any(|root| software::path_matches(&row.path, root, true))
            {
                continue;
            }
            let (key, attrs) = &mut keys[len];
            *attrs = row.attributes;
            key.clear();
            if path.is_ascii() {
                key.push_str(path);
                key.make_ascii_lowercase();
            } else {
                *key = path.to_lowercase();
            }
            if row.attributes.is_some_and(|a| a & MASK != 0) {
                self.links.insert(key.clone());
            }
            if matches!(
                key.rsplit('\\').next(),
                Some("wechat files" | "xwechat_files" | "wechatappstore files" | "tencent files")
            ) {
                self.chat.push(key.clone());
            }
            len += 1;
            if len == BLOCK {
                self.block(&keys);
                len = 0;
            }
        }
        self.block(&keys[..len]);
    }

    fn sort(&mut self) {
        let blocks = &self.blocks;
        self.paths
            .sort_unstable_by(|a, b| compare(a.parts(blocks), b.parts(blocks)));
        self.paths
            .dedup_by(|a, b| compare(a.parts(blocks), b.parts(blocks)).is_eq());
        self.chat.sort_unstable();
        self.chat.dedup();
    }

    pub(crate) fn prepare(&mut self, info: &mut Snapshot) {
        // Everything 按父路径分页。按完整路径排序后，同一子树连续，父目录可以晚于子目录到达。
        self.sort();
        info.count = self.paths.len() as u32;
    }

    pub(in crate::db::cleanup::extended) fn find(&self, key: &str) -> Option<usize> {
        self.paths
            .binary_search_by(|p| compare(p.parts(&self.blocks), (key, "")))
            .ok()
    }

    pub(in crate::db::cleanup::extended) fn allowed(&self, key: &str, mask: u32) -> bool {
        self.find(key)
            .is_some_and(|i| self.paths[i].attrs & mask == 0)
    }

    fn subtree(&self, key: &str, mut visit: impl FnMut(&str, &str, u32)) {
        let prefix = format!("{}\\", key.trim_end_matches('\\'));
        let start = self
            .paths
            .partition_point(|p| compare(p.parts(&self.blocks), (&prefix, "")).is_lt());
        let mut path = String::new();
        for entry in &self.paths[start..] {
            let (head, tail) = entry.parts(&self.blocks);
            path.clear();
            path.push_str(head);
            path.push_str(tail);
            let Some(name) = path.strip_prefix(&prefix) else {
                break;
            };
            visit(&path, name, entry.attrs);
        }
    }

    pub(in crate::db::cleanup::extended) fn children(&self, key: &str) -> Vec<String> {
        let mut children = Vec::new();
        if key.ends_with('\\') || self.find(key).is_some() {
            self.subtree(key, |_, name, _| {
                if !name.contains('\\') {
                    children.push(name.to_owned())
                }
            });
        }
        children
    }

    pub(super) fn walk(&self, key: &str, depth: u8, mut visit: impl FnMut(String)) {
        visit(key.to_owned());
        if depth == 0 {
            return;
        }
        self.subtree(key, |path, tail, attrs| {
            if attrs & MASK != 0 {
                return;
            }
            // 不能越过缺失、离线或重解析的中间目录。
            let mut levels = 1;
            if tail.match_indices('\\').all(|(i, _)| {
                levels += 1;
                levels <= usize::from(depth)
                    && self.allowed(&path[..path.len() - tail.len() + i], MASK)
            }) {
                visit(path.to_owned());
            }
        });
    }
}

pub(crate) struct Report {
    pub info: Snapshot,
    pub signature: Vec<u8>,
    pub pages: Vec<db::derived::Packed>,
    pub duplicates: Vec<FileEntry>,
}

pub(crate) struct Matcher<'a> {
    dirs: &'a Directories,
    info: &'a Snapshot,
    rules: &'a Rules,
    targets: Vec<(CleanupMode, BTreeMap<String, Filters>, hits::Pages)>,
    large: sizes::Matcher,
    large_pages: hits::Pages,
    duplicate: sizes::Matcher,
    duplicates: Vec<FileEntry>,
    signature: Vec<u8>,
    previous: HashSet<String>,
}

impl<'a> Matcher<'a> {
    pub(crate) fn new(
        dirs: &'a Directories,
        info: &'a Snapshot,
        rules: &'a Rules,
        signature: Vec<u8>,
        children: Option<&Children<'_>>,
    ) -> Result<Self> {
        let resolver =
            |mask| Resolver::from_source(Source::Live(dirs), info, rules, &dirs.links, mask);
        let mut data = Evidence::default();
        let probe = |dir: &Path, filter: &Filter| {
            let mut matched = false;
            if let Some(children) = children {
                children(dir, &mut |row| {
                    matched = row.attributes.is_some_and(|a| a & MASK == 0)
                        && row
                            .path
                            .file_name()
                            .and_then(|s| s.to_str())
                            .is_some_and(|s| valid_path_segment(s) && filter.matches(s, None));
                    matched
                })?;
            }
            Ok(matched)
        };
        let live = children.is_some() && rules.scan_catalog().observed != 0;
        if let Some(children) = children.filter(|_| live) {
            data.os = software::cleanup::windows_version().map(str::to_owned);
            if info.scope.eq_ignore_ascii_case(r"C:\") {
                data.edge_core = software::cleanup::edge_core(rules.scan_catalog());
                data.wechat_install = software::cleanup::wechat_install(rules.scan_catalog());
            }
            // 聊天配置可在其他卷上，目标位置必须在本卷的目录中重新确认。
            data.chat = capture_chat(&resolver(SPECIAL), children)?;
        }
        let mut maps = Vec::new();
        for mode in [System, Wechat, Qq] {
            if mode == System && !info.scope.eq_ignore_ascii_case(r"C:\") {
                continue;
            }
            let mut resolver = resolver(MASK);
            resolver.probe = Some(&probe);
            resolver.collecting = live;
            let map = targets(&mut resolver, mode, &[], &data)?;
            maps.push((mode, map, hits::Pages::default()));
        }
        Ok(Self {
            dirs,
            info,
            rules,
            targets: maps,
            signature,
            large: sizes::Matcher::new(info, rules, Large)?,
            duplicate: sizes::Matcher::new(info, rules, Duplicates)?,
            large_pages: Default::default(),
            duplicates: Vec::new(),
            previous: HashSet::new(),
        })
    }

    pub(crate) fn small_file_roots(&self) -> Vec<PathBuf> {
        // 合并同一顶层目录下的目标。范围可以放宽，不能截断或丢弃任何规则路径。
        let mut roots = BTreeMap::new();
        for key in self.targets.iter().flat_map(|(_, map, _)| map.keys()) {
            let path = Path::new(key);
            if path.parent().is_none() {
                return vec![path.to_owned()];
            }
            let root = roots
                .entry(path.components().nth(2))
                .or_insert_with(|| path.to_owned());
            while !path.starts_with(&*root) {
                if !root.pop() {
                    return vec![self.info.scope.clone().into()];
                }
            }
        }
        roots.into_values().collect()
    }

    pub(crate) fn files(&mut self, rows: Vec<NativeRow>) -> Result<()> {
        let info = self.info;
        let mut current = HashSet::new();
        let mut parent = "";
        let mut search = String::new();
        let mut indexed = false;
        let mut targeted = false;
        for row in &rows {
            let (Some(bytes @ 1..), Some(attrs)) = (row.bytes, row.attributes) else {
                continue;
            };
            if attrs & MASK != 0 {
                continue;
            }
            let Some(path) = row.path.to_str() else {
                continue;
            };
            let Some((dir, name)) = path.rsplit_once('\\') else {
                continue;
            };
            let dir = if dir.len() == 2 { &path[..3] } else { dir };
            if dir != parent {
                parent = dir;
                search = dir.to_lowercase();
                targeted = self
                    .targets
                    .iter()
                    .any(|(_, map, _)| map.contains_key(&search));
                indexed = targeted || dir.eq_ignore_ascii_case(&info.scope);
            }
            if !targeted && bytes < SIZE_MIN {
                continue;
            }
            if !valid_path_segment(name)
                || !in_scope(&info.scope, &row.path)
                || !valid_absolute_path(path)
            {
                continue;
            }
            if !indexed {
                indexed = self.dirs.find(&search).is_some();
                if !indexed {
                    continue;
                }
            }
            // Everything 用重叠分页抵消索引变化，只需记住相邻两页的候选。
            if !current.insert(path) || self.previous.contains(path) {
                continue;
            }
            let file = |attribution| FileEntry {
                path: path.to_owned(),
                name: name.into(),
                bytes: Some(bytes.to_string()),
                attributes: row.attributes,
                modified: row.modified,
                size_state: "indexed",
                attribution,
            };
            if targeted {
                let age = review::age(info.finished, row.modified);
                let lower = name.to_lowercase();
                for (mode, map, pages) in &mut self.targets {
                    if let Some(at) = map.get(&search).and_then(|f| f.classify(&lower, age))
                        && !custom_file(self.rules, &row.path, row.attributes)
                    {
                        pages.push(info, *mode, file(at), &self.signature)?;
                    }
                }
            }
            if bytes >= SIZE_MIN {
                let classify = |m: &sizes::Matcher| {
                    m.classify(
                        self.rules,
                        &info.scope,
                        &self.dirs.links,
                        &row.path,
                        bytes,
                        row.attributes,
                    )
                };
                if let Some(at) = classify(&self.large) {
                    self.large_pages
                        .push(info, Large, file(at), &self.signature)?;
                }
                if let Some(at) = classify(&self.duplicate) {
                    self.duplicates.push(file(at));
                }
            }
        }
        // 只复制可能被下页重读的窗口，页内去重直接借用 SDK 返回的路径。
        // 除了主动重叠的条目，再留一个窗口容纳翻页时索引条数的变化。
        self.previous.clear();
        self.previous.extend(
            rows.iter()
                .rev()
                .take(2 * crate::service::ROLLUP_OVERLAP as usize)
                .filter_map(|r| r.path.to_str())
                .filter(|p| current.contains(p))
                .map(str::to_owned),
        );
        Ok(())
    }

    pub(crate) fn finish(self) -> Result<Report> {
        let info = self.info;
        let mut pages = self.large_pages.finish(info, Large, &self.signature)?;
        for (mode, _, blocks) in self.targets {
            pages.extend(blocks.finish(info, mode, &self.signature)?);
        }
        Ok(Report {
            info: info.clone(),
            pages,
            duplicates: self.duplicates,
            signature: self.signature,
        })
    }
}

#[test]
fn directory_ranges_respect_depth_and_protected_or_missing_parents() {
    let mut dirs = Directories::default();
    for (tail, attrs) in [
        ("keep", Some(16)),
        ("keep\\deep", Some(16)),
        ("keep\\deep\\deeper", Some(16)),
        ("link", Some(crate::inspect::ATTR_REPARSE_POINT)),
        ("link\\hidden", Some(16)),
        ("unknown", None),
        ("unknown\\hidden", Some(16)),
        ("missing\\hidden", Some(16)),
    ] {
        dirs.block(&[(format!(r"d:\cache\{tail}"), attrs)]);
    }
    dirs.block(&[
        (r"d:\cache2\other".into(), Some(16)),
        (r"d:\cache\keep".into(), Some(16)),
    ]);
    dirs.sort();
    let mut found = Vec::new();
    dirs.walk(r"d:\cache", 2, |key| found.push(key));
    assert_eq!(
        found,
        [r"d:\cache", r"d:\cache\keep", r"d:\cache\keep\deep"]
    );
}

#[test]
fn shared_prefix_order_matches_whole_paths_at_every_split() {
    let paths = [
        r"d:\",
        r"d:\聊天",
        r"d:\聊",
        r"d:\聊天\🙂",
        r"d:\聊天\🙃",
        r"d:\聊天2",
        r"d:\镂",
    ];
    for a in paths {
        for b in paths {
            for (i, _) in a.char_indices().chain([(a.len(), ' ')]) {
                for (j, _) in b.char_indices().chain([(b.len(), ' ')]) {
                    assert_eq!(compare(a.split_at(i), b.split_at(j)), a.cmp(b));
                }
            }
        }
    }
}
