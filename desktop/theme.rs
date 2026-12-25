use cpui::{Color, Easing, Motion, Sizing, Spring, Theme, Ui};
use dir_lens::model::{Deletability, JunkClass, RiskLevel, SystemScope};
use std::{hash::Hash, time::Instant};

/// 明暗双主题基准样式：保留 Alabaster / Warm Graphite 精密工作台层次，
/// 并确保按钮白字、强调色文字与弹窗遮罩在双主题下都拥有清晰对比度。
pub fn style(t: Theme) -> Theme {
    let base = t.with_font_size(13.).with_radius(8.);
    if base.is_dark() {
        Theme {
            background: Color::hex(0x17181C),
            foreground: Color::hex(0xF3F4F6),
            surface: Color::hex(0x212329),
            muted: Color::hex(0x2A2D35),
            muted_foreground: Color::hex(0x9CA3AF),
            border: Color::hex(0x2E313B),
            border_strong: Color::hex(0x434857),
            accent: Color::hex(0x0A84FF),
            accent_hover: Color::hex(0x389BFF),
            accent_active: Color::hex(0x0066CC),
            accent_foreground: Color::hex(0xFFFFFF),
            secondary: Color::hex(0x2A2D36),
            secondary_foreground: Color::hex(0xF3F4F6),
            danger: Color::hex(0xEF4444),
            danger_hover: Color::hex(0xF87171),
            danger_active: Color::hex(0xDC2626),
            danger_foreground: Color::hex(0xFFFFFF),
            success: Color::hex(0x22C55E),
            success_foreground: Color::hex(0x052E16),
            warning: Color::hex(0xF59E0B),
            warning_foreground: Color::hex(0x451A03),
            ring: Color::hex(0x0A84FF).alpha(0.40),
            shadow: Color::hex(0x000000).alpha(0.36),
            scrim: Color::hex(0x000000).alpha(0.52),
            selection: Color::hex(0x0A84FF).alpha(0.30),
            motion: 0.15,
            ..base
        }
    } else {
        Theme {
            background: Color::hex(0xFFFFFF),
            foreground: Color::hex(0x1D1D1F),
            surface: Color::hex(0xFFFFFF),
            muted: Color::hex(0xF3F4F6),
            muted_foreground: Color::hex(0x62626A),
            border: Color::hex(0xE4E5EA),
            border_strong: Color::hex(0xC5C8D0),
            accent: Color::hex(0x0066D6),
            accent_hover: Color::hex(0x0055B8),
            accent_active: Color::hex(0x004499),
            accent_foreground: Color::hex(0xFFFFFF),
            secondary: Color::hex(0xECEEF2),
            secondary_foreground: Color::hex(0x1D1D1F),
            danger: Color::hex(0xC92A2A),
            danger_hover: Color::hex(0xB02222),
            danger_active: Color::hex(0x931B1B),
            danger_foreground: Color::hex(0xFFFFFF),
            success: Color::hex(0x15803D),
            success_foreground: Color::hex(0x052E16),
            warning: Color::hex(0xC27803),
            warning_foreground: Color::hex(0x451A03),
            ring: Color::hex(0x007AFF).alpha(0.30),
            shadow: Color::hex(0x0F172A).alpha(0.08),
            scrim: Color::hex(0x1D1D1F).alpha(0.32),
            selection: Color::hex(0x007AFF).alpha(0.20),
            motion: 0.15,
            ..base
        }
    }
}

/// 扩展表面与语义调色板，保证卡片永远浮于底面之上且徽章满足 WCAG AA 对比度。
#[derive(Clone, Copy)]
pub struct Palette {
    pub dark: bool,
    pub canvas: Color,
    pub card: Color,
    pub header: Color,
    pub toolbar: Color,
    pub grid_bg: Color,
    pub grid_alt: Color,
    pub track: Color,
    pub guide: Color,
    pub accent_fg: Color,
    pub selected_bg: Color,
    pub selected_border: Color,
    pub hover_bg: Color,
    pub system: (Color, Color),
    pub junk: (Color, Color),
    pub suspect: (Color, Color),
    pub cache: (Color, Color),
    pub safe: (Color, Color),
    pub danger: (Color, Color),
    pub neutral: (Color, Color),
    pub meter_blue: Color,
    pub meter_amber: Color,
    pub meter_coral: Color,
}

/// 进度条语义类型：区分驱动器容量、绝对占比与相对排行条，避免相对峰值条误报警告红。
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum MeterKind {
    Drive,
    Usage,
    Relative,
}

