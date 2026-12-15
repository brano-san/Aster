use aster_vt::{Flags, Palette, Rgb, Terminal};
use std::fmt::Write;

pub(crate) const COPY_LIMIT: usize = 64 * 1024 * 1024;

#[derive(Clone, Copy, PartialEq, Eq)]
struct Style {
    fg: Rgb,
    bg: Rgb,
    bold: bool,
}

pub(crate) struct StyledSelection {
    text: String,
    runs: Vec<(usize, Style)>,
    bytes: usize,
}

impl StyledSelection {
    pub(crate) fn capture(terminal: &Terminal, palette: &Palette, mask: &crate::secret_mask::SelectionMask, budget: usize) -> Option<Self> {
        let mut selection = Self { text: String::new(), runs: Vec::new(), bytes: "<pre></pre>".len() };
        let mut replacement = mask.replacements();
        terminal.selected_cells_at(|entry| {
            if selection.bytes > budget { return; }
            let Some((_, cell)) = entry else {
                selection.bytes += 1;
                selection.text.push('\n');
                return;
            };
            let value = replacement();
            if value == Some("") { return; }
            let (fg, bg) = palette.cell(cell, terminal.colors());
            let style = Style { fg, bg, bold: cell.flags.contains(Flags::BOLD) };
            if selection.runs.last().is_none_or(|&(_, previous)| previous != style) {
                selection.bytes += "<span style=\"color:#000000;background-color:#000000;font-weight:bold\"></span>".len() + if style.bold { 0 } else { 2 };
                selection.runs.push((selection.text.len(), style));
            }
            if let Some(value) = value {
                selection.bytes += value.len();
                selection.text.push_str(value);
            } else {
                for c in std::iter::once(cell.c).chain(cell.zerowidth().into_iter().flatten().copied()) {
                    selection.bytes += match c { '&' => 5, '<' | '>' => 4, _ => c.len_utf8() };
                    if selection.bytes > budget { return; }
                    selection.text.push(c);
                }
            }
        });
        (selection.bytes <= budget).then_some(selection)
    }

    pub(crate) fn html(self) -> String {
        let mut html = String::with_capacity(self.bytes);
        html.push_str("<pre>");
        let mut runs = self.runs.into_iter().peekable();
        let mut opened = false;
        for (index, c) in self.text.char_indices() {
            if runs.peek().is_some_and(|(at, _)| *at == index) {
                if opened { html.push_str("</span>"); }
                let (_, Style { fg, bg, bold }) = runs.next().unwrap();
                let weight = if bold { "bold" } else { "normal" };
                write!(html, "<span style=\"color:#{:02x}{:02x}{:02x};background-color:#{:02x}{:02x}{:02x};font-weight:{weight}\">", fg.r, fg.g, fg.b, bg.r, bg.g, bg.b).unwrap();
                opened = true;
            }
            match c {
                '&' => html.push_str("&amp;"),
                '<' => html.push_str("&lt;"),
                '>' => html.push_str("&gt;"),
                '\t' => html.push(' '),
                _ => html.push(c),
            }
        }
        if opened { html.push_str("</span>"); }
        html.push_str("</pre>");
        debug_assert_eq!(html.len(), self.bytes);
        html
    }
}

#[cfg(test)]
pub(crate) fn selection_html(terminal: &Terminal, palette: &Palette, mask: &crate::secret_mask::SelectionMask) -> String {
    StyledSelection::capture(terminal, palette, mask, COPY_LIMIT).unwrap().html()
}

#[cfg(test)]
#[path = "../test/clipboard.rs"]
mod tests;
