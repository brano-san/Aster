use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::fs::File;
use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex, OnceLock};

pub static SANS: &[u8] = include_bytes!("../assets/AsterSans.ttf");
pub static ICONS: &[u8] = include_bytes!("../assets/AsterIcons.ttf");

const CACHE_HEADER: &str = "aster-fonts 1";
const WEIGHT_REGULAR: c_int = 80;
const WEIGHT_SEMIBOLD: c_int = 180;

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct FontFile {
    pub path: PathBuf,
    pub index: u32,
}

pub type Pair = [FontFile; 2];

pub type MappedPair = [(&'static [u8], u32); 2];

pub fn request_fallback(name: String, wake: Option<Arc<dyn Fn() + Send + Sync>>) -> Option<mpsc::Receiver<Option<MappedPair>>> {
    request_pair(wake, move |fc| fc.family(&name))
}

pub fn request_mono(name: String, weights: [u16; 2], width: i32, wake: Option<Arc<dyn Fn() + Send + Sync>>) -> Option<mpsc::Receiver<Option<MappedPair>>> {
    request_pair(wake, move |fc| fc.mono_family(&name, weights, width))
}

pub type MappedFont = (&'static [u8], u32);
type StyleFaces = [Option<MappedFont>; 4];

pub struct ConfiguredFaces {
    pub styles: [Option<MappedFont>; 3],
    pub ranges: Vec<StyleFaces>,
}

pub fn request_configured(plan: aster_gfx::font_plan::FontPlan, weights: [u16; 2], wake: Option<Arc<dyn Fn() + Send + Sync>>) -> Option<mpsc::Receiver<ConfiguredFaces>> {
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new().name("aster-configured-fonts".into()).spawn(move || {
        let Some(fc) = fonts().wait().fc.as_ref() else { return };
        let pick = |family: &str, style: usize| {
            if family.is_empty() { return None; }
            let weight = fc_weight(weights[style & 1]);
            let slant = if style & 2 != 0 { 100 } else { 0 };
            let file = fc.match_styled(family, weight, fc_width(plan.stretch), slant, true)?;
            Some((map_file(&file.path)?, file.index))
        };
        let styles = std::array::from_fn(|i| pick(&plan.styles[i], i + 1));
        let ranges = plan.ranges.iter().map(|(_, _, family)| std::array::from_fn(|i| pick(family, i))).collect();
        if tx.send(ConfiguredFaces { styles, ranges }).is_ok() { if let Some(wake) = wake { wake(); } }
    }).ok()?;
    Some(rx)
}

pub fn fc_width(stretch: u8) -> i32 {
    [50, 63, 75, 87, 100, 113, 125, 150, 200].get(usize::from(stretch.saturating_sub(1))).copied().unwrap_or(100)
}

fn fc_weight(weight: u16) -> i32 {
    [(100,0), (200,40), (300,50), (350,55), (380,75), (400,80), (500,100), (600,180), (700,200), (800,205), (900,210), (1000,215)].into_iter().min_by_key(|(w, _)| weight.abs_diff(*w)).map_or(80, |(_, fc)| fc)
}

fn request_pair(wake: Option<Arc<dyn Fn() + Send + Sync>>, pick: impl FnOnce(&Fontconfig) -> Option<Pair> + Send + 'static) -> Option<mpsc::Receiver<Option<MappedPair>>> {
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new().name("aster-font-selection".into()).spawn(move || {
        let mapped = (|| {
            let [regular, bold] = pick(fonts().wait().fc.as_ref()?)?;
            Some([(map_file(&regular.path)?, regular.index), (map_file(&bold.path)?, bold.index)])
        })();
        if tx.send(mapped).is_ok() {
            if let Some(wake) = wake {
                wake();
            }
        }
    }).ok()?;
    Some(rx)
}

#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Resolved {
    pub ui: Option<Pair>,
    pub mono: Option<Pair>,
    pub fallback: Vec<FontFile>,
    pub family: Option<(String, Pair)>,
}

impl Resolved {
    pub fn encode(&self) -> Vec<u8> {
        let mut out = format!("{CACHE_HEADER}\n").into_bytes();
        let mut line = |kind: &str, f: &FontFile| {
            let path = f.path.as_os_str().as_bytes();
            if !path.contains(&b'\n') && !path.is_empty() {
                out.extend_from_slice(format!("{kind}\t{}\t", f.index).as_bytes());
                out.extend_from_slice(path);
                out.push(b'\n');
            }
        };
        let pairs = [("ui", &self.ui), ("mono", &self.mono), ("fam", &self.family.as_ref().map(|f| f.1.clone()))];
        for (kind, pair) in pairs {
            if let Some([regular, bold]) = pair {
                line(kind, regular);
                line(&format!("{kind}b"), bold);
            }
        }
        for f in &self.fallback {
            line("fb", f);
        }
        if let Some((name, _)) = &self.family {
            if !name.contains('\n') {
                out.extend_from_slice(format!("name\t{name}\n").as_bytes());
            }
        }
        out
    }

    pub fn decode(data: &[u8]) -> Option<Self> {
        let mut lines = data.split(|&b| b == b'\n');
        if lines.next()? != CACHE_HEADER.as_bytes() {
            return None;
        }
        let mut r = Resolved::default();
        let (mut slots, mut name) = (std::collections::HashMap::new(), None);
        for line in lines.filter(|l| !l.is_empty()) {
            let mut parts = line.splitn(3, |&b| b == b'\t');
            let kind = std::str::from_utf8(parts.next()?).ok()?;
            if kind == "name" {
                name = Some(String::from_utf8(parts.next()?.to_vec()).ok()?);
                continue;
            }
            let index = std::str::from_utf8(parts.next()?).ok()?.parse().ok()?;
            let path = PathBuf::from(std::ffi::OsString::from_vec(parts.next()?.to_vec()));
            let file = FontFile { path, index };
            if kind == "fb" {
                r.fallback.push(file);
            } else {
                slots.insert(kind.to_owned(), file);
            }
        }
        let mut pair = |k: &str| Some([slots.remove(k)?, slots.remove(&format!("{k}b"))?]);
        r.ui = pair("ui");
        r.mono = pair("mono");
        r.family = name.zip(pair("fam"));
        Some(r)
    }
}

pub fn cache_file() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from).filter(|p| p.is_absolute()).or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))?;
    Some(base.join("aster").join("fonts"))
}

