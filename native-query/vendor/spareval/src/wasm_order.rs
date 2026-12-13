// Erden: the order in which the Node.js CLI's npm oxigraph build (wasm32-unknown-unknown, Rust 1.96.0, whose std
// HashMap is hashbrown 0.16.1) iterates the FxHashMap and FxHashSet whose iteration order reaches answers: the groups
// of GROUP BY, the nodes of a transitive closure, and the graphs of a zero-length path. Both builds hash with
// rustc-hash 2.1.2's FxHasher, which is not the same function on a 32-bit target (a 32-bit state and multiplier, and
// `usize` length prefixes and enum discriminants of 4 bytes), and hashbrown places entries by those hashes with
// 8-byte control groups on wasm32 (its generic implementation) but 16-byte ones with SSE2. So the native build keeps
// its own maps for lookups and replays every growth and insertion on a model of the wasm32 table, whose iteration
// order (ascending bucket index) is the order the WebAssembly build answers in.

use std::hash::{Hash, Hasher};

/// rustc-hash 2.1.2's `FxHasher` as it computes on a 32-bit target.
pub struct Fx32Hasher {
    hash: u32,
}

const K: u32 = 0x93d7_65dd;
const SEED1: u64 = 0x243f_6a88_85a3_08d3;
const SEED2: u64 = 0x1319_8a2e_0370_7344;
const PREVENT_TRIVIAL_ZERO_COLLAPSE: u64 = 0xa409_3822_299f_31d0;

impl Fx32Hasher {
    fn add_to_hash(&mut self, i: u32) {
        self.hash = self.hash.wrapping_add(i).wrapping_mul(K);
    }
}

/// `multiply_mix` without 128-bit multiplication (wasm32 without `wide-arithmetic`).
fn multiply_mix(x: u64, y: u64) -> u64 {
    let lx = x as u32;
    let ly = y as u32;
    let hx = (x >> 32) as u32;
    let hy = (y >> 32) as u32;
    let afull = u64::from(lx).wrapping_mul(u64::from(hy));
    let bfull = u64::from(hx).wrapping_mul(u64::from(ly));
    afull ^ bfull.rotate_right(32)
}

fn le64(bytes: &[u8]) -> u64 {
    let mut word = [0; 8];
    word.copy_from_slice(&bytes[..8]);
    u64::from_le_bytes(word)
}

fn le32(bytes: &[u8]) -> u64 {
    let mut word = [0; 4];
    word.copy_from_slice(&bytes[..4]);
    u64::from(u32::from_le_bytes(word))
}

/// rustc-hash 2.1.2's `hash_bytes`.
fn hash_bytes(bytes: &[u8]) -> u64 {
    let len = bytes.len();
    let mut s0 = SEED1;
    let mut s1 = SEED2;
    if len <= 16 {
        if len >= 8 {
            s0 ^= le64(bytes);
            s1 ^= le64(&bytes[len - 8..]);
        } else if len >= 4 {
            s0 ^= le32(bytes);
            s1 ^= le32(&bytes[len - 4..]);
        } else if len > 0 {
            let lo = bytes[0];
            let mid = bytes[len / 2];
            let hi = bytes[len - 1];
            s0 ^= u64::from(lo);
            s1 ^= (u64::from(hi) << 8) | u64::from(mid);
        }
    } else {
        let mut bulk = &bytes[..(len - 1)];
        while bulk.len() >= 16 {
            let x = le64(bulk);
            let y = le64(&bulk[8..]);
            let t = multiply_mix(s0 ^ x, PREVENT_TRIVIAL_ZERO_COLLAPSE ^ y);
            s0 = s1;
            s1 = t;
            bulk = &bulk[16..];
        }
        let suffix = &bytes[len - 16..];
        s0 ^= le64(suffix);
        s1 ^= le64(&suffix[8..]);
    }
    multiply_mix(s0, s1) ^ (len as u64)
}

impl Hasher for Fx32Hasher {
    fn write(&mut self, bytes: &[u8]) {
        self.write_u64(hash_bytes(bytes));
    }

    fn write_u8(&mut self, i: u8) {
        self.add_to_hash(u32::from(i));
    }

