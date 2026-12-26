//! A list of strings kept in one buffer: the bytes of every string end to end and the end of each one. A `Vec<String>`
//! of 30,000 paths holds 24 bytes for each `String` and a heap block for each (about 56 bytes a path with the
//! allocator's rounding); this holds the path bytes and 4 bytes each, and its sorted order is one more 4 bytes each.

#[derive(Debug, Default, Clone)]
pub struct Packed {
    bytes: Vec<u8>,
    ends: Vec<u32>,
    /// Indexes in the order of the strings; empty until `sort`.
    order: Vec<u32>,
}

impl Packed {
    pub fn push(&mut self, s: &str) {
        self.bytes.extend_from_slice(s.as_bytes());
        self.ends.push(self.bytes.len() as u32);
    }

    pub fn len(&self) -> usize {
        self.ends.len()
    }

    pub fn is_empty(&self) -> bool {
        self.ends.is_empty()
    }

    /// String number `i`, in the order it was pushed.
    pub fn get(&self, i: usize) -> &str {
        let from = if i == 0 { 0 } else { self.ends[i - 1] as usize };
        std::str::from_utf8(&self.bytes[from..self.ends[i] as usize]).unwrap_or("")
    }

    /// Orders the strings by their bytes. `sorted` and `find` read this order; `get` still reads push order.
    pub fn sort(&mut self) {
        let mut order: Vec<u32> = (0..self.len() as u32).collect();
        order.sort_unstable_by(|a, b| self.get(*a as usize).cmp(self.get(*b as usize)));
        self.order = order;
    }

    /// Number (in push order) of the string equal to `s`; needs `sort` first.
    pub fn find(&self, s: &str) -> Option<usize> {
        self.order
            .binary_search_by(|i| self.get(*i as usize).cmp(s))
            .ok()
            .map(|p| self.order[p] as usize)
    }

    /// The strings in sorted order; needs `sort` first.
    pub fn sorted(&self) -> impl Iterator<Item = &str> + '_ {
        self.order.iter().map(|i| self.get(*i as usize))
    }
}

impl FromIterator<String> for Packed {
    fn from_iter<I: IntoIterator<Item = String>>(it: I) -> Packed {
        let mut p = Packed::default();
        for s in it {
            p.push(&s);
        }
        p
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sorts_finds_and_keeps_push_order() {
        let mut p = Packed::default();
        for s in ["/r/b", "/r/a", "", "/r/c"] {
            p.push(s);
        }
        p.sort();
        assert_eq!(p.get(0), "/r/b");
        assert_eq!(
            p.sorted().collect::<Vec<_>>(),
            vec!["", "/r/a", "/r/b", "/r/c"]
        );
        assert_eq!(p.find("/r/a"), Some(1));
        assert_eq!(p.find("/r/z"), None);
    }
}
