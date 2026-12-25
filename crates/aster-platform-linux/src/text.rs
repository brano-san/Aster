
#[path = "font_worker.rs"]
mod worker;
#[path = "fallback.rs"]
mod fallback;

use crate::fonts::{self, FontFile, Pair};
use aster_gfx::font_plan::FontPlan;
use aster_gfx::hash::FxHashMap;
use aster_gfx::text::{FontFamily, FontMetrics, FontStyle, GlyphBitmap, GlyphKey, ShapedGlyph, ShapedText, TextBackend};
use harfrust::{Buffer, Direction, Feature, Script, ShapeOptions, ShapePlan, ShapePlanKey, ShaperFont, Tag};
use std::sync::{mpsc, Arc};
use swash::scale::image::{Content, Image};
use swash::scale::{Render, ScaleContext, Source, StrikeWith};
use swash::zeno::{Angle, Format, Transform, Vector};
use unicode_bidi::{bidi_class, BidiClass, BidiInfo, Level};

const WGHT: [u8; 4] = *b"wght";
const SEMIBOLD: f32 = 600.0;
const EMBOLDEN_PER_PX: f32 = 1.0 / 32.0;
const NONE: u16 = u16::MAX;
const COLOR_TABLES: [&[u8; 4]; 4] = [b"COLR", b"CBDT", b"sbix", b"SVG "];
const COLOR_SOURCES: [Source; 3] = [Source::ColorOutline(0), Source::ColorBitmap(StrikeWith::BestFit), Source::Outline];

fn premultiplied(p: &[u8; 4]) -> [u8; 4] {
    let a = u32::from(p[3]);
    let m = |c: u8| ((u32::from(c) * a + 127) / 255) as u8;
    [m(p[0]), m(p[1]), m(p[2]), p[3]]
}

struct Face {
    data: &'static [u8],
    index: u32,
    bold: bool,
    weight: Option<u16>,
    oblique: bool,
    sw: swash::FontRef<'static>,
    charmap: swash::Charmap<'static>,
    hr: harfrust::Font,
    upem: f32,
    ascent: f32,
    descent: f32,
    vars: Vec<(u32, f32)>,
    embolden: bool,
    color: bool,
    ascii: u128,
    plans: Vec<ShapePlan>,
}

impl Face {
    fn open(data: &'static [u8], index: u32, bold: bool, oblique: bool, weight: Option<u16>, axes: &[([u8; 4], f32)]) -> Option<Self> {
        let (face_index, instance) = (index & 0xFFFF, index >> 16);
        let sw = swash::FontRef::from_index(data, face_index as usize)?;
        let base = harfrust::Font::new(data, face_index)?;
        let mut vars: Vec<(u32, f32)> = match instance.checked_sub(1).and_then(|i| base.named_instances().get(i)) {
            Some(named) => named.variations().map(|v| (u32::from_be_bytes(v.tag.to_be_bytes()), v.value)).collect(),
            None => Vec::new(),
        };
        let wght = u32::from_be_bytes(WGHT);
        let mut embolden = false;
        let desired = weight.map(f32::from).or(bold.then_some(SEMIBOLD));
        if let Some(weight) = desired {
            if base.axes().get_by_tag(Tag::new(&WGHT)).is_some() {
                vars.retain(|v| v.0 != wght);
                vars.push((wght, weight));
            } else if bold {
                embolden = true;
            }
        }
        let mut varied = false;
        for &(name, value) in axes {
            if base.axes().get_by_tag(Tag::new(&name)).is_none() { continue; }
            let tag = u32::from_be_bytes(name);
            vars.retain(|v| v.0 != tag);
            vars.push((tag, value));
            varied = true;
        }
        if !axes.is_empty() && !varied { return None; }
        let hr = if vars.is_empty() { base } else { base.instance_builder().variations(vars.iter().map(|&(t, v)| (Tag::new(&t.to_be_bytes()), v))).build() };
        let m = sw.metrics(&[]);
        let charmap = sw.charmap();
        let ascii = (0x20u32..0x7F).filter(|&c| charmap.map(c) != 0).fold(0u128, |a, c| a | 1 << c);
        let color = COLOR_TABLES.iter().any(|t| swash::TableProvider::table_by_tag(&sw, swash::tag_from_bytes(t)).is_some());
        Some(Self { data, index, bold, weight, oblique, sw, charmap, hr, upem: m.units_per_em.max(1) as f32, ascent: m.ascent, descent: m.descent, vars, embolden, color, ascii, plans: Vec::new() })
    }

