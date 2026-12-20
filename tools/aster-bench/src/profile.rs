use crate::runner::{Batch, Scale, Stats};
use crate::report::{Method, Record};
use std::collections::BTreeMap;

pub type Case = (&'static str, fn(&mut Profile));

#[derive(Default)]
struct Samples {
    times: Vec<f64>,
    allocs: f64,
    bytes: f64,
    input: usize,
}

impl Samples {
    fn record(&mut self, batch: Batch, units: f64, input: usize) {
        self.times.push(batch.elapsed.as_nanos() as f64 / units);
        self.allocs += batch.allocs as f64 / units;
        self.bytes += batch.bytes as f64 / units;
        self.input = input;
    }

    fn stats(mut self) -> Stats {
        let n = self.times.len() as f64;
        Stats::from_samples(&mut self.times, self.allocs / n, self.bytes / n)
    }
}

pub struct Profile {
    pub scale: Scale,
    pub samples: usize,
    name: &'static str,
    rows: BTreeMap<String, Samples>,
    counts: BTreeMap<String, Vec<f64>>,
}

impl Profile {
    pub fn new(scale: Scale, samples: usize) -> Self {
        Self { scale, samples, name: "", rows: BTreeMap::new(), counts: BTreeMap::new() }
    }

    pub fn run(&mut self, name: &'static str, run: fn(&mut Self)) {
        self.name = name;
        run(self);
    }

    pub fn count(&mut self, label: &str, value: f64) {
        self.counts.entry(format!("{}/{label}", self.name)).or_default().push(value);
    }

    pub fn record(&mut self, label: &str, batch: Batch, units: usize, input: usize) {
        self.rows.entry(format!("{}/{label}", self.name)).or_default().record(batch, units as f64, input);
    }

    pub fn per_mib(&mut self, batch: Batch, bytes: usize) {
        let mib = 1024 * 1024;
        self.rows.entry(format!("{}/per_mib", self.name)).or_default().record(batch, bytes as f64 / mib as f64, mib);
    }

    pub fn stages<const N: usize>(&mut self, label: &str, parts: [(&str, Batch); N], units: usize, input: usize) -> Batch {
        let mut total = Batch::default();
        for (stage, batch) in parts {
            self.record(&format!("{label}/{stage}"), batch, units, 0);
            total.elapsed += batch.elapsed;
            total.allocs += batch.allocs;
            total.bytes += batch.bytes;
        }
        self.record(label, total, units, input);
        total
    }

    pub fn finish(self, passes: usize) -> Vec<(String, Record)> {
        let counts = self.counts.into_iter().map(|(name, mut values)| {
            let stats = Stats::from_samples(&mut values, 0., 0.);
            (name, Record { stats, method: Method::Count, passes, input: 0 })
        });
        counts.chain(self.rows.into_iter().map(|(name, row)| {
            let input = row.input;
            (name, Record { stats: row.stats(), method: Method::Pooled, passes, input })
        })).collect()
    }
}

#[cfg(test)]
#[path = "../test/profile.rs"]
mod tests;
