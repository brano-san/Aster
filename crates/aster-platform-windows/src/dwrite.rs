use crate::err;
use aster_gfx::font_plan::FontPlan;
use aster_gfx::hash::FxHashMap;
use aster_gfx::text::{FontFamily, FontMetrics, FontStyle, GlyphBitmap, GlyphKey, ShapedGlyph, ShapedText, TextBackend};
use aster_platform::PlatformError;
use std::sync::{Mutex, PoisonError};
use std::ffi::c_void;
use std::mem::ManuallyDrop;
use std::slice::from_raw_parts;
use windows::core::{w, Interface, PCWSTR};
use windows::Win32::Foundation::RECT;
use windows::Win32::Globalization::GetUserDefaultLocaleName;
use windows::Win32::Graphics::DirectWrite::*;
use windows_core::{implement, ComObject, IUnknown, Ref, BOOL};

fn glyph_extent(r: RECT) -> Option<(u32, u32)> {
    let width = r.right.checked_sub(r.left)?.max(0) as u32;
    let height = r.bottom.checked_sub(r.top)?.max(0) as u32;
    (width <= 4096 && height <= 4096 && r.top != i32::MIN).then_some((width, height))
}

struct GlyphMask {
    analysis: IDWriteGlyphRunAnalysis,
    bounds: RECT,
}

impl GlyphMask {
    unsafe fn new(factory: &IDWriteFactory2, run: &DWRITE_GLYPH_RUN, x: f32, y: f32) -> Option<Self> {
        let analysis = factory
            .CreateGlyphRunAnalysis(
                run,
                None,
                DWRITE_RENDERING_MODE_NATURAL_SYMMETRIC,
                DWRITE_MEASURING_MODE_NATURAL,
                DWRITE_GRID_FIT_MODE_DEFAULT,
                DWRITE_TEXT_ANTIALIAS_MODE_GRAYSCALE,
                x,
                y,
            )
            .ok()?;
        let bounds = analysis.GetAlphaTextureBounds(DWRITE_TEXTURE_ALIASED_1x1).ok()?;
        Some(Self { analysis, bounds })
    }

    unsafe fn read(&self, data: &mut Vec<u8>) -> Option<(u32, u32)> {
        let (width, height) = glyph_extent(self.bounds)?;
        resize_pixels(data, width as usize * height as usize)?;
        if !data.is_empty() {
            self.analysis.CreateAlphaTexture(DWRITE_TEXTURE_ALIASED_1x1, &self.bounds, data).ok()?;
        }
        Some((width, height))
    }
}

fn colored_cluster(text: &str) -> bool {
    let mut chars = text.chars();
    let Some(first) = chars.next() else { return false };
    match chars.next() {
        Some('\u{fe0e}') => false,
        Some('\u{fe0f}' | '\u{1f3fb}'..='\u{1f3ff}') => true,
        _ => aster_vt::character_width(first) == 2 || matches!(first, '\u{1f1e6}'..='\u{1f1ff}'),
    }
}

fn resize_pixels(data: &mut Vec<u8>, bytes: usize) -> Option<()> {
    data.try_reserve(bytes.saturating_sub(data.len())).ok()?;
    data.resize(bytes, 0);
    Some(())
}

fn blend(target: &mut [u8; 4], color: [u8; 4], coverage: u8) {
    let part = |value: u8, share: u32| (u32::from(value) * share + 127) / 255;
    let alpha = part(color[3], coverage.into());
    for (channel, value) in target.iter_mut().zip([color[0], color[1], color[2], 255]) {
        *channel = (part(value, alpha) + part(*channel, 255 - alpha)) as u8;
    }
}

struct Run {
    face: IDWriteFontFace,
    x: f32,
    y: f32,
    rtl: bool,
    text_pos: u32,
    glyphs: std::ops::Range<usize>,
}

struct Glyph {
    id: u16,
    advance: f32,
    offset: (f32, f32),
    first: u32,
}

struct GlyphInput<'a> {
    count: usize,
    ids: &'a [u16],
    advances: &'a [f32],
    offsets: &'a [DWRITE_GLYPH_OFFSET],
    clusters: &'a [u16],
}

