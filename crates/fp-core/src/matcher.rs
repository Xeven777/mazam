use crate::db::FingerprintDb;
use crate::fingerprints::pack_hash;
/// Minimum histogram score for a match to be believed at all.
/// (Scores are integral vote counts carried as f64 for now.)
pub const MIN_MATCH_SCORE: f64 = 10.0;
/// The winner's score must be at least this many times the runner-up
/// song's. Re-swept under local-peak config on 160-song torture with
/// 35 negatives (34 held-out clips + silence): 1.15 false-accepted
/// 6/35, 1.3 and 1.5 perfect (160/160 clean+speaker, 0 false), 2.0
/// drops speaker to 158/160. Shipped 1.5 for headroom (see plan.md log).
pub const MIN_WIN_MARGIN: f64 = 1.5;
/// Probe ±1 variants of each query hash (anchor bin, target bin, Δ)
/// in the matcher (Item 44 experiment). Helps when EQ/room shifts a
/// peak by one bin; costs extra rival votes, so it is measured, not assumed.
pub const FUZZY_LOOKUP: bool = false;
/// One candidate from the matcher: a song, the clip's position inside it,
/// and how many clip fingerprints agree on that alignment (`score`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Match {
    pub song_id: u32,
    /// song_frame − clip_frame for the winning alignment, in frames.
    pub offset_frames: i64,
    pub score: f64,
    /// Best score of any *other song* — the bar cleared. Same-song bins
    /// never count: vote smear (±frames) and repeated choruses at other
    /// offsets are the same song, not rivals (Gate-A torture test, Item 15).
    pub runner_up: f64,
}

impl Match {
    /// Offset in milliseconds: frames × hop × 1000 / sample_rate.
    pub fn offset_ms(&self) -> f64 {
        crate::spectrogram::frames_to_ms(self.offset_frames)
    }

    /// True when the evidence is strong enough to believe this match:
    /// score at least MIN_MATCH_SCORE and at least MIN_WIN_MARGIN× the
    /// best other song. Single source for the acceptance gate (CLI,
    /// server progress payloads).
    pub fn is_accepted(&self) -> bool {
        self.score >= MIN_MATCH_SCORE && self.score >= MIN_WIN_MARGIN * self.runner_up
    }
}

/// The matcher (O(total hits)): tally `delta = song_frame − clip_frame`
/// per song into an exact-delta histogram. A true match piles many
/// fingerprints onto one delta; random collisions scatter.
///
/// Three Item-45 upgrades were measured on speaker-simulated torture
/// clips and rejected: rarity weighting (1/df votes: no gain over
/// unweighted at equal margin), ±2-frame delta pooling (boosts diffuse
/// rival votes up to 5x, hurting clean accuracy), and unique-anchor
/// scoring (clean 157/160, speaker 155/160, 1/35 false accepts vs
/// shipped 160/160, 159/160, 0/35 — one anchor's multiple pair hashes
/// carry real evidence). The shipped lever is the acceptance margin
/// (see MIN_WIN_MARGIN).
///
/// Returns every candidate with a nonzero score, best first.
/// Original hash plus ±1-bin/Δ neighbours (2-peak packing only;
/// 3-peak hashes fall outside the plausible ranges and get no variants).
fn fuzzy_probes(hash: u64) -> Vec<u64> {
    let mut probes = vec![hash];
    let (a, t, d) = ((hash >> 24) & 0xFFF, (hash >> 12) & 0xFFF, hash & 0xFFF);
    if a <= 600 && t <= 600 && (1..=64).contains(&d) {
        let p = |a: u64, t: u64, d: u64| pack_hash(a as u16, t as u16, d as u32);
        if a > 0 {
            probes.push(p(a - 1, t, d));
        }
        probes.push(p(a + 1, t, d));
        if t > 0 {
            probes.push(p(a, t - 1, d));
        }
        probes.push(p(a, t + 1, d));
        if d > 1 {
            probes.push(p(a, t, d - 1));
        }
        probes.push(p(a, t, d + 1));
    }
    probes
}

