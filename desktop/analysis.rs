use crate::{
    Lens, Load, Tab, Work, catalog,
    theme::{self, Palette},
    zh::*,
};
use cpui::Ui;
use dir_lens::{
    db,
    model::*,
    ownership,
    service::{self, Service},
    software,
};
use std::collections::HashSet;

#[derive(Default)]
pub struct Analysis {
    pub cleanup: Option<crate::cleanup::Report>,
    pub cleanup_error: Option<String>,
    pub purposes: Option<Vec<(Purpose, u32)>>,
    pub software: Option<Box<catalog::CatalogView>>,
    pub software_mode: catalog::Mode,
    pub filters: catalog::Filters,
    pub report: Option<Report>,
    base: i64,
}
#[derive(Default)]
pub struct Report {
    incomplete: bool,
    checked: bool,
    partial: bool,
    pub(super) rows: Vec<(String, String, u32, Option<String>, String)>,
}
pub fn residue(
    svc: &Service,
    snap: &Snapshot,
    current: &db::Summary,
    base: i64,
    check: bool,
    fixture: bool,
) -> Result<Report> {
    snap.require_current()?;
    if !fixture {
        service::verify_volume(snap)?;
    }
    let catalog = svc.catalog()?;
    if catalog.incomplete {
        return Ok(Report {
            incomplete: true,
            ..Default::default()
        });
    }
    let registered: HashSet<_> = catalog
        .records
        .iter()
        .filter_map(|r| ownership::identity(&r.id, &r.name).map(|v| v.0))
        .collect();
    let id = snap.id;
    let previous_ids;
    let prior = if base == id {
        &current.snapshot_registered
    } else {
        let now_volume = snap.volume_id.clone();
        let now_source = snap.source.clone();
        let now_scope = snap.scope.clone();
        previous_ids = svc.db.read(move |conn| {
            let previous = db::snapshot(conn, base)?;
            if base > id
                || previous.state != "complete"
                || previous.volume_id != now_volume
                || previous.source != now_source
                || previous.scope != now_scope
            {
                return Err(Error::new("snapshot_stale", "请选择同卷、同来源的完整快照"));
            }
            db::snapshot_registered_products(conn, base)
        })?;
        &previous_ids
    };
    let prior: HashSet<_> = prior.iter().collect();
    let path_only: HashSet<_> = current.path_only.iter().collect();
    let candidates: HashSet<_> = current
        .group_bytes
        .iter()
        .filter(|(key, ..)| prior.contains(key) && !registered.contains(key))
        .map(|v| v.0.clone())
        .collect();
    // 未匹配到进程或服务不能作为卸载或可删除的证明。
    let checked = check && !fixture && !candidates.is_empty();
    let hints = if checked {
        software::residue_hints(&candidates)
    } else {
        software::ResidueHints::default()
    };
    let mut report = Report {
        checked,
        partial: hints.incomplete,
        ..Default::default()
    };
    for (key, name, n, bytes) in &current.group_bytes {
        if !candidates.contains(key) {
            continue;
        }
        let note = match (hints.processes.contains(key), hints.services.contains(key)) {
            (true, true) => "同名进程及服务登记",
            (true, false) => "有同名活动进程",
            (false, true) => "有同名服务或驱动登记",
            _ if path_only.contains(key) => "仅路径推断，需核实",
            _ if hints.incomplete => "核对信息不完整",
            _ if checked => "未匹配到进程或服务",
            _ => "当前未匹配到登记",
        };
        report
            .rows
            .push((key.clone(), name.clone(), *n, bytes.clone(), note.into()));
    }
    Ok(report)
}
impl Lens {
    pub fn navigate(&mut self, tab: Tab) {
        if tab != Tab::Tree
            && let Some(scope) = self.cleanup_return.take()
            && scope != self.scope
        {
            self.change_drive(scope, tab, None);
            return;
        }
        if self.tab != tab {
            self.tab_at = std::time::Instant::now();
        }
        self.tab = tab;
        self.notice.clear();
        match tab {
            Tab::Tree => {
                // 只有一份目录树，切换工作区时原地保留已展开的分支和筛选。
                self.reveal = self.picked;
                if !self.tree_loaded && self.snap.is_some() {
                    self.load(Load::Root);
                }
            }
            Tab::Software if self.current() && self.analysis.software.is_none() => {
                self.send(Work::Software)
            }
            Tab::Space if self.current() => self.space_request(false),
            Tab::Cleanup if self.analysis.cleanup.is_none() => {
                self.scan_cleanup()
            }
            Tab::Recycle => self.send(Work::Recycle(dir_lens::recycle::Action::List)),
            Tab::Diagnostics => {
                self.memory = None;
                self.send(Work::VirtualMemory);
            }
            Tab::History if !self.history.manage && self.history.result.is_none() => self.compare(),
            _ => {}
        }
    }

    pub fn load_changes(&mut self) {
        if self.analysis.report.is_some() || !self.current() {
            return;
        }
        if self.analysis.base == 0 {
            let choices = self.residue_options();
            let Some(&(id, _)) = choices.get(1).or_else(|| choices.first()) else {
                return;
            };
            self.analysis.base = id;
        }
        self.check_residue(false);
    }

