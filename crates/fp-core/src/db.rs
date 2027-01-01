/// Item 12: in-memory index `hash -> [(song_id, anchor_frame)]`.
/// Entries accumulate — identical hashes from different songs/times are
/// collisions to keep, not overwrites (matching sorts them out later).
#[derive(Default)]
pub struct FingerprintDb {
    index: std::collections::HashMap<u64, Vec<(u32, u32)>>,
}

impl FingerprintDb {
    pub fn new() -> Self {
        Self::default()
    }

    /// Index one song's fingerprints under its id.
    pub fn add_song(&mut self, song_id: u32, song_fingerprints: &[(u64, u32)]) {
        for &(hash, anchor_frame) in song_fingerprints {
            self.add_posting(hash, song_id, anchor_frame);
        }
    }

    /// Append one `(song_id, anchor_frame)` posting for a hash
    /// (used when loading a persisted index back into memory).
    pub fn add_posting(&mut self, hash: u64, song_id: u32, anchor_frame: u32) {
        self.index
            .entry(hash)
            .or_default()
            .push((song_id, anchor_frame));
    }

    /// All `(song_id, anchor_frame)` hits for a hash (empty if unknown).
    pub fn lookup(&self, hash: u64) -> &[(u32, u32)] {
        self.index.get(&hash).map(Vec::as_slice).unwrap_or(&[])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fingerprints::pack_hash;
    #[test]
    fn db_keeps_collisions_across_songs_and_times() {
        let h = pack_hash(41, 100, 2);
        let mut db = FingerprintDb::new();
        db.add_song(1, &[(h, 10), (h, 20)]);
        db.add_song(2, &[(h, 5)]);
        assert_eq!(db.lookup(h), [(1, 10), (1, 20), (2, 5)]);
        assert!(db.lookup(pack_hash(1, 2, 3)).is_empty());
    }
}
