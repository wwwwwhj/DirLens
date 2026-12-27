use super::Space;
use crate::{
    inspector,
    theme::{self, Palette},
    view::WorkspaceScroll,
    zh::*,
};
use cpui::{IconName as Icon, Ui};
use dir_lens::{
    insights::{CheckStatus, InsightEntry, RegretTier, StorageInsights},
    settings::Unit,
};
use std::{cmp::Reverse, collections::HashSet};

impl Space {
    pub fn accept_insights(&mut self, mut report: Box<StorageInsights>) {
        // 安装包与下载项来自两份清单，合并后让占用较大的项目排在前面。
        for tier in &mut report.regret_tiers {
            tier.items.sort_by_cached_key(|item| {
                Reverse(item.bytes.as_deref().and_then(|n| n.parse::<u64>().ok()))
            });
        }
        // 下载汇总及已列在分类明细里的目录不再重复占用一个位置。
        let mut shown: HashSet<_> = report
            .regret_tiers
            .iter()
            .flat_map(|tier| &tier.items)
            .filter_map(|item| item.node_id)
            .collect();
        report
            .hotspots
            .retain(|card| card.node_id.is_some_and(|id| shown.insert(id)));
        let len = report.regret_tiers.len() + usize::from(!report.hotspots.is_empty());
        if self.category.is_none_or(|index| index >= len) {
            self.category = report
                .regret_tiers
                .iter()
                .position(|tier| tier.item_count > 0)
                .or_else(|| (!report.hotspots.is_empty()).then_some(report.regret_tiers.len()));
        }
        self.insights = Some(report);
    }
}

fn status(value: CheckStatus) -> &'static str {
    match value {
        CheckStatus::Complete => "完整",
        CheckStatus::Partial => "部分",
        CheckStatus::Skipped => "已跳过",
        CheckStatus::Failed => "失败",
    }
}

