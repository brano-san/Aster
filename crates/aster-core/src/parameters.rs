use crate::app::App;
use crate::overlay::{OverlayKind, Pick};
use crate::panes::PaneId;
use std::ops::Range;

#[derive(Clone, Debug)]
pub(crate) enum Invocation {
    Paste { text: String, run: bool },
    Macro(Vec<crate::macros::MacroStep>),
    Layout(Box<crate::layout_start::Request>),
}

fn placeholders(text: &str) -> impl Iterator<Item = (Range<usize>, &str, &str)> {
    let mut at = 0;
    std::iter::from_fn(move || loop {
        let open = at + text.get(at..)?.find("{{")?;
        let body = open + 2;
        let end = body + text.get(body..)?.find("}}")?;
        let (name, value) = text[body..end].split_once(':').unwrap_or((&text[body..end], ""));
        let mut letters = name.bytes();
        if !letters.next().is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
            || !letters.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')) { at = body; continue; }
        at = end + 2;
        return Some((open..at, name, value));
    })
}

#[derive(Clone, Debug)]
pub(crate) struct Form {
    pane: Option<PaneId>,
    targets: Vec<(PaneId, u64)>,
    invocation: Invocation,
    fields: Vec<(String, String)>,
    active: usize,
}

impl Form {
    pub(crate) fn active_index(&self) -> usize { self.active }

    fn new(pane: Option<PaneId>, invocation: Invocation) -> Self {
        if let Invocation::Layout(request) = &invocation {
            let fields = request.fields();
            return Self { pane, targets: Vec::new(), invocation, fields, active: 0 };
        }
        let texts = match &invocation { Invocation::Layout(_) => unreachable!(), Invocation::Paste { text, .. } => vec![text.as_str()], Invocation::Macro(steps) => steps.iter().map(crate::macros::MacroStep::text).collect() };
        let mut fields = Vec::new();
        for (_, name, default) in texts.iter().flat_map(|text| placeholders(text)) {
            if !fields.iter().any(|(n, _)| n == name) { fields.push((name.to_owned(), default.to_owned())); }
        }
        Self { pane, targets: Vec::new(), invocation, fields, active: 0 }
    }

    fn expand(&self, source: &str) -> String {
        let mut result = String::new();
        let mut at = 0;
        for (span, name, _) in placeholders(source) {
            result.push_str(&source[at..span.start]);
            if let Some((_, value)) = self.fields.iter().find(|(n, _)| n == name) { result.push_str(value); }
            at = span.end;
        }
        result.push_str(&source[at..]);
        result
    }

    pub(crate) fn edit(&mut self, value: &str) -> (usize, Vec<Pick>) {
        self.fields[self.active].1 = value.to_owned();
        let rows = self.fields.iter().enumerate().map(|(index, (name, value))| Pick {
            label: name.clone(), hint: value.clone(), value: index.to_string(), ..Pick::default()
        }).collect();
        (self.active, rows)
    }

    fn execute(self, app: &mut App) {
        if app.focused_pane() != self.pane || app.session_targets() != self.targets { return; }
        match &self.invocation {
            Invocation::Layout(request) => app.submit_layout(request.as_ref().clone(), self.fields.into_iter().collect()),
            Invocation::Paste { text, run } => app.paste_snippet_text(&self.expand(text), *run),
            Invocation::Macro(steps) => app.run_macro_steps(steps.iter().map(|s| s.substitute(|text| self.expand(text))).collect()),
        }
    }
}

impl App {
    pub(crate) fn invoke_template(&mut self, invocation: Invocation) {
        let mut form = Form::new(self.focused_pane(), invocation);
        form.targets = self.session_targets();
        if form.fields.is_empty() { return form.execute(self); }
        self.open_overlay(OverlayKind::Parameters);
        let overlay = self.overlay.as_mut().unwrap();
        let value = form.fields[0].1.clone();
        overlay.parameters = Some(form);
        overlay.set_query(&value);
    }

    pub(crate) fn focus_parameter(&mut self, index: Option<usize>, backwards: bool) {
        let Some(overlay) = self.overlay.as_mut() else { return };
        let Some(form) = overlay.parameters.as_mut() else { return };
        let count = form.fields.len();
        form.active = index.unwrap_or_else(|| (form.active + if backwards { count - 1 } else { 1 }) % count).min(count - 1);
        let value = form.fields[form.active].1.clone();
        overlay.set_query(&value);
        self.dirty = true;
    }

    pub(crate) fn submit_parameters(&mut self) {
        if let Some(form) = self.overlay.take().and_then(|o| o.parameters) { form.execute(self); }
        self.dirty = true;
    }
}

#[cfg(test)]
#[path = "../test/parameters.rs"]
mod tests;
