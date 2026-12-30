mod selection;
use selection::{Choice, Totals};

use crate::{
    Lens, Work, icons,
    theme::{self, Palette},
    view::WorkspaceScroll,
    zh::*,
};
use cpui::{Color, IconName as Icon, Rect, Sizing, Ui};
use dir_lens::{
    db,
    model::*,
    service::Service,
    settings::{CleanupIconSize, Unit},
};
use std::{
    cmp::Reverse,
    collections::{BTreeMap, HashMap},
    ops::Range,
    path::{Path, PathBuf},
    sync::mpsc::Sender,
};

pub fn scan(svc: &Service) -> Result<Option<Report>> {
    let scans = svc.cleanup_snapshots()?;
    Ok((!scans.is_empty()).then(|| Report::new(scans)))
}

const BATCH: u32 = 128;

#[derive(Clone, PartialEq)]
pub struct FileQuery {
    snapshot: (i64, u32),
    path: String,
    offset: u32,
}

pub struct FileRows {
    total: u32,
    rows: Vec<(String, Option<String>)>,
}

impl FileQuery {
    pub fn read(&self, svc: &Service) -> Result<FileRows> {
        let (id, revision) = self.snapshot;
        let path = PathBuf::from(&self.path);
        let offset = self.offset;
        svc.db.read(move |conn| {
            let info = db::snapshot(conn, id)?;
            info.require_current()?;
            if info.revision != revision || !in_scope(&info.scope, &path) {
                return Err(Error::new("snapshot_stale", "快照已更新，请重新扫描。"));
            }
            if !db::has_files(conn, id)? {
                return Err(Error::new(
                    "file_index",
                    "此快照没有完整的文件索引，请更新快照。",
                ));
            }
            let (total, files) = db::subtree_files_page(conn, id, &path, offset, BATCH)?;
            Ok(FileRows {
                total,
                rows: files
                    .into_iter()
                    .map(|f| {
                        (
                            f.path.to_string_lossy().into_owned(),
                            f.bytes.map(|b| b.to_string()),
                        )
                    })
                    .collect(),
            })
        })
    }
}

#[derive(Default)]
struct FileList {
    query: Option<FileQuery>,
    total: Option<u32>,
    rows: Vec<(String, Option<String>)>,
    error: Option<String>,
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Card {
    App(String),
    Directory(String),
}

#[derive(Default)]
struct Group {
    card: Option<Card>,
    bytes: u128,
    missing: usize,
    rows: Vec<(FileEntry, Choice)>,
    available: usize,
    picked: Totals,
}

struct Category {
    title: &'static str,
    groups: Range<usize>,
    bytes: u128,
    missing: usize,
    directories: usize,
    collapsed: bool,
}

#[derive(Default)]
pub struct Report {
    pub volumes: Vec<Snapshot>,
    hidden: Vec<(&'static str, Group)>,
    histories: Vec<i64>,
    retained_files: HashMap<String, Vec<(String, u64)>>,
    files: FileList,
    groups: Vec<(&'static str, Group)>,
    breakdown: Vec<Category>,
    candidates: usize,
    open_group: Option<usize>,
    expanded: Option<usize>,
    ascending: bool,
    explorer_history: bool,
    pub count: usize,
    pub bytes: u128,
    pub missing: usize,
}

fn category(at: &Attribution) -> &'static str {
    use Purpose::*;
    use SoftwareCategory::*;
    match (at.purpose, at.classification.software_category) {
        (Log, _) => "日志与诊断",
        (Temporary, _) => "临时文件",
        (InstallerRecovery, _) => "安装与更新包",
        (DependencyStore | BuildOutput, _) | (Cache, Development) => "开发工具与构建",
        (Cache, Driver) => "驱动与显卡缓存",
        (Cache, Browser) => "浏览器缓存",
        (Cache, System) => "系统缓存",
        (Cache, _) => "应用缓存",
        _ => "其他待核对项",
    }
}

fn size(row: &FileEntry) -> Option<u128> {
    match row.size_state {
        "indexed" | "rolled_up" => row.bytes.as_ref()?.parse().ok(),
        _ => None,
    }
}

fn owner(at: &Attribution) -> Option<&str> {
    if !at.conflicts.is_empty() || matches!(at.owner_level, Level::Unknown | Level::Conflicting) {
        return None;
    }
    at.candidates
        .iter()
        .find(|o| o.level == at.owner_level)
        .map(|o| o.name.trim())
        .filter(|name| !name.is_empty())
}

const PROTECTED: &str = "保护项（不计入）";
const DIRECTORIES: &str = "目录对照（不计入）";
const RETAINED: &str = "扩展命中（保留）";
const FILES: &str = "文件核对（不计入）";

impl Group {
    fn set(&mut self, checked: bool) {
        for (_, choice) in &mut self.rows {
            choice.set(checked);
        }
        self.recount();
    }

    fn recount(&mut self) {
        self.picked = self.rows.iter().map(|(_, choice)| choice.picked).sum();
    }

    fn total(&self, unit: &Unit) -> String {
        total(self.bytes, self.missing, self.rows.len(), unit)
    }

    fn name<'a>(&'a self, title: &'a str) -> &'a str {
        match &self.card {
            Some(Card::App(name) | Card::Directory(name)) => name,
            None => title,
        }
    }

    fn icon(&self, ui: &mut Ui<'_>, title: &str, size: f32) {
        if let Some(Card::App(app)) = &self.card {
            icons::software(ui, app, size);
        } else {
            Self::category_icon(ui, title, size);
        }
    }

