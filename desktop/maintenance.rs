use crate::{
    Editor, Lens, Section, Tab, Work,
    admin::{Confirm, Request},
    theme::{self, Palette},
    zh::*,
};
use cpui::{IconName as Icon, Tone, Ui};
use dir_lens::{
    db::{self, DirectoryUpdate},
    model::{Annotation, Result, Snapshot},
    service::Service,
    settings::Unit,
    storage::DataUsage,
};
use std::collections::BTreeMap;

#[derive(Default)]
pub struct SnapshotList {
    pub all: Vec<Snapshot>,
    pub updates: Vec<DirectoryUpdate>,
    pub expanded_updates: Option<i64>,
}

type VolumeKey = (String, String);
pub type Volumes = BTreeMap<VolumeKey, SnapshotList>;

struct DrivePanel {
    collapsed: bool,
    show_all: bool,
}

#[derive(Default)]
pub struct Panels {
    snapshots_collapsed: bool,
    cleanup_collapsed: bool,
    personal_collapsed: bool,
    drives: BTreeMap<VolumeKey, DrivePanel>,
    all_cleanup: bool,
}

pub struct Overview {
    pub volumes: Volumes,
    pub(super) cleanup: Result<Vec<Snapshot>>,
    usage: Result<DataUsage>,
    recycle: Result<(usize, u128)>,
    rules: Result<usize>,
    annotations: u32,
}

impl Overview {
    pub fn load(svc: &Service) -> Result<Self> {
        let (volumes, annotations) = svc.db.read(|conn| {
            let count = conn.query_row("SELECT count(*) FROM annotation", [], |r| r.get(0))?;
            Ok((load_volumes(conn)?, count))
        })?;
        Ok(Self {
            volumes,
            annotations,
            cleanup: svc.cleanup_records(),
            usage: svc.data_usage(),
            recycle: svc.recycle_usage(),
            rules: svc.preferences.custom_rules().map(|rules| rules.len()),
        })
    }
}

fn load_volumes(conn: &rusqlite::Connection) -> Result<Volumes> {
    let mut volumes = Volumes::new();
    for s in db::all_snapshots(conn)? {
        let key = (s.scope.clone(), s.volume_id.clone());
        volumes.entry(key).or_default().all.push(s);
    }
    for ((scope, volume), list) in &mut volumes {
        list.updates = db::directory_updates(conn, scope, volume)?;
    }
    Ok(volumes)
}

fn drive_name(scope: &str, volume: &str) -> String {
    let serial = volume.split(':').next().unwrap_or_default();
    if serial.is_empty() {
        format!("{scope} · 未绑定卷")
    } else {
        format!("{scope} · {serial}")
    }
}

