In **[I Recreated Shazam's Algorithm from Scratch because no one is hiring jnr devs](http://www.youtube.com/watch?v=a0CVCcb0RJM)**, developer **Chigozirim** walks through how Shazam's audio fingerprinting algorithm works and how he built his own version from scratch using **Go** (backend) and **React** (frontend).

### How Shazam's Algorithm Works

- **Audio Fingerprinting:** Every song is turned into a unique profile built from **hashes** of its standout frequencies over time, allowing recognition from just a short audio clip [[00:59](https://www.youtube.com/watch?v=a0CVCcb0RJM&t=59)].
- **Spectrogram & Peaks:** The audio is converted into a spectrogram to map frequency intensity over time, and high-intensity frequencies (**peaks**) are extracted [[01:15](https://www.youtube.com/watch?v=a0CVCcb0RJM&t=75)].
- **Time Coherence Matching:** Rather than simply picking the song with the most matching hashes, the algorithm checks whether the timestamps of the matched peaks from the short snippet align consistently with the timestamps in the full song [[02:26](https://www.youtube.com/watch?v=a0CVCcb0RJM&t=146)].

### Backend Implementation (Go, No Algorithm Libraries)

Chigozirim wrote the algorithm from scratch in Go [[02:59](https://www.youtube.com/watch?v=a0CVCcb0RJM&t=179)] using three sequential functions to turn raw audio into a fingerprint [[03:28](https://www.youtube.com/watch?v=a0CVCcb0RJM&t=208)]:

1. **Generating the Spectrogram (`Function One`):** [[03:40](https://www.youtube.com/watch?v=a0CVCcb0RJM&t=220)]

- Downsamples the audio and limits it to roughly **20 Hz – 5 kHz** (where most musical info lives) to save compute and improve signal-to-noise ratio [[04:55](https://www.youtube.com/watch?v=a0CVCcb0RJM&t=295)].
- Splits the audio into overlapping segments using a sliding window, applies a **Hamming window** to reduce spectral leakage at the edges, and runs a **Fast Fourier Transform (FFT)** to produce the spectrogram [[03:54](https://www.youtube.com/watch?v=a0CVCcb0RJM&t=234)].

2. **Extracting Peaks (`Function Two`):** [[05:15](https://www.youtube.com/watch?v=a0CVCcb0RJM&t=315)]

- Applies **six logarithmic frequency bands** (mimicking human hearing) and keeps the loudest frequency in each band so heavy bass doesn't dominate [[05:23](https://www.youtube.com/watch?v=a0CVCcb0RJM&t=323)].
- Computes the average magnitude of those six peaks as a dynamic threshold, discarding weaker frequencies below it [[06:04](https://www.youtube.com/watch?v=a0CVCcb0RJM&t=364)].

3. **Creating the Fingerprint (`Function Three`):** [[06:34](https://www.youtube.com/watch?v=a0CVCcb0RJM&t=394)]

- Treats each peak as an **anchor** and pairs it with **5 nearby target peaks** within a target zone [[06:52](https://www.youtube.com/watch?v=a0CVCcb0RJM&t=412)].
- Encodes the anchor frequency, target frequency, and time difference between them into a compact **32-bit integer hash**, stored in a hashmap/database alongside the anchor timestamp and song ID [[07:17](https://www.youtube.com/watch?v=a0CVCcb0RJM&t=437)].

### Frontend, Song Uploading & Matching

- **Tech Stack:** Built the UI with **React** communicating with the Go backend over **WebSockets** [[08:06](https://www.youtube.com/watch?v=a0CVCcb0RJM&t=486)].
- **Uploading Songs:** Users paste a Spotify link (song, album, or playlist); the app fetches metadata via the Spotify API, finds and downloads the matching audio from YouTube, saves metadata, and fingerprints the track into the database [[08:31](https://www.youtube.com/watch?v=a0CVCcb0RJM&t=511)].
- **Recognizing Clips:** A recorded snippet is Base64-encoded, sent to the server, fingerprinted, and matched against the database [[09:27](https://www.youtube.com/watch?v=a0CVCcb0RJM&t=567)].
- **Scoring & Display:** For each candidate song, the server compares the time differences between successive anchor pairs in the snippet vs. the song. Pairs within a **100 ms tolerance** increment the candidate's **time coherence score** [[10:13](https://www.youtube.com/watch?v=a0CVCcb0RJM&t=613)]. Top matches are sorted and displayed using a YouTube iframe starting at the exact matched timestamp [[11:09](https://www.youtube.com/watch?v=a0CVCcb0RJM&t=669)].

**Source code:** [github.com/cgzirim/seek-tune](https://github.com/cgzirim/seek-tune) (linked in the video description).

If you're starting from zero today, the cleanest modern architecture is a **shared-core setup**: write your fingerprinting engine once in **Rust**, compile that exact same crate to **WebAssembly** for zero-upload client-side `AudioWorklet` processing, and run it natively on the backend for indexing songs, scanning long DJ mixes, and serving real-time matches.

That guarantees zero drift between how songs are indexed on the server and how mic snippets are fingerprinted in the browser—something two separate implementations constantly fight with.

---

### The Recommended Stack (Late 2026)

| Layer                 | Recommended Pick                                                                                   | Why It Fits This Project                                                                                                                                                                                                                                                       |
| --------------------- | -------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| **Shared DSP Core**   | **Rust** + `rustfft 6.4.1` + `rubato`                                                              | One codebase targets both native server CPU and browser WASM. `rustfft` supports AVX/SSE4.1/NEON natively and fixed-width WASM SIMD (`wasm_simd`). `rubato` handles fixed-ratio FFT or async resampling cleanly.                                                               |
| **WASM Toolchain**    | `wasm-bindgen` + `wasm-pack`                                                                       | Standard Rust-to-JS/WASM glue (note: after the `rustwasm` org sunset in Sept 2025, `wasm-pack` continues under active community maintenance at `drager/wasm-pack`).                                                                                                            |
| **Backend API & WS**  | **Axum `0.8.9`** + **Tokio**                                                                       | Modular, ergonomic async HTTP/WebSocket server maintained by the Tokio team, with built-in subprotocol control on `WebSocketUpgrade` for progressive streaming.                                                                                                                |
| **Audio Decoding**    | **Symphonia `0.6.x`** + **FFmpeg `9.1`** _(optional)_                                              | Symphonia decodes MP3, FLAC, AAC, WAV, OGG, MP4, and WebM in pure Rust without subprocesses. Keep FFmpeg `9.1` ("Gauss") on standby only for odd containers, HTTP streams, or ripping audio from long video files.                                                             |
| **Hot Hash Index**    | **`redb 5.0.1`** _(or `LMDB 1.0.0` / `Fjall 3.1.13`)_                                              | Skip SQL rows for millions of audio hashes. `redb` is a pure-Rust, crash-safe, copy-on-write B+tree with non-blocking MVCC reads (similar in spirit to LMDB `1.0.0`). Pick `Fjall` (LSM-tree) instead if your workload is heavily random-write dominated during bulk indexing. |
| **Metadata Store**    | **SQLite** via **`SQLx 0.9.0`** _(or `rusqlite 0.40.2`)_                                           | Keeps track titles, artists, durations, cover refs, and auto-generated DJ-mix tracklists clean with compile-time checked SQL (`transact-rs/sqlx`).                                                                                                                             |
| **Frontend & Build**  | **React `19.3`** + **Vite `8`** + **Tailwind CSS `v4.3`** + **TypeScript `7.0`**                   | Vite 8 runs on **Rolldown** (single Rust bundler) with built-in `.wasm?init` support. Tailwind v4.3 drops `tailwind.config.js` and PostCSS via `@tailwindcss/vite`. TypeScript 7.0 uses the native Go compiler (8–12× faster builds).                                          |
| **Live Audio & Viz**  | **Web Audio `AudioWorklet`** + **`SharedArrayBuffer` / `Atomics`** + **HTML5 `<canvas>` / WebGL2** | `AudioWorklet` runs DSP on a dedicated high-priority audio thread. A lock-free ring buffer over `SharedArrayBuffer` feeds 60 FPS spectrograms, constellation peaks, and offset histograms with no `postMessage` copy stutter.                                                  |
| **Synced Lyrics**     | **[LRCLIB API](https://lrclib.net/docs)**                                                          | Free, anonymous read access with no API key required (register an optional `Lrclib-App-Id` header if you want higher rate limits).                                                                                                                                             |
| **Offline Queue**     | **IndexedDB**                                                                                      | Queues tiny fingerprint hashes locally when offline and auto-flushes to the backend on reconnect.                                                                                                                                                                              |
| **Optional ML Track** | **`sqlite-vec` `0.1.9`** _(or `LanceDB 0.41.0`)_                                                   | If you add the "Classic DSP vs. Neural Audio Fingerprint" benchmark tab, store embeddings right alongside your app in-process without spinning up a separate vector DB server.                                                                                                 |

---

### Two Worthwhile Stack Swaps

- **Want a faster-iterating backend?** Use **Go `1.27`** (with the Green Tea GC enabled by default since Go 1.26, ~10–40% lower GC overhead, generic methods, and a built-in goroutine-leak profiler) + **`coder/websocket`** (zero dependencies, `context.Context`, concurrent writes) + **`cockroachdb/pebble`** (pure-Go LSM key-value store, avoiding cgo overhead). You can still keep your tiny DSP crate in Rust—or **Zig `0.17.1`** if you want ultra-lean WASM binaries—strictly for the `AudioWorklet`.
- **Keeping the "from scratch" spirit honest:** Use libraries for _plumbing_ (HTTP, decoding MP3/FLAC bytes, storage B+trees, UI), and hand-write the _core algorithm_ yourself: Hamming/Hann windowing, logarithmic-band peak picking, 2-peak/3-peak bit-packed hashing, the offset histogram ($\Delta t$) with false-positive rejection, and optional Constant-Q transform for pitch/speed invariance. _(Even the radix-2 FFT itself is only ~40 lines of code if you want to write it first, then benchmark against `rustfft`.)_

---

### Three Modern Web Gotchas to Plan For Early

1. **Cross-Origin Isolation headers:** `SharedArrayBuffer` (for your zero-copy `AudioWorklet` ring buffer and WASM threads) only activates when your dev server and production proxy serve both:

- `Cross-Origin-Opener-Policy: same-origin`
- `Cross-Origin-Embedder-Policy: require-corp`
  _(Configure these in Vite's `server.headers` and Nginx/Cloudflare from day one so audio threads don't silently break later.)_

2. **Static WASM SIMD flags:** Unlike native x86/ARM, WebAssembly doesn't allow runtime CPU feature detection. When compiling `fp-wasm` with `rustfft`, you must explicitly enable the `wasm_simd` feature flag and Rust's `+simd128` target feature at build time.
3. **Browser audio decoding fallback:** If you use WebCodecs **`AudioDecoder`** for fast client-side scanning of dropped MP3/M4A files (no upload), note that it's still not universal Baseline—desktop Chrome, Edge, Firefox, and Safari 26+ support it, while Firefox for Android does not. Always keep `AudioContext.decodeAudioData()` (or server-side Symphonia/FFmpeg) as a fallback path.