    fn category_icon(ui: &mut Ui<'_>, title: &str, size: f32) {
        let p = Palette::of(&ui.theme());
        let (icon, (bg, fg)) = match title {
            "日志与诊断" => (Icon::FileText, p.cache),
            "临时文件" => (Icon::Hourglass, p.suspect),
            "安装与更新包" => (Icon::FilePackage, p.safe),
            "开发工具与构建" => (Icon::Code, p.system),
            "驱动与显卡缓存" => (Icon::Cpu, p.safe),
            "浏览器缓存" => (Icon::Globe, p.cache),
            "系统缓存" => (Icon::HardDrive, p.system),
            "应用缓存" => (Icon::Modules, p.cache),
            FILES => (Icon::FileSearch, p.cache),
            RETAINED => (Icon::Archive, p.suspect),
            DIRECTORIES => (Icon::FileDiff, p.system),
            PROTECTED => (Icon::ShieldCheck, p.safe),
            _ => (Icon::Folders, p.neutral),
        };
        ui.row()
            .size(size, size)
            .center()
            .rounded(size / 4.)
            .bg(bg)
            .children(|ui| {
                ui.icon(icon).size(size * 0.6).text_color(fg);
            });
    }

    fn tile(&mut self, ui: &mut Ui<'_>, title: &str, unit: &Unit, size: f32) -> bool {
        let p = Palette::of(&ui.theme());
        let name = self.name(
            title
                .trim_end_matches("（不计入）")
                .trim_end_matches("（保留）"),
        );
        let mut change = None;
        let (clicked, tile) = ui
            .column()
            .w_fill()
            .h(72. + size)
            .center()
            .gap(4)
            .rounded(8)
            .bg(if self.picked.files > 0 {
                p.selected_bg
            } else {
                p.card
            })
            .hover(|s| s.when(self.picked.files == 0, |s| s.bg(p.hover_bg)))
            .focus_within(|s| s.ring(1, p.selected_border))
            .children_with_response(|ui| {
                ui.stack().size(size, size).children(|ui| {
                    self.icon(ui, title, size);
                    if self.available > 0 {
                        ui.row().absolute().bottom(-8).right(-20).children(|ui| {
                            change = self.picked.check(
                                ui,
                                self.available,
                                "",
                                &format!("选择{name}全部文件"),
                            );
                        });
                    }
                });
                ui.text(name)
                    .w_fill()
                    .truncate()
                    .text_align(cpui::Align::Center)
                    .font_medium();
                let size = self.total(unit);
                // 容量显示为次级文字，同时保留键盘打开详情的入口。
                let mut theme = ui.theme();
                theme.foreground = theme.muted_foreground;
                theme.muted = p.hover_bg;
                ui.with_theme(theme, |ui| {
                    ui.button(&size)
                        .small()
                        .ghost()
                        .aria_label(format!("查看{name}详情，{size}"))
                        .clicked()
                })
            });
        if tile.hovered() {
            ui.set_cursor(cpui::CursorIcon::Pointer);
            ui.tooltip(&tile, format!("查看{name}详情 · {} 项", self.rows.len()));
        }
        if let Some(checked) = change {
            self.set(checked);
            ui.request_repaint();
        }
        change.is_none() && (clicked || tile.clicked())
    }

    fn push(&mut self, row: Directory, files: Totals) {
        self.push_entry(
            FileEntry {
                name: row.name,
                path: row.path,
                bytes: row.bytes,
                size_state: row.size_state,
                attributes: row.attributes,
                modified: row.modified,
                attribution: row.attribution,
            },
            files,
        );
    }

    fn push_entry(&mut self, row: FileEntry, files: Totals) {
        self.push_choice(row, Choice::new(files));
    }

    fn push_choice(&mut self, row: FileEntry, choice: Choice) {
        if let Some(n) = size(&row) {
            self.bytes += n;
        } else {
            self.missing += 1;
        }
        self.available += choice.total.files;
        self.rows.push((row, choice));
    }
}

impl Report {
    pub fn new(scans: Vec<(Snapshot, db::CleanupScan)>) -> Self {
        let mut report = Self::default();
        let mut groups = BTreeMap::<_, Group>::new();
        let mut extra = [
            Group::default(),
            Group::default(),
            Group::default(),
            Group::default(),
        ];
        for (snapshot, scan) in scans {
            if scan.explorer_history {
                report.histories.push(snapshot.id);
            }
            report.volumes.push(snapshot);
            // 独立快照的目录编号会重复，必须在所属快照内取出文件统计再合并。
            for row in scan.candidates {
                let at = &row.attribution;
                let card = match owner(at) {
                    Some(app) => Card::App(app.to_owned()),
                    None => Card::Directory(row.name.clone()),
                };
                let files = scan
                    .candidate_files
                    .get(&row.id)
                    .map(|s| Totals {
                        files: (s.known_files + s.unknown_files) as usize,
                        bytes: s.known_sum as u128,
                        missing: s.unknown_files as usize,
                    })
                    .unwrap_or_default();
                groups
                    .entry((category(at), card))
                    .or_default()
                    .push(row, files);
            }
            for row in scan.files {
                let files = Totals::file(size(&row));
                extra[0].push_entry(row, files);
            }
            for row in scan.retained {
                let files = scan
                    .retained_files
                    .get(&row.path)
                    .into_iter()
                    .flatten()
                    .map(|(_, bytes)| Totals::file(Some(*bytes as u128)))
                    .sum();
                extra[1].push(row, files);
            }
            report.retained_files.extend(scan.retained_files);
            for row in scan.references {
                extra[2].push(row, Totals::default());
            }
            for row in scan.protected {
                extra[3].push(row, Totals::default());
            }
        }
        for ((title, card), mut group) in groups {
            group.card = Some(card);
            report.groups.push((title, group));
        }
        report.groups.extend(
            [FILES, RETAINED, DIRECTORIES, PROTECTED]
                .into_iter()
                .zip(extra)
                .filter(|(_, group)| !group.rows.is_empty()),
        );
        report.apply_filter(None);
        report
    }

