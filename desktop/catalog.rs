use crate::{Lens, Task, Work, zh::*};
use cpui::Ui;
use dir_lens::{db, model::*, ownership, service::Service, software::Catalog};
use std::{collections::HashMap, sync::Arc};

pub struct CatalogView {
    pub groups: Vec<(String, String, u32, Option<String>)>,
    pub catalog: Arc<Catalog>,
    versions: HashMap<String, Vec<String>>,
    inferred: Vec<String>,
    usage: HashMap<String, Vec<(String, u32, Option<String>)>>,
    term: String,
    mode: u8,
    selected: usize,
    order: u8,
    review: Vec<String>,
}
pub fn read(svc: &Service, snap: &Snapshot) -> Result<CatalogView> {
    let id = snap.id;
    let mut summary = svc.db.read(move |c| db::summary(c, id, true))?;
    summary
        .group_bytes
        .sort_by_key(|g| std::cmp::Reverse(g.3.as_deref().and_then(|b| b.parse::<u128>().ok())));
    let catalog = svc.catalog()?;
    for r in &catalog.records {
        if let Some((k, _)) = ownership::identity(&r.id, &r.name) {
            let versions = summary.registered.entry(k).or_default();
            if let Some(v) = &r.version
                && !v.is_empty()
                && !versions.contains(v)
            {
                versions.push(v.clone());
            }
        }
    }
    let review = summary
        .snapshot_registered
        .into_iter()
        .filter(|id| !catalog.incomplete && !summary.registered.contains_key(id))
        .collect();
    Ok(CatalogView {
        order: 0,
        review,
        groups: summary.group_bytes,
        catalog,
        versions: summary.registered,
        inferred: summary.path_only,
        usage: summary.software_purposes,
        term: String::new(),
        mode: 0,
        selected: 0,
    })
}
impl Lens {
    pub fn catalog_view(&mut self, ui: &mut Ui<'_>, w: f32) {
        let t = ui.theme();
        let mut open = None;
        let u = &self.prefs.unit;
        let mut refresh = false;
        ui.column().fill().p(18).gap(12).bg(t.muted).children(|ui| {
            let Some(c) = &mut self.space.groups else {
                ui.heading("按软件");
                if self.pending {
                    ui.text("正在汇总软件占用…");
                } else if !self
                    .snap
                    .as_ref()
                    .is_some_and(|s| s.require_current().is_ok())
                {
                    ui.text("请先采集当前卷。");
                } else if ui.button("重新加载").clicked() {
                    refresh = true;
                }
                return;
            };
            ui.row().w_fill().gap(10).children(|ui| {
                ui.heading("按软件");
                ui.segmented(&mut c.mode).children(|g| {
                    g.item(0, "全部归属");
                    g.item(1, "仅路径推断");
                    g.item(2, "安装登记");
                });
                ui.text_input(&mut c.term)
                    .placeholder("名称或发布者")
                    .w_fill()
                    .max_length(180);
                refresh = ui.button("刷新登记").clicked();
            });
            if c.catalog.incomplete {
                ui.text("当前安装清单不完整，登记情况请人工核实。")
                    .text_color(t.danger);
            }
            let q = c.term.trim().to_lowercase();
            if c.mode == 2 {
                let records: Vec<_> = c
                    .catalog
                    .records
                    .iter()
                    .filter(|r| {
                        q.is_empty()
                            || r.name.to_lowercase().contains(&q)
                            || r.publisher
                                .as_ref()
                                .is_some_and(|v| v.to_lowercase().contains(&q))
                    })
                    .collect();
                ui.text(format!(
                    "已登记 {} 条  ·  {}  ·  同名软件可能属于不同版本",
                    records.len(),
                    date(Some(c.catalog.observed as i64))
                ))
                .muted();
                for note in &c.catalog.limitations {
                    ui.text(note).muted();
                }
                ui.list(records.len()).fill().row_height(68.).show(|ui, i| {
                    let r = records[i];
                    let link = ownership::identity(&r.id, &r.name)
                        .and_then(|(key, _)| c.groups.iter().find(|g| g.0 == key));
                    ui.row()
                        .fill()
                        .bg(t.background)
                        .px(16)
                        .gap(10)
                        .children(|ui| {
                            ui.column().w_fill().gap(4).children(|ui| {
                                ui.text(&r.name)
                                    .w_fill()
                                    .truncate()
                                    .font_semibold()
                                    .tooltip(&r.name);
                                let desc = format!(
                                    "{}   ·   {}   ·   {}",
                                    r.publisher.as_deref().unwrap_or("未知发布者"),
                                    r.sources.join("、"),
                                    r.installation.as_deref().unwrap_or("未提供安装路径")
                                );
                                ui.text(&desc).w_fill().truncate().muted().tooltip(&desc);
                            });
                            ui.text(r.version.as_deref().unwrap_or("--"))
                                .w(128)
                                .truncate();
                            if ui
                                .button("查看目录")
                                .small()
                                .disabled(link.is_none())
                                .clicked()
                                && let Some(g) = link
                            {
                                open = Some((g.0.clone(), g.1.clone(), None));
                            }
                        });
                });
                return;
            }
            let mut rows: Vec<_> = c
                .groups
                .iter()
                .enumerate()
                .filter(|(_, g)| {
                    (q.is_empty() || g.1.to_lowercase().contains(&q))
                        && (c.mode == 0 || c.inferred.contains(&g.0))
                })
                .collect();
            let volume = self.prefs.percent_basis == dir_lens::settings::PercentBasis::Volume;
            ui.row().w_fill().gap(10).children(|ui| {
                ui.text(format!("{} 个软件分组  ·  嵌套目录已去重", rows.len()))
                    .muted()
                    .w_fill();
                ui.text(if volume {
                    "占磁盘已用"
                } else {
                    "占已统计软件合计"
                })
                .muted();
                ui.select(
                    &mut c.order,
                    &[(0, "按占用排序"), (1, "按目录数排序"), (2, "待核对优先")],
                )
                .small()
                .w(144);
            });
            match c.order {
                1 => rows.sort_by_key(|(_, g)| std::cmp::Reverse(g.2)),
                2 => rows.sort_by_key(|(_, g)| !c.review.contains(&g.0)),
                _ => {}
            }
            if rows.is_empty() {
                ui.text("未找到匹配的软件。");
                return;
            }
            if !rows.iter().any(|(i, _)| *i == c.selected) {
                c.selected = rows[0].0;
            }
            let value =
                |n: &Option<String>| n.as_ref().and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.);
            let total = if volume {
                self.snap
                    .as_ref()
                    .map_or(0., |s| value(&s.volume_used_bytes))
            } else {
                c.groups.iter().map(|g| value(&g.3)).sum()
            };
            ui.row().fill().gap(12).children(|ui| {
                ui.list(rows.len()).fill().row_height(48.).show(|ui, i| {
                    let (idx, g) = rows[i];
                    let bg = if c.selected == idx {
                        t.background.mix(t.accent, 0.15)
                    } else {
                        t.background
                    };
                    let (_, r) = ui
                        .row()
                        .fill()
                        .px(12)
                        .gap(12)
                        .bg(bg)
                        .hover(|s| s.bg(bg.mix(t.accent, 0.08)))
                        .children_with_response(|ui| {
                            ui.text(&g.1).w_fill().truncate().tooltip(&g.1);
                            if c.review.contains(&g.0) {
                                ui.badge("待核对");
                            }
                            if w > 980. && total > 0. && g.3.is_some() {
                                let ratio = value(&g.3) / total;
                                ui.progress(ratio.min(1.)).w(72);
                                ui.text(format!("{:.1}%", ratio * 100.)).w(55).muted();
                            }
                            ui.text(format!("{} 项", g.2)).muted().w(70);
                            ui.text(amount(g.3.as_deref(), u)).w(105).tabular_nums(true);
                        });
                    if r.clicked() {
                        c.selected = idx;
                    }
                });
                let (key, name, n, size) = &c.groups[c.selected];
                ui.scroll()
                    .w((w * 0.30).clamp(268., 390.))
                    .h_fill()
                    .p(18)
                    .rounded_md()
                    .bg(t.background)
                    .gap(12)
                    .children(|ui| {
                        ui.heading(name);
                        ui.text(amount(size.as_deref(), u))
                            .text_size(23)
                            .font_semibold()
                            .text_color(t.accent);
                        ui.text(if c.inferred.contains(key) {
                            "仅路径推断，需核实"
                        } else {
                            "快照中的软件归属"
                        })
                        .muted();
                        if let Some(v) = c.versions.get(key) {
                            ui.text(format!("已登记  {}", v.join("、")));
                        } else {
                            ui.text("未匹配到当前登记").muted();
                        }
                        if ui.button(format!("查看 {n} 个目录")).primary().clicked() {
                            open = Some((key.clone(), name.clone(), None));
                        }
                        ui.separator();
                        ui.text("按用途查看").font_semibold();
                        if let Some(parts) = c.usage.get(key) {
                            for (tag, count, bytes) in parts {
                                if let Some(&(purpose, label)) = PURPOSE.iter().find(|(p, _)| {
                                    serde_json::to_value(p).is_ok_and(|v| v == tag.as_str())
                                }) {
                                    if ui
                                        .button(format!(
                                            "{label}  ·  {count} 项    {}",
                                            amount(bytes.as_deref(), u)
                                        ))
                                        .w_fill()
                                        .clicked()
                                    {
                                        open = Some((key.clone(), name.clone(), Some(purpose)));
                                    }
                                }
                            }
                        }
                    });
            });
        });
        if let Some((key, name, purpose)) = open {
            self.open_group(key, name, purpose);
        } else if refresh {
            if self.space.groups.is_none() {
                self.send(Work::Software);
            } else {
                self.task(Task::Catalog);
            }
        }
    }
}