impl<'a> GlyphInput<'a> {
    unsafe fn borrow(run: &'a DWRITE_GLYPH_RUN, desc: &'a DWRITE_GLYPH_RUN_DESCRIPTION) -> windows_core::Result<Self> {
        unsafe fn view<T>(_owner: &impl Sized, data: *const T, count: usize) -> windows_core::Result<&[T]> {
            if data.is_null() || count == 0 { return Ok(&[]); }
            if count > isize::MAX as usize / size_of::<T>() { return Err(windows::Win32::Foundation::E_INVALIDARG.into()); }
            Ok(unsafe { from_raw_parts(data, count) })
        }

        let count = run.glyphCount as usize;
        unsafe {
            Ok(Self {
                count,
                ids: view(run, run.glyphIndices, count)?,
                advances: view(run, run.glyphAdvances, count)?,
                offsets: view(run, run.glyphOffsets, count)?,
                clusters: view(desc, desc.clusterMap, desc.stringLength as usize)?,
            })
        }
    }
}

#[derive(Default)]
struct Runs {
    rows: Vec<Run>,
    glyphs: Vec<Glyph>,
}

impl Runs {
    fn append(&mut self, input: GlyphInput<'_>) -> std::ops::Range<usize> {
        let start = self.glyphs.len();
        #[cfg(test)]
        {
            tests::grow(self.rows.capacity(), self.rows.len() + 1);
            tests::grow(self.glyphs.capacity(), start + input.count);
        }
        self.glyphs.reserve(input.count);
        for i in 0..input.count {
            let id = input.ids.get(i).copied().unwrap_or_default();
            let advance = input.advances.get(i).copied().unwrap_or_default();
            let offset = input.offsets.get(i).map_or((0.0, 0.0), |value| (value.advanceOffset, value.ascenderOffset));
            self.glyphs.push(Glyph { id, advance, offset, first: u32::MAX });
        }
        let glyphs = &mut self.glyphs[start..];
        for (i, &g) in input.clusters.iter().enumerate().rev() {
            if let Some(slot) = glyphs.get_mut(g as usize) { slot.first = i as u32; }
        }
        start..self.glyphs.len()
    }

    fn clear(&mut self) {
        self.rows.clear();
        self.glyphs.clear();
        if self.rows.capacity() > 4096 { self.rows = Vec::new(); }
        if self.glyphs.capacity() > 65536 { self.glyphs = Vec::new(); }
    }
}

#[implement(IDWriteTextRenderer)]
struct Collector {
    runs: Mutex<Runs>,
}

impl IDWritePixelSnapping_Impl for Collector_Impl {
    fn IsPixelSnappingDisabled(&self, _: *const c_void) -> windows_core::Result<BOOL> {
        Ok(true.into())
    }
    fn GetCurrentTransform(&self, _: *const c_void, transform: *mut DWRITE_MATRIX) -> windows_core::Result<()> {
        unsafe { *transform = DWRITE_MATRIX { m11: 1.0, m12: 0.0, m21: 0.0, m22: 1.0, dx: 0.0, dy: 0.0 } };
        Ok(())
    }
    fn GetPixelsPerDip(&self, _: *const c_void) -> windows_core::Result<f32> {
        Ok(1.0)
    }
}

impl IDWriteTextRenderer_Impl for Collector_Impl {
    fn DrawGlyphRun(
        &self,
        _: *const c_void,
        x: f32,
        y: f32,
        _: DWRITE_MEASURING_MODE,
        run: *const DWRITE_GLYPH_RUN,
        desc: *const DWRITE_GLYPH_RUN_DESCRIPTION,
        _: Ref<IUnknown>,
    ) -> windows_core::Result<()> {
        let Some(run) = (unsafe { run.as_ref() }) else { return Ok(()) };
        let empty = DWRITE_GLYPH_RUN_DESCRIPTION::default();
        let desc = unsafe { desc.as_ref() }.unwrap_or(&empty);
        let Some(face) = (*run.fontFace).clone() else { return Ok(()) };
        let input = unsafe { GlyphInput::borrow(run, desc)? };
        let mut runs = self.runs.lock().unwrap_or_else(PoisonError::into_inner);
        let glyphs = runs.append(input);
        runs.rows.push(Run { face, x, y, rtl: run.bidiLevel & 1 == 1, text_pos: desc.textPosition, glyphs });
        Ok(())
    }
    fn DrawUnderline(&self, _: *const c_void, _: f32, _: f32, _: *const DWRITE_UNDERLINE, _: Ref<IUnknown>) -> windows_core::Result<()> {
        Ok(())
    }
    fn DrawStrikethrough(&self, _: *const c_void, _: f32, _: f32, _: *const DWRITE_STRIKETHROUGH, _: Ref<IUnknown>) -> windows_core::Result<()> {
        Ok(())
    }
    fn DrawInlineObject(&self, _: *const c_void, _: f32, _: f32, _: Ref<IDWriteInlineObject>, _: BOOL, _: BOOL, _: Ref<IUnknown>) -> windows_core::Result<()> {
        Ok(())
    }
}

