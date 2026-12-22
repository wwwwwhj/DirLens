use crate::{Lens, Work, zh::*};
use cpui::Ui;
use dir_lens::{
    growth::{Comparison, SnapshotRef},
    model::Snapshot,
    settings::Unit,
};

#[derive(Default)]
pub struct History {
    pub snapshots: Vec<Snapshot>,
    pub result: Option<Comparison>,
    before: i64,
    after: i64,
    group: u8,
    term: String,
    coverage: String,
    pub(super) trend: bool,
    pub(super) map: bool,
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
fn delta(value: Option<i128>, u: &Unit) -> String {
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
impl History {
    pub fn set(&mut self, mut all: Vec<Snapshot>) {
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
        self.result = None;
    }
    pub fn revise(&mut self, s: &Snapshot) {
        if let Some(old) = self.snapshots.iter_mut().find(|v| v.id == s.id) {
            *old = s.clone();
        }
        self.result = None;
    }
    pub fn accept(&mut self, r: Comparison) {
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
    }
}

impl Lens {
    pub fn compare(&mut self) {
        let h = &mut self.history;
        let get = |id| {
            h.snapshots
                .iter()
                .find(|s| s.id == id)
                .map(|s| SnapshotRef {
                    id: s.id,
                    revision: s.revision,
                })
        };
        if let (Some(a), Some(b)) = (get(h.before), get(h.after)) {
            let term = h.term.trim().to_owned();
            h.result = None;
            self.notice.clear();
            self.send(Work::Compare(a, b, term));
        }
    }
    pub fn history_view(&mut self, ui: &mut Ui<'_>, w: f32) {
        let t = ui.theme();
        let h = &mut self.history;
        let u = &self.prefs.unit;
        let mut run = false;
        ui.column().fill().bg(t.muted).p(22).gap(14).children(|ui| {
            ui.row().w_fill().gap(12).children(|ui| {
                ui.heading("历史快照对比");
                ui.badge(format!("{} 份完整快照", h.snapshots.len()));
                ui.spacer();
                if h.after != 0 {
                    let input = ui
                        .text_input(&mut h.term)
                        .placeholder("搜索目录路径或软件名称")
                        .max_length(120)
                        .w((w * 0.24).max(180.))
                        .disabled(self.pending)
                        .response();
                    run = ui.button("重新对比").primary().disabled(self.pending).clicked() || input.submitted();
                }
            });
            if h.after == 0 {
                ui.text("需要同一卷、同一来源的两份完整快照。请按 F5 采集，完成后再回来对比。");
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
                ui.text("基准快照");
                run |= ui.select(&mut h.before, &earlier).w_fill().disabled(self.pending).changed();
                ui.text("→ 对比快照");
                new_after = ui.select(&mut h.after, &later).w_fill().disabled(self.pending).changed();
            });
            if new_after {
                h.choose_base();
                run = true;
                return;
            }
            if run || self.pending {
                ui.text("正在核对目录和软件归属…").muted();
                return;
            }
            let Some(r) = &h.result else {
                ui.text(&self.notice).text_color(t.danger);
                return;
            };
            let a = h.snapshots.iter().find(|s| s.id == h.before).unwrap();
            let used = |s: &Snapshot| s.volume_used_bytes.as_ref()?.parse::<i128>().ok();
            let volume = used(b).zip(used(a)).map(|(b, a)| b - a);
            ui.row().w_fill().gap(12).children(|ui| {
                for (label, value) in [
                    ("磁盘已用变化", delta(volume, u)),
                    (
                        "可比目录净变化",
                        delta(r.directory_net_bytes.as_ref().and_then(|n| n.parse().ok()), u),
                    ),
                    ("目录数量变化", format!("{:+}", i64::from(b.count) - i64::from(a.count))),
                ] {
                    ui.column().w_fill().p(16).rounded_md().bg(t.background).gap(6).children(|ui| {
                        ui.text(label).muted();
                        ui.text(value).text_size(22).font_semibold();
                    });
                }
            });
            ui.text(&h.coverage).muted();
            ui.row().w_fill().gap(8).children(|ui|{
            ui.segmented(&mut h.group).children(|g| {
                g.item(0, "目录增长");
                g.item(1, "目录减少");
                g.item(2, "仅一次可见");
                g.item(3, "软件增长");
                g.item(4, "软件减少");
            });
            ui.spacer();ui.checkbox(&mut h.trend,"卷趋势");
            if h.group!=2{ui.checkbox(&mut h.map,"矩形图");}
            });
            if h.trend{
                let points:Vec<_>=h.snapshots.iter().rev().filter(|s|s.source==b.source&&s.volume_id==b.volume_id&&s.scope==b.scope).map(|s|(format!("#{}  {}",s.id,date(Some(s.started as i64))),s.volume_used_bytes.clone())).collect();
                crate::charts::trend(ui,&points,u);
            }
            let rows = match h.group {
                0 => &r.directory_growth,
                1 => &r.directory_decline,
                2 => &r.visible_once,
                3 => &r.software_growth,
                _ => &r.software_decline,
            };
            if h.map&&h.group!=2{
                let items:Vec<_>=rows.iter().map(|v|{
                    let n=v.delta_bytes.as_ref().and_then(|s|s.parse::<i128>().ok());
                    (v.name.as_str(),n.unwrap_or(0).unsigned_abs() as f64,delta(n,u))
                }).collect();
                crate::charts::treemap(ui,&items);
                return;
            }
            ui.column().fill().rounded_md().bg(t.background).p(14).gap(8).children(|ui| {
                ui.row().w_fill().gap(10).children(|ui| {
                    ui.text(if h.group < 3 { "目录路径" } else { "软件名称" }).w_fill().muted();
                    for label in ["基准占用", "对比占用", "变化"] {
                        ui.text(label).w(128).muted();
                    }
                });
                ui.separator();
                if rows.is_empty() {
                    ui.text("没有符合当前条件的变化。请检查上方大小覆盖情况，必要时补算后再采集。")
                        .muted();
                }
                ui.list(rows.len()).row_height(40.).fill().row_key(|i| &rows[i].key).show(|ui, i| {
                    let row = &rows[i];
                    ui.row().fill().gap(10).children(|ui| {
                        ui.text(&row.name).w_fill().truncate().tooltip(&row.name).selectable();
                        ui.text(amount(row.before_bytes.as_deref(), u)).w(128);
                        ui.text(amount(row.after_bytes.as_deref(), u)).w(128);
                        let n = row.delta_bytes.as_ref().and_then(|v| v.parse().ok());
                        let label = match row.state {
                            "only_after" => "仅后次可见".into(),
                            "only_before" => "仅前次可见".into(),
                            _ => delta(n, u),
                        };
                        ui.text(label)
                            .w(128)
                            .font_semibold()
                            .text_color(if n.is_some_and(|v| v > 0) { t.danger } else { t.accent });
                    });
                });
            });
            ui.text("每组最多显示 50 项。搜索只筛选排行，净变化按可比目录去重计算。仅一次可见可能源于索引变化。")
                .muted();
        });
        if run && !self.pending {
            self.compare();
        }
    }
}
