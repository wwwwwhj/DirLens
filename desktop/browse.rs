use crate::{
    Lens, Load, Tab, Task, Work,
    theme::{self, Palette},
    tree::{Filter, Quick},
    view::SORTS,
    zh::*,
};
use cpui::{IconName as Icon, Key, Shortcut, Side, Sizing, Ui};
use dir_lens::model::{DriveInfo, Purpose};
use std::path::Path;

const CARD_HEIGHT: f32 = 60.;
pub const DRIVE_HEADER: f32 = CARD_HEIGHT + 20.;

fn drive_usage(d: &DriveInfo) -> Option<f64> {
    let number = |v: &Option<String>| v.as_ref()?.parse::<f64>().ok();
    number(&d.used_bytes)
        .zip(number(&d.total_bytes))
        .filter(|v| v.1 > 0.)
        .map(|(u, total)| (u / total).clamp(0., 1.))
}

#[derive(Default)]
pub struct Browse {
    back: Vec<(Filter, Option<String>)>,
    forward: Vec<(Filter, Option<String>)>,
    pub compact: bool,
    drive_view: (Option<usize>, f32),
    pub cleanup_filter: Option<String>,
    pub address: bool,
    pub path: String,
}
impl Browse {
    pub fn clear_trail(&mut self) {
        self.back.clear();
        self.forward.clear();
        self.address = false;
    }
    pub fn height(&self) -> f32 {
        if self.compact { 30. } else { 36. }
    }
}
impl Lens {
    pub fn remember(&mut self) {
        if self.browse.back.len() >= 64 {
            self.browse.back.remove(0);
        }
        self.browse
            .back
            .push((self.tree.filter.clone(), self.focus.clone()));
        self.browse.forward.clear();
    }
    pub fn go_history(&mut self, forward: bool) {
        let b = &mut self.browse;
        let (from, to) = if forward {
            (&mut b.forward, &mut b.back)
        } else {
            (&mut b.back, &mut b.forward)
        };
        if let Some((mut f, label)) = from.pop() {
            to.push((self.tree.filter.clone(), self.focus.clone()));
            f.files = self.tree.filter.files;
            self.browse.address = false;
            self.tree.filter = f;
            self.focus = label;
            self.search = self.tree.filter.query.clone();
            self.load(Load::Root);
        }
    }
    fn start_tree_navigation(&mut self) {
        if self.tab != Tab::Tree {
            self.tab_at = std::time::Instant::now();
            self.tab = Tab::Tree;
        }
        self.remember();
        self.reset();
    }

    pub fn locate(&mut self, path: String) {
        self.start_tree_navigation();
        if !path
            .trim_end_matches(['\\', '/'])
            .eq_ignore_ascii_case(self.scope.trim_end_matches('\\'))
        {
            self.focus = Some(path.clone());
            self.tree.filter.exact = Some(path);
        }
        self.load(Load::Root);
    }
    pub fn open_development(&mut self, query: String) {
        self.start_tree_navigation();
        self.tree.filter.mode = dir_lens::db::Mode::Development;
        self.tree.filter.query = query.clone();
        self.search = query;
        self.load(Load::Root);
    }
    pub fn open_group(&mut self, key: String, name: String, purpose: Option<Purpose>) {
        self.start_tree_navigation();
        self.focus = Some(name);
        self.tree.filter.software = Some(key);
        self.tree.filter.quick = purpose.map_or(Quick::All, Quick::Purpose);
        self.load(Load::Root);
    }
    pub fn enter(&mut self, id: i64, path: String) {
        self.start_tree_navigation();
        self.focus = Some(path);
        self.tree.filter.root = Some(id);
        self.load(Load::Root);
    }
    pub fn browse_keys(&mut self, ui: &mut Ui<'_>) -> bool {
        if ui.shortcut_pressed(Shortcut::command('l')) {
            self.browse.address = true;
            self.browse.path = self
                .focus
                .clone()
                .filter(|_| self.tree.filter.software.is_none())
                .unwrap_or_else(|| self.scope.clone());
            ui.request_repaint();
            return true;
        }
        if self.browse.address {
            return true;
        }
        let next = ui.forward_pressed() || ui.shortcut_pressed(Shortcut::new(Key::Right).alt());
        if next || ui.back_pressed() || ui.shortcut_pressed(Shortcut::new(Key::Left).alt()) {
            self.go_history(next);
            return true;
        }
        if ui.key_pressed(Key::Backspace) || ui.shortcut_pressed(Shortcut::new(Key::Up).alt()) {
            if self.tree.filter.software.is_some() || self.focus.is_none() {
                self.go_history(false);
            } else if let Some(parent) = self.focus.as_ref().and_then(|p| Path::new(p).parent()) {
                self.locate(parent.to_string_lossy().into_owned());
            }
            return true;
        }
        false
    }

