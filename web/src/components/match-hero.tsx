import { Link } from "react-router"
import { AnimatePresence, motion } from "motion/react"
import { HugeiconsIcon } from "@hugeicons/react"
import {
  ArrowRight01Icon,
  AudioWaveformIcon,
  HeadphonesIcon,
  Mic01Icon,
  PlayIcon,
  StopIcon,
} from "@hugeicons/core-free-icons"
import { cn } from "cn"

import { Card, CardContent } from "@/components/ui/card"
import { ToggleGroup, ToggleGroupItem } from "@/components/ui/toggle-group"
import { type Candidate, fmtMs, splitTitle } from "@/lib/api"

export type MatchSource = "mic" | "tab"

interface MatchHeroProps {
  isListening: boolean
  isNoMatch: boolean
  isIdle: boolean
  statusText: string
  source: MatchSource
  onSourceChange: (source: MatchSource) => void
  onStart: () => void
  onStop: () => void
  level: number
  elapsedMs: number
  progress: Candidate | null
  suggestions: Candidate[]
  onSelectCandidate: (candidate: Candidate) => void
  showEmptyLibraryHint: boolean
}

export function MatchHero({
  isListening,
  isNoMatch,
  isIdle,
  statusText,
  source,
  onSourceChange,
  onStart,
  onStop,
  level,
  elapsedMs,
  progress,
  suggestions,
  onSelectCandidate,
  showEmptyLibraryHint,
}: MatchHeroProps) {
  return (
    <motion.section
      key="hero"
      initial={{ opacity: 0, y: 12 }}
      animate={{ opacity: 1, y: 0 }}
      exit={{ opacity: 0, y: -12 }}
      transition={{ duration: 0.25, ease: "easeOut" }}
      className="flex flex-col items-center gap-8 pt-4 text-center sm:pt-8"
    >
      <div className="flex max-w-md flex-col items-center gap-2">
        <h1 className="text-3xl font-semibold tracking-tight sm:text-4xl">
          {isListening ? "Listening…" : "Identify any song"}
        </h1>
        <p className="text-sm text-muted-foreground sm:text-base">{statusText}</p>
      </div>

      <ToggleGroup
        variant="outline"
        spacing={0}
        value={[source]}
        onValueChange={(vals) => {
          const next = vals[0]
          if (next === "mic" || next === "tab") onSourceChange(next)
        }}
        aria-label="Audio input source"
      >
        <ToggleGroupItem value="mic" disabled={isListening}>
          <HugeiconsIcon icon={Mic01Icon} strokeWidth={1.8} />
          Microphone
        </ToggleGroupItem>
        <ToggleGroupItem value="tab" disabled={isListening}>
          <HugeiconsIcon icon={HeadphonesIcon} strokeWidth={1.8} />
          Tab audio
        </ToggleGroupItem>
      </ToggleGroup>

      {/* Focal Listen Orb */}
      <div className="relative flex size-52 items-center justify-center sm:size-60">
        {isListening && (
          <>
            <motion.span
              aria-hidden
              className="absolute inset-0 rounded-full bg-primary/15"
              animate={{
                scale: [1, 1.2 + level * 0.28, 1],
                opacity: [0.45, 0.12, 0.45],
              }}
              transition={{ duration: 1.8, repeat: Infinity, ease: "easeInOut" }}
            />
            <motion.span
              aria-hidden
              className="absolute inset-3 rounded-full border border-primary/35"
              animate={{
                scale: [1, 1.12 + level * 0.2, 1],
                opacity: [0.7, 0.2, 0.7],
              }}
              transition={{ duration: 1.4, repeat: Infinity, ease: "easeInOut", delay: 0.2 }}
            />
          </>
        )}

        <motion.button
          type="button"
          whileHover={{ scale: 1.03 }}
          whileTap={{ scale: 0.96 }}
          onClick={() => (isListening ? onStop() : onStart())}
          aria-label={isListening ? "Stop listening" : "Start listening"}
          className={cn(
            "relative z-10 flex size-36 flex-col items-center justify-center gap-2 rounded-full shadow-xl transition-colors focus-visible:outline-none focus-visible:ring-4 focus-visible:ring-ring/40 sm:size-40",
            isListening
              ? "bg-destructive text-white shadow-destructive/25 hover:bg-destructive/90"
              : "bg-primary text-primary-foreground shadow-primary/30 hover:bg-primary/90"
          )}
        >
          <HugeiconsIcon
            icon={isListening ? StopIcon : AudioWaveformIcon}
            strokeWidth={2}
            className="size-10"
          />
          <span className="text-sm font-medium tracking-wide">
            {isListening ? "Stop" : "Listen"}
          </span>
        </motion.button>
      </div>

      {/* Live progress chip while listening */}
      <AnimatePresence>
        {isListening && (
          <motion.div
            initial={{ opacity: 0, y: 8 }}
            animate={{ opacity: 1, y: 0 }}
            exit={{ opacity: 0, y: 4 }}
            className="flex min-h-9 items-center gap-3 rounded-full border border-border/70 bg-card px-4 py-1.5 text-sm shadow-sm"
          >
            <span className="size-2 animate-pulse rounded-full bg-primary" />
            {progress ? (
              <span className="flex items-center gap-2 text-muted-foreground">
                <span className="max-w-52 truncate font-medium text-foreground">
                  {splitTitle(progress.title).title}
                </span>
                <span className="text-xs tabular-nums">
                  {fmtMs(progress.offset_ms)} · score {progress.score}
                </span>
              </span>
            ) : (
              <span className="tabular-nums text-muted-foreground">
                Listening {elapsedMs > 0 ? `(${(elapsedMs / 1000).toFixed(1)}s)` : "…"}
              </span>
            )}
          </motion.div>
        )}
      </AnimatePresence>

      {/* Close matches when no confident winner was found */}
      {isNoMatch && suggestions.length > 0 && (
        <Card className="w-full max-w-xl text-left">
          <CardContent className="flex flex-col gap-3">
            <div>
              <h2 className="text-base font-medium">Closest possibilities</h2>
              <p className="text-xs text-muted-foreground">
                No single winner cleared the margin — tap one to play from its matched spot.
              </p>
            </div>
            <div className="flex flex-col gap-1">
              {suggestions.map((c) => {
                const info = splitTitle(c.title)
                return (
                  <button
                    key={c.song_id}
                    type="button"
                    onClick={() => onSelectCandidate(c)}
                    className="group flex items-center justify-between gap-3 rounded-2xl px-3 py-2.5 text-left transition-colors hover:bg-accent"
                  >
                    <div className="flex min-w-0 items-center gap-3">
                      <span className="flex size-8 shrink-0 items-center justify-center rounded-full bg-muted text-muted-foreground transition-colors group-hover:bg-primary group-hover:text-primary-foreground">
                        <HugeiconsIcon
                          icon={PlayIcon}
                          strokeWidth={2}
                          className="size-3.5 translate-x-[0.5px]"
                        />
                      </span>
                      <div className="min-w-0">
                        <p className="truncate text-sm font-medium">{info.title}</p>
                        {info.artist && (
                          <p className="truncate text-xs text-muted-foreground">{info.artist}</p>
                        )}
                      </div>
                    </div>
                    <span className="shrink-0 text-xs tabular-nums text-muted-foreground">
                      {fmtMs(c.offset_ms)} · score {c.score}
                    </span>
                  </button>
                )
              })}
            </div>
          </CardContent>
        </Card>
      )}

      {showEmptyLibraryHint && isIdle && (
        <Link
          to="/admin"
          className="inline-flex items-center gap-1.5 rounded-full border border-border/80 bg-card px-4 py-2 text-sm text-muted-foreground transition-colors hover:border-primary/40 hover:text-foreground"
        >
          <span>No songs indexed yet — add tracks in Admin</span>
          <HugeiconsIcon icon={ArrowRight01Icon} strokeWidth={1.8} className="size-3.5" />
        </Link>
      )}
    </motion.section>
  )
}
