use crate::{
    Lens, Work,
    charts::TreemapItem,
    icons,
    theme::{self, Palette},
    zh::*,
};
use cpui::{IconName as Icon, Rect, Tone, Ui};
use dir_lens::{
    db::{Page, ProjectUsage, duplicates},
    insights::StorageInsights,
    model::LargeFileItem,
    settings::Unit,
};
use std::{sync::{Arc, atomic::Ordering::Relaxed}, time::Instant};

mod locations;
mod projects;

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, Hash)]
pub enum Mode {
    #[default]
    Distribution,
    Large,
    Duplicates,
    Projects,
    Locations,
}

#[derive(Default)]
pub struct Space {
    pub map: Option<Page>,
    pub trend: Option<(String, Vec<crate::charts::TrendPoint>)>,
    files: FileFilters,
    pub large: Option<Vec<LargeFileItem>>,
    pub duplicates: Duplicates,
    pub projects: Option<Vec<ProjectUsage>>,
    pub insights: Option<Box<StorageInsights>>,
    pub mode: Mode,
    category: Option<usize>,
    trail: Vec<(i64, String)>,
    selected: usize,
}

impl Space {
    pub fn accept_large(&mut self, files: Vec<LargeFileItem>) {
        // 保留用户输入，只丢弃依赖上一批数据的行号和大小分组。
        self.files.size = FileSize::All;
        self.files.rows = None;
        self.files.sizes = size_options(&files);
        self.large = Some(files);
    }
}

pub(crate) fn split(items: &[(usize, f64)], rect: Rect, draw: &mut impl FnMut(usize, Rect)) {
    if items.len() == 1 {
        draw(items[0].0, rect);
        return;
    }
    if items.is_empty() {
        return;
    }
    // 沿长边划分接近一半的权重，减少细长区块。
    let total: f64 = items.iter().map(|x| x.1).sum();
    let mut part = items[0].1;
    let mut n = 1;
    while n + 1 < items.len() && part + items[n].1 / 2. < total / 2. {
        part += items[n].1;
        n += 1;
    }
    let fraction = (part / total) as f32;
    let (mut a, mut b) = (rect, rect);
    // 宽高接近时上下分块，给横排目录名多留一到两个字的宽度。
    if rect.w >= rect.h + 16. {
        a.w *= fraction;
        b.x += a.w;
        b.w -= a.w;
    } else {
        a.h *= fraction;
        b.y += a.h;
        b.h -= a.h;
    }
    split(&items[..n], a, draw);
    split(&items[n..], b, draw);
}

impl Lens {
    pub fn space_request(&mut self, force: bool) {
        let s = &mut self.space;
        let work = match s.mode {
            Mode::Distribution if force || s.map.is_none() => {
                s.map = None;
                s.selected = 0;
                Work::Map(s.trail.last().map(|v| v.0))
            }
            Mode::Large if force || s.large.is_none() => {
                s.large = None;
                Work::Large
            }
            Mode::Projects if force || s.projects.is_none() => {
                s.projects = None;
                Work::Projects
            }
            Mode::Locations if force || s.insights.is_none() => {
                s.insights = None;
                Work::Insights
            }
            Mode::Duplicates if force => {
                let d = &mut s.duplicates;
                let progress = Arc::new(duplicates::Progress::default());
                d.last_read = (Instant::now(), 0);
                d.speed = 0;
                d.progress = Some(progress.clone());
                d.report = None;
                d.selected = 0;
                Work::Duplicates(d.minimum, progress)
            }
            _ => return,
        };
        self.notice.clear();
        self.send(work);
    }

