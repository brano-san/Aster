use aster_core::background::Bitmap;
use std::error::Error;
use std::fs::File;
use std::io::{self, BufRead, BufReader, Seek};
use std::path::PathBuf;

pub(crate) fn png(reader: impl BufRead + Seek) -> Result<Bitmap, Box<dyn Error>> { aster_vt::bitmap::png(reader, 1024) }
pub(crate) fn decode(reader: impl BufRead + Seek) -> Result<Bitmap, Box<dyn Error>> { aster_vt::bitmap::decode(reader, 1024) }

pub fn request(path: PathBuf, reply: impl FnOnce(Option<Bitmap>) + Send + 'static) -> io::Result<()> {
    std::thread::Builder::new().name("aster-background-image".into()).spawn(move || {
        let result = (|| decode(BufReader::new(File::open(&path)?)))();
        match result {
            Ok(bitmap) => reply(Some(bitmap)),
            Err(error) => {
                tracing::warn!("background image: {error}");
                reply(None);
            }
        }
    }).map(drop)
}

#[cfg(test)]
#[path = "../test/background.rs"]
mod tests;