    fn covers(&self, c: char) -> bool {
        let u = c as u32;
        if u < 128 {
            self.ascii & 1 << u != 0
        } else {
            self.charmap.map(u) != 0
        }
    }

    fn plan(&mut self, direction: Direction, script: Option<Script>, features: &[Feature]) -> usize {
        let key = ShapePlanKey::new(&self.hr, script, direction).features(features);
        if let Some(i) = self.plans.iter().position(|p| key.matches(p)) {
            return i;
        }
        self.plans.push(ShapePlan::new(&self.hr, direction, script, None, features));
        self.plans.len() - 1
    }
}

fn trim_shape<T>(scratch: &mut Vec<T>) {
    if scratch.capacity() > 65536 { *scratch = Vec::new(); }
}

struct Run {
    start: usize,
    end: usize,
    face: u16,
    level: Level,
    script: Option<Script>,
    x: f32,
    width: f32,
    first: usize,
}

#[derive(Clone, Copy)]
struct Placed {
    id: u16,
    cluster: u32,
    advance: f32,
    dx: f32,
    dy: f32,
}

type FaceKey = (usize, u32, bool, bool, Option<u16>);
type PendingPair = mpsc::Receiver<Option<fonts::MappedPair>>;

fn take_mapped_pair(pending: &mut Option<PendingPair>) -> Option<Option<fonts::MappedPair>> {
    let result = match pending.as_ref()?.try_recv() {
        Err(mpsc::TryRecvError::Empty) => return None,
        Err(mpsc::TryRecvError::Disconnected) => None,
        Ok(mapped) => mapped,
    };
    *pending = None;
    Some(result)
}

pub struct LinuxText {
    features: [Vec<Feature>; 2],
    varied: FxHashMap<u16, u16>,
    spare_faces: Vec<u16>,
    faces: Vec<Face>,
    loaded: FxHashMap<FaceKey, u16>,
    default_ui: [u16; 2],
    default_mono: [u16; 2],
    ui: [u16; 2],
    mono: [u16; 2],
    preferred: Option<[u16; 2]>,
    pending_fallback: Option<PendingPair>,
    pending_mono: Option<PendingPair>,
    mono_weights: [u16; 2],
    plan: FontPlan,
    styles: [Option<u16>; 3],
    range_faces: Vec<[Option<u16>; 4]>,
    pending_configured: Option<mpsc::Receiver<fonts::ConfiguredFaces>>,
    font_waker: Option<Arc<dyn Fn() + Send + Sync>>,
    icons: u16,
    fallback: Vec<FontFile>,
    fallback_faces: FxHashMap<(usize, bool), u16>,
    adopted: bool,
    worker: worker::Worker,
    ui_selected: bool,
    ui_pending: bool,
    fallback_loaded: usize,
    fallback_pending: bool,
    chars: fallback::Cache,
    scale: ScaleContext,
    image: Image,
    buffer: Option<Buffer>,
    runs: Vec<Run>,
    placed: Vec<Placed>,
}

impl Default for LinuxText {
    fn default() -> Self {
        Self::new()
    }
}

impl LinuxText {
    fn features(plan: &FontPlan) -> [Vec<Feature>; 2] {
        [false, true].map(|enabled| plan.features_for(enabled).map(|(tag, value)| Feature::new(Tag::new(&tag), value, ..)).collect())
    }