    pub fn space_view(&mut self, ui: &mut Ui<'_>, w: f32) {
        let t = ui.theme();
        let p = Palette::of(&t);
        let Some(snap) = self.snap.as_ref().filter(|s| s.require_current().is_ok()) else {
            ui.empty("空间分析")
                .icon(Icon::HardDrive)
                .description("请点击顶栏「采集快照」采集当前盘的完整快照。");
            return;
        };
        let s = &mut self.space;
        let u = &self.prefs.unit;
        let mut force = false;
        let mut switch = false;
        let mut show_all = false;
        let mut path = None;
        let mut project = None;
        let mut trend = None;
        let mut copied_msg = None;
        ui.column().fill().p(20).gap(12).bg(p.canvas).children(|ui| {
            ui.row().w_fill().gap(12).children(|ui| {
                ui.row().disabled(self.pending).children(|ui| {
                    switch = ui.with_theme(theme::navigation(t), |ui| {
                        ui.segmented(&mut s.mode).children(|g| {
                            g.item(Mode::Distribution, "目录分布");
                            g.item(Mode::Large, "大文件");
                            g.item(Mode::Duplicates, "重复文件");
                            g.item(Mode::Projects, "开发项目");
                            g.item(Mode::Locations, "特殊位置");
                        })
                    });
                });
                if switch {
                    self.notice.clear();
                    ui.clear_focus();
                }
                ui.spacer();
                // 目录、文件和项目都来自同一份快照。只有特殊位置的时间条件会随日期变化。
                if s.mode == Mode::Locations {
                    force = ui.button("刷新位置").small().ghost().icon(Icon::Refresh)
                        .disabled(self.pending).clicked();
                }
                let used = snap.volume_used_bytes.as_deref();
                let total = snap.volume_total_bytes.as_deref();
                let number = |n: Option<&str>| n?.parse::<f64>().ok();
                let ratio = number(used).zip(number(total))
                    .filter(|(_, b)| *b > 0.)
                    .map(|(a, b)| (a / b).clamp(0., 1.));
                let caption = if self.history.list.update_count(snap.id) > 0 { "采集时已用" } else { "已用" };
                let capacity = format!("{caption} {} / {}", amount(used, u), amount(total, u));
                let compact = w < 910. && s.mode == Mode::Locations;
                if !compact || ratio.is_none() {
                    ui.text(&capacity).truncate().tabular_nums(true).tooltip(format!(
                        "{} 整盘采集于 {}\n{} · {} 个目录，{} 个缺少大小",
                        snap.scope, date(Some(snap.started as i64)), capacity,
                        count(snap.count), count(snap.missing_size_count)
                    ));
                }
                if let Some(r) = ratio {
                    if w >= 980. {
                        theme::meter_bar(ui, "space_vol", r, (w * 0.18).min(288.).into(), 7., theme::MeterKind::Drive);
                    }
                    let pct = theme::short_pct(r);
                    ui.text(if compact { format!("{caption} {pct}") } else { pct }).font_medium().tabular_nums(true)
                        .text_color(if r >= 0.90 { p.danger.1 } else if r >= 0.75 { p.suspect.1 } else { p.accent_fg })
                        .tooltip(&capacity);
                }
            });
            if self.pending {
                if let Some(progress) = &s.duplicates.progress {
                    let total = progress.bytes_read.load(Relaxed);
                    let (at, previous) = s.duplicates.last_read;
                    let elapsed = at.elapsed().as_secs_f64();
                    if elapsed >= 0.8 {
                        s.duplicates.speed = (total.saturating_sub(previous) as f64 / elapsed) as u64;
                        s.duplicates.last_read = (Instant::now(), total);
                    }
                    ui.row().w_fill().gap(10).children(|ui| {
                        ui.spinner();
                        let n = progress.examined.load(Relaxed);
                        if let Some(&(started, base, planned)) = progress.verifying.get() {
                            let done = total.saturating_sub(base);
                            let seconds = started.elapsed().as_secs_f64();
                            ui.text(format!("完整核验 · {:.1}%", done as f64 * 100. / planned as f64));
                            if seconds >= 1. && done > 0 {
                                let left = (planned.saturating_sub(done) as f64 * seconds / done as f64).ceil() as u64;
                                ui.text(format!("预计剩余 {}分{}秒", left / 60, left % 60)).muted();
                            }
                        } else if n == 0 {
                            ui.text("正在从快照筛选同大小文件…");
                        } else {
                            ui.text(format!("采样与缓存检查 · 已处理 {n} 项"));
                        }
                        ui.spacer();
                        let cancelling = progress.cancelled();
                        if ui.button(if cancelling { "取消中…" } else { "取消查找" })
                            .disabled(cancelling).clicked()
                        {
                            progress.cancel();
                        }
                    });
                    ui.row().w_fill().gap(16).children(|ui| {
                        let rate = bytes(Some(&s.duplicates.speed.to_string()));
                        let read = amount(Some(&total.to_string()), u);
                        ui.text(format!("已读取 {read} · {rate}/s")).tabular_nums(true).muted();
                        ui.text(format!("复用缓存 {} 项", progress.cache_hits.load(Relaxed))).muted();
                    });
                    ui.request_repaint_after(std::time::Duration::from_millis(150));
                    return;
                }
                ui.column()
                    .fill()
                    .bg(p.card)
                    .bordered()
                    .rounded(10)
                    .p(20)
                    .gap(10)
                    .children(|ui| {
                        ui.row().gap(8).children(|ui| {
                            ui.spinner();
                            ui.text("正在后台分析…").muted();
                        });
                        ui.skeleton().h(20);
                        ui.skeleton().h(20).w(420);
                        ui.skeleton().h(20).w(300);
                    });
                return;
            }
            if !self.notice.is_empty() {
                ui.alert(&self.notice).danger();
                if !matches!(s.mode, Mode::Duplicates | Mode::Locations)
                    && ui.button("重新加载").small().clicked()
                {
                    force = true;
                }
            }
            ui.key(s.mode, |ui| match s.mode {
                Mode::Distribution => {
                    let Some(map) = &s.map else { return };
                    // 快照按字节数降序返回，0 B 和未知大小排在最后，不能给它们分配面积。
                    let n = map.rows.partition_point(|d| d.bytes.as_deref().is_some_and(|b| b != "0"));
                    let rows = &map.rows[..n];
                    ui.row().w_fill().gap(10).children(|ui| {
                        if ui.button("上一级")
                            .icon(Icon::ChevronLeft)
                            .small()
                            .disabled(s.trail.is_empty())
                            .clicked()
                        {
                            s.trail.pop();
                            s.trend = None;
                            force = true;
                        }
                        let root = s.trail.last().map_or(&snap.scope, |v| &v.1);
                        ui.text(root).font_medium().truncate().tooltip(root);
                        ui.text(if n < map.rows.len() {
                            format!("{n} 个有占用的目录")
                        } else if map.next.is_some() {
                            format!("前 {n} 个子目录")
                        } else {
                            format!("{n} 个子目录")
                        }).muted();
                        if map.next.is_some() || n < map.rows.len() {
                            show_all = ui.button("查看全部目录").small().link()
                                .tooltip("在目录树中查看本层全部目录，包括 0 B 和大小未知的目录")
                                .clicked();
                        }
                        if snap.missing_size_count > 0 {
                            ui.text(format!("全卷 {} 个目录缺少大小", count(snap.missing_size_count)))
                                .text_sm().muted();
                        }
                        ui.spacer();
                        if w > 980. {
                            ui.text("占比按图中目录计算 · 双击进入子目录").text_sm().muted();
                        }
                    });
                    if rows.is_empty() {
                        ui.empty(if map.rows.is_empty() { "此层没有子目录" } else { "本层暂无已知占用" })
                            .icon(Icon::Folder)
                            .description("目录分布只显示已知大小大于 0 B 的子目录。");
                        return;
                    }
                    let history = s.trend.as_ref()
                        .filter(|(name, _)| rows.get(s.selected).is_some_and(|d| &d.path == name));
                    if let Some((_, points)) = history {
                        crate::charts::trend(ui, points, u, &mut self.scroll);
                    }
                    let items: Vec<_> = rows.iter().map(|d| {
                        let weight = d.bytes.as_deref().and_then(|v| v.parse::<f64>().ok())
                            .filter(|n| *n > 0.).unwrap_or(0.);
                        let mut detail = amount(d.bytes.as_deref(), u);
                        if d.size_state == "partial" {
                            detail.insert_str(0, "≥ ");
                        }
                        TreemapItem {
                            name: &d.name,
                            path: &d.path,
                            weight,
                            detail,
                        }
                    }).collect();
                    let expanded = history.is_some();
                    let mut descend = false;
                    ui.row().fill().gap(14).children(|ui| {
                        let event = ui.column().fill().children(|ui| {
                            crate::charts::treemap_canvas(ui, "space_tm", &items, Some(s.selected), None)
                        });
                        let picked = event.clicked.or(event.double_clicked);
                        if let Some(i) = picked {
                            s.selected = i;
                            descend = event.double_clicked.is_some();
                        }
                        ui.column()
                            .w((w * 0.31).clamp(302., 408.))
                            .h_fill()
                            .p(14)
                            .gap(10)
                            .bg(p.card)
                            .bordered()
                            .rounded(10)
                            .children(|ui| {
                                ui.row().w_fill().px(8).children(|ui| {
                                    ui.text("目录").font_semibold();
                                    ui.spacer();
                                    ui.text("逻辑占用 ↓").text_sm().muted();
                                });
                                ui.separator();
                                let area = ui.list(rows.len())
                                    .fill()
                                    .row_height(36.)
                                    .scroll_smooth()
                                    .row_key(|i| rows[i].id)
                                    .show(|ui, i| {
                                        let d = &rows[i];
                                        let active = i == s.selected;
                                        let selected = ui.animate_with("selected", if active { 1. } else { 0. }, theme::motion_fast());
                                        let bg = p.card.mix(p.accent_fg, selected * 0.12);
                                        let (_, row) = ui.row()
                                            .fill().px(8).gap(9).rounded(6).bg(bg)
                                            .hover(|st| st.bg(if active { bg } else { bg.mix(t.accent, 0.06) }))
                                            .children_with_response(|ui| {
                                                theme::swatch(ui, p.treemap_swatch(i, active), 12.);
                                                ui.text(&d.name).w_fill().truncate()
                                                    .when(active, |st| st.font_medium());
                                                ui.text(&items[i].detail).tabular_nums(true);
                                            });
                                        if row.hovered() {
                                            ui.set_cursor(cpui::CursorIcon::Pointer);
                                            theme::cursor_tooltip(ui, &d.path);
                                        }
                                        if row.clicked() || row.double_clicked() {
                                            s.selected = i;
                                            descend = row.double_clicked();
                                        }
                                    });
                                if let Some(i) = picked {
                                    ui.scroll_to_row(&area, i);
                                }
                                self.scroll.track(area);
                                let d = &rows[s.selected];
                                ui.separator();
                                ui.text(&d.path).font_medium().w_fill().truncate().tooltip(&d.path);
                                ui.row().w_fill().gap(8).children(|ui| {
                                    if ui.button(if expanded { "收起历史" } else { "同路径历史" })
                                        .small().clicked()
                                    {
                                        if expanded {
                                            s.trend = None;
                                        } else {
                                            trend = Some(d.path.clone());
                                        }
                                    }
                                    descend |= ui.button("进入子目录").small().disabled(!d.has_children).clicked();
                                    ui.spacer();
                                    if ui.button("在树中浏览").small().primary().clicked() {
                                        path = Some(d.path.clone());
                                    }
                                });
                            });
                    });
                    if descend && rows[s.selected].has_children {
                        let d = &rows[s.selected];
                        s.trail.push((d.id, d.path.clone()));
                        s.trend = None;
                        force = true;
                    }
                }
                Mode::Large => {
                    if let Some(files) = &s.large {
                        path = s.files.show(ui, files, u, &mut self.scroll, &mut copied_msg);
                    }
                }
                Mode::Duplicates => {
                    let d = &mut s.duplicates;
                    ui.row().w_fill().gap(10).children(|ui| {
                        ui.text("单个文件");
                        if ui.select(&mut d.minimum, &[
                            (1, "所有非空文件"),
                            (1 << 20, "至少 1 MB"),
                            (10 << 20, "至少 10 MB"),
                            (100 << 20, "至少 100 MB"),
                            (1 << 30, "至少 1 GB"),
                        ]).w(144).changed() {
                            d.report = None;
                        }
                        ui.spacer();
                        force = ui.button(if d.report.is_some() { "重新查找" } else { "开始查找" })
                            .icon(Icon::Search).primary().clicked();
                    });
                    ui.text("点击查找后会读取本机文件。先采样，再用完整 SHA-256 核验。跳过云占位和重解析点，硬链接只计一次。")
                        .text_sm().muted();
                    if let Some(report) = &d.report {
                        let extra = amount(Some(&report.extra_bytes.to_string()), u);
                        ui.row().w_fill().gap(12).children(|ui| {
                            ui.text(format!("{} 组重复文件", report.groups.len())).font_semibold();
                            ui.text(format!("重复逻辑占用 {extra}"))
                                .tooltip("每组扣除一份后合计，实际可释放空间可能不同。");
                            ui.spacer();
                            let read = amount(Some(&report.bytes_read.to_string()), u);
                            let stats = format!("本次读取 {read} · 复用缓存 {} 项", report.cache_hits);
                            if w > 980. {
                                ui.text(&stats).text_sm().muted();
                            }
                            ui.text(format!("已检查 {} 项 · 跳过 {} 项", report.checked, report.skipped))
                                .tooltip(&stats)
                                .text_sm().muted();
                        });
                        if report.cache_failed {
                            ui.alert("部分哈希缓存未能写入，下次查找将重新读取这些文件。").warning();
                        }
                        if report.groups.is_empty() {
                            ui.empty("没有确认重复的文件").description("可降低文件大小门槛，或更新快照后重新查找。");
                        } else {
                            path = duplicate_groups(ui, report, &mut d.selected, u, &mut self.scroll, &mut copied_msg);
                        }
                    } else if self.notice.is_empty() {
                        ui.empty("查找内容相同的文件").icon(Icon::Search)
                            .description("先从当前快照筛选同大小文件。查找可能耗时较长，可随时取消。");
                    }
                }
                Mode::Projects => {
                    if let Some(rows) = &s.projects {
                        project = projects::show(ui, rows, u, &mut self.scroll);
                    }
                }
                Mode::Locations => {
                    if let Some(report) = &s.insights {
                        path = locations::show(ui, report, &mut s.category, u,
                            &mut self.scroll, &mut copied_msg);
                    }
                }
            });
        });
        if let Some(msg) = copied_msg {
            self.toast(msg, Tone::Success);
        }
        if show_all {
            if let Some((id, root)) = self.space.trail.last() {
                self.enter(*id, root.clone());
            } else {
                self.locate(self.scope.clone());
            }
        } else if let Some(query) = project {
            self.open_development(query);
        } else if let Some(pr) = path {
            self.locate(pr);
        } else if let Some(pr) = trend {
            self.send(Work::PathTrend(pr));
        } else if force || switch {
            self.space_request(force);
        }
    }
}

