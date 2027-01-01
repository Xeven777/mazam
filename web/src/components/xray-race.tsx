import { useMemo } from "react"
import { motion } from "motion/react"
import { cn } from "cn"

import { Badge } from "@/components/ui/badge"
import { Card, CardContent } from "@/components/ui/card"
import { Separator } from "@/components/ui/separator"
import { type Candidate, type XrayData, fmtMs, splitTitle } from "@/lib/api"

interface XrayRaceProps {
  candidates: Candidate[]
  xray: XrayData | null
  isListening: boolean
  isMatched: boolean
}

const MIN_MATCH_SCORE = 10
const MIN_WIN_MARGIN = 1.5

export function XrayRace({
  candidates,
  xray,
  isListening,
  isMatched,
}: XrayRaceProps) {
  const maxScore = useMemo(
    () => Math.max(MIN_MATCH_SCORE * 1.5, ...candidates.map((c) => c.score)),
    [candidates]
  )

  const leader = candidates[0] ?? null
  const thresholdScore = leader
    ? Math.max(MIN_MATCH_SCORE, leader.runner_up * MIN_WIN_MARGIN)
    : MIN_MATCH_SCORE
  const thresholdPct = Math.min(100, (thresholdScore / maxScore) * 100)

  const histBins = useMemo(() => {
    const raw = xray?.histogram ?? []
    if (raw.length === 0) return []
    // Sort by offset timestamp so neighboring delta buckets line up as a real histogram.
    return [...raw].sort((a, b) => a.offset_ms - b.offset_ms)
  }, [xray])

  const maxBinScore = useMemo(
    () => Math.max(1, ...histBins.map((b) => b.score)),
    [histBins]
  )

  const winningBin = useMemo(() => {
    if (histBins.length === 0) return null
    return histBins.reduce((best, b) => (b.score > best.score ? b : best), histBins[0])
  }, [histBins])

  return (
    <Card size="sm">
      <CardContent className="flex flex-col gap-5">
        {/* Candidate Confidence Race */}
        <div className="flex flex-col gap-3">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div className="flex items-center gap-2">
              <h2 className="text-sm font-medium">Competing Candidates</h2>
              <Badge
                variant={isMatched ? "default" : isListening ? "secondary" : "outline"}
                className="text-[11px]"
              >
                {isMatched ? "Winner locked" : isListening ? "Racing (~500 ms)" : "Idle"}
              </Badge>
            </div>
            <span className="text-[11px] tabular-nums text-muted-foreground">
              Gate: ≥ {MIN_MATCH_SCORE} votes &amp; {MIN_WIN_MARGIN}× runner-up
            </span>
          </div>

          {candidates.length === 0 ? (
            <div className="flex h-24 items-center justify-center rounded-2xl border border-dashed border-border/70 text-xs text-muted-foreground">
              Waiting for ranked candidates from matcher…
            </div>
          ) : (
            <div className="relative flex flex-col gap-2.5">
              {/* Vertical dashed acceptance gate marker */}
              <div
                className="pointer-events-none absolute inset-y-0 z-10 border-l border-dashed border-foreground/40"
                style={{ left: `${thresholdPct}%` }}
                title={`Acceptance gate: ${thresholdScore.toFixed(1)} votes`}
              />

              {candidates.slice(0, 5).map((c, idx) => {
                const info = splitTitle(c.title)
                const widthPct = Math.max(2, Math.min(100, (c.score / maxScore) * 100))
                const isWinner = idx === 0 && isMatched
                const isLead = idx === 0

                return (
                  <motion.div
                    key={c.song_id}
                    layout
                    transition={{ type: "spring", stiffness: 320, damping: 28 }}
                    className="flex flex-col gap-1"
                  >
                    <div className="flex items-baseline justify-between gap-3 text-xs">
                      <span
                        className={cn(
                          "truncate",
                          isLead ? "font-medium text-foreground" : "text-muted-foreground"
                        )}
                      >
                        <span className="mr-1.5 font-mono text-[10px] text-muted-foreground">
                          #{idx + 1}
                        </span>
                        {info.title}
                        {info.artist && (
                          <span className="font-normal text-muted-foreground">
                            {" "}
                            · {info.artist}
                          </span>
                        )}
                      </span>
                      <span className="shrink-0 font-mono text-[11px] tabular-nums text-muted-foreground">
                        <strong className={cn(isLead && "text-foreground")}>
                          {c.score}
                        </strong>{" "}
                        @ {fmtMs(c.offset_ms)}
                      </span>
                    </div>

                    <div className="h-2.5 w-full overflow-hidden rounded-full bg-muted/80">
                      <motion.div
                        initial={false}
                        animate={{ width: `${widthPct}%` }}
                        transition={{ type: "spring", stiffness: 260, damping: 26 }}
                        className={cn(
                          "h-full rounded-full",
                          isWinner
                            ? "bg-emerald-500"
                            : isLead
                              ? "bg-primary"
                              : "bg-muted-foreground/40"
                        )}
                      />
                    </div>
                  </motion.div>
                )
              })}
            </div>
          )}
        </div>

        <Separator />

        {/* Offset Histogram Spikes */}
        <div className="flex flex-col gap-2.5">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <h2 className="text-sm font-medium">Offset Histogram Spikes</h2>
            {winningBin ? (
              <span className="font-mono text-[11px] tabular-nums text-muted-foreground">
                Peak: <strong className="text-foreground">{winningBin.score}</strong> votes @{" "}
                {fmtMs(winningBin.offset_ms)}
              </span>
            ) : (
              <span className="text-[11px] text-muted-foreground">
                song_frame − clip_frame bins
              </span>
            )}
          </div>

          <div className="flex h-28 items-end gap-1 rounded-2xl border border-border/60 bg-muted/30 px-3 pb-2 pt-4">
            {histBins.length === 0 ? (
              <div className="flex h-full w-full items-center justify-center text-xs text-muted-foreground">
                No offset histogram bins yet
              </div>
            ) : (
              histBins.map((bin, i) => {
                const heightPct = Math.max(6, (bin.score / maxBinScore) * 100)
                const isPeak = winningBin === bin
                return (
                  <motion.div
                    key={`${bin.song_id}-${Math.round(bin.offset_ms)}-${i}`}
                    initial={{ height: 0 }}
                    animate={{ height: `${heightPct}%` }}
                    transition={{ type: "spring", stiffness: 280, damping: 24 }}
                    className={cn(
                      "flex-1 rounded-t-[3px]",
                      isPeak && isMatched
                        ? "bg-emerald-500"
                        : bin.is_leader
                          ? isPeak
                            ? "bg-primary"
                            : "bg-primary/60"
                          : "bg-muted-foreground/35"
                    )}
                    title={`Song #${bin.song_id} @ ${fmtMs(bin.offset_ms)} — ${bin.score} votes`}
                  />
                )
              })
            )}
          </div>

          <div className="flex items-center justify-between text-[10px] text-muted-foreground">
            <span>{histBins.length > 0 ? fmtMs(histBins[0].offset_ms) : "—"}</span>
            <div className="flex items-center gap-3">
              <span className="inline-flex items-center gap-1">
                <span className="size-2 rounded-sm bg-primary" />
                Leader song bins
              </span>
              <span className="inline-flex items-center gap-1">
                <span className="size-2 rounded-sm bg-muted-foreground/40" />
                Rival collisions
              </span>
            </div>
            <span>
              {histBins.length > 0 ? fmtMs(histBins[histBins.length - 1].offset_ms) : "—"}
            </span>
          </div>
        </div>
      </CardContent>
    </Card>
  )
}