struct Fallback {
    mapping: IDWriteFontFallback,
    family: Vec<u16>,
    symbol: Option<IDWriteFont>,
}

fn system_font_collection(factory: &IDWriteFactory2) -> Result<IDWriteFontCollection, PlatformError> {
    let mut collection = None;
    unsafe { factory.GetSystemFontCollection(&mut collection, false) }.map_err(err)?;
    collection.ok_or_else(|| PlatformError::new(-1, "no system font collection"))
}

fn family_index(collection: &IDWriteFontCollection, name: PCWSTR) -> Option<u32> {
    let (mut index, mut exists) = (0, BOOL(0));
    unsafe { collection.FindFamilyName(name, &mut index, &mut exists) }.ok()?;
    exists.as_bool().then_some(index)
}

fn default_mono_family(collection: &IDWriteFontCollection) -> (PCWSTR, Option<u32>) {
    let preferred = w!("Cascadia Mono");
    if let Some(index) = family_index(collection, preferred) { return (preferred, Some(index)); }
    let fallback = w!("Consolas");
    (fallback, family_index(collection, fallback))
}

pub fn font_faces(name: &str) -> Option<Vec<aster_platform::FontFace>> {
    unsafe {
        let factory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).ok()?;
        let collection = system_font_collection(&factory).ok()?;
        let wide: Vec<_> = name.encode_utf16().chain([0]).collect();
        let index = (!name.contains('\0')).then(|| family_index(&collection, PCWSTR(wide.as_ptr()))).flatten()
            .or_else(|| default_mono_family(&collection).1)?;
        let family = collection.GetFontFamily(index).ok()?;
        Some((0..family.GetFontCount()).filter_map(|i| {
            let face = family.GetFont(i).ok()?;
            Some(aster_platform::FontFace { weight: face.GetWeight().0 as u16, style: face.GetStyle().0 as u8, stretch: face.GetStretch().0 as u8 })
        }).collect())
    }
}

pub fn font_families(monospace: bool) -> Result<Vec<String>, PlatformError> {
    let factory = unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED) }.map_err(err)?;
    let collection = system_font_collection(&factory)?;
    let mut locale = [0u16; 85];
    let locale = if unsafe { GetUserDefaultLocaleName(&mut locale) } > 0 { PCWSTR(locale.as_ptr()) } else { w!("en-us") };
    Ok(collection_families(&collection, monospace, locale))
}

fn collection_families(collection: &IDWriteFontCollection, monospace: bool, locale: PCWSTR) -> Vec<String> {
    let mut names = Vec::new();
    for i in 0..unsafe { collection.GetFontFamilyCount() } {
        let Ok(family) = (unsafe { collection.GetFontFamily(i) }) else { continue };
        if monospace {
            let normal = unsafe { family.GetFirstMatchingFont(DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL) };
            if !normal.and_then(|f| f.cast::<IDWriteFont1>()).is_ok_and(|f| unsafe { f.IsMonospacedFont() }.as_bool()) {
                continue;
            }
        }
        if let Some(name) = DWriteText::family_name(&family, locale).filter(|s| !s.is_empty()) {
            names.push(name);
        }
    }
    names.sort_by_cached_key(|s| s.to_lowercase());
    names.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    names
}

struct Face {
    raw: IDWriteFontFace,
    color: bool,
}

type RangeFaces = Option<(Vec<u16>, [Option<IDWriteFont>; 4])>;

