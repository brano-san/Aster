#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Target<Id, Revision = u64> {
    pub id: Id,
    pub revision: Revision,
}

impl<Id, Revision: PartialEq> Target<Id, Revision> {
    pub fn resolve(&self, current: &Revision) -> Option<&Id> {
        (self.revision == *current).then_some(&self.id)
    }
}

#[cfg(test)]
#[path = "../test/ui_target.rs"]
mod tests;
