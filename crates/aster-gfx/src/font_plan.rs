#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FontPlan {
    pub stretch: u8,
    pub styles: [String; 3],
    pub ranges: Vec<(char, char, String)>,
}

impl Default for FontPlan {
    fn default() -> Self {
        Self { stretch: 5, styles: Default::default(), ranges: Vec::new() }
    }
}

impl FontPlan {
    pub fn style_index(bold: bool, italic: bool) -> Option<usize> {
        (usize::from(bold) + 2 * usize::from(italic)).checked_sub(1)
    }

    pub fn ranges_for(&self, c: char) -> impl Iterator<Item = usize> + '_ {
        self.ranges.iter().enumerate().filter_map(move |(i, (start, end, _))| (*start <= c && c <= *end).then_some(i))
    }
}