    fn drive_card(
        &self,
        ui: &mut Ui<'_>,
        drive: Option<&DriveInfo>,
        width: Sizing,
        active: bool,
    ) -> cpui::Response {
        let t = ui.theme();
        let p = Palette::of(&t);
        let ratio = drive.and_then(drive_usage);
        let prefix = if active { "当前选中 " } else { "" };
        let (title, capacity, label) = if let Some(d) = drive {
            let title = format!("{}:  {}", d.letter, d.label);
            let capacity = format!(
                "可用 {} / 共 {}",
                amount(d.free_bytes.as_deref(), &self.prefs.unit),
                amount(d.total_bytes.as_deref(), &self.prefs.unit)
            );
            let mut label = format!("{prefix}{title} · 检测时{capacity}");
            if self.tab == Tab::Cleanup {
                let snapshot = self.analysis.cleanup.as_ref()
                    .and_then(|report| report.volumes.iter().find(|v| v.scope == d.scope));
                if let Some(v) = snapshot {
                    label.push_str(&format!("\n快照 {}", date(Some(v.started as i64))));
                } else {
                    label.push_str("\n暂无完整快照");
                }
            }
            (title, capacity, label)
        } else {
            let n = self.analysis.cleanup.as_ref().map_or(0, |r| r.volumes.len());
            ("全部".into(), format!("{n} 个盘有快照"), format!("{prefix}全部驱动器 · 汇总当前完整快照"))
        };
        ui.key(drive.map(|d| &d.scope), |ui| {
            ui.stack().w(width).h(CARD_HEIGHT).children(|ui| {
                ui.column()
                    .fill()
                    .rounded(8)
                    .border(1, if active { p.accent_fg } else { t.border })
                    .bg(if active { p.selected_bg } else { p.card })
                    .px(12)
                    .justify_center()
                    .gap(4)
                    .children(|ui| {
                        ui.row().w_fill().gap(6).children(|ui| {
                            ui.icon(if drive.is_some() { Icon::HardDrive } else { Icon::Modules }).size(16)
                                .text_color(if active { p.accent_fg } else { t.muted_foreground });
                            ui.text(&title).w_fill().truncate().font_medium()
                                .text_color(if active { p.accent_fg } else { t.foreground });
                            if let Some(r) = ratio {
                                ui.text(theme::short_pct(r)).text_sm().tabular_nums(true)
                                    .text_color(if r >= 0.9 { p.danger.1 } else { t.muted_foreground });
                            }
                        });
                        if let Some(r) = ratio {
                            theme::meter_bar(ui, "capacity", r, Sizing::FILL, 4., theme::MeterKind::Drive);
                        }
                        ui.text(&capacity).w_fill().truncate().text_sm().muted().tabular_nums(true);
                    });
                // 用整卡大小的原生按钮统一鼠标、键盘焦点和读屏操作。
                let mut button = t;
                button.control_height = CARD_HEIGHT;
                button.muted = t.foreground.alpha(0.06);
                ui.with_theme(button, |ui| {
                    ui.button("").ghost().w_fill().aria_label(&label).tooltip(&label)
                        .disabled(self.busy()).response()
                })
            })
        })
    }