pub fn load_cache(path: &Path) -> Option<Resolved> {
    let mut data = Vec::new();
    regular_file(path)?.take(1024 * 1024 + 1).read_to_end(&mut data).ok()?;
    if data.len() > 1024 * 1024 { return None; }
    Resolved::decode(&data)
}

pub fn save_cache(path: &Path, r: &Resolved) {
    if let Err(error) = crate::desktop::replace(path, &r.encode()) {
        tracing::debug!("font cache write failed: {error}");
    }
}

const MAX_FONT: usize = 128 * 1024 * 1024;
const MAX_FONTS: usize = 512 * 1024 * 1024;

fn regular_file(path: &Path) -> Option<File> {
    let file = File::options().read(true).custom_flags(libc::O_NONBLOCK).open(path).ok()?;
    file.metadata().ok()?.is_file().then_some(file)
}

fn fits_font_budget(used: usize, len: usize) -> bool {
    (12..=MAX_FONT).contains(&len) && used <= MAX_FONTS - len
}

pub fn map_file(path: &Path) -> Option<&'static [u8]> {
    static MAPS: Mutex<Vec<(PathBuf, &'static [u8])>> = Mutex::new(Vec::new());
    let used = {
        let maps = MAPS.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, data)) = maps.iter().find(|(p, _)| p == path) { return Some(data); }
        maps.iter().map(|(_, data)| data.len()).sum()
    };
    let mut file = regular_file(path)?;
    let len = usize::try_from(file.metadata().ok()?.len()).ok()?;
    if !fits_font_budget(used, len) { return None; }
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(len).ok()?;
    bytes.resize(len, 0);
    file.read_exact(&mut bytes).ok()?;
    let mut maps = MAPS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, data)) = maps.iter().find(|(p, _)| p == path) { return Some(data); }
    if !fits_font_budget(maps.iter().map(|(_, data)| data.len()).sum(), len) { return None; }
    let data = bytes.leak();
    maps.push((path.to_owned(), data));
    Some(data)
}

