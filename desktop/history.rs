use crate::{
    Lens, Tab, Work,
    maintenance::SnapshotList,
    theme::{self, Palette},
    zh::*,
};
use cpui::{IconName as Icon, Ui};
use dir_lens::{
    growth::{Breakdown, Change, Comparison, SnapshotRef},
    model::Snapshot,
    settings::Unit,
};

#[derive(Default)]
pub struct History {
    pub list: SnapshotList,
    pub manage: bool,
    pub snapshots: Vec<Snapshot>,
    pub result: Option<Comparison>,
    pub(super) rows: Vec<HistoryRow>,
    pub(super) loading: Option<usize>,
    reveal: Option<usize>,
    missing_files: bool,
    before: i64,
    after: i64,
    group: u8,
    term: String,
    coverage: String,
    pub(super) trend: bool,
    pub(super) map: bool,
}
pub(super) struct HistoryRow {
    pub change: Change,
    pub depth: usize,
    pub empty: bool,
}

fn compatible(a: &Snapshot, b: &Snapshot) -> bool {
    a.id < b.id && a.volume_id == b.volume_id && a.source == b.source && a.scope == b.scope
}
fn pick(s: &Snapshot) -> (i64, String) {
    (
        s.id,
        format!(
            "#{}  ·  {}  ·  {} 项",
            s.id,
            date(Some(s.finished.unwrap_or(s.started) as i64)),
            count(s.count)
        ),
    )
}
pub(super) fn delta(value: Option<i128>, u: &Unit) -> String {
    value.map_or_else(
        || "--".into(),
        |n| {
            format!(
                "{}{}",
                if n > 0 {
                    "+"
                } else if n < 0 {
                    "−"
                } else {
                    ""
                },
                amount(Some(&n.unsigned_abs().to_string()), u)
            )
        },
    )
}
fn signed(bytes: &Option<String>) -> Option<i128> {
    bytes.as_deref()?.parse().ok()
}
fn change_label(row: &Change, u: &Unit) -> (Option<i128>, String) {
    let n = signed(&row.delta_bytes);
    let label = match row.state {
        _ if n.is_some() => delta(n, u),
        "only_after" => "仅后次可见".into(),
        "only_before" => "仅前次可见".into(),
        "different_basis" => "口径不同".into(),
        "missing_size" => "大小缺失".into(),
        "ambiguous" => "名称不唯一".into(),
        _ => "--".into(),
    };
    (n, label)
}
impl History {
    pub fn updated_at(&self, id: i64, path: &str) -> Option<i64> {
        let path = std::path::Path::new(path);
        self.list
            .updates
            .iter()
            .find(|u| u.snapshot == id && path.starts_with(&u.path))
            .map(|u| u.updated)
    }

