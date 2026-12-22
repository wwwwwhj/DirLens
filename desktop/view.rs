use crate::{
    Lens, Tab,
    inspector::{self, Action},
    tree::{Item, Load},
    worker::{Task, Work},
    zh::*,
};
use cpui::{Appearance, IconName as Icon, Key, Ui};
use dir_lens::{db::Sort, model::RiskLevel};

pub const SORTS: &[(Sort, &str)] = &[
    (Sort::Largest, "占用从大到小"),
    (Sort::Smallest, "占用从小到大"),
    (Sort::Name, "名称 A → Z"),
    (Sort::NameDesc, "名称 Z → A"),
    (Sort::Newest, "最近修改"),
    (Sort::Oldest, "最早修改"),
];

impl Lens {
    fn search_bar(&mut self, ui: &mut Ui<'_>) {
        let blocked = self.busy() || self.snap.is_none();
        let input = ui
            .text_input(&mut self.search)
            .w_fill()
            .icon(Icon::Search)
            .placeholder("搜索名称或路径")
            .max_length(256)
            .disabled(blocked)
            .response();
        if (ui.button("搜索").disabled(blocked).clicked() || input.submitted()) && !blocked {
            ui.clear_focus();
            self.remember();
            self.tree.filter.root = None;
            self.tree.filter.exact = None;
            if self.tree.filter.software.is_none() {
                self.focus = None;
            }
            self.analysis.projects = None;
            self.tree.filter.query = self.search.trim().to_owned();
            self.load(Load::Root);
        }
    }
    fn header(&mut self, ui: &mut Ui<'_>, w: f32) {
        let t = ui.theme();
        ui.row().w_fill().h(62).px(16).gap(8).children(|ui| {
            if ui
                .button("浏览侧栏")
                .icon(Icon::ListTree)
                .icon_only()
                .ghost()
                .tooltip("驱动器、分类与显示选项")
                .disabled(self.busy())
                .clicked()
            {
                ui.open_dialog("navigation");
                if self.current() && self.analysis.summary.is_none() {
                    self.send(Work::Classify);
                }
            }
            ui.heading("目录镜").w(66);
            let locked = self.busy();
            let mut tab = self.tab;
            ui.row().disabled(locked).children(|ui| {
                let items = [
                    (Tab::Tree, "目录树"),
                    (Tab::Junk, "垃圾与缓存"),
                    (Tab::Software, "按软件"),
                    (Tab::Dev, "开发环境"),
                    (Tab::Residue, "疑似残留"),
                    (Tab::Space, "空间分析"),
                    (Tab::History, "历史对比"),
                    (Tab::Settings, "设置"),
                ];
                if w < 1380. {
                    ui.select(&mut tab, &items).w(136);
                } else {
                    ui.segmented(&mut tab).children(|g| {
                        for (value, name) in items {
                            g.item(value, name);
                        }
                    });
                }
            });
            if !locked {
                for (k, value) in [
                    (Key::F1, Tab::Tree),
                    (Key::F2, Tab::Space),
                    (Key::F3, Tab::History),
                    (Key::F4, Tab::Settings),
                    (Key::F7, Tab::Junk),
                    (Key::F10, Tab::Software),
                    (Key::F8, Tab::Dev),
                    (Key::F9, Tab::Residue),
                ] {
                    if ui.key_pressed(k) {
                        tab = value;
                    }
                }
                if tab != self.tab {
                    ui.clear_focus();
                    self.navigate(tab);
                }
            }
            let options: Vec<_> = self
                .drives
                .iter()
                .map(|d| (d.scope.clone(), format!("{}:  {}", d.letter, d.label)))
                .collect();
            let busy = self.busy();
            if !options.is_empty()
                && ui
                    .select(&mut self.scope, &options)
                    .w(if w > 900. { 156 } else { 96 })
                    .disabled(busy)
                    .changed()
            {
                self.notice.clear();
                self.refresh(None);
            }
            if ui
                .button("重新检测")
                .icon(Icon::Refresh)
                .icon_only()
                .ghost()
                .tooltip("检测 Everything 与驱动器")
                .disabled(self.busy())
                .clicked()
            {
                self.notice.clear();
                self.refresh(None);
            }
            ui.spacer();
            if self.tab.list() && w >= 960. {
                ui.row()
                    .w((w - if w >= 1380. { 1150. } else { 745. }).clamp(184., 372.))
                    .gap(6)
                    .children(|ui| self.search_bar(ui));
            }
            if let Some(j) = &self.job {
                if ui
                    .button("取消任务")
                    .disabled(matches!(j.state, "cancelling" | "publishing"))
                    .clicked()
                {
                    let _ = self.tx.send(Work::Cancel(j.id));
                }
            } else {
                let enabled = self.ready() && !self.busy();
                if ui
                    .button("采集目录")
                    .icon(Icon::Play)
                    .primary()
                    .tooltip("从 Everything 采集目录 (F5)")
                    .disabled(!enabled)
                    .clicked()
                    || (enabled && ui.key_pressed(Key::F5))
                {
                    self.task(Task::Inventory);
                }
            }
            if ui
                .button("切换主题")
                .ghost()
                .icon(if t.is_dark() { Icon::Sun } else { Icon::Moon })
                .icon_only()
                .tooltip("切换主题 (F6)")
                .clicked()
                || ui.key_pressed(Key::F6)
            {
                ui.set_appearance(if !t.is_dark() {
                    Appearance::Dark
                } else {
                    Appearance::Light
                });
            }
            if self.tab.list()
                && ui
                    .button("详情")
                    .ghost()
                    .icon(Icon::PanelRight)
                    .icon_only()
                    .tooltip("显示或隐藏详情")
                    .disabled(self.editor.is_some())
                    .clicked()
            {
                self.panel = !self.panel;
                self.selected(self.picked);
            }
        });
    }