    pub fn drive_strip(&mut self, ui: &mut Ui<'_>) {
        let cleanup = self.tab == Tab::Cleanup;
        let scope = if cleanup { self.browse.cleanup_filter.as_ref() } else { Some(&self.scope) };
        // 「全部」没有盘符，只参与清理范围筛选，不能改变目录树的浏览盘。
        let all = cleanup.then_some(None);
        let cards = all.into_iter().chain(self.drives.iter().map(Some));
        let current = cards.clone().position(|drive| drive.map(|d| &d.scope) == scope);
        let mut selected = None;
        let mut target = None;
        let (_, area) = ui.scroll().flex_row().fill().pt(8).pb(12).gap(8)
            .scrollbar(cpui::Scrollbar::Auto)
            .children_with_response(|ui| {
                // 刷新列表时卷可能已拔出，保留快照所属盘符，避免误认成其他盘。
                if current.is_none() && let Some(scope) = scope {
                    ui.row().h(CARD_HEIGHT).px(12).gap(8).children(|ui| {
                        ui.icon(Icon::HardDrive).size(16);
                        ui.text(format!("{scope}  未检测到")).muted();
                    });
                }
                for (i, drive) in cards.enumerate() {
                    let width = if drive.is_some() { 208 } else { 108 };
                    let card = self.drive_card(ui, drive, width.into(), Some(i) == current);
                    if Some(i) == current {
                        selected = Some(card);
                    }
                    if card.clicked() {
                        ui.scroll_into_view(&card);
                        if Some(i) != current {
                            target = Some(drive.map(|d| d.scope.clone()));
                        }
                    }
                }
            });
        if self.busy() {
            return;
        }
        if let Some(scope) = target {
            if cleanup {
                if let Some(report) = &mut self.analysis.cleanup {
                    report.apply_filter(scope.as_deref());
                }
                self.browse.cleanup_filter = scope;
                ui.request_repaint();
            } else if let Some(scope) = scope {
                self.cleanup_return = None;
                self.change_drive(scope, self.tab, None);
            }
            return;
        }
        // 仅在切盘、重进页面或可视宽度变化时定位，不能打断用户主动滚动。
        let metrics = ui.scroll_metrics(&area);
        let view = (current, metrics.map_or(0., |m| m.viewport));
        if metrics.is_none() || self.browse.drive_view != view {
            if let Some(card) = selected {
                ui.scroll_into_view(&card);
            } else {
                ui.set_scroll_offset(&area, 0.);
            }
            self.browse.drive_view = view;
        }
    }

    pub fn sidebar(&mut self, ui: &mut Ui<'_>) {
        let t = ui.theme();
        let p = Palette::of(&t);
        let mut drive = None;
        let mut filter = None;
        let mut settings = false;
        ui.sheet("navigation")
            .side(Side::Left)
            .size(348)
            .title("驱动器与显示选项")
            .children(|ui| {
                ui.scroll()
                    .fill()
                    .gap(12)
                    .disabled(self.pending)
                    .children(|ui| {
                        ui.row().w_fill().children(|ui| {
                            ui.text("驱动器").text_sm().font_semibold().muted();
                            ui.spacer();
                            if ui.button("刷新列表").icon(Icon::Refresh).small().ghost()
                                .tooltip("更新驱动器列表和可用空间，保留当前快照")
                                .disabled(self.busy()).clicked()
                            {
                                self.send(Work::Drives);
                            }
                        });
                        if self.drives.is_empty() {
                            ui.text("未检测到可用驱动器").text_sm().muted();
                        }
                        for d in &self.drives {
                            if self.drive_card(ui, Some(d), Sizing::FILL, self.scope == d.scope).clicked() {
                                drive = Some(d.scope.clone());
                            }
                        }
                        if let Some(counts) = &self.analysis.purposes {
                            ui.separator();
                            ui.text("全卷目录用途").text_sm().font_semibold().muted();
                            for &(purpose, n) in counts {
                                let quick = Quick::Purpose(purpose);
                                let selected = self.tab == Tab::Tree && self.tree.filter.quick == quick
                                    && self.tree.filter.mode == dir_lens::db::Mode::Branch
                                    && self.tree.filter.software.is_none();
                                let (_, r) = ui
                                    .row()
                                    .w_fill()
                                    .px(10)
                                    .py(8)
                                    .gap(8)
                                    .rounded(8)
                                    .bg(if selected { p.selected_bg } else { p.card })
                                    .border(1, if selected { p.selected_border } else { t.border })
                                    .hover(|s| s.bg(p.hover_bg))
                                    .children_with_response(|ui| {
                                        ui.text(label(PURPOSE, purpose)).w_fill();
                                        ui.text(format!("{} 项", count(n)))
                                            .text_sm()
                                            .tabular_nums(true)
                                            .muted();
                                    });
                                if r.clicked() {
                                    filter = Some(quick);
                                }
                            }
                            ui.text("按快照记录的用途统计，点击查看目录。").text_sm().muted();
                        }
                        ui.separator();
                        ui.switch(&mut self.browse.compact, "紧凑行高");
                        settings = ui.button("全局设置").w_fill().clicked();
                        if ui.button("关闭面板").w_fill().ghost().clicked() {
                            ui.close_dialog("navigation");
                        }
                    });
            });
        if drive.is_some() || filter.is_some() || settings {
            ui.close_dialog("navigation");
        }
        if let Some(scope) = drive.filter(|scope| *scope != self.scope) {
            self.cleanup_return = None;
            self.change_drive(scope, self.tab, None);
        } else if let Some(q) = filter {
            self.start_tree_navigation();
            self.tree.filter.quick = q;
            self.load(Load::Root);
        } else if settings {
            self.open_settings(crate::Section::General);
        }
    }

