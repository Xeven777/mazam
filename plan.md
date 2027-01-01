Here is the complete parity map and interactive milestone tracker combining **every single step** from Chigozirim's original video (**[I Recreated Shazam's Algorithm from Scratch](http://www.youtube.com/watch?v=a0CVCcb0RJM)**) with our **Rust + React** architecture, optimizations, and extra features—updated for current late-2026 releases (including **Tokio `1.55.0`**, **`redb 5.0.1`**, **`rubato 5.1.1`**, **`symphonia 0.6.1`**, and Spotify's 2026 Web API changes).

### Complete Feature Parity Map (Original Video vs. Our Build)

| Original Video Step      | What the Video Did                                                                    | Our Upgraded & Optimized Version                                                                                                                              |
| ------------------------ | ------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **Algorithm Core**       | Go, no algorithm libs; audio decoding helpers only                                    | Shared pure-Rust `fp-core` crate (reusable in CLI, Axum server, and browser WASM)                                                                             |
| **Fn 1: Spectrogram**    | Downsample, 20 Hz–5 kHz band limit, sliding window, Hamming taper, FFT                | `symphonia 0.6.1` + `rubato 5.1.1` to 11,025 Hz mono, zero-alloc scratch buffers, real-to-complex `realfft 3.5.1` (~2× less FFT work)                         |
| **Fn 2: Peaks**          | 6 log frequency bands (countering bass boost below 500 Hz), dynamic average threshold | **Shipped (Item 44): local-contrast 2D peaks — stand-out notes (floor 161 Hz, contrast ≥ 1.3) add to the 6-band design; band-argmax mode retained in code as `peaks_band` fallback**                                                                     |
| **Fn 3: Hashing**        | Anchor + 5 target peaks, 32-bit packed hash, `hash -> [(timestamp, song_id)]`         | **`u64` packed hash** (eliminates bin-overflow bugs above 511), toggleable 2-peak / 3-peak hashing, compact 8-byte `(u32, u32)` entries                       |
| **Frontend & Transport** | React + WebSockets                                                                    | React `19.3.1` + Vite `8.4.2` + Tailwind CSS `4.3.5` + binary WebSocket frames (no Base64 overhead)                                                           |
| **Uploading Songs**      | Spotify API metadata → YouTube search & download → song DB + fingerprint DB           | Primary: local folder / direct audio / podcast ingestion; optional Spotify (`GET /tracks/{id}`, `GET /playlists/{id}/items` per 2026 API) & YouTube ID lookup |
| **Recognizing Clips**    | Mic or computer audio → Base64 encode → decode & fingerprint on server                | Mic + tab/system audio, **progressive ~500 ms rolling chunks** (later offloaded to client WASM `AudioWorklet`)                                                |
| **Time Coherence**       | Successive anchor-pair diff within 100 ms tolerance → sort descending                 | **$O(n)$ offset histogram** (`song_frame - clip_frame`) + peak-to-mean/runner-up ratio for true **`"No match"` rejection**                                    |
| **Displaying Matches**   | Top metadata + earliest timestamp + YouTube iframe seeked to match                    | Timestamp-seeked local player or optional YouTube iframe + **LRCLIB live synced lyrics** + **Engine X-Ray** canvas                                            |
| **Demo & Repo**          | Separate demo video (copyright workaround) + GitHub repo                              | Royalty-free live demo + automated noise/latency benchmark report + clean monorepo                                                                            |

---

### Checklist

# mazam Build Checkpoint (Rust + React)

Parity & build tracker combining every step from Chigozirim's _I Recreated Shazam's Algorithm from Scratch_ (`https://youtu.be/a0CVCcb0RJM`) with the Rust (`fp-core` / `fp-cli` / `fp-server` / `fp-wasm`) + React + WebAssembly architecture.
 
## Milestone Gates

- **Gate A (Items 1–15):** Core algorithm matches and beats the video locally in the CLI.
- **Gate B (Items 16–31):** Full parity + optimizations (persistent storage, progressive binary WS, dual mic/tab audio, exact-offset playback, LRCLIB synced lyrics).
- **Gate C (Items 32–43):** Standout portfolio engine (Engine X-Ray, DJ mix scanner, zero-upload WASM `AudioWorklet`, 3-peak hashing, Constant-Q speed/pitch invariance).

---

## 1. Setup & Audio Pipeline

- [x] **1. Install Rust 1.100.1 stable and create Cargo workspace**
  - `[Video 00:02:59]` `edition = "2024"`, `resolver = "3"` with `crates/fp-core` (lib) and `crates/fp-cli` (bin).
- [x] **2. Keep `fp-core` 100% pure (zero async, FS, or network deps)**
  - Only `realfft 3.5.1` / `rustfft 6.4.1` so the exact same crate compiles cleanly to server + browser WASM.
- [x] **3. Implement multi-format audio decoding with `symphonia 0.6.1`**
  - Decode MP3, FLAC, WAV, AAC, M4A, OGG into mono `f32`; verify sample count matches actual duration.
- [x] **4. Add downsampling + anti-aliasing with `rubato 5.1.1`**
  - `[Video 00:04:55]` Resample to 11,025 Hz mono (covers ~20 Hz to 5.5 kHz core with ~4x less compute). Optional FFmpeg fallback for odd streams.

## 2. Core DSP (Video Fn 1, 2 & 3)

- [x] **5. Fn 1a: Implement overlapping sliding-window framer + Hamming/Hann taper**
  - `[Video 00:03:54]` 1024-sample window (~92.9 ms), 512-sample hop (~46.4 ms). Precompute window weights once to avoid trig inside hot loops.
- [x] **6. Fn 1b: Generate spectrogram using `realfft 3.5.1` with reused scratch buffers**
  - `[Video 00:04:29]` Real-to-complex FFT yields 513 bins (~10.77 Hz/bin). Zero heap allocations per frame. Limit active bins to ~20 Hz–5 kHz.
- [x] **7. Unit-test spectrogram on a synthetic 440 Hz sine wave**
  - Assert peak magnitude lands at bin ~41 and Hann/Hamming taper sharply suppresses side-lobe spectral leakage.
- [x] **8. Fn 2a: Extract loudest peak across 6 logarithmic frequency bands**
  - `[Video 00:05:23]` Bins `4..8`, `8..15`, `15..30`, `30..60`, `60..119`, `119..465` so heavy bass below 500 Hz never drowns out mid/high notes.
- [x] **9. Fn 2b: Apply dynamic average-magnitude threshold filter**
  - `[Video 00:06:04]` Average the 6 band peaks per frame; discard weaker peaks below multiplier (`1.0x–1.2x`) \* avg. Make multiplier tunable.
  - **Superseded (Item 44, shipped):** default Fn2 is now local-contrast 2D peaks (`peaks()` dispatches on `USE_LOCAL_PEAKS`; ≥161 Hz floor, contrast ≥ 1.3). Items 8–9 band-argmax method retained in code as `peaks_band` fallback/A-B baseline — do not treat the 6-band description above as the current algorithm.
- [x] **10. Fn 3a: Implement anchor-to-target zone pairing (5–10 targets per anchor)**
  - `[Video 00:06:52]` Pair each anchor peak with nearby future peaks inside a fixed `delta_t` range (e.g., `1..=64` frames).
- [x] **11. Fn 3b: Pack fingerprints into `u64` keys + compact `(song_id, anchor_frame)` values**
  - `[Video 00:07:17]` Fixes 32-bit bin overflow past 511. Pack `anchor_bin(12) | target_bin(12) | delta_t(12)`, leaving 28 bits for 3-peak/CQT modes.

## 3. Matching Engine & CLI Gate

- [x] **12. Build in-memory collision-safe `HashMap<u64, Vec<(u32, u32)>>`**
  - `[Video 00:07:40]` Append entries when multiple songs share the same hash so collisions are preserved, not overwritten.
- [x] **13. Implement `O(n)` offset histogram matcher (replaces pairwise loop)**
  - `[Video 00:10:13]` Tally `delta = song_frame - clip_frame` per `song_id`. Sort candidates descending by highest spike; verify offset converts cleanly to ms.
- [x] **14. Add false-positive rejection (No Match threshold)**
  - Compute spike prominence (peak count, peak-to-mean ratio, and margin over 2nd-best offset/song) so silence or unknown songs return `None`.
- [x] **15. Pass CLI torture-test gate on 10–20 local tracks**
  - Slice 5s and 10s clips + inject white noise, low-pass filter, silence, and unindexed songs. Proceed only at 100% clean top-1 and 0 false matches.

## 4. Storage & Persistence

- [x] **16. Swap in-memory HashMap for `redb 5.0.1` persistent B+tree**
  - `[Video 00:07:56]` Key: `u64` hash. Value: packed little-endian `[u8; 8]` posting list chunks (zero-copy reads, no SQL row bloat).
- [x] **17. Batch writes + add duplicate-track guard on ingestion**
  - Wrap each song's hashes inside a single write transaction and compute a BLAKE3/SHA-256 file hash so songs are never double-indexed.
- [x] **18. Set up SQLite metadata database via `sqlx 0.9.0`**
  - `[Video 00:09:11]` Store `song_id`, `title`, `artist`, `album`, `duration_ms`, `source_path`, optional `youtube_id`, and indexing mode. Use static `SqlStr` binds.
- [x] **19. Benchmark persistence at 100+ tracks**
  - Record indexing time/song, `redb` bytes/song, RAM usage, and lookup `p95` latency (ms) before wiring HTTP/WS.

## 5. Backend API & Ingestion (Axum)

- [x] **20. Scaffold `crates/fp-server` with Axum 0.8 + Tokio 1.55.0**
  - Use Axum 0.8 `/{id}` route syntax; remember Tokio 1.55.0 `full` no longer enables `parking_lot` automatically.
- [x] **21. Isolate CPU-bound decoding & FFTs in `spawn_blocking`**
  - Wrap `symphonia`, `rubato`, and bulk matching so Tokio async worker threads never stall live WebSockets.
- [x] **22. Implement primary ingestion endpoints (local file / upload / folder scan)**
  - `POST /tracks` and `GET /tracks/{id}`. Emit indexing progress events and extract ID3/Vorbis tags via Symphonia.
- [ ] **23. Optional: Add Spotify metadata import + YouTube ID lookup**
  - `[Video 00:08:42]` Use `GET /tracks/{id}` and `GET /playlists/{id}/items` (not removed `/tracks` endpoint from Feb 2026 update; verify Dec 2026 ownership rules).
- [x] **24. Build progressive binary WebSocket matcher (`WS /match`)**
  - `[Video 00:09:40]` Accept binary PCM or hash frames (drop +33% Base64 bloat) every ~500 ms; accumulate offset histogram live and lock immediately on confidence spike.
- [x] **25. Return ranked candidates + histogram telemetry + earliest matched offset**
  - `[Video 00:10:55]` Stream top-N candidate scores and final payload (metadata, `offset_ms`, confidence, histogram bins) with timeouts & payload size caps.

## 6. React UI, Capture & Playback

- [x] **26. Scaffold React 19.3.1 + Vite 8.4.2 + Tailwind CSS 4.3.5 frontend**
  - `[Video 00:08:06]` Node 20.19+ / 22.12+. Register `@tailwindcss/vite` in `vite.config.ts` and use `@import "tailwindcss";` in CSS.
- [x] **27. Build dual audio capture (Mic + Computer/Tab System Audio)**
  - `[Video 00:09:33]` `getUserMedia` for mic + `getDisplayMedia` audio track for internal playback capture, with clean permission error states.
- [x] **28. Build library upload & ingestion status UI**
  - `[Video 00:08:31]` Drag-and-drop audio files, optional Spotify/URL input, live track count, and indexed hash stats.
- [x] **29. Wire streaming WS client with live Listening -> Locked -> No Match states**
  - Send rolling binary chunks, stop capture automatically once matched (typically 2–4s clean), and handle reconnect/backpressure gracefully.
- [x] **30. Build match results panel with exact-timestamp playback**
  - `[Video 00:11:09]` Sort candidates descending; seek local `<audio>` element OR YouTube iframe (`?start=...`) to the exact matched offset.
- [x] **31. Integrate LRCLIB time-synced lyrics auto-scrolled to match offset**
  - Call `/api/get` (or `/api/v2/search` + `/api/get/{id}`); handle `429 Retry-After` headers and support line-sync plus `hasWordSync` when present.

## 7. Engine X-Ray & Extra Features

- [ ] **32. Build Engine X-Ray: live Spectrogram + Constellation Peaks canvas**
  - Draw rolling spectrogram on HTML5 `<canvas>`/WebGL2 with glowing peak dots and lines connecting active anchor-target pairs.
- [ ] **33. Build Engine X-Ray: Competing Candidates & Offset Histogram Race**
  - Animate live offset histogram spikes and candidate confidence bars updating every 500 ms until the winner breaks out.
- [ ] **34. Add live Noise & Phone-Speaker Stress-Test Lab**
  - Toggle buttons injecting cafe chatter, bandpass phone filtering, compression, or speed shifts into a clip while watching scores react live.
- [ ] **35. Add Offline "Record Now, Match Later" Queue (IndexedDB)**
  - Cache pending clip hashes locally while offline; auto-flush and display match notifications upon reconnect.
- [ ] **37. Add Duplicate & Master-Edit Heatmap Checker**
  - Upload two files and render a time-aligned diagonal match heatmap showing % overlap (spotting radio edits, remasters, spliced intros).

## 8. WASM, Hard Mode & Ship

- [ ] **38. Compile `crates/fp-wasm` with `wasm-bindgen 0.2.130` & `wasm-pack 0.15.2`**
  - Enable static `wasm_simd` (`+simd128`) for `rustfft`/`realfft` and verify bundle stays small with no hidden allocations.
- [ ] **39. Move client fingerprinting into `AudioWorklet` + `SharedArrayBuffer` ring buffer**
  - Configure `COOP: same-origin` + `COEP: require-corp` headers in Vite & prod proxy so zero raw mic PCM leaves the browser.
- [x] **40. Add toggleable 3-peak hashing mode (Olaf-style collision reduction)**
  - Benchmark false-positive reduction and database growth comparing 2-peak vs. 3-peak hashes across your library.
- [ ] **41. Add Constant-Q / Pitch & Speed-Invariant Mode (Panako-style)**
  - Support sped-up ("Nightcore") and pitch-shifted clips (+10% speed / semitone shifts) via log-spaced frequency transform + relative hashing.
- [ ] **42. Optional stretch: Classic DSP vs. Neural Fingerprint benchmark tab**
  - Side-by-side comparison on heavy reverb/clipping using vector search (e.g., `sqlite-vec`) vs. zero-GPU hash lookup.
- [ ] **43. publish architecture README & benchmarks**
  - `[Video 00:11:30]` the demo plays cleanly inline; include accuracy table, latency `p95`, bytes/song, and Engine X-Ray clip.

## 9. Later Fingerprint Improvements (focus only after Gate A)

Items 40–42 already cover 3-peak hashing, Constant-Q pitch/speed invariance, and a neural benchmark tab. Below are only the additions not yet in this plan.

- [x] **44. A/B band count and peak-picking strategy**
  - Compare current 6 log bands vs 8 log bands, and vs optional local 2D peak picking/suppression (Fn 2 row above), on the Gate-A torture set. Measure top-1 accuracy, false matches, peaks/fingerprints per song, and latency; keep only the winner and retune threshold multiplier + `MIN_MATCH_SCORE` if peak/code counts inflate scores.
  - **Outcome (160-song torture incl. Pop folder, `scripts/torture.py --count 160`):** band-floor sweep + local-contrast 2D peaks shipped (see Modification Log). The 8-band variant was not tried — the floor sweep and local picking answered the question with larger effects. Threshold multiplier no longer applies in local mode (contrast threshold instead); `MIN_MATCH_SCORE` kept at 10. Windowed target zone and fuzzy ±1 lookup were measured and rejected (see log).
- [ ] **45. Matcher scoring: rarity weighting, delta clustering, order/drift checks**
  - Weight each vote by how rare the hash is in the database (IDF-style) instead of equal votes; cluster `song_frame - clip_frame` votes within a tolerance instead of the ±1-frame neighbour exception in `rank_matches`.
  - Verify matched anchors arrive in monotonic order and fit a small offset drift (speed-stretch tolerance / fuzzy or log-scaled delta buckets); replace the fixed `score >= 10 && score >= 2 × runner_up` gate with a calibrated log-likelihood/confidence score once labelled torture-test data exists.
  - **Outcome (measured, speaker torture A/B — see Modification Log):** rarity weighting and ±2-frame pooling were implemented, measured, and *not* shipped (rarity: no gain over unweighted at equal margin; pooling boosted diffuse rival votes and hurt clean accuracy). Shipped instead: exact-delta histogram + acceptance margin 2.0 → 1.3 (speaker song accuracy 9/15 → 12/15, false accepts 0/3). Order/drift checks still open above.
- [ ] **46. Robust front-end trials: log-mel + PCEN, sample-rate/resolution variants**
  - Benchmark log-mel scaling and PCEN normalisation (and optionally ≥16 kHz input or multi-resolution STFT) against raw magnitudes at 11025 Hz for phone-speaker, noise, reverb, and codec-degraded clips. Keep only if Gate-A accuracy improves without breaking the `fp-core` pure/no-IO rule.
- [ ] **47. Neural embeddings beyond the Item 42 benchmark: augmentation, ANN index, hybrid verify**
  - Train a CNN/CRNN embedding or compact binary hash per short window with augmentation (noise, codec, reverb, pitch/time stretch, mic/channel simulation); index window embeddings with ANN search (FAISS/HNSW/`sqlite-vec`) and verify offset coherence like the classical matcher.
  - Consider the hybrid path first: classical hashes generate candidates, neural embedding reranks/verifies them. Start only after the classical torture-test ceiling is measured, so "better" is provable.
- [x] **48. VAD noise gate for live capture**
  - Gate WS matching (and browser sending) on RMS energy + spectral flatness so silence/room hiss before the song starts never triggers recognition; the server discards quiet audio instead of accumulating it, and replies `{"type":"quiet"}`. Verify: loud white noise and silence produce no match, music still matches (unit tests + WS smoke test).
- [ ] **49. Pitch/speed invariance via query-side multi-speed hypotheses (5A, deferred by user)**
  - Deferred until core accuracy work settles. Planned approach A: when a clip does not lock normally, re-analyze query audio resampled by correction factors (0.8 / 0.9 / 1.11 / 1.25) and merge fingerprints (extend the `fingerprints_at_offsets` pattern to speeds). Covers combined pitch+tempo edits (sped-up/slowed, nightcore/daycore) with no store-format change and no re-index. Tempo-only (atempo, pitch preserved) and pitch-only edits are NOT covered by A — those need hash remapping or relative/CQT hashing (larger change, only if real usage demands). Measure on generated speed clips (asetrate 1.25x/0.8x): target near-normal song accuracy on combined-speed clips with zero false accepts on the 35-clip negative set; watch CPU (hypotheses × offsets — consider two-stage: extra speeds only after ~3s no-lock).

---

## Modification Log

Every code change that alters behaviour gets a line here alongside the code change.

- **Matcher margin (Item 45 data):** acceptance margin `MIN_WIN_MARGIN` 2.0 → 1.3 (exact-delta histogram, unweighted votes). Speaker-simulated torture (`scripts/torture.py`): song accuracy 9/15 → 12/15, clean 15/15, false accepts 0/3. Gross wall-times of backgrounded benchmark runs are unreliable in this environment (processes pause between turns); foreground CPU-time is the trustworthy measure.
- **Margin re-sweep under local peaks (160 songs + 35 negatives: 17 held-out songs clean+speaker, silence):** 1.15 → speaker 160/160 but **6/35 false accepts**; 1.3 → 160/160, 0/35; **1.5 → 160/160, 0/35 (shipped)**; 2.0 → speaker 158/160, 0/35. Final margin = **1.5** (perfect accuracy with headroom; 1.15 is past the false-accept cliff).
- **3-peak hashing (Item 40):** implemented as `fingerprints_with(peaks, true)` toggle with `pack_hash3`; measured *worse* on speaker clips (song 5/15 vs 9/15 for 2-peak — triplets need all 3 notes to survive EQ/room). Default remains 2-peak; existing stores stay valid. **Large-scale confirmation (120 songs, `scripts/torture.py --count 120`, corrected clip cache):** clean song 119/120 (3-peak) vs 118/120 (2-peak) — tie; speaker song 55/120 vs **81/120** — 2-peak decisive; negatives (held-out song clean+speaker, silence) rejected 3/3 by both at margin 1.3. Store cost: 3-peak 2.24M fingerprints / 55 MB vs 2-peak 3.73M / 80 MB per 120 songs. Accuracy was judged on song identification, not code count (more/fewer codes ≠ more correct).
- **Rarity weighting + delta pooling (Item 45):** implemented, measured, rejected (see Item 45 outcome note). Code removed; `Match.score` remains f64 vote counts.
- **Browser capture processing:** `getUserMedia` now requests `echoCancellation/noiseSuppression/autoGainControl: false` (music, not voice — Chrome's defaults distort music peaks).
- **VAD gate (Item 48):** `fp-core::has_signal` (RMS ≥ 0.002 + median peak/mean bin ratio ≥ 8) gates WS matching; quiet buffer is discarded server-side with a `quiet` message; browser additionally RMS-gates sending. Calibration (measured medians): hiss peak-ratio 2.8 vs real music 13.7–58; spectral flatness tried first and rejected (dense EDM 0.38–0.60 vs hiss 0.85, too close). Loud hiss and silence verified to produce no match, real music still matches.
- **Recognition measurements (120 songs, clean vs speaker-simulated 5s clips; scripts in `/tmp/opencode/measure-*`):** (a) Δframe collapse confirmed — 97.1% of 2-peak pairs have Δ≤3 (Δ≥6: 56 of 3.73M pairs); the 1..64 target zone is effectively unused. (b) Per-band peak survival (clean→speaker, ±1 bin/frame): 43–86Hz 10%, 86–161Hz 18%, 161–323Hz 73%, 323–646Hz 91%, 646–1281Hz 90%, 1.3–5kHz 82%; bins <323Hz hold 45% of indexed peaks but survive at 27% vs 90% above; speaker clips gain ~59% spurious peaks (Fn2 mean threshold drops when bass vanishes). (c) Speaker failure breakdown (shipped 2-peak): correct+spot 57, right-song-wrong-spot 24, rank-1-but-margin-rejected 16, wrong-top1-rejected 21, wrong-song-accepted 2 (song accuracy 81/120, rank-1-correct 97/120); clean misses only 2 (1 margin, 1 wrong-top1). Next experiments in order: band-floor sweep (drop bins <15, then <30), target-zone redesign spreading Δ, local-contrast 2D peaks, query offsets/±1 lookup. Note: one breakdown subagent initially ran against a stale 3-peak release binary; corrected figures above use the verified 2-peak binary+store, and the release binary was rebuilt from source.
- **Peak-picking overhaul (Item 44):** shipped local-contrast 2D peaks (`USE_LOCAL_PEAKS`, contrast ≥ 1.2 log units vs ±4–8-bin local background, ±3×±2 local maximum) with band floor 161 Hz (bin 15) and query offsets [0, 128, 256, 384]. 160-song torture series (clean/speaker song accuracy): baseline band-mode 156/96 → floor 161 Hz 158/150 → floor 323 Hz 158/157 → +windowed targets 158/154 (rejected) → +query offsets 159/157 with offset accuracy 143→153 clean, 141→146 speaker (kept) → +fuzzy ±1 158/157 (rejected) → local peaks @161 Hz **160/160 clean (offset 160/160), 160/160 speaker (offset 154/160)**, negatives 3/3 throughout. Contrast sweep: 0.7 also perfect but 570 MB store; 1.2 perfect at 285 MB (9.38M fingerprints/160 songs); 1.6 drops speaker to 157/160 at 145 MB — **1.2 shipped** (one step back from the cliff). Costs accepted: ~3.5 MB/song store (vs ~0.9 MB band-mode) and higher peak counts. Old band-peak stores are incompatible with local-peak fingerprints — re-index required (previous Downloads store kept as `.mazam.bak-band`). Simulation caveat: the speaker chain cuts <300 Hz by construction, so the 161 Hz floor (not 323 Hz) was shipped as the conservative choice; validate floor on real recordings.
- **Final margin + contrast (user decision after sweeps):** margin re-swept under local-peak config (160 songs, 35 negatives = 34 held-out clips + silence): 1.15 false-accepted 6/35, 1.3 and 1.5 perfect, 2.0 speaker 158/160 → **margin 1.5 shipped**. **Contrast 1.3 shipped** (160/160 clean, 159/160 speaker, 8.21M codes/160 songs; 1.2 was perfect at 9.38M, 1.4/1.6 progressively weaker). Final WS payloads (match and no-match) now carry deduped top-5 candidates by song; the UI shows a confident single result only when the winner leads the runner-up by ≥1.5×, otherwise "These are some close matches…" with tappable rows that play from each candidate's offset. This runner-up list matters more as the library grows (rival scores compress; near-duplicate remixes stay honestly ambiguous instead of being silently wrong).
- **Final shipped configuration (after the 160-song A/B series):** local-contrast peaks ON (contrast ≥ 1.3), band floor bin 15 (161 Hz), query offsets [0, 128, 256, 384], windowed targets OFF, fuzzy lookup OFF, 2-peak hashes (3-peak toggle retained in code), exact-delta histogram, margin 1.5, score floor 10, VAD gate on (RMS ≥ 0.002 + peak-ratio ≥ 8). Downloads store was partially encoded at contrast 1.2 (141/177 songs) — re-encode fully at shipped contrast 1.3 (delete `.mazam` first; previous band-mode store backed up as `.mazam.bak-band`). Resume full encoding later via fp-cli library mode on the folder. Contrast 1.4 measured speaker 158/160 at 7.20M fingerprints — rejected vs 1.2 perfect (9.38M); contrast 1.6 speaker 157/160 at 5.57M/145 MB.
- **Sliding live window (WS /match):** at the 15s cap the server now drains the oldest 100 frames (51,200 samples) and keeps listening instead of ending the session; a VAD quiet-clear resets the window base to 0. Reported candidate `offset_ms` is now the *current* song position at analysis time — (buffer delta − drained base) + total elapsed stream time — so a song starting mid-stream seeks correctly (verified live: 16s unknown pre-roll then Alan Walker locks at 37,489 ms ≈ true position; 20s unknown stream slides past the cap with 40 progress updates and ends only on client stop, final payload carrying candidates). CLI/library offsets unchanged (segment-start delta).
- **Module split + DRY + measured optimisations (branch `refactor/split-and-optimise`, no behaviour change):** `fp-core/src/lib.rs` (1025 lines) split into `spectrogram`/`resample`/`peaks`/`fingerprints`/`signal`/`db`/`matcher` behind a flat re-export facade (public API unchanged, tests co-located per module + shared `test_support`); `fp-server` split into `tracks.rs`/`ws.rs`; `fp-cli` `library_mode` extracted to `library.rs`. DRY: one query pipeline in `fp-cli::decode` (`analyze_query_samples`/`query_fingerprints` — spectrogram computed once and shared by VAD gate/peaks/offset-0 fingerprints, previously computed twice per query across decode + WS), `Match::is_accepted`, `ms_from_samples`/`frames_to_ms`, store row-mapper + posting pack/unpack helpers, `title_of`/`is_audio_file`, server names standardised on the `Vec<String>` from `load_all`. Optimisations: query offsets parallelised (thread budget owned by caller, ≤4 in WS, serial inside CLI worker pools — fp-core stays single-threaded/pure); CLI clip matching parallelised across clips (was sequential; output order preserved); WS re-evaluation throttled to ≥8192 new samples and buffer moved not cloned; `resample_to_11025` returns `Cow` (no whole-clip copy on the ffmpeg path); Hamming window + FFT planner cached process-wide; median via `select_nth_unstable`; matcher top-2 in one pass + `sort_unstable_by`; release `lto="fat"`, `codegen-units=1`. Measured (torture --count 15, foreground): accuracy identical 33/33 both binaries; clip-matching phase wall 6.8s → 2.6s on an indexed library; fresh index+match 11.0s → 6.6s wall; indexing alone unchanged (3.3s → 3.2s, fingerprint count bit-identical 1,113,394/15 songs). WS smoke verified end-to-end (match + candidates with correct titles/offsets). Deferred (profile-gated, not done): incremental WS fingerprinting, flat spectrogram buffers, `peaks_local` prefix-sum background, ffmpeg `-threads 1` A/B.
- **Mistakes & dead ends (recorded so we don't redo them):**
  - Stale release binary after the 3-peak flip experiment: `target/release/fp-cli` still contained the temporary 3-peak build while source was flipped back; one measurement therefore classified 3-peak failures thinking they were shipped 2-peak. Caught by exact-matching earlier 3-peak numbers + fingerprint-count check (647 vs 1077 on the same clip); rebuilt from source and re-measured.
  - Torture clip-cache collisions: clip filenames (sNN) were reused when the song pool changed, so 15 clips had stale audio/truth pairs in the first 120-song A/B run (depressed both modes equally). Fixed with source-hash filenames in `scripts/torture.py`.
  - Stale server on :3100: an old fp-server process held the port/DB during the first VAD WS test (new server panicked `DatabaseAlreadyOpen`; hiss responses came from pre-VAD code). Killed by pid, retested clean.
  - Spectral-flatness VAD threshold (0.4) rejected real dense EDM (flatness 0.49–0.60); recalibrated to peak-ratio (hiss 2.8 vs music 13.7–58).
  - ±2 delta pooling boosts diffuse rival votes (clean accuracy fell 15/15 → 8/15 at 15-song scale) — rejected.
  - Rarity weighting (1/df) shrinks true margins in a same-genre library (clean 15/15 → 13/15 at margin 2.0) — no gain at equal margin, removed.
  - 3-peak hashing collapses under speaker degradation (needs all 3 notes to survive): speaker 55/120 vs 81/120 at 120-song scale.
  - Windowed target zone: speaker 154 vs 157 (floor-323 Hz band mode) — no gain, off.
  - Fuzzy ±1 lookup: no gain once local peaks + query offsets are on — off.
  - Unique-anchor scoring (count each clip anchor once per song+delta): 160-song torture clean 157/160, speaker 155/160, 1/35 false accepts vs shipped raw votes 160/160, 159/160, 0/35 — rejected and removed (one anchor's multiple pair hashes carry real evidence; collapsing them to one vote loses it).
  - Background wall-times are meaningless in this harness (processes pause between turns; 354 s wall = 47 s CPU measured) — use foreground runs / CPU time for benchmarks.