impl Palette {
    pub fn of(t: &Theme) -> Self {
        if t.is_dark() {
            Self {
                dark: true,
                canvas: Color::hex(0x121317),
                card: Color::hex(0x1E2026),
                header: Color::hex(0x191B20),
                toolbar: Color::hex(0x15171B),
                grid_bg: Color::hex(0x17181C),
                grid_alt: Color::hex(0x1A1C21),
                track: Color::hex(0x2C303A),
                guide: Color::hex(0xFFFFFF).alpha(0.09),
                accent_fg: Color::hex(0x68B8FF),
                selected_bg: Color::hex(0x0A84FF).alpha(0.22),
                selected_border: Color::hex(0x68B8FF).alpha(0.42),
                hover_bg: Color::hex(0xFFFFFF).alpha(0.06),
                system: (Color::hex(0x5E5CE6).alpha(0.24), Color::hex(0xB4B2FF)),
                junk: (Color::hex(0xF43F5E).alpha(0.22), Color::hex(0xFDA4AF)),
                suspect: (Color::hex(0xF59E0B).alpha(0.20), Color::hex(0xFCD34D)),
                cache: (Color::hex(0x38BDF8).alpha(0.20), Color::hex(0x7DD3FC)),
                safe: (Color::hex(0x22C55E).alpha(0.20), Color::hex(0x86EFAC)),
                danger: (Color::hex(0xEF4444).alpha(0.22), Color::hex(0xFCA5A5)),
                neutral: (Color::hex(0x94A3B8).alpha(0.16), Color::hex(0xCBD5E1)),
                meter_blue: Color::hex(0x2B95FF),
                meter_amber: Color::hex(0xF59E0B),
                meter_coral: Color::hex(0xF87171),
            }
        } else {
            Self {
                dark: false,
                canvas: Color::hex(0xF4F5F7),
                card: Color::hex(0xFFFFFF),
                header: Color::hex(0xFFFFFF),
                toolbar: Color::hex(0xF8F9FB),
                grid_bg: Color::hex(0xFFFFFF),
                grid_alt: Color::hex(0xF9FAFC),
                track: Color::hex(0xE5E7EB),
                guide: Color::hex(0x0F172A).alpha(0.09),
                accent_fg: Color::hex(0x005BBF),
                selected_bg: Color::hex(0x007AFF).alpha(0.11),
                selected_border: Color::hex(0x007AFF).alpha(0.32),
                hover_bg: Color::hex(0x0F172A).alpha(0.045),
                system: (Color::hex(0x5856D6).alpha(0.11), Color::hex(0x3D3BB3)),
                junk: (Color::hex(0xE11D48).alpha(0.11), Color::hex(0xA61134)),
                suspect: (Color::hex(0xD97706).alpha(0.13), Color::hex(0x8A4B00)),
                cache: (Color::hex(0x0284C7).alpha(0.11), Color::hex(0x005E8E)),
                safe: (Color::hex(0x16A34A).alpha(0.12), Color::hex(0x116632)),
                danger: (Color::hex(0xDC2626).alpha(0.11), Color::hex(0xAA1818)),
                neutral: (Color::hex(0x64748B).alpha(0.11), Color::hex(0x475569)),
                meter_blue: Color::hex(0x0066D6),
                meter_amber: Color::hex(0xD97706),
                meter_coral: Color::hex(0xDC2626),
            }
        }
    }

    pub fn risk(&self, level: RiskLevel) -> (Color, Color) {
        match level {
            RiskLevel::None | RiskLevel::Low => self.safe,
            RiskLevel::Medium => self.suspect,
            RiskLevel::High | RiskLevel::Critical => self.danger,
        }
    }

    pub fn deletability(&self, d: Deletability) -> (Color, Color) {
        match d {
            Deletability::Deletable => self.safe,
            Deletability::ConditionalDelete | Deletability::OfficialToolOnly => self.suspect,
            Deletability::DoNotDelete => self.danger,
            Deletability::Unknown => self.neutral,
        }
    }

    pub fn junk_class(&self, j: JunkClass) -> (Color, Color) {
        match j {
            JunkClass::Junk => self.junk,
            JunkClass::SuspectedJunk => self.suspect,
            JunkClass::RebuildableCache | JunkClass::LogTemp => self.cache,
            JunkClass::CoreData | JunkClass::ProgramFiles => self.system,
            JunkClass::UserContent | JunkClass::Unknown => self.neutral,
        }
    }

    pub fn system_scope(&self, s: SystemScope) -> (Color, Color) {
        match s {
            SystemScope::SystemCore | SystemScope::SystemComponent => self.system,
            SystemScope::ThirdParty => self.neutral,
            SystemScope::UserContent => self.cache,
            SystemScope::Unknown => self.neutral,
        }
    }

