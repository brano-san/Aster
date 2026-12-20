use crate::app::App;
use crate::overlay::{OverlayKind, Pick};
use crate::panes::PaneId;
use std::collections::{HashMap, HashSet};
use std::ops::Range;

#[derive(Clone, Debug)]
pub(crate) enum Invocation {
    Paste { text: String, run: bool },
    Macro(Vec<crate::macros::MacroStep>),
    Layout(Box<crate::layout_start::Request>),
}

#[cfg(test)]
thread_local! { static SCANNED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }

fn placeholders(text: &str) -> impl Iterator<Item = (Range<usize>, &str, &str)> {
    let mut at = 0;
    std::iter::from_fn(move || loop {
        let open = at + text.get(at..)?.find("{{")?;
        let body = open + 2;
        #[cfg(test)]
        SCANNED.set(SCANNED.get() + body - at);
        at = body;
        let rest = &text[body..];
        if !rest.as_bytes().first().is_some_and(|b| b.is_ascii_alphabetic() || *b == b'_') { continue; }
        let len = rest.bytes().take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')).count();
        let (name, suffix) = rest.split_at(len);
        #[cfg(test)]
        SCANNED.set(SCANNED.get() + len);
        let (end, value) = if let Some(default) = suffix.strip_prefix(':') {
            let size = default.find("}}")?;
            #[cfg(test)]
            SCANNED.set(SCANNED.get() + size);
            (body + len + 1 + size, &default[..size])
        } else if suffix.starts_with("}}") {
            (body + len, "")
        } else {
            continue;
        };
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
        let mut seen = HashSet::new();
        let mut fields = Vec::new();
        for (_, name, default) in texts.iter().flat_map(|text| placeholders(text)) {
            if seen.insert(name) { fields.push((name.to_owned(), default.to_owned())); }
        }
        Self { pane, targets: Vec::new(), invocation, fields, active: 0 }
    }

    fn expand(source: &str, fields: &HashMap<&str, &str>) -> String {
        let mut result = String::with_capacity(source.len());
        let mut at = 0;
        for (span, name, _) in placeholders(source) {
            result.push_str(&source[at..span.start]);
            if let Some(value) = fields.get(name) { result.push_str(value); }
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
        match self.invocation {
            Invocation::Layout(request) => app.submit_layout(*request, self.fields.into_iter().collect()),
            Invocation::Paste { ref text, run } => app.paste_snippet_text(&Self::expand(text, &self.values()), run),
            Invocation::Macro(ref steps) => {
                let values = self.values();
                app.run_macro_steps(steps.iter().map(|s| s.substitute(|text| Self::expand(text, &values))).collect());
            }
        }
    }

    fn values(&self) -> HashMap<&str, &str> {
        self.fields.iter().map(|(name, value)| (name.as_str(), value.as_str())).collect()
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