pub struct DWriteText {
    factory: IDWriteFactory2,
    collection: IDWriteFontCollection,
    default_ui: PCWSTR,
    ui_family: Vec<u16>,
    icon_family: PCWSTR,
    default_mono: PCWSTR,
    mono_family: Vec<u16>,
    mono_weights: [u16; 2],
    plan: FontPlan,
    styles: [Option<Vec<u16>>; 3],
    range_faces: Vec<RangeFaces>,
    mono_symbol: Option<IDWriteFont>,
    fallback: Option<Fallback>,
    typography: [IDWriteTypography; 2],
    axes: Vec<DWRITE_FONT_AXIS_VALUE>,
    formats: FxHashMap<FontStyle, IDWriteTextFormat>,
    primary: FxHashMap<(FontFamily, bool, bool), Option<DWRITE_FONT_METRICS>>,
    faces: Vec<Face>,
    collector: ComObject<Collector>,
    renderer: IDWriteTextRenderer,
    wide: Vec<u16>,
    byte_of: Vec<u32>,
}

impl DWriteText {
    fn typography(factory: &IDWriteFactory2, plan: &FontPlan) -> windows_core::Result<[IDWriteTypography; 2]> {
        let make = |ligatures| -> windows_core::Result<IDWriteTypography> {
            unsafe {
                let typography = factory.CreateTypography()?;
                for (tag, parameter) in plan.features_for(ligatures) {
                    let name = DWRITE_FONT_FEATURE_TAG(u32::from_le_bytes(tag));
                    typography.AddFontFeature(DWRITE_FONT_FEATURE { nameTag: name, parameter })?;
                }
                Ok(typography)
            }
        };
        Ok([make(false)?, make(true)?])
    }