pub struct Duplicates {
    minimum: u64,
    selected: usize,
    last_read: (Instant, u64),
    speed: u64,
    pub progress: Option<Arc<duplicates::Progress>>,
    pub report: Option<duplicates::Report>,
}

impl Default for Duplicates {
    fn default() -> Self {
        Self {
            minimum: 1 << 20,
            selected: 0,
            last_read: (Instant::now(), 0),
            speed: 0,
            progress: None,
            report: None,
        }
    }
}

fn file_actions(ui: &mut Ui<'_>, path: &str, copied: &mut Option<String>) -> Option<String> {
    if ui.button("复制路径").small().ghost().icon(Icon::Copy).icon_only()
        .tooltip("复制文件完整路径").clicked()
    {
        ui.copy_text(path);
        *copied = Some("已复制文件路径".into());
    }
    let parent = std::path::Path::new(path)
        .parent()
        .and_then(|p| p.to_str())
        .filter(|p| !p.is_empty() && !p.contains('\u{fffd}'));
    if ui.button("定位").small().ghost().tooltip("在目录树中定位父目录").disabled(parent.is_none()).clicked() {
        return parent.map(str::to_owned);
    }
    None
}

fn duplicate_groups(
    ui: &mut Ui<'_>,
    report: &duplicates::Report,
    selected: &mut usize,
    unit: &Unit,
    scroll: &mut crate::view::WorkspaceScroll,
    copied: &mut Option<String>,
) -> Option<String> {
    let p = Palette::of(&ui.theme());
    let mut target = None;
    ui.row().fill().gap(12).children(|ui| {
        let multiple = report.groups.len() > 1;
        if multiple {
            ui.column().w(220).h_fill().p(10).gap(8).rounded(10).bordered().bg(p.card).children(|ui| {
                ui.text("按重复占用排序").text_sm().muted();
                let area = ui.list(report.groups.len()).fill().row_height(58.).scroll_smooth().show(|ui, i| {
                    let group = &report.groups[i];
                    let size = amount(Some(&group.extra_bytes().to_string()), unit);
                    let name = group.paths[0].rsplit('\\').next().unwrap_or_default();
                    let (_, row) = ui.column().fill().px(8).justify_center().gap(4).rounded(6)
                        .when(i == *selected, |s| s.bg(p.selected_bg))
                        .hover(|s| s.bg(p.hover_bg))
                        .children_with_response(|ui| {
                            ui.row().w_fill().gap(6).children(|ui| {
                                icons::file(ui);
                                ui.text(name).w_fill().truncate().font_medium();
                            });
                            ui.row().w_fill().children(|ui| {
                                ui.text(format!("#{} · {} 份", i + 1, group.paths.len())).text_sm().muted();
                                ui.spacer();
                                ui.text(size).tabular_nums(true).text_sm();
                            });
                        });
                    if row.hovered() {
                        ui.set_cursor(cpui::CursorIcon::Pointer);
                    }
                    if row.clicked() {
                        *selected = i;
                    }
                });
                scroll.track(area);
            });
        }
        let group = &report.groups[*selected];
        ui.column().fill().p(12).gap(8).rounded(10).bordered().bg(p.card).children(|ui| {
            let size = amount(Some(&group.bytes.to_string()), unit);
            let prefix = if multiple { format!("第 {} 组 · ", *selected + 1) } else { String::new() };
            ui.text(format!("{prefix}共 {} 份 · 每份 {size}", group.paths.len())).font_semibold();
            ui.text("内容相同的文件可能各有用途，请核对路径。").text_sm().muted();
            ui.separator();
            let area = ui.list(group.paths.len()).fill().row_height(60.).scroll_smooth()
                .row_key(|i| &group.paths[i])
                .show(|ui, i| {
                    let path = &group.paths[i];
                    let file = std::path::Path::new(path);
                    let parent = file.parent().and_then(|p| p.to_str());
                    ui.row().fill().px(6).gap(8).rounded(6)
                        .when(i % 2 == 1, |s| s.bg(p.grid_alt)).children(|ui| {
                            let name = file.file_name().and_then(|n| n.to_str()).unwrap_or(path);
                            icons::file(ui);
                            ui.column().w_fill().gap(4).children(|ui| {
                                ui.text(name)
                                    .w_fill().truncate().font_medium().tooltip(path);
                                ui.text(parent.unwrap_or_default()).w_fill().truncate().text_sm().muted().tooltip(path);
                            });
                            if let Some(folder) = file_actions(ui, path, copied) {
                                target = Some(folder);
                            }
                        });
                });
            scroll.track(area);
        });
    });
    target
}

