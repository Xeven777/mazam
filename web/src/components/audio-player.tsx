import { useCallback, useEffect, useRef, useState } from "react"
import { HugeiconsIcon } from "@hugeicons/react"
import {
  PauseIcon,
  PlayIcon,
  VolumeHighIcon,
  VolumeMute02Icon,
} from "@hugeicons/core-free-icons"
import { cn } from "cn"

import { Button } from "@/components/ui/button"
import { Slider } from "@/components/ui/slider"
import { fmtSec } from "@/lib/api"

export interface SeekRequest {
  songId: number
  offsetMs: number
  /** Increment to force re-seeking even to the same song and offset. */
  key: number
  autoplay?: boolean
}

interface AudioPlayerProps {
  seekRequest: SeekRequest | null
  matchOffsetMs?: number | null
  onTimeUpdate?: (sec: number) => void
  onPlayingChange?: (playing: boolean) => void
  className?: string
  compact?: boolean
}

export function AudioPlayer({
  seekRequest,
  matchOffsetMs = null,
  onTimeUpdate,
  onPlayingChange,
  className,
  compact = false,
}: AudioPlayerProps) {
  const audioRef = useRef<HTMLAudioElement>(null)
  const loadedSongIdRef = useRef<number | null>(null)
  const pendingSeekRef = useRef<{ sec: number; autoplay: boolean } | null>(null)
  const isScrubbingRef = useRef(false)

  const [playing, setPlaying] = useState(false)
  const [muted, setMuted] = useState(false)
  const [duration, setDuration] = useState(0)
  const [currentTime, setCurrentTime] = useState(0)
  const [scrubTime, setScrubTime] = useState<number | null>(null)

  const applyPendingSeek = useCallback(
    (audio: HTMLAudioElement) => {
      const pending = pendingSeekRef.current
      if (!pending) return
      pendingSeekRef.current = null

      const dur = Number.isFinite(audio.duration) ? audio.duration : 0
      const clamped =
        dur > 0
          ? Math.min(Math.max(0, pending.sec), Math.max(0, dur - 0.05))
          : Math.max(0, pending.sec)

      try {
        audio.currentTime = clamped
        setCurrentTime(clamped)
        onTimeUpdate?.(clamped)
      } catch {
        // Retry on canplay if the element wasn't ready yet.
        pendingSeekRef.current = pending
        return
      }

      if (pending.autoplay) {
        void audio.play().catch(() => {})
      }
    },
    [onTimeUpdate]
  )

  useEffect(() => {
    const audio = audioRef.current
    if (!audio || !seekRequest) return

    const targetSec = Math.max(0, seekRequest.offsetMs / 1000)
    const autoplay = seekRequest.autoplay ?? true
    pendingSeekRef.current = { sec: targetSec, autoplay }

    if (loadedSongIdRef.current !== seekRequest.songId) {
      loadedSongIdRef.current = seekRequest.songId
      setDuration(0)
      setCurrentTime(targetSec)
      setScrubTime(null)
      audio.src = `/audio/${seekRequest.songId}`
      audio.load()
    } else if (audio.readyState >= 1) {
      applyPendingSeek(audio)
    }
  }, [seekRequest, applyPendingSeek])

  const commitSeek = useCallback(
    (nextSec: number) => {
      const audio = audioRef.current
      if (!audio) return
      const clamped =
        duration > 0
          ? Math.min(Math.max(0, nextSec), duration)
          : Math.max(0, nextSec)
      audio.currentTime = clamped
      setCurrentTime(clamped)
      setScrubTime(null)
      onTimeUpdate?.(clamped)
    },
    [duration, onTimeUpdate]
  )

  const togglePlay = useCallback(() => {
    const audio = audioRef.current
    if (!audio || !seekRequest) return
    if (audio.paused) {
      void audio.play().catch(() => {})
    } else {
      audio.pause()
    }
  }, [seekRequest])

  const toggleMute = useCallback(() => {
    const audio = audioRef.current
    if (!audio) return
    audio.muted = !audio.muted
    setMuted(audio.muted)
  }, [])

  const displayTime = scrubTime ?? currentTime
  const matchMarkerPct =
    matchOffsetMs !== null && matchOffsetMs > 0 && duration > 0
      ? Math.min(100, (matchOffsetMs / 1000 / duration) * 100)
      : null

  return (
    <div className={cn("flex flex-col gap-2.5", className)}>
      <audio
        ref={audioRef}
        preload="metadata"
        onLoadedMetadata={(e) => {
          const audio = e.currentTarget
          if (Number.isFinite(audio.duration)) setDuration(audio.duration)
          applyPendingSeek(audio)
        }}
        onDurationChange={(e) => {
          if (Number.isFinite(e.currentTarget.duration)) {
            setDuration(e.currentTarget.duration)
          }
        }}
        onCanPlay={(e) => {
          if (pendingSeekRef.current) applyPendingSeek(e.currentTarget)
        }}
        onTimeUpdate={(e) => {
          if (isScrubbingRef.current) return
          const t = e.currentTarget.currentTime
          setCurrentTime(t)
          onTimeUpdate?.(t)
        }}
        onPlay={() => {
          setPlaying(true)
          onPlayingChange?.(true)
        }}
        onPause={() => {
          setPlaying(false)
          onPlayingChange?.(false)
        }}
        onEnded={() => {
          setPlaying(false)
          onPlayingChange?.(false)
        }}
      />

      <div className={cn("flex items-center gap-3", compact && "gap-2.5")}>
        <Button
          type="button"
          size={compact ? "icon-sm" : "icon"}
          onClick={togglePlay}
          disabled={!seekRequest}
          aria-label={playing ? "Pause" : "Play"}
          className="shrink-0"
        >
          <HugeiconsIcon
            icon={playing ? PauseIcon : PlayIcon}
            strokeWidth={2}
            className={!playing ? "translate-x-[1px]" : undefined}
          />
        </Button>

        <div className="flex min-w-0 flex-1 flex-col gap-1.5">
          <div className="relative flex items-center py-1">
            <Slider
              min={0}
              max={duration > 0 ? duration : 1}
              step={0.1}
              value={[duration > 0 ? Math.min(displayTime, duration) : 0]}
              disabled={!seekRequest || duration <= 0}
              aria-label="Seek position"
              onValueChange={(vals) => {
                const next = Array.isArray(vals) ? vals[0] : vals
                isScrubbingRef.current = true
                setScrubTime(next)
              }}
              onValueCommitted={(vals) => {
                const next = Array.isArray(vals) ? vals[0] : vals
                isScrubbingRef.current = false
                commitSeek(next)
              }}
            />

            {matchMarkerPct !== null && (
              <div
                className="pointer-events-none absolute top-1/2 h-4 w-0.5 -translate-x-1/2 -translate-y-1/2 rounded-full bg-foreground/70"
                style={{ left: `${matchMarkerPct}%` }}
                title={`Matched at ${fmtSec(matchOffsetMs! / 1000)}`}
              />
            )}
          </div>

          <div className="flex items-center justify-between text-xs tabular-nums text-muted-foreground">
            <span>{fmtSec(displayTime)}</span>
            {matchOffsetMs !== null && matchOffsetMs > 0 && !compact && (
              <button
                type="button"
                onClick={() => commitSeek(matchOffsetMs / 1000)}
                className="text-foreground/70 underline-offset-2 transition-colors hover:text-primary hover:underline"
              >
                Jump to match ({fmtSec(matchOffsetMs / 1000)})
              </button>
            )}
            <span>{fmtSec(duration)}</span>
          </div>
        </div>

        <Button
          type="button"
          variant="ghost"
          size={compact ? "icon-sm" : "icon"}
          onClick={toggleMute}
          aria-label={muted ? "Unmute" : "Mute"}
          className="shrink-0 text-muted-foreground hover:text-foreground"
        >
          <HugeiconsIcon
            icon={muted ? VolumeMute02Icon : VolumeHighIcon}
            strokeWidth={1.8}
          />
        </Button>
      </div>
    </div>
  )
}
