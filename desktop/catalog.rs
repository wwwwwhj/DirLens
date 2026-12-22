use crate::{
    Lens, Task, Work,
    theme::{self, Palette},
    zh::*,
};
use cpui::{IconName as Icon, Ui};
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
pub fn from_summary(svc: &Service, mut summary: db::Summary) -> Result<CatalogView> {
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
        let p = Palette::of(&t);
        let mut open = None;
        let u = &self.prefs.unit;
        let mut refresh = false;
        ui.column().fill().p(20).gap(12).bg(p.canvas).children(|ui| {
            let Some(c) = &mut self.space.groups else {
                ui.heading("按软件");
                if self.pending {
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
                                ui.text("正在汇总软件占用…").muted();
                            });
                            ui.skeleton().h(18);
                            ui.skeleton().h(18).w(320);
                        });
                } else if !self
                    .snap
                    .as_ref()
                    .is_some_and(|s| s.require_current().is_ok())
                {
                    ui.empty("按软件")
                        .icon(Icon::HardDrive)
                        .description("请先点击顶栏「采集快照」采集当前卷。");
                } else if ui.button("重新加载").primary().clicked() {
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
                    .icon(Icon::Search)
                    .placeholder("名称或发布者")
                    .w_fill()
                    .max_length(180);
                refresh = ui.button("刷新登记").icon(Icon::Refresh).small().clicked();
            });
            if c.catalog.incomplete {
                ui.alert("当前安装清单不完整，登记情况请人工核实。").danger();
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
                    "已登记 {} 条 · {} · 同名软件可能属于不同版本",
                    records.len(),
                    date(Some(c.catalog.observed as i64))
                ))
                .text_sm()
                .muted();
                for note in &c.catalog.limitations {
                    ui.text(note).text_sm().muted();
                }
                ui.column()
                    .fill()
                    .bg(p.card)
                    .bordered()
                    .shadow_sm()
                    .rounded(10)
                    .p(8)
                    .children(|ui| {
                        let area = ui.list(records.len())
                            .fill()
                            .row_height(66.)
                            .scroll_smooth()
                            .show(|ui, i| {
                                let r = records[i];
                                let link = ownership::identity(&r.id, &r.name)
                                    .and_then(|(key, _)| c.groups.iter().find(|g| g.0 == key));
                                let bg = if i % 2 == 1 { p.grid_alt } else { p.card };
                                ui.row()
                                    .fill()
                                    .rounded(6)
                                    .bg(bg)
                                    .hover(|s| s.bg(bg.mix(t.accent, 0.06)))
                                    .px(12)
                                    .gap(10)
                                    .children(|ui| {
                                        ui.column().w_fill().gap(4).children(|ui| {
                                            ui.text(&r.name)
                                                .w_fill()
                                                .truncate()
                                                .font_semibold()
                                                .tooltip(&r.name);
                                            let desc = format!(
                                                "{} · {} · {}",
                                                r.publisher.as_deref().unwrap_or("未知发布者"),
                                                r.sources.join("、"),
                                                r.installation.as_deref().unwrap_or("未提供安装路径")
                                            );
                                            ui.text(&desc)
                                                .text_sm()
                                                .w_fill()
                                                .truncate()
                                                .muted()
                                                .tooltip(&desc);
                                        });
                                        ui.text(r.version.as_deref().unwrap_or("--"))
                                            .text_sm()
                                            .tabular_nums(true)
                                            .w(120)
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
                        self.scroll.track(area);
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
                ui.text(format!("{} 个软件分组 · 嵌套目录已去重", rows.len()))
                    .text_sm()
                    .muted()
                    .w_fill();
                ui.text(if volume {
                    "占磁盘已用"
                } else {
                    "占已统计软件合计"
                })
                .text_sm()
                .muted();
                ui.select(
                    &mut c.order,
                    &[(0, "按占用排序"), (1, "按目录数排序"), (2, "待核对优先")],
                )
                .small()
                .w(140);
            });
            match c.order {
                1 => rows.sort_by_key(|(_, g)| std::cmp::Reverse(g.2)),
                2 => rows.sort_by_key(|(_, g)| !c.review.contains(&g.0)),
                _ => {}
            }
            if rows.is_empty() {
                ui.empty("未找到匹配的软件")
                    .icon(Icon::Search)
                    .description("尝试清空搜索关键词或切换归属筛选。");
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
            ui.row().fill().gap(14).children(|ui| {
                ui.column()
                    .fill()
                    .bg(p.card)
                    .bordered()
                    .shadow_sm()
                    .rounded(10)
                    .p(8)
                    .children(|ui| {
                        let area = ui.list(rows.len())
                            .fill()
                            .row_height(46.)
                            .scroll_smooth()
                            .show(|ui, i| {
                                let (idx, g) = rows[i];
                                let selected = c.selected == idx;
                                let bg = if selected {
                                    p.selected_bg
                                } else if i % 2 == 1 {
                                    p.grid_alt
                                } else {
                                    p.card
                                };
                                let (_, r) = ui
                                    .row()
                                    .fill()
                                    .px(12)
                                    .gap(12)
                                    .rounded(7)
                                    .bg(bg)
                                    .when(selected, |s| s.border(1, p.selected_border))
                                    .hover(|s| {
                                        s.bg(if selected {
                                            bg
                                        } else {
                                            bg.mix(t.accent, 0.06)
                                        })
                                    })
                                    .children_with_response(|ui| {
                                        ui.text(&g.1)
                                            .when(selected, |s| s.font_medium())
                                            .w_fill()
                                            .truncate()
                                            .tooltip(&g.1);
                                        if c.review.contains(&g.0) {
                                            theme::pill(ui, "待核对", p.suspect);
                                        }
                                        if w > 980. && total > 0. && g.3.is_some() {
                                            let ratio = (value(&g.3) / total).clamp(0., 1.);
                                            theme::meter_bar(
                                                ui,
                                                ("cat", idx),
                                                ratio,
                                                72.into(),
                                                5.,
                                                theme::MeterKind::Relative,
                                            );
                                            ui.row().w(50).justify_end().children(|ui| {
                                                ui.text(theme::short_pct(ratio))
                                                    .text_sm()
                                                    .tabular_nums(true)
                                                    .muted();
                                            });
                                        }
                                        ui.text(format!("{} 项", g.2))
                                            .text_sm()
                                            .tabular_nums(true)
                                            .muted()
                                            .w(66);
                                        ui.row().w(100).justify_end().children(|ui| {
                                            ui.text(amount(g.3.as_deref(), u))
                                                .tabular_nums(true)
                                                .font_medium();
                                        });
                                    });
                                if r.clicked() {
                                    c.selected = idx;
                                }
                            });
                        self.scroll.track(area);
                    });
                let (key, name, n, size) = &c.groups[c.selected];
                let (_, area) = ui.scroll()
                    .w((w * 0.30).clamp(272., 392.))
                    .h_fill()
                    .p(18)
                    .rounded(10)
                    .bordered()
                    .shadow_sm()
                    .bg(p.card)
                    .gap(12)
                    .children_with_response(|ui| {
                        ui.heading(name);
                        ui.text(amount(size.as_deref(), u))
                            .text_size(24)
                            .font_semibold()
                            .tabular_nums(true)
                            .text_color(p.accent_fg);
                        ui.text(if c.inferred.contains(key) {
                            "仅路径推断，需核实"
                        } else {
                            "快照中的软件归属"
                        })
                        .text_sm()
                        .muted();
                        if let Some(v) = c.versions.get(key) {
                            theme::pill(ui, format!("已登记 {}", v.join("、")), p.safe);
                        } else {
                            theme::pill(ui, "未匹配到当前登记", p.neutral);
                        }
                        if ui
                            .button(format!("查看 {n} 个目录"))
                            .icon(Icon::FolderOpen)
                            .primary()
                            .clicked()
                        {
                            open = Some((key.clone(), name.clone(), None));
                        }
                        ui.separator();
                        ui.text("按用途查看").font_semibold();
                        if let Some(parts) = c.usage.get(key) {
                            for (tag, count, bytes) in parts {
                                if let Some(&(purpose, label)) = PURPOSE.iter().find(|(p, _)| {
                                    serde_json::to_value(p).is_ok_and(|v| v == tag.as_str())
                                }) && ui
                                    .button(format!(
                                        "{label} · {count} 项    {}",
                                        amount(bytes.as_deref(), u)
                                    ))
                                    .w_fill()
                                    .clicked()
                                {
                                    open = Some((key.clone(), name.clone(), Some(purpose)));
                                }
                            }
                        }
                    });
                self.scroll.track(area);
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