    pub fn new() -> Self {
        let mut t = Self {
            features: Self::features(&FontPlan::default()),
            varied: FxHashMap::default(),
            spare_faces: Vec::new(),
            faces: Vec::new(),
            loaded: FxHashMap::default(),
            default_ui: [0, 0],
            default_mono: [0, 0],
            ui: [0, 0],
            mono: [0, 0],
            preferred: None,
            pending_fallback: None,
            pending_mono: None,
            mono_weights: [400, 700],
            plan: FontPlan::default(),
            styles: Default::default(),
            range_faces: Vec::new(),
            pending_configured: None,
            font_waker: None,
            icons: 0,
            fallback: Vec::new(),
            fallback_faces: FxHashMap::default(),
            adopted: false,
            worker: worker::Worker::start(),
            ui_selected: false,
            ui_pending: false,
            fallback_loaded: 0,
            fallback_pending: false,
            chars: fallback::Cache::default(),
            scale: ScaleContext::new(),
            image: Image::new(),
            buffer: Some(Buffer::new()),
            runs: Vec::new(),
            placed: Vec::new(),
        };
        let sans = [t.load(fonts::SANS, 0, false), t.load(fonts::SANS, 0, true)];
        let icons = t.load(fonts::ICONS, 0, false);
        let (Some(regular), Some(bold), Some(icons)) = (sans[0], sans[1], icons) else { unreachable!("bundled fonts parse") };
        t.icons = icons;
        t.default_ui = [regular, bold];
        t.mono = [regular, bold];
        t.default_mono = t.mono;
        t.ui = t.default_ui;
        t
    }

    fn oblique(&mut self, face: u16) -> u16 {
        let f = &self.faces[face as usize];
        if f.oblique {
            return face;
        }
        let (data, index, bold, weight) = (f.data, f.index, f.bold, f.weight);
        self.load_styled(data, index, bold, true, weight).unwrap_or(face)
    }

    pub fn fonts_ready(&self) -> bool {
        self.adopted && !self.ui_pending && self.pending_mono.is_none() && self.pending_configured.is_none()
            && self.pending_fallback.is_none() && !self.fallback_pending
    }

    fn load(&mut self, data: &'static [u8], index: u32, bold: bool) -> Option<u16> {
        self.load_styled(data, index, bold, false, None)
    }

    fn load_styled(&mut self, data: &'static [u8], index: u32, bold: bool, oblique: bool, weight: Option<u16>) -> Option<u16> {
        let key = (data.as_ptr() as usize, index, bold, oblique, weight);
        if let Some(&f) = self.loaded.get(&key) {
            return (f != NONE).then_some(f);
        }
        let face = Face::open(data, index, bold, oblique, weight, &[]).filter(|_| self.faces.len() < NONE as usize);
        let id = match face {
            Some(face) => {
                self.faces.push(face);
                (self.faces.len() - 1) as u16
            }
            None => NONE,
        };
        self.loaded.insert(key, id);
        (id != NONE).then_some(id)
    }

    fn install(&mut self, face: Face) -> Option<u16> {
        let key = (face.data.as_ptr() as usize, face.index, face.bold, face.oblique, face.weight);
        if let Some(&id) = self.loaded.get(&key) { return (id != NONE).then_some(id); }
        if self.faces.len() >= NONE as usize { return None; }
        let id = self.faces.len() as u16;
        self.faces.push(face);
        self.loaded.insert(key, id);
        Some(id)
    }

    fn install_pair(&mut self, pair: [Face; 2]) -> Option<[u16; 2]> {
        let [regular, bold] = pair;
        Some([self.install(regular)?, self.install(bold)?])
    }

