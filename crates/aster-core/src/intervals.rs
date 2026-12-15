pub(crate) fn preferred<T>(
    higher: impl IntoIterator<Item = T>,
    lower: impl IntoIterator<Item = T>,
    bounds: impl Fn(&T) -> (usize, usize),
) -> impl Iterator<Item = T> {
    let mut higher = higher.into_iter().peekable();
    let mut lower = lower.into_iter().peekable();
    std::iter::from_fn(move || loop {
        let Some(candidate) = lower.peek() else { return higher.next() };
        let Some(previous) = higher.peek() else { return lower.next() };
        let (start, end) = bounds(candidate);
        let (left, right) = bounds(previous);
        if right <= start { return higher.next(); }
        if left >= end { return lower.next(); }
        lower.next();
    })
}

#[cfg(test)]
#[path = "../test/intervals.rs"]
mod tests;
