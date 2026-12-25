use crate::{
    Lens, Tab, Work,
    charts::TreemapItem,
    theme::{self, Palette},
    tree::Load,
    zh::*,
};
use cpui::{IconName as Icon, Rect, Sizing, Tone, Ui};
use dir_lens::{
    db::{Page, duplicates},
    insights::StorageInsights,
    model::LargeFileItem,
    settings::Unit,
};
use std::{sync::{Arc, atomic::Ordering::Relaxed}, time::Instant};

#[derive(Default)]
pub struct Space {
    pub map: Option<Page>,
    pub groups: Option<Box<crate::catalog::CatalogView>>,
    pub trend: Option<(String, Vec<(String, Option<String>)>)>,
    files: FileFilters,
    map_groups: bool,
    pub large: Option<Vec<LargeFileItem>>,
    pub duplicates: Duplicates,
    pub insights: Option<Box<StorageInsights>>,
    pub mode: u8,
    trail: Vec<(i64, String)>,
    selected: usize,
}

pub(crate) fn split(items: &[(usize, f64)], rect: Rect, draw: &mut impl FnMut(usize, Rect)) {
    if items.len() == 1 {
        draw(items[0].0, rect);
        return;
    }
    if items.is_empty() {
        return;
    }
    // 沿长边划分接近一半的权重，减少细长区块。
    let total: f64 = items.iter().map(|x| x.1).sum();
    let mut part = items[0].1;
    let mut n = 1;
    while n + 1 < items.len() && part + items[n].1 / 2. < total / 2. {
        part += items[n].1;
        n += 1;
    }
    let fraction = (part / total) as f32;
    let (mut a, mut b) = (rect, rect);
    if rect.w >= rect.h {
        a.w *= fraction;
        b.x += a.w;
        b.w -= a.w;
    } else {
        a.h *= fraction;
        b.y += a.h;
        b.h -= a.h;
    }
    split(&items[..n], a, draw);
    split(&items[n..], b, draw);
}

impl Lens {
    pub fn space_request(&mut self, force: bool) {
        let s = &mut self.space;
        let work = match s.mode {
            0 if force || s.map.is_none() => {
                s.map = None;
                s.selected = 0;
                Work::Map(s.trail.last().map(|v| v.0))
            }
            1 if force || s.large.is_none() => {
                s.large = None;
                s.files.group = None;
                Work::Large
            }
            2 if force || s.groups.is_none() => {
                s.groups = None;
                Work::Software
            }
            3 if force || s.insights.is_none() => {
                s.insights = None;
                Work::Insights
            }
            4 if force => {
                let d = &mut s.duplicates;
                let progress = Arc::new(duplicates::Progress::default());
                d.last_read = (Instant::now(), 0);
                d.speed = 0;
                d.progress = Some(progress.clone());
                d.report = None;
                d.selected = 0;
                Work::Duplicates(d.minimum, progress)
            }
            _ => return,
        };
        self.notice.clear();
        self.send(work);
    }