    fn apply_ready(&mut self, ready: worker::Ready) -> bool {
        match ready {
            worker::Ready::Defaults { ui, mono, fallback } => {
                if self.adopted { return false; }
                if let Some(pair) = ui.and_then(|p| self.install_pair(*p)) {
                    self.default_ui = pair;
                    if !self.ui_selected && !self.ui_pending { self.ui = pair; }
                }
                if let Some(pair) = mono.and_then(|p| self.install_pair(*p)) {
                    if self.mono == self.default_mono { self.mono = pair; }
                    self.default_mono = pair;
                }
                self.fallback_faces.clear();
                self.fallback_loaded = 0;
                self.fallback = fallback;
                self.chars.clear();
                self.adopted = true;
            }
            worker::Ready::Ui(id, faces) => {
                if !self.worker.current(id) { return false; }
                self.ui_pending = false;
                let selected = faces.and_then(|p| self.install_pair(*p));
                self.ui_selected = selected.is_some();
                self.ui = selected.unwrap_or(self.default_ui);
            }
            worker::Ready::Fallback(start, c, batch, found) => {
                self.fallback_pending = false;
                for (offset, face) in batch.into_iter().enumerate() {
                    let id = face.and_then(|face| self.install(face)).unwrap_or(NONE);
                    self.fallback_faces.insert((start + offset, false), id);
                    self.fallback_loaded += 1;
                }
                let matched = found && self.fallback_faces.get(&(self.fallback_loaded.saturating_sub(1), false)).is_some_and(|&id| id != NONE);
                self.chars.published(c, self.fallback_loaded, matched);
            }
        }
        true
    }

    fn primary(&self, style: FontStyle) -> u16 {
        let b = style.bold as usize;
        match style.family {
            FontFamily::Ui => self.ui[b],
            FontFamily::Mono => FontPlan::style_index(style.bold, style.italic).and_then(|i| self.styles[i]).unwrap_or(self.mono[b]),
            FontFamily::Icons => self.icons,
        }
    }

    fn fallback_face(&mut self, i: usize, bold: bool) -> u16 {
        if let Some(&f) = self.fallback_faces.get(&(i, bold)) {
            return f;
        }
        let Some(&base) = self.fallback_faces.get(&(i, false)).filter(|&&id| id != NONE) else { return NONE };
        let face = &self.faces[base as usize];
        let f = self.load(face.data, face.index, bold).unwrap_or(base);
        self.fallback_faces.insert((i, bold), f);
        f
    }

    fn face_for(&mut self, primary: u16, preferred: Option<u16>, c: char, bold: bool) -> u16 {
        if self.faces[primary as usize].covers(c) {
            return primary;
        }
        if let Some(f) = preferred.filter(|&f| self.faces[f as usize].covers(c)) {
            return f;
        }
        let loaded = self.fallback_loaded;
        let found = self.chars.locate(c, loaded, |index| {
            self.fallback_faces.get(&(index, false)).is_some_and(|&f| f != NONE && self.faces[f as usize].covers(c))
        });
        if let Some(index) = found { return self.fallback_face(index, bold); }
        if loaded < self.fallback.len() && !self.fallback_pending {
            self.fallback_pending = self.worker.missing(loaded, c);
        }
        primary
    }

