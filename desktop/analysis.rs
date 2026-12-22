use crate::{Lens, Load, Tab, Task, Work, view::SORTS, zh::*};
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
    let (current, prior) = svc.db.read(move |conn| {
        let now = db::summary(conn, id, true)?;
        now.snapshot.require_current()?;
        let old = if base == id {
            now.snapshot_registered.clone()
        } else {
            let previous = db::snapshot(conn, base)?;
            if base > id
                || previous.state != "complete"
                || previous.volume_id != now.snapshot.volume_id
                || previous.source != now.snapshot.source
                || previous.scope != now.snapshot.scope
            {
                return Err(Error::new("snapshot_stale", "请选择同卷完整快照"));
            }
            db::summary(conn, base, true)?.snapshot_registered
        };
        Ok((now, old))
    })?;
    let prior: HashSet<_> = prior.into_iter().collect();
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
    for (key, name, n, bytes) in current.group_bytes {
        if !candidates.contains(&key) {
            continue;
        }
        let matched = |field: &str| {
            hints[field]
                .as_array()
                .is_some_and(|list| list.iter().any(|v| v.as_str() == Some(&key)))
        };
        let note = match (matched("processes"), matched("services")) {
            (true, true) => "同名进程及服务登记",
            (true, false) => "有同名活动进程",
            (false, true) => "有同名服务或驱动登记",
            _ if current.path_only.contains(&key) => "仅路径推断，需核实",
            _ => "疑似残留，需核实",
        };
        report.rows.push((key, name, n, bytes, note.into()));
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
        self.tab = tab;
        self.notice.clear();
        self.analysis.projects = None;
        if tab.list() {
            let mode = match tab {
                Tab::Dev => Mode::Development,
                Tab::Junk => Mode::Junk,
                _ => Mode::Branch,
            };
            if self.tree.filter.mode != mode {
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
                Tab::History if self.history.result.is_none() => self.compare(),
                Tab::Residue if self.current() => {
                    let choices = self.residue_options();
                    self.analysis.base = choices
                        .get(1)
                        .or_else(|| choices.first())
                        .map_or(0, |e| e.0);
                    self.check_residue(false);
                }
                Tab::Settings => self.admin.section = 0,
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
        let mut open = None;
        ui.column().fill().p(22).gap(14).bg(t.muted).children(|ui| {
            ui.heading("疑似残留");
            if !self.current() {
                ui.text("按 F5 采集当前卷的完整快照后再核对。");
                return;
            }
            let options = self.residue_options();
            ui.row().w_fill().gap(10).children(|ui| {
                ui.text("登记依据");
                if ui.select(&mut self.analysis.base, &options).w_fill().disabled(self.pending).changed() {
                    self.check_residue(false);
                }
                if ui.button("刷新软件登记").disabled(self.busy()).clicked() {
                    self.task(Task::Catalog);
                }
                if ui
                    .button("核对进程和服务")
                    .disabled(self.busy() || self.analysis.report.as_ref().is_none_or(|r| r.rows.is_empty()))
                    .clicked()
                {
                    self.check_residue(true);
                }
            });
            ui.text("曾有安装登记、目前未登记且仍有目录的软件。改名和共享组件也可能命中，请先核对用途。")
                .muted();
            let Some(report) = &self.analysis.report else {
                if self.pending {
                    ui.text("正在核对软件归属…");
                } else if ui.button("重试").clicked() {
                    self.check_residue(false);
                }
                return;
            };
            if report.incomplete {
                ui.text("当前软件清单不完整，已暂停判断。").text_color(t.danger);
                return;
            }
            if report.checked {
                ui.text(if report.partial {
                    "进程或服务信息不完整，请人工复核。"
                } else {
                    "已核对名称。没有匹配也不能证明软件已卸载。"
                })
                .muted();
            }
            ui.column().fill().bg(t.background).rounded_md().p(16).gap(12).children(|ui| {
                ui.row().w_fill().gap(10).children(|ui| {
                    ui.text(format!("软件  ·  {} 项", report.rows.len())).w_fill().font_semibold();
                    for (name, width) in [("目录数", 68), ("逻辑占用", 134), ("核对提示", 164), ("操作", 88)] {
                        ui.text(name).muted().w(width);
                    }
                });
                ui.separator();
                if report.rows.is_empty() {
                    ui.text("本次没有符合条件的软件。");
                }
                ui.list(report.rows.len()).fill().row_height(44.).show(|ui, i| {
                    let (key, name, n, size, note) = &report.rows[i];
                    ui.row().fill().gap(10).children(|ui| {
                        ui.text(name).w_fill().truncate().tooltip(name);
                        ui.text(n).w(68);
                        ui.text(amount(size.as_deref(), &self.prefs.unit)).w(134);
                        ui.text(note).w(164).truncate().tooltip(note);
                        if ui.button("查看目录").small().w(88).clicked() {
                            open = Some((key.clone(), name.clone()));
                        }
                    });
                });
            });
        });
        if let Some((key, name)) = open {
            self.open_group(key, name, None);
        }
    }
    pub fn category_bar(&mut self, ui: &mut Ui<'_>, w: f32) {
        let locked = self.busy() || !self.current();
        let mut reload = false;
        let dev = self.tab == Tab::Dev;
        ui.row().w_fill().h(50).px(16).gap(10).children(|ui| {
            ui.text(if dev {
                "开发环境"
            } else {
                "垃圾与缓存"
            })
            .font_semibold();
            if dev {
                let mut options = vec![(None, "全部用途")];
                options.extend(PURPOSE.iter().map(|&(p, s)| (Some(p), s)));
                reload |= ui
                    .select(&mut self.tree.filter.purpose, &options)
                    .w(136)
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
                    .w(182)
                    .disabled(locked)
                    .changed();
            }
            reload |= ui
                .select(&mut self.tree.filter.sort, SORTS)
                .w(136)
                .small()
                .disabled(locked)
                .changed();
            if dev {
                ui.spacer();
                if w > 970. {
                    ui.text("依赖和构建目录可能包含共享数据").muted();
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
                        self.analysis.projects = None;
                    } else {
                        self.send(Work::Projects);
                    }
                }
            } else if let Some(s) = &self.analysis.summary {
                ui.text(format!(
                    "全卷去重候选  {} 项   ·   {}{}",
                    count(s.top_candidate_count),
                    if s.top_candidates_missing_size > 0 {
                        "≥ "
                    } else {
                        ""
                    },
                    amount(s.top_candidate_bytes.as_deref(), &self.prefs.unit)
                ))
                .w_fill()
                .truncate()
                .tooltip("已排除重叠及受保护的子树，不能据此直接删除。");
            }
        });
        if reload {
            self.analysis.projects = None;
            self.load(Load::Root);
        }
    }
    pub fn projects_view(&mut self, ui: &mut Ui<'_>) {
        let Some(projects) = &self.analysis.projects else {
            return;
        };
        let mut path = None;
        ui.column().fill().p(18).gap(10).children(|ui| {
            ui.heading("项目占用排行");
            ui.text("全卷依赖与构建产物按直接父路径去重汇总，最多 100 项。≥ 表示已知下限。")
                .muted();
            if projects.is_empty() {
                ui.text("快照没有可汇总的项目目录。");
            }
            let size = |row: &serde_json::Value| row["bytes"].as_str()?.parse::<f64>().ok();
            let peak = projects.first().and_then(size).unwrap_or(0.).max(1.);
            ui.list(projects.len())
                .fill()
                .row_height(44.)
                .show(|ui, i| {
                    let row = &projects[i];
                    let p = row["path"].as_str().unwrap_or("--");
                    ui.row().fill().gap(14).children(|ui| {
                        ui.text(i + 1).w(32).muted();
                        ui.text(p).w_fill().truncate().tooltip(p);
                        ui.progress(size(row).unwrap_or(0.) / peak).w(108);
                        ui.text(format!("{} 项", row["count"])).w(70);
                        ui.text(format!(
                            "{}{}",
                            if row["incomplete"] == true {
                                "≥ "
                            } else {
                                ""
                            },
                            amount(row["bytes"].as_str(), &self.prefs.unit)
                        ))
                        .w(140);
                        if ui
                            .button("筛选路径")
                            .small()
                            .disabled(p.ends_with('…') || p.encode_utf16().count() > 256)
                            .clicked()
                        {
                            path = Some(p.to_owned());
                        }
                    });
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
