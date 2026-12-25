use aster_platform::Platform;
use aster_platform::open_queue::{launch, Completion};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::Child;
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicBool, Ordering};

const HEAD: u64 = 8192;

#[derive(Debug)]
pub enum Failure { Refused, Launch(io::Error), Editor(io::Error) }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Program { Text, Associated }

fn programs(text: bool, executable: bool, associated: bool) -> &'static [Program] {
    match (text, executable, associated) {
        (true, false, true) => &[Program::Associated, Program::Text],
        (true, ..) => &[Program::Text],
        (false, true, _) => &[],
        (false, false, _) => &[Program::Associated],
    }
}

fn is_text(head: &[u8]) -> bool {
    head.starts_with(&[0xFF, 0xFE]) || head.starts_with(&[0xFE, 0xFF]) || !(head.contains(&0) || head.starts_with(b"%PDF-"))
}

fn starts_as_text(path: &Path) -> io::Result<bool> {
    let mut head = Vec::new();
    std::fs::File::open(path)?.take(HEAD).read_to_end(&mut head)?;
    Ok(is_text(&head))
}

type Done = Box<dyn FnOnce(Result<(), Failure>) + Send>;
type Editor = fn(&str) -> Option<Child>;

#[derive(Clone)]
struct Answer(Arc<Mutex<Option<Done>>>);

impl Answer {
    fn send(&self, result: Result<(), Failure>) {
        let done = self.0.lock().unwrap().take();
        if let Some(done) = done { done(result); }
    }
}

fn run(answer: Answer, start: impl FnOnce(&Answer) -> io::Result<Option<Child>> + Send + 'static) {
    let editor = Arc::new(AtomicBool::new(false));
    let (starting, running) = (answer.clone(), editor.clone());
    launch(move || {
        let child = start(&starting)?;
        running.store(child.is_some(), Ordering::Release);
        Ok(child)
    }, Box::new(move |result| match (result, editor.load(Ordering::Acquire)) {
        (Ok(()), false) => {}
        (result, true) => answer.send(result.map_err(Failure::Editor)),
        (result, false) => answer.send(result.map_err(Failure::Launch)),
    }));
}

fn edit(path: &str, editor: Editor, missing: Failure, answer: &Answer) -> Option<Child> {
    let child = editor(path);
    if child.is_none() { answer.send(Err(missing)); }
    child
}

fn associate(path: &str, fallback: Option<Editor>, answer: &Answer, open: impl FnOnce(&str, Completion)) {
    let (copy, answer) = (path.to_owned(), answer.clone());
    open(path, Box::new(move |result| match (result, fallback) {
        (Err(error), Some(editor)) => {
            tracing::warn!("cannot open the edited file with its program: {error}");
            run(answer, move |answer| Ok(edit(&copy, editor, Failure::Launch(error), answer)));
        }
        (result, _) => answer.send(result.map_err(Failure::Launch)),
    }));
}

pub fn open<P: Platform>(copy: PathBuf, template: String, done: impl FnOnce(Result<(), Failure>) + Send + 'static) {
    run(Answer(Arc::new(Mutex::new(Some(Box::new(done))))), move |answer| {
        let path = copy.to_str().ok_or(io::ErrorKind::InvalidInput)?;
        if let Some(mut command) = crate::output_path::configured_editor::<P>(path, None, &template) {
            return aster_platform::spawn_lock::spawn(&mut command).map(Some);
        }
        let executable = P::executable_type(&copy);
        let editor: Editor = crate::output_path::open_text_editor::<P>;
        match programs(starts_as_text(&copy)?, executable, P::has_association(&copy)) {
            [Program::Associated, rest @ ..] => {
                associate(path, (!rest.is_empty()).then_some(editor), answer, P::open_with);
                Ok(None)
            }
            [Program::Text, ..] => {
                let missing = if executable { Failure::Refused } else { Failure::Launch(io::ErrorKind::NotFound.into()) };
                Ok(edit(path, editor, missing, answer))
            }
            [] => {
                answer.send(Err(Failure::Refused));
                Ok(None)
            }
        }
    });
}

#[cfg(test)]
#[path = "../test/edit_open.rs"]
mod tests;
