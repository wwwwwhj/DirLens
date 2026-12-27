use cpui::{Bitmap, Color, ColorStop, FillRule, GradientShape, Path, Rect, StrokeStyle, Ui};
use std::sync::LazyLock;

use crate::theme::Palette;

// 与 assets/software.png 从上到下的顺序一致。只匹配完整名称，避免把插件当作主程序。
const SOFTWARE: &[&[&str]] = &[
    &[
        "Visual Studio Code",
        "VS Code",
        "VSCode",
        "Microsoft Visual Studio Code",
        "Microsoft Visual Studio Code (User)",
        "Visual Studio Code Insiders",
    ],
    &["Visual Studio", "Microsoft Visual Studio"],
    &["Windows", "Microsoft Windows"],
    &[
        "Google Chrome",
        "Chrome",
        "Google Chrome Beta",
        "Google Chrome Canary",
    ],
    &["Firefox", "Mozilla Firefox"],
    &["Blender"],
    &["Git", "Git for Windows"],
    &["Docker", "Docker Desktop", "Docker Desktop for Windows"],
    &["Node.js", "NodeJS"],
    &["Python"],
    &["Android Studio", "Google Android Studio"],
    &["IntelliJ IDEA", "JetBrains IntelliJ IDEA"],
    &["PyCharm", "JetBrains PyCharm"],
    &["WebStorm", "JetBrains WebStorm"],
    &["DataGrip", "JetBrains DataGrip"],
    &["JetBrains", "JetBrains IDE", "JetBrains Toolbox"],
    &["npm"],
    &["pnpm"],
    &["Claude", "Claude Code", "Anthropic Claude"],
    &["Codex", "OpenAI Codex"],
    &["Adobe Photoshop", "Photoshop"],
    &["Postman"],
    &["PowerShell", "Windows PowerShell"],
    &["Slack"],
    &["Notion"],
    &["Electron"],
    &["Kubernetes"],
    &["Maven", "Apache Maven"],
    &["Rust", "rustup"],
    &["Figma"],
    &["微信", "WeChat", "Weixin", "Tencent WeChat"],
    &[
        "Microsoft Edge",
        "Edge",
        "Microsoft Edge Beta",
        "Microsoft Edge Dev",
        "Microsoft Edge Canary",
    ],
    &["QQ", "QQNT", "QQ / QQNT", "腾讯QQ", "Tencent QQ"],
    &["Steam"],
    &["NVIDIA", "NVIDIA App", "NVIDIA GeForce Experience"],
    &["Microsoft Teams", "Teams"],
    &["Gradle"],
    &["Cursor"],
    &["Google Antigravity", "Antigravity"],
    &["Hugging Face", "HuggingFace"],
    &["Ollama"],
    &["Android", "Android SDK"],
    &["Anaconda", "Anaconda3"],
    &["pytest"],
    &["PyTorch"],
    &["uv"],
    &["NuGet"],
    &["Yarn"],
];

static LOGOS: LazyLock<Vec<Bitmap>> = LazyLock::new(|| {
    let sheet = Bitmap::from_png(include_bytes!("../assets/software.png")).expect("软件图标");
    let (size, height) = sheet.size();
    assert_eq!(height, size * SOFTWARE.len() as u32);
    sheet
        .rgba()
        .chunks_exact((size * size * 4) as usize)
        .map(|pixels| Bitmap::from_rgba(size, size, pixels).expect("软件图标尺寸"))
        .collect()
});

fn logo(name: &str) -> Option<&'static Bitmap> {
    if name == "目录镜" || name.eq_ignore_ascii_case("DirLens") {
        return Some(&crate::APP_ICON);
    }
    let i = SOFTWARE
        .iter()
        .position(|aliases| aliases.iter().any(|v| v.eq_ignore_ascii_case(name)))?;
    Some(&LOGOS[i])
}