    fn itemize(&mut self, text: &str, primary: u16, preferred: Option<u16>, style: FontStyle) {
        self.runs.clear();
        let run = |start, end, face, level, script| Run { start, end, face, level, script, x: 0.0, width: 0.0, first: 0 };
        let face = &self.faces[primary as usize];
        let ranged = style.family == FontFamily::Mono && !self.range_faces.is_empty();
        let style_index = usize::from(style.bold) + 2 * usize::from(style.italic);
        if !ranged && text.bytes().all(|b| b < 128 && face.ascii & 1 << b != 0) {
            self.runs.push(run(0, text.len(), primary, Level::ltr(), None));
            return;
        }
        let rtl = text.chars().any(|c| c >= '\u{590}' && matches!(bidi_class(c), BidiClass::R | BidiClass::AL | BidiClass::RLE | BidiClass::RLO | BidiClass::RLI));
        let levels = rtl.then(|| BidiInfo::new(text, Some(Level::ltr())).levels);
        let mut prev: Option<u16> = None;
        for (i, c) in text.char_indices() {
            let level = levels.as_ref().map_or(Level::ltr(), |l| l[i]);
            let joins = |p: u16, faces: &[Face]| {
                matches!(bidi_class(c), BidiClass::BN) || ('\u{FE00}'..='\u{FE0F}').contains(&c) || (matches!(bidi_class(c), BidiClass::NSM) && faces[p as usize].covers(c))
            };
            let ranged_face = ranged.then(|| self.plan.ranges_for(c).find_map(|i| self.range_faces.get(i)?[style_index].filter(|&f| self.faces[f as usize].covers(c)))).flatten();
            let face = match (ranged_face, prev) {
                (Some(f), _) => f,
                (_, Some(p)) if joins(p, &self.faces) => p,
                _ => self.face_for(primary, preferred, c, style.bold && style.family != FontFamily::Icons),
            };
            let script = match harfrust::unicode::script(c as u32) {
                Script::COMMON | Script::INHERITED | Script::UNKNOWN => None,
                s => Some(s),
            };
            let end = i + c.len_utf8();
            match self.runs.last_mut() {
                Some(r) if r.face == face && r.level == level && (script.is_none() || r.script.is_none() || r.script == script) => {
                    r.end = end;
                    r.script = r.script.or(script);
                }
                _ => self.runs.push(run(i, end, face, level, script)),
            }
            prev = Some(face);
        }
    }

    fn shape_runs(&mut self, text: &str, style: FontStyle) {
        let px = style.px().max(1.0);
        let features = if style.family == FontFamily::Mono { &self.features[style.ligatures as usize][..] } else { &[] };
        self.placed.clear();
        let mut buffer = self.buffer.take().unwrap_or_default();
        for run in &mut self.runs {
            if style.family == FontFamily::Mono && !self.plan.variations.is_empty() {
                let id = run.face;
                run.face = *self.varied.entry(id).or_insert_with(|| {
                    let f = &self.faces[id as usize];
                    let Some(face) = Face::open(f.data, f.index, f.bold, f.oblique, f.weight, &self.plan.variations) else { return id };
                    if let Some(slot) = self.spare_faces.pop() {
                        self.faces[slot as usize] = face;
                        slot
                    } else if self.faces.len() < NONE as usize {
                        self.faces.push(face);
                        (self.faces.len() - 1) as u16
                    } else { id }
                });
            }
            let face = &mut self.faces[run.face as usize];
            let direction = if run.level.is_rtl() { Direction::RightToLeft } else { Direction::LeftToRight };
            buffer.clear();
            buffer.push_str(&text[run.start..run.end]);
            buffer.set_direction(direction);
            match run.script {
                Some(s) => buffer.set_script(Some(s)),
                None => buffer.guess_segment_properties(),
            }
            let plan = face.plan(direction, buffer.script(), features);
            let k = px / face.upem;
            run.first = self.placed.len();
            if harfrust::shape(&ShaperFont::new(&face.hr), &mut buffer, ShapeOptions::new().plan(Some(&face.plans[plan])).features(features)).is_err() {
                continue;
            }
            for (info, pos) in buffer.glyph_infos().iter().zip(buffer.glyph_positions()) {
                let advance = pos.x_advance as f32 * k;
                run.width += advance;
                self.placed.push(Placed {
                    id: u16::try_from(info.glyph_id).unwrap_or(0),
                    cluster: run.start as u32 + info.cluster,
                    advance,
                    dx: pos.x_offset as f32 * k,
                    dy: -pos.y_offset as f32 * k,
                });
            }
        }
        buffer.clear();
        if text.len() <= 65536 { self.buffer = Some(buffer); }
    }

