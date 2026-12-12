use crate::app::{App, Pane};
use crate::config;
use crate::panes::PaneId;
use aster_gfx::render::Rect;
use aster_vt::{TermMode, Terminal};
use std::time::{Duration, Instant};

pub(crate) struct Offer {
    host: String,
    shell: Option<String>,
    generation: u64,
    prompt: u64,
    seq: u64,
    pub due: Option<Instant>,
    pub ready: bool,
}

fn program(word: &str) -> &str {
    let name = word.rsplit(['/', '\\']).next().unwrap_or_default();
    name.strip_suffix(".exe").unwrap_or(name)
}

fn destination(command: &str, parent: &str) -> Option<(String, Option<String>)> {
    let words = crate::settings::split_args(command);
    let (first, args) = words.split_first()?;
    let name = program(&first.to_ascii_lowercase()).to_owned();
    let mut args = args.iter().map(String::as_str);
    let host = match name.as_str() {
        "ssh" => loop {
            let arg = args.next()?;
            if !arg.starts_with('-') { break arg.rsplit('@').next()?; }
            if matches!(arg, "-p"|"-i"|"-o"|"-J"|"-l"|"-F"|"-b"|"-c"|"-D"|"-E"|"-e"|"-I"|"-L"|"-m"|"-O"|"-Q"|"-R"|"-S"|"-W"|"-w") { args.next()?; }
        },
        "wsl" => args.by_ref().find(|a| matches!(*a, "-d" | "--distribution")).and_then(|_| args.next()).unwrap_or("wsl"),
        "docker" | "podman" | "kubectl" if args.next()? == "exec" => {
            let (mut interactive, mut tty) = (false, false);
            loop {
                let arg = args.next()?;
                if !arg.starts_with('-') {
                    if !(interactive && tty) { return None; }
                    break arg;
                }
                if matches!(arg, "-n"|"--namespace"|"-c"|"--container"|"-u"|"--user"|"-e"|"--env"|"-w"|"--workdir") { args.next()?; continue; }
                interactive |= matches!(arg, "-i"|"-it"|"-ti"|"--interactive"|"--stdin");
                tty |= matches!(arg, "-t"|"-it"|"-ti"|"--tty");
            }
        }
        "poetry" | "pipenv" if args.next()? == "shell" => parent,
        "nix-shell" | "su" => parent,
        "sudo" if args.any(|arg| matches!(arg, "-i"|"-s"|"--login"|"--shell")) => parent,
        _ => return None,
    };
    if host.is_empty() || host.len() > 255 || !host.chars().all(|c| c.is_alphanumeric() || ".-_:/[]".contains(c)) { return None; }
    let shell = words.iter().skip(1).map(|w| program(w)).find(|w| matches!(*w, "bash"|"fish"|"zsh")).map(str::to_owned);
    Some((host.to_lowercase(), shell))
}

fn allowed(config: &config::Terminal, host: &str) -> bool {
    config.offer_nested_integration && !config.nested_integration_exclusions.iter().any(|h| h.eq_ignore_ascii_case(host))
}

impl Offer {
    pub fn start(pane: &Pane, config: &config::Terminal, now: Instant, seq: u64) -> Option<Self> {
        if !config.offer_nested_integration { return None; }
        let vt = pane.terminal.lock();
        if vt.prompt_serial() == 0 { return None; }
        let parent = pane.profile.ssh.as_deref().unwrap_or("localhost").rsplit('@').next()?;
        let (host, shell) = destination(vt.running_command()?, parent)?;
        allowed(config, &host).then(|| Self { host, shell, generation: pane.generation, prompt: vt.prompt_serial(), seq, due: Some(now + Duration::from_secs(3)), ready: false })
    }

    pub fn active(&self, vt: &Terminal, config: &config::Terminal, generation: u64) -> bool {
        self.generation == generation && self.prompt == vt.prompt_serial() && vt.shell_command_running() && allowed(config, &self.host)
    }

    pub fn observe(&mut self, now: Instant, seq: u64) -> bool {
        if self.ready || self.due.is_some_and(|due| now < due) { return false; }
        self.due = None;
        self.ready = self.seq != seq;
        self.ready
    }
}

impl App {
    pub(crate) fn nested_chip(&self, id: PaneId, grid: Rect, row: f32, scale: f32) -> Option<[Rect; 2]> {
        let pane = self.panes.get(&id)?;
        let offer = pane.status.nested.as_ref().filter(|o| o.ready)?;
        if self.rewind.is_some() || pane.exited.is_some() || pane.disconnected || self.cli_send_policy(id, false).is_none() { return None; }
        let vt = pane.terminal.lock();
        if !offer.active(&vt, &self.config.terminal, pane.generation) || vt.display_offset() != 0 || vt.mode().contains(TermMode::ALT_SCREEN) { return None; }
        let gap = 4.0 * scale;
        let h = row + gap;
        let stacked = grid.w < 434.0 * scale;
        let w = (grid.w - gap * 2.0).min(212.0 * scale);
        let height = if stacked { h * 2.0 + gap } else { h };
        if w < 185.0 * scale || grid.h < 2.0 * height + row { return None; }
        let cursor = grid.y + row * vt.cursor().line as f32;
        let y = if cursor + row + height <= grid.bottom() { cursor + row } else { cursor - height };
        let first = Rect::new(grid.x + gap, y, w, h).snap();
        let second = if stacked { Rect::new(first.x, first.bottom() + gap, w, h) } else { Rect::new(first.right() + gap, y, w, h) };
        Some([first, second.snap()])
    }

    pub(crate) fn choose_nested(&mut self, id: PaneId, exclude: bool) {
        let Some(pane) = self.panes.get_mut(&id) else { return };
        let Some(offer) = pane.status.nested.take() else { return };
        self.dirty = true;
        if !offer.ready || !offer.active(&pane.terminal.lock(), &self.config.terminal, pane.generation) { return; }
        if exclude {
            self.config.terminal.nested_integration_exclusions.push(offer.host);
            self.push_save_config();
            return;
        }
        let shell = offer.shell.or_else(|| pane.status.program.clone()).unwrap_or_default();
        if self.cli_send_policy(id, false).is_none() { return; }
        match aster_proto::remote_shell::session_line(&shell) {
            Ok(line) => self.send_paste(id, &line, 0, 0),
            Err(_) => self.output_notice(crate::i18n::t("shell marks unavailable")),
        }
    }
}

#[cfg(test)]
#[path = "../test/nested_shell.rs"]
mod tests;
