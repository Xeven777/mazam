Here is the complete parity map and interactive milestone tracker combining **every single step** from Chigozirim's original video (**[I Recreated Shazam's Algorithm from Scratch](http://www.youtube.com/watch?v=a0CVCcb0RJM)**) with our **Rust + React** architecture, optimizations, and extra features—updated for current late-2026 releases (including **Tokio `1.55.0`**, **`redb 5.0.1`**, **`rubato 5.1.1`**, **`symphonia 0.6.1`**, and Spotify's 2026 Web API changes).

### Complete Feature Parity Map (Original Video vs. Our Build)

| Original Video Step      | What the Video Did                                                                    | Our Upgraded & Optimized Version                                                                                                                              |
| ------------------------ | ------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **Algorithm Core**       | Go, no algorithm libs; audio decoding helpers only                                    | Shared pure-Rust `fp-core` crate (reusable in CLI, Axum server, and browser WASM)                                                                             |
| **Fn 1: Spectrogram**    | Downsample, 20 Hz–5 kHz band limit, sliding window, Hamming taper, FFT                | `symphonia 0.6.1` + `rubato 5.1.1` to 11,025 Hz mono, zero-alloc scratch buffers, real-to-complex `realfft 3.5.1` (~2× less FFT work)                         |
| **Fn 2: Peaks**          | 6 log frequency bands (countering bass boost below 500 Hz), dynamic average threshold | Same 6 log bands + configurable threshold multiplier + optional local 2D peak suppression                                                                     |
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
- [ ] **36. Add Continuous DJ-Set / Podcast / Mix Scanner**
  - Slide overlapping windows across long audio files, merge adjacent hits, and export timestamped tracklists (plus sample/intro flags).
- [ ] **37. Add Duplicate & Master-Edit Heatmap Checker**
  - Upload two files and render a time-aligned diagonal match heatmap showing % overlap (spotting radio edits, remasters, spliced intros).

## 8. WASM, Hard Mode & Ship

- [ ] **38. Compile `crates/fp-wasm` with `wasm-bindgen 0.2.130` & `wasm-pack 0.15.2`**
  - Enable static `wasm_simd` (`+simd128`) for `rustfft`/`realfft` and verify bundle stays small with no hidden allocations.
- [ ] **39. Move client fingerprinting into `AudioWorklet` + `SharedArrayBuffer` ring buffer**
  - Configure `COOP: same-origin` + `COEP: require-corp` headers in Vite & prod proxy so zero raw mic PCM leaves the browser.
- [ ] **40. Add toggleable 3-peak hashing mode (Olaf-style collision reduction)**
  - Benchmark false-positive reduction and database growth comparing 2-peak vs. 3-peak hashes across your library.
- [ ] **41. Add Constant-Q / Pitch & Speed-Invariant Mode (Panako-style)**
  - Support sped-up ("Nightcore") and pitch-shifted clips (+10% speed / semitone shifts) via log-spaced frequency transform + relative hashing.
- [ ] **42. Optional stretch: Classic DSP vs. Neural Fingerprint benchmark tab**
  - Side-by-side comparison on heavy reverb/clipping using vector search (e.g., `sqlite-vec`) vs. zero-GPU hash lookup.
- [ ] **43. publish architecture README & benchmarks**
  - `[Video 00:11:30]` the demo plays cleanly inline; include accuracy table, latency `p95`, bytes/song, and Engine X-Ray clip.

## 9. Later Fingerprint Improvements (focus only after Gate A)

Items 40–42 already cover 3-peak hashing, Constant-Q pitch/speed invariance, and a neural benchmark tab. Below are only the additions not yet in this plan.

- [ ] **44. A/B band count and peak-picking strategy**
  - Compare current 6 log bands vs 8 log bands, and vs optional local 2D peak picking/suppression (Fn 2 row above), on the Gate-A torture set. Measure top-1 accuracy, false matches, peaks/fingerprints per song, and latency; keep only the winner and retune threshold multiplier + `MIN_MATCH_SCORE` if peak/code counts inflate scores.
- [ ] **45. Matcher scoring: rarity weighting, delta clustering, order/drift checks**
  - Weight each vote by how rare the hash is in the database (IDF-style) instead of equal votes; cluster `song_frame - clip_frame` votes within a tolerance instead of the ±1-frame neighbour exception in `rank_matches`.
  - Verify matched anchors arrive in monotonic order and fit a small offset drift (speed-stretch tolerance / fuzzy or log-scaled delta buckets); replace the fixed `score >= 10 && score >= 2 × runner_up` gate with a calibrated log-likelihood/confidence score once labelled torture-test data exists.
- [ ] **46. Robust front-end trials: log-mel + PCEN, sample-rate/resolution variants**
  - Benchmark log-mel scaling and PCEN normalisation (and optionally ≥16 kHz input or multi-resolution STFT) against raw magnitudes at 11025 Hz for phone-speaker, noise, reverb, and codec-degraded clips. Keep only if Gate-A accuracy improves without breaking the `fp-core` pure/no-IO rule.
- [ ] **47. Neural embeddings beyond the Item 42 benchmark: augmentation, ANN index, hybrid verify**
  - Train a CNN/CRNN embedding or compact binary hash per short window with augmentation (noise, codec, reverb, pitch/time stretch, mic/channel simulation); index window embeddings with ANN search (FAISS/HNSW/`sqlite-vec`) and verify offset coherence like the classical matcher.
  - Consider the hybrid path first: classical hashes generate candidates, neural embedding reranks/verifies them. Start only after the classical torture-test ceiling is measured, so "better" is provable.
