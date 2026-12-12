#[derive(Clone, Debug, PartialEq)]
pub struct FontPlan {
    pub features: Vec<([u8; 4], bool)>,
    pub variations: Vec<([u8; 4], f32)>,
    pub stretch: u8,
    pub styles: [String; 3],
    pub ranges: Vec<(char, char, String)>,
}

impl Default for FontPlan {
    fn default() -> Self {
        Self { stretch: 5, styles: Default::default(), ranges: Vec::new(), features: Vec::new(), variations: Vec::new() }
    }
}

impl FontPlan {
    pub fn features_for(&self, ligatures: bool) -> impl Iterator<Item = ([u8; 4], u32)> + '_ {
        let standard = [*b"liga", *b"calt"];
        let defaults = standard.into_iter().map(move |tag| {
            let enabled = ligatures && self.features.iter().find(|f| f.0 == tag).is_none_or(|f| f.1);
            (tag, u32::from(enabled))
        });
        defaults.chain(self.features.iter().filter(move |f| !standard.contains(&f.0)).map(|&(tag, on)| (tag, u32::from(on))))
    }

    pub fn style_index(bold: bool, italic: bool) -> Option<usize> {
        (usize::from(bold) + 2 * usize::from(italic)).checked_sub(1)
    }

    pub fn ranges_for(&self, c: char) -> impl Iterator<Item = usize> + '_ {
        self.ranges.iter().enumerate().filter_map(move |(i, (start, end, _))| (*start <= c && c <= *end).then_some(i))
    }
}