pub(super) fn show(
    ui: &mut Ui<'_>,
    report: &StorageInsights,
    category: &mut Option<usize>,
    unit: &Unit,
    scroll: &mut WorkspaceScroll,
    copied: &mut Option<String>,
) -> Option<String> {
    let p = Palette::of(&ui.theme());
    let mut target = None;
    let selected = category.get_or_insert(0);
    let tiers = &report.regret_tiers;
    let width = (ui.window_size().0 * 0.26).clamp(236., 348.);
    ui.row().fill().gap(14).children(|ui| {
        let (_, area) = ui
            .scroll()
            .w(width)
            .h_fill()
            .p(12)
            .gap(6)
            .bg(p.card)
            .bordered()
            .rounded(10)
            .children_with_response(|ui| {
                ui.text("特殊位置").font_semibold();
                let extra = usize::from(!report.hotspots.is_empty());
                for i in 0..tiers.len() + extra {
                    let (title, n, size) = if let Some(tier) = tiers.get(i) {
                        let partial = tier.id == "tier3_old_downloads_installers"
                            && (report.old_downloads.status != CheckStatus::Complete
                                || report.old_installers.status != CheckStatus::Complete);
                        let min = if (tier.missing_size_count > 0 || partial)
                            && tier.known_bytes.is_some()
                        {
                            "≥ "
                        } else {
                            ""
                        };
                        (
                            tier.title,
                            tier.item_count,
                            format!("{min}{}", amount(tier.known_bytes.as_deref(), unit)),
                        )
                    } else {
                        ("应用专用位置", report.hotspots.len() as u32, String::new())
                    };
                    let active = i == *selected;
                    let emphasis = ui.animate_with(
                        ("category", i),
                        if active { 1. } else { 0. },
                        theme::motion_fast(),
                    );
                    let (_, row) = ui
                        .row()
                        .w_fill()
                        .px(10)
                        .py(9)
                        .gap(9)
                        .rounded(7)
                        .bg(p.card.mix(p.accent_fg, emphasis * 0.12))
                        .hover(|s| s.bg(if active { p.selected_bg } else { p.hover_bg }))
                        .children_with_response(|ui| {
                            let icon = match tiers.get(i).map(|t| t.id) {
                                Some("tier3_old_downloads_installers") => Icon::Download,
                                Some(_) => Icon::HardDrive,
                                None => Icon::Modules,
                            };
                            ui.icon(icon).size(18).text_color(if active {
                                p.accent_fg
                            } else {
                                p.neutral.1
                            });
                            ui.column().w_fill().gap(5).children(|ui| {
                                ui.text(title)
                                    .w_fill()
                                    .truncate()
                                    .tooltip(title)
                                    .when(active, |s| s.font_semibold());
                                ui.row().w_fill().children(|ui| {
                                    let known = tiers
                                        .get(i)
                                        .is_none_or(|tier| tier.known_bytes.is_some() || n > 0);
                                    ui.text(if known {
                                        format!("{} 项", count(n))
                                    } else {
                                        "暂无数据".into()
                                    })
                                    .text_sm()
                                    .muted();
                                    ui.spacer();
                                    ui.text(size).text_sm().font_medium().tabular_nums(true);
                                });
                            });
                        });
                    if row.hovered() {
                        ui.set_cursor(cpui::CursorIcon::Pointer);
                    }
                    if row.clicked() {
                        *selected = i;
                    }
                }
                ui.separator();
                ui.text("仅列出快照中匹配的已知路径和下载项。缓存、日志等用途可在目录树筛选。")
                    .text_sm()
                    .muted();
                ui.text("逻辑占用不等于可释放空间。").text_sm().muted();
            });
        scroll.track(area);
        let enter = theme::reveal(ui, ("locations", *selected));
        ui.key(*selected, |ui| {
            let tier = tiers.get(*selected);
            let count = tier.map_or(report.hotspots.len(), |t| t.items.len());
            let now = now_ms();
            ui.column()
                .fill()
                .p(12)
                .bg(p.card)
                .bordered()
                .rounded(10)
                .opacity(0.76 + 0.24 * enter)
                .translate(0., (1. - enter) * 4.)
                .children(|ui| {
                    // 维护条件和命令的高度不固定。标题也参与滚动，避免小窗口里挤掉明细。
                    let area = ui
                        .list(count + 1)
                        .fill()
                        .estimated_row_height(96.)
                        .scroll_smooth()
                        .show(|ui, index| {
                            ui.column().w_fill().px(4).pb(10).gap(8).children(|ui| {
                                if index == 0 {
                                    heading(ui, report, tier, unit);
                                } else if let Some(tier) = tier {
                                    if let Some(path) =
                                        entry(ui, &tier.items[index - 1], unit, now, copied)
                                    {
                                        target = Some(path);
                                    }
                                } else {
                                    let card = &report.hotspots[index - 1];
                                    ui.separator();
                                    ui.row().w_fill().gap(10).children(|ui| {
                                        crate::icons::folder(ui, &card.path, None, false, 18.);
                                        ui.text(&card.title).w_fill().font_semibold();
                                        ui.text(amount(card.bytes.as_deref(), unit))
                                            .tabular_nums(true);
                                        if ui.button("目录详情").small().clicked() {
                                            target = Some(card.path.clone());
                                        }
                                    });
                                    ui.text(&card.path).text_sm().selectable();
                                    ui.text(&card.note).text_sm().muted();
                                    if let Some(msg) = inspector::commands(ui, &card.commands) {
                                        *copied = Some(msg);
                                    }
                                }
                            });
                        });
                    scroll.track(area);
                });
        });
    });
    target
}

