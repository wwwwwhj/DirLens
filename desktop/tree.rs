use dir_lens::{
    db::{self, Cursor, Mode, Sort, View},
    model::{Attribution, FileSort, Result, Snapshot},
    service::Service,
};
use std::{cell::OnceCell, collections::HashMap};

pub const LIMIT: u32 = 100;

#[derive(Clone)]
pub struct Entry {
    pub id: Option<i64>,
    pub parent: Option<i64>,
    pub parent_bytes: Option<String>,
    pub children: bool,
    pub name: String,
    pub path: String,
    pub bytes: Option<String>,
    pub state: &'static str,
    pub attrs: Option<u32>,
    pub modified: Option<i64>,
    pub info: Attribution,
}

#[derive(Clone)]
pub enum Load {
    Root,
    Children(i64),
    Directories(Cursor),
    Files(Option<i64>, u32),
}

#[derive(Clone)]
pub enum Item {
    Entry(Box<Entry>),
    More(Load, String),
    Empty(i64),
}

pub struct Row {
    pub depth: usize,
    pub item: Item,
}

impl Row {
    pub fn entry(&self) -> Option<&Entry> {
        match &self.item {
            Item::Entry(e) => Some(e),
            _ => None,
        }
    }

    pub fn key(&self) -> (u8, Option<i64>, u32, &str) {
        match &self.item {
            Item::Entry(e) => (0, e.id, 0, &e.path),
            Item::More(Load::Directories(c), _) => (1, c.view.parent, c.offset, ""),
            Item::More(Load::Files(parent, offset), _) => (2, *parent, *offset, ""),
            Item::Empty(id) => (3, Some(*id), 0, ""),
            Item::More(..) => unreachable!(),
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Quick {
    #[default]
    All,
    Purpose(dir_lens::model::Purpose),
    Protected,
    System,
    Missing,
}

#[derive(Clone)]
pub struct Filter {
    pub quick: Quick,
    // 固定本轮筛选的截止时间，翻页时避免临界项目移动。
    pub age: Option<(u16, i64)>,
    pub exact: Option<String>,
    pub mode: Mode,
    pub software: Option<String>,
    pub query: String,
    pub root: Option<i64>,
    pub sort: Sort,
    pub files: bool,
}

impl Default for Filter {
    fn default() -> Self {
        Self {
            quick: Quick::All,
            age: None,
            exact: None,
            mode: Mode::Branch,
            software: None,
            query: String::new(),
            root: None,
            sort: Sort::Largest,
            files: true,
        }
    }
}

impl Filter {
    pub fn hierarchical(&self) -> bool {
        self.age.is_none() && self.query.is_empty() && self.all_categories()
    }
    pub fn can_show_files(&self) -> bool {
        self.all_categories() && (self.query.is_empty() || self.age.is_some())
    }
    fn all_categories(&self) -> bool {
        self.mode == Mode::Branch
            && self.software.is_none()
            && self.quick == Quick::All
    }
    pub fn read(&self, svc: &Service, snap: &Snapshot, load: &Load) -> Result<Vec<Item>> {
        if matches!(load, Load::Root)
            && let Some(path) = self.exact.clone()
        {
            let id = snap.id;
            let d = svc.db.read(move |c| db::find_directory(c, id, &path))?;
            return Ok(vec![Item::from(d)]);
        }
        let parent = match load {
            Load::Children(id) => Some(*id),
            Load::Directories(c) => c.view.parent,
            Load::Files(p, _) => *p,
            Load::Root => self.root,
        };
        let mut rows = Vec::new();
        let id = snap.id;
        if !matches!(load, Load::Files(..)) {
            let cursor = if let Load::Directories(c) = load {
                Some(c.clone())
            } else {
                None
            };
            let view = View {
                parent,
                modified_through: self.age.map(|(_, cutoff)| cutoff),
                mode: if self.mode == Mode::Branch && !self.hierarchical() {
                    Mode::All
                } else {
                    self.mode.clone()
                },
                purpose: match self.quick {
                    Quick::Purpose(purpose) => Some(purpose),
                    _ => None,
                },
                system_only: self.quick == Quick::System,
                missing_size: self.quick == Quick::Missing,
                deletability: match self.quick {
                    Quick::Protected => Some(dir_lens::model::Deletability::DoNotDelete),
                    _ => None,
                },
                software: self.software.clone(),
                search: self.query.clone(),
                sort: self.sort.clone(),
                ..View::default()
            };
            let rev = snap.revision;
            let page = svc
                .db
                .directory_page(id, rev, view, cursor, LIMIT)?;
            rows.extend(page.rows.into_iter().map(Item::from));
            if let Some(c) = page.next {
                rows.push(Item::More(Load::Directories(c), "加载更多目录…".into()));
            }
        }
        if self.files
            && self.can_show_files()
            && !matches!(load, Load::Directories(_))
        {
            let offset = if let Load::Files(_, n) = load { *n } else { 0 };
            let sort = match self.sort {
                Sort::Name => FileSort::NameAsc,
                Sort::NameDesc => FileSort::NameDesc,
                Sort::Oldest => FileSort::DateModifiedAsc,
                Sort::Newest => FileSort::DateModifiedDesc,
                Sort::Smallest => FileSort::SizeAsc,
                _ => FileSort::SizeDesc,
            };
            if let Some((_, cutoff)) = self.age {
                let view = View {
                    modified_through: Some(cutoff),
                    sort: self.sort.clone(),
                    search: self.query.clone(),
                    ..View::default()
                };
                let page = svc.aged_files(id, view, offset, LIMIT + 1)?;
                let more = page.len() > LIMIT as usize;
                for f in page.into_iter().take(LIMIT as usize) {
                    rows.push(Item::file(f.file, f.parent, f.parent_bytes));
                }
                if more {
                    rows.push(Item::More(Load::Files(None, offset + LIMIT), "加载更多文件…".into()));
                }
            } else if let Some(page) = svc.local_directory_files(id, parent, sort, offset, LIMIT)? {
                let parent_bytes = if page.rows.is_empty() {
                    None
                } else if let Some(node) = parent {
                    let d = svc
                        .db
                        .read(move |conn| db::node(conn, id, node).map(|d| d.directory))?;
                    if d.size_state == "partial" {
                        None
                    } else {
                        d.bytes
                    }
                } else {
                    snap.volume_used_bytes.clone()
                };
                for f in page.rows {
                    rows.push(Item::file(f, parent, parent_bytes.clone()));
                }
                if let Some(next) = page.next_offset {
                    rows.push(Item::More(
                        Load::Files(parent, next),
                        format!("加载更多文件 · 已读 {next} / {}", page.total_count),
                    ));
                }
            }
        }
        if rows.is_empty()
            && let Some(parent) = parent
            && !matches!(load, Load::Files(..))
        {
            rows.push(Item::Empty(parent));
        }
        Ok(rows)
    }
}

impl Item {
    fn file(f: dir_lens::model::FileEntry, parent: Option<i64>, parent_bytes: Option<String>) -> Self {
        Self::Entry(Box::new(Entry {
            id: None,
            parent,
            parent_bytes,
            children: false,
            name: f.name,
            path: f.path,
            bytes: f.bytes,
            state: f.size_state,
            attrs: f.attributes,
            modified: f.modified,
            info: f.attribution,
        }))
    }
}

#[derive(Default)]
pub struct RowStats {
    pub dirs: usize,
    pub files: usize,
    pub deepest: usize,
}

#[derive(Default)]
pub struct Tree {
    pub rows: Vec<Row>,
    stats: OnceCell<RowStats>,
    pub selected: usize,
    pub filter: Filter,
    pub cache: HashMap<i64, Vec<Item>>,
}

impl Tree {
    pub fn clear_rows(&mut self) {
        self.rows.clear();
        self.cache.clear();
        self.selected = 0;
        self.stats.take();
    }

    pub fn stats(&self) -> &RowStats {
        // 缩进和状态栏共享统计，滚动和动画帧只需访问可见行。
        self.stats.get_or_init(|| {
            let mut stats = RowStats::default();
            for row in &self.rows {
                stats.deepest = stats.deepest.max(row.depth);
                if let Some(e) = row.entry() {
                    if e.id.is_some() {
                        stats.dirs += 1;
                    } else {
                        stats.files += 1;
                    }
                }
            }
            stats
        })
    }

    pub fn entry(&self) -> Option<&Entry> {
        self.rows.get(self.selected)?.entry()
    }
    pub fn open(&self, i: usize) -> bool {
        self.rows
            .get(i + 1)
            .is_some_and(|r| r.depth > self.rows[i].depth)
    }
    pub fn expandable(&self, e: &Entry) -> bool {
        e.id.is_some() && (e.children || self.filter.files) && self.filter.hierarchical()
    }

    pub fn apply(&mut self, load: Load, items: Vec<Item>) {
        self.stats.take();
        match load {
            Load::Root => {
                self.cache.clear();
                self.selected = 0;
                self.rows
                    .splice(0..self.rows.len(), items.into_iter().map(|item| Row { depth: 0, item }));
            }
            Load::Children(parent_id) => {
                if self.cache.len() >= 256 {
                    self.cache.clear();
                }
                self.cache.insert(parent_id, items.clone());
                let Some(i) = self
                    .rows
                    .iter()
                    .position(|r| r.entry().is_some_and(|e| e.id == Some(parent_id)))
                else {
                    return;
                };
                if self.open(i) {
                    return;
                }
                let depth = self.rows[i].depth + 1;
                let inserted = items.len();
                self.rows
                    .splice(i + 1..i + 1, items.into_iter().map(|item| Row { depth, item }));
                if self.selected > i {
                    self.selected += inserted;
                }
            }
            Load::Directories(cursor) => {
                let Some(idx) = self.rows.iter().position(|r| {
                    matches!(
                        &r.item,
                        Item::More(Load::Directories(c), _)
                            if c.view.parent == cursor.view.parent && c.offset == cursor.offset
                    )
                }) else {
                    return;
                };
                let depth = self.rows[idx].depth;
                let inserted = items.len();
                self.rows
                    .splice(idx..idx + 1, items.into_iter().map(|item| Row { depth, item }));
                if self.selected > idx {
                    self.selected = self.selected.saturating_add(inserted).saturating_sub(1);
                }
                self.selected = self.selected.min(self.rows.len().saturating_sub(1));
            }
            Load::Files(parent, offset) => {
                let Some(idx) = self.rows.iter().position(|r| {
                    matches!(
                        &r.item,
                        Item::More(Load::Files(p, o), _) if *p == parent && *o == offset
                    )
                }) else {
                    return;
                };
                let depth = self.rows[idx].depth;
                let inserted = items.len();
                self.rows
                    .splice(idx..idx + 1, items.into_iter().map(|item| Row { depth, item }));
                if self.selected > idx {
                    self.selected = self.selected.saturating_add(inserted).saturating_sub(1);
                }
                self.selected = self.selected.min(self.rows.len().saturating_sub(1));
            }
        }
    }

    pub fn activate(&mut self) -> Option<Load> {
        let i = self.selected;
        let row = self.rows.get(i)?;
        match &row.item {
            Item::More(load, _) => Some(load.clone()),
            Item::Entry(e) if self.expandable(e) => {
                self.stats.take();
                if !self.open(i) {
                    let id = e.id?;
                    if let Some(items) = self.cache.get(&id).cloned() {
                        let depth = row.depth + 1;
                        self.rows
                            .splice(i + 1..i + 1, items.into_iter().map(|item| Row { depth, item }));
                        return None;
                    }
                    return Some(Load::Children(id));
                }
                let count = self.rows[i + 1..]
                    .iter()
                    .take_while(|r| r.depth > row.depth)
                    .count();
                self.rows.drain(i + 1..i + 1 + count);
                None
            }
            _ => None,
        }
    }
    pub fn left(&mut self) {
        let i = self.selected;
        if self.open(i) {
            self.activate();
        } else if let Some(p) = self.rows[..i]
            .iter()
            .rposition(|r| r.depth < self.rows[i].depth)
        {
            self.selected = p;
        }
    }
}
impl From<dir_lens::model::Directory> for Item {
    fn from(d: dir_lens::model::Directory) -> Self {
        Item::Entry(Box::new(Entry {
            id: Some(d.id),
            parent: d.parent_id,
            parent_bytes: d.parent_bytes,
            children: d.has_children,
            name: d.name,
            path: d.path,
            bytes: d.bytes,
            state: d.size_state,
            attrs: d.attributes,
            modified: d.modified,
            info: d.attribution,
        }))
    }
}
