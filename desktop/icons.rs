use cpui::{Bitmap, Color, ColorStop, GradientShape, IconName as Icon, Rect, Ui};
use dir_lens::model::Purpose;
use std::sync::LazyLock;

use crate::{
    theme::Palette,
    tree::Entry,
    zh::{PURPOSE, label},
};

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
    let color = Palette::of(&ui.theme()).treemap_swatch(first as usize);
    ui.row()
        .size(size, size)
        .rounded(size * 0.24)
        .center()
        .bg(color)
        .children(|ui| {
            ui.text(first)
                .text_size(size * 0.62)
                .font_semibold()
                .text_color(Color::hex(0xFFFFFF));
        });
}

pub fn entry(ui: &mut Ui<'_>, e: &Entry, open: bool, size: f32) -> &'static str {
    if e.id.is_some() {
        folder(ui, &e.name, Some(e.info.purpose), open, size);
        label(PURPOSE, e.info.purpose)
    } else {
        file(ui, &e.name, size)
    }
}

pub fn project(ui: &mut Ui<'_>, size: f32) {
    paint_folder(ui, Some((Icon::Code, 0x079990)), false, size);
}

pub fn folder(ui: &mut Ui<'_>, name: &str, purpose: Option<Purpose>, open: bool, size: f32) {
    let name = name.rsplit(['\\', '/']).next().unwrap_or(name);
    let mark = match name {
        "下载" | "Downloads" => Some((Icon::ArrowDown, 0x267BEC)),
        "图片" | "Pictures" => Some((Icon::Image, 0x16848C)),
        "文档" | "Documents" => Some((Icon::Text, 0x3572D6)),
        "音乐" | "Music" => Some((Icon::MusicNote, 0xBC5495)),
        "视频" | "Videos" => Some((Icon::Play, 0x8152CF)),
        "桌面" | "Desktop" => Some((Icon::Monitor, 0x277BCC)),
        ".git" => Some((Icon::GitBranch, 0xC35634)),
        _ => match purpose {
            Some(Purpose::DependencyStore) => Some((Icon::Package, 0xBA7428)),
            Some(Purpose::BuildOutput) => Some((Icon::Code, 0x079990)),
            Some(Purpose::Configuration) => Some((Icon::Settings, 0x6466C8)),
            Some(Purpose::Cache) => Some((Icon::Layers, 0x377FBB)),
            Some(Purpose::Log) => Some((Icon::List, 0x527089)),
            Some(Purpose::Temporary) => Some((Icon::Clock, 0x537DA0)),
            Some(Purpose::Program) => Some((Icon::Modules, 0x356EC7)),
            Some(Purpose::InstallerRecovery) => Some((Icon::Archive, 0x896645)),
            _ => None,
        },
    };
    paint_folder(ui, mark, open, size);
}

fn paint_folder(ui: &mut Ui<'_>, mark: Option<(Icon, u32)>, open: bool, size: f32) {
    let white = Color::hex(0xFFFFFF);
    let base = Color::hex(mark.map_or(0xF4A614, |(_, c)| c));
    let top = if mark.is_none() {
        Color::hex(0xFFE286)
    } else {
        base.mix(white, 0.18)
    };
    ui.canvas(size, size).pointer_events_none().paint(|p| {
        let s = size / 20.;
        let rect = |x, y, w, h| Rect::new(x * s, y * s, w * s, h * s);
        p.rounded(rect(1., 2., 8., 5.), 1.6 * s, base);
        p.rounded(rect(1., 4., 18., 14.), 1.8 * s, base);
        p.rounded(
            rect(2., 5., 16., 8.),
            s,
            white.alpha(if open { 0.92 } else { 0.6 }),
        );
        let front = if open {
            rect(0., 8., 20., 10.)
        } else {
            rect(1., 6., 18., 12.)
        };
        p.fill_gradient(
            front,
            1.6 * s,
            GradientShape::Linear(110.),
            &[ColorStop::new(top, 0.), ColorStop::new(base, 1.)],
        );
        if let Some((glyph, _)) = mark {
            let w = front.h;
            p.icon(glyph, Rect::new((size - w) * 0.5, front.y, w, w), white);
        }
    });
}

// 大文件的类型过滤和各列表的图标共用一份扩展名表。
pub const KINDS: &[(&str, &[&str], Icon, u32)] = &[
    ("全部类型", &[], Icon::Files, 0),
    (
        "模型",
        &["gguf", "safetensors", "onnx", "pt", "ckpt"],
        Icon::Cube,
        0x068F8D,
    ),
    (
        "虚拟磁盘",
        &["vhd", "vhdx", "vmdk", "vdi"],
        Icon::HardDrive,
        0x426284,
    ),
    (
        "安装包与镜像",
        &["exe", "msi", "msix", "iso"],
        Icon::Package,
        0xB36C31,
    ),
    (
        "压缩包",
        &["zip", "rar", "7z", "tar", "gz", "bz2", "xz", "zst"],
        Icon::Zipper,
        0x8B51D2,
    ),
    (
        "视频",
        &["mp4", "mkv", "mov", "avi", "webm", "wmv", "m4v"],
        Icon::Play,
        0x7546CF,
    ),
    (
        "音频",
        &["wav", "flac", "mp3", "m4a", "ogg", "aac"],
        Icon::MusicNote,
        0xBB4D97,
    ),
    (
        "图片",
        &[
            "jpg", "jpeg", "png", "webp", "heic", "gif", "svg", "bmp", "tif", "psd",
        ],
        Icon::Image,
        0x128B90,
    ),
    (
        "文档",
        &["doc", "docx", "txt", "md", "rtf", "ppt", "pptx"],
        Icon::Text,
        0x3678D6,
    ),
    ("PDF", &["pdf"], Icon::FileText, 0xD44D44),
    (
        "表格",
        &["csv", "xlsx", "xls", "ods"],
        Icon::Table,
        0x248563,
    ),
    (
        "代码",
        &[
            "rs", "js", "ts", "tsx", "py", "cpp", "cs", "java", "go", "html", "css",
        ],
        Icon::Code,
        0x037EAC,
    ),
    (
        "配置",
        &["json", "xml", "yml", "yaml", "toml", "ini", "cfg"],
        Icon::Settings,
        0x6C66AC,
    ),
    ("日志与转储", &["log", "dmp"], Icon::List, 0x54718C),
    ("其他", &[], Icon::File, 0x7A899F),
];

pub fn kind(path: &str) -> usize {
    let other = KINDS.len() - 1;
    let Some((_, ext)) = path.rsplit_once('.') else {
        return other;
    };
    KINDS
        .iter()
        .position(|(_, extensions, ..)| extensions.iter().any(|s| s.eq_ignore_ascii_case(ext)))
        .unwrap_or(other)
}

pub fn file(ui: &mut Ui<'_>, name: &str, size: f32) -> &'static str {
    let (label, _, icon, color) = KINDS[kind(name)];
    let base = Color::hex(color);
    let white = Color::hex(0xFFFFFF);
    ui.canvas(size, size).pointer_events_none().paint(|p| {
        let s = size / 20.;
        p.fill_gradient(
            Rect::new(2. * s, s, 16. * s, 18. * s),
            2.5 * s,
            GradientShape::Linear(135.),
            &[
                ColorStop::new(base.mix(white, 0.24), 0.),
                ColorStop::new(base, 1.),
            ],
        );
        p.icon(icon, Rect::new(3.5 * s, 3.5 * s, 13. * s, 13. * s), white);
    });
    label
}

#[test]
fn snapshot_icons_match_only_declared_names_and_extensions() {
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
    assert_eq!(KINDS[kind(r"C:\folder.zip\演示.PDF")].0, "PDF");
    assert_eq!(KINDS[kind(r"C:\folder.zip\README")].0, "其他");
}
