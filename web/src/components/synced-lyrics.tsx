import { useEffect, useMemo, useRef } from "react"
import { AnimatePresence, motion, useReducedMotion } from "motion/react"
import { cn } from "cn"

import { Badge } from "@/components/ui/badge"
import { Button } from "@/components/ui/button"
import { Card, CardContent } from "@/components/ui/card"
import { Slider } from "@/components/ui/slider"
import type { LyricCue } from "@/lib/api"

export const LYRIC_OFFSET_MIN = -5
export const LYRIC_OFFSET_MAX = 5

function fmtOffset(sec: number): string {
  const rounded = Math.round(sec * 10) / 10
  if (Object.is(rounded, -0) || rounded === 0) return "0.0s"
  return `${rounded > 0 ? "+" : ""}${rounded.toFixed(1)}s`
}

interface SyncedLyricsProps {
  lyrics: LyricCue[]
  loading: boolean
  nowSec: number
  offsetSec: number
  onOffsetChange: (next: number) => void
  onSeekToCue: (sec: number) => void
}

export function SyncedLyrics({
  lyrics,
  loading,
  nowSec,
  offsetSec,
  onOffsetChange,
  onSeekToCue,
}: SyncedLyricsProps) {
  const containerRef = useRef<HTMLDivElement>(null)
  const reduceMotion = useReducedMotion()

  const activeLyric = useMemo(() => {
    let idx = -1
    for (let i = 0; i < lyrics.length; i++) {
      if (lyrics[i].t + offsetSec <= nowSec + 0.15) idx = i
      else break
    }
    return idx
  }, [lyrics, nowSec, offsetSec])

  useEffect(() => {
    if (activeLyric < 0) return
    const raf = requestAnimationFrame(() => {
      const el = document.getElementById(`lyric-${activeLyric}`)
      const container = containerRef.current
      if (!el || !container) return
      const targetTop =
        el.offsetTop - container.clientHeight / 2 + el.clientHeight / 2
      container.scrollTo({
        top: Math.max(0, targetTop),
        behavior: reduceMotion ? "auto" : "smooth",
      })
    })
    return () => cancelAnimationFrame(raf)
  }, [activeLyric, reduceMotion])

  return (
    <Card className="flex flex-col">
      <CardContent className="flex flex-1 flex-col gap-3">
        <div className="flex items-baseline justify-between gap-2">
          <h2 className="text-sm font-medium">Synced lyrics</h2>
          {lyrics.length > 0 && (
            <span className="text-xs text-muted-foreground">Click a line to seek</span>
          )}
        </div>

        {/* Subtitle / lyrics sync offset control */}
        <div
          className="flex flex-col gap-2 rounded-2xl bg-muted/45 px-3 py-2.5"
          title="Negative shows lyrics earlier; positive delays them."
        >
          <div className="flex items-center justify-between gap-2">
            <span className="text-xs text-muted-foreground">Sync offset</span>
            <div className="flex items-center gap-1">
              <Button
                type="button"
                variant="ghost"
                size="xs"
                onClick={() => onOffsetChange(offsetSec - 0.5)}
                aria-label="Show lyrics 0.5s earlier"
                className="h-6 px-2 font-mono text-[11px]"
              >
                −0.5s
              </Button>
              <Badge
                variant={offsetSec === 0 ? "outline" : "secondary"}
                className="cursor-pointer font-mono tabular-nums"
                onClick={() => onOffsetChange(0)}
                title="Click to reset offset to 0.0s"
              >
                {fmtOffset(offsetSec)}
              </Badge>
              <Button
                type="button"
                variant="ghost"
                size="xs"
                onClick={() => onOffsetChange(offsetSec + 0.5)}
                aria-label="Delay lyrics by 0.5s"
                className="h-6 px-2 font-mono text-[11px]"
              >
                +0.5s
              </Button>
            </div>
          </div>
          <Slider
            min={LYRIC_OFFSET_MIN}
            max={LYRIC_OFFSET_MAX}
            step={0.1}
            value={[offsetSec]}
            aria-label="Subtitle sync offset in seconds"
            onValueChange={(vals) => {
              const next = Array.isArray(vals) ? vals[0] : vals
              onOffsetChange(next)
            }}
          />
        </div>

        <div
          ref={containerRef}
          className="relative max-h-[380px] min-h-[220px] overflow-y-auto pr-2 [mask-image:linear-gradient(to_bottom,transparent,black_12%,black_88%,transparent)]"
        >
          <AnimatePresence mode="wait">
            {loading ? (
              <motion.div
                key="loading"
                initial={{ opacity: 0 }}
                animate={{ opacity: 1 }}
                exit={{ opacity: 0 }}
                transition={{ duration: 0.2 }}
                className="flex h-full min-h-[200px] items-center justify-center"
              >
                <p className="text-sm text-muted-foreground">Looking up lyrics…</p>
              </motion.div>
            ) : lyrics.length === 0 ? (
              <motion.div
                key="empty"
                initial={{ opacity: 0 }}
                animate={{ opacity: 1 }}
                exit={{ opacity: 0 }}
                transition={{ duration: 0.2 }}
                className="flex h-full min-h-[200px] items-center justify-center"
              >
                <p className="text-sm text-muted-foreground">
                  No synced lyrics found for this track.
                </p>
              </motion.div>
            ) : (
              <motion.div
                key="lines"
                initial={reduceMotion ? false : { opacity: 0, y: 8 }}
                animate={{ opacity: 1, y: 0 }}
                exit={{ opacity: 0 }}
                transition={{ duration: 0.3, ease: [0.22, 1, 0.36, 1] }}
                className="flex flex-col gap-1.5 py-12"
              >
                {lyrics.map((cue, i) => {
                  const isActive = i === activeLyric
                  const hasActive = activeLyric >= 0
                  const dist = hasActive ? Math.abs(i - activeLyric) : 0
                  const targetOpacity = !hasActive
                    ? 0.75
                    : isActive
                      ? 1
                      : dist === 1
                        ? 0.65
                        : dist === 2
                          ? 0.46
                          : 0.32
                  const targetBlur = !hasActive || isActive || dist === 1
                    ? "blur(0px)"
                    : dist === 2
                      ? "blur(0.45px)"
                      : "blur(0.85px)"

                  return (
                    <motion.button
                      key={`${cue.t}-${i}`}
                      id={`lyric-${i}`}
                      type="button"
                      onClick={() => onSeekToCue(cue.t)}
                      initial={false}
                      animate={
                        reduceMotion
                          ? { opacity: targetOpacity }
                          : {
                              opacity: targetOpacity,
                              scale: isActive ? 1.02 : dist === 1 ? 0.99 : 0.975,
                              x: isActive ? 10 : 0,
                              filter: targetBlur,
                            }
                      }
                      transition={
                        reduceMotion
                          ? { duration: 0.15 }
                          : {
                              type: "spring",
                              stiffness: 220,
                              damping: 28,
                              mass: 0.85,
                            }
                      }
                      whileHover={
                        reduceMotion
                          ? undefined
                          : { opacity: 0.95, filter: "blur(0px)", x: isActive ? 10 : 4 }
                      }
                      className={cn(
                        "group relative origin-left rounded-xl px-2.5 py-1.5 text-left transition-colors hover:bg-muted/50",
                        isActive
                          ? "text-base font-semibold text-foreground sm:text-lg"
                          : "text-sm font-medium text-muted-foreground sm:text-[15px]"
                      )}
                    >
                      {isActive && (
                        <motion.span
                          layoutId="lyric-active-indicator"
                          aria-hidden
                          transition={{
                            type: "spring",
                            stiffness: 340,
                            damping: 30,
                          }}
                          className="absolute left-0 top-1/2 h-5 w-1 -translate-y-1/2 rounded-full bg-primary"
                        />
                      )}
                      {cue.text || "♪"}
                    </motion.button>
                  )
                })}
              </motion.div>
            )}
          </AnimatePresence>
        </div>
      </CardContent>
    </Card>
  )
}
