use crate::{
    Lens, Section, Tab,
    inspector::{self, Action},
    theme::{self, Palette},
    tree::{Item, Load},
    worker::{Task, Work},
    zh::*,
};
use cpui::{Appearance, IconName as Icon, Key, ToastPosition, Tone, Ui};
use dir_lens::db::Sort;

pub const SORTS: &[(Sort, &str)] = &[
    (Sort::Largest, "占用从大到小"),
    (Sort::Smallest, "占用从小到大"),
    (Sort::Name, "名称 A → Z"),
    (Sort::NameDesc, "名称 Z → A"),
    (Sort::Newest, "最近修改"),
    (Sort::Oldest, "最早修改"),
];

// cpui 会释放本帧未渲染的滚动区域。只保留被设置页暂时遮住的工作区位置。
#[derive(Default)]
pub struct WorkspaceScroll {
    areas: Vec<cpui::Response>,
    saved: Vec<(cpui::Response, f32)>,
}

impl WorkspaceScroll {
    pub fn track(&mut self, area: cpui::Response) {
        self.areas.push(area);
    }
}

enum RowMenu {
    Open(Option<i64>),
    Focus(i64, String),
    Update(i64),
    Copy(String),
    Check,
    Note,
}

impl Lens {
    pub fn search_bar(&mut self, ui: &mut Ui<'_>) {
        let blocked = self.busy() || self.snap.is_none();
        let input = ui
            .text_input(&mut self.search)
            .w_fill()
            .icon(Icon::Search)
            .placeholder("搜索名称或路径")
            .max_length(256)
            .disabled(blocked)
            .response();
        if (ui.button("搜索").small().disabled(blocked).clicked() || input.submitted()) && !blocked
        {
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
        let p = Palette::of(&t);
        let locked = self.busy();
        // 定位完成后会自动打开标注编辑器，避免在设置页接管草稿。
        let restoring_draft = self.pending
            && self
                .drafts
                .iter()
                .any(|draft| self.tree.filter.exact.as_ref() == Some(&draft.path));
        ui.row()
            .w_fill()
            .h(54)
            .px(14)
            .gap(8)
            .bg(p.header)
            .children(|ui| {
                // 保持左上角首个图标按钮覆盖 (31., 31.)，兼容既有交互测试。
                if ui
                    .button("浏览侧栏")
                    .icon(Icon::ListTree)
                    .icon_only()
                    .ghost()
                    .tooltip("驱动器、分类与显示选项")
                    .disabled(locked)
                    .clicked()
                {
                    ui.open_dialog("navigation");
                    if self.current() && self.analysis.summary.is_none() {
                        self.send(Work::Classify);
                    }
                }
                ui.row().gap(6).children(|ui| {
                    ui.icon(Icon::HardDrive).size(18).text_color(p.accent_fg);
                    ui.text("目录镜").text_size(15).font_semibold();
                });
                let mut tab = self.tab;
                let items = [
                    (Tab::Tree, "目录树"),
                    (Tab::Junk, "垃圾与缓存"),
                    (Tab::Software, "按软件"),
                    (Tab::Dev, "开发环境"),
                    (Tab::Residue, "疑似残留"),
                    (Tab::Space, "空间分析"),
                    (Tab::History, "历史对比"),
                ];
                ui.row().disabled(locked).ml(4).children(|ui| {
                    if w < 1040. {
                        ui.select(&mut tab, &items).w(128);
                    } else {
                        ui.tabs(&mut tab, &items).line();
                    }
                });
                if !locked && tab != self.tab {
                    ui.clear_focus();
                    self.navigate(tab);
                }
                ui.spacer();
                let options: Vec<_> = self
                    .drives
                    .iter()
                    .map(|d| (d.scope.clone(), format!("{}:  {}", d.letter, d.label)))
                    .collect();
                if !options.is_empty()
                    && ui
                        .select(&mut self.scope, &options)
                        .w(if w > 1180. { 150 } else { 96 })
                        .disabled(locked)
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
                    .disabled(locked)
                    .clicked()
                {
                    self.notice.clear();
                    self.refresh(None);
                }
                if let Some(j) = &self.job {
                    if ui
                        .button("取消任务")
                        .danger()
                        .disabled(matches!(j.state, "cancelling" | "publishing"))
                        .clicked()
                    {
                        let _ = self.tx.send(Work::Cancel(j.id));
                    }
                } else {
                    let enabled = self.ready() && !locked;
                    if ui
                        .button("采集快照")
                        .icon(Icon::Play)
                        .primary()
                        .tooltip("从 Everything 采集当前卷的目录与文件快照")
                        .disabled(!enabled)
                        .clicked()
                    {
                        self.task(Task::Inventory);
                    }
                }
                if ui
                    .button("切换主题")
                    .ghost()
                    .icon(if t.is_dark() { Icon::Sun } else { Icon::Moon })
                    .icon_only()
                    .tooltip("切换明暗主题")
                    .clicked()
                {
                    let to_dark = !t.is_dark();
                    self.prefs.theme = if to_dark {
                        dir_lens::settings::Theme::Dark
                    } else {
                        dir_lens::settings::Theme::Light
                    };
                    ui.set_appearance(if to_dark {
                        Appearance::Dark
                    } else {
                        Appearance::Light
                    });
                }
                if self.tab.list() {
                    let btn = ui
                        .button("详情")
                        .icon(Icon::PanelRight)
                        .icon_only()
                        .tooltip("显示或隐藏详情")
                        .disabled(self.editor.is_some());
                    let clicked = if self.panel {
                        btn.clicked()
                    } else {
                        btn.ghost().clicked()
                    };
                    if clicked {
                        self.panel = !self.panel;
                        self.selected(self.picked);
                    }
                }
                if self.updates.available() && ui.button("有新版本").small().clicked() {
                    ui.open_dialog("dirlens_update");
                }
                if ui
                    .button("全局设置")
                    .icon(Icon::Gear)
                    .icon_only()
                    .ghost()
                    .tooltip("全局设置")
                    .disabled(
                        self.editor.is_some() || self.admin.confirm.is_some() || restoring_draft,
                    )
                    .clicked()
                {
                    ui.clear_focus();
                    self.open_settings(Section::General);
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
        let p = Palette::of(&t);
        let owner = width >= 645.;
        let modified = width >= 865.;
        let advice = width >= 440.;
        let ratio_col = width >= 930.;
        let parent_basis = self.prefs.percent_basis == dir_lens::settings::PercentBasis::Parent;
        let is_current = self.current();
        let can_update = is_current && self.ready() && !self.busy();
        let now = now_ms();
        ui.column().fill().bg(p.grid_bg).gap(0).children(|ui| {
            let name_width = ui.row()
                .w_fill()
                .h(34)
                .px(16)
                .gap(10)
                .bg(p.toolbar)
                .text_color(t.muted_foreground)
                .text_size(12)
                .font_medium()
                .children(|ui| {
                    let name_width = ui.row().w_fill().children(|ui| {
                        ui.text("名称");
                        ui.available_width()
                    });
                    ui.row().w(98).justify_end().children(|ui| {
                        ui.text("逻辑占用");
                    });
                    if ratio_col {
                        ui.row().w(118).justify_end().children(|ui| {
                            ui.text(if parent_basis {
                                "占父目录"
                            } else {
                                "占磁盘已用"
                            });
                        });
                    }
                    if owner {
                        ui.text("所属软件 / 作用").w(156);
                    }
                    if modified {
                        ui.text("修改时间").w(158);
                    }
                    if advice {
                        ui.text("维护建议").w(104);
                    }
                    name_width
                });
            ui.separator();
            if self.tree.rows.is_empty() {
                if self.pending || self.job.is_some() {
                    ui.column().fill().center().gap(12).children(|ui| {
                        ui.spinner().size(24);
                        ui.text("正在加载本地快照…").muted();
                    });
                } else if self.snap.is_some() {
                    ui.empty("此范围没有匹配项")
                        .icon(Icon::Search)
                        .description("尝试清空搜索关键词或切换分类筛选。");
                } else {
                    let subtitle = match self.provider.as_ref().map(|p| p.state) {
                        Some("ready" | "fixture") => "仅使用 Everything 现有索引，不遍历磁盘。",
                        Some("unsupported") => "版本过低，请退出当前实例并使用新版 Everything 完整版。",
                        Some("loading") => "Everything 正在准备文件索引。",
                        Some("disconnected") => "启动 Everything 完整版的默认实例，即可从已有索引采集快照。",
                        _ => "请检查 Everything 连接和 SDK 状态。",
                    };
                    ui.empty(if self.ready() {
                        "从索引采集目录"
                    } else {
                        "等待 Everything 连接"
                    })
                    .icon(Icon::HardDrive)
                    .description(subtitle)
                    .children(|ui| {
                        if self.ready()
                            && let Some(d) = self.drives.iter().find(|d| d.scope == self.scope)
                        {
                            ui.text(format_args!(
                                "{} · 已用 {} / {}",
                                d.scope,
                                amount(d.used_bytes.as_deref(), &self.prefs.unit),
                                amount(d.total_bytes.as_deref(), &self.prefs.unit)
                            ))
                            .text_sm()
                            .tabular_nums(true)
                            .muted();
                        }
                        if self.ready() {
                            if ui.button("开始采集").icon(Icon::Play).primary().clicked() {
                                self.task(Task::Inventory);
                            }
                        } else {
                            if let Some(s) = &self.provider
                                && s.state != "disconnected"
                                && let Some(e) = &s.error
                            {
                                ui.alert(&e.detail).danger();
                            }
                            self.client_actions(ui);
                        }
                    });
                }
                return;
            }
            let tree = &self.tree;
            let step = theme::tree_step(name_width, tree.rows.iter().map(|r| r.depth));
            let row_h = self.browse.height();
            let mut click = None;
            let mut menu_action: Option<(usize, RowMenu)> = None;
            let mut hover_path: Option<String> = None;
            let list = ui
                .list(tree.rows.len())
                .row_height(row_h)
                .fill()
                .scroll_smooth()
                .row_key(|i| tree.rows[i].key())
                .show(|ui, i| {
                    let row = &tree.rows[i];
                    let open = tree.open(i);
                    let expandable = row.entry().is_some_and(|e| tree.expandable(e));
                    let can_toggle = expandable && !self.pending && self.editor.is_none();
                    let selected = self.picked && i == tree.selected;
                    let base_bg = if selected {
                        p.selected_bg
                    } else if i % 2 == 1 {
                        p.grid_alt
                    } else {
                        p.grid_bg
                    };
                    let mut inner_click = false;
                    let mut name_resp: Option<cpui::Response> = None;
                    let mut row_resp = None;
                    ui.row().fill().px(8).py(1).children(|ui| {
                        let ((toggle, name_hit), r) = ui
                            .row()
                            .fill()
                            .px(8)
                            .gap(10)
                            .rounded(7)
                            .bg(base_bg)
                            .when(selected, |s| s.border(1, p.selected_border))
                            .hover(|s| {
                                s.bg(if selected {
                                    base_bg
                                } else {
                                    base_bg.mix(t.accent, 0.06)
                                })
                            })
                            .children_with_response(|ui| {
                                let Some(e) = row.entry() else {
                                    let (label, color) = match &row.item {
                                        Item::More(_, s) => (s.as_str(), p.accent_fg),
                                        _ => ("没有可显示的子项", t.muted_foreground),
                                    };
                                    theme::tree_guides(ui, row.depth, step, &p);
                                    ui.text(label)
                                        .text_color(color)
                                        .font_medium()
                                        .ml(28)
                                        .truncate()
                                        .w_fill();
                                    return (false, None);
                                };
                                let ((toggle, name_hit), _) = ui
                                    .row()
                                    .w_fill()
                                    .gap(6)
                                    .children_with_response(|ui| {
                                        theme::tree_guides(ui, row.depth, step, &p);
                                        let clicked = if expandable {
                                            let loading =
                                                e.id.is_some_and(|id| self.expanding.contains(&id));
                                            let (_, tr) = ui
                                                .row()
                                                .size(22, 22)
                                                .center()
                                                .rounded(5)
                                                .hover(|s| s.bg(p.hover_bg))
                                                .children_with_response(|ui| {
                                                    theme::animated_chevron(
                                                        ui,
                                                        ("row", row.key()),
                                                        open || loading,
                                                        t.muted_foreground,
                                                    );
                                                });
                                            if can_toggle && tr.hovered() {
                                                ui.set_cursor(cpui::CursorIcon::Pointer);
                                            }
                                            tr.clicked()
                                        } else {
                                            ui.row().w(22).children(|_| {});
                                            false
                                        };
                                        ui.icon(if e.id.is_none() {
                                            Icon::FileText
                                        } else if open {
                                            Icon::FolderOpen
                                        } else {
                                            Icon::Folder
                                        })
                                        .size(16)
                                        .text_color(if e.id.is_some() {
                                            p.accent_fg
                                        } else {
                                            t.muted_foreground
                                        });
                                        let name_hit = ui.stack().w_fill().h_fill().children(|ui| {
                                            ui.row().fill().children(|ui| {
                                                ui.text(if self.tree.filter.hierarchical() {
                                                    &e.name
                                                } else {
                                                    &e.path
                                                })
                                                .truncate()
                                                .w_fill()
                                                .when(selected, |s| s.font_medium());
                                            });
                                            ui.canvas(cpui::Sizing::FILL, cpui::Sizing::FILL)
                                                .track_pointer()
                                                .paint(|_| {})
                                        });
                                        if name_hit.hovered() {
                                            if can_toggle {
                                                ui.set_cursor(cpui::CursorIcon::Pointer);
                                            }
                                            hover_path = Some(e.path.clone());
                                        }
                                        (clicked, Some(name_hit))
                                    });
                                ui.row().w(98).justify_end().children(|ui| {
                                    ui.text(format_args!(
                                        "{}{}",
                                        if e.state == "partial" { "≥ " } else { "" },
                                        amount(e.bytes.as_deref(), &self.prefs.unit)
                                    ))
                                    .tabular_nums(true)
                                    .when(e.bytes.is_none(), |s| s.muted());
                                });
                                if ratio_col {
                                    let v =
                                        e.bytes.as_deref().and_then(|s| s.parse::<f64>().ok());
                                    let total = if parent_basis && e.parent.is_some() {
                                        e.parent_bytes.as_deref()
                                    } else {
                                        self.snap
                                            .as_ref()
                                            .and_then(|s| s.volume_used_bytes.as_deref())
                                    }
                                    .and_then(|s| s.parse::<f64>().ok());
                                    if let Some((part, q)) = v
                                        .zip(total)
                                        .filter(|(_, q)| *q > 0. && e.state != "partial")
                                    {
                                        let ratio = (part / q).clamp(0., 1.);
                                        ui.row().w(118).gap(6).children(|ui| {
                                            theme::meter_bar(
                                                ui,
                                                ("grid", row.key()),
                                                ratio,
                                                64.into(),
                                                5.,
                                                theme::MeterKind::Usage,
                                            );
                                            ui.row().w(48).justify_end().children(|ui| {
                                                ui.text(theme::short_pct(ratio))
                                                    .text_sm()
                                                    .tabular_nums(true)
                                                    .muted();
                                            });
                                        });
                                    } else {
                                        ui.row().w(118).justify_end().children(|ui| {
                                            ui.text("--").text_sm().muted();
                                        });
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
                                    .w(156)
                                    .truncate()
                                    .tooltip(&c.summary);
                                }
                                if modified {
                                    if let Some(badge) = stale_badge(e.modified, now)
                                        && let Some(age) = stale_half_year(e.modified, now)
                                    {
                                        let tip = format!("{} · {}", date(e.modified), age);
                                        ui.row().w(158).gap(6).children(|ui| {
                                            ui.text(short_date(e.modified))
                                                .text_sm()
                                                .tabular_nums(true)
                                                .text_color(p.suspect.1)
                                                .tooltip(tip);
                                            theme::pill(ui, badge, p.suspect);
                                        });
                                    } else {
                                        ui.text(date(e.modified))
                                            .text_sm()
                                            .tabular_nums(true)
                                            .muted()
                                            .w(158)
                                            .truncate();
                                    }
                                }
                                if advice {
                                    ui.row().w(104).children(|ui| {
                                        theme::pill(
                                            ui,
                                            label(DELETABILITY, c.deletability),
                                            p.deletability(c.deletability),
                                        );
                                    });
                                }
                                (toggle, name_hit)
                            });
                        inner_click = toggle;
                        name_resp = name_hit;
                        row_resp = Some(r);
                    });
                    if let Some(r) = row_resp {
                        let name_clicked = name_resp.as_ref().is_some_and(|n| n.clicked());
                        let name_double = name_resp.as_ref().is_some_and(|n| n.double_clicked());
                        let activate_click = inner_click
                            || (can_toggle && name_clicked)
                            || r.double_clicked()
                            || name_double
                            || matches!(row.item, Item::More(..));
                        if r.clicked() || name_clicked || activate_click {
                            click = Some((i, activate_click));
                        }
                        if let Some(e) = row.entry() {
                            let is_dir = e.id.is_some();
                            let open_id = e.id.or(e.parent);
                            let e_path = e.path.clone();
                            let e_id = e.id;
                            let show_menu = |ui: &mut Ui<'_>, target: &cpui::Response, menu_action: &mut Option<(usize, RowMenu)>| {
                                ui.context_menu(target).children(|ui| {
                                    if ui
                                        .menu_item(if is_dir { "打开目录" } else { "打开所在目录" })
                                        .icon(Icon::ExternalLink)
                                        .disabled(!is_current)
                                        .clicked()
                                    {
                                        *menu_action = Some((i, RowMenu::Open(open_id)));
                                    }
                                    if let Some(id) = e_id
                                        && ui
                                            .menu_item("聚焦此目录")
                                            .icon(Icon::FolderOpen)
                                            .clicked()
                                    {
                                        *menu_action = Some((i, RowMenu::Focus(id, e_path.clone())));
                                    }
                                    if ui
                                        .menu_item("复制完整路径")
                                        .icon(Icon::Copy)
                                        .clicked()
                                    {
                                        *menu_action = Some((i, RowMenu::Copy(e_path.clone())));
                                    }
                                    ui.menu_separator();
                                    if let Some(id) = e_id {
                                        if ui.menu_item("更新此目录及子项")
                                            .icon(Icon::Refresh)
                                            .disabled(!can_update)
                                            .clicked()
                                        {
                                            *menu_action = Some((i, RowMenu::Update(id)));
                                        }
                                        ui.menu_separator();
                                    }
                                    if ui
                                        .menu_item("检查关联进程与维护命令")
                                        .icon(Icon::Refresh)
                                        .disabled(!is_current)
                                        .clicked()
                                    {
                                        *menu_action = Some((i, RowMenu::Check));
                                    }
                                    if is_dir
                                        && ui
                                            .menu_item("编辑本地标注")
                                            .icon(Icon::Edit)
                                            .disabled(!is_current)
                                            .clicked()
                                    {
                                        *menu_action = Some((i, RowMenu::Note));
                                    }
                                });
                            };
                            show_menu(ui, &r, &mut menu_action);
                            if let Some(n) = &name_resp {
                                show_menu(ui, n, &mut menu_action);
                            }
                        }
                    }
                });
            if !self.busy()
                && let Some(path) = hover_path
            {
                theme::cursor_tooltip(ui, &path);
            }
            if let Some((i, action)) = menu_action
                && !self.pending
                && self.editor.is_none()
            {
                self.tree.selected = i;
                self.selected(true);
                match action {
                    RowMenu::Open(id) => self.send(Work::Open(id)),
                    RowMenu::Focus(id, path) => self.enter(id, path),
                    RowMenu::Update(id) => self.task(Task::DirectoryUpdate(id)),
                    RowMenu::Copy(path) => {
                        ui.copy_text(&path);
                        self.notify("已复制完整路径", Tone::Success);
                    }
                    RowMenu::Check => {
                        self.panel = true;
                        self.inspect_selection(true);
                    }
                    RowMenu::Note => {
                        self.panel = true;
                        self.inspect_selection(false);
                    }
                }
                ui.request_repaint();
            } else if let Some((i, activate)) = click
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
            self.scroll.track(list);
            if std::mem::take(&mut self.reveal) {
                ui.scroll_to_row(&list, self.tree.selected);
            }
        });
    }

    fn details(&mut self, ui: &mut Ui<'_>, width: f32) {
        let t = ui.theme();
        let p = Palette::of(&t);
        let mut action = None;
        let mut copied_path = false;
        ui.column()
            .w(width)
            .h_fill()
            .bg(p.canvas)
            .gap(0)
            .children(|ui| {
                ui.row()
                    .w_fill()
                    .h(40)
                    .px(16)
                    .gap(6)
                    .bg(p.header)
                    .children(|ui| {
                        ui.text("目录详情").font_semibold();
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
                            copied_path = true;
                        }
                        ui.spacer();
                        if self.pending
                            || self.picked
                                && self.tree.entry().is_some()
                                && self.inspection.is_none()
                        {
                            ui.spinner();
                        }
                    });
                ui.separator();
                if let (true, Some(e), Some(s)) = (self.picked, self.tree.entry(), &self.snap) {
                    let editing = self.editor.is_some();
                    let locked = self.pending || self.job.is_some();
                    ui.key((&e.path, editing), |ui| {
                        let (_, area) = ui
                            .scroll()
                            .fill()
                            .px(14)
                            .py(12)
                            .gap(12)
                            .children_with_response(|ui| {
                                if !editing {
                                    let updated = self.history.updated_at(s.id, &e.path);
                                    let label = if updated.is_some() {
                                        "局部更新"
                                    } else {
                                        "整盘采集"
                                    };
                                    let time = date(Some(updated.unwrap_or(s.started as i64)));
                                    ui.text(format!("{label}  {time}")).text_sm().muted();
                                }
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
                        self.scroll.track(area);
                    });
                } else {
                    ui.empty("未选择项目")
                        .icon(Icon::Info)
                        .description("选择目录查看用途、风险与维护建议");
                }
            });
        if copied_path {
            self.notify("已复制完整路径", Tone::Success);
        }
        match action {
            Some(Action::Focus(id, path)) => self.enter(id, path),
            Some(Action::Draft) => self.keep_draft(),
            Some(Action::Send(work)) => self.send(work),
            Some(Action::Retry) => self.inspect_selection(true),
            Some(Action::Copied(msg)) => self.toast(msg, Tone::Success),
            None => {}
        }
    }

    fn workspace(&mut self, ui: &mut Ui<'_>, w: f32, h: f32) {
        let p = Palette::of(&ui.theme());
        let enter = theme::enter_progress(ui, self.tab_at, 0.14);
        self.header(ui, w);
        ui.separator();
        ui.column()
            .fill()
            .gap(0)
            .opacity(0.84 + 0.16 * enter)
            .translate(0.0, (1.0 - enter) * 4.0)
            .children(|ui| {
                if self.tab.list() {
                    if self.tab == Tab::Tree {
                        self.toolbar(ui, w);
                    } else {
                        self.category_bar(ui, w);
                    }
                    if let Some(j) = &self.job {
                        ui.row()
                            .w_fill()
                            .h(36)
                            .px(16)
                            .gap(14)
                            .bg(p.header)
                            .children(|ui| {
                                let name = match j.state {
                                    "publishing" => "正在发布快照",
                                    "cancelling" => "取消中",
                                    _ => match j.kind {
                                        "software" => "刷新软件登记",
                                        "rollup" => "补算大小",
                                        "reclassify" => "重新识别",
                                        "directory_update" => "更新目录及子项",
                                        _ => "正在采集",
                                    },
                                };
                                ui.spinner();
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
                                ))
                                .tabular_nums(true)
                                .text_sm()
                                .muted();
                            });
                        ui.separator();
                    }
                    if self.tab == Tab::Dev && self.analysis.projects.is_some() {
                        self.projects_view(ui);
                    } else {
                        let two_row_bar = (self.tab == Tab::Tree && w < 1140.)
                            || (self.tab != Tab::Tree && w < 1080.);
                        let header_h = if two_row_bar { 240. } else { 198. };
                        self.keys(
                            ui,
                            ((h - header_h) / self.browse.height()).floor().max(1.) as usize,
                        );
                        let open = ui.spring_with(
                            "inspector_panel",
                            if self.panel { 1.0 } else { 0.0 },
                            theme::spring_panel(),
                        );
                        if self.panel && open > 0.99 {
                            let pw = self.panel_width;
                            let mut panel_w = pw;
                            ui.resizable(&mut panel_w)
                                .size_second()
                                .min(300)
                                .max(520)
                                .min_rest(380)
                                .first(|ui| self.grid(ui, (w - pw).max(320.)))
                                .second(|ui| self.details(ui, pw));
                            self.panel_width = panel_w;
                        } else if !self.panel && open <= 0.01 {
                            self.grid(ui, w);
                        } else {
                            let pane = (self.panel_width * open).max(1.);
                            ui.row().fill().gap(0).children(|ui| {
                                ui.column()
                                    .fill()
                                    .gap(0)
                                    .children(|ui| self.grid(ui, (w - pane).max(320.)));
                                ui.vertical_separator();
                                ui.column()
                                    .w(pane)
                                    .h_fill()
                                    .overflow_hidden()
                                    .opacity(open.clamp(0., 1.))
                                    .children(|ui| self.details(ui, self.panel_width));
                            });
                        }
                    }
                } else {
                    ui.key(self.tab as u8, |ui| match self.tab {
                        Tab::Space => self.space_view(ui, w),
                        Tab::History => self.history_view(ui, w),
                        Tab::Residue => self.residue_view(ui),
                        Tab::Software => self.catalog_view(ui, w),
                        Tab::Tree | Tab::Dev | Tab::Junk => unreachable!(),
                    });
                }
            });
    }

    pub fn draw(&mut self, ui: &mut Ui<'_>) {
        let (w, h) = ui.window_size();
        let t = ui.theme();
        let p = Palette::of(&t);
        ui.column().fill().gap(0).bg(p.canvas).children(|ui| {
            if let Some(section) = self.admin.section {
                for area in self.scroll.areas.drain(..) {
                    self.scroll.saved.push((area, ui.scroll_offset(&area)));
                }
                ui.key("settings", |ui| self.admin_view(ui, w, section));
            } else {
                self.scroll.areas.clear();
                self.workspace(ui, w, h);
                for (area, offset) in self.scroll.saved.drain(..) {
                    ui.set_scroll_offset(&area, offset);
                }
            }
            ui.separator();
            ui.row()
                .w_fill()
                .h(34)
                .px(16)
                .gap(14)
                .bg(p.header)
                .text_size(12)
                .text_color(t.muted_foreground)
                .children(|ui| {
                    if let Some(pr) = &self.provider {
                        let ready = self.ready();
                        ui.row().gap(6).children(|ui| {
                            theme::swatch(ui, if ready { t.success } else { t.danger }, 7.);
                            ui.text(format_args!(
                                "Everything {}  {}",
                                pr.version.as_deref().unwrap_or(""),
                                provider(pr.state)
                            ))
                            .text_color(if ready {
                                t.foreground
                            } else {
                                t.danger
                            });
                        });
                    }
                    if self.pending {
                        ui.spinner();
                        ui.text("正在加载…").w_fill();
                    } else if !self.notice.is_empty() {
                        ui.text(&self.notice)
                            .w_fill()
                            .truncate()
                            .tooltip(&self.notice);
                    } else if let Some(e) = self
                        .tree
                        .entry()
                        .filter(|_| self.admin.section.is_none() && self.tab.list() && self.picked)
                    {
                        ui.text(&e.path).w_fill().truncate();
                    } else {
                        ui.spacer();
                    }
                    if let Some(s) = &self.snap
                        && self.admin.section.is_none()
                        && self.tab.list()
                    {
                        let (mut dirs, mut files) = (0usize, 0usize);
                        for r in &self.tree.rows {
                            if let Some(e) = r.entry() {
                                if e.id.is_some() {
                                    dirs += 1;
                                } else {
                                    files += 1;
                                }
                            }
                        }
                        if files > 0 {
                            ui.text(format_args!("已载入 {dirs} 个目录 · {files} 个文件"))
                                .tabular_nums(true);
                        } else {
                            ui.text(format_args!("已载入 {dirs} 个目录"))
                                .tabular_nums(true);
                        }
                        let updates = self.history.list.update_count(s.id);
                        if w > 1080. || updates == 0 {
                            ui.text(format!("采集于 {}", date(Some(s.started as i64))))
                                .tabular_nums(true);
                        }
                        if w > 1080. && (updates == 0 || w > 1300.) {
                            ui.text(format_args!(
                                "磁盘已用 {} / {}",
                                amount(s.volume_used_bytes.as_deref(), &self.prefs.unit),
                                amount(s.volume_total_bytes.as_deref(), &self.prefs.unit)
                            ))
                            .tabular_nums(true)
                            .tooltip("整盘采集时的已用空间与容量");
                        }
                        if updates > 0
                            && ui
                                .button(format!("局部更新 {updates} 次"))
                                .icon(Icon::Refresh)
                                .small()
                                .ghost()
                                .disabled(self.busy())
                                .tooltip("查看更新目录、时间和大小变化")
                                .clicked()
                        {
                            self.history.list.expanded_updates = Some(s.id);
                            self.history.manage = true;
                            self.navigate(Tab::History);
                        }
                    }
                });
        });
        if self.admin.section.is_none() {
            self.sidebar(ui);
        }
        self.confirm_dialog(ui);
        self.install_dialog(ui);
        self.update_dialog(ui);
        ui.set_toast_position(ToastPosition::BottomRight);
        ui.set_toast_insets(cpui::Edges {
            bottom: 42.0,
            ..Default::default()
        });
        for (msg, tone) in self.toasts.drain(..) {
            ui.toast(msg).tone(tone);
        }
    }
}