    fn keys(&mut self, ui: &mut Ui<'_>, page: usize) {
        if self.tab == Tab::Tree && !self.busy() && self.browse_keys(ui) {
            return;
        }
        if self.browse.address || self.pending || self.editor.is_some() || self.tree.rows.is_empty()
        {
            return;
        }
        let i = self.tree.selected;
        let last = self.tree.rows.len() - 1;
        if (ui.shortcut_pressed(cpui::Shortcut::new(Key::Enter).shift())
            || ui.key_pressed(Key::Enter) && self.tree.filter.hierarchical())
            && !self.busy()
            && let Some(e) = self.tree.entry()
            && let Some(id) = e.id
        {
            self.enter(id, e.path.clone());
            return;
        }
        if ui.key_pressed(Key::Space) {
            self.selected(true);
            return;
        }
        if ui.key_pressed(Key::Down) {
            self.tree.selected = if self.picked { (i + 1).min(last) } else { i };
        } else if ui.key_pressed(Key::Up) {
            self.tree.selected = i.saturating_sub(1);
        } else if ui.key_pressed(Key::Home) {
            self.tree.selected = 0;
        } else if ui.key_pressed(Key::End) {
            self.tree.selected = last;
        } else if ui.key_pressed(Key::PageDown) {
            self.tree.selected = (i + page).min(last);
        } else if ui.key_pressed(Key::PageUp) {
            self.tree.selected = i.saturating_sub(page);
        } else if ui.key_pressed(Key::Left) {
            self.tree.left();
        } else if ui.key_pressed(Key::Right) && self.tree.open(i) {
            self.tree.selected += 1;
        } else if ui.key_pressed(Key::Right) || ui.key_pressed(Key::Enter) {
            self.activate();
            return;
        } else {
            return;
        }
        self.selected(true);
    }

