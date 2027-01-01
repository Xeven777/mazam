export interface Track {
  song_id: number
  title: string
  duration_ms: number
  source_path: string
  fingerprint_count: number
}

export interface Candidate {
  song_id: number
  title: string
  offset_ms: number
  score: number
  runner_up: number
}

export type WsMsg =
  | { type: "quiet" }
  | { type: "progress"; elapsed_ms: number; candidates: Candidate[] }
  | { type: "match"; elapsed_ms: number; match: Candidate; candidates: Candidate[] }
  | { type: "no_match"; reason?: string; elapsed_ms?: number; candidates?: Candidate[] }

export interface CreatedTrack {
  song_id: number
  fingerprint_count: number
  duplicate: boolean
}

export async function fetchTracks(): Promise<Track[]> {
  const r = await fetch("/tracks")
  if (!r.ok) throw new Error(`GET /tracks -> ${r.status}`)
  return r.json()
}

export async function uploadTrack(file: File): Promise<CreatedTrack> {
  const form = new FormData()
  form.append("file", file)
  const r = await fetch("/upload", { method: "POST", body: form })
  if (!r.ok) throw new Error(`POST /upload -> ${r.status}`)
  return r.json()
}

export interface LyricCue {
  t: number // seconds, song timeline
  text: string
}

function parseLrc(lrc: string): LyricCue[] {
  const cues: LyricCue[] = []
  for (const line of lrc.split("\n")) {
    const m = line.match(/\[(\d+):(\d+(?:\.\d+)?)\](.*)/)
    if (m) cues.push({ t: Number(m[1]) * 60 + Number(m[2]), text: m[3].trim() })
  }
  return cues.sort((a, b) => a.t - b.t)
}

/** Best-effort synced lyrics from LRCLIB for a filename-style title. */
export async function fetchLyrics(title: string): Promise<LyricCue[]> {
  try {
    const clean = title
      .replace(/\.[^.]+$/, "")
      .replace(/^(\d+[_\s]+)+/, "")
      .trim()
    const [artistPart, ...rest] = clean.split(" - ")
    const trackPart = (rest.join(" - ") || artistPart).split("(")[0].trim()
    const params = new URLSearchParams({ track_name: trackPart })
    if (rest.length) params.set("artist_name", artistPart.trim())
    // No Lrclib-App-Id header: an unregistered value gets a 401.
    // Anonymous reads work fine (register an app later for higher limits).
    const r = await fetch(`https://lrclib.net/api/v2/search?${params}`)
    if (!r.ok) return []
    const items = (await r.json()) as { syncedLyrics?: string }[]
    for (const item of items) {
      if (item.syncedLyrics) return parseLrc(item.syncedLyrics)
    }
    return []
  } catch {
    return []
  }
}

export function fmtMs(ms: number): string {
  const s = Math.round(ms / 1000)
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`
}
