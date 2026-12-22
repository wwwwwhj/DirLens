use crate::{Lens, Tab, Work, tree::Load, zh::*};
use cpui::{Color, Font, Painter, Rect, Sizing, Ui};
use dir_lens::{
    db::Page,
    insights::StorageInsights,
    model::{Directory, LargeFileItem},
    settings::Unit,
};

#[derive(Default)]
pub struct Space {
    pub map: Option<Page>,
    pub groups: Option<Box<crate::catalog::CatalogView>>,
    pub trend: Option<(String, Vec<(String, Option<String>)>)>,
    files: FileFilters,
    map_groups: bool,
    pub large: Option<Vec<LargeFileItem>>,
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
pub(crate) const COLORS: [u32; 7] = [
    0x155bb9, 0x087b80, 0x5445aa, 0x2677ae, 0xac5126, 0x33685e, 0x794782,
];
fn tile(p: &mut Painter<'_>, i: usize, r: Rect, d: &Directory, u: &Unit, focus: bool) {
    if r.w < 3. || r.h < 3. {
        return;
    }
    let bg = Color::hex(COLORS[i % COLORS.len()]);
    p.rounded(
        Rect::new(r.x + 1., r.y + 1., r.w - 2., r.h - 2.),
        5.,
        if focus {
            bg.mix(Color::hex(0xffffff), 0.13)
        } else {
            bg
        },
    );
    if r.h < 28. || r.w < 42. {
        return;
    }
    let f = Font::ui(if r.w > 210. && r.h > 80. { 18. } else { 13. }).bold();
    let mut name = d.name.clone();
    if p.measure(f, &name) > r.w - 20. {
        name = name.chars().take((r.w / 20.) as usize - 1).collect();
        name.push('…');
    }
    let white = Color::hex(0xffffff);
    if p.measure(f, &name) <= r.w - 12. {
        p.text(f, (r.x + 8., r.y + 6.), name, white);
    }
    let size = format!(
        "{}{}",
        if d.size_state == "partial" {
            "≥ "
        } else {
            ""
        },
        amount(d.bytes.as_deref(), u)
    );
    if r.h >= 58. && p.measure(Font::ui(12.), &size) < r.w - 18. {
        p.text(Font::ui(12.), (r.x + 8., r.y + 31.), size, white);
    }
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
            _ => return,
        };
        self.notice.clear();
        self.send(work);
    }
    pub fn space_view(&mut self, ui: &mut Ui<'_>, w: f32) {
        let t = ui.theme();
        let Some(snap) = self.snap.as_ref().filter(|s| s.require_current().is_ok()) else {
            ui.column().fill().center().children(|ui| {
                ui.heading("空间分析");
                ui.text("请按 F5 采集当前盘的完整快照。");
            });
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
        ui.column().fill().p(22).gap(14).bg(t.muted).children(|ui| {
            ui.row().w_fill().gap(14).children(|ui| {
                ui.heading("空间分析");
                ui.spacer();
                ui.row().disabled(self.pending).children(|ui| {
                    switch = ui.segmented(&mut s.mode).children(|g| {
                        g.item(0, "目录分布");
                        g.item(1, "大文件");
                        g.item(2, "软件占用");
                        g.item(3, "空间洞察");
                    });
                });
                force = ui.button("刷新分析").disabled(self.pending).clicked();
            });
            let used = snap.volume_used_bytes.as_deref();
            let total = snap.volume_total_bytes.as_deref();
            ui.column()
                .w_fill()
                .p(16)
                .gap(12)
                .rounded_md()
                .bg(t.background)
                .children(|ui| {
                    ui.row().w_fill().gap(18).children(|ui| {
                        ui.text(format!("{}  已用 {}", snap.scope, amount(used, u)))
                            .text_size(18)
                            .font_semibold();
                        ui.text(format!("共 {}", amount(total, u))).muted();
                        ui.spacer();
                        ui.text(format!(
                            "{} 个目录   ·   {} 个缺少大小",
                            count(snap.count),
                            count(snap.missing_size_count)
                        ))
                        .muted();
                    });
                    let number = |n: Option<&str>| n?.parse::<f64>().ok();
                    if let Some((a, b)) = number(used).zip(number(total)).filter(|(_, b)| *b > 0.) {
                        ui.progress((a / b).clamp(0., 1.)).w_fill();
                    }
                });
            if self.pending {
                ui.text("正在后台分析…").muted();
                return;
            }
            if !self.notice.is_empty() {
                ui.text(&self.notice).text_color(t.danger);
            }
            match s.mode {
                0 => {
                    ui.row().w_fill().gap(10).children(|ui| {
                        if ui
                            .button("上一级")
                            .small()
                            .disabled(s.trail.is_empty())
                            .clicked()
                        {
                            s.trail.pop();s.trend=None;
                            force = true;
                        }
                        ui.text(s.trail.last().map_or(&snap.scope, |v| &v.1))
                            .w_fill()
                            .truncate();
                        if let Some(d)=s.map.as_ref().and_then(|p|p.rows.get(s.selected)){
                            if ui.button("同路径历史").small().clicked(){if s.trend.as_ref().is_some_and(|v|v.0==d.path){s.trend=None;}else{trend=Some(d.path.clone());}}
                        }
                        if w>980.{ui.text("本层前 100 个子目录 · 不含直属文件").muted();}
                    });
                    let Some(map) = &s.map else { return };
                    let rows = &map.rows;
                    if let Some((name,points))=&s.trend && rows.get(s.selected).is_some_and(|r|&r.path==name){
                        crate::charts::trend(ui,points,u);
                    }
                    let weights: Vec<_> = rows
                        .iter()
                        .enumerate()
                        .filter_map(|(i, d)| {
                            let n = d.bytes.as_ref()?.parse::<f64>().ok()?;
                            (n > 0.).then_some((i, n))
                        })
                        .collect();
                    ui.row().fill().gap(14).children(|ui| {
                        if weights.is_empty() {
                            ui.column().fill().center().children(|ui| {
                                ui.text("暂无已知正值可绘制").font_semibold();
                                ui.text("大小缺失时可从目录树补算。").muted();
                            });
                        } else {
                            let mouse = ui.pointer();
                            ui.canvas(Sizing::FILL, Sizing::FILL)
                                .track_pointer()
                                .paint(|p| {
                                    let (width, height) = p.size();
                                    let r = p.response();
                                    let area = r.rect();
                                    split(
                                        &weights,
                                        Rect::new(0., 0., width, height),
                                        &mut |i, b| {
                                            let over = r.hovered()
                                                && mouse.is_some_and(|(x, y)| {
                                                    let (x, y) = (x - area.x, y - area.y);
                                                    x >= b.x
                                                        && x < b.x + b.w
                                                        && y >= b.y
                                                        && y < b.y + b.h
                                                });
                                            if over && r.clicked() {
                                                s.selected = i;
                                            }
                                            tile(p, i, b, &rows[i], u, over || s.selected == i);
                                        },
                                    );
                                });
                        }
                        ui.column()
                            .w((w * 0.32).clamp(278., 420.))
                            .h_fill()
                            .p(14)
                            .gap(10)
                            .bg(t.background)
                            .rounded_md()
                            .children(|ui| {
                                ui.text("按逻辑占用排序").font_semibold();
                                ui.list(rows.len())
                                    .fill()
                                    .row_height(36.)
                                    .row_key(|i| rows[i].id)
                                    .show(|ui, i| {
                                        let d = &rows[i];
                                        let bg = if i == s.selected {
                                            t.background.mix(t.accent, 0.12)
                                        } else {
                                            t.background
                                        };
                                        let (_, r) = ui
                                            .row()
                                            .fill()
                                            .px(6)
                                            .bg(bg)
                                            .gap(8)
                                            .children_with_response(|ui| {
                                                ui.text("●").text_color(Color::hex(
                                                    COLORS[i % COLORS.len()],
                                                ));
                                                ui.text(&d.name)
                                                    .w_fill()
                                                    .truncate()
                                                    .tooltip(&d.path);
                                                ui.text(format!(
                                                    "{}{}",
                                                    if d.size_state == "partial" {
                                                        "≥ "
                                                    } else {
                                                        ""
                                                    },
                                                    amount(d.bytes.as_deref(), u)
                                                ))
                                                .tabular_nums(true);
                                            });
                                        if r.clicked() {
                                            s.selected = i;
                                        }
                                    });
                                if let Some(d) = rows.get(s.selected) {
                                    ui.separator();
                                    ui.text(&d.path).w_fill().truncate().tooltip(&d.path);
                                    ui.text(&d.attribution.classification.summary)
                                        .w_fill()
                                        .truncate()
                                        .muted();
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
                    ui.text("面积仅表示图中已知大小的相对比例，≥ 表示已知下限。颜色用于区分目录。")
                        .muted();
                }
                1=>{if let Some(files)=&s.large{path=s.files.show(ui,files,u);}}
                2=>{if let Some(book)=&s.groups{
                    let groups=&book.groups;
                    ui.row().w_fill().gap(12).children(|ui|{
                        ui.text("软件占用已去重，选择软件查看关联目录。").w_fill().muted();
                        ui.segmented(&mut s.map_groups).children(|g|{g.item(false,"列表");g.item(true,"矩形图");});
                    });
                    if s.map_groups{
                        let items:Vec<_>=groups.iter().take(100).map(|g|(g.1.as_str(),g.3.as_ref().and_then(|v|v.parse().ok()).unwrap_or(0.),amount(g.3.as_deref(),u))).collect();
                        if let Some(i)=crate::charts::treemap(ui,&items){group=Some((groups[i].0.clone(),groups[i].1.clone()));}
                    }else{
                        let size=|g:&Option<String>|g.as_ref().and_then(|v|v.parse::<f64>().ok()).unwrap_or(0.);
                        let peak=groups.first().map_or(1.,|g|size(&g.3).max(1.));
                        ui.list(groups.len()).fill().row_height(46.).show(|ui,i|{
                            let (id,title,n,bytes)=&groups[i];
                            ui.row().fill().px(14).bg(t.background).gap(14).children(|ui|{
                                ui.text(title).w_fill().truncate().tooltip(title);
                                ui.progress(size(bytes)/peak).w(104);ui.text(amount(bytes.as_deref(),u)).w(110);
                                ui.text(format!("{n} 个目录")).muted().w(110);
                                if ui.button("查看目录").small().clicked(){group=Some((id.clone(),title.clone()));}
                            });
                        });
                    }
                }}
                _ => {
                    if let Some(report) = &s.insights {
                        ui.scroll().fill().gap(12).children(|ui| {
                            for warning in &report.warnings {
                                ui.text(warning).text_color(t.danger);
                            }
                            ui.text("维护分级  ·  仅供核查，不能视为可释放空间")
                                .font_semibold();
                            for tier in &report.regret_tiers {
                                ui.collapsible(format!(
                                    "{}    ·    {} 项    ·    {}",
                                    tier.title,
                                    tier.item_count,
                                    amount(tier.known_bytes.as_deref(), u)
                                ))
                                .children(|ui| {
                                    ui.text(tier.description).muted();
                                    if tier.missing_size_count>0{ui.text(format!("{} 项大小未知",tier.missing_size_count)).muted();}
                                    for item in &tier.items {
                                        ui.text(format!(
                                            "{}    {}",
                                            item.path,
                                            amount(item.bytes.as_deref(), u)
                                        ))
                                        .selectable();
                                        ui.text(&item.reason).muted();
                                        if item.node_id.is_some()&&ui.button("目录详情").small().clicked(){path=Some(item.path.clone());}
                                        crate::inspector::commands(ui,&item.commands);
                                        if let Some(note) = &item.precondition {
                                            ui.text(note).text_color(t.danger);
                                        }
                                    }
                                });
                            }
                            ui.separator();
                            ui.text("重点位置").font_semibold();
                            for card in &report.hotspots {
                                ui.column()
                                    .w_fill()
                                    .bg(t.background)
                                    .rounded_md()
                                    .p(14)
                                    .gap(6)
                                    .children(|ui| {
                                        ui.text(format!(
                                            "{}   ·   {}",
                                            card.title,
                                            amount(card.bytes.as_deref(), u)
                                        ))
                                        .font_semibold();
                                        ui.text(&card.path).selectable();
                                        ui.text(&card.note).muted();
                                        if card.node_id.is_some()&&ui.button("目录详情").small().clicked(){path=Some(card.path.clone());}
                                        crate::inspector::commands(ui,&card.commands);
                                    });
                            }
                            ui.text("较早的下载和安装包").font_semibold();
                            use dir_lens::insights::CheckStatus::*;
                            let status=|v|match v {Complete=>"完整",Partial=>"部分",Skipped=>"已跳过",Failed=>"失败"};
                            let downloads=&report.old_downloads;let installers=&report.old_installers;
                            ui.text(format!("历史下载（{}）  {} 项   逻辑 {}   本地 {}    ·    安装包（{}）  {}",status(downloads.status),downloads.file_count,amount(Some(&downloads.known_bytes),u),amount(downloads.local_bytes.as_deref(),u),status(installers.status),amount(Some(&installers.total_bytes),u)));
                            ui.text(installers.excluded_exe_note).muted();
                            for f in &report.old_downloads.items {
                                ui.text(format!(
                                    "{}   ·   {} 天   ·   {}",
                                    f.path,
                                    f.age_days,
                                    amount(Some(&f.bytes), u)
                                ))
                                .selectable();
                            }
                            for f in &report.old_installers.items {
                                ui.text(format!(
                                    "{}   ·   {} 天   ·   {}",
                                    f.path,
                                    f.age_days,
                                    amount(Some(&f.bytes), u)
                                ))
                                .selectable();
                            }
                        });
                    }
                }
            }
        });
        if let Some(p) = path {
            self.locate(p);
        } else if let Some((key, name)) = group {
            self.open_group(key, name, None);
        } else if let Some(p) = trend {
            self.send(Work::PathTrend(p));
        } else if let Some((id, path)) = focus {
            self.remember();
            self.tab = Tab::Tree;
            self.reset();
            self.focus = Some(path);
            self.tree.filter.root = Some(id);
            self.load(Load::Root);
        } else if force || switch {
            self.space_request(force);
        }
    }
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
    fn show(&mut self, ui: &mut Ui<'_>, files: &[LargeFileItem], u: &Unit) -> Option<String> {
        let mut counts = std::collections::BTreeMap::new();
        for f in files {
            *counts.entry(f.bytes.as_str()).or_insert(0usize) += 1;
        }
        let mut target = None;
        let t = ui.theme();
        ui.row().w_fill().gap(12).children(|ui| {
            ui.text_input(&mut self.term)
                .placeholder("搜索文件路径")
                .max_length(256)
                .w_fill();
            let kinds: Vec<_> = KINDS.iter().enumerate().map(|(i, p)| (i, p.0)).collect();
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
        ui.text(format!("匹配 {} / {} 项  ·  实时索引前 1,000 项。同大小按筛选前的精确字节数分组，不代表内容重复。",rows.len(),files.len())).muted();
        if rows.is_empty() {
            ui.text("没有匹配的文件，请检查筛选条件和文件大小索引。");
        }
        ui.list(rows.len()).fill().row_height(66.).show(|ui, i| {
            let f = rows[i];
            let attr = dir_lens::inspect::decode_attributes(f.attributes);
            let (parent, name) = f.path.rsplit_once('\\').unwrap_or(("", &f.path));
            let mut badges = vec![KINDS[kind(&f.path)].0];
            for (yes, label) in [
                (attr.cloud_placeholder, "云占位"),
                (attr.cloud_partial, "按需缓存"),
                (attr.sparse, "稀疏"),
                (attr.compressed, "压缩"),
                (attr.reparse_point, "重解析点"),
            ] {
                if yes {
                    badges.push(label);
                }
            }
            ui.row()
                .fill()
                .px(12)
                .bg(t.background)
                .gap(12)
                .children(|ui| {
                    ui.column().w_fill().gap(3).children(|ui| {
                        ui.text(name)
                            .font_semibold()
                            .w_fill()
                            .truncate()
                            .tooltip(&f.path);
                        ui.text(parent).w_fill().truncate().muted().tooltip(&f.path);
                    });
                    let info = badges.join(" · ");
                    ui.text(&info).w(132).truncate().tooltip(&info);
                    ui.text(amount(Some(&f.bytes), u))
                        .w(110)
                        .tooltip(format!("{} B", f.bytes));
                    ui.text(date(f.modified)).muted().w(135);
                    if ui
                        .button("定位")
                        .small()
                        .disabled(parent.len() <= 2 || parent.contains('�'))
                        .clicked()
                    {
                        target = Some(parent.to_owned());
                    }
                });
        });
        target
    }
}