    fn grid(&mut self, ui: &mut Ui<'_>, width: f32) {
        let t = ui.theme();
        let owner = width >= 645.;
        let modified = width >= 865.;
        let advice = width >= 440.;
        let ratio = width >= 930.;
        let parent = self.prefs.percent_basis == dir_lens::settings::PercentBasis::Parent;
        ui.row()
            .w_fill()
            .h(34)
            .px(14)
            .gap(10)
            .bg(t.muted)
            .text_color(t.muted_foreground)
            .text_size(12)
            .children(|ui| {
                ui.text("名称").w_fill();
                ui.text("逻辑占用").w(98);
                if ratio {
                    ui.text(if parent {
                        "占父目录"
                    } else {
                        "占磁盘已用"
                    })
                    .w(94);
                }
                if owner {
                    ui.text("所属软件 / 作用").w(160);
                }
                if modified {
                    ui.text("修改时间").w(122);
                }
                if advice {
                    ui.text("维护建议").w(96);
                }
            });
        if self.tree.rows.is_empty() {
            ui.column().fill().center().gap(12).children(|ui| {
                if self.pending || self.job.is_some() {
                    ui.spinner();
                    ui.text("正在读取索引…");
                } else if self.snap.is_some() {
                    ui.text("此范围没有匹配项").muted();
                } else {
                    ui.icon(Icon::HardDrive).size(42).text_color(t.accent);
                    ui.heading(if self.ready() {
                        "从索引采集目录"
                    } else {
                        "等待 Everything 连接"
                    });
                    if let Some(d) = self.drives.iter().find(|d| d.scope == self.scope) {
                        ui.text(format_args!(
                            "{}　已用 {} / {}",
                            d.scope,
                            amount(d.used_bytes.as_deref(), &self.prefs.unit),
                            amount(d.total_bytes.as_deref(), &self.prefs.unit)
                        ))
                        .muted();
                    }
                    if self.ready() {
                        ui.text("仅使用 Everything 现有索引，不遍历磁盘。").muted();
                        if ui.button("开始采集").primary().clicked() {
                            self.task(Task::Inventory);
                        }
                    } else {
                        ui.text("请启动 Everything 完整版默认实例，并等待索引就绪。")
                            .muted();
                        if let Some(e) = self.provider.as_ref().and_then(|p| p.error.as_ref()) {
                            ui.text(&e.detail);
                        }
                    }
                }
            });
            return;
        }
        let tree = &self.tree;
        let mut click = None;
        let list = ui
            .list(tree.rows.len())
            .row_height(self.browse.height())
            .fill()
            .row_key(|i| tree.rows[i].key())
            .show(|ui, i| {
                let row = &tree.rows[i];
                let open = tree.open(i);
                let bg = if self.picked && i == tree.selected {
                    t.background.mix(t.accent, 0.15)
                } else {
                    if i % 2 == 1 {
                        t.background.mix(t.muted, 0.36)
                    } else {
                        t.background
                    }
                };
                let (toggle, r) = ui
                    .row()
                    .fill()
                    .px(14)
                    .gap(10)
                    .bg(bg)
                    .hover(|s| s.bg(bg.mix(t.accent, 0.07)))
                    .children_with_response(|ui| {
                        let indent = (row.depth * 18).min((width * 0.15) as usize);
                        let Some(e) = row.entry() else {
                            let (label, color) = match &row.item {
                                Item::More(_, s) => (s.as_str(), t.accent),
                                _ => ("没有可显示的子项", t.muted_foreground),
                            };
                            ui.text(label)
                                .text_color(color)
                                .ml(indent + 28)
                                .truncate()
                                .w_fill();
                            return false;
                        };
                        let (toggle, name_area) = ui
                            .row()
                            .w_fill()
                            .pl(indent)
                            .gap(6)
                            .children_with_response(|ui| {
                                let clicked = if tree.expandable(e) {
                                    ui.button(if open { "收起" } else { "展开" })
                                        .small()
                                        .ghost()
                                        .icon(if open {
                                            Icon::ChevronDown
                                        } else {
                                            Icon::ChevronRight
                                        })
                                        .icon_only()
                                        .w(23)
                                        .tab_stop(false)
                                        .clicked()
                                } else {
                                    ui.row().w(23).children(|_| {});
                                    false
                                };
                                ui.icon(if e.id.is_none() {
                                    Icon::FileText
                                } else if open {
                                    Icon::FolderOpen
                                } else {
                                    Icon::Folder
                                })
                                .size(17)
                                .text_color(if e.id.is_some() {
                                    t.accent
                                } else {
                                    t.muted_foreground
                                });
                                ui.text(if self.tree.filter.hierarchical() {
                                    &e.name
                                } else {
                                    &e.path
                                })
                                .truncate()
                                .w_fill()
                                .tooltip(&e.path);
                                clicked
                            });
                        ui.text(format_args!(
                            "{}{}",
                            if e.state == "partial" { "≥ " } else { "" },
                            amount(e.bytes.as_deref(), &self.prefs.unit)
                        ))
                        .tabular_nums(true)
                        .w(98);
                        if ratio {
                            let v = e.bytes.as_deref().and_then(|s| s.parse::<f64>().ok());
                            let total = if parent && e.parent.is_some() {
                                e.parent_bytes.as_deref()
                            } else {
                                self.snap
                                    .as_ref()
                                    .and_then(|s| s.volume_used_bytes.as_deref())
                            }
                            .and_then(|s| s.parse::<f64>().ok());
                            if let Some((p, q)) = v
                                .zip(total)
                                .filter(|(_, q)| *q > 0. && e.state != "partial")
                            {
                                ui.progress((p / q).min(1.)).w(94);
                            } else {
                                ui.text("--").w(94).muted();
                            }
                        }
                        let c = &e.info.classification;
                        if owner {
                            ui.text(
                                e.info
                                    .candidates
                                    .first()
                                    .map_or(c.summary.as_str(), |c| c.name.as_str()),
                            )
                            .text_sm()
                            .muted()
                            .w(160)
                            .truncate()
                            .tooltip(&c.summary);
                        }
                        if modified {
                            ui.text(date(e.modified))
                                .text_sm()
                                .muted()
                                .w(122)
                                .truncate();
                        }
                        if advice {
                            ui.text(label(DELETABILITY, c.deletability))
                                .text_color(
                                    if matches!(c.risk_level, RiskLevel::Critical | RiskLevel::High)
                                    {
                                        t.danger
                                    } else {
                                        t.muted_foreground
                                    },
                                )
                                .text_sm()
                                .w(96);
                        }
                        toggle || (tree.expandable(e) && name_area.clicked())
                    });
                if r.clicked() || toggle {
                    click = Some((
                        i,
                        toggle || r.double_clicked() || matches!(row.item, Item::More(..)),
                    ));
                }
            });
        if let Some((i, activate)) = click
            && !self.pending
            && self.editor.is_none()
        {
            ui.clear_focus();
            self.tree.selected = i;
            if activate {
                self.activate();
            } else {
                self.selected(true);
            }
            ui.request_repaint();
        }
        if std::mem::take(&mut self.reveal) {
            ui.scroll_to_row(&list, self.tree.selected);
        }
    }

