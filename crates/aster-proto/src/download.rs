#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Collision {
    #[default]
    Ask,
    Overwrite,
    KeepBoth,
    Skip,
}