    fn residue_options(&self) -> Vec<(i64, String)> {
        self.history
            .snapshots
            .iter()
            .filter(|s| {
                self.snap.as_ref().is_some_and(|now| {
                    s.state == "complete"
                        && s.scope == now.scope
                        && s.volume_id == now.volume_id
                        && s.source == now.source
                        && s.id <= now.id
                })
            })
            .map(|s| {
                (
                    s.id,
                    format!(
                        "#{}   {}{}",
                        s.id,
                        date(Some(s.started as i64)),
                        if s.current { " · 当前" } else { "" }
                    ),
                )
            })
            .collect()
    }
    fn check_residue(&mut self, check: bool) {
        self.analysis.report = None;
        self.notice.clear();
        self.send(Work::Residue(self.analysis.base, check));
    }
    pub fn residue_view(&mut self, ui: &mut Ui<'_>) {
        let t = ui.theme();
        let p = Palette::of(&t);
        let mut open = None;
        ui.column().fill().gap(12).children(|ui| {
            let options = self.residue_options();
            ui.row().w_fill().gap(10).children(|ui| {
                ui.text("对照快照").muted();
                if ui
                    .select(&mut self.analysis.base, &options)
                    .w_fill()
                    .disabled(self.pending)
                    .changed()
                {
                    self.check_residue(false);
                }
                if ui
                    .button("核对进程和服务")
                    .primary()
                    .disabled(
                        self.busy()
                            || self
                                .analysis
                                .report
                                .as_ref()
                                .is_none_or(|r| r.rows.is_empty()),
                    )
                    .clicked()
                {
                    self.check_residue(true);
                }
            });
            ui.text("对照快照曾有安装登记，当前清单未匹配到，但仍有关联目录。改名和共享组件也可能造成差异。")
                .text_sm()
                .muted();
            let Some(report) = &self.analysis.report else {
                if self.pending {
                    ui.column()
                        .w_fill()
                        .bg(p.card)
                        .bordered()
                        .rounded(10)
                        .p(16)
                        .gap(10)
                        .children(|ui| {
                            ui.skeleton().h(16);
                            ui.skeleton().h(16).w(240);
                            ui.skeleton().h(16).w(320);
                        });
                } else if ui.button("重试").clicked() {
                    self.check_residue(false);
                }
                return;
            };
            if report.incomplete {
                ui.alert("当前软件清单不完整，已暂停判断。").danger();
                return;
            }
            if report.checked {
                if report.partial {
                    ui.alert("进程或服务信息不完整，请人工复核。").warning();
                } else {
                    ui.alert("已核对名称。没有匹配也不能证明软件已卸载。")
                        .primary();
                }
            }
            ui.column()
                .fill()
                .bg(p.card)
                .bordered()
                .shadow_sm()
                .rounded(10)
                .p(16)
                .gap(10)
                .children(|ui| {
                    ui.row().w_fill().px(6).gap(18).children(|ui| {
                        ui.text(format!("软件  ·  {} 项", report.rows.len()))
                            .w_fill()
                            .font_semibold();
                        ui.text("目录数").text_sm().muted().w(68);
                        ui.row().w(124).justify_end().children(|ui| {
                            ui.text("逻辑占用").text_sm().muted();
                        });
                        ui.text("核对提示").text_sm().muted().w(176);
                        ui.text("操作").text_sm().muted().w(88);
                    });
                    ui.separator();
                    if report.rows.is_empty() {
                        ui.empty("未发现登记缺失的关联目录")
                            .icon(cpui::IconName::Check)
                            .description("可选择另一份快照，或刷新当前软件登记后再核对。");
                    } else {
                        let area = ui.list(report.rows.len())
                            .fill()
                            .row_height(46.)
                            .scroll_smooth()
                            .show(|ui, i| {
                                let (key, name, n, size, note) = &report.rows[i];
                                let bg = if i % 2 == 1 { p.grid_alt } else { p.card };
                                let badge_colors = if note.starts_with("有同名") || note.starts_with("同名") {
                                    p.cache
                                } else {
                                    p.neutral
                                };
                                ui.row()
                                    .fill()
                                    .px(6)
                                    .rounded(6)
                                    .bg(bg)
                                    .hover(|s| s.bg(bg.mix(t.accent, 0.06)))
                                    .gap(18)
                                    .children(|ui| {
                                        crate::icons::software(ui, name, 19.);
                                        ui.text(name)
                                            .font_medium()
                                            .w_fill()
                                            .truncate()
                                            .tooltip(name);
                                        ui.text(n).tabular_nums(true).w(68);
                                        ui.row().w(124).justify_end().children(|ui| {
                                            ui.text(amount(size.as_deref(), &self.prefs.unit))
                                                .tabular_nums(true);
                                        });
                                        ui.row().w(176).children(|ui| {
                                            theme::pill(ui, note, badge_colors);
                                        });
                                        if ui.button("查看目录").small().w(88).clicked() {
                                            open = Some((key.clone(), name.clone()));
                                        }
                                    });
                            });
                        self.scroll.track(area);
                    }
                });
        });
        if let Some((key, name)) = open {
            self.open_group(key, name, None);
        }
    }
}
