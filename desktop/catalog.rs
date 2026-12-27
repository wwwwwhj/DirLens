use crate::{
    Lens, Task, Work,
    theme::{self, Palette},
    zh::*,
};
use cpui::{IconName as Icon, Ui};
use dir_lens::{db, model::*, ownership, service::Service, software::Catalog};
use serde::{Deserialize, de::value::StrDeserializer};
use std::{
    cmp::Reverse,
    collections::{HashMap, HashSet},
    sync::Arc,
};

#[derive(Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum Mode {
    #[default]
    Ranking,
    Map,
    Installed,
    Changes,
}

#[derive(Default)]
pub struct Filters {
    term: String,
    publisher_or_name: String,
    inferred_only: bool,
    order: u8,
    selected: usize,
}

pub struct CatalogView {
    pub summary: Arc<db::Summary>,
    catalog: Arc<Catalog>,
    versions: HashMap<String, Vec<String>>,
    inferred: HashSet<String>,
    review: HashSet<String>,
    links: Vec<Option<usize>>,
    total: f64,
    rows: Option<Vec<usize>>,
    records: Option<Vec<usize>>,
}

fn value(bytes: &Option<String>) -> f64 {
    bytes.as_ref().and_then(|b| b.parse().ok()).unwrap_or(0.)
}

pub fn from_summary(svc: &Service, summary: Arc<db::Summary>) -> Result<CatalogView> {
    let catalog = svc.catalog()?;
    let indices: HashMap<_, _> = summary
        .group_bytes
        .iter()
        .enumerate()
        .map(|(i, g)| (g.0.as_str(), i))
        .collect();
    let mut versions = HashMap::<String, Vec<String>>::new();
    let mut links = Vec::with_capacity(catalog.records.len());
    for r in &catalog.records {
        let key = ownership::identity(&r.id, &r.name).map(|v| v.0);
        links.push(key.as_deref().and_then(|k| indices.get(k).copied()));
        if let Some(k) = key {
            let list = versions.entry(k).or_default();
            if let Some(v) = &r.version
                && !v.is_empty()
                && !list.contains(v)
            {
                list.push(v.clone());
            }
        }
    }
    let review = summary
        .snapshot_registered
        .iter()
        .filter(|id| !catalog.incomplete && !versions.contains_key(*id))
        .cloned()
        .collect();
    Ok(CatalogView {
        total: summary.group_bytes.iter().map(|g| value(&g.3)).sum(),
        inferred: summary.path_only.iter().cloned().collect(),
        summary,
        catalog,
        versions,
        review,
        links,
        rows: None,
        records: None,
    })
}

impl CatalogView {
    fn installed(
        &mut self,
        ui: &mut Ui<'_>,
        search: &mut String,
        scroll: &mut crate::view::WorkspaceScroll,
    ) -> Option<(String, String)> {
        let t = ui.theme();
        let p = Palette::of(&t);
        let mut open = None;
        let changed = ui
            .text_input(search)
            .icon(Icon::Search)
            .placeholder("搜索软件名称或发布者")
            .max_length(180)
            .w_fill()
            .changed();
        if changed {
            self.records = None;
        }
        let records = self.records.get_or_insert_with(|| {
            let q = search.trim().to_lowercase();
            self.catalog
                .records
                .iter()
                .enumerate()
                .filter(|(_, r)| {
                    q.is_empty()
                        || r.name.to_lowercase().contains(&q)
                        || r.publisher
                            .as_ref()
                            .is_some_and(|v| v.to_lowercase().contains(&q))
                })
                .map(|(i, _)| i)
                .collect()
        });
        ui.text(format!(
            "匹配 {} 条登记 · {} · 同名软件可能属于不同版本",
            records.len(),
            date(Some(self.catalog.observed as i64))
        ))
        .text_sm()
        .muted();
        for note in &self.catalog.limitations {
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
                if records.is_empty() {
                    ui.empty("没有匹配的安装登记")
                        .icon(Icon::Search)
                        .description("试试其他名称或发布者，或刷新登记。");
                    return;
                }
                let area = ui
                    .list(records.len())
                    .fill()
                    .row_height(66.)
                    .scroll_smooth()
                    .row_key(|i| records[i])
                    .show(|ui, i| {
                        let r = &self.catalog.records[records[i]];
                        let link = self.links[records[i]];
                        let bg = if i % 2 == 1 { p.grid_alt } else { p.card };
                        ui.row()
                            .fill()
                            .rounded(6)
                            .bg(bg)
                            .hover(|s| s.bg(bg.mix(t.accent, 0.06)))
                            .px(12)
                            .gap(10)
                            .children(|ui| {
                                crate::icons::software(ui, &r.name, 23.);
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
                                {
                                    open = link;
                                }
                            });
                    });
                if changed {
                    ui.set_scroll_offset(&area, 0.);
                }
                scroll.track(area);
            });
        open.map(|index| {
            let group = &self.summary.group_bytes[index];
            (group.0.clone(), group.1.clone())
        })
    }
}