    pub fn new() -> Result<Self, PlatformError> {
        unsafe {
            let factory: IDWriteFactory2 = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).map_err(err)?;
            let collection = system_font_collection(&factory)?;
            let has = |name| family_index(&collection, name).is_some();
            let default_ui = if has(w!("Segoe UI Variable Text")) { w!("Segoe UI Variable Text") } else { w!("Segoe UI") };
            let icon_family = if has(w!("Segoe Fluent Icons")) { w!("Segoe Fluent Icons") } else { w!("Segoe MDL2 Assets") };
            let mono_family = default_mono_family(&collection).0;
            let typography = Self::typography(&factory, &FontPlan::default()).map_err(err)?;
            let collector = ComObject::new(Collector { runs: Mutex::default() });
            let renderer: IDWriteTextRenderer = collector.to_interface();
            Ok(Self {
                factory,
                collection,
                default_ui,
                ui_family: default_ui.as_wide().iter().copied().chain([0]).collect(),
                icon_family,
                default_mono: mono_family,
                mono_family: mono_family.as_wide().iter().copied().chain([0]).collect(),
                mono_weights: [400, 700],
                plan: FontPlan::default(),
                styles: Default::default(),
                range_faces: Vec::new(),
                mono_symbol: None,
                fallback: None,
                typography,
                axes: Vec::new(),
                formats: FxHashMap::default(),
                primary: FxHashMap::default(),
                faces: Vec::new(),
                collector,
                renderer,
                wide: Vec::new(),
                byte_of: Vec::new(),
            })
        }
    }

    fn family(&self, f: FontFamily) -> PCWSTR {
        match f {
            FontFamily::Ui => PCWSTR(self.ui_family.as_ptr()),
            FontFamily::Icons => self.icon_family,
            FontFamily::Mono => PCWSTR(self.mono_family.as_ptr()),
        }
    }

    fn styled_family(&self, family: FontFamily, bold: bool, italic: bool) -> PCWSTR {
        if family == FontFamily::Mono {
            if let Some(name) = FontPlan::style_index(bold, italic).and_then(|i| self.styles[i].as_ref()) {
                return PCWSTR(name.as_ptr());
            }
        }
        self.family(family)
    }

    fn stretch(&self, family: FontFamily) -> DWRITE_FONT_STRETCH {
        if family == FontFamily::Mono { DWRITE_FONT_STRETCH(i32::from(self.plan.stretch)) } else { DWRITE_FONT_STRETCH_NORMAL }
    }

    fn configured_family(&self, name: &str) -> Option<(Vec<u16>, u32)> {
        if name.is_empty() || name.contains('\0') { return None; }
        let wide: Vec<_> = name.encode_utf16().chain([0]).collect();
        let index = family_index(&self.collection, PCWSTR(wide.as_ptr()))?;
        Some((wide, index))
    }

    fn range_face(&self, name: &str) -> RangeFaces {
        let (wide, index) = self.configured_family(name)?;
        unsafe {
            let family = self.collection.GetFontFamily(index).ok()?;
            let faces = std::array::from_fn(|i| family.GetFirstMatchingFont(self.weight(FontFamily::Mono, i & 1 != 0), self.stretch(FontFamily::Mono), Self::slant(i & 2 != 0)).ok());
            Some((wide, faces))
        }
    }

    fn apply_ranges(&self, layout: &IDWriteTextLayout, text: &str, style: FontStyle) -> windows_core::Result<()> {
        if self.range_faces.is_empty() { return Ok(()); }
        let index = usize::from(style.bold) + 2 * usize::from(style.italic);
        let mut start = 0;
        for c in text.chars() {
            let range = DWRITE_TEXT_RANGE { startPosition: start, length: c.len_utf16() as u32 };
            start += range.length;
            for i in self.plan.ranges_for(c) {
                if let Some((name, faces)) = &self.range_faces[i] {
                    if faces[index].as_ref().is_some_and(|f| unsafe { f.HasCharacter(c as u32) }.is_ok_and(|v| v.as_bool())) {
                        unsafe { layout.SetFontFamilyName(PCWSTR(name.as_ptr()), range)?; }
                        break;
                    }
                }
            }
        }
        Ok(())
    }

    fn symbol_font(&self, index: u32) -> Option<IDWriteFont> {
        unsafe {
            let font = self.collection.GetFontFamily(index).ok()?.GetFirstMatchingFont(DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL).ok()?;
            font.IsSymbolFont().as_bool().then_some(font)
        }
    }

    fn fallback(&self, name: &str) -> Option<Fallback> {
        let (wide, index) = self.configured_family(name)?;
        unsafe {
            let builder = self.factory.CreateFontFallbackBuilder().ok()?;
            let range = DWRITE_UNICODE_RANGE { first: 0, last: 0x10ffff };
            builder.AddMapping(&[range], &[wide.as_ptr()], &self.collection, PCWSTR::null(), PCWSTR::null(), 1.0).ok()?;
            builder.AddMappings(&self.factory.GetSystemFontFallback().ok()?).ok()?;
            let mapping = builder.CreateFontFallback().ok()?;
            Some(Fallback { mapping, symbol: self.symbol_font(index), family: wide })
        }
    }

    fn apply_symbol_fallback(&self, layout: &IDWriteTextLayout, text: &str) -> windows_core::Result<()> {
        let (Some(primary), Some(fallback)) = (&self.mono_symbol, &self.fallback) else { return Ok(()) };
        let mut start = 0;
        for c in text.chars() {
            let range = DWRITE_TEXT_RANGE { startPosition: start, length: c.len_utf16() as u32 };
            start += range.length;
            unsafe {
                if !primary.HasCharacter(c as u32)?.as_bool() {
                    let family = match &fallback.symbol {
                        Some(symbol) if !symbol.HasCharacter(c as u32)?.as_bool() => self.default_mono,
                        _ => PCWSTR(fallback.family.as_ptr()),
                    };
                    layout.SetFontFamilyName(family, range)?;
                }
            }
        }
        Ok(())
    }

    fn family_name(family: &IDWriteFontFamily, locale: PCWSTR) -> Option<String> {
        unsafe {
            let names = family.GetFamilyNames().ok()?;
            let (mut i, mut exists) = (0u32, BOOL(0));
            if names.FindLocaleName(locale, &mut i, &mut exists).is_err() || !exists.as_bool() {
                let _ = names.FindLocaleName(w!("en-us"), &mut i, &mut exists);
            }
            let i = if exists.as_bool() { i } else { 0 };
            let len = names.GetStringLength(i).ok()? as usize;
            let mut buf = vec![0u16; len + 1];
            names.GetString(i, &mut buf).ok()?;
            Some(String::from_utf16_lossy(&buf[..len]))
        }
    }

    fn weight(&self, family: FontFamily, bold: bool) -> DWRITE_FONT_WEIGHT {
        match (bold, family) {
            (_, FontFamily::Mono) => DWRITE_FONT_WEIGHT(i32::from(self.mono_weights[usize::from(bold)])),
            (false, _) => DWRITE_FONT_WEIGHT_NORMAL,
            (true, _) => DWRITE_FONT_WEIGHT_SEMI_BOLD,
        }
    }

    fn slant(italic: bool) -> DWRITE_FONT_STYLE {
        if italic {
            DWRITE_FONT_STYLE_ITALIC
        } else {
            DWRITE_FONT_STYLE_NORMAL
        }
    }

    fn format(&mut self, style: FontStyle) -> Option<IDWriteTextFormat> {
        if let Some(f) = self.formats.get(&style) {
            return Some(f.clone());
        }
        let f = unsafe {
            let f = self
                .factory
                .CreateTextFormat(self.styled_family(style.family, style.bold, style.italic), &self.collection, self.weight(style.family, style.bold), Self::slant(style.italic), self.stretch(style.family), style.px().max(1.0), w!("en-us"))
                .ok()?;
            let _ = f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
            if let Some(fallback) = self.fallback.as_ref().filter(|_| style.family == FontFamily::Mono) {
                f.cast::<IDWriteTextFormat1>().ok()?.SetFontFallback(&fallback.mapping).ok()?;
            }
            f
        };
        self.formats.insert(style, f.clone());
        Some(f)
    }

    fn face_index(&mut self, face: &IDWriteFontFace) -> u16 {
        match self.faces.iter().position(|f| f.raw.as_raw() == face.as_raw()) {
            Some(i) => i as u16,
            None => {
                let color = face.cast::<IDWriteFontFace2>().is_ok_and(|face| unsafe { face.IsColorFont() }.as_bool());
                self.faces.push(Face { raw: face.clone(), color });
                (self.faces.len() - 1) as u16
            }
        }
    }

    fn ink_index(&mut self, font: u16) -> u16 {
        let raw = self.faces[font as usize].raw.clone();
        match self.faces.iter().position(|f| !f.color && f.raw.as_raw() == raw.as_raw()) {
            Some(i) => i as u16,
            None => {
                self.faces.push(Face { raw, color: false });
                (self.faces.len() - 1) as u16
            }
        }
    }

    unsafe fn rasterize_mask(&self, run: &DWRITE_GLYPH_RUN, x: f32, out: &mut GlyphBitmap) -> Option<()> {
        let mask = GlyphMask::new(&self.factory, run, x, 0.0)?;
        (out.width, out.height) = mask.read(&mut out.data)?;
        out.left = mask.bounds.left;
        out.top = -mask.bounds.top;
        out.color = false;
        Some(())
    }

    unsafe fn rasterize_color(&self, run: &DWRITE_GLYPH_RUN, x: f32, out: &mut GlyphBitmap) -> Option<()> {
        let layers = self.factory.TranslateColorGlyphRun(x, 0.0, run, None, DWRITE_MEASURING_MODE_NATURAL, None, 0).ok()?;
        let mut masks = Vec::new();
        while layers.MoveNext().ok()?.as_bool() {
            let layer = layers.GetCurrentRun().ok()?.as_ref()?;
            if u32::from(layer.paletteIndex) == DWRITE_NO_PALETTE_INDEX { return None; }
            let mask = GlyphMask::new(&self.factory, &layer.glyphRun, layer.baselineOriginX, layer.baselineOriginY)?;
            if mask.bounds.left < mask.bounds.right && mask.bounds.top < mask.bounds.bottom {
                let color = &layer.runColor;
                masks.push((mask, [color.r, color.g, color.b, color.a].map(|c| (c * 255.0).round() as u8)));
            }
        }
        let area = masks.iter().map(|(mask, _)| mask.bounds).reduce(|a, b| RECT {
            left: a.left.min(b.left), top: a.top.min(b.top), right: a.right.max(b.right), bottom: a.bottom.max(b.bottom),
        })?;
        let (width, height) = glyph_extent(area)?;
        out.data.clear();
        resize_pixels(&mut out.data, width as usize * height as usize * 4)?;
        let pixels = out.data.as_chunks_mut::<4>().0;
        let mut coverage = Vec::new();
        for (mask, color) in &masks {
            let columns = mask.read(&mut coverage)?.0 as usize;
            let (left, top) = ((mask.bounds.left - area.left) as usize, (mask.bounds.top - area.top) as usize);
            for (row, line) in coverage.chunks_exact(columns).zip(pixels.chunks_exact_mut(width as usize).skip(top)) {
                for (&value, pixel) in row.iter().zip(&mut line[left..]) {
                    if value > 0 { blend(pixel, *color, value); }
                }
            }
        }
        (out.left, out.top, out.width, out.height, out.color) = (area.left, -area.top, width, height, true);
        Some(())
    }

    fn design_metrics(&mut self, family: FontFamily, bold: bool, italic: bool) -> Option<DWRITE_FONT_METRICS> {
        if let Some(m) = self.primary.get(&(family, bold, italic)) {
            return *m;
        }
        let m = unsafe {
            (|| {
                let i = family_index(&self.collection, self.styled_family(family, bold, italic))?;
                let font = self.collection.GetFontFamily(i).ok()?.GetFirstMatchingFont(self.weight(family, bold), self.stretch(family), Self::slant(italic)).ok()?;
                let mut m = DWRITE_FONT_METRICS::default();
                font.GetMetrics(&mut m);
                Some(m)
            })()
        };
        self.primary.insert((family, bold, italic), m);
        m
    }
}