#[derive(Default)]
struct FileFilters {
    term: String,
    kind: usize,
    size: FileSize,
    sizes: Vec<(FileSize, String)>,
    rows: Option<Vec<usize>>,
}

#[derive(Clone, Default, PartialEq)]
enum FileSize {
    #[default]
    All,
    Same,
    Exact(String),
}

fn size_options(files: &[LargeFileItem]) -> Vec<(FileSize, String)> {
    let mut groups = files.chunk_by(|a, b| a.bytes == b.bytes).filter(|g| g.len() > 1).peekable();
    let Some(first) = groups.next() else { return Vec::new() };
    let mut choices = vec![(FileSize::All, "全部大小".into()), (FileSize::Same, "仅同大小".into())];
    // 只有一组时，「仅同大小」已经能选中它。
    if groups.peek().is_some() {
        for group in std::iter::once(first).chain(groups) {
            let b = &group[0].bytes;
            choices.push((FileSize::Exact(b.clone()), format!("{b} B · {} 项", group.len())));
        }
    }
    choices
}

#[test]
fn same_size_groups_precede_text_and_type_filters() {
    assert_eq!(FILE_KINDS[file_kind(r"C:\folder.zip\演示.PDF")].0, "PDF");
    assert_eq!(FILE_KINDS[file_kind(r"C:\folder.zip\README")].0, "其他");
    let files = [
        (r"C:\a.iso", "300"),
        (r"C:\示例\B.ZIP", "200"),
        (r"C:\c.iso", "200"),
        (r"C:\d.log", "100"),
        (r"C:\e.log", "100"),
    ].map(|(path, bytes)| LargeFileItem {
        path: path.into(),
        bytes: bytes.into(),
        modified: None,
        attributes: None,
    });
    assert!(size_options(&files[..2]).is_empty());
    assert_eq!(size_options(&files[..3]).len(), 2);
    let options = size_options(&files);
    assert_eq!(options.len(), 4);
    let mut filters = FileFilters { size: options[1].0.clone(), ..Default::default() };
    assert_eq!(filters.matching(&files), &[1, 2, 3, 4]);
    filters.rows = None;
    filters.term = " 示例\\b ".into();
    filters.kind = file_kind("archive.zip");
    assert_eq!(filters.matching(&files), &[1]);
    filters.rows = None;
    filters.size = options[3].0.clone();
    assert!(filters.matching(&files).is_empty());
    filters.rows = None;
    filters.size = options[2].0.clone();
    assert_eq!(filters.matching(&files), &[1]);
}

