use crate::{
    icons,
    theme::{self, Palette},
    view::WorkspaceScroll,
    zh::amount,
};
use cpui::{IconName as Icon, Ui};
use dir_lens::{db::ProjectUsage, settings::Unit};
use std::path::Path;

pub(super) fn show(
    ui: &mut Ui<'_>,
    rows: &[ProjectUsage],
    unit: &Unit,
    scroll: &mut WorkspaceScroll,
) -> Option<String> {
    let t = ui.theme();
    let p = Palette::of(&t);
    let mut query = None;
    let meter = (ui.window_size().0 * 0.16).clamp(90., 222.);
    let enter = theme::reveal(ui, "projects");
    ui.column()
        .fill()
        .bg(p.card)
        .bordered()
        .shadow_sm()
        .rounded(10)
        .p(14)
        .gap(10)
        .opacity(0.8 + enter * 0.2)
        .translate(0., (1. - enter) * 4.)
        .children(|ui| {
            ui.row().w_fill().gap(12).children(|ui| {
                icons::project(ui, 30.);
                ui.column().w_fill().gap(4).children(|ui| {
                    ui.heading("项目占用排行");
                    ui.text(
                        "仅统计依赖和构建产物，按直接父目录去重汇总。最多 100 项，≥ 表示已知下限。",
                    )
                    .text_sm()
                    .muted();
                });
                if ui
                    .button("全部开发目录")
                    .icon(Icon::ListTree)
                    .small()
                    .tooltip("在目录树中查看依赖、构建产物和开发工具相关目录")
                    .clicked()
                {
                    query = Some(String::new());
                }
            });
            if rows.is_empty() {
                ui.empty("没有可汇总的项目目录")
                    .icon(Icon::Code)
                    .description("当前快照中未识别到依赖或构建产物。");
                return;
            }
            ui.row()
                .w_fill()
                .px(10)
                .gap(12)
                .h(32)
                .rounded(6)
                .bg(p.toolbar)
                .text_color(t.muted_foreground)
                .text_size(12)
                .children(|ui| {
                    ui.text("排名").w(32);
                    ui.text("项目").w_fill();
                    ui.text("相对占用")
                        .w(meter)
                        .tooltip("以本列表占用最大的项目为基准");
                    ui.row().w(54).justify_end().children(|ui| {
                        ui.text("目录数");
                    });
                    ui.row().w(110).justify_end().children(|ui| {
                        ui.text("逻辑占用");
                    });
                    ui.row().w(84).center().children(|ui| {
                        ui.text("操作");
                    });
                });
            let size = |row: &ProjectUsage| row.bytes.as_ref()?.parse::<f64>().ok();
            let peak = size(&rows[0]).unwrap_or(0.).max(1.);
            let area = ui
                .list(rows.len())
                .fill()
                .row_height(48.)
                .scroll_smooth()
                .row_key(|i| rows[i].path.as_str())
                .show(|ui, i| {
                    let row = &rows[i];
                    let path = row.path.as_str();
                    let name = Path::new(path)
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or(path);
                    let bg = if i % 2 == 1 { p.grid_alt } else { p.card };
                    ui.row()
                        .fill()
                        .px(10)
                        .rounded(6)
                        .bg(bg)
                        .gap(12)
                        .hover(|s| s.bg(bg.mix(t.accent, 0.06)))
                        .children(|ui| {
                            ui.text(i + 1).w(32).tabular_nums(true).muted();
                            ui.row().w_fill().gap(9).children(|ui| {
                                icons::project(ui, 21.);
                                ui.column().w_fill().gap(3).children(|ui| {
                                    ui.text(name)
                                        .w_fill()
                                        .font_semibold()
                                        .truncate()
                                        .tooltip(name);
                                    ui.text(path)
                                        .w_fill()
                                        .text_sm()
                                        .muted()
                                        .truncate()
                                        .tooltip(path);
                                });
                            });
                            theme::meter_bar(
                                ui,
                                "project",
                                size(row).unwrap_or(0.) / peak,
                                meter.into(),
                                6.,
                                theme::MeterKind::Relative,
                            );
                            ui.row().w(54).justify_end().children(|ui| {
                                ui.text(row.count).tabular_nums(true).muted();
                            });
                            ui.row().w(110).justify_end().children(|ui| {
                                let prefix = if row.incomplete && row.bytes.is_some() {
                                    "≥ "
                                } else {
                                    ""
                                };
                                ui.text(format_args!(
                                    "{prefix}{}",
                                    amount(row.bytes.as_deref(), unit)
                                ))
                                .tabular_nums(true)
                                .font_medium();
                            });
                            let prefix = path.trim_end_matches('\\');
                            let clipped =
                                path.ends_with('…') || prefix.encode_utf16().count() >= 256;
                            if ui
                                .button("查看目录")
                                .small()
                                .w(84)
                                .disabled(clipped)
                                .tooltip(if clipped {
                                    "路径超出搜索长度，请通过目录树定位"
                                } else {
                                    "在目录树中筛选此路径下的开发目录"
                                })
                                .clicked()
                            {
                                // 限定完整目录段，避免 project 同时命中 project-old。
                                query = Some(format!("{prefix}\\"));
                            }
                        });
                });
            scroll.track(area);
        });
    query
}