    fn details(&mut self, ui: &mut Ui<'_>, width: f32) {
        let t = ui.theme();
        let mut action = None;
        ui.column()
            .w(width)
            .h_fill()
            .bg(t.muted)
            .gap(0)
            .children(|ui| {
                ui.row().w_fill().h(40).px(16).children(|ui| {
                    ui.text("目录与文件详情").font_semibold();
                    if let Some(e) = self.tree.entry().filter(|_| self.picked)
                        && ui
                            .button("复制路径")
                            .small()
                            .ghost()
                            .icon(Icon::Copy)
                            .icon_only()
                            .tooltip("复制完整路径")
                            .clicked()
                    {
                        ui.copy_text(&e.path);
                        self.notice = "已复制完整路径".into();
                    }
                    ui.spacer();
                    if self.pending
                        || self.picked && self.tree.entry().is_some() && self.inspection.is_none()
                    {
                        ui.spinner();
                    }
                });
                if let (true, Some(e), Some(s)) = (self.picked, self.tree.entry(), &self.snap) {
                    let editing = self.editor.is_some();
                    let locked = self.pending || self.job.is_some();
                    ui.key((&e.path, editing), |ui| {
                        ui.scroll().fill().px(16).py(10).gap(10).children(|ui| {
                            action = inspector::show(
                                ui,
                                e,
                                s,
                                self.inspection.as_ref(),
                                &mut self.editor,
                                locked,
                                &self.prefs.unit,
                            );
                        });
                    });
                } else {
                    ui.column().fill().p(18).center().gap(12).children(|ui| {
                        ui.icon(Icon::Info).size(28).text_color(t.muted_foreground);
                        ui.text("选择目录或文件查看用途、风险与维护建议").muted();
                    });
                }
            });
        match action {
            Some(Action::Focus(id, path)) => self.enter(id, path),
            Some(Action::Draft) => self.keep_draft(),
            Some(Action::Send(work)) => self.send(work),
            Some(Action::Retry) => self.inspect_selection(true),
            None => {}
        }
    }

