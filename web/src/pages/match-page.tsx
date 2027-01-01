import { useCallback, useEffect, useMemo, useRef, useState } from "react"
import { useOutletContext } from "react-router"
import { AnimatePresence, motion } from "motion/react"
import { HugeiconsIcon } from "@hugeicons/react"
import { AlertCircleIcon, AudioWaveformIcon } from "@hugeicons/core-free-icons"

import type { AppOutletContext } from "@/components/app-shell"
import type { SeekRequest } from "@/components/audio-player"
import { MatchHero, type MatchSource } from "@/components/match-hero"
import { MatchResult } from "@/components/match-result"
import {
  LYRIC_OFFSET_MAX,
  LYRIC_OFFSET_MIN,
  SyncedLyrics,
} from "@/components/synced-lyrics"
import { XrayRace } from "@/components/xray-race"
import { XraySpectrogram } from "@/components/xray-spectrogram"
import { Button } from "@/components/ui/button"
import { ToggleGroup, ToggleGroupItem } from "@/components/ui/toggle-group"
import {
  type Candidate,
  type LyricCue,
  type WsMsg,
  type XrayData,
  fetchLyrics,
  getSuggestions,
} from "@/lib/api"

type Status = "idle" | "listening" | "matched" | "nomatch" | "error"
type ViewMode = "clean" | "xray"

const SAMPLE_RATE = 11025
const CHUNK_SAMPLES = 5512 // ~500 ms at 11025 Hz
const MIC_GATE_RMS = 0.012
const LYRIC_OFFSET_KEY = "mazam-lyric-offset-sec"
const VIEW_MODE_KEY = "mazam-view-mode"

function loadViewMode(): ViewMode {
  try {
    return localStorage.getItem(VIEW_MODE_KEY) === "xray" ? "xray" : "clean"
  } catch {
    return "clean"
  }
}

function loadLyricOffset(): number {
  try {
    const raw = localStorage.getItem(LYRIC_OFFSET_KEY)
    const parsed = raw !== null ? Number(raw) : NaN
    if (
      Number.isFinite(parsed) &&
      parsed >= LYRIC_OFFSET_MIN &&
      parsed <= LYRIC_OFFSET_MAX
    ) {
      return Math.round(parsed * 10) / 10
    }
  } catch {
    // ignore storage errors
  }
  return 0
}