#[repr(C)]
struct FcFontSet {
    nfont: c_int,
    sfont: c_int,
    fonts: *mut *mut c_void,
}

use crate::keyboard_locks::{Library, Pointer, symbol};

macro_rules! fc_api {
    ($($field:ident = $sym:literal: fn($($arg:ty),*) $(-> $ret:ty)?;)*) => {
        struct Api {
            $($field: unsafe extern "C" fn($($arg),*) $(-> $ret)?,)*
        }

        impl Api {
            fn load(lib: &Library) -> Option<Self> {
                Some(Self {
                    $($field: symbol!(lib, $sym, unsafe extern "C" fn($($arg),*) $(-> $ret)?),)*
                })
            }
        }
    };
}

fc_api! {
    init = "FcInitLoadConfigAndFonts": fn() -> *mut c_void;
    pattern_create = "FcPatternCreate": fn() -> *mut c_void;
    pattern_destroy = "FcPatternDestroy": fn(*mut c_void);
    add_string = "FcPatternAddString": fn(*mut c_void, *const c_char, *const u8) -> c_int;
    add_integer = "FcPatternAddInteger": fn(*mut c_void, *const c_char, c_int) -> c_int;
    add_bool = "FcPatternAddBool": fn(*mut c_void, *const c_char, c_int) -> c_int;
    get_string = "FcPatternGetString": fn(*mut c_void, *const c_char, c_int, *mut *const u8) -> c_int;
    get_integer = "FcPatternGetInteger": fn(*mut c_void, *const c_char, c_int, *mut c_int) -> c_int;
    get_bool = "FcPatternGetBool": fn(*mut c_void, *const c_char, c_int, *mut c_int) -> c_int;
    config_substitute = "FcConfigSubstitute": fn(*mut c_void, *mut c_void, c_int) -> c_int;
    default_substitute = "FcDefaultSubstitute": fn(*mut c_void);
    font_match = "FcFontMatch": fn(*mut c_void, *mut c_void, *mut c_int) -> *mut c_void;
    font_sort = "FcFontSort": fn(*mut c_void, *mut c_void, c_int, *mut *mut c_void, *mut c_int) -> *mut FcFontSet;
    font_list = "FcFontList": fn(*mut c_void, *mut c_void, *mut c_void) -> *mut FcFontSet;
    font_set_destroy = "FcFontSetDestroy": fn(*mut FcFontSet);
    object_set_create = "FcObjectSetCreate": fn() -> *mut c_void;
    object_set_add = "FcObjectSetAdd": fn(*mut c_void, *const c_char) -> c_int;
    object_set_destroy = "FcObjectSetDestroy": fn(*mut c_void);
    config_destroy = "FcConfigDestroy": fn(*mut c_void);
}

pub struct Fontconfig {
    api: Api,
    _library: Library,
    config: *mut c_void,
}

unsafe impl Send for Fontconfig {}
unsafe impl Sync for Fontconfig {}

fn key(s: &str) -> *const c_char {
    s.as_ptr() as *const c_char
}

const FAMILY: &str = "family\0";
const FAMILYLANG: &str = "familylang\0";
const FILE: &str = "file\0";
const INDEX: &str = "index\0";
const WEIGHT: &str = "weight\0";
const SLANT: &str = "slant\0";
const SPACING: &str = "spacing\0";
const FC_MONO: c_int = 100;
const OUTLINE: &str = "outline\0";
const COLOR: &str = "color\0";
const FONTFORMAT: &str = "fontformat\0";

