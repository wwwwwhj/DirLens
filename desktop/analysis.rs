use crate::{
    Lens, Load, Tab, Task, Work,
    theme::{self, Palette},
    view::SORTS,
    zh::*,
};
use cpui::Ui;
use dir_lens::{
    db::{self, Mode},
    model::*,
    ownership,
    service::{self, Service},
    software,
};
use std::collections::HashSet;

#[derive(Default)]
pub struct Analysis {
    pub summary: Option<Box<db::ClassificationSummary>>,
    pub projects: Option<Vec<serde_json::Value>>,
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
    let prior_vec = if base == id {
        current.snapshot_registered.clone()
    } else {
        let now_volume = snap.volume_id.clone();
        let now_source = snap.source.clone();
        let now_scope = snap.scope.clone();
        svc.db.read(move |conn| {
            let previous = db::snapshot(conn, base)?;
            if base > id
                || previous.state != "complete"
                || previous.volume_id != now_volume
                || previous.source != now_source
                || previous.scope != now_scope
            {
                return Err(Error::new("snapshot_stale", "请选择同卷完整快照"));
            }
            db::snapshot_registered_products(conn, base)
        })?
    };
    let prior: HashSet<_> = prior_vec.into_iter().collect();
    let candidates: HashSet<_> = current
        .group_bytes
        .iter()
        .filter(|(key, ..)| prior.contains(key) && !registered.contains(key))
        .map(|v| v.0.clone())
        .collect();
    // 未匹配到进程或服务不能作为卸载或可删除的证明。
    let hints = if check && !fixture && !candidates.is_empty() {
        serde_json::to_value(software::residue_hints(&candidates))?
    } else {
        serde_json::Value::Null
    };
    let mut report = Report {
        checked: check,
        partial: hints["incomplete"].as_bool().unwrap_or(false),
        ..Default::default()
    };
    for (key, name, n, bytes) in &current.group_bytes {
        if !candidates.contains(key) {
            continue;
        }
        let matched = |field: &str| {
            hints[field]
                .as_array()
                .is_some_and(|list| list.iter().any(|v| v.as_str() == Some(key)))
        };
        let note = match (matched("processes"), matched("services")) {
            (true, true) => "同名进程及服务登记",
            (true, false) => "有同名活动进程",
            (false, true) => "有同名服务或驱动登记",
            _ if current.path_only.contains(key) => "仅路径推断，需核实",
            _ => "疑似残留，需核实",
        };
        report
            .rows
            .push((key.clone(), name.clone(), *n, bytes.clone(), note.into()));
    }
    Ok(report)
}
impl Tab {
    pub fn list(self) -> bool {
        matches!(self, Self::Tree | Self::Dev | Self::Junk)
    }
}
impl Lens {
    pub fn navigate(&mut self, tab: Tab) {
        let prev = self.tab;
        if prev != tab {
            if prev.list() {
                self.save_list_tab(prev);
            }
            self.tab_at = std::time::Instant::now();
        }
        self.tab = tab;
        self.notice.clear();
        self.analysis.projects = None;
        if tab.list() {
            let mode = match tab {
                Tab::Dev => Mode::Development,
                Tab::Junk => Mode::Junk,
                _ => Mode::Branch,
            };
            if let Some(saved) = self.list_cache.remove(&tab) {
                self.tree = saved.tree;
                self.tree_loaded = true;
                self.focus = saved.focus;
                self.search = saved.search;
                self.tree_gen += 1;
                self.expanding.clear();
                self.selected(saved.picked);
            } else if !self.tree_loaded || self.tree.filter.mode != mode {
                self.reset();
                self.tree.filter.mode = mode;
                if self.snap.is_some() {
                    self.load(Load::Root);
                }
            }
        } else {
            match tab {
                Tab::Software if self.current() && self.space.groups.is_none() => {
                    self.send(Work::Software)
                }
                Tab::Space if self.current() => self.space_request(false),
                Tab::History if !self.history.manage && self.history.result.is_none() => {
                    self.compare()
                }
                Tab::Residue if self.current() && self.analysis.report.is_none() => {
                    let choices = self.residue_options();
                    self.analysis.base = choices
                        .get(1)
                        .or_else(|| choices.first())
                        .map_or(0, |e| e.0);
                    self.check_residue(false);
                }
                _ => {}
            }
        }
    }
    fn residue_options(&self) -> Vec<(i64, String)> {
        self.history
            .snapshots
            .iter()
            .filter(|s| {
                self.snap.as_ref().is_some_and(|now| {
                    s.volume_id == now.volume_id && s.source == now.source && s.id <= now.id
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
        ui.column().fill().p(22).gap(14).bg(p.canvas).children(|ui| {
            ui.heading("疑似残留");
            if !self.current() {
                ui.empty("暂无当前卷快照")
                    .icon(cpui::IconName::HardDrive)
                    .description("点击顶栏「采集快照」采集当前卷的完整快照后再核对。");
                return;
            }
            let options = self.residue_options();
            ui.row().w_fill().gap(10).children(|ui| {
                ui.text("登记依据").muted();
                if ui
                    .select(&mut self.analysis.base, &options)
                    .w_fill()
                    .disabled(self.pending)
                    .changed()
                {
                    self.check_residue(false);
                }
                if ui.button("刷新软件登记").disabled(self.busy()).clicked() {
                    self.task(Task::Catalog);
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
            ui.text("曾有安装登记、目前未登记且仍有目录的软件。改名和共享组件也可能命中，请先核对用途。")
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
                    ui.row().w_fill().gap(10).children(|ui| {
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
                        ui.empty("未发现疑似残留")
                            .icon(cpui::IconName::Check)
                            .description("本次没有符合条件的软件。");
                    } else {
                        let area = ui.list(report.rows.len())
                            .fill()
                            .row_height(46.)
                            .scroll_smooth()
                            .show(|ui, i| {
                                let (key, name, n, size, note) = &report.rows[i];
                                let bg = if i % 2 == 1 { p.grid_alt } else { p.card };
                                let badge_colors = if note.contains("活动进程")
                                    || note.contains("服务")
                                {
                                    p.danger
                                } else {
                                    p.suspect
                                };
                                ui.row()
                                    .fill()
                                    .px(6)
                                    .rounded(6)
                                    .bg(bg)
                                    .hover(|s| s.bg(bg.mix(t.accent, 0.06)))
                                    .gap(10)
                                    .children(|ui| {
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

    pub fn category_bar(&mut self, ui: &mut Ui<'_>, w: f32) {
        let locked = self.busy() || !self.current();
        let p = Palette::of(&ui.theme());
        let mut reload = false;
        let dev = self.tab == Tab::Dev;
        let mut open_projects = false;
        let mut close_projects = false;
        if w >= 1080. {
            ui.row()
                .w_fill()
                .h(46)
                .px(14)
                .gap(10)
                .bg(p.toolbar)
                .children(|ui| {
                    reload |= self.category_filters(ui, dev, locked);
                    ui.spacer();
                    let (open_p, close_p) = self.category_summary(ui, dev, locked, w);
                    open_projects |= open_p;
                    close_projects |= close_p;
                    ui.row()
                        .w((w * 0.17).clamp(180., 250.))
                        .gap(6)
                        .children(|ui| self.search_bar(ui));
                });
        } else {
            ui.column()
                .w_fill()
                .px(14)
                .py(6)
                .gap(6)
                .bg(p.toolbar)
                .children(|ui| {
                    ui.row().w_fill().gap(8).children(|ui| {
                        reload |= self.category_filters(ui, dev, locked);
                        ui.spacer();
                        let (open_p, close_p) = self.category_summary(ui, dev, locked, w);
                        open_projects |= open_p;
                        close_projects |= close_p;
                    });
                    ui.row().w_fill().gap(6).children(|ui| self.search_bar(ui));
                });
        }
        ui.separator();
        if close_projects {
            self.analysis.projects = None;
        } else if open_projects {
            self.send(Work::Projects);
        } else if reload {
            self.analysis.projects = None;
            self.load(Load::Root);
        }
    }

    fn category_filters(&mut self, ui: &mut Ui<'_>, dev: bool, locked: bool) -> bool {
        let mut reload = false;
        ui.text(if dev { "开发环境" } else { "垃圾与缓存" })
            .font_semibold();
        if dev {
            let mut options = vec![(None, "全部用途")];
            options.extend(PURPOSE.iter().map(|&(p, s)| (Some(p), s)));
            reload |= ui
                .select(&mut self.tree.filter.purpose, &options)
                .small()
                .w(128)
                .disabled(locked)
                .changed();
        } else {
            let mut options = vec![(None, "全部分类".to_string())];
            for &(k, label) in JUNK_CLASS {
                if matches!(
                    k,
                    JunkClass::Junk
                        | JunkClass::SuspectedJunk
                        | JunkClass::LogTemp
                        | JunkClass::RebuildableCache
                ) {
                    let n = self
                        .analysis
                        .summary
                        .as_ref()
                        .and_then(|s| s.junk_class.iter().find(|x| x.0 == k))
                        .map_or(0, |x| x.1);
                    options.push((Some(k), format!("{label}  {}", count(n))));
                }
            }
            reload |= ui
                .select(&mut self.tree.filter.junk, &options)
                .small()
                .w(168)
                .disabled(locked)
                .changed();
        }
        reload |= ui
            .select(&mut self.tree.filter.sort, SORTS)
            .w(128)
            .small()
            .disabled(locked)
            .changed();
        reload
    }

    fn category_summary(
        &self,
        ui: &mut Ui<'_>,
        dev: bool,
        locked: bool,
        w: f32,
    ) -> (bool, bool) {
        let p = Palette::of(&ui.theme());
        let mut open_p = false;
        let mut close_p = false;
        if dev {
            if w > 1100. {
                ui.text("依赖和构建目录可能包含共享数据")
                    .text_sm()
                    .muted();
            }
            if ui
                .button(if self.analysis.projects.is_some() {
                    "返回目录"
                } else {
                    "项目占用排行"
                })
                .small()
                .disabled(locked)
                .clicked()
            {
                if self.analysis.projects.is_some() {
                    close_p = true;
                } else {
                    open_p = true;
                }
            }
        } else if let Some(s) = &self.analysis.summary {
            theme::pill(
                ui,
                format!(
                    "去重候选 {} 项 · {}{}",
                    count(s.top_candidate_count),
                    if s.top_candidates_missing_size > 0 {
                        "≥ "
                    } else {
                        ""
                    },
                    amount(s.top_candidate_bytes.as_deref(), &self.prefs.unit)
                ),
                p.suspect,
            );
        }
        (open_p, close_p)
    }

    pub fn projects_view(&mut self, ui: &mut Ui<'_>) {
        let Some(projects) = &self.analysis.projects else {
            return;
        };
        let t = ui.theme();
        let p = Palette::of(&t);
        let mut path = None;
        ui.column().fill().p(20).gap(12).bg(p.canvas).children(|ui| {
            ui.heading("项目占用排行");
            ui.text("全卷依赖与构建产物按直接父路径去重汇总，最多 100 项。≥ 表示已知下限。")
                .text_sm()
                .muted();
            ui.column()
                .fill()
                .bg(p.card)
                .bordered()
                .shadow_sm()
                .rounded(10)
                .p(14)
                .gap(8)
                .children(|ui| {
                    if projects.is_empty() {
                        ui.empty("没有可汇总的项目目录")
                            .icon(cpui::IconName::Folder);
                        return;
                    }
                    let size = |row: &serde_json::Value| row["bytes"].as_str()?.parse::<f64>().ok();
                    let peak = projects.first().and_then(size).unwrap_or(0.).max(1.);
                    let area = ui.list(projects.len())
                        .fill()
                        .row_height(46.)
                        .scroll_smooth()
                        .show(|ui, i| {
                            let row = &projects[i];
                            let pr = row["path"].as_str().unwrap_or("--");
                            let bg = if i % 2 == 1 { p.grid_alt } else { p.card };
                            ui.row()
                                .fill()
                                .px(10)
                                .rounded(6)
                                .bg(bg)
                                .hover(|s| s.bg(bg.mix(t.accent, 0.06)))
                                .gap(14)
                                .children(|ui| {
                                    ui.text(i + 1).w(32).tabular_nums(true).muted();
                                    ui.text(pr).w_fill().truncate().tooltip(pr);
                                    theme::meter_bar(
                                        ui,
                                        ("proj", i),
                                        size(row).unwrap_or(0.) / peak,
                                        110.into(),
                                        6.,
                                        theme::MeterKind::Relative,
                                    );
                                    ui.text(format!("{} 项", row["count"]))
                                        .w(68)
                                        .tabular_nums(true)
                                        .muted();
                                    ui.row().w(128).justify_end().children(|ui| {
                                        ui.text(format!(
                                            "{}{}",
                                            if row["incomplete"] == true {
                                                "≥ "
                                            } else {
                                                ""
                                            },
                                            amount(row["bytes"].as_str(), &self.prefs.unit)
                                        ))
                                        .tabular_nums(true)
                                        .font_medium();
                                    });
                                    if ui
                                        .button("筛选路径")
                                        .small()
                                        .disabled(pr.ends_with('…') || pr.encode_utf16().count() > 256)
                                        .clicked()
                                    {
                                        path = Some(pr.to_owned());
                                    }
                                });
                        });
                    self.scroll.track(area);
                });
        });
        if let Some(p) = path {
            self.analysis.projects = None;
            self.tree.filter.purpose = None;
            self.search = p;
            self.tree.filter.query = self.search.clone();
            self.load(Load::Root);
        }
    }
}
