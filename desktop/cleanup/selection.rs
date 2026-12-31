use super::{Unit, count, total};
use cpui::Ui;
use std::collections::HashSet;

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(super) struct Totals {
    pub files: usize,
    pub bytes: u128,
    pub missing: usize,
}

impl Totals {
    pub fn file(bytes: Option<u128>) -> Self {
        Self {
            files: 1,
            bytes: bytes.unwrap_or_default(),
            missing: usize::from(bytes.is_none()),
        }
    }

    pub fn label(self, unit: &Unit) -> String {
        format!(
            "已选 {} 个文件 · {}",
            count(self.files as u32),
            total(self.bytes, self.missing, self.files, unit)
        )
    }

    pub fn check(self, ui: &mut Ui<'_>, available: usize, label: &str, aria: &str) -> Option<bool> {
        checkbox(
            ui,
            self.files == available,
            self.files > 0 && self.files < available,
            label,
            aria,
        )
    }
}

pub(super) fn checkbox(
    ui: &mut Ui<'_>,
    mut all: bool,
    mixed: bool,
    label: &str,
    aria: &str,
) -> Option<bool> {
    // CPUI 的勾选框边长随字号变化。只调整这里，避免改变整页的文字和分隔线。
    let mut theme = ui.theme().with_font_size(14);
    theme.border_strong = theme.muted_foreground;
    let (changed, hit) = ui.row().py(4).pl(4).children_with_response(|ui| {
        ui.with_theme(theme, |ui| {
            ui.checkbox(&mut all, label)
                .aria_label(aria)
                .indeterminate(mixed)
                .changed()
        })
    });
    if changed {
        Some(all)
    } else if hit.clicked() {
        Some(!all)
    } else {
        None
    }
}

impl std::iter::Sum for Totals {
    fn sum<I: Iterator<Item = Self>>(iter: I) -> Self {
        iter.fold(Self::default(), |a, b| Self {
            files: a.files + b.files,
            bytes: a.bytes + b.bytes,
            missing: a.missing + b.missing,
        })
    }
}

#[derive(Default)]
pub(super) struct Choice {
    pub total: Totals,
    pub picked: Totals,
    // 全选覆盖未加载的文件，只记录与默认状态不同的路径。
    pub(super) all: bool,
    pub(super) exceptions: HashSet<String>,
}

impl Choice {
    pub fn new(total: Totals) -> Self {
        Self {
            total,
            ..Self::default()
        }
    }

    pub fn set(&mut self, checked: bool) {
        self.all = checked && self.total.files > 0;
        self.exceptions.clear();
        self.picked = if self.all {
            self.total
        } else {
            Totals::default()
        };
    }

    pub fn checked(&self, path: &str) -> bool {
        self.all ^ self.exceptions.contains(path)
    }

    pub fn toggle(&mut self, path: &str, bytes: Option<u128>) {
        if !self.exceptions.remove(path) {
            self.exceptions.insert(path.to_owned());
        }
        let file = Totals::file(bytes);
        if self.checked(path) {
            self.picked = [self.picked, file].into_iter().sum();
        } else {
            self.picked.files -= 1;
            self.picked.bytes -= file.bytes;
            self.picked.missing -= file.missing;
        }
        if self.picked.files == 0 || self.picked.files == self.total.files {
            self.set(self.picked.files > 0);
        }
    }
}

#[test]
fn all_except_one_preserves_unknown_and_zero_sizes() {
    let total = Totals {
        files: 3,
        bytes: 36,
        missing: 1,
    };
    let mut choice = Choice::new(total);
    choice.set(true);
    choice.toggle("unknown", None);
    assert_eq!(
        choice.picked,
        Totals {
            files: 2,
            bytes: 36,
            missing: 0
        }
    );
    assert!(choice.checked("zero") && !choice.checked("unknown"));
    choice.toggle("zero", Some(0));
    choice.toggle("known", Some(36));
    assert_eq!(choice.picked, Totals::default());
    choice.toggle("unknown", None);
    assert_eq!(choice.picked.label(&Unit::Auto), "已选 1 个文件 · 大小未知");
    choice.set(false);
    assert!(!choice.checked("unknown"));
}
