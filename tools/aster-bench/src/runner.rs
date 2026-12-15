use std::alloc::{GlobalAlloc, Layout, System};
use std::hint::black_box;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

struct Counting;

#[global_allocator]
static ALLOCATOR: Counting = Counting;

static ALLOCATIONS: AtomicU64 = AtomicU64::new(0);
static REALLOCATIONS: AtomicU64 = AtomicU64::new(0);
static BYTES: AtomicU64 = AtomicU64::new(0);

fn count(pointer: *mut u8, size: usize, calls: &AtomicU64) -> *mut u8 {
    if !pointer.is_null() {
        calls.fetch_add(1, Relaxed);
        BYTES.fetch_add(size as u64, Relaxed);
    }
    pointer
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count(System.alloc(layout), layout.size(), &ALLOCATIONS)
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        count(System.alloc_zeroed(layout), layout.size(), &ALLOCATIONS)
    }

    unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        count(System.realloc(pointer, layout, size), size, &REALLOCATIONS)
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        System.dealloc(pointer, layout)
    }
}

#[derive(Clone, Copy)]
pub struct Scale {
    tiny: bool,
}

impl Scale {
    pub const FULL: Self = Self { tiny: false };
    #[cfg(test)]
    pub const TINY: Self = Self { tiny: true };

    pub fn pick(self, full: usize, tiny: usize) -> usize {
        if self.tiny { tiny } else { full }
    }
}

pub struct Bench {
    pub name: &'static str,
    pub setup: Box<dyn Fn(Scale) -> Work>,
}

impl Bench {
    pub fn new(name: &'static str, setup: impl Fn(Scale) -> Work + 'static) -> Self {
        Self { name, setup: Box::new(setup) }
    }
}

#[derive(Clone, Copy, Default)]
pub struct Batch {
    pub elapsed: Duration,
    pub allocs: u64,
    pub bytes: u64,
}

fn calls() -> u64 {
    ALLOCATIONS.load(Relaxed).wrapping_add(REALLOCATIONS.load(Relaxed))
}

impl Batch {
    pub fn time<T>(&mut self, run: impl FnOnce() -> T) -> T {
        let start = Instant::now();
        let allocs = calls();
        let bytes = BYTES.load(Relaxed);
        let result = run();
        self.elapsed += start.elapsed();
        self.allocs += calls().wrapping_sub(allocs);
        self.bytes += BYTES.load(Relaxed).wrapping_sub(bytes);
        result
    }
}

pub struct Work {
    run: Box<dyn FnMut(usize) -> Batch>,
    pub input_bytes: usize,
}

impl Work {
    pub fn new<T>(mut op: impl FnMut() -> T + 'static) -> Self {
        let run = move |n| {
            let mut batch = Batch::default();
            batch.time(|| for _ in 0..n { black_box(op()); });
            batch
        };
        Self { run: Box::new(run), input_bytes: 0 }
    }

    pub fn prepared<S: 'static, T>(mut state: S, mut prepare: impl FnMut(&mut S) + 'static, mut op: impl FnMut(&mut S) -> T + 'static) -> Self {
        let run = move |n| {
            let mut batch = Batch::default();
            for _ in 0..n {
                prepare(&mut state);
                batch.time(|| { black_box(op(&mut state)); });
            }
            batch
        };
        Self { run: Box::new(run), input_bytes: 0 }
    }

    pub fn throughput(mut self, bytes: usize) -> Self {
        self.input_bytes = bytes;
        self
    }

    pub fn measure(&mut self, samples: usize) -> Stats {
        let mut n = 1;
        loop {
            let start = Instant::now();
            let warm = (self.run)(n);
            let wall = start.elapsed().as_secs_f64();
            let seconds = warm.elapsed.as_secs_f64();
            let factor = (0.020 / seconds).min(0.100 / wall).clamp(0.01, 32.0);
            n = ((n as f64 * factor).round() as usize).clamp(1, 100_000_000);
            if seconds >= 0.005 || wall >= 0.025 || n == 100_000_000 { break; }
        }
        let mut times = Vec::with_capacity(samples);
        let mut allocs = 0;
        let mut bytes = 0;
        for _ in 0..samples {
            let batch = (self.run)(n);
            times.push(batch.elapsed.as_nanos() as f64 / n as f64);
            allocs += batch.allocs;
            bytes += batch.bytes;
        }
        let count = samples as f64 * n as f64;
        Stats::from_samples(&mut times, allocs as f64 / count, bytes as f64 / count)
    }

    #[cfg(test)]
    pub fn once(&mut self) {
        (self.run)(1);
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stats {
    pub median: f64,
    pub min: f64,
    pub p90: f64,
    pub allocs: f64,
    pub bytes: f64,
}

impl Stats {
    pub fn from_samples(times: &mut [f64], allocs: f64, bytes: f64) -> Self {
        times.sort_unstable_by(f64::total_cmp);
        let n = times.len();
        let median = (times[(n - 1) / 2] + times[n / 2]) / 2.0;
        Self { median, min: times[0], p90: times[(9 * n).div_ceil(10) - 1], allocs, bytes }
    }

    pub fn faster(self, other: Self) -> Self {
        if other.median < self.median { other } else { self }
    }
}

#[cfg(test)]
#[path = "../test/runner.rs"]
mod tests;
