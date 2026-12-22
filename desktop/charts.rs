use crate::{
    space::{COLORS, split},
    zh::*,
};
use cpui::{Color, Font, Rect, Sizing, Ui};
use dir_lens::settings::Unit;

pub fn trend(ui: &mut Ui<'_>, points: &[(String, Option<String>)], unit: &Unit) {
    let peak = points
        .iter()
        .filter_map(|(_, v)| v.as_ref()?.parse::<f64>().ok())
        .fold(1., f64::max);
    ui.scroll()
        .w_fill()
        .h((points.len() as f32 * 30. + 12.).min(146.))
        .gap(6)
        .children(|ui| {
            for (title, val) in points {
                ui.row().w_fill().gap(10).h(24).children(|ui| {
                    ui.text(title).w(208);
                    if let Some(n) = val.as_ref().and_then(|v| v.parse::<f64>().ok()) {
                        ui.progress(n / peak).w_fill();
                    } else {
                        ui.text("无可比数据").muted().w_fill();
                    }
                    ui.text(amount(val.as_deref(), unit)).w(116);
                });
            }
        });
}
pub fn treemap(ui: &mut Ui<'_>, items: &[(&str, f64, String)]) -> Option<usize> {
    let weights: Vec<_> = items
        .iter()
        .enumerate()
        .filter(|(_, v)| v.1 > 0.)
        .map(|(i, v)| (i, v.1))
        .collect();
    if weights.is_empty() {
        ui.text("没有已知的非零占用。").muted();
        return None;
    }
    let mouse = ui.pointer();
    let mut click = None;
    let mut hovered = None;
    ui.canvas(Sizing::FILL, Sizing::FILL)
        .track_pointer()
        .paint(|p| {
            let (w, h) = p.size();
            let r = p.response();
            let a = r.rect();
            split(&weights, Rect::new(0., 0., w, h), &mut |i, b| {
                if b.w < 3. || b.h < 3. {
                    return;
                }
                let over = r.hovered()
                    && mouse.is_some_and(|(x, y)| {
                        x >= a.x + b.x
                            && x < a.x + b.x + b.w
                            && y >= a.y + b.y
                            && y < a.y + b.y + b.h
                    });
                if over {
                    hovered = Some(i);
                    if r.clicked() {
                        click = Some(i);
                    }
                }
                let bg = Color::hex(COLORS[i % COLORS.len()]);
                let white = Color::hex(0xffffff);
                p.rounded(
                    Rect::new(b.x + 1., b.y + 1., b.w - 2., b.h - 2.),
                    5.,
                    if over { bg.mix(white, 0.18) } else { bg },
                );
                let (name, _, detail) = &items[i];
                let f = Font::ui(13.).bold();
                if b.h > 28. && b.w > 54. {
                    let name = name.rsplit('\\').next().unwrap_or(name);
                    let mut label = name.to_string();
                    if p.measure(f, &label) > b.w - 14. {
                        label = name.chars().take((b.w / 16.) as usize - 2).collect();
                        label.push('…');
                    }
                    if p.measure(f, &label) < b.w - 12. {
                        p.text(f, (b.x + 7., b.y + 6.), label, white);
                    }
                    if b.h > 50. && p.measure(f, detail) < b.w - 14. {
                        p.text(f, (b.x + 7., b.y + 27.), detail, white);
                    }
                }
            });
        });
    let detail = hovered.map_or_else(
        || "悬停查看完整名称及数值".to_owned(),
        |i| format!("{}   ·   {}", items[i].0, items[i].2),
    );
    ui.text(&detail).w_fill().truncate().tooltip(&detail);
    click
}