    fn place(&mut self, out: &mut ShapedText) {
        let mut x = 0.0;
        if self.runs.iter().any(|r| r.level.is_rtl()) {
            let levels: Vec<Level> = self.runs.iter().map(|r| r.level).collect();
            for i in BidiInfo::reorder_visual(&levels) {
                self.runs[i].x = x;
                x += self.runs[i].width;
            }
        } else {
            for r in &mut self.runs {
                r.x = x;
                x += r.width;
            }
        }
        out.width = x;
        for (k, r) in self.runs.iter().enumerate() {
            let end = self.runs.get(k + 1).map_or(self.placed.len(), |n| n.first);
            let glyphs = &self.placed[r.first..end];
            let start = out.glyphs.len();
            let mut pen = r.x;
            let mut cluster = None;
            let mut cluster_x = pen;
            for g in glyphs {
                if cluster != Some(g.cluster) {
                    cluster = Some(g.cluster);
                    cluster_x = pen;
                }
                out.glyphs.push(ShapedGlyph { font: r.face, id: g.id, x: pen + g.dx, y: g.dy, cluster: g.cluster, cluster_x });
                pen += g.advance;
            }
            if r.level.is_rtl() {
                out.glyphs[start..].reverse();
            }
        }
    }
}

impl TextBackend for LinuxText {
    fn shape(&mut self, text: &str, style: FontStyle, out: &mut ShapedText) {
        out.glyphs.clear();
        out.width = 0.0;
        if text.is_empty() {
            return;
        }
        let primary = self.primary(style);
        let native_style = style.family == FontFamily::Mono && FontPlan::style_index(style.bold, style.italic).and_then(|i| self.styles[i]).is_some();
        let primary = if style.italic && !native_style { self.oblique(primary) } else { primary };
        let preferred = self.preferred.filter(|_| style.family == FontFamily::Mono).map(|p| {
            let f = p[style.bold as usize];
            if style.italic { self.oblique(f) } else { f }
        });
        self.itemize(text, primary, preferred, style);
        self.shape_runs(text, style);
        self.place(out);
        trim_shape(&mut self.placed);
        trim_shape(&mut self.runs);
    }

    fn rasterize(&mut self, key: GlyphKey, out: &mut GlyphBitmap) -> bool {
        let Some(face) = self.faces.get(key.font as usize) else { return false };
        let px = key.size_q as f32 / 4.0;
        let mut scaler = self.scale.builder(face.sw).size(px).hint(fonts::hinting()).variations(face.vars.iter().copied()).build();
        let mut render = Render::new(if face.color { &COLOR_SOURCES } else { &COLOR_SOURCES[2..] });
        render.format(Format::Alpha).offset(Vector::new(key.subpx as f32 / 4.0, 0.0));
        if face.embolden {
            render.embolden(px * EMBOLDEN_PER_PX);
        }
        if face.oblique {
            render.transform(Some(Transform::skew(Angle::from_degrees(12.0), Angle::ZERO)));
        }
        self.image.data.clear();
        if !render.render_into(&mut scaler, key.id, &mut self.image) {
            return false;
        }
        let p = self.image.placement;
        out.left = p.left;
        out.top = p.top;
        out.width = p.width;
        out.height = p.height;
        out.color = self.image.content == Content::Color;
        out.data.clear();
        let bytes = (p.width * p.height) as usize * if out.color { 4 } else { 1 };
        let Some(pixels) = self.image.data.get(..bytes) else { return false };
        if out.color && !matches!(self.image.source, Source::ColorOutline(_)) {
            out.data.extend(pixels.as_chunks::<4>().0.iter().flat_map(premultiplied));
        } else {
            out.data.extend_from_slice(pixels);
        }
        true
    }

    fn metrics(&mut self, style: FontStyle) -> FontMetrics {
        let face = &self.faces[self.primary(style) as usize];
        let k = style.px() / face.upem;
        FontMetrics { ascent: face.ascent * k, descent: face.descent * k }
    }