impl Lens {
    pub fn catalog_view(&mut self, ui: &mut Ui<'_>, w: f32) {
        let t = ui.theme();
        let p = Palette::of(&t);
        let mut refresh = false;
        let blocked = self.busy();
        ui.column()
            .fill()
            .p(20)
            .gap(12)
            .bg(p.canvas)
            .children(|ui| {
                ui.row().w_fill().gap(18).children(|ui| {
                    ui.heading("软件占用");
                    ui.row().disabled(blocked).children(|ui| {
                        if ui.with_theme(theme::navigation(t), |ui| {
                            ui.segmented(&mut self.analysis.software_mode)
                                .children(|g| {
                                    g.item(Mode::Ranking, "占用排行");
                                    g.item(Mode::Map, "分布图");
                                    g.item(Mode::Installed, "安装登记");
                                    g.item(Mode::Changes, "登记变化");
                                })
                        }) {
                            ui.clear_focus();
                            self.notice.clear();
                            if self.analysis.software_mode == Mode::Changes {
                                self.load_changes();
                            }
                            if let Some(c) = &mut self.analysis.software {
                                c.rows = None;
                            }
                        }
                    });
                    ui.spacer();
                    if self.job.as_ref().is_some_and(|job| job.kind == "software") {
                        ui.spinner();
                        ui.text("正在刷新登记…").muted();
                    } else {
                        refresh = ui
                            .button("刷新登记")
                            .icon(Icon::Refresh)
                            .small()
                            .disabled(blocked || !self.current())
                            .clicked();
                    }
                });
                if !self.current() {
                    ui.empty("暂无当前卷快照")
                        .icon(Icon::HardDrive)
                        .description("请先点击顶栏「采集快照」采集当前卷。");
                    return;
                }
                let mode = self.analysis.software_mode;
                ui.key(mode, |ui| {
                    if self.analysis.software.is_some() {
                        ui.column().fill().gap(12).disabled(blocked).children(|ui| {
                            if mode == Mode::Changes {
                                self.residue_view(ui);
                            } else {
                                self.software_content(ui, w, mode);
                            }
                        });
                    } else if self.pending {
                        ui.row().gap(8).children(|ui| {
                            ui.spinner();
                            ui.text("正在汇总软件占用…").muted();
                        });
                        ui.skeleton().h(18);
                        ui.skeleton().h(18).w(320);
                    } else if ui.button("重新加载").primary().disabled(blocked).clicked() {
                        self.send(Work::Software);
                    }
                });
            });
        if refresh {
            self.task(Task::Catalog);
        }
    }

