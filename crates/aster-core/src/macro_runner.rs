use crate::app::{App, TOAST};
use crate::i18n::{t, tf};
use crate::macros::Step;
use crate::overlay::{OverlayKind, Pick};
use crate::panes::PaneId;
use std::collections::VecDeque;
use std::sync::{Arc, atomic::{AtomicU8, Ordering}};
use std::time::{Duration, Instant};

enum Wait {
    Output(Arc<AtomicU8>),
    Prompt(u64),
    Confirm,
    Layer,
    Focus,
}

pub(crate) struct Running {
    pub pane: Option<PaneId>,
    pub(crate) targets: Vec<(PaneId, u64)>,
    steps: VecDeque<Step>,
    total: usize,
    deadline: Option<Instant>,
    wait: Option<Wait>,
}

impl Running {
    pub(crate) fn label(&self) -> String {
        tf("Macro {step}/{total}", &[("step", &(self.total - self.steps.len()).to_string()), ("total", &self.total.to_string())])
    }

    pub(crate) fn timer(&self, now: Instant) -> Option<Instant> {
        if matches!(self.wait, Some(Wait::Confirm | Wait::Layer)) { return None; }
        let next = now + Duration::from_millis(100);
        Some(self.deadline.map_or(next, |due| due.min(next)))
    }
}

#[cfg(test)]
thread_local! {
    static SEARCHED: std::cell::Cell<(usize, usize)> = const { std::cell::Cell::new((0, 0)) };
}