    pub fn space_view(&mut self, ui: &mut Ui<'_>, w: f32) {
        let t = ui.theme();
        let p = Palette::of(&t);
        let Some(snap) = self.snap.as_ref().filter(|s| s.require_current().is_ok()) else {
            ui.empty("空间分析")
                .icon(Icon::HardDrive)
                .description("请点击顶栏「采集快照」采集当前盘的完整快照。");
            return;
        };
        let s = &mut self.space;
        let u = &self.prefs.unit;
        let mut force = false;
        let mut switch = false;
        let mut focus = None;
        let mut group = None;
        let mut path = None;
        let mut trend = None;
        let mut copied_msg = None;
        ui.column().fill().p(20).gap(12).bg(p.canvas).children(|ui| {
            ui.row().w_fill().gap(12).children(|ui| {
                ui.heading("空间分析");
                ui.spacer();
                ui.row().disabled(self.pending).children(|ui| {
                    switch = ui.segmented(&mut s.mode).children(|g| {
                        g.item(0, "目录分布");
                        g.item(1, "大文件");
                        g.item(2, "软件占用");
                        g.item(3, "空间洞察");
                        g.item(4, "重复文件");
                    });
                });
                if s.mode != 4 {
                    force = ui
                        .button("刷新分析")
                        .icon(Icon::Refresh)
                        .small()
                        .disabled(self.pending)
                        .clicked();
                }
            });
            let used = snap.volume_used_bytes.as_deref();
            let total = snap.volume_total_bytes.as_deref();
            ui.column()
                .w_fill()
                .p(16)
                .gap(10)
                .rounded(10)
                .bordered()
                .shadow_sm()
                .bg(p.card)
                .children(|ui| {
                    let number = |n: Option<&str>| n?.parse::<f64>().ok();
                    let ratio = number(used)
                        .zip(number(total))
                        .filter(|(_, b)| *b > 0.)
                        .map(|(a, b)| (a / b).clamp(0., 1.));
                    ui.row().w_fill().gap(14).children(|ui| {
                        ui.text(format!("{}  已用 {}", snap.scope, amount(used, u)))
                            .text_size(17)
                            .font_semibold()
                            .tabular_nums(true);
                        ui.text(format!("共 {}", amount(total, u)))
                            .tabular_nums(true)
                            .muted();
                        if self.history.list.update_count(snap.id) > 0 {
                            ui.text(format!("整盘采集于 {}", date(Some(snap.started as i64)))).text_sm().muted();
                        }
                        if let Some(r) = ratio {
                            theme::pill(
                                ui,
                                theme::short_pct(r),
                                if r >= 0.90 {
                                    p.danger
                                } else if r >= 0.75 {
                                    p.suspect
                                } else {
                                    (p.selected_bg, p.accent_fg)
                                },
                            );
                        }
                        ui.spacer();
                        ui.text(format!(
                            "{} 个目录 · {} 个缺少大小",
                            count(snap.count),
                            count(snap.missing_size_count)
                        ))
                        .text_sm()
                        .tabular_nums(true)
                        .muted();
                    });
                    if let Some(r) = ratio {
                        theme::meter_bar(ui, "space_vol", r, Sizing::FILL, 7., theme::MeterKind::Drive);
                    }
                });
            if self.pending {
                if let Some(progress) = &s.duplicates.progress {
                    let total = progress.bytes_read.load(Relaxed);
                    let (at, previous) = s.duplicates.last_read;
                    let elapsed = at.elapsed().as_secs_f64();
                    if elapsed >= 0.8 {
                        s.duplicates.speed = (total.saturating_sub(previous) as f64 / elapsed) as u64;
                        s.duplicates.last_read = (Instant::now(), total);
                    }
                    ui.row().w_fill().gap(10).children(|ui| {
                        ui.spinner();
                        let n = progress.examined.load(Relaxed);
                        if let Some(&(started, base, planned)) = progress.verifying.get() {
                            let done = total.saturating_sub(base);
                            let seconds = started.elapsed().as_secs_f64();
                            ui.text(format!("完整核验 · {:.1}%", done as f64 * 100. / planned as f64));
                            if seconds >= 1. && done > 0 {
                                let left = (planned.saturating_sub(done) as f64 * seconds / done as f64).ceil() as u64;
                                ui.text(format!("预计剩余 {}分{}秒", left / 60, left % 60)).muted();
                            }
                        } else if n == 0 {
                            ui.text("正在从快照筛选同大小文件…");
                        } else {
                            ui.text(format!("采样与缓存检查 · 已处理 {n} 项"));
                        }
                        ui.spacer();
                        let cancelling = progress.cancelled();
                        if ui.button(if cancelling { "取消中…" } else { "取消查找" })
                            .disabled(cancelling).clicked()
                        {
                            progress.cancel();
                        }
                    });
                    ui.row().w_fill().gap(16).children(|ui| {
                        let rate = bytes(Some(&s.duplicates.speed.to_string()));
                        let read = amount(Some(&total.to_string()), u);
                        ui.text(format!("已读取 {read} · {rate}/s")).tabular_nums(true).muted();
                        ui.text(format!("复用缓存 {} 项", progress.cache_hits.load(Relaxed))).muted();
                    });
                    ui.request_repaint_after(std::time::Duration::from_millis(150));
                    return;
                }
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
                            ui.text("正在后台分析…").muted();
                        });
                        ui.skeleton().h(20);
                        ui.skeleton().h(20).w(420);
                        ui.skeleton().h(20).w(300);
                    });
                return;
            }
            if !self.notice.is_empty() {
                ui.alert(&self.notice).danger();
            }
            match s.mode {
                0 => {
                    ui.row().w_fill().gap(8).children(|ui| {
                        if ui
                            .button("上一级")
                            .icon(Icon::ChevronLeft)
                            .small()
                            .disabled(s.trail.is_empty())
                            .clicked()
                        {
                            s.trail.pop();
                            s.trend = None;
                            force = true;
                        }
                        ui.text(s.trail.last().map_or(&snap.scope, |v| &v.1))
                            .font_medium()
                            .w_fill()
                            .truncate();
                        if let Some(d) = s.map.as_ref().and_then(|p| p.rows.get(s.selected))
                            && ui.button("同路径历史").small().clicked()
                        {
                            if s.trend.as_ref().is_some_and(|v| v.0 == d.path) {
                                s.trend = None;
                            } else {
                                trend = Some(d.path.clone());
                            }
                        }
                        if w > 980. {
                            ui.text("本层前 100 个子目录 · 双击区块进入下一级")
                                .text_sm()
                                .muted();
                        }
                    });
                    let Some(map) = &s.map else { return };
                    let rows = &map.rows;
                    if let Some((name, points)) = &s.trend
                        && rows.get(s.selected).is_some_and(|r| &r.path == name)
                    {
                        crate::charts::trend(ui, points, u, &mut self.scroll);
                    }
                    let sum_pos: f64 = rows
                        .iter()
                        .filter_map(|d| d.bytes.as_ref()?.parse::<f64>().ok())
                        .filter(|n| *n > 0.)
                        .sum();
                    let items: Vec<TreemapItem<'_>> = rows
                        .iter()
                        .map(|d| {
                            let weight = d
                                .bytes
                                .as_ref()
                                .and_then(|v| v.parse::<f64>().ok())
                                .filter(|n| *n > 0.)
                                .unwrap_or(0.);
                            let detail = format!(
                                "{}{}",
                                if d.size_state == "partial" { "≥ " } else { "" },
                                amount(d.bytes.as_deref(), u)
                            );
                            TreemapItem {
                                name: &d.name,
                                path: &d.path,
                                weight,
                                detail,
                                pct: (sum_pos > 0. && weight > 0.).then_some(weight / sum_pos),
                            }
                        })
                        .collect();
                    ui.row().fill().gap(14).children(|ui| {
                        ui.column().fill().gap(8).children(|ui| {
                            let ev = crate::charts::treemap_canvas(
                                ui,
                                "space_tm",
                                &items,
                                Some(s.selected),
                                true,
                                "悬停查看详情 · 单击选中 · 双击进入子目录",
                            );
                            if let Some(i) = ev.double_clicked {
                                s.selected = i;
                                if let Some(d) = rows.get(i).filter(|d| d.has_children) {
                                    s.trail.push((d.id, d.path.clone()));
                                    s.trend = None;
                                    force = true;
                                }
                            } else if let Some(i) = ev.clicked {
                                s.selected = i;
                            }
                        });
                        ui.column()
                            .w((w * 0.31).clamp(280., 408.))
                            .h_fill()
                            .p(14)
                            .gap(10)
                            .bg(p.card)
                            .bordered()
                            .shadow_sm()
                            .rounded(10)
                            .children(|ui| {
                                ui.text("按逻辑占用排序").font_semibold();
                                let mut top_hover: Option<String> = None;
                                let area = ui.list(rows.len())
                                    .fill()
                                    .row_height(36.)
                                    .scroll_smooth()
                                    .row_key(|i| rows[i].id)
                                    .show(|ui, i| {
                                        let d = &rows[i];
                                        let active = i == s.selected;
                                        let bg = if active { p.selected_bg } else { p.card };
                                        let (name_clicked, r) = ui
                                            .row()
                                            .fill()
                                            .px(8)
                                            .rounded(6)
                                            .bg(bg)
                                            .hover(|st| {
                                                st.bg(if active {
                                                    bg
                                                } else {
                                                    bg.mix(t.accent, 0.06)
                                                })
                                            })
                                            .gap(8)
                                            .children_with_response(|ui| {
                                                theme::swatch(ui, p.treemap_swatch(i), 9.);
                                                let hit = ui
                                                    .stack()
                                                    .w_fill()
                                                    .h_fill()
                                                    .children(|ui| {
                                                        ui.row().fill().children(|ui| {
                                                            ui.text(&d.name)
                                                                .w_fill()
                                                                .when(active, |st| {
                                                                    st.font_medium()
                                                                })
                                                                .truncate();
                                                        });
                                                        ui.canvas(
                                                            cpui::Sizing::FILL,
                                                            cpui::Sizing::FILL,
                                                        )
                                                        .track_pointer()
                                                        .paint(|_| {})
                                                    });
                                                if hit.hovered() {
                                                    top_hover = Some(d.path.clone());
                                                }
                                                ui.text(format!(
                                                    "{}{}",
                                                    if d.size_state == "partial" {
                                                        "≥ "
                                                    } else {
                                                        ""
                                                    },
                                                    amount(d.bytes.as_deref(), u)
                                                ))
                                                .text_sm()
                                                .tabular_nums(true);
                                                hit.clicked()
                                            });
                                        if r.clicked() || name_clicked {
                                            s.selected = i;
                                        }
                                    });
                                self.scroll.track(area);
                                if let Some(p) = top_hover {
                                    theme::cursor_tooltip(ui, &p);
                                }
                                if let Some(d) = rows.get(s.selected) {
                                    ui.separator();
                                    ui.text(&d.path)
                                        .text_sm()
                                        .font_medium()
                                        .w_fill()
                                        .truncate()
                                        .tooltip(&d.path);
                                    let c = &d.attribution.classification;
                                    theme::rule_preview(ui, &c.summary, &c.impact);
                                    ui.row().gap(8).children(|ui| {
                                        if ui
                                            .button("进入子目录")
                                            .small()
                                            .disabled(!d.has_children)
                                            .clicked()
                                        {
                                            s.trail.push((d.id, d.path.clone()));
                                            force = true;
                                        }
                                        if ui.button("在树中浏览").small().primary().clicked()
                                        {
                                            focus = Some((d.id, d.path.clone()));
                                        }
                                    });
                                }
                            });
                    });
                }
                1 => {
                    if let Some(files) = &s.large {
                        path = s.files.show(ui, files, u, &mut self.scroll);
                    }
                }
                4 => {
                    let d = &mut s.duplicates;
                    ui.row().w_fill().gap(10).children(|ui| {
                        ui.text("单个文件");
                        if ui.select(&mut d.minimum, &[
                            (1, "所有非空文件"),
                            (1 << 20, "至少 1 MB"),
                            (10 << 20, "至少 10 MB"),
                            (100 << 20, "至少 100 MB"),
                            (1 << 30, "至少 1 GB"),
                        ]).w(144).changed() {
                            d.report = None;
                        }
                        ui.spacer();
                        force = ui.button(if d.report.is_some() { "重新查找" } else { "开始查找" })
                            .icon(Icon::Search).primary().clicked();
                    });
                    ui.text("先比较同大小文件的采样，再用完整 SHA-256 确认重复。跳过云占位和重解析点，硬链接只计一次。")
                        .text_sm().muted();
                    if let Some(report) = &d.report {
                        let extra = amount(Some(&report.extra_bytes.to_string()), u);
                        ui.row().w_fill().gap(12).children(|ui| {
                            ui.text(format!("{} 组重复文件", report.groups.len())).font_semibold();
                            ui.text(format!("重复逻辑占用 {extra}"))
                                .tooltip("每组扣除一份后合计，实际可释放空间可能不同。");
                            ui.spacer();
                            ui.text(format!("已检查 {} 项 · 跳过 {} 项", report.checked, report.skipped))
                                .text_sm().muted();
                        });
                        let read = amount(Some(&report.bytes_read.to_string()), u);
                        ui.text(format!("本次读取 {read} · 复用缓存 {} 项", report.cache_hits)).text_sm().muted();
                        if report.cache_failed {
                            ui.alert("部分哈希缓存未能写入，下次查找将重新读取这些文件。").warning();
                        }
                        if report.groups.is_empty() {
                            ui.empty("没有确认重复的文件").description("可降低文件大小门槛，或更新快照后重新查找。");
                        } else {
                            path = duplicate_groups(ui, report, &mut d.selected, u, &mut self.scroll, &mut copied_msg);
                        }
                    } else if self.notice.is_empty() {
                        ui.empty("查找内容相同的文件").icon(Icon::Search)
                            .description("从当前快照中筛选候选项，再读取本机文件。扫描可能耗时较长，可随时取消。");
                    }
                }
                2 => {
                    if let Some(book) = &s.groups {
                        let groups = &book.groups;
                        ui.row().w_fill().gap(12).children(|ui| {
                            ui.text("软件占用已去重，选择软件查看关联目录。")
                                .text_sm()
                                .w_fill()
                                .muted();
                            ui.segmented(&mut s.map_groups).children(|g| {
                                g.item(false, "列表");
                                g.item(true, "矩形图");
                            });
                        });
                        if s.map_groups {
                            let items: Vec<_> = groups
                                .iter()
                                .take(100)
                                .map(|g| {
                                    (
                                        g.1.as_str(),
                                        g.3.as_ref().and_then(|v| v.parse().ok()).unwrap_or(0.),
                                        amount(g.3.as_deref(), u),
                                    )
                                })
                                .collect();
                            if let Some(i) = crate::charts::treemap(ui, &items) {
                                group = Some((groups[i].0.clone(), groups[i].1.clone()));
                            }
                        } else {
                            let size = |g: &Option<String>| {
                                g.as_ref().and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.)
                            };
                            let peak = groups.first().map_or(1., |g| size(&g.3).max(1.));
                            ui.column()
                                .fill()
                                .bg(p.card)
                                .bordered()
                                .shadow_sm()
                                .rounded(10)
                                .p(10)
                                .children(|ui| {
                                    let area = ui.list(groups.len())
                                        .fill()
                                        .row_height(46.)
                                        .scroll_smooth()
                                        .show(|ui, i| {
                                            let (id, title, n, bytes) = &groups[i];
                                            let bg = if i % 2 == 1 { p.grid_alt } else { p.card };
                                            ui.row()
                                                .fill()
                                                .px(10)
                                                .rounded(6)
                                                .bg(bg)
                                                .hover(|st| st.bg(bg.mix(t.accent, 0.06)))
                                                .gap(14)
                                                .children(|ui| {
                                                    ui.text(title)
                                                        .font_medium()
                                                        .w_fill()
                                                        .truncate()
                                                        .tooltip(title);
                                                    theme::meter_bar(
                                                        ui,
                                                        ("sgrp", i),
                                                        size(bytes) / peak,
                                                        112.into(),
                                                        6.,
                                                        theme::MeterKind::Relative,
                                                    );
                                                    ui.row().w(104).justify_end().children(|ui| {
                                                        ui.text(amount(bytes.as_deref(), u))
                                                            .tabular_nums(true);
                                                    });
                                                    ui.text(format!("{n} 个目录"))
                                                        .text_sm()
                                                        .tabular_nums(true)
                                                        .muted()
                                                        .w(96);
                                                    if ui.button("查看目录").small().clicked() {
                                                        group = Some((id.clone(), title.clone()));
                                                    }
                                                });
                                        });
                                    self.scroll.track(area);
                                });
                        }
                    }
                }
                _ => {
                    if let Some(report) = &s.insights {
                        let now = now_ms();
                        let (_, area) = ui.scroll().fill().gap(12).children_with_response(|ui| {
                            for warning in &report.warnings {
                                ui.alert(warning).warning();
                            }
                            ui.text("维护分级 · 仅供核查，不能视为可释放空间")
                                .font_semibold();
                            for (idx, tier) in report.regret_tiers.iter().enumerate() {
                                let badge_color = match idx {
                                    0 => p.safe,
                                    1 => p.cache,
                                    2 => p.suspect,
                                    _ => p.danger,
                                };
                                ui.column()
                                    .w_fill()
                                    .bg(p.card)
                                    .bordered()
                                    .shadow_sm()
                                    .rounded(10)
                                    .p(12)
                                    .gap(8)
                                    .children(|ui| {
                                        ui.row().w_fill().gap(8).children(|ui| {
                                            theme::pill(
                                                ui,
                                                format!("{} 项", tier.item_count),
                                                badge_color,
                                            );
                                            ui.text(tier.title).font_semibold().w_fill();
                                            ui.text(amount(tier.known_bytes.as_deref(), u))
                                                .font_semibold()
                                                .tabular_nums(true);
                                        });
                                        ui.collapsible(format!(
                                            "查看明细 · {}",
                                            tier.description
                                        ))
                                        .children(|ui| {
                                            if tier.missing_size_count > 0 {
                                                ui.text(format!(
                                                    "{} 项大小未知",
                                                    tier.missing_size_count
                                                ))
                                                .text_sm()
                                                .muted();
                                            }
                                            for item in &tier.items {
                                                ui.column()
                                                    .w_fill()
                                                    .bg(p.toolbar)
                                                    .bordered()
                                                    .rounded(8)
                                                    .p(10)
                                                    .gap(6)
                                                    .children(|ui| {
                                                        ui.row().w_fill().gap(10).children(|ui| {
                                                            ui.text(&item.path)
                                                                .text_sm()
                                                                .font_medium()
                                                                .w_fill()
                                                                .selectable();
                                                            if let Some(badge) =
                                                                stale_badge(item.modified, now)
                                                            {
                                                                theme::pill(
                                                                    ui,
                                                                    badge,
                                                                    p.suspect,
                                                                );
                                                            }
                                                            ui.text(amount(
                                                                item.bytes.as_deref(),
                                                                u,
                                                            ))
                                                            .text_sm()
                                                            .font_semibold()
                                                            .tabular_nums(true);
                                                            if item.node_id.is_some()
                                                                && ui
                                                                    .button("目录详情")
                                                                    .small()
                                                                    .clicked()
                                                            {
                                                                path = Some(item.path.clone());
                                                            }
                                                        });
                                                        ui.text(&item.reason)
                                                            .text_sm()
                                                            .muted();
                                                        if let Some(msg) = crate::inspector::commands(
                                                            ui,
                                                            &item.commands,
                                                        ) {
                                                            copied_msg = Some(msg);
                                                        }
                                                        if let Some(note) = &item.precondition {
                                                            ui.alert(note).warning();
                                                        }
                                                    });
                                            }
                                        });
                                    });
                            }
                            ui.text("重点位置").font_semibold();
                            for card in &report.hotspots {
                                ui.column()
                                    .w_fill()
                                    .bg(p.card)
                                    .bordered()
                                    .shadow_sm()
                                    .rounded(10)
                                    .p(14)
                                    .gap(8)
                                    .children(|ui| {
                                        ui.row().w_fill().gap(10).children(|ui| {
                                            ui.text(&card.title).font_semibold().w_fill();
                                            ui.text(amount(card.bytes.as_deref(), u))
                                                .font_semibold()
                                                .tabular_nums(true);
                                            if card.node_id.is_some()
                                                && ui.button("目录详情").small().clicked()
                                            {
                                                path = Some(card.path.clone());
                                            }
                                        });
                                        ui.text(&card.path).text_sm().selectable();
                                        ui.text(&card.note).text_sm().muted();
                                        if let Some(msg) =
                                            crate::inspector::commands(ui, &card.commands)
                                        {
                                            copied_msg = Some(msg);
                                        }
                                    });
                            }
                            use dir_lens::insights::CheckStatus::*;
                            let downloads = &report.old_downloads;
                            let installers = &report.old_installers;
                            if matches!(downloads.status, Complete | Partial)
                                || matches!(installers.status, Complete | Partial)
                                || !downloads.items.is_empty()
                                || !installers.items.is_empty()
                            {
                                ui.text("较早的下载和安装包").font_semibold();
                                let status = |v| match v {
                                    Complete => "完整",
                                    Partial => "部分",
                                    Skipped => "已跳过",
                                    Failed => "失败",
                                };
                                ui.column()
                                    .w_fill()
                                    .bg(p.card)
                                    .bordered()
                                    .shadow_sm()
                                    .rounded(10)
                                    .p(14)
                                    .gap(8)
                                    .children(|ui| {
                                        ui.text(format!(
                                            "历史下载（{}） {} 项 · 逻辑 {} · 本地 {}    ·    安装包（{}） {}",
                                            status(downloads.status),
                                            downloads.file_count,
                                            amount(Some(&downloads.known_bytes), u),
                                            amount(downloads.local_bytes.as_deref(), u),
                                            status(installers.status),
                                            amount(Some(&installers.total_bytes), u)
                                        ))
                                        .font_medium();
                                        ui.text(installers.excluded_exe_note).text_sm().muted();
                                        for (item_path, age_days, item_bytes) in report
                                            .old_downloads
                                            .items
                                            .iter()
                                            .map(|f| (&f.path, f.age_days, &f.bytes))
                                            .chain(
                                                report
                                                    .old_installers
                                                    .items
                                                    .iter()
                                                    .map(|f| (&f.path, f.age_days, &f.bytes)),
                                            )
                                        {
                                            ui.row().w_fill().gap(10).children(|ui| {
                                                ui.text(item_path)
                                                    .text_sm()
                                                    .w_fill()
                                                    .truncate()
                                                    .selectable();
                                                theme::pill(
                                                    ui,
                                                    format!("{age_days} 天"),
                                                    p.neutral,
                                                );
                                                ui.row().w(96).justify_end().children(|ui| {
                                                    ui.text(amount(Some(item_bytes), u))
                                                        .text_sm()
                                                        .tabular_nums(true);
                                                });
                                            });
                                        }
                                    });
                            }
                        });
                        self.scroll.track(area);
                    }
                }
            }
        });
        if let Some(msg) = copied_msg {
            self.toast(msg, Tone::Success);
        }
        if let Some(pr) = path {
            self.locate(pr);
        } else if let Some((key, name)) = group {
            self.open_group(key, name, None);
        } else if let Some(pr) = trend {
            self.send(Work::PathTrend(pr));
        } else if let Some((id, pr)) = focus {
            if self.tab.list() && self.tab != Tab::Tree {
                self.save_list_tab(self.tab);
            }
            self.list_cache.remove(&Tab::Tree);
            self.remember();
            self.tab = Tab::Tree;
            self.tab_at = std::time::Instant::now();
            self.reset();
            self.focus = Some(pr);
            self.tree.filter.root = Some(id);
            self.load(Load::Root);
        } else if force || switch {
            self.space_request(force);
        }
    }
}