    fn write_u16(&mut self, i: u16) {
        self.add_to_hash(u32::from(i));
    }

    fn write_u32(&mut self, i: u32) {
        self.add_to_hash(i);
    }

    fn write_u64(&mut self, i: u64) {
        self.add_to_hash(i as u32);
        self.add_to_hash((i >> 32) as u32);
    }

    fn write_u128(&mut self, i: u128) {
        self.add_to_hash(i as u32);
        self.add_to_hash((i >> 32) as u32);
        self.add_to_hash((i >> 64) as u32);
        self.add_to_hash((i >> 96) as u32);
    }

    // A wasm32 `usize`: length prefixes and (through `write_isize`) enum discriminants.
    fn write_usize(&mut self, i: usize) {
        self.add_to_hash(i as u32);
    }

    fn write_isize(&mut self, i: isize) {
        self.write_usize(i as usize);
    }

    fn finish(&self) -> u64 {
        u64::from(self.hash.rotate_left(15))
    }
}

/// The hash the WebAssembly build's FxHashMap or FxHashSet computes for `value`.
pub fn wasm32_hash<T: Hash + ?Sized>(value: &T) -> u64 {
    let mut hasher = Fx32Hasher { hash: 0 };
    value.hash(&mut hasher);
    hasher.finish()
}

/// hashbrown's group width with its generic implementation on wasm32 (a `u64` word).
const WIDTH: usize = 8;
const EMPTY: u8 = 0xff;

/// A model of a wasm32 hashbrown 0.16.1 table that is only ever inserted into: where each entry sits, not what it
/// holds. Entries are numbered in insertion order. Every table modelled here holds entries of more than one byte on
/// wasm32, so the small-table minimum capacity is 3.
#[derive(Default)]
pub struct WasmTable {
    /// Control bytes: `buckets + WIDTH` of them, the last WIDTH mirroring the first, as hashbrown keeps them.
    ctrl: Vec<u8>,
    /// For each bucket, the entry number in it and its hash.
    slots: Vec<Option<(usize, u64)>>,
    items: usize,
    growth_left: usize,
}

fn h1(hash: u64) -> usize {
    // A wasm32 `usize` holds the low 32 bits.
    (hash as u32) as usize
}

fn h2(hash: u64) -> u8 {
    // `Tag::full`: the top 7 bits of a 4-byte hash (MIN_HASH_LEN is 4 on wasm32).
    ((hash >> (4 * 8 - 7)) & 0x7f) as u8
}

fn bucket_mask_to_capacity(bucket_mask: usize) -> usize {
    if bucket_mask < 8 {
        bucket_mask
    } else {
        ((bucket_mask + 1) / 8) * 7
    }
}

fn capacity_to_buckets(cap: usize) -> usize {
    if cap < 15 {
        let cap = cap.max(3);
        if cap < 4 {
            4
        } else if cap < 8 {
            8
        } else {
            16
        }
    } else {
        (cap * 8 / 7).next_power_of_two()
    }
}

impl WasmTable {
    fn buckets(&self) -> usize {
        self.slots.len()
    }

    fn bucket_mask(&self) -> usize {
        self.slots.len().saturating_sub(1)
    }

    fn with_buckets(buckets: usize) -> Self {
        Self {
            ctrl: vec![EMPTY; buckets + WIDTH],
            slots: vec![None; buckets],
            items: 0,
            growth_left: bucket_mask_to_capacity(buckets - 1),
        }
    }

    /// The first empty bucket of the 8 control bytes at `pos`, as `match_empty_or_deleted().lowest_set_bit()`.
    fn first_empty_in_group(&self, pos: usize) -> Option<usize> {
        // An unallocated table reads its static group of EMPTY bytes.
        if self.ctrl.is_empty() {
            return Some(0);
        }
        (0..WIDTH).find(|bit| self.ctrl[pos + bit] & 0x80 != 0)
    }

