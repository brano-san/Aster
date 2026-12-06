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

impl crate::config::Terminal {
    pub fn font_plan(&self) -> aster_gfx::font_plan::FontPlan {
        aster_gfx::font_plan::FontPlan {
            stretch: self.stretch_value(),
            styles: [&self.font_bold, &self.font_italic, &self.font_bold_italic].map(|s| s.trim().to_owned()),
            ranges: self.font_ranges.iter().filter_map(|r| r.bounds().map(|(a, b)| (a, b, r.family.trim().to_owned()))).collect(),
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