pub fn software(ui: &mut Ui<'_>, name: &str, size: f32) {
    let name = name.trim();
    if let Some(image) = logo(name) {
        if ui.theme().is_dark()
            && ["Rust", "rustup", "Gradle", "Ollama", "Cursor", "NuGet"]
                .iter()
                .any(|dark| name.eq_ignore_ascii_case(dark))
        {
            ui.row()
                .size(size, size)
                .rounded(4)
                .center()
                .bg(Color::hex(0xF8FAFC))
                .children(|ui| {
                    ui.image(image).size(size - 2., size - 2.);
                });
        } else {
            ui.image(image).size(size, size);
        }
        return;
    }
    // 无匹配时用稳定的首字标识，绘制列表不访问安装路径或系统图标缓存。
    let first = name.chars().next().unwrap_or('?').to_ascii_uppercase();
    let (bg, fg) = Palette::of(&ui.theme()).neutral;
    ui.row()
        .size(size, size)
        .rounded(size * 0.24)
        .center()
        .bg(bg)
        .children(|ui| {
            ui.text(first)
                .text_size(size * 0.62)
                .font_semibold()
                .text_color(fg);
        });
}

pub fn entry(ui: &mut Ui<'_>, directory: bool) {
    if directory {
        folder(ui);
    } else {
        file(ui);
    }
}

pub fn folder(ui: &mut Ui<'_>) {
    // 目录的展开状态由左侧箭头表达，所有列表复用同一条轮廓。
    static SHAPE: LazyLock<Path> = LazyLock::new(|| {
        let mut path = Path::new();
        path.move_to(3.5, 2.)
            .line_to(6.2, 2.)
            .quad_to(7., 2., 7.5, 2.6)
            .line_to(8.4, 3.5)
            .quad_to(8.9, 4., 9.6, 4.)
            .line_to(14.5, 4.)
            .quad_to(17., 4., 17., 6.5)
            .line_to(17., 13.5)
            .quad_to(17., 16., 14.5, 16.)
            .line_to(3.5, 16.)
            .quad_to(1., 16., 1., 13.5)
            .line_to(1., 4.5)
            .quad_to(1., 2., 3.5, 2.)
            .close();
        path
    });
    ui.canvas(18., 18.).pointer_events_none().paint(|p| {
        p.fill_path_gradient(
            &SHAPE,
            FillRule::NonZero,
            GradientShape::Linear(180.),
            &[
                ColorStop::new(Color::hex(0x8DCBFA), 0.),
                ColorStop::new(Color::hex(0x59A8EC), 1.),
            ],
            Rect::new(1., 2., 16., 14.),
        );
    });
}

pub fn file(ui: &mut Ui<'_>) {
    static PAGE: LazyLock<Path> = LazyLock::new(|| {
        let mut path = Path::new();
        path.move_to(10.5, 1.5)
            .line_to(15.5, 6.5)
            .line_to(15.5, 14.5)
            .quad_to(15.5, 16.5, 13.5, 16.5)
            .line_to(4.5, 16.5)
            .quad_to(2.5, 16.5, 2.5, 14.5)
            .line_to(2.5, 3.5)
            .quad_to(2.5, 1.5, 4.5, 1.5)
            .close()
            .move_to(10.5, 1.5)
            .line_to(10.5, 5.)
            .quad_to(10.5, 6.5, 12., 6.5)
            .line_to(15.5, 6.5);
        path
    });
    ui.canvas(18., 18.).pointer_events_none().paint(|p| {
        let ink = p.theme().muted_foreground.alpha(0.8);
        p.stroke_path(&PAGE, StrokeStyle::new(1.15), ink);
    });
}

#[test]
fn software_icons_only_match_declared_names() {
    for (index, aliases) in SOFTWARE.iter().enumerate() {
        for alias in *aliases {
            assert!(std::ptr::eq(logo(alias).unwrap(), &LOGOS[index]), "{alias}");
        }
    }
    assert!(std::ptr::eq(
        logo("VS Code").unwrap(),
        logo("visual studio code").unwrap()
    ));
    assert!(logo("Visual Studio Code backup").is_none());
}
