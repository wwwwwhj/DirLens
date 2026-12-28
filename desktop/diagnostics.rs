use crate::{
    Lens,
    theme::{self, MeterKind, Palette},
    zh::amount,
};
use cpui::{IconName as Icon, Sizing, Ui};
use dir_lens::{
    diagnostics::{Policy, Pressure, VirtualMemory, system_directory},
    settings::Unit,
};

impl Lens {
    pub fn diagnostics_view(&mut self, ui: &mut Ui<'_>) {
        let report = match &self.memory {
            Some(Ok(report)) => report,
            Some(Err(error)) => {
                ui.empty("虚拟内存检测失败")
                    .description(format!("无法读取 Windows 分页信息。{error}"));
                return;
            }
            None => {
                ui.empty(if self.pending {
                    "正在检测虚拟内存…"
                } else {
                    "未能启动检测"
                });
                return;
            }
        };
        let mut open_settings = false;
        let (_, area) = ui
            .scroll()
            .fill()
            .p(20)
            .gap(16)
            .children_with_response(|ui| {
                ui.row().w_fill().gap(12).children(|ui| {
                    ui.text("虚拟内存").text_size(20).font_semibold();
                    theme::pill(ui, "全部驱动器", Palette::of(&ui.theme()).neutral);
                    ui.spacer();
                    ui.text(format!(
                        "检测于 {}",
                        report.checked_at.format("%Y-%m-%d %H:%M:%S")
                    ))
                    .tabular_nums(true)
                    .muted();
                });
                open_settings = guidance(ui, report, &self.prefs.unit);
                memory_view(ui, report, &self.prefs.unit);
            });
        self.scroll.track(area);
        if open_settings
            && !system_directory().is_some_and(|dir| {
                crate::preferences::open_url(&format!(r"{dir}\SystemPropertiesAdvanced.exe"))
            })
        {
            self.toast(
                "无法打开高级系统设置，请在开始菜单搜索「查看高级系统设置」。",
                cpui::Tone::Warning,
            );
        }
    }
}

fn guidance(ui: &mut Ui<'_>, report: &VirtualMemory, unit: &Unit) -> bool {
    let p = Palette::of(&ui.theme());
    let size = |n: u64| amount(Some(&n.to_string()), unit);
    let mut open = false;
    ui.column().w_fill().bg(p.card).rounded(10).bordered().p(16).gap(9).children(|ui| {
        let pressure = report.system.as_ref().map_or(Pressure::Unknown, |s| s.pressure());
        let (label, colors) = match pressure {
            Pressure::Critical => ("空间告急", p.danger),
            Pressure::Low => ("空间偏低", p.suspect),
            Pressure::Growth => ("留意扩容", p.suspect),
            Pressure::Normal => ("未触发预警", p.safe),
            Pressure::Unknown => ("余量未知", p.neutral),
        };
        ui.row().w_fill().gap(10).children(|ui| {
            ui.text("系统盘建议").text_size(15).font_semibold();
            theme::pill(ui, label, colors);
            ui.spacer();
            open = ui.button("打开高级系统设置").small().icon(Icon::Gear)
                .tooltip("打开 Windows 设置窗口，由你决定是否更改").clicked();
        });
        if let Some(s) = &report.system {
            let policy = match s.policy {
                Policy::Automatic => "自动选择驱动器".into(),
                Policy::Managed => "系统管理".into(),
                Policy::Custom { initial, maximum } if initial == maximum => format!("固定 {}", size(maximum)),
                Policy::Custom { initial, maximum } => format!("{} 至 {}", size(initial), size(maximum)),
                Policy::Unlisted => "未指定系统盘".into(),
                Policy::Unknown => "未能读取".into(),
            };
            let free = s.free.map(size).unwrap_or_else(|| "未知".into());
            ui.text(format!("{} 可用 {free}　·　分页文件占用 {}　·　已保存配置　{policy}", s.root, size(s.allocated)))
                .w_fill().tabular_nums(true);
            let action = match pressure {
                Pressure::Critical => "先保存工作，暂停大文件下载和构建，移走可迁移的个人文件，给系统腾出操作空间。",
                Pressure::Low => "先用「空间分析」查找可迁移的大文件，避免继续写满系统盘。",
                Pressure::Growth => "分页文件可能继续占用系统盘。若经常运行高内存负载，可提前调整分页文件位置。",
                Pressure::Normal if s.policy == Policy::Unknown => "请在高级系统设置中核对分页文件是否会自动扩容。",
                Pressure::Normal => "目前无需为腾出系统盘空间而缩小分页文件。建议在日常高负载后再次检测。",
                Pressure::Unknown => "请先在资源管理器中确认系统盘剩余空间，再决定是否调整。",
            };
            ui.text(action).w_fill();
            if let Some((root, free)) = &s.alternative {
                ui.text(format!("可优先核对 {root}（可用 {}）。先在该盘启用「系统管理的大小」，确认生效后再考虑限制系统盘。", size(*free)))
                    .w_fill().text_color(p.accent_fg);
            } else if s.consider_move() {
                ui.text("未找到余量更充足且能容纳当前分页文件的其他固定卷。先释放磁盘空间，保留分页能力。").w_fill();
            }
        } else {
            ui.text("无法确定 Windows 所在驱动器，请手动核对系统盘和分页文件位置。").w_fill();
        }
        if report.commit_limit > 0 && report.committed as f64 / report.commit_limit as f64 >= 0.9 {
            ui.text("系统提交量已达上限的 90% 或以上。先保存工作并关闭不需要的高内存应用，暂勿缩小分页文件。")
                .w_fill().text_color(p.danger.1);
        }
        ui.collapsible("如何调整分页文件并验证结果").default_open(pressure == Pressure::Critical).children(|ui| {
            ui.text("1. 打开高级系统设置，在「性能 → 设置 → 高级 → 虚拟内存 → 更改」中记下原配置。").w_fill();
            ui.text("2. 若要分盘管理，取消自动管理所有驱动器。先选其他空间充足的本地固定盘，选「系统管理的大小」，点击「设置」并确定。").w_fill();
            ui.text("3. 按提示重启并重新检测，确认目标盘已启用。再核对「启动和故障恢复 → 设置」中的转储类型。内核或完整转储可能需要较大的分页文件。").w_fill();
            ui.text("4. 确认能满足高负载时的提交峰值和转储需求后，可选系统盘 → 自定义大小，填入初始值和最大值（MB），两者相同即固定大小。点击「设置」后确定，重启再核对。").w_fill();
            ui.text("不要直接删除 pagefile.sys 或关闭所有分页文件。若出现内存不足，请恢复原配置并重启。").w_fill();
            ui.text("目录镜将可用空间不超过 2 GB 视为告急，不足 10 GB 视为偏低。自动管理且不足 20 GB，或扩容至设定上限后可能不足 10 GB 时，提示留意扩容。")
                .w_fill().text_sm().muted();
        });
    });
    open
}

