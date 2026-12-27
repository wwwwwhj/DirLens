use crate::{
    space::split,
    theme::{self, Palette},
    zh::*,
};
use cpui::{Color, Font, Painter, Rect, Sizing, Ui};
use dir_lens::settings::Unit;
use std::{borrow::Cow, time::Instant};

pub struct TreemapItem<'a> {
    pub name: &'a str,
    pub path: &'a str,
    pub weight: f64,
    pub detail: String,
}

pub struct TreemapEvent {
    pub clicked: Option<usize>,
    pub double_clicked: Option<usize>,
}

fn fit_text<'a>(p: &Painter<'_>, font: Font, text: &'a str, max_w: f32) -> Option<Cow<'a, str>> {
    if max_w <= 6.0 {
        return None;
    }
    if p.measure(font, text) <= max_w {
        return Some(Cow::Borrowed(text));
    }
    let mut candidate = String::with_capacity(text.len() + '…'.len_utf8());
    let (mut lo, mut hi) = (0, text.len());
    while lo < hi {
        let mid = text.ceil_char_boundary((lo + hi).div_ceil(2));
        candidate.clear();
        candidate.push_str(&text[..mid]);
        candidate.push('…');
        if p.measure(font, &candidate) <= max_w {
            lo = mid;
        } else {
            hi = text.floor_char_boundary(mid - 1);
        }
    }
    if lo == 0 {
        None
    } else {
        candidate.truncate(lo);
        candidate.push('…');
        Some(Cow::Owned(candidate))
    }
}

pub type TrendPoint = (String, Option<String>);

pub fn trend(
    ui: &mut Ui<'_>,
    points: &[TrendPoint],
    unit: &Unit,
    scroll: &mut crate::view::WorkspaceScroll,
) {
    let p = Palette::of(&ui.theme());
    let peak = points
        .iter()
        .filter_map(|(_, v)| v.as_ref()?.parse::<f64>().ok())
        .fold(1., f64::max);
    ui.column()
        .w_fill()
        .bg(p.card)
        .bordered()
        .shadow_sm()
        .rounded(10)
        .p(12)
        .gap(6)
        .children(|ui| {
            let (_, area) = ui
                .scroll()
                .w_fill()
                .h((points.len() as f32 * 28. + 8.).min(144.))
                .gap(6)
                .children_with_response(|ui| {
                    for (idx, (title, val)) in points.iter().enumerate() {
                        ui.row().w_fill().gap(10).h(22).children(|ui| {
                            ui.text(title).text_sm().tabular_nums(true).w(204);
                            if let Some(n) = val.as_ref().and_then(|v| v.parse::<f64>().ok()) {
                                theme::meter_bar(
                                    ui,
                                    ("trend", idx),
                                    n / peak,
                                    Sizing::FILL,
                                    6.,
                                    theme::MeterKind::Relative,
                                );
                            } else {
                                ui.text("无可比数据").text_sm().muted().w_fill();
                            }
                            ui.row().w(108).justify_end().children(|ui| {
                                ui.text(amount(val.as_deref(), unit))
                                    .text_sm()
                                    .tabular_nums(true);
                            });
                        });
                    }
                });
            scroll.track(area);
        });
}

