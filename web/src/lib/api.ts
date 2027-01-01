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

export interface XrayHistogramBin {
  song_id: number
  offset_ms: number
  score: number
  is_leader: boolean
}

export interface XrayData {
  frames: number
  num_bins: number
  peaks: [number, number][]
  pairs: [number, number, number, number][]
  histogram: XrayHistogramBin[]
}

export type WsMsg =
  | { type: "quiet" }
  | {
      type: "progress"
      elapsed_ms: number
      candidates: Candidate[]
      xray?: XrayData | null
    }
  | {
      type: "match"
      elapsed_ms: number
      match: Candidate
      candidates: Candidate[]
      xray?: XrayData | null
    }
  | {
      type: "no_match"
      reason?: string
      elapsed_ms?: number
      candidates?: Candidate[]
      xray?: XrayData | null
    }

export interface CreatedTrack {
  song_id: number
  fingerprint_count: number
  duplicate: boolean
}

/**
 * Only show alternative suggestions on a matched song when the winner leads
 * the runner-up by less than this ratio. Wider gaps are treated as decisive.
 */
export const SUGGESTION_GAP_RATIO = 1.6

/**
 * Filter and gate the suggestions list:
 * - Never repeat the currently matched/selected song in suggestions.
 * - On a confident match, hide suggestions completely when the score gap
 *   between #1 and #2 is >= SUGGESTION_GAP_RATIO.
 * - On no_match (no winner selected yet), show all unique possibilities.
 */
export function getSuggestions(
  match: Candidate | null,
  candidates: Candidate[]
): Candidate[] {
  const seen = new Set<number>()
  const unique: Candidate[] = []
  for (const c of candidates) {
    if (seen.has(c.song_id)) continue
    seen.add(c.song_id)
    unique.push(c)
  }

  if (!match) {
    return unique
  }

  const others = unique.filter((c) => c.song_id !== match.song_id)
  if (others.length === 0) {
    return []
  }

  const runnerUpScore = match.runner_up > 0 ? match.runner_up : others[0].score
  if (runnerUpScore <= 0 || match.score >= SUGGESTION_GAP_RATIO * runnerUpScore) {
    return []
  }

  return others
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
  if (!r.ok) {
    let message = `Upload failed (${r.status})`
    try {
      const body = (await r.json()) as { error?: string }
      if (body.error) message = body.error
    } catch {
      // keep default error message
    }
    throw new Error(message)
  }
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

/** Noise words/phrases commonly appended to YouTube/downloaded track titles. */
const VIDEO_TAG_PATTERN =
  "(?:official\\s+)?(?:hd\\s+|4k\\s+)?(?:music\\s+|lyrics?\\s+|lyrical\\s+|animated\\s+|full\\s+)?(?:video|audio|visuali[sz]er|m\\/?v|lyrics?)(?:\\s+(?:hd|4k|hq|out\\s+now))?|\\b(?:hd|4k|hq|explicit|clean|m\\/?v|video\\s+song|full\\s+song|full\\s+video|audio\\s+only)\\b|prod\\.?\\s+by\\s+[^\\])|]+"

/** Strip YouTube/ripped metadata tags like "(Official Music Video)", "[Lyrics]", "| Official Video". */
export function stripVideoTags(input: string): string {
  return (
    input
      // Bracketed / parenthesized tags: (Official Music Video), [Lyrics], [4K], etc.
      .replace(new RegExp(`\\s*[([](?:\\s*(?:${VIDEO_TAG_PATTERN})\\s*)[)\\]]`, "gi"), "")
      // Trailing pipe/dash noise suffixes: "| Official Video", "- Official Lyric Video"
      .replace(new RegExp(`\\s*[|–—-]\\s*(?:${VIDEO_TAG_PATTERN})\\s*$`, "gi"), "")
      // Bare trailing noise phrases: "Song Name Official Music Video"
      .replace(
        /\s+(?:official\s+(?:music\s+|lyrics?\s+|lyrical\s+|hd\s+|4k\s+|full\s+|animated\s+)?(?:video|audio|visuali[sz]er|m\/?v)|lyrics?\s+video|lyrical\s+video|music\s+video|visuali[sz]er)\s*$/gi,
        ""
      )
      .replace(/\s+/g, " ")
      .replace(/[\s|–—-]+$/, "")
      .trim()
  )
}

export function splitTitle(raw: string): {
  title: string
  artist: string | null
} {
  const base = raw
    .replace(/\.[^.]+$/, "")
    .replace(/^(\d+[_\s.-]+)+/, "")
    .replace(/_/g, " ")
    .trim()
  const sepIdx = base.indexOf(" - ")
  if (sepIdx > 0) {
    const artist = stripVideoTags(base.slice(0, sepIdx).trim())
    const title = stripVideoTags(base.slice(sepIdx + 3).trim())
    if (artist && title) return { title, artist }
  }
  return { title: stripVideoTags(base) || raw, artist: null }
}

/** Clean a track or artist fragment specifically for LRCLIB search matching. */
function cleanForLyricsSearch(text: string): string {
  return stripVideoTags(text)
    // Remove "(feat. ...)", "[ft. ...]", and trailing "feat./ft./featuring ..."
    .replace(/\s*[([](?:feat\.?|ft\.?|featuring|with|prod\.?)\b[^)\]]*[)\]]/gi, "")
    .replace(/\s+(?:feat\.?|ft\.?|featuring)\b.*$/gi, "")
    .replace(/\s+/g, " ")
    .replace(/[\s|–—-]+$/, "")
    .trim()
}