impl Drop for Fontconfig {
    fn drop(&mut self) {
        unsafe { (self.api.config_destroy)(self.config) }
    }
}

struct FontSet<'a>(&'a Api, *mut FcFontSet);

impl FontSet<'_> {
    fn patterns(&self) -> impl Iterator<Item = &Pointer> {
        let fonts = match unsafe { self.1.as_ref() } {
            Some(set) if set.nfont > 0 && set.nfont <= set.sfont && !set.fonts.is_null()
                && set.nfont as usize <= isize::MAX as usize / size_of::<Pointer>() =>
                    unsafe { std::slice::from_raw_parts(set.fonts, set.nfont as usize) },
            _ => &[],
        };
        fonts.iter().filter(|p| !p.is_null())
    }
}

impl Drop for FontSet<'_> {
    fn drop(&mut self) {
        if !self.1.is_null() { unsafe { (self.0.font_set_destroy)(self.1) }; }
    }
}

struct Pattern<'a>(&'a Api, *mut c_void);

impl Drop for Pattern<'_> {
    fn drop(&mut self) {
        unsafe { (self.0.pattern_destroy)(self.1) }
    }
}

impl Fontconfig {
    pub fn load() -> Option<Self> {
        let lib = Library::open(c"libfontconfig.so.1")?;
        let api = Api::load(&lib)?;
        let config = unsafe { (api.init)() };
        if config.is_null() { return None; }
        Some(Self { api, config, _library: lib })
    }