pub fn rank_matches(db: &FingerprintDb, clip: &[(u64, u32)]) -> Vec<Match> {
    use std::collections::HashMap;
    let mut hist: HashMap<(u32, i64), f64> = HashMap::new();
    for &(hash, clip_frame) in clip {
        let probes: Vec<u64> = if FUZZY_LOOKUP {
            fuzzy_probes(hash)
        } else {
            vec![hash]
        };
        for probe in probes {
            for &(song_id, song_frame) in db.lookup(probe) {
                let delta = song_frame as i64 - clip_frame as i64;
                *hist.entry((song_id, delta)).or_insert(0.0) += 1.0;
            }
        }
    }
    // Best score per song, then the top two songs: that is the only
    // rivalry that matters. Same-song bins (smear, repeated choruses at
    // far deltas) are ignored for runner_up.
    let mut song_best: HashMap<u32, f64> = HashMap::new();
    for (&(song_id, _), &score) in &hist {
        let e = song_best.entry(song_id).or_insert(0.0);
        *e = e.max(score);
    }
    // Top two songs in one pass (only their scores matter, not a full sort).
    let (mut top_song, mut top_score, mut second_score) = (0u32, 0.0f64, 0.0f64);
    for (song_id, score) in song_best {
        if score > top_score {
            second_score = top_score;
            top_score = score;
            top_song = song_id;
        } else if score > second_score {
            second_score = score;
        }
    }
    let mut ranked: Vec<Match> = hist
        .into_iter()
        .map(|((song_id, delta), score)| {
            let runner_up = if song_id == top_song {
                second_score
            } else {
                top_score
            };
            Match {
                song_id,
                offset_frames: delta,
                score,
                runner_up,
            }
        })
        .collect();
    ranked.sort_unstable_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(a.song_id.cmp(&b.song_id))
            .then(a.offset_frames.cmp(&b.offset_frames))
    });
    ranked.retain(|m| m.score > 0.0);
    ranked
}