    pub fn apply_filter(&mut self, scope: Option<&str>) {
        self.explorer_history = self
            .volumes
            .iter()
            .any(|v| scope.is_none_or(|root| root == v.scope) && self.histories.contains(&v.id));
        self.files = FileList::default();
        self.open_group = None;
        self.expanded = None;
        self.ascending = false;
        // 移动行时带上勾选状态。筛选不重新查询快照，也不复制文件明细。
        let mut groups = BTreeMap::<_, Group>::new();
        for (title, group) in self.groups.drain(..).chain(self.hidden.drain(..)) {
            groups
                .entry((title, group.card))
                .or_default()
                .rows
                .extend(group.rows);
        }
        self.breakdown.clear();
        let mut extra = Vec::new();
        self.count = 0;
        self.missing = 0;
        for ((title, card), group) in groups {
            let mut shown = Group {
                card: card.clone(),
                ..Default::default()
            };
            let mut hidden = Group {
                card,
                ..Default::default()
            };
            for (row, choice) in group.rows {
                if scope.is_none_or(|root| in_scope(root, Path::new(&row.path))) {
                    shown.push_choice(row, choice);
                } else {
                    hidden.rows.push((row, choice));
                }
            }
            if !hidden.rows.is_empty() {
                self.hidden.push((title, hidden));
            }
            if shown.rows.is_empty() {
                continue;
            }
            shown.recount();
            shown.rows.sort_by_cached_key(|(row, _)| Reverse(size(row)));
            if let Some(order) = [FILES, RETAINED, DIRECTORIES, PROTECTED]
                .iter()
                .position(|&t| title == t)
            {
                extra.push((order, title, shown));
            } else {
                self.count += shown.rows.len();
                self.missing += shown.missing;
                self.groups.push((title, shown));
            }
        }
        // BTreeMap 已将同类卡片排在一起，折叠只隐藏卡片，不改变详情和勾选使用的下标。
        let mut start = 0;
        for cards in self.groups.chunk_by_mut(|a, b| a.0 == b.0) {
            cards.sort_by_key(|(_, g)| Reverse(g.bytes));
            self.breakdown.push(Category {
                title: cards[0].0,
                groups: start..start + cards.len(),
                bytes: cards.iter().map(|(_, g)| g.bytes).sum(),
                missing: cards.iter().map(|(_, g)| g.missing).sum(),
                directories: cards.iter().map(|(_, g)| g.rows.len()).sum(),
                collapsed: false,
            });
            start += cards.len();
        }
        self.candidates = self.groups.len();
        extra.sort_by_key(|(order, _, _)| *order);
        self.groups
            .extend(extra.into_iter().map(|(_, t, g)| (t, g)));
        self.bytes = self.breakdown.iter().map(|c| c.bytes).sum();
        self.breakdown.sort_by_key(|c| Reverse(c.bytes));
    }
}

const COLORS: [u32; 9] = [
    0x4895FF, 0x45C8A0, 0xA587FA, 0xFFAB4D, 0x22BBD4, 0x7188F8, 0xF6758D, 0xA4ADBB, 0xA6856B,
];

fn total(bytes: u128, missing: usize, n: usize, unit: &Unit) -> String {
    if n > 0 && missing == n {
        return "大小未知".into();
    }
    let value = amount(Some(&bytes.to_string()), unit);
    if missing == 0 {
        value
    } else {
        format!("≥ {value}")
    }
}

fn select_all(
    ui: &mut Ui<'_>,
    groups: &mut [(&str, Group)],
    picked: Totals,
    label: &str,
    aria: &str,
) {
    let available = groups.iter().map(|(_, g)| g.available).sum();
    if available > 0
        && let Some(checked) = picked.check(ui, available, label, aria)
    {
        for (_, group) in groups {
            group.set(checked);
        }
        ui.request_repaint();
    }
}

impl Category {
    fn header(&mut self, ui: &mut Ui<'_>, groups: &mut [(&str, Group)], unit: &Unit) {
        let title = self.title;
        let capacity = total(self.bytes, self.missing, self.directories, unit);
        let p = Palette::of(&ui.theme());
        ui.row().w_fill().pr(20).gap(0).children(|ui| {
            let (clicked, hit) = ui
                .row()
                .w_fill()
                .h(56)
                .pl(20)
                .pr(12)
                .gap(8)
                .rounded(6)
                .hover(|s| s.bg(p.hover_bg))
                .children_with_response(|ui| {
                    let action = if self.collapsed { "展开" } else { "收起" };
                    let toggle = ui
                        .button(format!("{action}{title}"))
                        .icon(if self.collapsed {
                            Icon::ChevronRight
                        } else {
                            Icon::ChevronDown
                        })
                        .icon_only()
                        .ghost()
                        .small()
                        .tooltip(action)
                        .clicked();
                    Group::category_icon(ui, title, 24.);
                    ui.text(title).font_semibold();
                    ui.text(format!("{} 项", groups.len())).text_sm().muted();
                    ui.spacer();
                    ui.text(capacity).font_medium().tabular_nums(true);
                    toggle
                });
            if hit.hovered() {
                ui.set_cursor(cpui::CursorIcon::Pointer);
            }
            if clicked || hit.clicked() {
                self.collapsed = !self.collapsed;
                ui.request_repaint();
            }
            let picked: Totals = groups.iter().map(|(_, g)| g.picked).sum();
            select_all(ui, groups, picked, "全选", &format!("全选{title}"));
        });
    }
}

impl Lens {
    pub fn cleanup_missing_snapshot(&self) -> bool {
        match (&self.browse.cleanup_filter, &self.analysis.cleanup) {
            (Some(scope), Some(report)) => !report.volumes.iter().any(|v| v.scope == *scope),
            _ => false,
        }
    }

    pub fn cleanup_scope(&self) -> &str {
        if let Some(scope) = &self.browse.cleanup_filter {
            return scope;
        }
        let Some(report) = &self.analysis.cleanup else {
            return &self.scope;
        };
        report
            .volumes
            .iter()
            .find(|s| s.scope == self.scope)
            .unwrap_or(&report.volumes[0])
            .scope
            .as_str()
    }