    pub fn meter_fill(&self, ratio: f64, kind: MeterKind) -> Color {
        match kind {
            MeterKind::Relative => self.meter_blue,
            MeterKind::Drive => {
                if ratio >= 0.90 {
                    self.meter_coral
                } else if ratio >= 0.75 {
                    self.meter_amber
                } else {
                    self.meter_blue
                }
            }
            MeterKind::Usage => {
                if ratio >= 0.70 {
                    self.meter_coral
                } else if ratio >= 0.35 {
                    self.meter_amber
                } else {
                    self.meter_blue
                }
            }
        }
    }

    /// 8 组协调低饱和高级色渐变（顶亮底深），确保白色文字在任意色块上 ≥4.5:1。
    pub fn treemap_stops(&self, index: usize) -> (Color, Color) {
        const LIGHT: [(u32, u32); 8] = [
            (0x2D64A8, 0x1E4B85), // 深海蓝
            (0x1E7D82, 0x135E63), // 青黛
            (0x5252A3, 0x3D3C82), // 靛青
            (0x3B7299, 0x2A5575), // 冷钢蓝
            (0xA45C36, 0x824627), // 暖琥珀棕
            (0x2F7462, 0x205749), // 松石绿
            (0x7E4E82, 0x5E3862), // 暮梅紫
            (0x47657A, 0x324A5C), // 石板青
        ];
        const DARK: [(u32, u32); 8] = [
            (0x245591, 0x193D6B),
            (0x19696E, 0x104B4F),
            (0x45458F, 0x33326E),
            (0x305F82, 0x21445E),
            (0x8C4B2B, 0x6B371E),
            (0x255E50, 0x184238),
            (0x693E6E, 0x4D2C52),
            (0x385263, 0x273B48),
        ];
        let pair = if self.dark {
            DARK[index % DARK.len()]
        } else {
            LIGHT[index % LIGHT.len()]
        };
        (Color::hex(pair.0), Color::hex(pair.1))
    }

    pub fn treemap_swatch(&self, index: usize) -> Color {
        self.treemap_stops(index).0
    }
}

pub fn motion_fast() -> Motion {
    Motion::new(0.14).cubic_bezier(0.22, 1.0, 0.36, 1.0)
}

pub fn motion_meter() -> Motion {
    Motion::new(0.28).cubic_bezier(0.22, 1.0, 0.36, 1.0)
}

pub fn spring_panel() -> Spring {
    Spring::critically_damped().frequency(28.0)
}

/// 基于 Instant 的页面切入缓动（0..1），避免首帧隐藏或新建 key 跳过动画。
pub fn enter_progress(ui: &mut Ui<'_>, since: Instant, duration_secs: f32) -> f32 {
    if ui.theme().motion <= 0.0 || duration_secs <= 0.0 {
        return 1.0;
    }
    let elapsed = since.elapsed().as_secs_f32();
    if elapsed >= duration_secs {
        return 1.0;
    }
    ui.request_repaint();
    let t = (elapsed / duration_secs).clamp(0.0, 1.0);
    Easing::CubicBezier(0.22, 1.0, 0.36, 1.0).at(t)
}

pub fn pill(ui: &mut Ui<'_>, text: impl std::fmt::Display, colors: (Color, Color)) {
    ui.row()
        .px(8)
        .py(2)
        .rounded_full()
        .bg(colors.0)
        .children(|ui| {
            ui.text(text).text_sm().font_medium().text_color(colors.1);
        });
}

pub fn rule_preview(ui: &mut Ui<'_>, summary: &str, impact: &str) {
    for (label, value) in [("用途", summary), ("删除影响", impact)] {
        ui.text(format!("{label}　{value}"))
            .text_sm()
            .w_fill()
            .truncate()
            .tooltip(value)
            .muted();
    }
}

pub fn swatch(ui: &mut Ui<'_>, color: Color, size: f32) {
    ui.row()
        .size(size, size)
        .rounded(size * 0.35)
        .bg(color)
        .children(|_| {});
}

