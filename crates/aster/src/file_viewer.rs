use aster_core::file_viewer::{Document, FileError, TEXT_LIMIT};
use std::io::{BufRead, BufReader, Cursor, Read};
use std::path::Path;
use std::sync::Arc;

const VIEWER_EDGE: u32 = crate::handler::ATLAS / 2;
const IMAGE_LIMIT: usize = 128 * 1024 * 1024;

fn image(header: &[u8]) -> bool { header.starts_with(b"\x89PNG\r\n\x1a\n") || header.starts_with(&[0xff, 0xd8]) }

pub fn decode(path: &Path, bytes: Vec<u8>) -> Result<Arc<Document>, FileError> {
    if image(&bytes) {
        return aster_vt::bitmap::decode(Cursor::new(bytes), VIEWER_EDGE).map(|bitmap| Arc::new(Document::Image(bitmap))).map_err(|_| FileError::Image);
    }
    if bytes.len() > TEXT_LIMIT { return Err(FileError::TextLimit); }
    let markdown = path.extension().and_then(|e| e.to_str()).is_some_and(|e| ["md", "markdown", "mdown"].iter().any(|suffix| e.eq_ignore_ascii_case(suffix)));
    let text = match String::from_utf8(bytes) { Ok(text) => text, Err(e) => String::from_utf8_lossy(e.as_bytes()).into_owned() };
    Ok(Arc::new(Document::from_text(text, markdown)))
}

pub fn preview(path: &Path, bytes: Vec<u8>) -> Result<Arc<Document>, FileError> {
    if image(&bytes) {
        if bytes.len() > 4 << 20 { return Err(FileError::PreviewImageLimit); }
        return decode(path, bytes);
    }
    if bytes.len() > 256 << 10 { return Err(FileError::PreviewTextLimit); }
    let text = match String::from_utf8(bytes) {
        Ok(text) => text,
        Err(error) => error.into_bytes().into_iter().map(char::from).collect(),
    };
    if text.chars().any(|c| c.is_control() && !matches!(c, '\t' | '\r' | '\n' | '\u{c}')) {
        return Err(FileError::Binary);
    }
    decode(path, text.into_bytes())
}

pub fn local(path: &Path) -> Result<Arc<Document>, FileError> {
    let meta = path.metadata().map_err(|e| FileError::Io(e.to_string()))?;
    if !meta.is_file() { return Err(FileError::RegularFile); }
    let mut reader = BufReader::new(std::fs::File::open(path).map_err(|e| FileError::Io(e.to_string()))?);
    let limit = if image(reader.fill_buf().map_err(|e| FileError::Io(e.to_string()))?) { IMAGE_LIMIT } else { TEXT_LIMIT };
    if meta.len() > limit as u64 { return Err(FileError::FileLimit(limit >> 20)); }
    let mut bytes = Vec::new();
    reader.take(limit as u64 + 1).read_to_end(&mut bytes).map_err(|e| FileError::Io(e.to_string()))?;
    if bytes.len() > limit { return Err(FileError::FileLimit(limit >> 20)); }
    decode(path, bytes)
}

#[cfg(test)]
#[path = "../test/file_viewer.rs"]
mod tests;