fn memory_view(ui: &mut Ui<'_>, report: &VirtualMemory, unit: &Unit) {
    let p = Palette::of(&ui.theme());
    let size = |n: u64| amount(Some(&n.to_string()), unit);
    let allocated: u64 = report.files.iter().map(|f| f.allocated).sum();
    let used: u64 = report.files.iter().map(|f| f.used).sum();
    ui.row().w_fill().gap(16).children(|ui| {
        for (title, label, value, total, detail) in [
            (
                "分页文件磁盘占用",
                "已使用",
                used,
                allocated,
                format!("当前使用 {}，其余空间由系统预留", size(used)),
            ),
            (
                "系统提交上限",
                "已提交",
                report.committed,
                report.commit_limit,
                format!(
                    "当前已提交 {}，开机以来峰值 {}",
                    size(report.committed),
                    size(report.commit_peak)
                ),
            ),
        ] {
            ui.column()
                .w_fill()
                .bg(p.card)
                .bordered()
                .rounded(10)
                .p(18)
                .gap(10)
                .children(|ui| {
                    let ratio = value as f64 / total.max(1) as f64;
                    ui.row().w_fill().children(|ui| {
                        ui.text(title).font_medium();
                        if total > 0 {
                            ui.spacer();
                            ui.text(format!("{label} {}", theme::short_pct(ratio)))
                                .text_color(p.accent_fg)
                                .tabular_nums(true);
                        }
                    });
                    ui.text(size(total))
                        .text_size(24)
                        .font_semibold()
                        .tabular_nums(true);
                    if total > 0 {
                        theme::meter_bar(ui, title, ratio, Sizing::FILL, 7., MeterKind::Usage);
                        ui.text(detail).w_fill().tabular_nums(true).muted();
                    } else {
                        ui.text("未检测到活动分页文件").muted();
                    }
                });
        }
    });
    ui.column()
        .w_fill()
        .bg(p.card)
        .bordered()
        .rounded(10)
        .p(16)
        .gap(10)
        .children(|ui| {
            ui.row().w_fill().gap(8).children(|ui| {
                ui.icon(Icon::HardDrive).size(18).text_color(p.accent_fg);
                ui.text("分页文件明细").text_size(15).font_semibold();
                ui.spacer();
                ui.text(format!("共 {} 个文件", report.files.len())).muted();
            });
            if report.files.is_empty() {
                ui.text("Windows 当前没有报告正在使用的分页文件。").muted();
                return;
            }
            let columns = |ui: &mut Ui<'_>, label: &str, values: [String; 4], header: bool| {
                ui.row()
                    .w_fill()
                    .px(10)
                    .h(if header { 34 } else { 42 })
                    .gap(8)
                    .bg(if header { p.toolbar } else { p.card })
                    .rounded(6)
                    .children(|ui| {
                        ui.text(label)
                            .w_fill()
                            .truncate()
                            .tooltip(label)
                            .when(header, |s| s.muted());
                        for value in values {
                            ui.row().w_fill().justify_end().children(|ui| {
                                ui.text(&value)
                                    .tabular_nums(true)
                                    .when(header, |s| s.muted());
                            });
                        }
                    });
            };
            columns(
                ui,
                "文件路径",
                ["磁盘占用", "当前使用", "使用峰值", "所在盘可用"].map(String::from),
                true,
            );
            for file in &report.files {
                columns(
                    ui,
                    &file.path,
                    [
                        size(file.allocated),
                        size(file.used),
                        size(file.peak),
                        file.drive_free.map(size).unwrap_or_else(|| "未知".into()),
                    ],
                    false,
                );
            }
            ui.separator();
            ui.text("磁盘占用包含预留空间。即使当前使用量很小，也不能把差额当作可清理空间。")
                .w_fill()
                .muted();
        });
    ui.text(format!(
        "物理内存 {}。系统提交上限由物理内存和分页文件共同支撑，可能随分页文件扩展而变化。",
        size(report.physical)
    ))
    .w_fill()
    .muted();
}