    fn path_trail(&mut self, ui: &mut Ui<'_>, blocked: bool) {
        let p = Palette::of(&ui.theme());
        if self.tree.filter.mode == dir_lens::db::Mode::Development {
            if ui.button("开发目录")
                .icon(Icon::Code)
                .icon_end(Icon::Close)
                .small()
                .disabled(blocked)
                .tooltip("取消开发目录限制，保留其他筛选")
                .clicked()
            {
                self.remember();
                self.tree.filter.mode = dir_lens::db::Mode::Branch;
                self.load(Load::Root);
            }
            return;
        }
        let mut jump = None;
        if let Some(focus) = self.focus.clone() {
            if self.tree.filter.software.is_some() {
                ui.row().gap(6).children(|ui| {
                    theme::pill(ui, format!("软件 · {focus}"), (p.selected_bg, p.accent_fg));
                });
                return;
            }
            let segments: Vec<&str> = focus
                .trim_end_matches(['\\', '/'])
                .split(['\\', '/'])
                .filter(|s| !s.is_empty())
                .collect();
            let start = segments.len().saturating_sub(4);
            let mut acc = String::new();
            for seg in &segments[..start] {
                acc.push_str(seg);
                acc.push('\\');
            }
            ui.breadcrumb().children(|bc| {
                if start > 0 && bc.item("…").clicked() {
                    jump = Some(acc.clone());
                }
                for (offset, seg) in segments[start..].iter().enumerate() {
                    acc.push_str(seg);
                    if offset == 0 && start == 0 && seg.ends_with(':') {
                        acc.push('\\');
                    }
                    let target = acc.clone();
                    if start + offset + 1 == segments.len() {
                        bc.current(*seg);
                    } else if bc.item(*seg).clicked() {
                        jump = Some(target);
                    }
                    if !acc.ends_with('\\') {
                        acc.push('\\');
                    }
                }
            });
        } else if let Some(s) = &self.snap {
            ui.row().gap(6).children(|ui| {
                ui.icon(Icon::HardDrive).size(14).text_color(p.accent_fg);
                ui.text(&self.scope).font_semibold();
                if s.state != "complete" {
                    theme::pill(ui, "部分快照", p.suspect);
                } else {
                    theme::pill(ui, format!("{} 个目录", count(s.count)), p.neutral);
                }
            });
        } else {
            ui.text(&self.scope).font_semibold();
        }
        if let Some(target) = jump.filter(|_| !blocked) {
            self.locate(target);
        }
    }

    pub fn toolbar(&mut self, ui: &mut Ui<'_>, w: f32) {
        let blocked = self.busy() || self.snap.is_none();
        let t = ui.theme();
        let p = Palette::of(&t);
        if self.browse.address {
            ui.row()
                .w_fill()
                .h(46)
                .px(14)
                .gap(8)
                .bg(p.toolbar)
                .children(|ui| {
                    let input = ui
                        .text_input(&mut self.browse.path)
                        .placeholder("输入当前卷的目录路径")
                        .autofocus()
                        .w_fill()
                        .max_length(32767)
                        .response();
                    if (ui.button("定位").primary().disabled(blocked).clicked()
                        || input.submitted())
                        && !blocked
                    {
                        self.browse.address = false;
                        self.locate(self.browse.path.trim().to_owned());
                        ui.clear_focus();
                    }
                    if ui.button("取消").clicked() || ui.key_pressed(Key::Escape) {
                        self.browse.address = false;
                    }
                });
            ui.separator();
            return;
        }
        if w >= 1140. {
            ui.row()
                .w_fill()
                .h(46)
                .px(14)
                .gap(8)
                .bg(p.toolbar)
                .children(|ui| {
                    self.toolbar_nav(ui, w, blocked);
                    ui.spacer();
                    self.toolbar_filters(ui, w, blocked, (w * 0.16).clamp(180., 250.));
                    self.toolbar_actions(ui);
                });
        } else {
            ui.column()
                .w_fill()
                .px(14)
                .py(6)
                .gap(6)
                .bg(p.toolbar)
                .children(|ui| {
                    ui.row().w_fill().gap(6).children(|ui| {
                        self.toolbar_nav(ui, w, blocked);
                        ui.spacer();
                        self.toolbar_actions(ui);
                    });
                    ui.row().w_fill().gap(8).children(|ui| {
                        self.toolbar_filters(ui, w, blocked, (w - 540.).clamp(150., 360.));
                    });
                });
        }
        ui.separator();
    }

