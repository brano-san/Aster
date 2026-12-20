use crate::app::{App, Effect};
use crate::panes::PaneId;
use aster_gfx::render::Rect;
use aster_proto::quote::{shell_kind, ShellKind};

const PORCELAIN: &str = "add am archive backfill bisect branch bundle checkout cherry-pick clean clone commit describe diff fetch format-patch gc grep init log maintenance merge mv notes pull push range-diff rebase reset restore revert rm shortlog show sparse-checkout stash status submodule survey switch tag worktree config fast-export fast-import filter-branch mergetool pack-refs prune reflog refs remote repack replace annotate blame bugreport count-objects diagnose difftool fsck help merge-tree rerere show-branch verify-commit verify-tag version whatchanged";

pub(crate) enum Offer {
    Ready(String),
    Looking(String),
}

const MAX_WORD: usize = 80;
type Row = [usize; MAX_WORD + 1];

fn distance(a: &[u8], b: &[u8], rows: &mut [Row; 3]) -> usize {
    let [mut two_back, mut previous, mut row] = rows.each_mut();
    for (i, cell) in previous[..=b.len()].iter_mut().enumerate() { *cell = i; }
    for (i, &x) in a.iter().enumerate() {
        row[0] = i + 1;
        for (j, &y) in b.iter().enumerate() {
            row[j+1] = (previous[j] + usize::from(!x.eq_ignore_ascii_case(&y))).min(previous[j+1]+1).min(row[j]+1);
            if i > 0 && j > 0 && x.eq_ignore_ascii_case(&b[j-1]) && a[i-1].eq_ignore_ascii_case(&y) {
                row[j+1] = row[j+1].min(two_back[j-1]+1);
            }
        }
        (two_back, previous, row) = (previous, row, two_back);
    }
    previous[b.len()]
}

pub fn closest<'a>(word: &str, names: impl Iterator<Item=&'a str>) -> Option<&'a str> {
    if !safe_word(word) { return None; }
    let mut rows = [[0; MAX_WORD + 1]; 3];
    names.filter(|name| safe_word(name) && word.len().abs_diff(name.len()) <= 2)
        .map(|name| (distance(word.as_bytes(), name.as_bytes(), &mut rows), name))
        .filter(|(distance, _)| *distance <= 2).min().filter(|(d, _)| *d > 0).map(|(_, name)| name)
}