export function MatchPage() {
  const { tracks, tracksError } = useOutletContext<AppOutletContext>()

  const [status, setStatus] = useState<Status>("idle")
  const [statusText, setStatusText] = useState(
    "Tap to identify what's playing around you."
  )
  const [source, setSource] = useState<MatchSource>("mic")
  const [viewMode, setViewMode] = useState<ViewMode>(loadViewMode)
  const [level, setLevel] = useState(0)
  const [elapsedMs, setElapsedMs] = useState(0)

  const [progress, setProgress] = useState<Candidate | null>(null)
  const [match, setMatch] = useState<Candidate | null>(null)
  const [candidates, setCandidates] = useState<Candidate[]>([])
  const [xray, setXray] = useState<XrayData | null>(null)
  const [xraySessionKey, setXraySessionKey] = useState(0)
  const [seekRequest, setSeekRequest] = useState<SeekRequest | null>(null)
  const [lyrics, setLyrics] = useState<LyricCue[]>([])
  const [lyricsLoading, setLyricsLoading] = useState(false)
  const [lyricOffsetSec, setLyricOffsetSec] = useState<number>(loadLyricOffset)
  const [nowSec, setNowSec] = useState(0)

  const ctxRef = useRef<AudioContext | null>(null)
  const analyserRef = useRef<AnalyserNode | null>(null)
  const streamRef = useRef<MediaStream | null>(null)
  const procRef = useRef<ScriptProcessorNode | null>(null)
  const wsRef = useRef<WebSocket | null>(null)
  const pendingRef = useRef<Float32Array[]>([])
  const pendingLenRef = useRef(0)
  const seekCounterRef = useRef(0)
  const loadedLyricTitleRef = useRef<string | null>(null)

  useEffect(() => {
    try {
      localStorage.setItem(LYRIC_OFFSET_KEY, String(lyricOffsetSec))
    } catch {
      // ignore storage errors
    }
  }, [lyricOffsetSec])

  useEffect(() => {
    try {
      localStorage.setItem(VIEW_MODE_KEY, viewMode)
    } catch {
      // ignore storage errors
    }
  }, [viewMode])

  const cleanupCapture = useCallback(() => {
    procRef.current?.disconnect()
    procRef.current = null
    analyserRef.current?.disconnect()
    analyserRef.current = null
    streamRef.current?.getTracks().forEach((t) => t.stop())
    streamRef.current = null
    void ctxRef.current?.close().catch(() => {})
    ctxRef.current = null
    const ws = wsRef.current
    wsRef.current = null
    if (ws && ws.readyState <= WebSocket.OPEN) ws.close()
    pendingRef.current = []
    pendingLenRef.current = 0
    setLevel(0)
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

  const loadLyricsFor = useCallback(
    (songId: number, title: string) => {
      if (loadedLyricTitleRef.current === title) return
      loadedLyricTitleRef.current = title
      setLyrics([])
      setLyricsLoading(true)
      const trackDurationMs = tracks.find(
        (t) => t.song_id === songId
      )?.duration_ms
      void fetchLyrics(title, trackDurationMs)
        .then((cues) => {
          if (loadedLyricTitleRef.current === title) setLyrics(cues)
        })
        .finally(() => {
          if (loadedLyricTitleRef.current === title) setLyricsLoading(false)
        })
    },
    [tracks]
  )

  const selectCandidate = useCallback(
    (candidate: Candidate, autoplay = true) => {
      const safeOffset = Math.max(0, candidate.offset_ms)
      setMatch(candidate)
      seekCounterRef.current += 1
      setSeekRequest({
        songId: candidate.song_id,
        offsetMs: safeOffset,
        key: seekCounterRef.current,
        autoplay,
      })
      loadLyricsFor(candidate.song_id, candidate.title)
    },
    [loadLyricsFor]
  )

  const seekToLyric = useCallback(
    (sec: number) => {
      if (!match) return
      seekCounterRef.current += 1
      setSeekRequest({
        songId: match.song_id,
        offsetMs: Math.max(0, (sec + lyricOffsetSec) * 1000),
        key: seekCounterRef.current,
        autoplay: true,
      })
    },
    [match, lyricOffsetSec]
  )

  const updateLyricOffset = useCallback((next: number) => {
    setLyricOffsetSec(
      Math.max(
        LYRIC_OFFSET_MIN,
        Math.min(LYRIC_OFFSET_MAX, Math.round(next * 10) / 10)
      )
    )
  }, [])

  const startListening = useCallback(async () => {
    cleanupCapture()
    setMatch(null)
    setProgress(null)
    setCandidates([])
    setXray(null)
    setXraySessionKey((k) => k + 1)
    setLyrics([])
    setLyricsLoading(false)
    loadedLyricTitleRef.current = null
    setSeekRequest(null)
    setElapsedMs(0)
    setNowSec(0)
    setStatus("listening")
    setStatusText(
      source === "mic"
        ? "Listening via microphone…"
        : "Listening to tab / system audio…"
    )

    try {
      const stream =
        source === "mic"
          ? await navigator.mediaDevices.getUserMedia({
              // Music, not voice: disable browser DSP that distorts music peaks.
              audio: {
                echoCancellation: false,
                noiseSuppression: false,
                autoGainControl: false,
              },
            })
          : await navigator.mediaDevices.getDisplayMedia({
              audio: true,
              video: true,
            })
      streamRef.current = stream

      stream.getAudioTracks().forEach((t) => {
        t.addEventListener("ended", () => {
          cleanupCapture()
          setStatus((curr) => (curr === "listening" ? "idle" : curr))
          setStatusText("Audio stream ended.")
        })
      })

      const ctx = new AudioContext({ sampleRate: SAMPLE_RATE })
      ctxRef.current = ctx
      await ctx.resume()

      const ws = new WebSocket(
        `${location.protocol === "https:" ? "wss" : "ws"}://${location.host}/match`
      )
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
          setStatusText("Waiting for music — turn it up or move closer…")
        } else if (msg.type === "progress") {
          setElapsedMs(msg.elapsed_ms)
          setProgress(msg.candidates[0] ?? null)
          setCandidates(msg.candidates)
          if (msg.xray) setXray(msg.xray)
          setStatusText("Matching audio fingerprints…")
        } else if (msg.type === "match") {
          cleanupCapture()
          const cands = msg.candidates?.length ? msg.candidates : [msg.match]
          setCandidates(cands)
          if (msg.xray) setXray(msg.xray)
          setElapsedMs(msg.elapsed_ms)
          setProgress(null)
          setStatus("matched")
          setStatusText("Match found.")
          selectCandidate(msg.match, true)
        } else if (msg.type === "no_match") {
          cleanupCapture()
          setProgress(null)
          setStatus("nomatch")
          const cands = msg.candidates ?? []
          setCandidates(cands)
          if (msg.xray) setXray(msg.xray)
          setMatch(null)
          setStatusText(
            cands.length > 0
              ? "Couldn't lock a clear winner — try one of these close matches."
              : `No match (${msg.reason ?? "unknown song"}). Try a longer listen or quieter room.`
          )
        }
      }

      ws.onerror = () => {
        cleanupCapture()
        setStatus("error")
        setStatusText(
          "WebSocket error — make sure fp-server is running on :3100."
        )
      }

      const src = ctx.createMediaStreamSource(stream)
      const analyser = ctx.createAnalyser()
      analyser.fftSize = 1024
      analyser.smoothingTimeConstant = 0.2
      analyserRef.current = analyser
      src.connect(analyser)

      const proc = ctx.createScriptProcessor(4096, 1, 1)
      procRef.current = proc
      proc.onaudioprocess = (e) => {
        const socket = wsRef.current
        if (!socket || socket.readyState !== WebSocket.OPEN) return
        const input = e.inputBuffer.getChannelData(0)

        let frameSq = 0
        for (let i = 0; i < input.length; i++) frameSq += input[i] * input[i]
        const frameRms = Math.sqrt(frameSq / input.length)
        setLevel(
          frameRms >= MIC_GATE_RMS
            ? Math.min(1, (frameRms - MIC_GATE_RMS) * 14)
            : 0
        )

        pendingRef.current.push(new Float32Array(input))
        pendingLenRef.current += input.length
        while (pendingLenRef.current >= CHUNK_SAMPLES) {
          const chunk = takeSamples(CHUNK_SAMPLES)
          let sumSq = 0
          for (let i = 0; i < chunk.length; i++) sumSq += chunk[i] * chunk[i]
          const rms = Math.sqrt(sumSq / chunk.length)
          if (rms >= MIC_GATE_RMS) socket.send(chunk.buffer)
        }
      }
      src.connect(proc)
      proc.connect(ctx.destination)
    } catch (e) {
      cleanupCapture()
      setStatus("error")
      setStatusText(
        `Could not start capture: ${e instanceof Error ? e.message : String(e)}`
      )
    }
  }, [cleanupCapture, selectCandidate, source])

  const stopListening = useCallback(() => {
    const ws = wsRef.current
    if (ws && ws.readyState === WebSocket.OPEN) {
      try {
        ws.send("stop")
        setStatusText("Checking best matches…")
        return
      } catch {
        // fall through to cleanup
      }
    }
    cleanupCapture()
    setStatus("idle")
    setStatusText("Stopped listening.")
  }, [cleanupCapture])

  const suggestions = useMemo(
    () => getSuggestions(match, candidates),
    [match, candidates]
  )
  const isListening = status === "listening"

  const xrayPanels = viewMode === "xray" && (
    <div className="grid w-full gap-6 text-left lg:grid-cols-2">
      <XraySpectrogram
        analyserRef={analyserRef}
        isListening={isListening}
        xray={xray}
        sessionKey={xraySessionKey}
      />
      <XrayRace
        candidates={candidates}
        xray={xray}
        isListening={isListening}
        isMatched={status === "matched"}
      />
    </div>
  )

  return (
    <div className="flex flex-col gap-6">
      <div className="flex items-center justify-end">
        <ToggleGroup
          variant="outline"
          size="sm"
          spacing={0}
          value={[viewMode]}
          onValueChange={(vals) => {
            const next = vals[0]
            if (next === "clean" || next === "xray") setViewMode(next)
          }}
          aria-label="Interface mode"
        >
          <ToggleGroupItem value="clean">Clean</ToggleGroupItem>
          <ToggleGroupItem value="xray">X-Ray</ToggleGroupItem>
        </ToggleGroup>
      </div>

      {tracksError && (
        <div className="flex items-center gap-2.5 rounded-2xl border border-destructive/30 bg-destructive/10 px-4 py-3 text-sm text-destructive">
          <HugeiconsIcon
            icon={AlertCircleIcon}
            strokeWidth={1.8}
            className="size-4 shrink-0"
          />
          <span>{tracksError}</span>
        </div>
      )}

      <AnimatePresence mode="wait">
        {!match ? (
          <div key="hero-wrap" className="flex flex-col gap-8">
            <MatchHero
              isListening={isListening}
              isNoMatch={status === "nomatch"}
              isIdle={status === "idle"}
              statusText={statusText}
              source={source}
              onSourceChange={setSource}
              onStart={() => void startListening()}
              onStop={stopListening}
              level={level}
              elapsedMs={elapsedMs}
              progress={progress}
              suggestions={suggestions}
              onSelectCandidate={(c) => selectCandidate(c, true)}
              showEmptyLibraryHint={!tracksError && tracks.length === 0}
            />
            {xrayPanels}
          </div>
        ) : (
          <motion.section
            key="result"
            initial={{ opacity: 0, y: 12 }}
            animate={{ opacity: 1, y: 0 }}
            exit={{ opacity: 0, y: -12 }}
            transition={{ duration: 0.25, ease: "easeOut" }}
            className="flex flex-col gap-6"
          >
            <div className="flex flex-wrap items-center justify-between gap-3">
              <div className="flex items-center gap-2">
                <Button
                  type="button"
                  onClick={() => void startListening()}
                  className="gap-2"
                >
                  <HugeiconsIcon icon={AudioWaveformIcon} strokeWidth={2} />
                  Listen again
                </Button>
                <ToggleGroup
                  variant="outline"
                  size="sm"
                  spacing={0}
                  value={[source]}
                  onValueChange={(vals) => {
                    const next = vals[0]
                    if (next === "mic" || next === "tab") setSource(next)
                  }}
                  aria-label="Audio input source"
                >
                  <ToggleGroupItem value="mic">Mic</ToggleGroupItem>
                  <ToggleGroupItem value="tab">Tab</ToggleGroupItem>
                </ToggleGroup>
              </div>
              <p className="text-xs text-muted-foreground">{statusText}</p>
            </div>

            <div className="grid gap-6 lg:grid-cols-[1.15fr_0.85fr]">
              <MatchResult
                match={match}
                isMatched={status === "matched"}
                seekRequest={seekRequest}
                onTimeUpdate={setNowSec}
                suggestions={suggestions}
                onSelectCandidate={(c) => selectCandidate(c, true)}
              />
              <SyncedLyrics
                lyrics={lyrics}
                loading={lyricsLoading}
                nowSec={nowSec}
                offsetSec={lyricOffsetSec}
                onOffsetChange={updateLyricOffset}
                onSeekToCue={seekToLyric}
              />
            </div>

            {xrayPanels}
          </motion.section>
        )}
      </AnimatePresence>
    </div>
  )
}