pub struct Duplicates {
    minimum: u64,
    selected: usize,
    last_read: (Instant, u64),
    speed: u64,
    pub progress: Option<Arc<duplicates::Progress>>,
    pub report: Option<duplicates::Report>,
}

impl Default for Duplicates {
    fn default() -> Self {
        Self {
            minimum: 1 << 20,
            selected: 0,
            last_read: (Instant::now(), 0),
            speed: 0,
            progress: None,
            report: None,
        }
    }
}

fn duplicate_groups(
    ui: &mut Ui<'_>,
    report: &duplicates::Report,
    selected: &mut usize,
    unit: &Unit,
    scroll: &mut crate::view::WorkspaceScroll,
    copied: &mut Option<String>,
) -> Option<String> {
    let p = Palette::of(&ui.theme());
    let mut target = None;
    ui.row().fill().gap(12).children(|ui| {
        ui.column().w(220).h_fill().p(10).gap(8).rounded(10).bordered().bg(p.card).children(|ui| {
            ui.text("按重复占用排序").text_sm().muted();
            let area = ui.list(report.groups.len()).fill().row_height(58.).scroll_smooth().show(|ui, i| {
                let group = &report.groups[i];
                let size = amount(Some(&group.extra_bytes().to_string()), unit);
                let name = group.paths[0].rsplit('\\').next().unwrap_or_default();
                let (_, row) = ui.column().fill().px(8).justify_center().gap(4).rounded(6)
                    .when(i == *selected, |s| s.bg(p.selected_bg))
                    .hover(|s| s.bg(p.hover_bg))
                    .children_with_response(|ui| {
                        ui.text(name).w_fill().truncate().font_medium();
                        ui.row().w_fill().children(|ui| {
                            ui.text(format!("#{} · {} 份", i + 1, group.paths.len())).text_sm().muted();
                            ui.spacer();
                            ui.text(size).tabular_nums(true).text_sm();
                        });
                    });
                if row.hovered() {
                    ui.set_cursor(cpui::CursorIcon::Pointer);
                }
                if row.clicked() {
                    *selected = i;
                }
            });
            scroll.track(area);
        });
        let group = &report.groups[*selected];
        ui.column().fill().p(12).gap(8).rounded(10).bordered().bg(p.card).children(|ui| {
            let size = amount(Some(&group.bytes.to_string()), unit);
            ui.text(format!("第 {} 组 · 每份 {size} · 共 {} 份", *selected + 1, group.paths.len()))
                .font_semibold();
            ui.text("内容相同的文件可能各有用途，请核对路径。").text_sm().muted();
            ui.separator();
            let area = ui.list(group.paths.len()).fill().row_height(64.).scroll_smooth()
                .row_key(|i| &group.paths[i])
                .show(|ui, i| {
                    let path = &group.paths[i];
                    let file = std::path::Path::new(path);
                    let parent = file.parent().and_then(|p| p.to_str());
                    ui.row().fill().px(6).gap(8).rounded(6)
                        .when(i % 2 == 1, |s| s.bg(p.grid_alt)).children(|ui| {
                            ui.column().w_fill().gap(4).children(|ui| {
                                ui.text(file.file_name().unwrap_or_default().to_string_lossy())
                                    .w_fill().truncate().font_medium().tooltip(path);
                                ui.text(parent.unwrap_or_default()).w_fill().truncate().text_sm().muted().tooltip(path);
                            });
                            if ui.button("复制路径").small().ghost().clicked() {
                                ui.copy_text(path);
                                *copied = Some("已复制文件路径".into());
                            }
                            if ui.button("定位").small().clicked() {
                                target = parent.map(str::to_owned);
                            }
                        });
                });
            scroll.track(area);
        });
    });
    target
}