/// 百分比进度条：支持 280ms 平滑宽度过渡、语义着色与四分位刻度线。
pub fn meter_bar(
    ui: &mut Ui<'_>,
    key: impl Hash,
    ratio: f64,
    width: Sizing,
    height: f32,
    kind: MeterKind,
) {
    let target = ratio.clamp(0.0, 1.0) as f32;
    let shown = ui.animate_with(("meter", key), target, motion_meter());
    let p = Palette::of(&ui.theme());
    let fill = p.meter_fill(f64::from(shown), kind);
    if let Sizing::Fixed(w) = width {
        let fw = if shown > 0.0001 {
            (w * shown).max(height).min(w)
        } else {
            0.0
        };
        ui.row()
            .w(w)
            .h(height)
            .rounded_full()
            .bg(p.track)
            .overflow_hidden()
            .children(|ui| {
                if fw > 0.0 {
                    ui.row()
                        .w(fw)
                        .h_fill()
                        .rounded_full()
                        .bg(fill)
                        .children(|_| {});
                }
            });
        return;
    }
    ui.canvas(width, height).pointer_events_none().paint(move |painter| {
        let (w, h) = painter.size();
        if w <= 0.0 || h <= 0.0 {
            return;
        }
        let r = h / 2.0;
        painter.rounded(cpui::Rect::new(0.0, 0.0, w, h), r, p.track);
        if shown > 0.0001 {
            let fw = (w * shown).max(h).min(w);
            painter.rounded(cpui::Rect::new(0.0, 0.0, fw, h), r, fill);
        }
        if kind == MeterKind::Usage && w >= 48.0 {
            let tick = if p.dark {
                Color::hex(0xFFFFFF).alpha(0.10)
            } else {
                Color::hex(0x0F172A).alpha(0.09)
            };
            for q in [0.25_f32, 0.5, 0.75] {
                let x = w * q;
                painter.line((x, 0.0), (x, h), 1.0, tick);
            }
        }
    });
}

pub fn tree_step(name_width: f32, depths: impl Iterator<Item = usize>) -> f32 {
    // 整棵树共用步长，逐行截断缩进会让深层父子目录看起来同级。
    let deepest = depths.max().unwrap_or(0).max(1);
    (name_width * 0.45 / deepest as f32).min(18.)
}

pub fn tree_guides(ui: &mut Ui<'_>, depth: usize, step: f32, p: &Palette) {
    if depth == 0 {
        return;
    }
    let indent = depth as f32 * step;
    if step < 3. {
        // 辅助线过密时用层号区分相邻目录。
        ui.text(format_args!("{}层", depth + 1))
            .ml(indent * 0.5)
            .text_size(11)
            .tabular_nums(true)
            .muted();
        return;
    }
    let color = p.guide;
    ui.canvas(indent, Sizing::FILL).pointer_events_none().paint(move |painter| {
        let (_, h) = painter.size();
        for level in 0..depth {
            let x = (level as f32 + 0.5) * step;
            painter.line((x, 0.), (x, h), 1., color);
        }
    });
}

/// 平滑旋转的展开/收起折线箭头。
pub fn animated_chevron(ui: &mut Ui<'_>, key: impl Hash, open: bool, color: Color) {
    let turn = ui.animate_with(("chev", key), if open { 1.0 } else { 0.0 }, motion_fast());
    let angle = turn * std::f32::consts::FRAC_PI_2;
    ui.canvas(14.0, 14.0).pointer_events_none().paint(move |painter| {
        let (sin, cos) = angle.sin_cos();
        let c = 7.0;
        let at = |x: f32, y: f32| (c + x * cos - y * sin, c + x * sin + y * cos);
        painter.line(at(-2.0, -3.5), at(2.0, 0.0), 1.5, color);
        painter.line(at(2.0, 0.0), at(-2.0, 3.5), 1.5, color);
    });
}

/// 跟随鼠标指针的悬浮路径提示，靠近窗口边缘时自动翻转/贴边避免遮挡。
pub fn cursor_tooltip(ui: &mut Ui<'_>, text: &str) {
    if text.is_empty() || ui.input().down {
        return;
    }
    let Some((px, py)) = ui.pointer() else {
        return;
    };
    let t = ui.theme();
    ui.overlay(cpui::Place::Anchored {
        anchor: cpui::Rect::new(px, py, 14.0, 20.0),
        side: cpui::Side::Bottom,
        align: cpui::Align::Start,
    })
    .max_w(560)
    .px(10)
    .py(6)
    .rounded(6)
    .bg(t.tooltip)
    .shadow_md()
    .children(|ui| {
        ui.text(text).text_sm().text_color(t.tooltip_foreground);
    });
}

/// 格式化简短百分比字符串，避免过小占比显示 0.0%。
pub fn short_pct(ratio: f64) -> String {
    if ratio > 0.0 && ratio < 0.001 {
        "<0.1%".into()
    } else if ratio >= 1.0 {
        "100%".into()
    } else {
        format!("{:.1}%", ratio * 100.0)
    }
}
