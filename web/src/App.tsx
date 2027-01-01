import { useCallback, useEffect, useMemo, useRef, useState } from "react"

import { Badge } from "@/components/ui/badge"
import { Button } from "@/components/ui/button"
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card"
import { Input } from "@/components/ui/input"
import {
  type Candidate,
  type LyricCue,
  type Track,
  type WsMsg,
  fetchLyrics,
  fetchTracks,
  fmtMs,
  uploadTrack,
} from "@/lib/api"

type Status = "idle" | "listening" | "matched" | "nomatch" | "error"
type Source = "mic" | "tab"

const SAMPLE_RATE = 11025
const CHUNK_SAMPLES = 5512 // ~500 ms at 11025 Hz

export function App() {
  const [tracks, setTracks] = useState<Track[]>([])
  const [status, setStatus] = useState<Status>("idle")
  const [statusText, setStatusText] = useState("Pick a source and press Listen, or upload a song below.")
  const [progress, setProgress] = useState<Candidate | null>(null)
  const [match, setMatch] = useState<Candidate | null>(null)
  const [candidates, setCandidates] = useState<Candidate[]>([])
  const [closeMatches, setCloseMatches] = useState(false)
  const [source, setSource] = useState<Source>("mic")
  const [uploading, setUploading] = useState(false)
  const [lyrics, setLyrics] = useState<LyricCue[]>([])
  const [nowSec, setNowSec] = useState(0)
  const [dragOver, setDragOver] = useState(false)

  const audioRef = useRef<HTMLAudioElement>(null)
  const ctxRef = useRef<AudioContext | null>(null)
  const streamRef = useRef<MediaStream | null>(null)
  const procRef = useRef<ScriptProcessorNode | null>(null)
  const wsRef = useRef<WebSocket | null>(null)
  const pendingRef = useRef<Float32Array[]>([])
  const pendingLenRef = useRef(0)

  const refreshTracks = useCallback(async () => {
    try {
      setTracks(await fetchTracks())
    } catch {
      setStatusText("Could not reach the server — is fp-server running on :3100?")
    }
  }, [])

  useEffect(() => {
    void refreshTracks()
  }, [refreshTracks])

  const cleanupCapture = useCallback(() => {
    procRef.current?.disconnect()
    procRef.current = null
    streamRef.current?.getTracks().forEach((t) => t.stop())
    streamRef.current = null
    void ctxRef.current?.close().catch(() => {})
    ctxRef.current = null
    const ws = wsRef.current
    wsRef.current = null
    if (ws && ws.readyState <= WebSocket.OPEN) ws.close()
    pendingRef.current = []
    pendingLenRef.current = 0
  }, [])

  useEffect(() => cleanupCapture, [cleanupCapture])

  const takeSamples = (n: number): Float32Array<ArrayBuffer> => {
    const out = new Float32Array(n)
    let filled = 0
    while (filled < n && pendingRef.current.length > 0) {
      const head = pendingRef.current[0]
      const need = Math.min(head.length, n - filled)
      out.set(head.subarray(0, need), filled)
      filled += need
      if (need === head.length) pendingRef.current.shift()
      else pendingRef.current[0] = head.subarray(need)
    }
    pendingLenRef.current -= filled
    return out
  }

  const loadLyricsFor = useCallback((title: string) => {
    setLyrics([])
    void fetchLyrics(title).then(setLyrics)
  }, [])

  const playFrom = useCallback((songId: number, offsetMs: number, title: string) => {
    const audio = audioRef.current
    if (!audio) return
    audio.src = `/audio/${songId}`
    audio.onloadedmetadata = () => {
      audio.currentTime = offsetMs / 1000
      void audio.play().catch(() => {})
    }
    loadLyricsFor(title)
  }, [loadLyricsFor])

  const startListening = useCallback(async () => {
    cleanupCapture()
    setMatch(null)
    setProgress(null)
    setCandidates([])
    setCloseMatches(false)
    setStatus("listening")
    setStatusText(source === "mic" ? "Listening to your microphone…" : "Listening to tab/system audio…")
    try {
      const stream =
        source === "mic"
          ? await navigator.mediaDevices.getUserMedia({
              // Music, not voice: Chrome's default noise suppression treats
              // music as noise, and AGC pumping distorts peaks badly.
              audio: { echoCancellation: false, noiseSuppression: false, autoGainControl: false },
            })
          : await navigator.mediaDevices.getDisplayMedia({ audio: true, video: true })
      streamRef.current = stream
      const ctx = new AudioContext({ sampleRate: SAMPLE_RATE })
      ctxRef.current = ctx
      await ctx.resume()

      const ws = new WebSocket(`${location.protocol === "https:" ? "wss" : "ws"}://${location.host}/match`)
      ws.binaryType = "arraybuffer"
      wsRef.current = ws
      ws.onmessage = (ev) => {
        let msg: WsMsg
        try {
          msg = JSON.parse(ev.data as string) as WsMsg
        } catch {
          return
        }
        if (msg.type === "quiet") {
          setProgress(null)
        } else if (msg.type === "progress") {
          setProgress(msg.candidates[0] ?? null)
        } else if (msg.type === "match") {
          cleanupCapture()
          setMatch(msg.match)
          setCandidates(msg.candidates?.length ? msg.candidates : [msg.match])
          // Large gap to the runner-up -> confident single answer.
          // Small gap -> present the list as close matches (user picks).
          setCloseMatches(msg.match.score < 1.5 * msg.match.runner_up)
          setStatus("matched")
          setStatusText("Matched!")
          playFrom(msg.match.song_id, msg.match.offset_ms, msg.match.title)
        } else if (msg.type === "no_match") {
          cleanupCapture()
          setStatus("nomatch")
          const cands = msg.candidates ?? []
          setCandidates(cands)
          if (cands.length > 0) {
            setMatch(null)
            setCloseMatches(true)
            setStatusText("No confident match — closest possibilities are shown on the right.")
          } else {
            setStatusText(`No match (${msg.reason ?? "unknown song"}) — try a longer listen or a quieter room.`)
          }
        }
      }
      ws.onerror = () => {
        cleanupCapture()
        setStatus("error")
        setStatusText("WebSocket error — is fp-server running?")
      }

      const src = ctx.createMediaStreamSource(stream)
      // shortcut: ScriptProcessorNode (deprecated) — swap for AudioWorklet
      // when the WASM client lands (Item 39). Fine for capture-to-server.
      const proc = ctx.createScriptProcessor(4096, 1, 1)
      procRef.current = proc
      proc.onaudioprocess = (e) => {
        const socket = wsRef.current
        if (!socket || socket.readyState !== WebSocket.OPEN) return
        pendingRef.current.push(new Float32Array(e.inputBuffer.getChannelData(0)))
        pendingLenRef.current += e.inputBuffer.length
        while (pendingLenRef.current >= CHUNK_SAMPLES) {
          const chunk = takeSamples(CHUNK_SAMPLES)
          // Energy gate (Item 48): don't stream silence/room hiss at the
          // server at all. The server's spectral VAD is the authority;
          // this just saves bandwidth and dead air.
          let sumSq = 0
          for (let i = 0; i < chunk.length; i++) sumSq += chunk[i] * chunk[i]
          const rms = Math.sqrt(sumSq / chunk.length)
          if (rms >= 0.0025) socket.send(chunk.buffer)
        }
      }
      src.connect(proc)
      proc.connect(ctx.destination)
    } catch (e) {
      cleanupCapture()
      setStatus("error")
      setStatusText(`Could not start capture: ${e instanceof Error ? e.message : String(e)}`)
    }
  }, [cleanupCapture, playFrom, source])

  const stopListening = useCallback(() => {
    const ws = wsRef.current
    if (ws && ws.readyState === WebSocket.OPEN) {
      try {
        ws.send("stop")
      } catch {
        // closing anyway below
      }
    }
    cleanupCapture()
    setStatus("idle")
    setStatusText("Stopped.")
  }, [cleanupCapture])

  const handleFile = useCallback(
    async (file: File | undefined) => {
      if (!file) return
      setUploading(true)
      setStatusText(`Indexing ${file.name}…`)
      try {
        const created = await uploadTrack(file)
        setStatusText(
          created.duplicate
            ? `${file.name} is already in the library (song ${created.song_id}).`
            : `Indexed ${file.name} — ${created.fingerprint_count.toLocaleString()} fingerprints.`,
        )
        await refreshTracks()
      } catch {
        setStatusText("Upload failed — is fp-server running?")
      } finally {
        setUploading(false)
      }
    },
    [refreshTracks],
  )

  const activeLyric = useMemo(() => {
    let idx = -1
    for (let i = 0; i < lyrics.length; i++) {
      if (lyrics[i].t <= nowSec) idx = i
      else break
    }
    return idx
  }, [lyrics, nowSec])

  useEffect(() => {
    if (activeLyric >= 0) {
      document
        .getElementById(`lyric-${activeLyric}`)
        ?.scrollIntoView({ block: "center", behavior: "smooth" })
    }
  }, [activeLyric])

  return (
    <div className="mx-auto flex min-h-svh w-full max-w-6xl flex-col gap-6 p-6">
      <header className="flex items-center justify-between">
        <div>
          <h1 className="text-3xl font-semibold tracking-tight">Mazam</h1>
          <p className="text-sm text-muted-foreground">Shazam, but with a M. Fingerprints songs, recognizes clips.</p>
        </div>
        <Badge variant="secondary">{tracks.length} songs indexed</Badge>
      </header>

      <div className="grid gap-6 lg:grid-cols-2">
        <div className="flex flex-col gap-6">
          <Card>
            <CardHeader>
              <CardTitle>Recognize</CardTitle>
              <CardDescription>{statusText}</CardDescription>
            </CardHeader>
            <CardContent className="flex flex-col gap-4">
              <div className="flex gap-2">
                <Button variant={source === "mic" ? "default" : "outline"} onClick={() => setSource("mic")}>
                  Microphone
                </Button>
                <Button variant={source === "tab" ? "default" : "outline"} onClick={() => setSource("tab")}>
                  Tab / system audio
                </Button>
              </div>
              {status === "listening" ? (
                <Button variant="destructive" onClick={stopListening}>
                  Stop listening
                </Button>
              ) : (
                <Button onClick={() => void startListening()}>Listen</Button>
              )}
              {status === "listening" && progress && (
                <p className="text-sm text-muted-foreground">
                  Best so far: <span className="text-foreground">{progress.title}</span> — score {progress.score}
                  {" "}(runner-up {progress.runner_up}) @ {fmtMs(progress.offset_ms)}
                </p>
              )}
              {(status === "matched" || status === "nomatch" || status === "error") && (
                <Badge variant={status === "matched" ? "default" : "destructive"} className="w-fit">
                  {status === "matched" ? "Matched" : status === "nomatch" ? "No match" : "Error"}
                </Badge>
              )}
            </CardContent>
          </Card>

          <Card
            onDragOver={(e) => {
              e.preventDefault()
              setDragOver(true)
            }}
            onDragLeave={() => setDragOver(false)}
            onDrop={(e) => {
              e.preventDefault()
              setDragOver(false)
              void handleFile(e.dataTransfer.files[0])
            }}
            className={dragOver ? "border-primary" : undefined}
          >
            <CardHeader>
              <CardTitle>Add songs</CardTitle>
              <CardDescription>Drop an audio file to fingerprint and index it.</CardDescription>
            </CardHeader>
            <CardContent>
              <Input
                type="file"
                accept="audio/*,.webm"
                disabled={uploading}
                onChange={(e) => void handleFile(e.target.files?.[0])}
              />
            </CardContent>
          </Card>
        </div>

        <div className="flex flex-col gap-6">
          <Card>
            <CardHeader>
              <CardTitle>
                {closeMatches ? "These are some close matches…" : match ? match.title : "Nothing matched yet"}
              </CardTitle>
              <CardDescription>
                {closeMatches
                  ? "No single winner stood out — tap one to play it from its matched spot."
                  : match
                    ? `Match at ${fmtMs(match.offset_ms)} · score ${match.score} · runner-up ${match.runner_up}`
                    : "Play a clip with Listen — the winning song lands here, seeked to the exact spot."}
              </CardDescription>
            </CardHeader>
            <CardContent className="flex flex-col gap-4">
              <audio
                ref={audioRef}
                controls
                className="w-full"
                onTimeUpdate={(e) => setNowSec(e.currentTarget.currentTime)}
              />
              {candidates.length > 1 && (
                <div className="flex flex-col gap-1">
                  <p className="text-xs font-medium text-muted-foreground">
                    {closeMatches ? "Close matches:" : "Also possible:"}
                  </p>
                  {candidates.map((c) => {
                    const selected =
                      match?.song_id === c.song_id && Math.round(match.offset_ms) === Math.round(c.offset_ms)
                    return (
                      <button
                        key={`${c.song_id}-${Math.round(c.offset_ms)}`}
                        className={`flex items-center justify-between gap-3 rounded-md px-2 py-1.5 text-left text-sm hover:bg-accent ${selected ? "bg-accent font-medium" : ""}`}
                        onClick={() => {
                          setMatch(c)
                          setCloseMatches(false)
                          playFrom(c.song_id, c.offset_ms, c.title)
                        }}
                      >
                        <span className="truncate">{c.title}</span>
                        <span className="shrink-0 text-muted-foreground">
                          {fmtMs(c.offset_ms)} · {c.score}
                        </span>
                      </button>
                    )
                  })}
                </div>
              )}
              <div className="max-h-64 overflow-y-auto rounded-md border p-3">
                {lyrics.length === 0 ? (
                  <p className="text-sm text-muted-foreground">No synced lyrics found for this track.</p>
                ) : (
                  lyrics.map((cue, i) => (
                    <p
                      key={i}
                      id={`lyric-${i}`}
                      className={
                        i === activeLyric
                          ? "py-0.5 font-medium text-foreground"
                          : "py-0.5 text-muted-foreground"
                      }
                    >
                      {cue.text || "♪"}
                    </p>
                  ))
                )}
              </div>
            </CardContent>
          </Card>

          <Card>
            <CardHeader>
              <CardTitle>Library</CardTitle>
              <CardDescription>Click a track to play it from the start.</CardDescription>
            </CardHeader>
            <CardContent className="flex max-h-72 flex-col gap-1 overflow-y-auto">
              {tracks.length === 0 ? (
                <p className="text-sm text-muted-foreground">No songs yet — upload one above.</p>
              ) : (
                tracks.map((t) => (
                  <button
                    key={t.song_id}
                    className="flex items-center justify-between gap-3 rounded-md px-2 py-1.5 text-left text-sm hover:bg-accent"
                    onClick={() => {
                      setMatch({
                        song_id: t.song_id,
                        title: t.title,
                        offset_ms: 0,
                        score: 0,
                        runner_up: 0,
                      })
                      setCandidates([])
                      setCloseMatches(false)
                      playFrom(t.song_id, 0, t.title)
                    }}
                  >
                    <span className="truncate">{t.title}</span>
                    <span className="shrink-0 text-muted-foreground">{fmtMs(t.duration_ms)}</span>
                  </button>
                ))
              )}
            </CardContent>
          </Card>
        </div>
      </div>
    </div>
  )
}

export default App