    pub fn cleanup_view(&mut self, ui: &mut Ui<'_>, w: f32) {
        let mut target = None;
        ui.column().fill().p(20).gap(16).children(|ui| {
            if self.pending || self.job.is_some() {
                ui.row().fill().center().gap(10).children(|ui| {
                    ui.spinner();
                    if let Some(job) = &self.job {
                        ui.text(format!(
                            "正在采集 {} 快照 · 已读取 {} 项",
                            job.scope.as_deref().unwrap_or(&self.scope),
                            count(job.downloaded)
                        ));
                    } else {
                        ui.text(self.pending_label);
                    }
                });
                return;
            }
            if self.cleanup_missing_snapshot() {
                self.first_snapshot(ui);
                return;
            }
            let Some(report) = &mut self.analysis.cleanup else {
                if let Some(error) = &self.analysis.cleanup_error {
                    ui.alert(error).danger();
                } else {
                    self.first_snapshot(ui);
                }
                return;
            };
            let unit = &self.prefs.unit;
            report.summary(ui, w, unit);
            if report.groups.is_empty() {
                ui.empty("未发现匹配的清理候选")
                    .icon(Icon::Search)
                    .description(
                        "本次扫描使用已采集的目录信息。磁盘内容变化后，请点击「更新快照」。",
                    );
                return;
            }
            let size = match self.prefs.cleanup_icon_size {
                CleanupIconSize::Small => 24.,
                CleanupIconSize::Medium => 32.,
                CleanupIconSize::Large => 40.,
            };
            report.categories(ui, unit, &mut self.scroll, size);
            target = report.entries(ui, unit, size, &self.tx);
        });
        if let Some(path) = target {
            self.cleanup_return = Some(self.scope.clone());
            let Some(scope) = path.get(..3).and_then(|s| checked_scope(s).ok()) else {
                return;
            };
            if self.scope == scope && self.current() {
                self.locate(path);
            } else {
                self.change_drive(scope, crate::Tab::Tree, Some(path));
            }
        }
    }
}

impl Report {
    #[cfg(test)]
    pub fn collapsed_count(&self) -> usize {
        self.breakdown.iter().filter(|c| c.collapsed).count()
    }

    #[cfg(test)]
    pub fn loading_files(&self) -> bool {
        self.files.query.is_some()
    }

    #[cfg(test)]
    pub fn visible_files(&self) -> &[(String, Option<String>)] {
        &self.files.rows
    }

    fn picked_candidates(&self) -> Totals {
        self.groups[..self.candidates]
            .iter()
            .map(|(_, g)| g.picked)
            .sum()
    }

    #[cfg(test)]
    pub fn picked_files(&self) -> (usize, u128) {
        let picked = self.picked_candidates();
        (picked.files, picked.bytes)
    }

    pub fn accept_files(&mut self, query: FileQuery, result: Result<FileRows>) {
        // 切换目录后的旧响应不能混入当前文件列表。
        if self.files.query.as_ref() == Some(&query) {
            self.files.query = None;
            match result {
                Ok(page) if page.rows.is_empty() && query.offset < page.total => {
                    self.files.error = Some("文件明细不完整，请更新快照。".into());
                }
                Ok(page) => {
                    self.files.total = Some(page.total);
                    self.files.rows.extend(page.rows);
                }
                Err(error) => self.files.error = Some(error.detail),
            }
        }
    }

    fn summary(&mut self, ui: &mut Ui<'_>, w: f32, unit: &Unit) {
        let p = Palette::of(&ui.theme());
        let wide = w >= 1080.;
        ui.row()
            .w_fill()
            .px(20)
            .py(16)
            .gap(if wide { 24 } else { 16 })
            .bg(p.card)
            .bordered()
            .rounded(10)
            .children(|ui| {
                ui.column().gap(4).children(|ui| {
                    ui.text(total(self.bytes, self.missing, self.count, unit))
                        .text_size(if wide { 28 } else { 22 })
                        .font_semibold()
                        .tabular_nums(true);
                    ui.text("候选目录逻辑占用")
                        .muted()
                        .tooltip("逻辑占用不等于实际可释放空间");
                });
                ui.vertical_separator();
                let picked = self.picked_candidates();
                if picked.files > 0 {
                    ui.column().gap(4).children(|ui| {
                        ui.text(total(picked.bytes, picked.missing, picked.files, unit))
                            .text_size(if wide { 28 } else { 22 })
                            .text_color(p.accent_fg)
                            .font_semibold()
                            .tabular_nums(true);
                        ui.text(format!("已选 {} 个候选文件", count(picked.files as u32)))
                            .muted();
                    });
                    ui.vertical_separator();
                }
                ui.column().w_fill().gap(8).children(|ui| {
                    ui.row().w_fill().gap(8).children(|ui| {
                        ui.text(format!(
                            "{} 个候选目录  ·  仅扫描，不删除",
                            count(self.count as u32)
                        ))
                        .font_medium();
                        ui.spacer();
                        if self.breakdown.len() > 1 {
                            for (collapse, label, icon) in [
                                (false, "全部展开", Icon::ChevronDown),
                                (true, "全部收起", Icon::ChevronUp),
                            ] {
                                let disabled =
                                    self.breakdown.iter().all(|c| c.collapsed == collapse);
                                let button = ui
                                    .button(label)
                                    .small()
                                    .ghost()
                                    .icon(icon)
                                    .disabled(disabled);
                                let button = if w < 900. && picked.files > 0 {
                                    button.icon_only()
                                } else {
                                    button
                                };
                                if button.tooltip(label).clicked() {
                                    for category in &mut self.breakdown {
                                        category.collapsed = collapse;
                                    }
                                    ui.request_repaint();
                                }
                            }
                        }
                        let groups = &mut self.groups[..self.candidates];
                        if !groups.is_empty() && groups.iter().all(|(_, g)| g.available == 0) {
                            ui.text("没有可勾选的文件，请检查快照索引")
                                .text_sm()
                                .muted();
                        } else {
                            select_all(ui, groups, picked, "全选候选", "全选候选");
                        }
                    });
                    if self.explorer_history {
                        ui.text("采集时检测到资源管理器搜索记录，已保留。")
                            .text_sm()
                            .muted()
                            .tooltip(
                                "采集快照时只核对注册表字段是否存在，不读取搜索词，不计入容量。",
                            );
                    }
                    ui.canvas(Sizing::FILL, 12.).paint(|painter| {
                        let (width, h) = painter.size();
                        painter.rounded(Rect::new(0., 0., width, h), 6., p.track);
                        let mut x = 0.;
                        for (i, category) in self.breakdown.iter().enumerate() {
                            let part =
                                width * (category.bytes as f64 / self.bytes.max(1) as f64) as f32;
                            if part > 0. {
                                let left = if i == 0 { 6. } else { 0. };
                                let right = if x + part >= width - 0.01 { 6. } else { 0. };
                                painter.rounded(
                                    Rect::new(x, 0., part, h),
                                    [left, right, right, left],
                                    Color::hex(COLORS[i]),
                                );
                            }
                            x += part;
                        }
                    });
                    if self.missing > 0 {
                        ui.text(format!("{} 项大小不完整，未计入合计。", self.missing))
                            .text_sm()
                            .muted();
                    } else if self.bytes > 0 {
                        ui.row().w_fill().gap(16).children(|ui| {
                            for (i, category) in self
                                .breakdown
                                .iter()
                                .take(if w >= 1320. {
                                    4
                                } else if wide {
                                    3
                                } else {
                                    2
                                })
                                .enumerate()
                            {
                                ui.row().gap(6).children(|ui| {
                                    theme::swatch(ui, Color::hex(COLORS[i]), 9.);
                                    ui.text(format!(
                                        "{} {:.1}%",
                                        category.title,
                                        category.bytes as f64 * 100. / self.bytes as f64
                                    ))
                                    .text_sm()
                                    .muted();
                                });
                            }
                        });
                    }
                });
            });
    }