    fn pattern(&self) -> Option<Pattern<'_>> {
        let raw = unsafe { (self.api.pattern_create)() };
        if raw.is_null() { return None; }
        Some(Pattern(&self.api, raw))
    }

    fn string<'a>(&self, p: &'a Pointer, obj: &str, n: c_int) -> Option<&'a [u8]> {
        let mut s = std::ptr::null();
        let found = unsafe { (self.api.get_string)(*p, key(obj), n, &mut s) } == 0 && !s.is_null();
        found.then(|| unsafe { CStr::from_ptr(s as *const c_char) }.to_bytes())
    }

    fn integer(&self, p: *mut c_void, obj: &str) -> Option<c_int> {
        let mut v = 0;
        (unsafe { (self.api.get_integer)(p, key(obj), 0, &mut v) } == 0).then_some(v)
    }

    fn boolean(&self, p: *mut c_void, obj: &str) -> Option<bool> {
        let mut v = 0;
        (unsafe { (self.api.get_bool)(p, key(obj), 0, &mut v) } == 0).then_some(v != 0)
    }

    fn file(&self, p: *mut c_void) -> Option<FontFile> {
        let path = PathBuf::from(std::ffi::OsStr::from_bytes(self.string(&p, FILE, 0)?));
        Some(FontFile { path, index: self.integer(p, INDEX).unwrap_or(0) as u32 })
    }

    fn query(&self, family: &str, weight: c_int, width: c_int, slant: c_int) -> Option<Pattern<'_>> {
        let name = CString::new(family).ok()?;
        let p = self.pattern()?;
        unsafe {
            if (self.api.add_string)(p.1, key(FAMILY), name.as_ptr() as *const u8) == 0
                || (self.api.add_integer)(p.1, key(WEIGHT), weight) == 0
                || (self.api.add_integer)(p.1, key(SLANT), slant) == 0
                || (self.api.add_integer)(p.1, key("width\0"), width) == 0
                || (self.api.add_bool)(p.1, key(OUTLINE), 1) == 0
                || (self.api.config_substitute)(self.config, p.1, 0) == 0 { return None; }
            (self.api.default_substitute)(p.1);
        }
        Some(p)
    }

    fn matched(&self, family: &str, weight: c_int, exact: bool) -> Option<FontFile> {
        self.match_styled(family, weight, 100, 0, exact)
    }

    fn match_styled(&self, family: &str, weight: c_int, width: c_int, slant: c_int, exact: bool) -> Option<FontFile> {
        let q = self.query(family, weight, width, slant)?;
        let mut result = 0;
        let raw = unsafe { (self.api.font_match)(self.config, q.1, &mut result) };
        if raw.is_null() {
            return None;
        }
        let m = Pattern(&self.api, raw);
        let named = (0..).map_while(|n| self.string(&m.1, FAMILY, n)).any(|f| f.eq_ignore_ascii_case(family.as_bytes()));
        if exact && !named {
            return None;
        }
        self.file(m.1)
    }

    pub fn family(&self, family: &str) -> Option<Pair> {
        Some([self.matched(family, WEIGHT_REGULAR, true)?, self.matched(family, WEIGHT_SEMIBOLD, true)?])
    }

    fn mono_family(&self, family: &str, weights: [u16; 2], width: c_int) -> Option<Pair> {
        let [regular, bold] = weights.map(fc_weight);
        let pair = |name: &str, exact| Some([self.match_styled(name, regular, width, 0, exact)?, self.match_styled(name, bold, width, 0, exact)?]);
        (!family.is_empty()).then(|| pair(family, true)).flatten().or_else(|| pair("monospace", false))
    }

    fn generic(&self, family: &str) -> Option<Pair> {
        Some([self.matched(family, WEIGHT_REGULAR, false)?, self.matched(family, WEIGHT_SEMIBOLD, false)?])
    }

    pub fn fallback(&self) -> Vec<FontFile> {
        let Some(q) = self.query("sans-serif", WEIGHT_REGULAR, 100, 0) else { return Vec::new() };
        let mut result = 0;
        let set = unsafe { (self.api.font_sort)(self.config, q.1, 1, std::ptr::null_mut(), &mut result) };
        let mut out: Vec<FontFile> = Vec::new();
        let mut colored: Vec<FontFile> = Vec::new();
        let set = FontSet(&self.api, set);
        for p in set.patterns() {
            let sfnt = matches!(self.string(p, FONTFORMAT, 0), Some(b"TrueType" | b"CFF"));
            let color = self.boolean(*p, COLOR) == Some(true);
            if !sfnt || (self.boolean(*p, OUTLINE) == Some(false) && !color) {
                continue;
            }
            let Some(f) = self.file(*p).filter(|f| !out.contains(f) && !colored.contains(f)) else { continue };
            if color {
                colored.push(f);
            } else {
                out.push(f);
            }
        }
        out.extend(colored);
        out
    }

    pub fn families(&self, monospace: bool) -> Vec<String> {
        let Some(p) = self.pattern() else { return Vec::new() };
        let os = unsafe { (self.api.object_set_create)() };
        if os.is_null() { return Vec::new(); }
        let set = unsafe {
            let valid = (self.api.add_bool)(p.1, key(OUTLINE), 1) != 0
                && (!monospace || (self.api.add_integer)(p.1, key(SPACING), FC_MONO) != 0)
                && [FAMILY, FAMILYLANG, FONTFORMAT].iter().all(|obj| (self.api.object_set_add)(os, key(obj)) != 0);
            let set = valid.then(|| (self.api.font_list)(self.config, p.1, os));
            (self.api.object_set_destroy)(os);
            let Some(set) = set else { return Vec::new() };
            FontSet(&self.api, set)
        };
        let mut out = Vec::new();
        for pat in set.patterns() {
            if !matches!(self.string(pat, FONTFORMAT, 0), Some(b"TrueType" | b"CFF")) {
                continue;
            }
            let before = out.len();
            for n in 0.. {
                let Some(name) = self.string(pat, FAMILY, n) else { break };
                let lang = self.string(pat, FAMILYLANG, n);
                if lang.is_none_or(|l| l == b"en") {
                    out.push(String::from_utf8_lossy(name).into_owned());
                }
            }
            if out.len() == before {
                if let Some(name) = self.string(pat, FAMILY, 0) {
                    out.push(String::from_utf8_lossy(name).into_owned());
                }
            }
        }
        out.retain(|s| !s.is_empty());
        out.sort_by_key(|s| s.to_lowercase());
        out.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
        out
    }

    pub fn resolve(&self, family: Option<&str>, desktop_ui: Option<&str>) -> Resolved {
        Resolved {
            ui: desktop_ui.and_then(|d| self.family(d)).or_else(|| self.generic("sans-serif")),
            mono: self.generic("monospace"),
            fallback: self.fallback(),
            family: family.and_then(|name| Some((name.to_owned(), self.family(name)?))),
        }
    }
}