fn safe_word(s: &str) -> bool {
    !s.is_empty() && s.len() <= MAX_WORD && !s.starts_with('-') && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

fn suggest(command: &str, output: &str, executable: &str) -> Option<Offer> {
    let shell = shell_kind(executable);
    let command = command.trim();
    if command.is_empty() || command.len() > 4096 || command.chars().any(char::is_control) { return None; }
    let diagnostic = output.to_ascii_lowercase();
    let mut words = command.split_whitespace();
    let first = words.next()?;
    let arg = words.next();
    if first == "git" {
        if arg == Some("push") && diagnostic.contains("upstream") {
            for line in output.lines() {
                let mut fields = line.split_whitespace();
                if fields.by_ref().take(4).eq(["git", "push", "--set-upstream", "origin"]) {
                    let branch = fields.next()?;
                    if fields.next().is_none() && !branch.starts_with('-') && branch.bytes().all(|b| b.is_ascii_alphanumeric() || b"/_-.".contains(&b)) {
                        return Some(Offer::Ready(format!("git push --set-upstream origin {branch}")));
                    }
                }
            }
        }
        if let Some(sub) = arg.filter(|_| diagnostic.contains("is not a git command")) {
            if let Some(name) = closest(sub, PORCELAIN.split_whitespace()) {
                let rest = command[first.len()..].trim_start();
                return Some(Offer::Ready(format!("git {name}{}", &rest[sub.len()..])));
            }
        }
    }
    if first == "cd" && (diagnostic.contains("no such file") || diagnostic.contains("cannot find path") || diagnostic.contains("does not exist")) {
        let path = command[first.len()..].trim();
        let bare = path.strip_prefix('\'').and_then(|p| p.strip_suffix('\'')).or_else(|| path.strip_prefix('"').and_then(|p| p.strip_suffix('"'))).unwrap_or(path);
        if bare.is_empty() || bare.starts_with('-') || bare.chars().any(|c| !c.is_alphanumeric() && !"/\\._-: ".contains(c)) || (bare == path && bare.contains(' ')) { return None; }
        return match shell {
            ShellKind::Unix => Some(Offer::Ready(format!("mkdir -p {path} && cd {path}"))),
            ShellKind::PowerShell if executable.rsplit(['/', '\\']).next().is_some_and(|s| s.eq_ignore_ascii_case("pwsh") || s.eq_ignore_ascii_case("pwsh.exe")) =>
                Some(Offer::Ready(format!("New-Item -ItemType Directory -Path {path} && cd {path}"))),
            ShellKind::PowerShell => Some(Offer::Ready(format!("New-Item -ItemType Directory -Path {path} | Out-Null; Set-Location {path}"))),
            ShellKind::Cmd => None,
        };
    }
    if shell == ShellKind::Unix && first != "sudo" && diagnostic.contains("permission denied") {
        return Some(Offer::Ready(format!("sudo {command}")));
    }
    (safe_word(first) && (diagnostic.contains("not recognized") || diagnostic.contains("command not found") || diagnostic.contains(": not found"))).then(|| Offer::Looking(command.to_owned()))
}

impl App {
    pub(crate) fn offer_correction(&mut self, pane: PaneId, code: Option<i32>) {
        let Some(p) = self.panes.get_mut(&pane) else { return };
        p.correction = None;
        if !self.config.terminal.suggest_corrections || code.unwrap_or(0) == 0 || p.exited.is_some() { return; }
        let Some((command, output)) = p.terminal.lock().failed_command_context() else { return };
        let local = p.profile.ssh.is_none() && !p.profile.is_wsl();
        p.correction = suggest(&command, &output, if local { &p.profile.command } else { "" });
        if let Some(Offer::Looking(command)) = &p.correction {
            if !local { p.correction = None; return; }
            self.effects.push(Effect::FindExecutable { pane, generation: p.generation, seq: p.command_seq, word: command.split_whitespace().next().unwrap().to_owned() });
        }
        self.dirty = true;
    }

    pub fn executable_found(&mut self, pane: PaneId, generation: u64, seq: u64, name: Option<String>) {
        let Some(p) = self.panes.get_mut(&pane).filter(|p| p.generation == generation && p.command_seq == seq) else { return };
        if let Some(Offer::Looking(command)) = &p.correction {
            p.correction = name.filter(|s| safe_word(s)).map(|name| Offer::Ready(format!("{name}{}", &command[command.find(char::is_whitespace).unwrap_or(command.len())..])));
            self.dirty = true;
        }
    }

    pub(crate) fn correction_chip(&self, pane: PaneId, grid: Rect, row: f32, scale: f32) -> Option<(Rect, &str)> {
        let p = self.panes.get(&pane)?;
        let Offer::Ready(text) = p.correction.as_ref()? else { return None };
        if !self.config.terminal.suggest_corrections || p.exited.is_some() || self.rewind.is_some() { return None; }
        let t = p.terminal.lock();
        if t.display_offset() != 0 || t.private_input() || t.mode().contains(aster_vt::TermMode::ALT_SCREEN) { return None; }
        let h = row + 4.0*scale;
        let width = ((24 + text.chars().count()) as f32 * 7.0*scale).min(grid.w-8.0*scale);
        if width < 60.0*scale || grid.h < 2.0*h { return None; }
        let cursor = grid.y + row*t.cursor().line as f32;
        let y = if cursor + row + h <= grid.bottom() { cursor + row } else { (cursor-h).max(grid.y) };
        Some((Rect::new(grid.x+4.0*scale, y, width, h).snap(), text))
    }

    pub(crate) fn correction_key(&mut self, pane: PaneId, key: crate::input::Key) -> bool {
        let Some(p) = self.panes.get_mut(&pane) else { return false };
        if p.correction.is_none() { return false; }
        if !self.config.terminal.suggest_corrections || p.exited.is_some() { p.correction=None; return false; }
        if key == crate::input::Key::Escape {
            p.correction = None;
        } else if key == crate::input::Key::Enter && matches!(p.correction, Some(Offer::Ready(_))) {
            let t = p.terminal.lock();
            let active = t.display_offset() == 0 && !t.private_input() && !t.mode().contains(aster_vt::TermMode::ALT_SCREEN);
            drop(t);
            let Some(Offer::Ready(text)) = p.correction.take() else { return false };
            if !active { return false; }
            self.send_paste(pane, &text, 0, 0);
        } else { return false; }
        self.dirty = true;
        true
    }
}

#[cfg(test)]
#[path = "../test/corrections.rs"]
mod tests;
