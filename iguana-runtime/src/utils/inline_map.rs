use std::{array, hash::Hash, iter};

use crate::arena::{Arena, ArenaMap, ArenaMapIter};

/// Initial capacity of the map inside `Multiple`. Hashbrown sizes the table by
/// rounding up to a power of two at the 7/8 load factor, so 7 lands at the
/// 8-bucket size class (room for 7 entries before rehash). 8 would jump to 16
/// buckets and double the memory footprint.
const MULTIPLE_CAPACITY: usize = 7;

/// An insertion-only map that holds one entry inline and the rest in an
/// arena. Two entries are stored in an array in the arena, and from the third
/// on, all entries are in a `HashMap` in the arena.
///
/// The arena variants hold only a pointer, so the enum stays as small as
/// possible. Spilled entries live in the arena and free all at once, not one
/// drop each. The arena does not run destructors, so keys and values must be
/// `Copy`.
///
/// This is not a general-purpose map. The implementation is designed for the
/// GLL parser, which inserts a key only after a lookup for that key has failed,
/// so a key is never inserted twice. The behavior of the map when inserting a
/// key that is already present is not specified.
#[derive(Debug, Default)]
pub enum InlineMap<'arena, K: Copy + Eq + Hash, V: Copy> {
    #[default]
    Empty,
    Single((K, V)),
    Pair(&'arena [(K, V); 2]),
    Multiple(&'arena mut ArenaMap<'arena, K, V>),
}

impl<'arena, K: Copy + Eq + Hash, V: Copy> InlineMap<'arena, K, V> {
    /// Inserts `(key, value)`. Allocates the pair from `arena` for the second
    /// entry and the table for the third. `key` must be absent (see the type
    /// documentation).
    pub fn insert(&mut self, key: K, value: V, arena: &'arena Arena) {
        match self {
            InlineMap::Empty => *self = InlineMap::Single((key, value)),
            InlineMap::Single(first) => {
                *self = InlineMap::Pair(arena.alloc([*first, (key, value)]));
            }
            InlineMap::Pair(pair) => {
                let mut map = arena.map_with_capacity(MULTIPLE_CAPACITY);
                for (k, v) in pair.iter().copied() {
                    map.insert(k, v);
                }
                map.insert(key, value);
                *self = InlineMap::Multiple(arena.alloc(map));
            }
            InlineMap::Multiple(map) => {
                map.insert(key, value);
            }
        }
    }

    pub fn get(&self, key: &K) -> Option<&V> {
        match self {
            InlineMap::Empty => None,
            InlineMap::Single((k, v)) => (k == key).then_some(v),
            InlineMap::Pair([(k0, v0), (k1, v1)]) => {
                if k0 == key {
                    Some(v0)
                } else if k1 == key {
                    Some(v1)
                } else {
                    None
                }
            }
            InlineMap::Multiple(map) => map.get(key),
        }
    }

    pub fn len(&self) -> usize {
        match self {
            InlineMap::Empty => 0,
            InlineMap::Single(_) => 1,
            InlineMap::Pair(_) => 2,
            InlineMap::Multiple(map) => map.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn iter(&self) -> Iter<'_, K, V> {
        self.into_iter()
    }
}

pub enum Iter<'a, K, V> {
    Empty(iter::Empty<(&'a K, &'a V)>),
    Single(iter::Once<(&'a K, &'a V)>),
    Pair(array::IntoIter<(&'a K, &'a V), 2>),
    Multiple(ArenaMapIter<'a, K, V>),
}

impl<'a, K, V> Iterator for Iter<'a, K, V> {
    type Item = (&'a K, &'a V);

    fn next(&mut self) -> Option<Self::Item> {
        match self {
            Iter::Empty(empty) => empty.next(),
            Iter::Single(once) => once.next(),
            Iter::Pair(iter) => iter.next(),
            Iter::Multiple(iter) => iter.next(),
        }
    }
}

impl<'a, 'arena, K: Copy + Eq + Hash, V: Copy> IntoIterator for &'a InlineMap<'arena, K, V> {
    type Item = (&'a K, &'a V);
    type IntoIter = Iter<'a, K, V>;

    fn into_iter(self) -> Self::IntoIter {
        match self {
            InlineMap::Empty => Iter::Empty(iter::empty()),
            InlineMap::Single(x) => Iter::Single(iter::once((&x.0, &x.1))),
            InlineMap::Pair([a, b]) => Iter::Pair([(&a.0, &a.1), (&b.0, &b.1)].into_iter()),
            InlineMap::Multiple(map) => Iter::Multiple(map.iter()),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use crate::arena::Arena;

    use crate::utils::inline_map::InlineMap;

    #[test]
    fn test_default() {
        let l: InlineMap<usize, usize> = InlineMap::default();
        assert_eq!(l.len(), 0);
    }

    #[test]
    fn test_add_to_empty() {
        let arena = Arena::new();
        let mut map = InlineMap::default();
        map.insert(1, 2, &arena);
        assert_eq!(map.len(), 1);
        let elements: Vec<(&usize, &usize)> = map.into_iter().collect();
        assert_eq!(elements, vec![(&1, &2)]);
    }

    #[test]
    fn test_grows_through_pair() {
        let arena = Arena::new();
        let mut map: InlineMap<usize, usize> = InlineMap::default();
        map.insert(1, 10, &arena);
        assert!(matches!(map, InlineMap::Single(_)));
        map.insert(2, 20, &arena);
        assert!(matches!(map, InlineMap::Pair(_)));
        let pair: Vec<(&usize, &usize)> = map.iter().collect();
        assert_eq!(pair, vec![(&1, &10), (&2, &20)]);
        map.insert(3, 30, &arena);
        assert!(matches!(map, InlineMap::Multiple(_)));
        let collected: HashMap<&usize, &usize> = map.iter().collect();
        assert_eq!(collected, HashMap::from([(&1, &10), (&2, &20), (&3, &30)]));
    }

    #[test]
    fn test_add_to_single() {
        let arena = Arena::new();
        let mut l = InlineMap::Single((1, 2));
        l.insert(2, 3, &arena);
        l.insert(3, 4, &arena);
        l.insert(4, 5, &arena);
        l.insert(5, 6, &arena);
        assert_eq!(l.len(), 5);
        let elements: HashMap<&usize, &usize> = l.into_iter().collect();
        assert_eq!(
            elements,
            HashMap::from([(&1, &2), (&2, &3), (&3, &4), (&4, &5), (&5, &6)])
        );
    }
}
