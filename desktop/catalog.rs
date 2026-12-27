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

fn purpose(tag: &str) -> Option<Purpose> {
    Purpose::deserialize(StrDeserializer::<serde_json::Error>::new(tag)).ok()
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
        .filter(|id| {
            !catalog.incomplete && indices.contains_key(id.as_str()) && !versions.contains_key(*id)
        })
        .cloned()
        .collect();
    Ok(CatalogView {
        total: summary.group_bytes.iter().map(|g| value(&g.3)).sum(),
        inferred: summary
            .path_only
            .iter()
            .filter(|id| indices.contains_key(id.as_str()))
            .cloned()
            .collect(),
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
                ui.row().w_fill().gap(12).children(|ui| {
                    ui.row().disabled(blocked).children(|ui| {
                        if ui.with_theme(theme::navigation(t), |ui| {
                            ui.segmented(&mut self.analysis.software_mode)
                                .children(|g| {
                                    g.item(Mode::Ranking, "占用排行");
                                    g.item(Mode::Installed, "安装登记");
                                    g.item(Mode::Changes, "登记变化");
                                })
                        }) {
                            ui.clear_focus();
                            self.notice.clear();
                            if self.analysis.software_mode == Mode::Changes {
                                self.load_changes();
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
                            .ghost()
                            .tooltip("更新安装登记，保留当前快照和筛选")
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
        let mut changed = false;
        ui.row().w_fill().gap(14).children(|ui| {
            changed = ui
                .text_input(&mut f.term)
                .icon(Icon::Search)
                .placeholder("搜索软件名称")
                .max_length(180)
                .w((w * 0.26).clamp(180., 340.))
                .changed();
            if f.inferred_only || (!c.inferred.is_empty() && c.inferred.len() < groups.len()) {
                changed |= ui
                    .checkbox(&mut f.inferred_only, "仅路径推断")
                    .tooltip("只看根据路径推断归属的软件")
                    .changed();
            }
            ui.spacer();
            let orders = [(0, "按占用排序"), (1, "按目录数排序"), (2, "待核对优先")];
            let choices = if c.review.is_empty() {
                if f.order == 2 {
                    f.order = 0;
                }
                &orders[..2]
            } else {
                &orders[..]
            };
            changed |= ui.select(&mut f.order, choices).w(144).changed();
        });
        if changed {
            c.rows = None;
        }
        let rows = c.rows.get_or_insert_with(|| {
            let q = f.term.trim().to_lowercase();
            // 默认沿用快照的占用顺序，切换登记页面不影响筛选结果。
            let mut ids: Vec<_> = groups
                .iter()
                .enumerate()
                .filter(|(_, g)| {
                    (!f.inferred_only || c.inferred.contains(&g.0))
                        && (q.is_empty() || g.1.to_lowercase().contains(&q))
                })
                .map(|(idx, _)| idx)
                .collect();
            match f.order {
                1 => ids.sort_by_key(|&i| Reverse(groups[i].2)),
                2 => ids.sort_by_key(|&i| !c.review.contains(&groups[i].0)),
                _ => {}
            }
            if let Some(&first) = ids.first()
                && !ids.contains(&f.selected)
            {
                f.selected = first;
            }
            ids
        });
        if rows.is_empty() {
            ui.empty("未找到匹配的软件")
                .icon(Icon::Search)
                .description(if groups.is_empty() {
                    "快照中没有可归属到软件的目录。可在「安装登记」中查询当前记录。"
                } else if f.inferred_only {
                    "试试其他软件名称或取消「仅路径推断」。"
                } else {
                    "试试其他软件名称或清空搜索。"
                });
            return;
        }
        let share = if volume {
            "占磁盘已用"
        } else {
            "占已知软件用量"
        };
        let meter_w = (w * 0.18).clamp(108., 260.);
        ui.row().fill().gap(14).children(|ui| {
            ui.column()
                .fill()
                .bg(p.card)
                .bordered()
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
                            ui.text(format!("软件名称 · {} 组", rows.len()))
                                .w_fill()
                                .tooltip("单击查看用途，双击查看全部关联目录");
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
                        .row_height(46.)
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
                            let bg = p.card.mix(t.accent, 0.12 * active);
                            let (_, r) = ui
                                .row()
                                .fill()
                                .px(12)
                                .gap(12)
                                .rounded(7)
                                .bg(bg)
                                .when(selected, |s| s.border(1, p.selected_border))
                                .hover(|s| s.bg(if selected { bg } else { bg.mix(t.accent, 0.06) }))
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
                                        ui.text(count(g.2)).text_sm().tabular_nums(true).muted();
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
                    .bg(p.card)
                    .gap(if w < 980. { 8 } else { 12 })
                    .children_with_response(|ui| {
                        ui.row().w_fill().gap(8).children(|ui| {
                            crate::icons::software(ui, name, 28.);
                            ui.heading(name).w_fill().truncate().tooltip(name);
                        });
                        if let Some(v) = c.versions.get(key) {
                            let version = format!("已登记 {}", v.join("、"));
                            ui.text(version.trim_end())
                                .w_fill()
                                .truncate()
                                .tooltip(&version)
                                .text_sm()
                                .muted();
                        } else if c.review.contains(key) {
                            theme::pill(ui, "快照曾有登记，当前未匹配", p.suspect);
                        } else if c.catalog.incomplete {
                            ui.text("登记信息不完整").text_sm().muted();
                        } else {
                            ui.text("未匹配到当前登记").text_sm().muted();
                        }
                        ui.flow().w_fill().gap(10).children(|ui| {
                            ui.text(amount(size.as_deref(), u))
                                .text_size(26)
                                .font_semibold()
                                .tabular_nums(true);
                            if size.is_some() && total > 0. {
                                let pct = theme::short_pct(value(size) / total);
                                ui.text(format!("{share} {pct}"))
                                    .text_sm()
                                    .tabular_nums(true)
                                    .muted();
                            }
                        });
                        if c.inferred.contains(key) {
                            ui.text("仅根据路径推断归属，请核实。").text_sm().muted();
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
                            if parts.len() == 1 {
                                ui.text(format!(
                                    "目录用途　{}",
                                    label(PURPOSE, purpose(&parts[0].0).unwrap_or_default())
                                ));
                                return;
                            }
                            ui.text("目录用途").font_semibold();
                            ui.column().w_fill().gap(0).children(|ui| {
                                for (i, (tag, count, bytes)) in parts.iter().enumerate() {
                                    let parsed = purpose(tag);
                                    let title = label(PURPOSE, parsed.unwrap_or_default());
                                    if i > 0 {
                                        ui.separator();
                                    }
                                    let (more, row) = ui
                                        .row()
                                        .w_fill()
                                        .h(44)
                                        .gap(6)
                                        .when(parsed.is_some(), |s| s.hover(|h| h.bg(p.hover_bg)))
                                        .children_with_response(|ui| {
                                            ui.text(title).w_fill();
                                            ui.text(format!("{count} 个目录"))
                                                .w_fill()
                                                .text_sm()
                                                .muted();
                                            ui.row().w(86).justify_end().children(|ui| {
                                                ui.text(amount(bytes.as_deref(), u))
                                                    .tabular_nums(true);
                                            });
                                            parsed.is_some()
                                                && ui
                                                    .button("查看目录")
                                                    .small()
                                                    .ghost()
                                                    .icon(Icon::ChevronRight)
                                                    .icon_only()
                                                    .tooltip(format!("查看{title}目录"))
                                                    .clicked()
                                        });
                                    if row.hovered() && parsed.is_some() {
                                        ui.set_cursor(cpui::CursorIcon::Pointer);
                                    }
                                    if parsed.is_some() && (more || row.clicked()) {
                                        open = Some((key.clone(), name.clone(), parsed));
                                    }
                                }
                            });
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
