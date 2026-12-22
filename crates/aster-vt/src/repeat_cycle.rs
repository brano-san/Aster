use crate::graphemes::Clusters;
use crate::{Cell, Column, Line, Listener, Point};
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::term::Term;

#[derive(PartialEq)]
struct Screen {
    cells: Vec<Cell>,
    cursor: (Point, bool),
    cluster: (Option<Point>, String),
    images: Vec<(u64, u32, i32, usize)>,
}

pub(crate) struct RepeatCycle {
    period: usize,
    left: usize,
    step: usize,
    screen: Option<Screen>,
}

impl RepeatCycle {
    pub fn new(period: usize, count: usize) -> Self { Self { period, left: count, step: 0, screen: None } }

    pub fn redundant(&mut self, term: &Term<Listener>, clusters: &Clusters, images: impl Fn() -> Vec<(u64, u32, i32, usize)>) -> usize {
        if self.step == 0 {
            self.step = self.period;
            if self.left >= self.period {
                let grid = term.grid();
                let cells = (0..term.screen_lines() as i32).flat_map(|line| grid[Line(line)][Column(0)..].iter().cloned()).collect();
                let screen = Screen { cells, cursor: (grid.cursor.point, grid.cursor.input_needs_wrap), cluster: clusters.state(), images: images() };
                if self.screen.as_ref() == Some(&screen) {
                    let skipped = self.left / self.period * self.period;
                    self.left -= skipped;
                    return skipped;
                }
                self.screen = Some(screen);
            }
        }
        self.step -= 1;
        self.left = self.left.saturating_sub(1);
        0
    }
}