    pub fn draw(&mut self, ui: &mut Ui<'_>) {
        let (w, h) = ui.window_size();
        let t = ui.theme();
        ui.column().fill().gap(0).children(|ui| {
            self.header(ui, w);
            ui.separator();
            if self.tab.list() {
                if w < 960. {
                    ui.row()
                        .w_fill()
                        .px(14)
                        .h(44)
                        .gap(8)
                        .children(|ui| self.search_bar(ui));
                }
                if self.tab == Tab::Tree {
                    self.toolbar(ui, w);
                } else {
                    self.category_bar(ui, w);
                }
                if let Some(j) = &self.job {
                    ui.row().w_fill().h(34).px(16).gap(14).children(|ui| {
                        let name = match j.state {
                            "publishing" => "正在发布快照",
                            "cancelling" => "取消中",
                            _ => match j.kind {
                                "software" => "刷新软件登记",
                                "rollup" => "补算大小",
                                "reclassify" => "重新识别",
                                _ => "正在采集",
                            },
                        };
                        ui.text(name).font_semibold();
                        ui.progress(
                            j.listed_total
                                .filter(|v| *v > 0)
                                .map(|q| (j.downloaded as f64 / q as f64).min(1.)),
                        )
                        .w_fill();
                        ui.text(format_args!(
                            "{} / {}",
                            count(j.downloaded),
                            j.listed_total.map(count).unwrap_or_else(|| "--".into())
                        ));
                    });
                }
                if self.tab == Tab::Dev && self.analysis.projects.is_some() {
                    self.projects_view(ui);
                } else {
                    self.keys(
                        ui,
                        ((h - if w < 960. { 255. } else { 211. }) / self.browse.height())
                            .floor()
                            .max(1.) as usize,
                    );
                    ui.row().fill().gap(0).children(|ui| {
                        let pane = if self.panel {
                            (w * 0.31).clamp(322., 390.)
                        } else {
                            0.
                        };
                        ui.column()
                            .fill()
                            .gap(0)
                            .children(|ui| self.grid(ui, w - pane));
                        if self.panel {
                            self.details(ui, pane);
                        }
                    });
                }
            } else {
                ui.key(self.tab as u8, |ui| match self.tab {
                    Tab::Space => self.space_view(ui, w),
                    Tab::History => self.history_view(ui, w),
                    Tab::Settings => self.admin_view(ui, w),
                    Tab::Residue => self.residue_view(ui),
                    Tab::Software => self.catalog_view(ui, w),
                    Tab::Tree | Tab::Dev | Tab::Junk => unreachable!(),
                });
            }
            ui.separator();
            ui.row()
                .w_fill()
                .h(34)
                .px(16)
                .gap(16)
                .text_size(12)
                .text_color(t.muted_foreground)
                .children(|ui| {
                    if let Some(p) = &self.provider {
                        ui.text(format_args!(
                            "Everything {}  {}",
                            p.version.as_deref().unwrap_or(""),
                            provider(p.state)
                        ))
                        .text_color(if self.ready() {
                            t.foreground
                        } else {
                            t.danger
                        });
                    }
                    if self.pending {
                        ui.spinner();
                        ui.text("正在读取…").w_fill();
                    } else if !self.notice.is_empty() {
                        ui.text(&self.notice)
                            .w_fill()
                            .truncate()
                            .tooltip(&self.notice);
                    } else if let Some(e) =
                        self.tree.entry().filter(|_| self.tab.list() && self.picked)
                    {
                        ui.text(&e.path).w_fill().truncate();
                    } else {
                        ui.spacer();
                    }
                    if let Some(s) = &self.snap
                        && self.tab.list()
                    {
                        let files = self.tree.files;
                        ui.text(format_args!(
                            "已载入 {} 行 · {} 个文件",
                            self.tree.rows.len(),
                            files
                        ));
                        if w > 1080. {
                            ui.text(format_args!(
                                "磁盘已用 {} / {}",
                                amount(s.volume_used_bytes.as_deref(), &self.prefs.unit),
                                amount(s.volume_total_bytes.as_deref(), &self.prefs.unit)
                            ));
                        }
                    }
                });
        });
        self.sidebar(ui);
    }
}