interface LrclibRecord {
  duration?: number
  syncedLyrics?: string | null
  instrumental?: boolean
}

let lrclibBackoffUntil = 0

async function queryLrclib(
  params: URLSearchParams,
  durationSec?: number
): Promise<LyricCue[]> {
  if (Date.now() < lrclibBackoffUntil) return []

  // Use /api/search (v1): /api/v2/search only returns metadata flags
  // (`hasSyncedLyrics`) without the actual `syncedLyrics` payload.
  const r = await fetch(`https://lrclib.net/api/search?${params}`, {
    headers: {
      "Lrclib-Client": "Mazam v0.1.0 (https://github.com/Xeven777/mazam)",
    },
  })

  if (r.status === 429 || r.status === 503) {
    const retryAfter = Number(r.headers.get("Retry-After"))
    const waitSec = Number.isFinite(retryAfter) && retryAfter > 0 ? retryAfter : 30
    lrclibBackoffUntil = Date.now() + waitSec * 1000
    return []
  }

  const contentType = r.headers.get("content-type") ?? ""
  if (!r.ok || !contentType.includes("application/json")) return []

  const items = (await r.json()) as LrclibRecord[]
  const synced = items.filter((item) => !item.instrumental && item.syncedLyrics)
  if (synced.length === 0) return []

  // Prefer the synced record whose duration best matches our indexed audio.
  const chosen =
    typeof durationSec === "number" && durationSec > 0
      ? synced.reduce((best, item) => {
          const bestDiff =
            typeof best.duration === "number"
              ? Math.abs(best.duration - durationSec)
              : Infinity
          const itemDiff =
            typeof item.duration === "number"
              ? Math.abs(item.duration - durationSec)
              : Infinity
          return itemDiff < bestDiff ? item : best
        })
      : synced[0]

  return parseLrc(chosen.syncedLyrics!)
}

/** Best-effort synced lyrics from LRCLIB for a filename-style title. */
export async function fetchLyrics(
  title: string,
  durationMs?: number
): Promise<LyricCue[]> {
  try {
    const { title: parsedTitle, artist: parsedArtist } = splitTitle(title)
    const trackName = cleanForLyricsSearch(parsedTitle)
    const artistName = parsedArtist ? cleanForLyricsSearch(parsedArtist) : ""
    const durationSec =
      typeof durationMs === "number" && durationMs > 0
        ? durationMs / 1000
        : undefined

    if (!trackName) return []

    // 1. Structured lookup (most accurate when artist & title match).
    const structured = new URLSearchParams({ track_name: trackName })
    if (artistName) structured.set("artist_name", artistName)
    const exact = await queryLrclib(structured, durationSec)
    if (exact.length > 0) return exact

    // 2. Fallback: strip remaining parentheticals (e.g. "(Slowed)", "(From Movie)") and try `q`.
    const looseTrack = trackName.replace(/\s*[([][^)\]]*[)\]]/g, "").trim()
    const query = [artistName, looseTrack || trackName].filter(Boolean).join(" ")
    if (query) {
      return await queryLrclib(new URLSearchParams({ q: query }), durationSec)
    }
    return []
  } catch {
    return []
  }
}

export function fmtMs(ms: number): string {
  const safe = Math.max(0, Number.isFinite(ms) ? ms : 0)
  const s = Math.floor(safe / 1000)
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`
}

export function fmtSec(sec: number): string {
  return fmtMs(sec * 1000)
}
