//! What was made once and is asked for again, kept up to `MOST` of them: the Dock's icons,
//! the overview's wallpapers, what GIO told of a file. One more than that, and the one asked
//! for longest ago is forgotten: what is on the screen, asked for at every frame, stays.

use std::{borrow::Borrow, collections::BTreeMap};

pub struct Kept<K, V, const MOST: usize> {
    /// Counts the askings, each entry holding the count at its last.
    asked: u64,
    entries: BTreeMap<K, (u64, V)>,
}

impl<K, V, const MOST: usize> Default for Kept<K, V, MOST> {
    fn default() -> Self {
        Self::new()
    }
}

impl<K, V, const MOST: usize> Kept<K, V, MOST> {
    pub const fn new() -> Self {
        Self { asked: 0, entries: BTreeMap::new() }
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }
}

impl<K: Ord, V, const MOST: usize> Kept<K, V, MOST> {
    /// What is kept for `key`, to read or to change.
    pub fn get<Q: Ord + ?Sized>(&mut self, key: &Q) -> Option<&mut V>
    where
        K: Borrow<Q>,
    {
        self.asked += 1;
        let (at, value) = self.entries.get_mut(key)?;
        *at = self.asked;
        Some(value)
    }

    /// Keeps `value` for `key`, in place of what was kept for it.
    pub fn insert(&mut self, key: K, value: V) {
        self.make_room(&key);
        self.asked += 1;
        self.entries.insert(key, (self.asked, value));
    }

    /// What is kept for `key`, made first where nothing is.
    pub fn get_or_insert_with(&mut self, key: K, make: impl FnOnce() -> V) -> &mut V {
        self.make_room(&key);
        self.asked += 1;
        let entry = self.entries.entry(key).or_insert_with(|| (0, make()));
        entry.0 = self.asked;
        &mut entry.1
    }

    /// Forgets the one asked for longest ago, when `key` would be one too many.
    fn make_room(&mut self, key: &K) {
        if self.entries.len() < MOST || self.entries.contains_key(key) {
            return;
        }
        let oldest = self.entries.values().map(|(at, _)| *at).min();
        self.entries.retain(|_, (at, _)| Some(*at) != oldest);
    }
}

#[cfg(test)]
mod tests {
    use super::Kept;

    #[test]
    fn the_one_asked_for_longest_ago_is_forgotten() {
        let mut kept: Kept<&str, i32, 2> = Kept::new();
        kept.insert("a", 1);
        kept.insert("b", 2);
        // Asked for again, "a" is the newer of the two.
        assert_eq!(kept.get("a"), Some(&mut 1));
        kept.insert("c", 3);
        assert_eq!(kept.get("b"), None);
        assert_eq!(kept.get("a"), Some(&mut 1));
        assert_eq!(kept.get("c"), Some(&mut 3));
    }

    #[test]
    fn what_is_kept_already_takes_no_room() {
        let mut kept: Kept<&str, i32, 2> = Kept::new();
        kept.insert("a", 1);
        kept.insert("b", 2);
        kept.insert("a", 10);
        *kept.get_or_insert_with("b", || 0) += 1;
        assert_eq!(kept.get("a"), Some(&mut 10));
        assert_eq!(kept.get("b"), Some(&mut 3));
        assert_eq!(*kept.get_or_insert_with("c", || 7), 7);
        assert_eq!(kept.get("a"), None);
    }
}
