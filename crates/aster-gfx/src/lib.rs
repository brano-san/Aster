pub mod atlas;
pub mod damage;
pub mod font_plan;
pub mod boxdraw;
pub mod hash;
pub mod icon_fit;
pub mod render;
pub mod text;
pub mod text_blend;

#[derive(Clone, Debug, Default)]
pub struct Bitmap {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}
