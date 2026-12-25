//! Part 3 (judge): the rules. No body yet: every item is kept, whatever the other parts found.

use crate::types::{Item, Kind, Verdict};

/// What kind of item this is.
pub fn kind_of(item: &Item) -> Kind {
    match item {
        Item::Process(..) => Kind::Process,
        Item::Folder(..) => Kind::Folder,
    }
}

/// The verdict for one item. A part without a body always answers keep.
pub fn judge(_item: &Item) -> Verdict {
    Verdict::keep("the Rust judge has no rules yet, so it leaves the item alone")
}