    fn set_ui_family(&mut self, name: &str) -> bool {
        if name.is_empty() {
            self.ui_selected = false;
            self.ui = self.default_ui;
        }
        let submitted = self.worker.select(name);
        self.ui_pending = submitted && !name.is_empty();
        submitted
    }

    fn set_mono_family(&mut self, name: &str) -> bool {
        if name.is_empty() {
            self.pending_mono = None;
            self.mono = self.default_mono;
            return true;
        }
        self.set_mono_font(name, self.mono_weights)
    }

    fn families(&mut self) -> Vec<String> {
        fonts::fonts().wait().fc.as_ref().map(|fc| fc.families(false)).unwrap_or_default()
    }

    fn set_terminal_plan(&mut self, plan: &FontPlan) {
        self.features = Self::features(plan);
        if self.plan.variations != plan.variations {
            self.spare_faces.extend(self.varied.drain().filter_map(|(source, slot)| (source != slot).then_some(slot)));
        }
        self.plan = plan.clone();
    }

    fn set_mono_font(&mut self, name: &str, weights: [u16; 2]) -> bool {
        self.mono = self.default_mono;
        self.mono_weights = weights;
        self.styles = Default::default();
        self.range_faces.clear();
        self.pending_configured = if self.plan.styles.iter().all(String::is_empty) && self.plan.ranges.is_empty() { None }
            else { fonts::request_configured(self.plan.clone(), weights, self.font_waker.clone()) };
        self.pending_mono = fonts::request_mono(name.to_owned(), weights, fonts::fc_width(self.plan.stretch), self.font_waker.clone());
        self.pending_mono.is_some()
    }

    fn set_font_waker(&mut self, wake: Arc<dyn Fn() + Send + Sync>) {
        let _ = self.worker.wake.set(wake.clone());
        self.font_waker = Some(wake);
    }

    fn set_fallback_family(&mut self, name: &str) -> bool {
        self.preferred = None;
        self.pending_fallback = if name.is_empty() { None } else { fonts::request_fallback(name.to_owned(), self.font_waker.clone()) };
        name.is_empty() || self.pending_fallback.is_some()
    }

    fn poll_font_change(&mut self) -> bool {
        let mut changed = false;
        while let Ok(ready) = self.worker.ready.try_recv() {
            changed |= self.apply_ready(ready);
        }
        if let Some(pending) = &self.pending_configured {
            match pending.try_recv() {
                Ok(faces) => {
                    let mut load = |font: Option<fonts::MappedFont>, i: usize| {
                        let (data, index) = font?;
                        self.load_styled(data, index, false, false, Some(self.mono_weights[i & 1]))
                    };
                    let styles = std::array::from_fn(|i| load(faces.styles[i], i + 1));
                    let ranges = faces.ranges.iter().map(|faces| std::array::from_fn(|i| load(faces[i], i))).collect();
                    self.styles = styles;
                    self.range_faces = ranges;
                    self.pending_configured = None;
                    changed = true;
                }
                Err(mpsc::TryRecvError::Disconnected) => self.pending_configured = None,
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        if let Some(result) = take_mapped_pair(&mut self.pending_fallback) {
            self.preferred = result.and_then(|[(normal, i), (bold, j)]| {
                let synthetic = i == j && std::ptr::eq(normal, bold);
                Some([self.load(normal, i, false)?, self.load(bold, j, synthetic)?])
            });
            changed |= self.preferred.is_some();
        }
        if let Some([(normal, i), (bold, j)]) = take_mapped_pair(&mut self.pending_mono).flatten() {
            let [regular, heavy] = self.mono_weights;
            let synthetic = i == j && std::ptr::eq(normal, bold) && heavy > regular;
            if let (Some(normal), Some(bold)) = (
                self.load_styled(normal, i, false, false, Some(regular)),
                self.load_styled(bold, j, synthetic, false, Some(heavy)),
            ) {
                self.mono = [normal, bold];
                changed = true;
            }
        }
        changed
    }
}

#[cfg(test)]
#[path = "../test/text.rs"]
mod tests;