    pub fn set(&mut self, mut all: Vec<Snapshot>) {
        self.list.all = all.clone();
        all.retain(|s| s.state == "complete" && !s.volume_id.is_empty());
        all.sort_by_key(|s| std::cmp::Reverse(s.id));
        self.snapshots = all;
        self.after = self
            .snapshots
            .iter()
            .find(|b| self.snapshots.iter().any(|a| compatible(a, b)))
            .map_or(0, |s| s.id);
        self.choose_base();
    }
    fn choose_base(&mut self) {
        self.before = self
            .snapshots
            .iter()
            .find(|a| {
                self.snapshots
                    .iter()
                    .any(|b| b.id == self.after && compatible(a, b))
            })
            .map_or(0, |s| s.id);
        self.reset_result();
    }
    fn reset_result(&mut self) {
        self.result = None;
        self.rows.clear();
        self.loading = None;
        self.reveal = None;
        self.missing_files = false;
    }
    pub fn revise(&mut self, s: &Snapshot) {
        if let Some(old) = self.snapshots.iter_mut().find(|v| v.id == s.id) {
            *old = s.clone();
        }
        if let Some(old) = self.list.all.iter_mut().find(|old| old.id == s.id) {
            *old = s.clone();
        }
        self.reset_result();
    }
    pub fn accept(&mut self, r: Comparison) {
        if self.group < 2
            && self.term.trim().is_empty()
            && let Some(volume) = signed(&r.volume_delta_bytes)
        {
            self.group = u8::from(volume < 0);
        }
        // 复用原版的序列化字段，覆盖计数在共享后端中是私有的。
        let data = serde_json::to_value(&r.coverage).unwrap_or_default();
        self.coverage = [
            ("onlyAfter", "仅后次"),
            ("onlyBefore", "仅前次"),
            ("missingSize", "大小缺失"),
            ("differentSizeBasis", "口径不同"),
            ("ownerChanged", "归属改变"),
            ("ambiguousPath", "路径不唯一"),
        ]
        .iter()
        .map(|(k, label)| {
            format!(
                "{label}  {}",
                data[*k].as_u64().map_or("--".into(), |n| count(n as u32))
            )
        })
        .collect::<Vec<_>>()
        .join("     ·     ");
        self.result = Some(r);
        self.show_group();
        if self.rows.is_empty() && !self.term.trim().is_empty() {
            let current = self.group;
            for group in 0..=4 {
                if group == current {
                    continue;
                }
                self.group = group;
                self.show_group();
                if !self.rows.is_empty() {
                    return;
                }
            }
            self.group = current;
        }
    }
    fn show_group(&mut self) {
        let Some(r) = &self.result else { return };
        let group = match self.group {
            0 => &r.directory_growth,
            1 => &r.directory_decline,
            2 => &r.visible_once,
            3 => &r.software_growth,
            _ => &r.software_decline,
        };
        let mut roots: Vec<_> = group.iter().collect();
        if self.group < 3
            && let Some(files) = &r.root_files
        {
            // 先合并再排行，避免根目录直属文件另占一个视图或被目录的前 50 项遮住。
            roots.extend(files.iter().filter(|file| {
                let delta = signed(&file.delta_bytes).unwrap_or_default();
                match self.group {
                    0 => delta > 0,
                    1 => delta < 0,
                    _ => delta == 0 || file.state != "compared",
                }
            }));
            if self.group < 2 {
                roots.sort_by_cached_key(|row| {
                    std::cmp::Reverse(signed(&row.delta_bytes).unwrap_or_default().unsigned_abs())
                });
                roots.truncate(50);
            }
        }
        self.rows = roots
            .into_iter()
            .cloned()
            .map(|change| HistoryRow {
                change,
                depth: 0,
                empty: false,
            })
            .collect();
        self.reveal = Some(0);
        self.loading = None;
    }
    pub(super) fn open(&self, i: usize) -> bool {
        self.rows
            .get(i + 1)
            .is_some_and(|next| next.depth > self.rows[i].depth)
    }
    pub(super) fn expand(&mut self, detail: Breakdown) {
        let Some(i) = self.loading.take() else { return };
        let Some(parent) = self.rows.get_mut(i) else {
            return;
        };
        if parent.change.key != detail.parent.key {
            return;
        }
        self.missing_files = !detail.files_complete;
        parent.empty = detail.rows.is_empty();
        let depth = parent.depth + 1;
        self.reveal = Some(if parent.empty { i } else { i + 1 });
        self.rows.splice(
            i + 1..i + 1,
            detail.rows.into_iter().map(|change| HistoryRow {
                change,
                depth,
                empty: false,
            }),
        );
    }
    fn pair(&self) -> Option<(SnapshotRef, SnapshotRef)> {
        let get = |id| {
            self.snapshots
                .iter()
                .find(|s| s.id == id)
                .map(|s| SnapshotRef {
                    id: s.id,
                    revision: s.revision,
                })
        };
        get(self.before).zip(get(self.after))
    }
}