impl TextBackend for DWriteText {
    fn set_terminal_plan(&mut self, plan: &FontPlan) {
        if self.plan.features != plan.features {
            if let Ok(typography) = Self::typography(&self.factory, plan) { self.typography = typography; }
        }
        self.axes = plan.variations.iter().map(|&(tag, value)| DWRITE_FONT_AXIS_VALUE {
            axisTag: DWRITE_FONT_AXIS_TAG(u32::from_le_bytes(tag)), value,
        }).collect();
        self.styles = std::array::from_fn(|i| self.configured_family(&plan.styles[i]).map(|(name, _)| name));
        self.plan = plan.clone();
    }

    fn set_mono_font(&mut self, name: &str, weights: [u16; 2]) -> bool {
        self.mono_weights = weights;
        self.range_faces = self.plan.ranges.iter().map(|(_, _, name)| self.range_face(name)).collect();
        self.set_mono_family(name)
    }

    fn set_ui_family(&mut self, name: &str) -> bool {
        let family = self.configured_family(name);
        let found = family.is_some();
        self.ui_family = family.map(|(wide, _)| wide).unwrap_or_else(|| unsafe { self.default_ui.as_wide() }.iter().copied().chain([0]).collect());
        self.formats.retain(|style, _| style.family != FontFamily::Ui);
        self.primary.retain(|(family, _, _), _| *family != FontFamily::Ui);
        found || name.is_empty()
    }

