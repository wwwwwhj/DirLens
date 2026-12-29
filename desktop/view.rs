use crate::{
    Lens, Section, Tab,
    inspector::{self, Action},
    theme::{self, Palette},
    tree::{Item, Load},
    worker::{Task, Work},
    zh::*,
};
use cpui::{Appearance, IconName as Icon, Key, ToastPosition, Tone, Ui};
use dir_lens::{db::Sort, model::Level};

pub const NAV_WIDTH: f32 = 168.;
const NAV_MIN: f32 = 760. + NAV_WIDTH;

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
            self.tree.filter.query = self.search.trim().to_owned();
            self.load(Load::Root);
        }
    }

    fn navigation(&mut self, ui: &mut Ui<'_>, compact: bool, drawer: bool) {
        let t = ui.theme();
        let p = Palette::of(&t);
        let locked = self.busy();
        // 定位完成后会自动打开标注编辑器，避免在设置页接管草稿。
        let restoring_draft = self.pending
            && self
                .drafts
                .iter()
                .any(|draft| self.tree.filter.exact.as_ref() == Some(&draft.path));
        ui.column().fill().px(if compact { 12 } else { 8 }).pb(12).gap(4).bg(p.header).children(|ui| {
            // 保持左上角首个图标按钮覆盖 (31., 31.)，兼容既有交互测试。
            if !drawer {
                ui.row().w_fill().h(56).gap(8).children(|ui| {
                    let (icon, hint) = if compact {
                        (Icon::CollapseRight, "展开导航")
                    } else {
                        (Icon::CollapseLeft, "收起导航")
                    };
                    if ui.button(hint).icon(icon).icon_only().ghost().tooltip(hint).clicked() {
                        self.nav_collapsed = !compact;
                    }
                    if !compact {
                        ui.icon(Icon::HardDrive).size(18).text_color(p.accent_fg);
                        ui.text("目录镜").text_size(15).font_semibold();
                    }
                });
            }
            let mut active = t;
            active.row_height = 36.;
            active.muted = p.header.mix(p.accent_fg, 0.12);
            active.secondary = p.selected_bg;
            active.secondary_foreground = p.accent_fg;
            let item = |ui: &mut Ui<'_>, label: &str, icon: Icon, selected: bool, disabled: bool| {
                let mut style = active;
                if selected {
                    style.foreground = p.accent_fg;
                }
                ui.with_theme(style, |ui| {
                    if compact {
                        let btn = ui.button(label).icon(icon).icon_only().tooltip(label).disabled(disabled);
                        let btn = if selected { btn } else { btn.ghost() };
                        btn.clicked()
                    } else {
                        let mut current = selected;
                        let response = ui.sidebar_item(&mut current, true, label)
                            .icon(icon).disabled(disabled).response();
                        response.changed() || response.clicked()
                    }
                })
            };
            for (tab, label, icon) in [
                (Tab::Tree, "目录树", Icon::ListTree),
                (Tab::Space, "空间分析", Icon::Diagram),
                (Tab::Software, "软件占用", Icon::Modules),
                (Tab::History, "历史对比", Icon::Clock),
                (Tab::Cleanup, "垃圾清理", Icon::Trash),
                (Tab::Diagnostics, "系统检测", Icon::Monitor),
            ] {
                if matches!(tab, Tab::Tree | Tab::Cleanup) {
                    let gap = if tab == Tab::Cleanup { 12 } else { 0 };
                    ui.row().w_fill().h(28 + gap).pt(gap).px(8).children(|ui| {
                        if compact {
                            ui.separator();
                        } else {
                            ui.text(if tab == Tab::Tree { "磁盘分析" } else { "本机工具" })
                                .text_sm().muted();
                        }
                    });
                }
                let selected = self.tab == tab;
                if item(ui, label, icon, selected, locked) && !locked {
                    ui.clear_focus();
                    if drawer {
                        ui.close_dialog("functions");
                    }
                    if !selected {
                        self.navigate(tab);
                    }
                }
            }
            ui.spacer();
            ui.separator();
            let blocked = self.editor.is_some() || self.admin.confirm.is_some() || restoring_draft;
            if item(ui, "全局设置", Icon::Gear, false, blocked) {
                ui.clear_focus();
                if drawer {
                    ui.close_dialog("functions");
                }
                self.open_settings(Section::General);
            }
            let icon = if t.is_dark() { Icon::Sun } else { Icon::Moon };
            if item(ui, "切换主题", icon, false, false) {
                let to_dark = !t.is_dark();
                self.prefs.theme = if to_dark {
                    dir_lens::settings::Theme::Dark
                } else {
                    dir_lens::settings::Theme::Light
                };
                ui.set_appearance(if to_dark { Appearance::Dark } else { Appearance::Light });
            }
        });
    }

    fn header(&mut self, ui: &mut Ui<'_>, w: f32) {
        let p = Palette::of(&ui.theme());
        let locked = self.busy();
        let height = match self.tab {
            Tab::Cleanup | Tab::Diagnostics => 56.,
            _ => crate::browse::DRIVE_HEADER,
        };
        ui.row().w_fill().h(height).px(16).gap(8).bg(p.header).children(|ui| {
            if ui.window_size().0 < NAV_MIN
                && ui.button("功能导航").icon(Icon::Menu).icon_only().ghost()
                    .tooltip("功能导航").clicked()
            {
                ui.open_dialog("functions");
            }
            if self.tab == Tab::Diagnostics {
                ui.heading("系统检测");
                ui.spacer();
                if ui.button("重新检测").icon(Icon::Refresh).primary().disabled(locked).clicked() {
                    self.navigate(Tab::Diagnostics);
                }
            } else if self.tab == Tab::Cleanup {
                ui.heading("垃圾清理");
                if let Some(scan) = &mut self.analysis.cleanup {
                    scan.volume_picker(ui, w >= 960.);
                } else {
                    ui.text("全部已有快照").muted();
                }
                ui.spacer();
                if self.job.is_none() && (self.analysis.cleanup.is_some() || self.analysis.cleanup_error.is_some()) {
                    if ui.button("重新扫描").icon(Icon::Refresh).primary().disabled(locked)
                        .tooltip("复核所有已挂载盘的当前完整快照，跳过没有快照的盘").clicked()
                    {
                        self.notice.clear();
                        self.send(Work::Cleanup);
                    }
                    let drive = &self.cleanup_scope()[..1];
                    if ui.button(format!("更新 {drive} 盘快照"))
                        .disabled(!self.ready() || locked)
                        .tooltip("通过 Everything 更新按钮所示盘的快照，只读核对应用设置、下载路径和系统状态，完成后复核所有快照").clicked()
                    {
                        self.task(Task::Inventory);
                    }
                }
            } else {
                if self.cleanup_return.is_some()
                    && ui.button("返回垃圾清理").icon(Icon::ArrowLeft).ghost()
                        .disabled(locked).clicked()
                {
                    self.navigate(Tab::Cleanup);
                    return;
                }

                if ui.button("驱动器与显示选项").icon(Icon::Settings).icon_only().ghost()
                    .tooltip("驱动器与显示选项 · 刷新列表、按用途筛选").disabled(locked).clicked()
                {
                    ui.open_dialog("navigation");
                    if self.current() && self.analysis.purposes.is_none() {
                        self.send(Work::Purposes);
                    }
                }
                self.drive_strip(ui);
                let missing = !self.drives.iter().any(|d| d.scope == self.scope);
                if (self.tab == Tab::History || self.snap.is_some())
                    && self.job.is_none() && ui.button("采集快照").icon(Icon::Play).primary()
                    .tooltip("从 Everything 采集当前卷的目录与文件快照")
                    .disabled(missing || !self.ready() || locked).clicked()
                {
                    self.task(Task::Inventory);
                }
            }
            if let Some(j) = &self.job && ui.button("取消任务").danger()
                .disabled(matches!(j.state, "cancelling" | "publishing")).clicked()
            {
                let _ = self.tx.send(Work::Cancel(j.id));
            }
            if self.tab == Tab::Tree && self.snap.is_some() {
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

    pub(super) fn first_snapshot(&mut self, ui: &mut Ui<'_>) {
        if self.pending {
            ui.column().fill().center().gap(12).children(|ui| {
                ui.spinner().size(24);
                ui.text("正在加载…").muted();
            });
            return;
        }
        let cleanup = self.tab == Tab::Cleanup;
        if !cleanup && self.ready() && !self.drives.iter().any(|d| d.scope == self.scope) {
            ui.empty(format!("未检测到 {}", self.scope))
                .icon(Icon::HardDrive)
                .description("请切换驱动器，或在「驱动器与显示选项」中刷新列表");
            return;
        }
        let subtitle = match self.provider.as_ref().map(|p| p.state) {
            Some("ready" | "fixture") if cleanup => "采集时只读核对应用设置、下载路径和系统状态，扫描不会删除文件",
            Some("ready" | "fixture") => "使用 Everything 的现有索引，无需遍历磁盘",
            Some("unsupported") => "请退出当前实例，启动新版 Everything 完整版",
            Some("loading") => "Everything 正在准备文件索引",
            Some("disconnected") if cleanup => "连接后可手动采集所选盘的快照",
            Some("disconnected") => "启动 Everything 完整版的默认实例，即可采集目录和文件快照",
            _ => "请在「全局设置 → 连接与诊断」中检查 Everything 和 SDK",
        };
        ui.empty(if !self.ready() {
            "连接 Everything"
        } else if cleanup {
            "已挂载的驱动器还没有完整快照"
        } else {
            "采集首份快照"
        })
        .icon(Icon::HardDrive)
        .description(subtitle)
        .children(|ui| {
            if self.ready() {
                if !cleanup && let Some(d) = self.drives.iter().find(|d| d.scope == self.scope) {
                    ui.text(format_args!(
                        "{} · 已用 {} / {}",
                        d.scope,
                        amount(d.used_bytes.as_deref(), &self.prefs.unit),
                        amount(d.total_bytes.as_deref(), &self.prefs.unit)
                    )).text_sm().tabular_nums(true).muted();
                }
                let label = if cleanup { format!("采集 {} 盘快照", &self.scope[..1]) } else { "采集快照".into() };
                if ui.button(label).icon(Icon::Play).primary().disabled(self.busy()).clicked() {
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
                        ui.text("关联软件 / 类型").w(156)
                            .tooltip("优先显示软件候选，没有候选时显示目录用途或文件类型");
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
                } else {
                    ui.empty("此范围没有匹配项")
                        .icon(Icon::Search)
                        .description("尝试清空搜索关键词或切换分类筛选。");
                }
                return;
            }
            let tree = &self.tree;
            let step = theme::tree_step(name_width, tree.stats().deepest);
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
                                        // 图标和名称共用命中区，点击任意一处都能展开目录。
                                        let name_hit = ui.stack().w_fill().h_fill().children(|ui| {
                                            ui.row().fill().gap(6).children(|ui| {
                                                crate::icons::entry(ui, e.id.is_some());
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
                                    // 多个候选没有确定归属，单独展示首个软件容易误导。
                                    if let [app] = e.info.candidates.as_slice()
                                        && e.info.owner_level != Level::Conflicting
                                    {
                                        ui.text(&app.name).text_sm().muted().w(156).truncate()
                                            .tooltip(format!("{} · {}\n{}", app.name, label(LEVEL, app.level), c.summary));
                                    } else {
                                        let kind = if !e.info.candidates.is_empty() {
                                            "归属待核对"
                                        } else if e.id.is_some() {
                                            label(PURPOSE, e.info.purpose)
                                        } else {
                                            FILE_KINDS[file_kind(&e.name)].0
                                        };
                                        ui.text(kind).text_sm().muted().w(156).tooltip(&c.summary);
                                    }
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
        self.header(ui, w);
        let enter = theme::enter_progress(ui, self.tab_at, 0.14);
        ui.separator();
        ui.column()
            .fill()
            .gap(0)
            .opacity(0.84 + 0.16 * enter)
            .translate(0.0, (1.0 - enter) * 4.0)
            .children(|ui| {
                if matches!(self.tab, Tab::Tree | Tab::Space | Tab::Software)
                    && self.snap.is_none() && self.job.is_none()
                {
                    self.first_snapshot(ui);
                    return;
                }
                if self.tab == Tab::Tree {
                    self.toolbar(ui, w);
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
                    let two_row_bar = w < 1140.;
                    let header_h = crate::browse::DRIVE_HEADER + if two_row_bar { 184. } else { 142. };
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
                } else {
                    ui.key(self.tab as u8, |ui| match self.tab {
                        Tab::Space => self.space_view(ui, w),
                        Tab::Cleanup => self.cleanup_view(ui, w),
                        Tab::History => self.history_view(ui, w),
                        Tab::Software => self.catalog_view(ui, w),
                        Tab::Diagnostics => self.diagnostics_view(ui),
                        Tab::Tree => unreachable!(),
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
                // 最小窗口保留完整的工作区宽度，导航临时覆盖在内容上方。
                if w < NAV_MIN {
                    self.workspace(ui, w, h);
                } else {
                    let compact = self.nav_collapsed;
                    let width = if compact { 56. } else { NAV_WIDTH };
                    ui.row().fill().gap(0).children(|ui| {
                        ui.column().w(width - 1.).h_fill().children(|ui| {
                            self.navigation(ui, compact, false);
                        });
                        ui.vertical_separator();
                        ui.column().fill().gap(0).children(|ui| self.workspace(ui, w - width, h));
                    });
                }
                for (area, offset) in self.scroll.saved.drain(..) {
                    ui.set_scroll_offset(&area, offset);
                }
            }
            ui.separator();
            let show_list = self.admin.section.is_none() && self.tab == Tab::Tree;
            ui.row()
                .w_fill()
                .h(34)
                .px(16)
                .gap(14)
                .bg(p.header)
                .text_size(12)
                .text_color(t.muted_foreground)
                .children(|ui| {
                    let cleanup = self.admin.section.is_none() && self.tab == Tab::Cleanup;
                    if cleanup && self.job.as_ref().is_some_and(|j| j.kind == "inventory") {
                        ui.text("通过 Everything 采集快照");
                    } else if self.admin.section.is_none() && self.tab == Tab::Diagnostics {
                        ui.text("Windows 本机数据 · 只读检测");
                    } else if let Some(pr) = &self.provider && !(cleanup && self.pending) {
                        let ready = self.ready();
                        let waiting = pr.state == "loading" || self.client.starting_until.is_some();
                        let retry = !ready && !waiting && self.admin.section.is_none();
                        if cleanup && (self.analysis.cleanup.is_some() || self.analysis.cleanup_error.is_some()) {
                            ui.text("本地快照扫描 · 只读")
                                .tooltip("重新扫描只复核已有快照。采集或更新快照时才查询 Everything 索引。");
                        } else {
                            let color = if ready { t.success } else if waiting { t.warning } else { t.danger };
                            ui.row().gap(8).children(|ui| {
                                theme::swatch(ui, color, 8.);
                                ui.text(format!("Everything {}", provider(pr.state)))
                                    .text_color(if ready || waiting { t.foreground } else { color });
                                if let Some(version) = &pr.version {
                                    ui.text(version).muted();
                                }
                            });
                        }
                        if retry && ui.button(if cleanup { "重试连接" } else { "重试" }).icon(Icon::Refresh).small()
                            .tooltip("重新检测 Everything 连接").disabled(self.busy()).clicked()
                        {
                            self.send(Work::Diagnose);
                        }
                    }
                    if self.pending {
                        ui.spinner();
                        ui.text(self.pending_label).w_fill();
                    } else if !self.notice.is_empty() {
                        ui.text(&self.notice)
                            .w_fill()
                            .truncate()
                            .tooltip(&self.notice);
                    } else if let Some(e) = self
                        .tree
                        .entry()
                        .filter(|_| show_list && self.picked)
                    {
                        ui.text(&e.path).w_fill().truncate();
                    } else {
                        ui.spacer();
                    }
                    if let Some(s) = &self.snap
                        && show_list
                    {
                        let stats = self.tree.stats();
                        let (dirs, files) = (stats.dirs, stats.files);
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
                                "采集时已用 {} / {}",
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
            ui.sheet("functions").side(cpui::Side::Left).size(220).title("目录镜")
                .children(|ui| self.navigation(ui, false, true));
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
