use crate::theme::Palette;
use cpui::Ui;

#[derive(Debug, PartialEq)]
enum Span<'a> {
    Plain(&'a str),
    Bold(&'a str),
    Code(&'a str),
}

fn spans(mut text: &str) -> impl Iterator<Item = Span<'_>> {
    std::iter::from_fn(move || {
        if text.is_empty() {
            return None;
        }
        for (start, _) in text.match_indices(['*', '`']) {
            let rest = &text[start..];
            let code = rest.starts_with('`');
            let marker = if code { "`" } else { "**" };
            let Some(after) = rest.strip_prefix(marker) else {
                continue;
            };
            let Some((body, tail)) = after.split_once(marker) else {
                continue;
            };
            if body.is_empty() {
                continue;
            }
            if start > 0 {
                let plain = &text[..start];
                text = rest;
                return Some(Span::Plain(plain));
            }
            text = tail;
            return Some(if code {
                Span::Code(body)
            } else {
                Span::Bold(body)
            });
        }
        Some(Span::Plain(std::mem::take(&mut text)))
    })
}

fn paragraph(ui: &mut Ui<'_>, text: &str, heading: bool) {
    ui.rich_text::<()>(|runs| {
        for span in spans(text) {
            match span {
                Span::Plain(s) if !heading => runs.text(s),
                Span::Plain(s) | Span::Bold(s) => runs.bold(s),
                Span::Code(s) => runs.code(s),
            };
        }
    })
    .w_fill()
    .text_size(if heading { 15 } else { 13 })
    .line_height(21)
    .selectable();
}

// 发布说明也会原样发到 GitHub。只排版常用标记，不加载远程内容或执行 HTML。
pub(super) fn show(ui: &mut Ui<'_>, notes: &str) {
    let accent = Palette::of(&ui.theme()).accent_fg;
    let mut space = false;
    for line in notes.lines().map(str::trim) {
        if line.is_empty() {
            space = true;
            continue;
        }
        if space {
            ui.row().h(1).children(|_| {});
            space = false;
        }
        let title = line.trim_start_matches('#');
        if (1..=6).contains(&(line.len() - title.len())) && title.starts_with(' ') {
            paragraph(ui, title.trim_start(), true);
        } else if let Some(body) = ["- ", "* ", "+ "]
            .iter()
            .find_map(|prefix| line.strip_prefix(prefix))
        {
            ui.row().w_fill().items_start().gap(8).children(|ui| {
                ui.text("•").text_color(accent).line_height(21);
                paragraph(ui, body, false);
            });
        } else {
            paragraph(ui, line, false);
        }
    }
}

#[test]
fn release_notes_keep_unicode_and_unmatched_markers() {
    use Span::*;
    assert_eq!(
        spans("点击**继续下载**，保留 `data` 和 *.json。**").collect::<Vec<_>>(),
        [
            Plain("点击"),
            Bold("继续下载"),
            Plain("，保留 "),
            Code("data"),
            Plain(" 和 *.json。**")
        ]
    );
}