fn section(
    ui: &mut Ui<'_>,
    icon: Icon,
    title: &str,
    summary: String,
    collapsed: &mut bool,
    body: impl FnOnce(&mut Ui<'_>),
) {
    let p = Palette::of(&ui.theme());
    let drive = matches!(icon, Icon::HardDrive);
    ui.column()
        .w_fill()
        .gap(0)
        .bg(if drive { p.card } else { p.toolbar })
        .bordered()
        .rounded(10)
        .children(|ui| {
            let action = if *collapsed { "展开" } else { "收起" };
            let (toggle, header) = theme::group_header(ui, *collapsed)
                .h(44)
                .pl(16)
                .gap(8)
                .children_with_response(|ui| {
                    let toggle = ui
                        .button(format!("{action}{title}"))
                        .icon(if *collapsed {
                            Icon::ChevronRight
                        } else {
                            Icon::ChevronDown
                        })
                        .small()
                        .icon_only()
                        .ghost()
                        .tooltip(action)
                        .clicked();
                    ui.icon(icon).size(17).text_color(p.accent_fg);
                    ui.text(title)
                        .font_semibold()
                        .text_size(if drive { 14 } else { 15 })
                        .w_fill()
                        .truncate()
                        .tooltip(title);
                    ui.text(summary).tabular_nums(true).muted();
                    toggle
                });
            if header.hovered() {
                ui.set_cursor(cpui::CursorIcon::Pointer);
            }
            if toggle || header.clicked() {
                *collapsed = !*collapsed;
                ui.request_repaint();
            }
            if !*collapsed {
                ui.column()
                    .w_fill()
                    .px(16)
                    .pt(4)
                    .pb(12)
                    .gap(8)
                    .children(body);
            }
        });
}

impl Overview {
    fn summary(&self, ui: &mut Ui<'_>, unit: &Unit) {
        let p = Palette::of(&ui.theme());
        let usage = self.usage.as_ref().ok();
        let format_size = |n: Option<u128>| amount(n.map(|n| n.to_string()).as_deref(), unit);
        let cards = [
            (
                "分析缓存",
                Icon::Database,
                p.system,
                usage.map(|s| s.analysis as u128),
            ),
            (
                "清理缓存",
                Icon::Trash,
                p.safe,
                usage.map(|s| s.cleanup as u128),
            ),
            (
                "回收站文件",
                Icon::Archive,
                p.suspect,
                self.recycle.as_ref().ok().map(|r| r.1),
            ),
            (
                "运行日志",
                Icon::FileText,
                p.cache,
                usage.map(|s| s.logs as u128),
            ),
        ];
        ui.grid_cols(4).gap(12).children(|ui| {
            for (label, icon, (bg, fg), size) in cards {
                ui.column()
                    .w_fill()
                    .bg(p.card)
                    .bordered()
                    .rounded(10)
                    .px(14)
                    .py(12)
                    .gap(6)
                    .children(|ui| {
                        ui.row().gap(8).children(|ui| {
                            ui.row()
                                .size(26, 26)
                                .rounded(7)
                                .bg(bg)
                                .center()
                                .children(|ui| {
                                    ui.icon(icon).size(16).text_color(fg);
                                });
                            ui.text(label).font_medium();
                        });
                        let text = format_size(size);
                        ui.text(&text)
                            .text_size(20)
                            .font_semibold()
                            .tabular_nums(true)
                            .w_fill()
                            .truncate()
                            .tooltip(&text);
                    });
            }
        });
        if let Err(error) = &self.usage {
            ui.alert(&error.detail).warning();
        }
    }
}

pub struct Draft {
    pub scope: String,
    pub snap: i64,
    pub node: i64,
    volume: String,
    pub(super) path: String,
    revision: u32,
    note: Annotation,
}

impl Lens {
    pub fn load_volumes(&mut self) {
        self.admin.overview = None;
        self.send(Work::Admin(Request::Snapshots));
    }

    pub fn show_maintenance(&mut self) {
        // 采集或退出被草稿拦住时，让处理入口出现在首屏。
        self.admin.panels.snapshots_collapsed = true;
        self.admin.panels.cleanup_collapsed = true;
        self.admin.panels.personal_collapsed = false;
        self.open_settings(Section::Maintenance);
    }

    pub fn keep_draft(&mut self) {
        let (Some(s), Some(row), Some(Editor::Note(node, revision, note))) =
            (&self.snap, self.tree.entry(), self.editor.take())
        else {
            return;
        };
        self.drafts.retain(|d| d.snap != s.id || d.node != node);
        self.drafts.push(Draft {
            scope: s.scope.clone(),
            snap: s.id,
            node,
            volume: s.volume_id.clone(),
            path: row.path.clone(),
            revision,
            note,
        });
        self.notify(
            "已暂存至本次会话。可在设置的「数据维护」中找回。",
            Tone::Success,
        );
    }

    pub fn restore_draft(&mut self) {
        let (Some(s), Some(e)) = (&self.snap, self.tree.entry()) else {
            return;
        };
        if let Some(d) = self.drafts.iter().find(|d| {
            d.volume == s.volume_id && d.snap == s.id && Some(d.node) == e.id && d.path == e.path
        }) {
            self.editor = Some(Editor::Note(d.node, d.revision, d.note.clone()));
        }
    }

    pub fn maintenance_view(&mut self, ui: &mut Ui<'_>, w: f32) {
        let p = Palette::of(&ui.theme());
        let busy = self.busy();
        let unit = &self.prefs.unit;
        let mut locate = None;
        let mut discard = None;
        let mut reload = false;
        let mut recycle = false;
        ui.scroll()
            .fill()
            .bg(p.canvas)
            .px(((w - 940.) / 2.).max(20.))
            .py(16)
            .gap(12)
            .disabled(self.pending)
            .children(|ui| {
                ui.row().w_fill().gap(10).children(|ui| {
                    ui.heading("数据维护");
                    ui.spacer();
                    if self.pending {
                        ui.spinner();
                    }
                    reload = ui
                        .button("刷新统计")
                        .icon(Icon::Refresh)
                        .outline()
                        .small()
                        .disabled(busy)
                        .tooltip("重新读取本机记录，不扫描磁盘")
                        .clicked();
                });
                let Some(data) = &mut self.admin.overview else {
                    if !self.pending {
                        ui.text("无法读取维护数据，请刷新统计。").muted();
                    }
                    return;
                };
                data.summary(ui, unit);
                let panels = &mut self.admin.panels;
                let confirm = &mut self.admin.confirm;
                let drive_label = |scope: &str, id: &str| match self
                    .drives
                    .iter()
                    .find(|d| d.scope == scope && d.volume_id == id)
                {
                    Some(d) if !d.label.is_empty() && !id.is_empty() => {
                        (format!("{scope} {}", d.label), true)
                    }
                    None if !id.is_empty() => {
                        (format!("{} · 未挂载", drive_name(scope, id)), false)
                    }
                    drive => (drive_name(scope, id), drive.is_some()),
                };
                let snapshots = data.volumes.values().map(|v| v.all.len()).sum::<usize>();
                section(
                    ui,
                    Icon::Database,
                    "分析快照",
                    format!("{} 个卷 · {snapshots} 份快照", data.volumes.len()),
                    &mut panels.snapshots_collapsed,
                    |ui| {
                        if data.volumes.is_empty() {
                            ui.text("所有驱动器均无分析快照。").muted();
                            return;
                        }
                        ui.row().w_fill().gap(12).children(|ui| {
                            ui.text("当前、采集中或有草稿的快照无法单独移除。")
                                .w_fill()
                                .muted()
                                .text_sm();
                            if ui
                                .button("清除所有分析快照")
                                .icon(Icon::Trash)
                                .small()
                                .outline()
                                .disabled(busy || snapshots == 0 || !self.drafts.is_empty())
                                .tooltip("保留标注和清理清单。有草稿时请先处理草稿。")
                                .clicked()
                            {
                                *confirm = Some(Confirm::Clear);
                            }
                        });
                        for (key, list) in &mut data.volumes {
                            let (title, mounted) = drive_label(&key.0, &key.1);
                            let Some(latest) = list.all.first() else {
                                ui.row()
                                    .w_fill()
                                    .h(44)
                                    .px(20)
                                    .gap(8)
                                    .bg(p.card)
                                    .bordered()
                                    .rounded(10)
                                    .children(|ui| {
                                        ui.icon(Icon::HardDrive).size(17).text_color(p.accent_fg);
                                        ui.text(&title)
                                            .font_semibold()
                                            .w_fill()
                                            .truncate()
                                            .tooltip(&title);
                                        ui.text("暂无快照").muted();
                                    });
                                continue;
                            };
                            let summary = format!(
                                "最近采集 {} · {} 份快照",
                                date(Some(latest.started as i64)),
                                list.all.len()
                            );
                            // 盘符可能被复用，同一盘符的历史卷要独立展开。
                            let panel = panels.drives.entry(key.clone()).or_insert(DrivePanel {
                                collapsed: !mounted,
                                show_all: false,
                            });
                            ui.key(key, |ui| {
                                section(
                                    ui,
                                    Icon::HardDrive,
                                    &title,
                                    summary,
                                    &mut panel.collapsed,
                                    |ui| {
                                        list.show(
                                            ui,
                                            unit,
                                            &self.drafts,
                                            confirm,
                                            busy,
                                            Some(&mut panel.show_all),
                                        );
                                    },
                                );
                            });
                        }
                    },
                );
                let label = data
                    .cleanup
                    .as_ref()
                    .map_or_else(|_| "读取失败".into(), |s| format!("{} 份清单", s.len()));
                section(
                    ui,
                    Icon::Trash,
                    "垃圾清理清单",
                    label,
                    &mut panels.cleanup_collapsed,
                    |ui| {
                        let records = match &data.cleanup {
                            Ok(records) => records,
                            Err(e) => {
                                ui.alert(&e.detail).warning();
                                return;
                            }
                        };
                        if records.is_empty() {
                            ui.text("尚无清理清单。在垃圾清理页点击「刷新」后生成。")
                                .muted();
                            return;
                        }
                        ui.row().w_fill().gap(12).children(|ui| {
                            ui.text("独立保存各卷的清理结果，不参与历史对比。")
                                .w_fill()
                                .text_sm()
                                .muted();
                            if ui
                                .button("清除所有清理清单")
                                .icon(Icon::Trash)
                                .small()
                                .outline()
                                .disabled(busy || records.iter().any(|s| s.state == "collecting"))
                                .clicked()
                            {
                                *confirm = Some(Confirm::ClearCleanup);
                            }
                        });
                        let limit = if panels.all_cleanup { records.len() } else { 3 };
                        for s in records.iter().take(limit) {
                            ui.row()
                                .w_fill()
                                .px(14)
                                .h(40)
                                .gap(12)
                                .bg(p.card)
                                .bordered()
                                .rounded(8)
                                .children(|ui| {
                                    ui.icon(Icon::HardDrive).size(16).text_color(p.accent_fg);
                                    let (drive, _) = drive_label(&s.scope, &s.volume_id);
                                    ui.text(&drive)
                                        .w_fill()
                                        .truncate()
                                        .font_medium()
                                        .tooltip(&drive);
                                    let (label, color) = if s.state == "complete" && s.current {
                                        ("已保存", p.safe)
                                    } else if s.state == "collecting" {
                                        ("刷新中", p.cache)
                                    } else {
                                        ("旧记录", p.neutral)
                                    };
                                    theme::pill(ui, label, color);
                                    ui.text(date(Some(s.finished.unwrap_or(s.started) as i64)))
                                        .tabular_nums(true);
                                });
                        }
                        theme::more_button(
                            ui,
                            &mut panels.all_cleanup,
                            records.len().saturating_sub(3),
                        );
                    },
                );
                let drafts = self.drafts.len();
                section(
                    ui,
                    Icon::Archive,
                    "回收站与个人数据",
                    format!("{} 条标注 · {drafts} 份草稿", data.annotations),
                    &mut panels.personal_collapsed,
                    |ui| {
                        ui.row().w_fill().gap(10).children(|ui| {
                            let note = match &data.recycle {
                                Ok((n, _)) => format!("回收站共 {n} 个文件，按回收时的大小统计。"),
                                Err(e) => format!("回收记录不可用 · {}", e.detail),
                            };
                            ui.text(note).w_fill();
                            recycle = ui
                                .button("打开回收站")
                                .icon(Icon::Archive)
                                .small()
                                .outline()
                                .disabled(busy)
                                .clicked();
                        });
                        let rules = data.rules.as_ref().map_or_else(
                            |_| "自定义规则读取失败".into(),
                            |n| format!("{n} 条自定义规则"),
                        );
                        ui.text(format!(
                            "{rules} · 清除快照或清单会保留标注、规则、设置、日志和回收站文件。"
                        ))
                        .text_sm()
                        .muted();
                        if drafts > 0 {
                            ui.separator();
                            ui.text("标注草稿 · 仅在本次会话中保留").font_medium();
                        }
                        for (i, d) in self.drafts.iter().enumerate() {
                            let available = self.snap.as_ref().is_some_and(|s| {
                                s.volume_id == d.volume && s.id == d.snap && s.current
                            });
                            ui.row()
                                .w_fill()
                                .p(14)
                                .gap(10)
                                .bg(p.card)
                                .bordered()
                                .shadow_sm()
                                .rounded(10)
                                .children(|ui| {
                                    theme::pill(ui, &d.scope, p.neutral);
                                    ui.column().w_fill().gap(4).children(|ui| {
                                        ui.text(&d.path)
                                            .font_medium()
                                            .w_fill()
                                            .truncate()
                                            .tooltip(&d.path);
                                        ui.text(format!("{} · {}", d.note.owner, d.note.note))
                                            .text_sm()
                                            .w_fill()
                                            .truncate()
                                            .muted()
                                            .tooltip(&d.note.note);
                                    });
                                    if ui
                                        .button("继续编辑")
                                        .small()
                                        .primary()
                                        .disabled(!available || busy)
                                        .tooltip(
                                            "需返回并切换到草稿所在的驱动器，且快照仍为当前版本",
                                        )
                                        .clicked()
                                    {
                                        locate = Some(d.path.clone());
                                    }
                                    if ui.button("放弃草稿").small().danger().clicked() {
                                        discard = Some(i);
                                    }
                                });
                        }
                    },
                );
            });
        if reload {
            self.load_volumes();
        } else if recycle {
            self.admin.section = None;
            self.scroll = Default::default();
            self.navigate(Tab::Recycle);
        }
        if let Some(i) = discard {
            self.admin.confirm = Some(Confirm::Discard(i));
        }
        if let Some(pr) = locate {
            self.admin.section = None;
            self.scroll = Default::default();
            self.locate(pr);
        }
    }

    pub fn snapshot_view(&mut self, ui: &mut Ui<'_>, w: f32) {
        let p = Palette::of(&ui.theme());
        let (_, area) = ui
            .scroll()
            .fill()
            .bg(p.canvas)
            .px(((w - 940.) / 2.).max(20.))
            .py(20)
            .gap(14)
            .disabled(self.busy())
            .children_with_response(|ui| {
                ui.row().w_fill().gap(12).children(|ui| {
                    ui.heading(format!("{}  快照管理", self.scope));
                    ui.spacer();
                    if ui.button("返回对比").icon(Icon::ArrowLeft).clicked() {
                        self.history.manage = false;
                        if self.history.result.is_none() {
                            self.compare();
                        }
                    }
                });
                self.history.list.show(
                    ui,
                    &self.prefs.unit,
                    &self.drafts,
                    &mut self.admin.confirm,
                    false,
                    None,
                );
            });
        self.scroll.track(area);
    }
}

impl SnapshotList {
    pub fn update_count(&self, id: i64) -> usize {
        self.updates.iter().filter(|u| u.snapshot == id).count()
    }

    fn show(
        &mut self,
        ui: &mut Ui<'_>,
        unit: &Unit,
        drafts: &[Draft],
        confirm: &mut Option<Confirm>,
        busy: bool,
        show_all: Option<&mut bool>,
    ) {
        let p = Palette::of(&ui.theme());
        if show_all.is_none() {
            ui.text(
                "移除单份快照会保留源文件和标注。当前快照、采集中的快照和有草稿的快照不可移除。",
            )
            .muted()
            .text_sm();
        }
        if self.all.is_empty() {
            ui.column()
                .w_fill()
                .bg(p.card)
                .bordered()
                .rounded(10)
                .p(16)
                .children(|ui| {
                    ui.text("此卷还没有快照。").text_sm().muted();
                });
        }
        let limit = if show_all.as_deref() == Some(&false) {
            3
        } else {
            self.all.len()
        };
        let compact = show_all.is_some() && ui.window_size().0 < 860.;
        for s in self.all.iter().take(limit) {
            let updates = self.update_count(s.id);
            let expanded = self.expanded_updates == Some(s.id);
            let (badge_txt, badge_col) = if s.current {
                ("当前", (p.selected_bg, p.accent_fg))
            } else if s.state == "complete" {
                ("历史", p.neutral)
            } else {
                ("未完成", p.suspect)
            };
            ui.row()
                .w_fill()
                .when(show_all.is_none(), |r| {
                    r.bg(p.card).bordered().shadow_sm().p(14)
                })
                .when(show_all.is_some(), |r| r.bg(p.toolbar).px(12).py(8))
                .gap(if compact { 8 } else { 12 })
                .rounded(10)
                .children(|ui| {
                    ui.text(format!("#{}  {}", s.id, date(Some(s.started as i64))))
                        .w(if compact { 164 } else { 204 })
                        .tabular_nums(true)
                        .font_semibold();
                    theme::pill(ui, badge_txt, badge_col);
                    let directories = format!("{} 个目录", count(s.count));
                    ui.text(&directories)
                        .tabular_nums(true)
                        .w_fill()
                        .truncate()
                        .tooltip(&directories);
                    if updates > 0
                        && ui
                            .button(format!("局部更新 {updates} 次"))
                            .icon(if expanded {
                                Icon::ChevronDown
                            } else {
                                Icon::ChevronRight
                            })
                            .small()
                            .clicked()
                    {
                        self.expanded_updates = (!expanded).then_some(s.id);
                    }
                    let used = format!(
                        "采集时卷已用 {}",
                        amount(s.volume_used_bytes.as_deref(), unit)
                    );
                    ui.text(&used)
                        .tabular_nums(true)
                        .w(if compact { 150 } else { 168 })
                        .truncate()
                        .tooltip(&used);
                    if ui
                        .button("移除")
                        .small()
                        .disabled(
                            busy || s.current
                                || s.state == "collecting"
                                || drafts.iter().any(|d| d.snap == s.id),
                        )
                        .clicked()
                    {
                        *confirm = Some(Confirm::Remove(
                            s.id,
                            s.revision,
                            drive_name(&s.scope, &s.volume_id),
                        ));
                    }
                });
            if expanded {
                for update in self.updates.iter().filter(|u| u.snapshot == s.id) {
                    let path = update.path.to_string_lossy();
                    let show = |n: Option<i64>| amount(n.map(|n| n.to_string()).as_deref(), unit);
                    let change = update
                        .before
                        .zip(update.after)
                        .map(|(a, b)| i128::from(b) - i128::from(a));
                    ui.row().w_fill().px(16).gap(12).children(|ui| {
                        ui.text(date(Some(update.updated)))
                            .tabular_nums(true)
                            .muted();
                        ui.text(path.as_ref())
                            .w_fill()
                            .truncate()
                            .tooltip(path.as_ref());
                        ui.text(format!("{} → {}", show(update.before), show(update.after)))
                            .tabular_nums(true);
                        ui.text(crate::history::delta(change, unit))
                            .w(96)
                            .tabular_nums(true);
                    });
                }
            }
        }
        if let Some(all) = show_all {
            theme::more_button(ui, all, self.all.len().saturating_sub(3));
        }
    }
}
