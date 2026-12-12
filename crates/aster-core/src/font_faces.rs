#[derive(Clone, Debug, Eq, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct FontRange {
    pub start: String,
    pub end: String,
    pub family: String,
}

impl FontRange {
    pub fn bounds(&self) -> Option<(char, char)> {
        let scalar = |s: &str| {
            let digits = s.strip_prefix("U+").or_else(|| s.strip_prefix("0x"))?;
            u32::from_str_radix(digits, 16).ok().and_then(char::from_u32)
        };
        let (start, end) = (scalar(self.start.trim())?, scalar(self.end.trim())?);
        (start <= end && !self.family.trim().is_empty()).then_some((start, end))
    }
}

fn tag(name: &str) -> Option<[u8; 4]> {
    let bytes: [u8; 4] = name.as_bytes().try_into().ok()?;
    bytes.iter().all(u8::is_ascii_graphic).then_some(bytes)
}

impl crate::config::Font {
    pub fn invalid_tags(&self) -> impl Iterator<Item = &String> {
        self.features.iter().filter(|s| tag(s.strip_prefix('-').unwrap_or(s)).is_none())
            .chain(self.variations.iter().filter(|(k, v)| tag(k).is_none() || !v.is_finite()).map(|(k, _)| k))
    }
}

impl crate::config::Config {
    pub fn font_plan(&self) -> aster_gfx::font_plan::FontPlan {
        let mut plan = self.terminal.font_plan();
        let mut features = std::collections::BTreeMap::new();
        for value in &self.font.features {
            if let Some(name) = tag(value.strip_prefix('-').unwrap_or(value)) {
                features.insert(name, !value.starts_with('-'));
            }
        }
        plan.features = features.into_iter().collect();
        plan.variations = self.font.variations.iter().filter(|(_, v)| v.is_finite()).filter_map(|(k, v)| Some((tag(k)?, *v))).collect();
        plan
    }
}

impl crate::config::Terminal {
    pub fn font_plan(&self) -> aster_gfx::font_plan::FontPlan {
        aster_gfx::font_plan::FontPlan {
            stretch: self.stretch_value(),
            styles: [&self.font_bold, &self.font_italic, &self.font_bold_italic].map(|s| s.trim().to_owned()),
            ranges: self.font_ranges.iter().filter_map(|r| r.bounds().map(|(a, b)| (a, b, r.family.trim().to_owned()))).collect(),
            ..Default::default()
        }
    }

    pub(crate) fn stretch_value(&self) -> u8 {
        match self.font_stretch.as_str() {
                "condensed" => 3, "semi-condensed" => 4, "semi-expanded" => 6, "expanded" => 7, _ => 5,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FontFace {
    pub weight: u16,
    pub style: u8,
    pub stretch: u8,
}

pub(crate) fn weights(faces: &[FontFace], current: u16, stretch: u8) -> Vec<(u16, bool)> {
    let mut weights = faces.iter().filter(|face| face.style == 0 && face.stretch == stretch).map(|face| (face.weight, true)).collect::<Vec<_>>();
    if !weights.iter().any(|&(weight, _)| weight == current) { weights.push((current, false)); }
    weights.sort_unstable();
    weights.dedup();
    weights
}

#[cfg(test)]
#[path = "../test/font_faces.rs"]
mod tests;