impl Lens {
    pub fn compare(&mut self) {
        let h = &mut self.history;
        if let Some((a, b)) = h.pair() {
            let term = h.term.trim().to_owned();
            h.reset_result();
            self.notice.clear();
            self.send(Work::Compare(a, b, term));
        }
    }
    pub(super) fn toggle_history(&mut self, i: usize) {
        let h = &mut self.history;
        let Some(row) = h.rows.get(i) else { return };
        if self.pending || row.empty || !row.change.is_directory() {
            return;
        }
        if h.open(i) {
            let count = h.rows[i + 1..]
                .iter()
                .take_while(|r| r.depth > row.depth)
                .count();
            h.rows.drain(i + 1..i + 1 + count);
        } else if let Some((a, b)) = h.pair() {
            let parent = row.change.clone();
            h.loading = Some(i);
            self.notice.clear();
            self.send(Work::Breakdown(a, b, parent));
        }
    }
    pub fn history_view(&mut self, ui: &mut Ui<'_>, w: f32) {
        if self.history.manage {
            self.snapshot_view(ui, w);
            return;
        }
        let t = ui.theme();
        let p = Palette::of(&t);
        let h = &mut self.history;
        let u = &self.prefs.unit;
        let mut run = false;
        let mut toggle = None;
        let mut diagnostics = false;
        ui.column().fill().bg(p.canvas).p(20).gap(12).children(|ui| {
            ui.row().w_fill().gap(12).children(|ui| {
                ui.heading("历史快照对比");
                theme::pill(ui, format!("{} 份完整快照", h.snapshots.len()), p.neutral);
                ui.spacer();
                if ui.button("快照管理").disabled(self.pending).clicked() {
                    h.manage = true;
                }
                if h.after != 0 {
                    let input = ui
                        .text_input(&mut h.term)
                        .icon(cpui::IconName::Search)
                        .placeholder("搜索路径或软件名称")
                        .max_length(120)
                        .w((w * 0.24).max(180.))
                        .disabled(self.pending)
                        .response();
                    run = ui
                        .button("重新对比")
                        .primary()
                        .disabled(self.pending)
                        .clicked()
                        || input.submitted();
                }
            });
            if h.after == 0 {
                ui.empty("暂无可对比快照")
                    .icon(cpui::IconName::HardDrive)
                    .description("需要同一卷、同一来源的两份完整快照。请点击顶栏「采集快照」采集完成后再回来对比。");
                return;
            }
            let later: Vec<_> = h
                .snapshots
                .iter()
                .filter(|b| h.snapshots.iter().any(|a| compatible(a, b)))
                .map(pick)
                .collect();
            let Some(b) = h.snapshots.iter().find(|s| s.id == h.after) else {
                return;
            };
            let earlier: Vec<_> = h.snapshots.iter().filter(|a| compatible(a, b)).map(pick).collect();
            let mut new_after = false;
            ui.row().w_fill().gap(12).children(|ui| {
                ui.text("基准快照").muted();
                run |= ui
                    .select(&mut h.before, &earlier)
                    .w_fill()
                    .disabled(self.pending)
                    .changed();
                ui.text("→ 对比快照").muted();
                new_after = ui
                    .select(&mut h.after, &later)
                    .w_fill()
                    .disabled(self.pending)
                    .changed();
            });
            if new_after {
                h.choose_base();
                run = true;
                return;
            }
            let updates = h.list.update_count(h.before) + h.list.update_count(h.after);
            if updates > 0 {
                ui.alert(format!("所选快照共含 {updates} 次局部更新。部分目录数据晚于整盘采集时间，磁盘已用空间仍按整盘采集时计算。")).warning();
            }
            if run || (self.pending && h.loading.is_none()) {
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
                            ui.text("正在核对占用变化…").muted();
                        });
                        ui.skeleton().h(18);
                        ui.skeleton().h(18).w(360);
                    });
                return;
            }
            let Some(r) = &h.result else {
                if !self.notice.is_empty() {
                    ui.alert(&self.notice).danger();
                }
                return;
            };
            let a = h.snapshots.iter().find(|s| s.id == h.before).unwrap();
            let cnt_diff = i64::from(b.count) - i64::from(a.count);
            let mut group = h.group;
            let directory_net = signed(&r.directory_net_bytes);
            let file_net = signed(&r.root_file_net_bytes);
            let listed = directory_net.zip(file_net).map(|(d, f)| d + f);
            let kpi_color = |sign: i128| {
                if sign > 0 {
                    p.danger.1
                } else if sign < 0 {
                    p.safe.1
                } else {
                    t.foreground
                }
            };
            ui.row().w_fill().gap(12).children(|ui| {
                for (label, value, hint) in [
                    ("磁盘已用变化", signed(&r.volume_delta_bytes), "两次整盘采集时的磁盘已用空间之差"),
                    if file_net.is_some() {
                        ("清单净变化", listed, "按可比目录和驱动器直属文件汇总，子项不重复计算")
                    } else {
                        ("可比目录净变化", directory_net, "文件清单或大小信息不完整，仅显示可比目录的变化")
                    },
                    ("差额", signed(&r.unexplained_bytes), "磁盘已用变化减去清单净变化。索引更新延迟、索引范围和实际分配空间都可能影响结果"),
                ] {
                    ui.column()
                        .w_fill()
                        .p(if w < 960. { 10 } else { 16 })
                        .rounded(10)
                        .bordered()
                        .shadow_sm()
                        .bg(p.card)
                        .gap(6)
                        .children(|ui| {
                            ui.text(label).text_sm().muted().tooltip(hint);
                            let text = delta(value, u);
                            ui.text(&text)
                                .w_fill().truncate().tooltip(hint)
                                .text_size(if w < 960. || text.len() > 13 { 16 } else { 22 })
                                .font_semibold()
                                .tabular_nums(true)
                                .text_color(kpi_color(value.unwrap_or(0)));
                        });
                }
            });
            let coverage = format!("目录数量变化 {cnt_diff:+}     ·     {}", h.coverage);
            ui.text(&coverage).w_fill().truncate().tooltip(&coverage).text_sm().muted();
            ui.row().w_fill().gap(8).children(|ui| {
                ui.segmented(&mut group).children(|g| {
                    g.item(0, "占用增长");
                    g.item(1, "占用减少");
                    g.item(2, "待核对");
                    g.item(3, "软件增长");
                    g.item(4, "软件减少");
                });
                ui.spacer();
                ui.checkbox(&mut h.trend, "卷趋势");
                if group != 2 {
                    ui.checkbox(&mut h.map, "矩形图");
                }
            });
            if h.trend {
                let points: Vec<_> = h
                    .snapshots
                    .iter()
                    .rev()
                    .filter(|s| s.source == b.source && s.volume_id == b.volume_id && s.scope == b.scope)
                    .map(|s| (format!("#{}  {}", s.id, date(Some(s.started as i64))), s.volume_used_bytes.clone()))
                    .collect();
                crate::charts::trend(ui, &points, u, &mut self.scroll);
            }
            if group != h.group {
                h.group = group;
                h.show_group();
            }
            if h.map && h.group != 2 {
                let roots: Vec<_> = h.rows.iter().enumerate().filter(|(_, row)| row.depth == 0).collect();
                let items: Vec<_> = roots.iter().map(|(_, row)| {
                    let v = &row.change;
                    let (n, label) = change_label(v, u);
                    (v.name.as_str(), n.unwrap_or(0).unsigned_abs() as f64, label)
                }).collect();
                if let Some(i) = crate::charts::treemap(ui, &items)
                    && !self.pending && h.group < 2
                {
                    let (index, row) = roots[i];
                    h.map = false;
                    h.reveal = Some(index);
                    if row.change.is_directory() && !h.open(index) {
                        toggle = Some(index);
                    }
                }
                return;
            }
            let reveal = h.reveal.take();
            let rows = &h.rows;
            let width = (w * 0.15).clamp(96., 128.);
            ui.column()
                .fill()
                .rounded(10)
                .bordered()
                .shadow_sm()
                .bg(p.card)
                .p(14)
                .gap(8)
                .children(|ui| {
                    let name_width = ui.row().w_fill().px(6).gap(10).children(|ui| {
                        let name_width = ui.row().w_fill().children(|ui| {
                            ui.text(if h.group < 3 { "路径" } else { "软件名称" }).text_sm().muted();
                            ui.available_width()
                        });
                        for label in ["基准占用", "对比占用", "变化"] {
                            ui.row().w(width).justify_end().children(|ui| {
                                ui.text(label).text_sm().muted();
                            });
                        }
                        name_width
                    });
                    ui.separator();
                    if rows.is_empty() {
                        ui.empty("没有符合当前条件的变化")
                            .icon(cpui::IconName::Check)
                            .description("请检查上方大小覆盖情况，必要时补算后再采集。");
                    } else {
                        let step = theme::tree_step(name_width, rows.iter().map(|r| r.depth).max().unwrap_or(0));
                        let area = ui.list(rows.len())
                            .row_height(42.)
                            .fill()
                            .scroll_smooth()
                            .row_key(|i| &rows[i].change.key)
                            .show(|ui, i| {
                                let item = &rows[i];
                                let row = &item.change;
                                let expanded = h.open(i);
                                let loading = h.loading == Some(i);
                                let can_toggle = row.is_directory() && !item.empty && !self.pending;
                                let pagefile = row.system_file == Some("虚拟内存");
                                let bg = if i % 2 == 1 { p.grid_alt } else { p.card };
                                ui.row()
                                    .fill()
                                    .px(6)
                                    .rounded(6)
                                    .bg(bg)
                                    .hover(|s| s.bg(bg.mix(t.accent, 0.06)))
                                    .gap(10)
                                    .children(|ui| {
                                        let (clicked, name) = ui.row().w_fill().h_fill().gap(6).children_with_response(|ui| {
                                            let mut clicked = false;
                                            if h.group < 3 {
                                                theme::tree_guides(ui, item.depth, step, &p);
                                                if loading {
                                                    ui.row().w(24).center().children(|ui| { ui.spinner(); });
                                                } else if row.is_directory() && !item.empty {
                                                    let action = if expanded { "收起" } else { "展开" };
                                                    clicked = ui.button(format!("{action} {}", row.name))
                                                        .icon(if expanded { Icon::ChevronDown } else { Icon::ChevronRight })
                                                        .icon_only().small().ghost().tooltip(action).disabled(self.pending).clicked();
                                                } else {
                                                    ui.row().w(24).children(|_| {});
                                                }
                                                crate::icons::entry(ui, row.is_directory());
                                            } else {
                                                crate::icons::software(ui, &row.name, 18.);
                                            }
                                            ui.text(&row.name).w_fill().truncate()
                                                .when(can_toggle && expanded, |s| s.font_medium())
                                                .when(!can_toggle && !pagefile, |s| s.selectable());
                                            if let Some(label) = row.system_file {
                                                if pagefile {
                                                    diagnostics |= ui.button("虚拟内存检测").small().ghost()
                                                        .disabled(self.pending).tooltip("查看本机当前分页文件和调整建议").clicked();
                                                } else {
                                                    theme::pill(ui, label, p.system);
                                                }
                                            }
                                            if item.empty {
                                                ui.text("无可显示的子项变化").text_sm().muted();
                                            }
                                            clicked
                                        });
                                        ui.tooltip(&name, &row.name);
                                        if (can_toggle || pagefile) && name.hovered() {
                                            ui.set_cursor(cpui::CursorIcon::Pointer);
                                        }
                                        if pagefile && name.clicked() { diagnostics = true; }
                                        if can_toggle && (clicked || name.clicked()) {
                                            toggle = Some(i);
                                        }
                                        ui.row().w(width).justify_end().children(|ui| {
                                            ui.text(if row.state == "only_after" {
                                                "未收录".into()
                                            } else { amount(row.before_bytes.as_deref(), u) })
                                                .tabular_nums(true)
                                                .muted();
                                        });
                                        ui.row().w(width).justify_end().children(|ui| {
                                            ui.text(if row.state == "only_before" {
                                                "未收录".into()
                                            } else { amount(row.after_bytes.as_deref(), u) })
                                                .tabular_nums(true);
                                        });
                                        let (n, label) = change_label(row, u);
                                        ui.row().w(width).justify_end().children(|ui| {
                                            if let Some(n) = n {
                                                ui.text(label)
                                                    .font_semibold()
                                                    .tabular_nums(true)
                                                    .text_color(kpi_color(n));
                                            } else {
                                                theme::pill(ui, label, p.neutral);
                                            }
                                        });
                                    });
                            });
                        if let Some(index) = reveal {
                            ui.scroll_to_row(&area, index);
                        }
                        self.scroll.track(area);
                    }
                });
            ui.text(if h.group >= 3 {
                "每组最多显示 50 项。搜索只筛选排行，不影响合计。"
            } else if h.group == 2 {
                "仅一次收录可能源于索引范围变化。大小缺失或名称不唯一时，无法确定变化量。"
            } else if h.missing_files {
                "快照缺少完整文件清单，只能对比子目录。父目录已包含子目录占用。"
            } else {
                "点击目录展开明细。每组显示变化最大的 50 项，父目录已包含子项。未收录也可能源于索引范围变化。"
            }).text_sm().muted();
        });
        if diagnostics && !self.pending {
            self.navigate(Tab::Diagnostics);
        } else if run && !self.pending {
            self.compare();
        } else if let Some(i) = toggle {
            self.toggle_history(i);
            ui.request_repaint();
        }
    }
}