fn heading(ui: &mut Ui<'_>, report: &StorageInsights, tier: Option<&RegretTier>, unit: &Unit) {
    for warning in &report.warnings {
        ui.alert(warning).warning();
    }
    let Some(tier) = tier else {
        ui.heading("应用专用位置");
        ui.text("按已知路径匹配包管理器、图形驱动和应用数据。路径可能互相包含，单独列出大小。")
            .text_sm()
            .muted();
        return;
    };
    ui.row().w_fill().children(|ui| {
        ui.heading(tier.title);
        ui.spacer();
        if tier.items.len() < tier.item_count as usize {
            ui.text(format!(
                "列出 {} / {} 项",
                tier.items.len(),
                count(tier.item_count)
            ))
            .text_sm()
            .tabular_nums(true)
            .muted();
        } else if tier.item_count > 0 {
            ui.text(format!("{} 项", count(tier.item_count)))
                .text_sm()
                .muted();
        }
    });
    ui.text(tier.description).text_sm().muted();
    if tier.items.len() < tier.item_count as usize {
        ui.text("历史下载仅展示占用靠前的 30 项，合计包含所有已匹配项。")
            .text_sm()
            .muted();
    }
    if tier.missing_size_count > 0 {
        ui.text(format!(
            "{} 项大小未知，合计只含已知大小。",
            tier.missing_size_count
        ))
        .text_sm()
        .muted();
    }
    if tier.id == "tier3_old_downloads_installers" {
        let d = &report.old_downloads;
        let m = &report.old_installers;
        ui.text(if d.status.available() {
            format!(
                "历史下载（{}）{} 项 · 云占位 {} 项 · 估计本地占用 {}",
                status(d.status),
                d.file_count,
                d.cloud_placeholder_count,
                amount(d.local_bytes.as_deref(), unit)
            )
        } else {
            format!("历史下载 · {}", status(d.status))
        })
        .text_sm();
        ui.text(if m.status.available() {
            format!(
                "安装包（{}）{} 项 · 仅按扩展名匹配，未核验文件头。",
                status(m.status),
                m.items.len()
            )
        } else {
            format!("安装包 · {}", status(m.status))
        })
        .text_sm();
    }
    if tier.items.is_empty() {
        ui.separator();
        ui.text(if tier.known_bytes.is_none() {
            "当前快照没有可用于此分类的数据。"
        } else {
            "当前快照中没有匹配项。"
        })
        .muted();
    }
}

fn entry(
    ui: &mut Ui<'_>,
    item: &InsightEntry,
    unit: &Unit,
    now: i64,
    copied: &mut Option<String>,
) -> Option<String> {
    let p = Palette::of(&ui.theme());
    let mut target = None;
    ui.separator();
    ui.row().w_fill().gap(10).children(|ui| {
        if item.node_id.is_some() {
            crate::icons::folder(ui, &item.name, item.purpose, false, 18.);
        } else {
            crate::icons::file(ui, &item.name, 18.);
        }
        ui.text(&item.name)
            .w_fill()
            .truncate()
            .font_semibold()
            .tooltip(&item.path);
        if item.attributes.cloud_placeholder {
            theme::pill(ui, "云占位", p.cache);
        } else if item.size_state == "partial" {
            theme::pill(ui, "部分大小", p.neutral);
        } else if let Some(age) = stale_badge(item.modified, now) {
            theme::pill(ui, age, p.neutral);
        }
        ui.text(amount(item.bytes.as_deref(), unit))
            .tabular_nums(true)
            .font_medium();
        if item.node_id.is_some() {
            if ui.button("目录详情").small().clicked() {
                target = Some(item.path.clone());
            }
        } else if let Some(folder) = super::file_actions(ui, &item.path, copied) {
            target = Some(folder);
        }
    });
    ui.row().w_fill().gap(8).children(|ui| {
        if let Some(purpose) = item.purpose {
            theme::pill(ui, label(PURPOSE, purpose), p.cache);
        }
        ui.text(&item.path)
            .text_sm()
            .w_fill()
            .truncate()
            .tooltip(&item.path)
            .selectable();
    });
    ui.text(&item.reason).text_sm().muted();
    if let Some(note) = &item.precondition {
        ui.text(note).text_sm().text_color(p.suspect.1);
    }
    if let Some(msg) = inspector::commands(ui, &item.commands) {
        *copied = Some(msg);
    }
    target
}