    fn set_mono_family(&mut self, name: &str) -> bool {
        let family = self.configured_family(name);
        let found = family.is_some();
        let (wide, index) = match family {
            Some((wide, index)) => (wide, Some(index)),
            None => (unsafe { self.default_mono.as_wide() }.iter().copied().chain([0]).collect(), family_index(&self.collection, self.default_mono)),
        };
        self.mono_family = wide;
        self.mono_symbol = index.and_then(|index| self.symbol_font(index));
        self.formats.retain(|style, _| style.family != FontFamily::Mono);
        self.primary.retain(|(family, _, _), _| *family != FontFamily::Mono);
        found || name.is_empty()
    }

    fn families(&mut self) -> Vec<String> {
        collection_families(&self.collection, false, w!("en-us"))
    }

    fn set_fallback_family(&mut self, name: &str) -> bool {
        self.fallback = self.fallback(name);
        self.formats.retain(|style, _| style.family != FontFamily::Mono);
        name.is_empty() || self.fallback.is_some()
    }

    fn shape(&mut self, text: &str, style: FontStyle, out: &mut ShapedText) {
        out.glyphs.clear();
        out.width = 0.0;
        if text.is_empty() {
            return;
        }
        let Some(format) = self.format(style) else { return };
        let mut large = (text.len() >= 65536).then(|| (Vec::with_capacity(text.len()), Vec::with_capacity(text.len() + 1)));
        let (wide, byte_of) = match &mut large {
            Some((wide, byte_of)) => (wide, byte_of),
            None => (&mut self.wide, &mut self.byte_of),
        };
        wide.clear();
        byte_of.clear();
        for (b, c) in text.char_indices() {
            let mut buf = [0u16; 2];
            for &u in c.encode_utf16(&mut buf).iter() {
                wide.push(u);
                byte_of.push(b as u32);
            }
        }
        byte_of.push(text.len() as u32);
        let wide = large.as_ref().map_or(&self.wide, |pair| &pair.0);
        let mut runs = unsafe {
            let Ok(layout) = self.factory.CreateTextLayout(wide, &format, 1.0e6, 1.0e6) else { return };
            if style.family == FontFamily::Mono {
                let range = DWRITE_TEXT_RANGE { startPosition: 0, length: wide.len() as u32 };
                if !self.axes.is_empty() {
                    if let Ok(variable) = layout.cast::<IDWriteTextLayout4>() {
                        let _ = variable.SetFontAxisValues(&self.axes, range);
                    }
                }
                let custom = FontPlan::style_index(style.bold, style.italic).and_then(|i| self.styles[i].as_ref()).is_some();
                if layout.SetTypography(&self.typography[style.ligatures as usize], range).is_err() || (!custom && self.apply_symbol_fallback(&layout, text).is_err()) || self.apply_ranges(&layout, text, style).is_err() {
                    return;
                }
            }
            self.collector.runs.lock().unwrap_or_else(PoisonError::into_inner).clear();
            if layout.Draw(None, &self.renderer, 0.0, 0.0).is_err() {
                self.collector.runs.lock().unwrap_or_else(PoisonError::into_inner).clear();
                return;
            }
            let mut m = DWRITE_TEXT_METRICS::default();
            if layout.GetMetrics(&mut m).is_ok() {
                out.width = m.widthIncludingTrailingWhitespace;
            }
            std::mem::take(&mut *self.collector.runs.lock().unwrap_or_else(PoisonError::into_inner))
        };
        let base_y = runs.rows.first().map_or(0.0, |r| r.y);
        for r in &runs.rows {
            let font = self.face_index(&r.face);
            let ink = self.faces[font as usize].color.then(|| self.ink_index(font));
            let byte_of = large.as_ref().map_or(&self.byte_of, |pair| &pair.1);
            let glyphs = &runs.glyphs[r.glyphs.clone()];
            let mut cluster = 0u32;
            let mut cluster_x = r.x;
            let mut pen = 0.0;
            for (i, glyph) in glyphs.iter().enumerate() {
                let first = glyph.first;
                if first != u32::MAX {
                    cluster = first;
                }
                if i == 0 || first != u32::MAX {
                    cluster_x = if r.rtl {
                        let len = 1 + glyphs[i + 1..].iter().take_while(|g| g.first == u32::MAX).count();
                        r.x - pen - glyphs[i..i + len].iter().map(|g| g.advance).sum::<f32>()
                    } else {
                        r.x + pen
                    };
                }
                let adv = glyph.advance;
                let (ox, oy) = glyph.offset;
                let x = if r.rtl { r.x - pen - adv - ox } else { r.x + pen + ox };
                let utf16 = (r.text_pos + cluster) as usize;
                let byte = byte_of.get(utf16).copied().unwrap_or(text.len() as u32);
                let font = ink.filter(|_| !colored_cluster(text.get(byte as usize..).unwrap_or_default())).unwrap_or(font);
                out.glyphs.push(ShapedGlyph { font, id: glyph.id, x, y: r.y - base_y - oy, cluster: byte, cluster_x });
                pen += adv;
            }
        }
        runs.clear();
        *self.collector.runs.lock().unwrap_or_else(PoisonError::into_inner) = runs;
    }

