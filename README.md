# Mazam

> Shazam, but with an M.

Mazam is a from-scratch audio fingerprinting / song recognition project, built as a learning exercise around how Shazam-style matching works (spectrograms, peak picking, fingerprint hashes, and time-coherence matching).

## Layout

```text
.
├── crates/
│   ├── fp-core/    # fingerprinting / DSP core
│   ├── fp-cli/     # CLI tools
│   └── fp-server/  # backend server
├── web/            # frontend (Vite + React + TypeScript)
├── about.md        # notes / reference material
└── plan.md         # working plan
```

## Development

### Rust workspace

```sh
cargo build
cargo test
```

### Web

```sh
cd web
npm install
npm run dev
```

## Status

Early work in progress.