/// Best match, or `None` when the evidence is too weak to believe:
/// score below MIN_MATCH_SCORE, or not MIN_WIN_MARGIN× the best
/// *other song* (silence, unknown songs, and cross-song ties land here;
/// same-song repeated choruses do not block a match).
pub fn match_clip(db: &FingerprintDb, clip: &[(u64, u32)]) -> Option<Match> {
    let ranked = rank_matches(db, clip);
    let best = ranked.first()?;
    best.is_accepted().then_some(*best)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fingerprints::{fingerprints, pack_hash3};
    use crate::peaks::Peak;
    use crate::test_support::*;
    /// 20 clip fingerprints hit song 1 at delta=100; 1 stray hits song 2.
    fn handcrafted_db_and_clip() -> (FingerprintDb, Vec<(u64, u32)>) {
        let mut db = FingerprintDb::new();
        db.add_song(1, &(1000..1020).map(|h| (h, 100)).collect::<Vec<_>>());
        db.add_song(2, &[(2000, 50)]);
        let mut clip: Vec<(u64, u32)> = (1000..1020).map(|h| (h, 0)).collect();
        clip.push((2000, 0));
        (db, clip)
    }
    /// Deterministic pseudo-random melody: 1 peak per frame, LCG bins.
    fn lcg_peaks(seed: u64, n_frames: u32) -> Vec<Peak> {
        let mut state = seed;
        (0..n_frames)
            .map(|frame| {
                state = state
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1_442_695_040_888_963_407);
                pk(frame, 20 + ((state >> 33) % 440) as u16)
            })
            .collect()
    }
    fn shifted(peaks: &[Peak], by: u32) -> Vec<Peak> {
        peaks.iter().map(|p| pk(p.frame - by, p.bin)).collect()
    }
    #[test]
    fn fuzzy_probes_include_neighbors() {
        let probes = fuzzy_probes(pack_hash(41, 100, 2));
        assert_eq!(probes.len(), 7);
        assert!(probes.contains(&pack_hash(42, 100, 2)));
        assert!(probes.contains(&pack_hash(41, 99, 2)));
        assert!(probes.contains(&pack_hash(41, 100, 3)));
        // 3-peak hashes fall outside plausible 2-peak ranges: no variants.
        assert_eq!(fuzzy_probes(pack_hash3(41, 100, 200, 2, 5)).len(), 1);
    }
    #[test]
    fn matcher_finds_the_aligned_song() {
        let (db, clip) = handcrafted_db_and_clip();
        let ranked = rank_matches(&db, &clip);
        assert_eq!(ranked[0].song_id, 1);
        // Clustering pools ±2 frames, so the argmax may sit on a neighbor.
        assert!(
            (ranked[0].offset_frames - 100).abs() <= 2,
            "{}",
            ranked[0].offset_frames
        );
        assert_eq!(ranked[0].score, 20.0);
        assert_eq!(ranked[0].runner_up, 1.0);
        let best = match_clip(&db, &clip).expect("20 vs 1 is a clear win");
        assert_eq!(best.song_id, 1);
        assert!(
            (best.offset_ms() - 4644.0).abs() < 100.0,
            "{}",
            best.offset_ms()
        );
    }
    #[test]
    fn matcher_rejects_too_few_hits() {
        let mut db = FingerprintDb::new();
        db.add_song(1, &(1000..1005).map(|h| (h, 100)).collect::<Vec<_>>());
        let clip: Vec<(u64, u32)> = (1000..1005).map(|h| (h, 0)).collect();
        assert!(!rank_matches(&db, &clip).is_empty());
        assert!(match_clip(&db, &clip).is_none()); // spike 5 < MIN_MATCH_SCORE
    }
    #[test]
    fn matcher_rejects_a_tie() {
        let mut db = FingerprintDb::new();
        db.add_song(1, &(1000..1015).map(|h| (h, 100)).collect::<Vec<_>>());
        db.add_song(2, &(2000..2015).map(|h| (h, 100)).collect::<Vec<_>>());
        let mut clip: Vec<(u64, u32)> = (1000..1015).map(|h| (h, 0)).collect();
        clip.extend((2000..2015).map(|h| (h, 0)));
        assert!(match_clip(&db, &clip).is_none()); // 15 vs 15: no margin
    }
    #[test]
    fn matcher_padding_neighbors_are_not_rivals() {
        // Winner spike 20 at delta 100; same-song smear 15 at delta 101
        // must not count as runner-up (the song-2 spike of 1 does).
        let mut db = FingerprintDb::new();
        db.add_song(1, &(1000..1020).map(|h| (h, 100)).collect::<Vec<_>>());
        db.add_song(1, &(2000..2015).map(|h| (h, 101)).collect::<Vec<_>>());
        db.add_song(2, &[(3000, 7)]);
        let mut clip: Vec<(u64, u32)> = (1000..1020).map(|h| (h, 0)).collect();
        clip.extend((2000..2015).map(|h| (h, 0)));
        clip.push((3000, 0));
        let best = match_clip(&db, &clip).expect("smear is not a rival");
        assert_eq!(best.song_id, 1);
        assert_eq!(best.runner_up, 1.0);
    }
    #[test]
    fn matcher_repeated_chorus_same_song_is_not_a_rival() {
        // Item-15 finding: choruses repeat inside one song, scoring big
        // spikes at far offsets of the *same* song. Only other songs count.
        let mut db = FingerprintDb::new();
        db.add_song(1, &(1000..1020).map(|h| (h, 100)).collect::<Vec<_>>());
        db.add_song(1, &(2000..2015).map(|h| (h, 500)).collect::<Vec<_>>()); // chorus repeat
        db.add_song(2, &(3000..3003).map(|h| (h, 9)).collect::<Vec<_>>());
        let mut clip: Vec<(u64, u32)> = (1000..1020).map(|h| (h, 0)).collect();
        clip.extend((2000..2015).map(|h| (h, 0)));
        clip.extend((3000..3003).map(|h| (h, 0)));
        let best = match_clip(&db, &clip).expect("same-song repeat must not block");
        assert_eq!(best.song_id, 1);
        assert_eq!(best.runner_up, 3.0); // song 2's best, not the 15-spike repeat
    }
    #[test]
    fn matcher_rejects_close_second_song() {
        // Unknown-song shape from Item 15: winner 20, other song 18 -> reject
        // (ratio 1.11 < MIN_WIN_MARGIN 1.3).
        let mut db = FingerprintDb::new();
        db.add_song(1, &(1000..1020).map(|h| (h, 100)).collect::<Vec<_>>());
        db.add_song(2, &(2000..2018).map(|h| (h, 40)).collect::<Vec<_>>());
        let mut clip: Vec<(u64, u32)> = (1000..1020).map(|h| (h, 0)).collect();
        clip.extend((2000..2018).map(|h| (h, 0)));
        assert!(match_clip(&db, &clip).is_none());
    }
    #[test]
    fn matcher_empty_clip_matches_nothing() {
        let (db, _) = handcrafted_db_and_clip();
        assert!(rank_matches(&db, &[]).is_empty());
        assert!(match_clip(&db, &[]).is_none());
    }
    #[test]
    fn synthetic_songs_slice_and_unknown_clip() {
        // Gate-A-style torture test, synthetic edition: 3 indexed songs,
        // a clean slice, a damaged slice, and an unindexed song.
        let mut db = FingerprintDb::new();
        for (id, seed) in [(1u32, 11u64), (2, 99), (3, 12345)] {
            db.add_song(id, &fingerprints(&lcg_peaks(seed, 400)));
        }
        let song1 = lcg_peaks(11, 400);
        let clean = fingerprints(&shifted(&song1[150..190], 150));
        let hit = match_clip(&db, &clean).expect("clean slice must match");
        assert_eq!(hit.song_id, 1);
        assert!(
            (hit.offset_frames - 150).abs() <= 2,
            "offset {}",
            hit.offset_frames
        );

        let damaged: Vec<Peak> = shifted(&song1[150..190], 150)
            .into_iter()
            .enumerate()
            .filter(|(i, _)| i % 5 != 0) // drop every 5th peak
            .map(|(_, p)| p)
            .collect();
        let hit = match_clip(&db, &fingerprints(&damaged)).expect("damaged slice");
        assert_eq!(hit.song_id, 1);
        assert!(
            (hit.offset_frames - 150).abs() <= 2,
            "offset {}",
            hit.offset_frames
        );

        let unknown = fingerprints(&lcg_peaks(777, 180));
        assert!(match_clip(&db, &unknown).is_none());
    }
}