    fn toolbar_nav(&mut self, ui: &mut Ui<'_>, w: f32, blocked: bool) {
        for (next, icon, name) in [
            (false, Icon::ChevronLeft, "后退"),
            (true, Icon::ChevronRight, "前进"),
        ] {
            let empty = if next {
                self.browse.forward.is_empty()
            } else {
                self.browse.back.is_empty()
            };
            if ui
                .button(name)
                .icon(icon)
                .icon_only()
                .small()
                .ghost()
                .tooltip(name)
                .disabled(blocked || empty)
                .clicked()
            {
                self.go_history(next);
            }
        }
        if ui
            .button("根目录")
            .icon(Icon::HardDrive)
            .small()
            .ghost()
            .tooltip("回到根目录并清除筛选")
            .disabled(blocked)
            .clicked()
        {
            self.remember();
            self.reset();
            self.load(Load::Root);
        }
        if self.focus.is_some()
            && self.tree.filter.software.is_none()
            && w >= 920.
            && ui.button("上级").small().ghost().disabled(blocked).clicked()
        {
            let path = self.focus.as_deref().unwrap_or(&self.scope);
            self.locate(
                Path::new(path)
                    .parent()
                    .map_or_else(|| self.scope.clone(), |p| p.to_string_lossy().into_owned()),
            );
        }
        self.path_trail(ui, blocked);
        if ui
            .button("输入路径")
            .icon(Icon::Edit)
            .icon_only()
            .small()
            .ghost()
            .tooltip("输入目录路径 (Ctrl+L)")
            .disabled(blocked)
            .clicked()
        {
            let path = self.focus.as_deref().unwrap_or(&self.scope).to_owned();
            self.browse.address = true;
            self.browse.path = if self.tree.filter.software.is_some() {
                self.scope.clone()
            } else {
                path
            };
        }
    }

    fn toolbar_filters(&mut self, ui: &mut Ui<'_>, w: f32, blocked: bool, search_w: f32) {
        ui.row().w(search_w).gap(6).children(|ui| self.search_bar(ui));
        if self.tree.filter.can_show_files()
            && ui
                .checkbox(&mut self.tree.filter.files, "文件")
                .tooltip("包含本地快照中的文件")
                .disabled(blocked)
                .changed()
        {
            self.tree.cache.clear();
            self.load(Load::Root);
        }
        let mut quick = self.tree.filter.quick;
        let mut days = self.tree.filter.age.map_or(0, |(days, _)| days);
        let time_changed = ui
            .select(&mut days, &[
                (0, "全部时间"),
                (90, "3个月未更"),
                (180, "半年未更"),
                (365, "1年未更"),
                (730, "2年未更"),
                (1095, "3年未更"),
                (1825, "5年未更"),
            ])
            .small()
            .w(110)
            .disabled(blocked)
            .changed();
        let mut options = vec![(Quick::All, "全部分类")];
        options.extend(PURPOSE.iter().map(|&(p, label)| (Quick::Purpose(p), label)));
        options.extend([
            (Quick::Protected, "请勿删除"),
            (Quick::System, "系统目录"),
            (Quick::Missing, "缺少大小"),
        ]);
        if ui
            .select(&mut quick, &options)
            .small()
            .w(122)
            .disabled(blocked)
            .changed()
            || time_changed
        {
            self.remember();
            if time_changed {
                self.tree.filter.age = (days != 0)
                    .then(|| (days, now_ms() - i64::from(days) * 86_400_000));
            }
            self.tree.filter.quick = quick;
            self.tree.filter.root = None;
            self.tree.filter.exact = None;
            if self.tree.filter.software.is_none() {
                self.focus = None;
            }
            self.load(Load::Root);
            return;
        }
        if ui
            .select(&mut self.tree.filter.sort, SORTS)
            .w(126)
            .small()
            .disabled(blocked)
            .changed()
        {
            self.load(Load::Root);
        }
        if w >= 1220.
            && ui
                .button(if self.browse.compact {
                    "标准"
                } else {
                    "紧凑"
                })
                .small()
                .ghost()
                .tooltip("切换行高密度")
                .clicked()
        {
            self.browse.compact = !self.browse.compact;
            self.reveal = true;
        }
    }

    fn toolbar_actions(&mut self, ui: &mut Ui<'_>) {
        if self.current() {
            if self.snap.as_ref().is_some_and(|s| s.can_rollup())
                && ui
                    .button("补算")
                    .small()
                    .disabled(self.busy() || !self.ready())
                    .tooltip("用 Everything 文件索引补算缺失大小")
                    .clicked()
            {
                self.task(Task::Rollup);
            }
            if ui
                .button("重新识别")
                .small()
                .disabled(self.busy())
                .clicked()
            {
                self.task(Task::Reclassify);
            }
        }
    }
}