    fn categories(
        &mut self,
        ui: &mut Ui<'_>,
        unit: &Unit,
        scroll: &mut WorkspaceScroll,
        size: f32,
    ) {
        let p = Palette::of(&ui.theme());
        let (_, area) = ui.scroll().fill().gap(16).children_with_response(|ui| {
            for i in 0..self.breakdown.len() {
                ui.key(self.breakdown[i].title, |ui| {
                    ui.column()
                        .w_fill()
                        .gap(0)
                        .bg(p.toolbar)
                        .bordered()
                        .rounded(10)
                        .children(|ui| {
                            let category = &mut self.breakdown[i];
                            let range = category.groups.clone();
                            category.header(ui, &mut self.groups[range.clone()], unit);
                            if !category.collapsed {
                                ui.column().w_fill().px(20).pb(16).children(|ui| {
                                    self.tiles(ui, range, unit, size);
                                });
                            }
                        });
                });
            }
            let range = self.candidates..self.groups.len();
            if !range.is_empty() {
                ui.column()
                    .w_fill()
                    .px(20)
                    .py(16)
                    .gap(12)
                    .bg(p.card)
                    .bordered()
                    .rounded(10)
                    .children(|ui| {
                        let section = &mut self.groups[range.clone()];
                        let picked: Totals = section.iter().map(|(_, g)| g.picked).sum();
                        ui.row().w_fill().gap(8).children(|ui| {
                            ui.icon(Icon::ShieldCheck).size(18).text_color(p.accent_fg);
                            ui.text("核对与保留").text_size(15).font_semibold();
                            ui.text(format!("{} 项", range.len())).text_sm().muted();
                            if picked.files > 0 {
                                ui.text(picked.label(unit))
                                    .text_color(p.accent_fg)
                                    .font_medium()
                                    .tabular_nums(true);
                            }
                            ui.spacer();
                            if picked.files == 0 || ui.available_width() >= 800. {
                                ui.text("不计入候选目录合计").text_sm().muted();
                            }
                            select_all(ui, section, picked, "全选核对文件", "全选核对文件");
                        });
                        ui.separator();
                        self.tiles(ui, range, unit, size);
                    });
            }
        });
        scroll.track(area);
    }

    fn tiles(&mut self, ui: &mut Ui<'_>, range: Range<usize>, unit: &Unit, size: f32) {
        ui.grid(88. + size).w_fill().gap(8).children(|ui| {
            for i in range {
                let (title, group) = &mut self.groups[i];
                if group.tile(ui, title, unit, size) {
                    self.open_group = Some(i);
                    self.expanded = None;
                    self.files = FileList::default();
                }
            }
        });
    }