    fn software_content(&mut self, ui: &mut Ui<'_>, w: f32, mode: Mode) {
        let t = ui.theme();
        let p = Palette::of(&t);
        let mut open = None;
        let u = &self.prefs.unit;
        let Some(c) = &mut self.analysis.software else {
            return;
        };
        let f = &mut self.analysis.filters;
        if c.catalog.incomplete {
            ui.alert("当前安装清单不完整，登记情况请人工核实。")
                .warning();
        }
        if mode == Mode::Installed {
            if let Some((key, name)) = c.installed(ui, &mut f.publisher_or_name, &mut self.scroll) {
                self.open_group(key, name, None);
            }
            return;
        }
        let groups = &c.summary.group_bytes;
        let volume = self.prefs.percent_basis == dir_lens::settings::PercentBasis::Volume;
        let total = if volume {
            value(&c.summary.snapshot.volume_used_bytes)
        } else {
            c.total
        };
        let map = mode == Mode::Map;
        let mut changed = false;
        ui.row().w_fill().gap(14).children(|ui| {
            changed = ui
                .text_input(&mut f.term)
                .icon(Icon::Search)
                .placeholder("搜索软件名称")
                .max_length(180)
                .w((w * 0.26).clamp(180., 340.))
                .changed();
            changed |= ui.checkbox(&mut f.inferred_only, "仅路径推断").changed();
            if w > 1000. && !map {
                ui.text("嵌套目录已去重 · 双击查看关联目录")
                    .text_sm()
                    .muted();
            }
            ui.spacer();
            if !map
                && ui
                    .select(
                        &mut f.order,
                        &[(0, "按占用排序"), (1, "按目录数排序"), (2, "待核对优先")],
                    )
                    .w(144)
                    .changed()
            {
                changed = true;
            }
        });
        if changed {
            c.rows = None;
        }
        let rows = c.rows.get_or_insert_with(|| {
            let q = f.term.trim().to_lowercase();
            // 快照已按逻辑占用排序，矩形图找到 100 组后就不再匹配剩余名称。
            let limit = if map { 100 } else { groups.len() };
            let mut ids: Vec<_> = (0..groups.len())
                .filter(|&idx| {
                    let g = &groups[idx];
                    (!f.inferred_only || c.inferred.contains(&g.0))
                        && (q.is_empty() || g.1.to_lowercase().contains(&q))
                        && (!map || value(&g.3) > 0.)
                })
                .take(limit)
                .collect();
            if !map {
                match f.order {
                    1 => ids.sort_by_key(|&i| Reverse(groups[i].2)),
                    2 => ids.sort_by_key(|&i| !c.review.contains(&groups[i].0)),
                    _ => {}
                }
            }
            if let Some(&first) = ids.first()
                && !ids.contains(&f.selected)
            {
                f.selected = first;
            }
            ids
        });
        if rows.is_empty() {
            ui.empty(if map {
                "没有匹配的非零占用"
            } else {
                "未找到匹配的软件"
            })
            .icon(Icon::Search)
            .description("尝试清空搜索关键词或取消「仅路径推断」。");
            return;
        }
        let share = if volume {
            "占磁盘已用"
        } else {
            "占已知软件用量"
        };
        let meter_w = (w * 0.18).clamp(108., 260.);
        ui.row().fill().gap(14).children(|ui| {
            if map {
                let items: Vec<_> = rows
                    .iter()
                    .map(|&idx| {
                        let g = &groups[idx];
                        let weight = value(&g.3);
                        crate::charts::TreemapItem {
                            color_index: idx,
                            name: &g.1,
                            path: &g.1,
                            weight,
                            detail: amount(g.3.as_deref(), u),
                            pct: (total > 0.).then(|| weight / total),
                        }
                    })
                    .collect();
                ui.column().fill().gap(8).children(|ui| {
                    ui.text(format!("占用前 {} 组 · {share} · 双击查看目录", rows.len()))
                        .text_sm()
                        .muted();
                    let event = crate::charts::treemap_canvas(
                        ui,
                        "software_map",
                        &items,
                        rows.iter().position(|&i| i == f.selected),
                        true,
                        "单击选择软件",
                    );
                    if let Some(i) = event.clicked.or(event.double_clicked) {
                        f.selected = rows[i];
                        if event.double_clicked.is_some() {
                            let g = &groups[f.selected];
                            open = Some((g.0.clone(), g.1.clone(), None));
                        }
                    }
                });
            } else {
                ui.column()
                    .fill()
                    .bg(p.card)
                    .bordered()
                    .shadow_sm()
                    .rounded(10)
                    .p(8)
                    .children(|ui| {
                        ui.row()
                            .w_fill()
                            .px(12)
                            .gap(12)
                            .h(34)
                            .text_size(12)
                            .text_color(t.muted_foreground)
                            .children(|ui| {
                                ui.text(format!("软件名称 · {} 组", rows.len())).w_fill();
                                if w > 980. {
                                    ui.text(share).w(meter_w + 62.);
                                }
                                ui.row().w(66).justify_end().children(|ui| {
                                    ui.text("目录数");
                                });
                                ui.row().w(100).justify_end().children(|ui| {
                                    ui.text("逻辑占用").tooltip("嵌套目录已去重");
                                });
                            });
                        ui.separator();
                        let area = ui
                            .list(rows.len())
                            .fill()
                            .row_height(48.)
                            .scroll_smooth()
                            .row_key(|i| rows[i])
                            .show(|ui, i| {
                                let idx = rows[i];
                                let g = &groups[idx];
                                let selected = f.selected == idx;
                                let active = ui.animate_with(
                                    "selected",
                                    if selected { 1. } else { 0. },
                                    theme::motion_fast(),
                                );
                                let bg = if i % 2 == 1 { p.grid_alt } else { p.card };
                                let bg = bg.mix(t.accent, 0.12 * active);
                                let (_, r) = ui
                                    .row()
                                    .fill()
                                    .px(12)
                                    .gap(12)
                                    .rounded(7)
                                    .bg(bg)
                                    .when(selected, |s| s.border(1, p.selected_border))
                                    .hover(|s| {
                                        s.bg(if selected { bg } else { bg.mix(t.accent, 0.06) })
                                    })
                                    .children_with_response(|ui| {
                                        crate::icons::software(ui, &g.1, 22.);
                                        ui.text(&g.1)
                                            .when(selected, |s| s.font_semibold())
                                            .w_fill()
                                            .truncate()
                                            .tooltip(&g.1);
                                        if c.review.contains(&g.0) {
                                            theme::pill(ui, "待核对", p.suspect);
                                        }
                                        if w > 980. {
                                            let ratio = (total > 0. && g.3.is_some())
                                                .then(|| value(&g.3) / total);
                                            theme::meter_bar(
                                                ui,
                                                ("cat", idx),
                                                ratio.unwrap_or(0.),
                                                meter_w.into(),
                                                6.,
                                                theme::MeterKind::Relative,
                                            );
                                            ui.row().w(50).justify_end().children(|ui| {
                                                ui.text(
                                                    ratio
                                                        .map(theme::short_pct)
                                                        .unwrap_or_else(|| "--".into()),
                                                )
                                                .text_sm()
                                                .tabular_nums(true)
                                                .muted();
                                            });
                                        }
                                        ui.row().w(66).justify_end().children(|ui| {
                                            ui.text(count(g.2))
                                                .text_sm()
                                                .tabular_nums(true)
                                                .muted();
                                        });
                                        ui.row().w(100).justify_end().children(|ui| {
                                            ui.text(amount(g.3.as_deref(), u))
                                                .tabular_nums(true)
                                                .font_medium();
                                        });
                                    });
                                if r.hovered() {
                                    ui.set_cursor(cpui::CursorIcon::Pointer);
                                }
                                if r.clicked() || r.double_clicked() {
                                    f.selected = idx;
                                    if r.double_clicked() {
                                        open = Some((g.0.clone(), g.1.clone(), None));
                                    }
                                }
                            });
                        if changed {
                            ui.set_scroll_offset(&area, 0.);
                        }
                        self.scroll.track(area);
                    });
            }
            let (key, name, n, size) = &groups[f.selected];
            let enter = theme::reveal(ui, ("software", f.selected));
            ui.key(f.selected, |ui| {
                let (_, area) = ui
                    .scroll()
                    .w((w * 0.32).clamp(272., 424.))
                    .opacity(0.72 + 0.28 * enter)
                    .translate((1. - enter) * 5., 0.)
                    .h_fill()
                    .p(if w < 980. { 12 } else { 18 })
                    .rounded(10)
                    .bordered()
                    .shadow_sm()
                    .bg(p.card)
                    .gap(if w < 980. { 8 } else { 12 })
                    .children_with_response(|ui| {
                        ui.row().w_fill().gap(8).children(|ui| {
                            crate::icons::software(ui, name, 28.);
                            ui.heading(name).w_fill().truncate().tooltip(name);
                        });
                        ui.text(amount(size.as_deref(), u))
                            .text_size(24)
                            .font_semibold()
                            .tabular_nums(true)
                            .text_color(p.accent_fg);
                        if c.inferred.contains(key) {
                            ui.text("仅根据路径推断归属，请核实。").text_sm().muted();
                        } else if size.is_some() && total > 0. {
                            ui.text(format!("{share} {}", theme::short_pct(value(size) / total)))
                                .text_sm()
                                .tabular_nums(true)
                                .muted();
                        }
                        if let Some(v) = c.versions.get(key) {
                            let version = format!("已登记 {}", v.join("、"));
                            ui.text(version.trim_end())
                                .w_fill()
                                .truncate()
                                .tooltip(&version)
                                .text_sm()
                                .text_color(p.safe.1);
                        } else if c.review.contains(key) {
                            theme::pill(ui, "快照曾有登记，当前未匹配", p.suspect);
                        } else if c.catalog.incomplete {
                            theme::pill(ui, "登记信息不完整", p.neutral);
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
                        if let Some(parts) = c.summary.software_purposes.get(key)
                            && !parts.is_empty()
                        {
                            ui.separator();
                            ui.text(if parts.len() == 1 {
                                "目录用途"
                            } else {
                                "按用途查看"
                            })
                            .font_semibold();
                            for (tag, count, bytes) in parts {
                                let parsed =
                                    Purpose::deserialize(
                                        StrDeserializer::<serde_json::Error>::new(tag),
                                    )
                                    .ok();
                                let title = label(PURPOSE, parsed.unwrap_or_default());
                                ui.row().w_fill().gap(8).children(|ui| {
                                    if parts.len() == 1 || parsed.is_none() {
                                        ui.text(title);
                                        ui.spacer();
                                    } else if ui
                                        .button(format!("{title} · {count} 个目录"))
                                        .icon_end(Icon::ChevronRight)
                                        .small()
                                        .w_fill()
                                        .clicked()
                                    {
                                        open = Some((key.clone(), name.clone(), parsed));
                                    }
                                    ui.row().w(96).justify_end().children(|ui| {
                                        ui.text(amount(bytes.as_deref(), u)).tabular_nums(true);
                                    });
                                });
                            }
                        }
                    });
                self.scroll.track(area);
            });
        });
        if let Some((key, name, purpose)) = open {
            self.open_group(key, name, purpose);
        }
    }
}