#[derive(Default)]
struct FileFilters {
    term: String,
    kind: usize,
    same: bool,
    group: Option<String>,
}

const KINDS: [(&str, &str); 8] = [
    ("全部类型", ""),
    ("模型", "gguf safetensors onnx pt ckpt"),
    ("虚拟磁盘", "vhd vhdx vmdk vdi"),
    ("安装包与镜像", "exe msi msix iso"),
    ("压缩包", "zip rar 7z tar gz"),
    ("媒体", "mp4 mkv mov avi wav"),
    ("日志与转储", "log dmp"),
    ("其他", ""),
];

fn kind(path: &str) -> usize {
    let ext = path.rsplit('.').next().unwrap_or_default();
    KINDS
        .iter()
        .position(|(_, list)| list.split_whitespace().any(|s| s.eq_ignore_ascii_case(ext)))
        .unwrap_or(7)
}

impl FileFilters {
    fn show(
        &mut self,
        ui: &mut Ui<'_>,
        files: &[LargeFileItem],
        u: &Unit,
        scroll: &mut crate::view::WorkspaceScroll,
    ) -> Option<String> {
        let mut counts = std::collections::BTreeMap::new();
        for f in files {
            *counts.entry(f.bytes.as_str()).or_insert(0usize) += 1;
        }
        let mut target = None;
        let t = ui.theme();
        let p = Palette::of(&t);
        ui.row().w_fill().gap(10).children(|ui| {
            ui.text_input(&mut self.term)
                .icon(Icon::Search)
                .placeholder("搜索文件路径")
                .max_length(256)
                .w_fill();
            let kinds: Vec<_> = KINDS.iter().enumerate().map(|(i, pr)| (i, pr.0)).collect();
            ui.select(&mut self.kind, &kinds).w(136);
            if ui.checkbox(&mut self.same, "仅看同大小候选").changed() {
                self.group = None;
            }
            if self.same {
                let mut options = vec![(None, "全部候选组".to_owned())];
                options.extend(
                    counts
                        .iter()
                        .filter(|(_, n)| **n > 1)
                        .map(|(&b, n)| (Some(b.to_owned()), format!("{b} B · {n} 项"))),
                );
                ui.select(&mut self.group, &options).w(205);
            }
        });
        let term = self.term.trim().to_lowercase();
        let rows: Vec<_> = files
            .iter()
            .filter(|f| {
                (!self.same
                    || counts[f.bytes.as_str()] > 1
                        && self.group.as_ref().is_none_or(|b| b == &f.bytes))
                    && (self.kind == 0 || kind(&f.path) == self.kind)
                    && (term.is_empty() || f.path.to_lowercase().contains(&term))
            })
            .collect();
        ui.text(format!(
            "匹配 {} / {} 项 · 本地快照前 1,000 项。同大小按筛选前的精确字节数分组，不代表内容重复。",
            rows.len(),
            files.len()
        ))
        .text_sm()
        .muted();
        ui.column()
            .fill()
            .bg(p.card)
            .bordered()
            .shadow_sm()
            .rounded(10)
            .p(8)
            .children(|ui| {
                if rows.is_empty() {
                    ui.empty("没有匹配的文件")
                        .icon(Icon::Search)
                        .description("当前快照未包含大文件数据；若是旧版快照请点击顶栏「采集快照」重新采集，或放宽筛选条件。");
                    return;
                }
                let now = now_ms();
                let mut hover_path: Option<String> = None;
                let area = ui.list(rows.len())
                    .fill()
                    .row_height(64.)
                    .scroll_smooth()
                    .show(|ui, i| {
                        let f = rows[i];
                        let attr = dir_lens::inspect::decode_attributes(f.attributes);
                        let stale = stale_badge(f.modified, now);
                        let (parent, name) = f.path.rsplit_once('\\').unwrap_or(("", &f.path));
                        let bg = if i % 2 == 1 { p.grid_alt } else { p.card };
                        ui.row()
                            .fill()
                            .px(12)
                            .rounded(7)
                            .bg(bg)
                            .hover(|st| st.bg(bg.mix(t.accent, 0.06)))
                            .gap(12)
                            .children(|ui| {
                                let info_hit = ui
                                    .stack()
                                    .w_fill()
                                    .h_fill()
                                    .children(|ui| {
                                        ui.column().fill().justify_center().gap(4).children(
                                            |ui| {
                                                ui.row().w_fill().gap(6).children(|ui| {
                                                    ui.text(name).font_semibold().truncate();
                                                    theme::pill(
                                                        ui,
                                                        KINDS[kind(&f.path)].0,
                                                        p.neutral,
                                                    );
                                                    if let Some(badge) = &stale {
                                                        theme::pill(ui, badge, p.suspect);
                                                    }
                                                    for (yes, label, color) in [
                                                        (attr.cloud_placeholder, "云占位", p.cache),
                                                        (attr.cloud_partial, "按需缓存", p.cache),
                                                        (attr.sparse, "稀疏", p.neutral),
                                                        (attr.compressed, "压缩", p.neutral),
                                                        (attr.reparse_point, "重解析点", p.suspect),
                                                    ] {
                                                        if yes {
                                                            theme::pill(ui, label, color);
                                                        }
                                                    }
                                                });
                                                ui.text(parent)
                                                    .text_sm()
                                                    .w_fill()
                                                    .truncate()
                                                    .muted();
                                            },
                                        );
                                        ui.canvas(cpui::Sizing::FILL, cpui::Sizing::FILL)
                                            .track_pointer()
                                            .paint(|_| {})
                                    });
                                if info_hit.hovered() {
                                    hover_path = Some(f.path.clone());
                                }
                                ui.row().w(104).justify_end().children(|ui| {
                                    ui.text(amount(Some(&f.bytes), u))
                                        .tabular_nums(true)
                                        .font_medium()
                                        .tooltip(format!("{} B", f.bytes));
                                });
                                ui.text(date(f.modified))
                                    .text_sm()
                                    .tabular_nums(true)
                                    .muted()
                                    .w(126);
                                if ui
                                    .button("定位")
                                    .small()
                                    .disabled(parent.len() <= 2 || parent.contains('\u{fffd}'))
                                    .clicked()
                                {
                                    target = Some(parent.to_owned());
                                }
                            });
                    });
                scroll.track(area);
                if let Some(p) = hover_path {
                    theme::cursor_tooltip(ui, &p);
                }
            });
        target
    }
}
