#[derive(Clone)]
pub struct Random(u64);

impl Random {
    pub fn new(seed: u64) -> Self { Self(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15)) }

    pub fn below(&mut self, limit: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 33) as usize % limit
    }

    pub fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T { &items[self.below(items.len())] }
}

struct Seed(u64);

impl Drop for Seed {
    fn drop(&mut self) {
        if std::thread::panicking() { eprintln!("failed with seed {}", self.0); }
    }
}

pub fn rounds(default: u64, test: impl Fn(&mut Random)) {
    let seeds = std::env::var("ASTER_RANDOM_SEEDS").map_or(1..=default, |range| {
        let (first, last) = range.split_once('-').unwrap();
        first.parse().unwrap()..=last.parse().unwrap()
    });
    for seed in seeds {
        let _seed = Seed(seed);
        test(&mut Random::new(seed));
    }
}