fn oversized_repeat(pattern: &str, limit: usize) -> bool {
    let pattern = pattern.strip_prefix("(?-u:").and_then(|s| s.strip_suffix(')')).unwrap_or(pattern);
    let Some((atom, count)) = pattern.strip_suffix('}').and_then(|s| s.rsplit_once('{')) else { return false };
    if !count.parse::<usize>().is_ok_and(|n| n > limit) { return false; }
    atom.len() == 1 && atom.as_bytes()[0].is_ascii_alphanumeric() || atom.strip_prefix('[').and_then(|a| a.strip_suffix(']'))
        .is_some_and(|class| class.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-'))
}

fn output_wait(regex: regex::bytes::Regex) -> (Wait, aster_vt::OutputObserver) {
    const LIMIT: usize = 64 * 1024;
    const CHUNK: usize = 8192;
    let pattern = regex.as_str();
    let oversized = oversized_repeat(pattern, LIMIT);
    let boundary = [r"\b", r"\B", r"\z", "$"].iter().any(|token| pattern.contains(token));
    let body = pattern.strip_suffix(r"\B").or_else(|| pattern.strip_suffix(r"\b")).unwrap_or(pattern);
    let literal = regex::escape(body) == body;
    let overlap = if literal { body.len().min(LIMIT) }
        else if let Some(word) = body.strip_prefix("(?i)").filter(|s| s.bytes().all(|b| b.is_ascii_alphanumeric())) {
            (word.len() * 4).min(LIMIT)
        } else { LIMIT };
    let suffix = body.split_once('+').and_then(|(prefix, suffix)| {
        (prefix.ends_with(|c: char| c.is_ascii_alphanumeric()) && regex::escape(prefix) == prefix
            && regex::escape(suffix) == suffix).then(|| suffix.as_bytes().last().copied()).flatten()
    });
    let state = Arc::new(AtomicU8::new(0));
    let signal = state.clone();
    let mut buffer = Vec::new();
    let observer = Box::new(move |bytes: &[u8]| {
        for chunk in bytes.chunks(CHUNK) {
            if oversized {
                if buffer.len() + chunk.len() > LIMIT { signal.store(3, Ordering::Release); return true; }
                buffer.extend_from_slice(chunk);
                continue;
            }
            let context = if boundary { 4 } else { 0 };
            if buffer.len() > overlap + CHUNK + 8 {
                let start = buffer.len() - overlap - 8;
                buffer.copy_within(start.., 0);
                buffer.truncate(overlap + 8);
            }
            let mut from = buffer.len().saturating_sub((overlap + context).saturating_sub(1));
            let recent = buffer.len().saturating_sub(context);
            if buffer.try_reserve(chunk.len()).is_err() { signal.store(2, Ordering::Release); return true; }
            buffer.extend_from_slice(chunk);
            if suffix.is_some_and(|byte| !buffer[recent..].contains(&byte)) { continue; }
            let mut attempts = 0;
            let find = |at| {
                #[cfg(test)]
                SEARCHED.set((SEARCHED.get().0 + 1, SEARCHED.get().1 + buffer.len() - at));
                regex.shortest_match_at(&buffer, at)
            };
            while let Some(end) = find(from) {
                if boundary {
                    let right = &buffer[end..];
                    if right.is_empty() || std::str::from_utf8(&right[..right.len().min(4)]).is_err_and(|e| e.valid_up_to() == 0 && e.error_len().is_none()) { break; }
                }
                if end <= from + LIMIT || regex.find_at(&buffer, from).is_some_and(|m| end <= m.start() + LIMIT) {
                    signal.store(1, Ordering::Release);
                    return true;
                }
                attempts += 1;
                if attempts == 8 { signal.store(3, Ordering::Release); return true; }
                from = end - LIMIT;
            }
        }
        false
    });
    (Wait::Output(state), observer)
}

impl App {
    pub(crate) fn start_macro_steps(&mut self, steps: Vec<Step>) {
        if self.running_macro.is_some() { self.stop_macro(t("Macro cancelled")); }
        self.running_macro = Some(Running { pane: self.focused_pane(), targets: self.session_targets(), total: steps.len(), steps: steps.into(), wait: None, deadline: None });
        let direct = self.asked_directly();
        self.advance_macro(self.clock());
        if direct { self.release_prompt(); }
    }

    pub(crate) fn stop_macro(&mut self, message: &str) {
        if let Some(run) = self.running_macro.take() {
            if let Some(term) = run.pane.and_then(|id| self.terminal(id)) { term.lock().set_output_observer(None); }
            if self.overlay.as_ref().is_some_and(|o| o.kind == OverlayKind::MacroConfirm) { self.overlay = None; }
            self.toast(message.to_owned(), TOAST);
            self.dirty = true;
        }
    }

    pub(crate) fn answer_macro(&mut self, yes: bool) {
        self.overlay = None;
        if !yes { return self.stop_macro(t("Macro cancelled")); }
        if let Some(run) = self.running_macro.as_mut() { run.wait = None; }
        self.advance_macro(self.clock());
    }

    pub(crate) fn advance_macro(&mut self, now: Instant) {
        let Some(mut run) = self.running_macro.take() else { return };
        let terminal = run.pane.and_then(|id| self.terminal(id)).cloned();
        let outcome = match &run.wait {
            Some(Wait::Output(signal)) => signal.load(Ordering::Acquire),
            Some(Wait::Prompt(mark)) => u8::from(terminal.as_ref().is_some_and(|t| t.lock().prompt_serial() != *mark)),
            Some(Wait::Confirm) => 0,
            Some(Wait::Layer) => u8::from(self.claim_prompt()),
            Some(Wait::Focus) => u8::from(self.focused_pane() == run.pane),
            None => 1,
        };
        let closed = run.pane.is_some_and(|pane| self.panes.get(&pane).is_none_or(|p| p.exited.is_some()));
        let dismissed = matches!(run.wait, Some(Wait::Confirm)) && !self.overlay.as_ref().is_some_and(|o| o.kind == OverlayKind::MacroConfirm);
        let changed = self.focused_pane() == run.pane && self.session_targets() != run.targets;
        let error = if closed || dismissed || changed {
            Some(t("Macro cancelled"))
        } else if outcome == 2 { Some(t("Not enough memory to continue the macro wait")) }
        else if outcome == 3 { Some(t("Macro wait exceeded the search limit")) }
        else if outcome == 0 && run.deadline.is_some_and(|due| now >= due) { Some(t("Macro timed out")) } else { None };
        if let Some(message) = error { self.running_macro = Some(run); return self.stop_macro(message); }
        if outcome == 0 { self.running_macro = Some(run); return; }
        run.wait = None;
        run.deadline = None;
        while let Some(step) = run.steps.pop_front() {
            match step {
                Step::Text(text) => {
                    if self.focused_pane() == run.pane { self.write_focused(text.into_bytes()); }
                    else if let Some(pane) = run.pane { self.write(pane, text.into_bytes()); }
                }
                Step::Action(action, millis) => {
                    if self.focused_pane() != run.pane {
                        run.steps.push_front(Step::Action(action, millis));
                        run.wait = Some(Wait::Focus);
                        run.deadline = now.checked_add(Duration::from_millis(millis));
                        break;
                    }
                    self.run(action);
                    run.pane = self.focused_pane();
                    run.targets = self.session_targets();
                }
                Step::Confirm(question) if !self.claim_prompt() => {
                    run.steps.push_front(Step::Confirm(question));
                    run.wait = Some(Wait::Layer);
                    break;
                }
                Step::Confirm(question) => {
                    self.open_overlay(OverlayKind::MacroConfirm);
                    self.guard_prompt(crate::pointer::Owner::Overlay);
                    if let Some(o) = &mut self.overlay {
                        o.question = Some(question);
                        o.replace_results([("No", t("No")), ("Yes", t("Yes"))].map(|(value, label)| Pick { value: value.into(), label: label.into(), ..Pick::default() }).into());
                    }
                    run.wait = Some(Wait::Confirm);
                    break;
                }
                step => {
                    let Some(term) = run.pane.and_then(|id| self.terminal(id)) else { self.toast(t("Macro cancelled").into(), TOAST); return };
                    let (wait, millis) = match step {
                        Step::Output(pattern, millis) => {
                            let (wait, observer) = output_wait(pattern.ready());
                            term.lock().set_output_observer(Some(observer));
                            (wait, millis)
                        }
                        Step::Prompt(millis) => (Wait::Prompt(term.lock().prompt_serial()), millis),
                        _ => unreachable!(),
                    };
                    run.wait = Some(wait);
                    run.deadline = now.checked_add(Duration::from_millis(millis));
                    break;
                }
            }
        }
        if run.wait.is_some() || !run.steps.is_empty() { self.running_macro = Some(run); self.schedule_timer(); }
        self.dirty = true;
    }
}

#[cfg(test)]
#[path = "../test/macro_runner.rs"]
mod tests;
