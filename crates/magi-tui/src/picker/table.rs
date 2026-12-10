//! Single-row choices with aligned, width-bounded columns.

use super::{Choice, Picker};
use ratatui::text::Line;

#[derive(Debug, Clone, Default)]
pub(super) struct Presentation {
    pub(super) headers: Vec<String>,
    pub(super) captions: std::collections::BTreeMap<String, String>,
    pub(super) reasons: std::collections::BTreeMap<String, String>,
    pub(super) tabs: Vec<String>,
    pub(super) tab: usize,
    pub(super) hint: Option<String>,
    pub(super) decision: Option<super::decision::Decision>,
}

pub(super) struct Table<'a> {
    columns: &'a [String],
    widths: Vec<usize>,
    width: u16,
}

impl<'a> Table<'a> {
    pub(super) fn new(picker: &'a Picker, width: u16) -> Self {
        let columns = picker.columns();
        let marker = crate::glyph::marker()
            .chars()
            .count()
            .max(crate::glyph::no_marker().chars().count());
        let gaps = columns.len().saturating_sub(1) + usize::from(columns.len() > 1);
        let available = usize::from(width).saturating_sub(marker + gaps);
        let widths = static_widths(columns, available);
        Self {
            columns,
            widths,
            width,
        }
    }

    pub(super) fn header(&self) -> Line<'static> {
        let cells: Vec<&str> = self.columns.iter().map(String::as_str).collect();
        self.row(&cells, false, true, "")
    }

    pub(super) fn choice(&self, choice: &Choice, selected: bool, query: &str) -> Line<'static> {
        let cells: Vec<&str> = std::iter::once(choice.value.as_str())
            .chain(choice.detail.split('\t'))
            .collect();
        self.row(&cells, selected, choice.ready, query)
    }

    fn row(&self, cells: &[&str], selected: bool, ready: bool, query: &str) -> Line<'static> {
        let formatted: Vec<String> = self
            .widths
            .iter()
            .enumerate()
            .map(|(index, width)| {
                let value = cells.get(index).copied().unwrap_or("");
                let value = if index == 0 {
                    clip(value, *width)
                } else {
                    let column = self.columns.get(index).map_or("", String::as_str);
                    clip(&compact(column, value, *width), *width)
                };
                format!(
                    "{value}{}",
                    " ".repeat(width.saturating_sub(value.chars().count()))
                )
            })
            .collect();
        let value = formatted.first().map(String::as_str).unwrap_or("");
        let detail = formatted
            .iter()
            .skip(1)
            .cloned()
            .collect::<Vec<_>>()
            .join(" ");
        crate::menu::row(
            &crate::menu::Row {
                value,
                detail: &detail,
                selected,
                ready,
                value_width: self.widths.first().copied().unwrap_or(0),
            },
            query,
            self.width,
        )
    }
}

/// Allocates static column widths purely from percentage weights of `available`.
fn static_widths(columns: &[String], available: usize) -> Vec<usize> {
    if columns.is_empty() {
        return Vec::new();
    }
    let weights: Vec<usize> = columns
        .iter()
        .enumerate()
        .map(|(index, name)| column_weight(index, name))
        .collect();
    let total: usize = weights.iter().sum::<usize>().max(1);
    let mut widths: Vec<usize> = weights
        .iter()
        .map(|weight| available.saturating_mul(*weight) / total)
        .collect();
    let used: usize = widths.iter().sum();
    if let Some(first) = widths.first_mut() {
        *first += available.saturating_sub(used);
    }
    widths
}

fn column_weight(index: usize, name: &str) -> usize {
    if index == 0 {
        return 40;
    }
    match name {
        "Ctx" => 7,
        "In$/M" | "Out$/M" => 8,
        "ORwk" => 6,
        "Modality" => 16,
        "Thinking" => 15,
        _ => 12,
    }
}

fn compact(column: &str, value: &str, width: usize) -> String {
    if value.chars().count() <= width {
        return value.to_owned();
    }
    match column {
        "Modality" => value
            .split('→')
            .map(|side| {
                side.split(',')
                    .map(|modality| match modality {
                        "text" => "T",
                        "image" => "I",
                        "audio" => "A",
                        "video" => "V",
                        "file" => "F",
                        other => other,
                    })
                    .collect::<Vec<_>>()
                    .join(",")
            })
            .collect::<Vec<_>>()
            .join("→"),
        "Thinking" => value
            .split(',')
            .map(|level| match level {
                "off" | "none" => "0",
                "minimal" => "i",
                "low" => "l",
                "medium" => "m",
                "high" => "h",
                "xhigh" => "xh",
                "max" => "x",
                other => other,
            })
            .collect::<Vec<_>>()
            .join(","),
        _ => value.to_owned(),
    }
}

fn clip(value: &str, width: usize) -> String {
    if value.chars().count() <= width {
        return value.to_owned();
    }
    if width == 0 {
        return String::new();
    }
    let mut clipped: String = value.chars().take(width - 1).collect();
    clipped.push('…');
    clipped
}