    fn entries(
        &mut self,
        ui: &mut Ui<'_>,
        unit: &Unit,
        size: f32,
        tx: &Sender<Work>,
    ) -> Option<String> {
        const ID: &str = "cleanup_details";
        let p = Palette::of(&ui.theme());
        let selected = self.open_group?;
        let (title, group) = &mut self.groups[selected];
        let title = &*title;
        let n = group.rows.len();
        let mut target = None;
        let mut close = false;
        if !ui.is_dialog_open(ID) {
            ui.open_dialog(ID);
        }
        let name = group.name(title).to_owned();
        let file = *title == FILES;
        let (w, h) = ui.window_size();
        let height = if file && n <= 2 {
            268. + 64. * n as f32
        } else {
            720.
        };
        // CPUI 的默认对话框固定为 512，保留原生遮罩、焦点和 Esc 行为，内容层按窗口宽度居中。
        ui.dialog(ID).title(&name).children(|ui| {
            ui.overlay(cpui::Place::Center)
                .w((w - 48.).min(1040.))
                .h((h - 80.).min(height))
                .bg_surface()
                .bordered()
                .rounded(12)
                .shadow_lg()
                .p(24)
                .gap(16)
                .children(|ui| {
                    ui.row().w_fill().gap(12).children(|ui| {
                        group.icon(ui, title, size);
                        ui.column().w_fill().gap(4).children(|ui| {
                            ui.text(&name)
                                .w_fill()
                                .truncate()
                                .tooltip(&name)
                                .text_size(20)
                                .font_semibold();
                            ui.row().w_fill().gap(12).children(|ui| {
                                let items = if file || group.available > 0 {
                                    format!(
                                        "{} 个文件",
                                        count(if file { n } else { group.available } as u32)
                                    )
                                } else {
                                    format!("{} 个目录", count(n as u32))
                                };
                                let summary = if n == 1 {
                                    items
                                } else {
                                    format!("{items} · {}", group.total(unit))
                                };
                                ui.text(summary).text_sm().tabular_nums(true).muted();
                                if group.available > 0 {
                                    ui.text(group.picked.label(unit))
                                        .tabular_nums(true)
                                        .font_medium()
                                        .text_color(p.accent_fg);
                                }
                            });
                        });
                        if n > 1
                            && !self.files.rows.is_empty()
                            && ui.button("收起明细").small().ghost().clicked()
                        {
                            self.expanded = None;
                            self.files = FileList::default();
                        }
                        if group.available > 0
                            && let Some(checked) =
                                group
                                    .picked
                                    .check(ui, group.available, "全选", "全选本组文件")
                        {
                            group.set(checked);
                            ui.request_repaint();
                        }
                        if n > 1
                            && ui
                                .select(
                                    &mut self.ascending,
                                    &[(false, "按占用降序"), (true, "按占用升序")],
                                )
                                .w(120)
                                .changed()
                        {
                            self.expanded = None;
                            self.files = FileList::default();
                        }
                        close = ui
                            .button("关闭")
                            .icon(Icon::Close)
                            .icon_only()
                            .ghost()
                            .tooltip("关闭")
                            .clicked();
                    });
                    if *title == RETAINED {
                        ui.text("按所在目录汇总命中文件。可能含个人资料，全部保留，不计入候选。")
                            .text_sm()
                            .muted();
                    }
                    if *title == DIRECTORIES {
                        ui.text("仅路径相符，显示整个目录的占用。可能包含个人资料，请保留原件。")
                            .text_sm()
                            .muted();
                    }
                    // 目录和展开的文件共用一条虚拟列表。用所属目录和文件序号作键，续载时保留滚动位置。
                    let expanded = self.expanded;
                    let len = self.files.rows.len();
                    let has_more = self.files.total.is_none_or(|total| len < total as usize);
                    let inserted = if !file && expanded.is_some() {
                        len + usize::from(has_more || self.files.error.is_some())
                    } else {
                        0
                    };
                    let line = |i: usize| {
                        if let Some(dir) = expanded
                            && i > dir
                        {
                            if i <= dir + inserted {
                                return (dir, Some(i - dir - 1));
                            }
                            return (i - inserted, None);
                        }
                        (i, None)
                    };
                    let known = n - group.missing;
                    let ascending = self.ascending;
                    let index = |i| {
                        if ascending && i < known {
                            known - 1 - i
                        } else {
                            i
                        }
                    };
                    let mut near_end = len == 0;
                    let mut toggle = None;
                    let mut changed = false;
                    ui.key((selected, ascending), |ui| {
                        let list = ui
                            .list(n + inserted)
                            .fill()
                            .estimated_row_height(if inserted > 0 { 36. } else { 64. })
                            .scrollbar_gutter()
                            .row_key(line)
                            .show(|ui, i| {
                                let (dir, child) = line(i);
                                let (row, choice) = &mut group.rows[index(dir)];
                                let before = choice.picked;
                                if let Some(j) = child {
                                    near_end |= j + 12 >= len;
                                    if j == len {
                                        if let Some(error) = &self.files.error {
                                            ui.text(error).muted();
                                        } else {
                                            ui.row().h(36).gap(8).children(|ui| {
                                                ui.spinner();
                                                ui.text("正在读取快照中的文件…").muted();
                                            });
                                        }
                                    } else {
                                        let (path, bytes) = &self.files.rows[j];
                                        if file_row(ui, path, bytes.as_deref(), unit, choice) {
                                            target = parent(path);
                                        }
                                    }
                                } else {
                                    let open = expanded == Some(dir);
                                    ui.column().w_fill().gap(0).children(|ui| {
                                        ui.separator();
                                        if entry(ui, row, unit, open, file, choice, &mut target) {
                                            toggle = Some(dir);
                                        }
                                        if open {
                                            details(ui, &row.attribution.classification);
                                            if !file && let Some(total) = self.files.total {
                                                file_header(ui, *title == RETAINED, total, n > 1);
                                            }
                                        }
                                    });
                                }
                                changed |= before != choice.picked;
                            });
                        if let Some(dir) = toggle {
                            self.expanded = (expanded != Some(dir)).then_some(dir);
                            self.files = FileList::default();
                            ui.set_top_row(&list, dir, 0);
                            ui.request_repaint();
                        }
                    });
                    if !file
                        && let Some(dir) = self.expanded
                        && (toggle.is_some() || (near_end && has_more))
                        && self.files.query.is_none()
                        && self.files.error.is_none()
                    {
                        let path = &group.rows[index(dir)].0.path;
                        let hits = (*title == RETAINED).then(|| {
                            self.retained_files
                                .get(path)
                                .map(Vec::as_slice)
                                .unwrap_or_default()
                        });
                        if let Some(v) = self
                            .volumes
                            .iter()
                            .find(|v| in_scope(&v.scope, Path::new(path)))
                        {
                            self.files.load((v.id, v.revision), path, hits, tx);
                        }
                        ui.request_repaint();
                    }
                    if changed {
                        group.recount();
                        ui.request_repaint();
                    }
                });
        });
        if close || ui.dialog_dismissed(ID) || target.is_some() {
            self.open_group = None;
            self.files = FileList::default();
            ui.close_dialog(ID);
        }
        target
    }
}

fn entry(
    ui: &mut Ui<'_>,
    row: &FileEntry,
    unit: &Unit,
    expanded: bool,
    file: bool,
    choice: &mut Choice,
    target: &mut Option<String>,
) -> bool {
    let p = Palette::of(&ui.theme());
    let at = &row.attribution;
    let c = &at.classification;
    let name = match owner(at) {
        Some(owner) if !owner.eq_ignore_ascii_case(&row.name) => {
            format!("{owner} · {}", row.name)
        }
        _ => row.name.clone(),
    };
    let (clicked, response) = ui
        .row()
        .w_fill()
        .h(64)
        .gap(8)
        .px(8)
        .rounded(6)
        .hover(|s| s.bg(p.hover_bg))
        .children_with_response(|ui| {
            if choice.total.files > 0
                && let Some(checked) =
                    choice
                        .picked
                        .check(ui, choice.total.files, "", &format!("选择 {}", row.path))
            {
                choice.set(checked);
            }
            if file {
                icons::file(ui);
            } else {
                icons::folder(ui);
            }
            ui.column().w_fill().gap(4).children(|ui| {
                ui.row().w_fill().gap(8).children(|ui| {
                    ui.text(&name)
                        .truncate()
                        .font_semibold()
                        .text_size(14)
                        .tooltip(&name);
                    let (label, color) = match c.deletability {
                        Deletability::DoNotDelete => ("受保护", p.suspect),
                        Deletability::OfficialToolOnly => ("仅限官方工具", p.suspect),
                        Deletability::Unknown => ("仅供核对", p.cache),
                        _ if !at.conflicts.is_empty() => ("归属待核对", p.suspect),
                        Deletability::Deletable
                            if c.risk_level == RiskLevel::Low
                                && at.purpose == Purpose::Cache
                                && at.evidence.iter().all(|e| e.kind != "custom_rule") =>
                        {
                            ("可重建缓存", p.cache)
                        }
                        _ => ("需核对条件", p.suspect),
                    };
                    theme::pill(ui, label, color);
                });
                ui.row().w_fill().gap(4).children(|ui| {
                    path_text(ui, &row.path, true);
                    if expanded {
                        copy_path(ui, &row.path);
                    }
                });
            });
            if row.size_state == "partial" {
                theme::pill(ui, "部分大小", p.neutral);
            }
            ui.text(amount(row.bytes.as_deref(), unit))
                .font_medium()
                .tabular_nums(true);
            if ui.button("目录详情").small().ghost().clicked() {
                *target = if file {
                    parent(&row.path)
                } else {
                    Some(row.path.clone())
                };
            }
            let action = if expanded { "收起" } else { "展开" };
            ui.button(format!("{action} {name}"))
                .icon(if expanded {
                    Icon::ChevronUp
                } else {
                    Icon::ChevronDown
                })
                .icon_only()
                .small()
                .ghost()
                .tooltip(action)
                .clicked()
        });
    if response.hovered() {
        ui.set_cursor(cpui::CursorIcon::Pointer);
    }
    clicked || response.clicked()
}

fn parent(path: &str) -> Option<String> {
    Path::new(path)
        .parent()
        .map(|p| p.to_string_lossy().into_owned())
}

fn path_text(ui: &mut Ui<'_>, path: &str, secondary: bool) {
    ui.row().w_fill().children(|ui| {
        let width = ui.available_width();
        let theme = ui.theme();
        let font = cpui::Font::ui(if secondary {
            theme.font_size_sm
        } else {
            theme.font_size
        });
        let display = compact_path(path, |s| ui.font_system().measure(font, s) <= width);
        ui.text(display.as_ref())
            .w_fill()
            .truncate()
            .when(secondary, |s| s.text_sm().muted())
            .when(!secondary && display == path, |s| s.selectable())
            .aria_label(path)
            .tooltip(path);
    });
}

// 省略中间目录，优先保留盘符、文件名和最近的父目录。复制和定位仍用快照原路径。
fn compact_path(path: &str, fits: impl Fn(&str) -> bool) -> std::borrow::Cow<'_, str> {
    if fits(path) {
        return path.into();
    }
    let Some((drive, rest)) = path.split_once('\\') else {
        return path.into();
    };
    let mut best = None;
    for (pos, _) in rest.rmatch_indices('\\') {
        let candidate = format!("{drive}\\…{}", &rest[pos..]);
        if !fits(&candidate) {
            break;
        }
        best = Some(candidate);
    }
    if let Some(display) = best {
        return display.into();
    }
    // 单个文件名也过长时保留扩展名。
    let suffix = rest.rsplit('\\').next().unwrap_or(rest);
    let mut start = 0;
    let mut end = suffix.len();
    let mut best = suffix.to_owned();
    while start < end {
        let mid = suffix.floor_char_boundary((start + end) / 2);
        let candidate = format!("{drive}\\…{}", &suffix[mid..]);
        if fits(&candidate) {
            best = candidate;
            end = mid;
        } else {
            start = suffix.ceil_char_boundary(mid + 1);
        }
    }
    best.into()
}

#[test]
fn cleanup_multiple_volumes_keep_file_counts_and_selection_separate() {
    let temp = crate::tests::TestDir::new("cleanup-multi");
    let svc = crate::worker::prepare(temp.0.clone(), true, std::sync::Arc::new(|_| {})).unwrap();
    svc.db
        .write_task(|conn| {
            // 一次提交全部合成快照，避免后台预热在测试布置到一半时抢写缓存。
            let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            for (scope, state, current) in [
                (r"C:\", "complete", false),
                (r"C:\", "complete", true),
                (r"D:\", "complete", true),
                (r"E:\", "partial", false),
                (r"F:\", "complete", true),
            ] {
                tx.execute(
                    "INSERT INTO snapshot(scope,started,finished,source,state,size_indexed,
                     attributes_indexed,current,volume_id,files_complete)
                     VALUES(?1,1,2,'test',?2,1,1,?3,?1,1)",
                    rusqlite::params![scope, state, current],
                )?;
                if scope == r"F:\" {
                    tx.execute("INSERT INTO snapshot_file(id,name,ready) VALUES(?1,'snapshot-00000000000000000000000000000001.sqlite3',1)",[tx.last_insert_rowid()])?;
                }
            }
            tx.commit()?;
            Ok(())
        })
        .unwrap();
    let mut scans = svc.cleanup_snapshots().unwrap();
    assert_eq!(
        scans
            .iter()
            .map(|(s, _)| s.scope.as_str())
            .collect::<Vec<_>>(),
        [r"C:\", r"D:\"]
    );
    let rules = dir_lens::rules::Rules::with_custom(Default::default(), vec![], false).unwrap();
    for ((s, report), bytes) in scans.iter_mut().zip([40, 60]) {
        let path = Path::new(&s.scope).join("Cache");
        report.candidates.push(Directory {
            id: 1,
            name: "Cache".into(),
            path: path.to_string_lossy().into_owned(),
            bytes: Some(bytes.to_string()),
            attribution: rules.explain(&path, Some(16)),
            attributes: Some(16),
            modified: None,
            parent_id: None,
            parent_bytes: None,
            has_children: false,
            size_state: "indexed",
            path_evidence: false,
        });
        report.candidate_files.insert(
            1,
            db::RollupSize {
                node_id: 1,
                known_sum: bytes,
                known_files: 1,
                unknown_files: 0,
            },
        );
    }
    let mut report = Report::new(scans);
    assert_eq!((report.count, report.bytes), (2, 100));
    report.groups[0].1.set(true);
    assert_eq!(report.picked_files(), (2, 100));
    report.apply_filter(Some(r"D:\"));
    assert_eq!((report.count, report.bytes), (1, 60));
    assert_eq!(report.picked_files(), (1, 60));
    assert_eq!(report.groups[0].1.rows[0].0.path, r"D:\Cache");
    report.groups[0].1.set(false);
    report.apply_filter(None);
    assert_eq!(report.picked_files(), (1, 40));
    let wrong = FileQuery {
        snapshot: (report.volumes[0].id, report.volumes[0].revision),
        path: r"D:\Cache".into(),
        offset: 0,
    };
    assert!(wrong.read(&svc).is_err());
}

#[test]
fn compact_paths_keep_the_filename_and_extension() {
    let path = r"C:\Users\示例用户\AppData\Local\应用\Cache\日志.txt";
    let expected = r"C:\…\应用\Cache\日志.txt";
    assert_eq!(compact_path(path, |s| s.len() <= expected.len()), expected);
    assert_eq!(compact_path(path, |_| true), path);
    assert_eq!(
        compact_path(r"C:\应用\很长的中文名.log", |s| s.chars().count()
            <= 10),
        r"C:\…文名.log"
    );
}

fn copy_path(ui: &mut Ui<'_>, path: &str) {
    if ui
        .button("复制路径")
        .small()
        .ghost()
        .icon(Icon::Copy)
        .icon_only()
        .tooltip("复制完整路径")
        .clicked()
    {
        ui.copy_text(path);
        ui.toast("已复制完整路径").success();
    }
}

impl FileList {
    fn load(
        &mut self,
        snapshot: (i64, u32),
        path: &str,
        hits: Option<&[(String, u64)]>,
        tx: &Sender<Work>,
    ) {
        let offset = self.rows.len();
        if let Some(hits) = hits {
            self.total = Some(hits.len() as u32);
            self.rows.extend(
                hits.iter()
                    .skip(offset)
                    .take(BATCH as usize)
                    .map(|(name, bytes)| {
                        (
                            Path::new(path).join(name).to_string_lossy().into_owned(),
                            Some(bytes.to_string()),
                        )
                    }),
            );
            return;
        }
        let query = FileQuery {
            snapshot,
            path: path.to_owned(),
            offset: offset as u32,
        };
        if tx.send(Work::CleanupFiles(query.clone())).is_ok() {
            self.query = Some(query);
        } else {
            self.error = Some("后台服务已退出，请重启。".into());
        }
    }
}

fn file_header(ui: &mut Ui<'_>, retained: bool, total: u32, multiple_dirs: bool) {
    ui.row().w_fill().h(36).px(8).gap(8).children(|ui| {
        let label = if retained {
            "命中文件"
        } else {
            "文件路径（含子目录）"
        };
        ui.text(label).text_sm().muted();
        if total == 0 {
            ui.text("快照中没有文件记录").text_sm().muted();
            return;
        }
        if multiple_dirs {
            ui.text(format!("{} 个文件", count(total)))
                .text_sm()
                .muted();
        }
        ui.spacer();
        ui.text("大小").text_sm().muted();
        ui.text("操作")
            .w(60)
            .text_align(cpui::Align::Center)
            .text_sm()
            .muted();
    });
}

fn file_row(
    ui: &mut Ui<'_>,
    path: &str,
    bytes: Option<&str>,
    unit: &Unit,
    choice: &mut Choice,
) -> bool {
    let p = Palette::of(&ui.theme());
    ui.row()
        .w_fill()
        .h(36)
        .px(8)
        .gap(8)
        .rounded(6)
        .hover(|s| s.bg(p.hover_bg))
        .children(|ui| {
            if choice.total.files > 0
                && selection::checkbox(ui, choice.checked(path), false, "", &format!("选择 {path}"))
                    .is_some()
            {
                choice.toggle(path, bytes.and_then(|v| v.parse().ok()));
            }
            icons::file(ui);
            path_text(ui, path, false);
            ui.text(amount(bytes, unit)).tabular_nums(true).muted();
            copy_path(ui, path);
            ui.button("查看")
                .small()
                .link()
                .tooltip("在目录树中查看所在目录")
                .clicked()
        })
}

fn details(ui: &mut Ui<'_>, c: &Classification) {
    let p = Palette::of(&ui.theme());
    ui.column()
        .w_fill()
        .px(12)
        .py(8)
        .gap(4)
        .rounded(8)
        .bg(p.toolbar)
        .children(|ui| {
            for (label, value) in [
                ("用途", c.summary.as_str()),
                ("影响", c.impact.as_str()),
                (
                    "核对条件",
                    c.precondition
                        .as_deref()
                        .unwrap_or("请核对目录内容和应用使用状态。"),
                ),
            ] {
                ui.row().w_fill().gap(8).children(|ui| {
                    ui.text(label).w(60).muted();
                    ui.text(value).w_fill();
                });
            }
        });
}
