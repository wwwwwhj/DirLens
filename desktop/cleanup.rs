use crate::{
    Lens, Work, icons,
    theme::{self, Palette},
    view::WorkspaceScroll,
    zh::*,
};
use cpui::{Color, IconName as Icon, Rect, Sizing, Ui};
use dir_lens::{model::*, service::Service, settings::Unit};
use std::{cmp::Reverse, collections::BTreeMap, path::PathBuf};

pub const SCOPE: &str = r"C:\";

pub fn scan(svc: &Service, xml: Option<PathBuf>) -> Result<Option<Report>> {
    // 清理使用独立的已挂载卷快照，不能替换目录树正在使用的 snapshot。
    let snapshots = svc.snapshots(SCOPE.to_owned())?;
    let Some(s) = snapshots.iter().find(|s| s.require_current().is_ok()) else {
        return Ok(None);
    };
    let rows = svc.cleanup_with_xml(s.id, xml)?;
    Ok(Some(Report::new(s.started as i64, rows)))
}

#[derive(Default)]
struct Group {
    bytes: u128,
    missing: usize,
    rows: Vec<FileEntry>,
}

pub struct Report {
    pub started: i64,
    groups: Vec<(&'static str, Group)>,
    selected: usize,
    expanded: Option<usize>,
    ascending: bool,
    xml_paths: usize,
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

const PROTECTED: &str = "保护项（不计入）";
const XML: &str = "XML 核对（不计入）";
const FILES: &str = "文件核对（不计入）";

impl Group {
    fn push(&mut self, row: Directory) {
        self.push_entry(FileEntry {
            name: row.name,
            path: row.path,
            bytes: row.bytes,
            size_state: row.size_state,
            attributes: row.attributes,
            modified: row.modified,
            attribution: row.attribution,
        });
    }

    fn from_files(rows: Vec<FileEntry>) -> Self {
        let mut group = Self::default();
        for row in rows {
            group.push_entry(row);
        }
        group
    }

    fn push_entry(&mut self, row: FileEntry) {
        if let Some(n) = size(&row) {
            self.bytes += n;
        } else {
            self.missing += 1;
        }
        self.rows.push(row);
    }
}

impl Report {
    pub fn new(started: i64, scan: dir_lens::db::CleanupScan) -> Self {
        let count = scan.candidates.len();
        let mut groups = BTreeMap::<_, Group>::new();
        for row in scan.candidates {
            groups
                .entry(category(&row.attribution))
                .or_default()
                .push(row);
        }
        let bytes = groups.values().map(|g| g.bytes).sum();
        let missing = groups.values().map(|g| g.missing).sum();
        let mut groups: Vec<_> = groups.into_iter().collect();
        groups.sort_by_key(|(_, group)| Reverse(group.bytes));
        if !scan.files.is_empty() {
            groups.push((FILES, Group::from_files(scan.files)));
        }
        let mut selected = 0;
        let mut xml_paths = 0;
        if let Some(xml) = scan.xml {
            selected = groups.len();
            xml_paths = xml.paths;
            groups.push((XML, Group::from_files(xml.files)));
        }
        if !scan.protected.is_empty() {
            let mut protected = Group::default();
            for row in scan.protected {
                protected.push(row);
            }
            groups.push((PROTECTED, protected));
        }
        for (_, group) in &mut groups {
            group.rows.sort_by_cached_key(|row| Reverse(size(row)));
        }
        Self {
            started,
            count,
            bytes,
            missing,
            groups,
            selected,
            xml_paths,
            expanded: Some(0),
            ascending: false,
        }
    }
}

const COLORS: [u32; 12] = [
    0x4895FF, 0x45C8A0, 0xA587FA, 0xFFAB4D, 0x22BBD4, 0x7188F8, 0xF6758D, 0xA4ADBB, 0xA6856B,
    0x8794A5, 0x779BB2, 0x8794A5,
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

impl Lens {
    pub fn cleanup_view(&mut self, ui: &mut Ui<'_>, w: f32) {
        let mut target = None;
        ui.column().fill().p(20).gap(16).children(|ui| {
            if self.pending || self.job.is_some() {
                ui.row().fill().center().gap(10).children(|ui| {
                    ui.spinner();
                    if let Some(job) = &self.job {
                        ui.text(format!("正在采集 C 盘快照 · 已读取 {} 项", count(job.downloaded)));
                    } else {
                        ui.text("正在扫描快照中的缓存、日志和临时文件…");
                    }
                });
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
                    .description("本次扫描使用已采集的目录信息。磁盘内容变化后，请重新采集快照。");
                return;
            }
            ui.row().fill().gap(14).children(|ui| {
                report.categories(ui, w, unit, &mut self.scroll);
                target = report.entries(ui, w, unit, &mut self.scroll);
            });
        });
        if let Some(path) = target {
            self.cleanup_return = Some(self.scope.clone());
            if self.scope == SCOPE && self.current() {
                self.locate(path);
            } else {
                self.change_drive(SCOPE.to_owned(), crate::Tab::Tree, Some(path));
            }
        }
    }
}

pub fn scan_buttons(ui: &mut Ui<'_>) -> Option<Work> {
    if ui
        .button("用 XML 扫描")
        .tooltip("选择本地 kclear XML，仅在本次扫描中补充文件核对项。")
        .clicked()
    {
        return rfd::FileDialog::new()
            .add_filter("XML", &["xml"])
            .pick_file()
            .map(|file| Work::Cleanup(Some(file)));
    }
    ui.button("重新扫描")
        .icon(Icon::Refresh)
        .primary()
        .tooltip("仅使用内置规则重新扫描 C 盘快照。要更新磁盘内容，请重新采集快照。")
        .clicked()
        .then_some(Work::Cleanup(None))
}

impl Report {
    fn summary(&self, ui: &mut Ui<'_>, w: f32, unit: &Unit) {
        let p = Palette::of(&ui.theme());
        let wide = w >= 1080.;
        let candidates = &self.groups[..self
            .groups
            .partition_point(|(title, _)| !matches!(*title, PROTECTED | FILES | XML))];
        ui.row()
            .w_fill()
            .p(18)
            .gap(if wide { 22 } else { 14 })
            .bg(p.card)
            .bordered()
            .rounded(10)
            .children(|ui| {
                ui.row()
                    .size(60, 60)
                    .center()
                    .rounded(12)
                    .bg(p.selected_bg)
                    .children(|ui| {
                        ui.icon(Icon::Search).size(32).text_color(p.accent_fg);
                    });
                ui.column().gap(3).children(|ui| {
                    ui.text(total(self.bytes, self.missing, self.count, unit))
                        .text_size(if wide { 28 } else { 21 })
                        .font_semibold()
                        .tabular_nums(true);
                    ui.text("候选目录逻辑占用")
                        .muted()
                        .tooltip("逻辑占用不等于实际可释放空间");
                });
                ui.vertical_separator();
                ui.column().w_fill().gap(10).children(|ui| {
                    ui.text(format!(
                        "{} 个候选目录  ·  仅扫描，不删除",
                        count(self.count as u32)
                    ))
                    .font_medium();
                    ui.canvas(Sizing::FILL, 12.).paint(|painter| {
                        let (width, h) = painter.size();
                        painter.rounded(Rect::new(0., 0., width, h), 6., p.track);
                        let mut x = 0.;
                        for (i, (_, g)) in candidates.iter().enumerate() {
                            let part = width * (g.bytes as f64 / self.bytes.max(1) as f64) as f32;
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
                    } else if wide && self.bytes > 0 {
                        ui.row().w_fill().gap(16).children(|ui| {
                            for (i, (title, g)) in candidates
                                .iter()
                                .take(if w >= 1320. { 4 } else { 3 })
                                .enumerate()
                            {
                                ui.row().gap(6).children(|ui| {
                                    theme::swatch(ui, Color::hex(COLORS[i]), 9.);
                                    ui.text(format!(
                                        "{title} {:.1}%",
                                        g.bytes as f64 * 100. / self.bytes as f64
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

    fn categories(&mut self, ui: &mut Ui<'_>, w: f32, unit: &Unit, scroll: &mut WorkspaceScroll) {
        let p = Palette::of(&ui.theme());
        let (_, area) = ui
            .scroll()
            .w((w * 0.22).clamp(232., 308.))
            .h_fill()
            .p(12)
            .gap(5)
            .bg(p.card)
            .bordered()
            .rounded(10)
            .children_with_response(|ui| {
                ui.row().px(8).py(6).children(|ui| {
                    ui.heading("清理分类");
                });
                for (i, (title, group)) in self.groups.iter().enumerate() {
                    let active = i == self.selected;
                    let (_, row) = ui
                        .row()
                        .w_fill()
                        .px(10)
                        .h(44)
                        .gap(9)
                        .rounded(7)
                        .bg(if active { p.selected_bg } else { p.card })
                        .hover(|s| s.bg(if active { p.selected_bg } else { p.hover_bg }))
                        .children_with_response(|ui| {
                            theme::swatch(ui, Color::hex(COLORS[i]), 11.);
                            ui.text(title.trim_end_matches("（不计入）"))
                                .text_size(if w > 1100. { 14 } else { 13 })
                                .w_fill()
                                .truncate()
                                .tooltip(*title)
                                .when(active, |s| s.font_semibold().text_color(p.accent_fg));
                            ui.text(total(group.bytes, group.missing, group.rows.len(), unit))
                                .tabular_nums(true);
                        });
                    if row.hovered() {
                        ui.set_cursor(cpui::CursorIcon::Pointer);
                    }
                    if row.clicked() && !active {
                        self.selected = i;
                        self.expanded = Some(0);
                    }
                }
                ui.separator();
                ui.text("文件核对、XML 核对和保护项不计入候选目录合计。")
                    .text_sm()
                    .muted();
            });
        scroll.track(area);
    }

    fn entries(
        &mut self,
        ui: &mut Ui<'_>,
        w: f32,
        unit: &Unit,
        scroll: &mut WorkspaceScroll,
    ) -> Option<String> {
        let p = Palette::of(&ui.theme());
        let (title, group) = &self.groups[self.selected];
        let n = group.rows.len();
        let mut target = None;
        ui.column()
            .fill()
            .px(18)
            .py(12)
            .gap(8)
            .bg(p.card)
            .bordered()
            .rounded(10)
            .children(|ui| {
                ui.row().w_fill().gap(16).children(|ui| {
                    ui.heading(*title);
                    if ui
                        .select(
                            &mut self.ascending,
                            &[(false, "按占用降序"), (true, "按占用升序")],
                        )
                        .w(120)
                        .changed()
                    {
                        self.expanded = Some(0);
                    }
                    ui.spacer();
                    let mut summary = format!("{} 项", count(n as u32));
                    if w >= 960. || !matches!(*title, FILES | XML | PROTECTED) {
                        summary.push_str(&format!(
                            "  ·  合计 {}",
                            total(group.bytes, group.missing, n, unit)
                        ));
                    }
                    ui.text(summary).font_medium().tabular_nums(true);
                });
                if *title == XML {
                    ui.text(format!(
                        "已解析 {} 个目录模板，仅显示内置扫描之外的匹配文件。",
                        self.xml_paths
                    ))
                    .text_sm()
                    .muted();
                    if n == 0 {
                        ui.empty("本次没有新增文件").icon(Icon::Search);
                        return;
                    }
                }
                let file = matches!(*title, FILES | XML);
                ui.key((*title, self.ascending), |ui| {
                    let area = ui
                        .list(n)
                        .fill()
                        .estimated_row_height(66.)
                        .scroll_smooth()
                        .show(|ui, i| {
                            let known = n - group.missing;
                            let idx = if self.ascending && i < known {
                                known - 1 - i
                            } else {
                                i
                            };
                            let row = &group.rows[idx];
                            let expanded = self.expanded == Some(i);
                            ui.column().w_fill().gap(0).children(|ui| {
                                ui.separator();
                                if entry(ui, row, unit, expanded, file) {
                                    self.expanded = (!expanded).then_some(i);
                                }
                                if expanded {
                                    ui.column().w_fill().pb(12).children(|ui| {
                                        if details(ui, &row.attribution.classification) {
                                            target = if file {
                                                std::path::Path::new(&row.path)
                                                    .parent()
                                                    .map(|p| p.to_string_lossy().into_owned())
                                            } else {
                                                Some(row.path.clone())
                                            };
                                        }
                                    });
                                }
                            });
                        });
                    scroll.track(area);
                });
            });
        target
    }
}

fn entry(ui: &mut Ui<'_>, row: &FileEntry, unit: &Unit, expanded: bool, file: bool) -> bool {
    let p = Palette::of(&ui.theme());
    let at = &row.attribution;
    let c = &at.classification;
    let name = match at.candidates.iter().find(|o| o.level == at.owner_level) {
        Some(owner) if at.conflicts.is_empty() && !owner.name.eq_ignore_ascii_case(&row.name) => {
            format!("{} · {}", owner.name, row.name)
        }
        _ => row.name.clone(),
    };
    let (clicked, response) = ui
        .row()
        .w_fill()
        .h(66)
        .gap(10)
        .px(4)
        .rounded(6)
        .hover(|s| s.bg(p.hover_bg))
        .children_with_response(|ui| {
            if file {
                icons::file(ui);
            } else {
                icons::folder(ui);
            }
            ui.column().w_fill().gap(5).children(|ui| {
                ui.row().w_fill().gap(9).children(|ui| {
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
                ui.text(&row.path)
                    .w_fill()
                    .truncate()
                    .text_sm()
                    .muted()
                    .tooltip(&row.path);
            });
            if row.size_state == "partial" {
                theme::pill(ui, "部分大小", p.neutral);
            }
            ui.text(amount(row.bytes.as_deref(), unit))
                .font_medium()
                .tabular_nums(true);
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

fn details(ui: &mut Ui<'_>, c: &Classification) -> bool {
    let p = Palette::of(&ui.theme());
    let mut locate = false;
    ui.row()
        .w_fill()
        .p(14)
        .gap(12)
        .rounded(8)
        .bg(p.card.mix(p.accent_fg, 0.055))
        .children(|ui| {
            ui.column().w_fill().gap(8).children(|ui| {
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
                        ui.text(label).w(60).font_medium();
                        ui.text(value).w_fill();
                    });
                }
            });
            locate = ui.button("目录详情").small().clicked();
        });
    locate
}