pub fn treemap_canvas(
    ui: &mut Ui<'_>,
    key: &'static str,
    items: &[TreemapItem<'_>],
    selected: Option<usize>,
    footer_hint: Option<&str>,
) -> TreemapEvent {
    let t = ui.theme();
    let pal = Palette::of(&t);
    let weights: Vec<_> = items
        .iter()
        .enumerate()
        .filter(|(_, v)| v.weight.is_finite() && v.weight > 0.)
        .map(|(i, v)| (i, v.weight))
        .collect();
    if weights.is_empty() {
        ui.empty("没有已知的非零占用")
            .icon(cpui::IconName::HardDrive)
            .description("大小缺失时可从目录树点击「补算」。");
        return TreemapEvent {
            clicked: None,
            double_clicked: None,
        };
    }
    let total: f64 = weights.iter().map(|(_, weight)| weight).sum();
    let share = |item: &TreemapItem<'_>| theme::short_pct(item.weight / total);
    // 鼠标一次只会跨过两个区块，避免为整张图的每一项维护动画。
    let initial = || (None::<usize>, None::<usize>, Instant::now());
    let (current, previous, since) = ui.local((key, "hover"), initial);
    let fade = if current == previous {
        1.
    } else {
        theme::enter_progress(ui, since, 0.12)
    };
    let selected_fade = selected.map_or(1., |i| theme::reveal(ui, (key, "selected", i)));
    let mouse = ui.pointer();
    let mut clicked = None;
    let mut double_clicked = None;
    let mut hovered = None;
    ui.canvas(Sizing::FILL, Sizing::FILL)
        .track_pointer()
        .paint(|p| {
            let (w, h) = p.size();
            let r = p.response();
            let area = r.rect();
            split(&weights, Rect::new(0., 0., w, h), &mut |i, b| {
                if b.w < 4. || b.h < 4. {
                    return;
                }
                let inset = Rect::new(b.x + 2., b.y + 2., (b.w - 4.).max(1.), (b.h - 4.).max(1.));
                let over = r.hovered()
                    && mouse.is_some_and(|(x, y)| {
                        let (lx, ly) = (x - area.x, y - area.y);
                        lx >= b.x && lx < b.x + b.w && ly >= b.y && ly < b.y + b.h
                    });
                if over {
                    hovered = Some(i);
                    if r.double_clicked() {
                        double_clicked = Some(i);
                    } else if r.clicked() {
                        clicked = Some(i);
                    }
                }
                let is_sel = selected == Some(i);
                let hover = if current == Some(i) {
                    fade
                } else if previous == Some(i) {
                    1. - fade
                } else {
                    0.
                };
                let base = pal.treemap_swatch(i, is_sel);
                let fill = if is_sel {
                    base.mix(
                        Color::hex(0x004898),
                        0.24 * (1. - selected_fade) + 0.14 * hover,
                    )
                } else {
                    base.mix(pal.accent_fg, 0.12 * hover)
                };
                let radius = 8.0_f32.min(inset.w / 3.0).min(inset.h / 3.0);
                p.rounded(inset, radius, fill);
                let ink = if is_sel {
                    Color::hex(0xFFFFFF)
                } else {
                    t.foreground
                };
                if inset.h < 24. || inset.w < 38. {
                    return;
                }
                let item = &items[i];
                let display_name = item.name.rsplit('\\').next().unwrap_or(item.name);
                let roomy = inset.w > 220. && inset.h > 88.;
                let (pad, title_size) = if roomy {
                    (14., 17.)
                } else if inset.w < 72. || inset.h < 36. {
                    (5., 12.)
                } else {
                    (9., 13.)
                };
                let title_font = Font::ui(title_size).bold();
                let max_w = inset.w - 2. * pad;
                if let Some(label) = fit_text(p, title_font, display_name, max_w) {
                    p.text(title_font, (inset.x + pad, inset.y + pad), label, ink);
                }
                if inset.h >= 52. {
                    let meta_font = Font::ui(if roomy { 13. } else { 12. });
                    let full = format!("{} · {}", item.detail, share(item));
                    // 优先显示完整「大小 · 占比」，放不下时退回完整「大小」，绝不截断单位。
                    let chosen = [full.as_str(), item.detail.as_str()]
                        .into_iter()
                        .find(|s| p.measure(meta_font, s) <= max_w);
                    if let Some(text) = chosen {
                        p.text(
                            meta_font,
                            (inset.x + pad, inset.y + pad + title_size + 6.),
                            text,
                            if is_sel { ink } else { ink.alpha(0.86) },
                        );
                    }
                }
            });
        });
    if hovered != current {
        ui.local_mut((key, "hover"), initial, |h| {
            *h = (hovered, current, Instant::now())
        });
        ui.request_repaint();
    }
    if hovered.is_some() {
        ui.set_cursor(cpui::CursorIcon::Pointer);
    }
    if let Some(hint) = footer_hint {
        ui.row()
            .w_fill()
            .px(10)
            .py(6)
            .gap(8)
            .rounded(8)
            .bg(pal.card)
            .border(1, t.border)
            .children(|ui| {
                if let Some(i) = hovered {
                    let item = &items[i];
                    theme::swatch(ui, pal.treemap_swatch(i, false), 10.);
                    ui.text(item.path)
                        .text_sm()
                        .font_medium()
                        .w_fill()
                        .truncate()
                        .tooltip(item.path);
                    ui.text(&item.detail)
                        .text_sm()
                        .font_semibold()
                        .tabular_nums(true);
                    theme::pill(ui, share(item), (pal.selected_bg, pal.accent_fg));
                } else {
                    ui.text(hint).text_sm().muted();
                }
            });
    } else if let Some(i) = hovered {
        // 小区块放不下名称或大小时，悬停仍能核对完整路径和占比。
        let item = &items[i];
        theme::cursor_tooltip(
            ui,
            &format!("{}\n{} · {}", item.path, item.detail, share(item)),
        );
    }
    TreemapEvent {
        clicked,
        double_clicked,
    }
}

pub fn treemap(ui: &mut Ui<'_>, items: &[(&str, f64, String)]) -> Option<usize> {
    let wrapped: Vec<TreemapItem<'_>> = items
        .iter()
        .map(|(name, weight, detail)| TreemapItem {
            name,
            path: name,
            weight: *weight,
            detail: detail.clone(),
        })
        .collect();
    treemap_canvas(
        ui,
        "chart_tm",
        &wrapped,
        None,
        Some("悬停查看详情 · 点击区块查看对应项"),
    )
    .clicked
}