impl FileFilters {
    fn matching(&mut self, files: &[LargeFileItem]) -> &[usize] {
        self.rows.get_or_insert_with(|| {
            let term = self.term.trim().to_lowercase();
            (0..files.len()).filter(|&i| {
                let f = &files[i];
                // 快照按字节数降序返回，同大小文件一定相邻。分组不受其他筛选影响。
                let matches = match &self.size {
                    FileSize::All => true,
                    FileSize::Same => (i > 0 && files[i - 1].bytes == f.bytes)
                        || files.get(i + 1).is_some_and(|next| next.bytes == f.bytes),
                    FileSize::Exact(b) => b == &f.bytes,
                };
                matches && (self.kind == 0 || file_kind(&f.path) == self.kind)
                    && (term.is_empty() || f.path.to_lowercase().contains(&term))
            }).collect()
        })
    }

    fn show(
        &mut self,
        ui: &mut Ui<'_>,
        files: &[LargeFileItem],
        u: &Unit,
        scroll: &mut crate::view::WorkspaceScroll,
        copied: &mut Option<String>,
    ) -> Option<String> {
        let mut target = None;
        let t = ui.theme();
        let p = Palette::of(&t);
        let mut changed = false;
        ui.row().w_fill().gap(10).children(|ui| {
            changed |= ui.text_input(&mut self.term)
                .icon(Icon::Search)
                .placeholder("搜索文件路径")
                .max_length(256)
                .w_fill().changed();
            static KINDS: std::sync::LazyLock<Vec<(usize, &str)>> = std::sync::LazyLock::new(|| {
                FILE_KINDS.iter().enumerate().map(|(i, kind)| (i, kind.0)).collect()
            });
            changed |= ui.select(&mut self.kind, &KINDS).w(136).changed();
            if !self.sizes.is_empty() {
                changed |= ui.select(&mut self.size, &self.sizes).w(198).changed();
            }
            if (!self.term.is_empty() || self.kind != 0 || self.size != FileSize::All)
                && ui.button("清空").small().ghost().clicked()
            {
                self.term.clear();
                self.kind = 0;
                self.size = FileSize::All;
                changed = true;
            }
        });
        if changed {
            self.rows = None;
        }
        let hint = if self.size == FileSize::All {
            "快照中的非空文件，按大小列出前 1,000 项"
        } else {
            "按筛选前的字节数分组，大小相同的文件内容可能不同"
        };
        let rows = self.matching(files);
        ui.text(format!("匹配 {} / {} 项 · {hint}", rows.len(), files.len())).text_sm().muted();
        ui.column()
            .fill()
            .bg(p.card)
            .bordered()
            .rounded(10)
            .p(8)
            .children(|ui| {
                if rows.is_empty() {
                    if files.is_empty() {
                        ui.empty("快照中没有非空文件").icon(Icon::HardDrive)
                            .description("请确认这份快照是否包含文件清单。");
                    } else {
                        ui.empty("没有匹配的文件").icon(Icon::Search)
                            .description("可更换关键词或点击「清空」恢复全部结果。");
                    }
                    return;
                }
                let now = now_ms();
                let area = ui.list(rows.len())
                    .fill()
                    .row_height(60.)
                    .scroll_smooth()
                    .row_key(|i| rows[i])
                    .show(|ui, i| {
                        let f = &files[rows[i]];
                        let attr = dir_lens::inspect::decode_attributes(f.attributes);
                        let stale = stale_badge(f.modified, now);
                        let file = std::path::Path::new(&f.path);
                        let parent = file.parent().and_then(|p| p.to_str()).unwrap_or_default();
                        let name = file.file_name().and_then(|n| n.to_str()).unwrap_or(&f.path);
                        let bg = if i % 2 == 1 { p.grid_alt } else { p.card };
                        ui.row()
                            .fill()
                            .px(12)
                            .rounded(7)
                            .bg(bg)
                            .hover(|st| st.bg(bg.mix(t.accent, 0.06)))
                            .gap(12)
                            .children(|ui| {
                                icons::file(ui);
                                ui.column().w_fill().gap(4).children(|ui| {
                                    ui.text(name).w_fill().font_medium().truncate().tooltip(&f.path);
                                    ui.row().w_fill().gap(6).children(|ui| {
                                        ui.text(parent).text_sm().w_fill().truncate().muted().tooltip(&f.path);
                                        for (yes, label, color) in [
                                            (attr.cloud_placeholder, "云占位", p.cache),
                                            (attr.cloud_partial, "按需缓存", p.cache),
                                            (attr.sparse, "稀疏", p.neutral),
                                            (attr.compressed, "压缩", p.neutral),
                                            (attr.reparse_point, "重解析点", p.suspect),
                                        ] {
                                            if yes {
                                                theme::pill(ui, label, color);
                                            }
                                        }
                                    });
                                });
                                ui.text(FILE_KINDS[file_kind(name)].0).w(78).text_sm().muted();
                                ui.text(stale.as_deref().unwrap_or("")).w(66).text_sm().muted();
                                ui.column().w(136).items_end().gap(4).children(|ui| {
                                    ui.text(amount(Some(&f.bytes), u))
                                        .tabular_nums(true)
                                        .font_medium()
                                        .tooltip(format!("{} B", f.bytes));
                                    ui.text(date(f.modified)).text_sm().tabular_nums(true).muted();
                                });
                                if let Some(folder) = file_actions(ui, &f.path, copied) {
                                    target = Some(folder);
                                }
                            });
                    });
                if changed {
                    ui.set_scroll_offset(&area, 0.);
                }
                scroll.track(area);
            });
        target
    }
}