static HINTING: AtomicBool = AtomicBool::new(false);

pub fn faces(family: &str) -> Vec<aster_platform::FontFace> {
    let requested = if family.is_empty() { "monospace" } else { family };
    let output = crate::child_env::command("fc-match").args(["--format", "%{family[0]}", "--", requested]).output().ok();
    let family = output.as_ref().filter(|o| o.status.success()).and_then(|o| std::str::from_utf8(&o.stdout).ok()).filter(|s| !s.is_empty()).unwrap_or(requested);
    let Ok(list) = crate::child_env::command("fc-list").args(["--format", "%{family}\t%{weight}\t%{slant}\t%{width}\n", "--", family]).output() else { return Vec::new() };
    String::from_utf8_lossy(&list.stdout).lines().filter_map(|line| {
        let mut fields = line.split('\t');
        if !fields.next()?.split(',').any(|name| name.trim().eq_ignore_ascii_case(family)) { return None; }
        let n = |s: &str| s.split_whitespace().next()?.trim_matches(['[', ']']).parse::<i32>().ok();
        let weight = n(fields.next()?)?;
        let slant = n(fields.next()?)?;
        let width = n(fields.next()?)?;
        Some(aster_platform::FontFace {
            weight: [(0,100), (40,200), (50,300), (55,350), (75,380), (80,400), (100,500), (180,600), (200,700), (205,800), (210,900), (215,1000)].into_iter().min_by_key(|(w, _)| weight.abs_diff(*w))?.1,
            style: if slant == 0 { 0 } else if slant == 110 { 1 } else { 2 },
            stretch: [50,63,75,87,100,113,125,150,200].iter().enumerate().min_by_key(|(_, w)| width.abs_diff(**w))?.0 as u8 + 1,
        })
    }).collect()
}

pub fn hinting() -> bool {
    HINTING.load(Ordering::Relaxed)
}

pub fn gnome_font_family(font_name: &str) -> Option<String> {
    let name = font_name.trim().trim_matches(['\'', '"']).trim();
    let family = match name.rsplit_once(' ') {
        Some((family, size)) if size.parse::<f32>().is_ok() => family.trim(),
        _ => name,
    };
    (!family.is_empty()).then(|| family.to_owned())
}

pub fn kde_font_family(kdeglobals: &str) -> Option<String> {
    let family = ini_value(kdeglobals, "font")?.split(',').next()?.trim().to_owned();
    (!family.is_empty()).then_some(family)
}

pub fn full_hinting(style: &str) -> bool {
    matches!(style.trim().trim_matches(['\'', '"']), "full" | "medium" | "hintfull" | "hintmedium")
}

pub struct Desktop {
    pub family: Option<String>,
    pub hinting: bool,
}

fn ini_value(text: &str, key: &str) -> Option<String> {
    text.lines().filter_map(|l| l.split_once('=')).find(|(k, _)| k.trim() == key).map(|(_, v)| v.trim().to_owned())
}