    /// `find_insert_index`: the triangular probe from `h1`, then `fix_insert_index` for tables under a group.
    fn find_insert_index(&self, hash: u64) -> usize {
        let mask = self.bucket_mask();
        let mut pos = h1(hash) & mask;
        let mut stride = 0;
        loop {
            if let Some(bit) = self.first_empty_in_group(pos) {
                let index = (pos + bit) & mask;
                if self.slots[index].is_some() {
                    // Only for tables smaller than a group: the trailing EMPTY bytes matched.
                    return self.first_empty_in_group(0).map_or(0, |bit| bit);
                }
                return index;
            }
            stride += WIDTH;
            pos += stride;
            pos &= mask;
        }
    }

    /// `set_ctrl`: the byte and its mirror.
    fn set_ctrl(&mut self, index: usize, tag: u8) {
        let mask = self.bucket_mask();
        let mirror = (index.wrapping_sub(WIDTH) & mask) + WIDTH;
        self.ctrl[index] = tag;
        self.ctrl[mirror] = tag;
    }

    fn place(&mut self, entry: usize, hash: u64) {
        let index = self.find_insert_index(hash);
        // Every slot found is EMPTY (nothing is ever removed), so the growth budget shrinks.
        self.growth_left -= 1;
        self.set_ctrl(index, h2(hash));
        self.slots[index] = Some((entry, hash));
        self.items += 1;
    }

    /// `reserve(additional)`: grows (`reserve_rehash` then `resize`) when the budget is short. Nothing is deleted,
    /// so a rehash in place never applies.
    pub fn reserve(&mut self, additional: usize) {
        if additional <= self.growth_left {
            return;
        }
        let new_items = self.items + additional;
        let full_capacity = if self.slots.is_empty() {
            0
        } else {
            bucket_mask_to_capacity(self.bucket_mask())
        };
        let capacity = new_items.max(full_capacity + 1);
        let mut table = Self::with_buckets(capacity_to_buckets(capacity));
        // `resize_inner` moves the entries in ascending bucket order.
        for (entry, hash) in self.slots.iter().flatten().copied() {
            table.place(entry, hash);
        }
        *self = table;
    }

    /// Inserts entry number `self.len()`, whose key is new, after the caller has replayed the `reserve` the std
    /// call makes (`HashMap::entry` reserves 1 for a vacant key, `HashSet::insert` reserves 1 for any key).
    pub fn insert_new(&mut self, hash: u64) {
        let entry = self.items;
        if self.buckets() == 0 {
            self.reserve(1);
        }
        self.place(entry, hash);
    }

    /// The entry numbers in iteration order.
    pub fn order(&self) -> Vec<usize> {
        self.slots.iter().flatten().map(|(entry, _)| *entry).collect()
    }
}

/// An FxHashSet in which the WebAssembly build's iteration order is kept beside the native set.
pub struct OrderedSet<T> {
    lookup: rustc_hash::FxHashMap<T, usize>,
    values: Vec<T>,
    table: WasmTable,
}

impl<T: Hash + Eq + Clone> OrderedSet<T> {
    /// `iter.collect::<FxHashSet<_>>()` for an iterator whose size hint's lower bound is `lower`: `extend` reserves
    /// it first (the set is empty), then each value is inserted.
    pub fn collect(iter: impl IntoIterator<Item = T>, lower: usize) -> Self {
        let mut set = Self {
            lookup: rustc_hash::FxHashMap::default(),
            values: Vec::new(),
            table: WasmTable::default(),
        };
        set.table.reserve(lower);
        for value in iter {
            set.insert(value);
        }
        set
    }

    /// `HashSet::insert`: hashbrown reserves one slot before it looks the value up.
    pub fn insert(&mut self, value: T) -> bool {
        self.table.reserve(1);
        if self.lookup.contains_key(&value) {
            return false;
        }
        self.table.insert_new(wasm32_hash(&value));
        self.lookup.insert(value.clone(), self.values.len());
        self.values.push(value);
        true
    }

    /// The values in the WebAssembly build's iteration order.
    pub fn into_wasm_order(self) -> impl Iterator<Item = T> {
        let mut values = self.values.into_iter().map(Some).collect::<Vec<_>>();
        self.table
            .order()
            .into_iter()
            .filter_map(move |entry| values[entry].take())
    }
}