    fn rasterize(&mut self, key: GlyphKey, out: &mut GlyphBitmap) -> bool {
        let Some(face) = self.faces.get(key.font as usize) else { return false };
        let id = key.id;
        let advance = 0.0f32;
        let offset = DWRITE_GLYPH_OFFSET::default();
        let run = DWRITE_GLYPH_RUN {
            fontFace: ManuallyDrop::new(Some(face.raw.clone())),
            fontEmSize: key.size_q as f32 / 4.0,
            glyphCount: 1,
            glyphIndices: &id,
            glyphAdvances: &advance,
            glyphOffsets: &offset,
            isSideways: false.into(),
            bidiLevel: 0,
        };
        let x = key.subpx as f32 / 4.0;
        let result = unsafe {
            face.color.then(|| self.rasterize_color(&run, x, out)).flatten().or_else(|| self.rasterize_mask(&run, x, out))
        };
        drop(ManuallyDrop::into_inner(run.fontFace));
        result.is_some()
    }

    fn metrics(&mut self, style: FontStyle) -> FontMetrics {
        let px = style.px();
        match self.design_metrics(style.family, style.bold, style.italic) {
            Some(m) if m.designUnitsPerEm > 0 => {
                let k = px / m.designUnitsPerEm as f32;
                FontMetrics { ascent: m.ascent as f32 * k, descent: m.descent as f32 * k }
            }
            _ => FontMetrics { ascent: px * 0.8, descent: px * 0.2 },
        }
    }
}

#[cfg(test)]
#[path = "../test/dwrite.rs"]
mod tests;