fn gsettings(args: &[&str]) -> Option<String> {
    let out = crate::child_env::command("gsettings").arg("get").args(args).stderr(std::process::Stdio::null()).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

fn config_home() -> Option<PathBuf> {
    std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).filter(|p| p.is_absolute()).or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
}

fn desktop() -> Desktop {
    if std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|d| d.contains("KDE")) {
        let globals = config_home().and_then(|c| std::fs::read_to_string(c.join("kdeglobals")).ok()).unwrap_or_default();
        let hint = ini_value(&globals, "XftHintStyle").is_some_and(|s| full_hinting(&s));
        return Desktop { family: kde_font_family(&globals), hinting: hint };
    }
    let family = gsettings(&["org.gnome.desktop.interface", "font-name"]).and_then(|v| gnome_font_family(&v));
    let hinting = gsettings(&["org.gnome.desktop.interface", "font-hinting"]).is_some_and(|v| full_hinting(&v));
    Desktop { family, hinting }
}

pub struct Live {
    pub fc: Option<Fontconfig>,
    pub resolved: Resolved,
}

pub struct Fonts {
    pub cached: Option<Resolved>,
    live: OnceLock<Live>,
    family: Mutex<Option<(String, Pair)>>,
}

static FONTS: OnceLock<Fonts> = OnceLock::new();

pub fn fonts() -> &'static Fonts {
    FONTS.get_or_init(|| {
        let cached = cache_file().and_then(|p| load_cache(&p));
        let family = cached.as_ref().and_then(|c| c.family.clone());
        let hint = family.as_ref().map(|f| f.0.clone());
        let spawned = std::thread::Builder::new().name("aster-fonts".into()).spawn(move || {
            let live = resolve_live(hint.as_deref());
            fonts().publish(live);
        });
        let fonts = Fonts { cached, live: OnceLock::new(), family: Mutex::new(family) };
        if spawned.is_err() {
            let _ = fonts.live.set(resolve_live(None));
        }
        fonts
    })
}

fn resolve_live(family: Option<&str>) -> Live {
    let fc = Fontconfig::load();
    let desk = desktop();
    HINTING.store(desk.hinting, Ordering::Relaxed);
    let resolved = fc.as_ref().map(|fc| fc.resolve(family, desk.family.as_deref())).unwrap_or_default();
    Live { fc, resolved }
}

impl Fonts {
    fn publish(&self, live: Live) {
        if live.fc.is_some() {
            let mut family = self.family.lock().unwrap_or_else(|e| e.into_inner());
            if family.as_ref().map(|f| &f.0) == live.resolved.family.as_ref().map(|f| &f.0) {
                family.clone_from(&live.resolved.family);
            }
            let mut fresh = live.resolved.clone();
            fresh.family.clone_from(&family);
            drop(family);
            if self.cached.as_ref() != Some(&fresh) {
                if let Some(path) = cache_file() {
                    save_cache(&path, &fresh);
                }
            }
        }
        let _ = self.live.set(live);
    }

    pub fn live(&self) -> Option<&Live> {
        self.live.get()
    }

    pub fn wait(&self) -> &Live {
        self.live.wait()
    }

    pub fn remembered(&self, name: &str) -> Option<Pair> {
        let family = self.family.lock().unwrap_or_else(|e| e.into_inner());
        family.as_ref().filter(|f| f.0 == name).map(|f| f.1.clone())
    }

    pub fn remember(&self, name: &str, pair: &Pair) {
        let mut family = self.family.lock().unwrap_or_else(|e| e.into_inner());
        if family.as_ref().is_some_and(|f| f.0 == name && &f.1 == pair) {
            return;
        }
        *family = Some((name.to_owned(), pair.clone()));
        let Some(live) = self.live() else { return };
        let mut r = live.resolved.clone();
        r.family.clone_from(&family);
        drop(family);
        if let Some(path) = cache_file() {
            save_cache(&path, &r);
        }
    }
}


#[cfg(test)]
#[path = "../test/fonts.rs"]
mod tests;
