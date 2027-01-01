import { HugeiconsIcon } from "@hugeicons/react"
import {
  CheckmarkCircle02Icon,
  MusicNote03Icon,
  PlayIcon,
} from "@hugeicons/core-free-icons"

import { AudioPlayer, type SeekRequest } from "@/components/audio-player"
import { Badge } from "@/components/ui/badge"
import { Card, CardContent } from "@/components/ui/card"
import { Separator } from "@/components/ui/separator"
import { type Candidate, fmtMs, splitTitle } from "@/lib/api"

interface MatchResultProps {
  match: Candidate
  isMatched: boolean
  seekRequest: SeekRequest | null
  onTimeUpdate: (sec: number) => void
  suggestions: Candidate[]
  onSelectCandidate: (candidate: Candidate) => void
}

export function MatchResult({
  match,
  isMatched,
  seekRequest,
  onTimeUpdate,
  suggestions,
  onSelectCandidate,
}: MatchResultProps) {
  const parsed = splitTitle(match.title)

  return (
    <div className="flex flex-col gap-6">
      <Card>
        <CardContent className="flex flex-col gap-6">
          <div className="flex items-start gap-4">
            <div className="flex size-16 shrink-0 items-center justify-center rounded-3xl bg-primary/10 text-primary sm:size-20">
              <HugeiconsIcon
                icon={MusicNote03Icon}
                strokeWidth={1.8}
                className="size-8 sm:size-9"
              />
            </div>

            <div className="flex min-w-0 flex-1 flex-col gap-1.5">
              <div className="flex flex-wrap items-center gap-2">
                <Badge variant={isMatched ? "default" : "secondary"}>
                  <HugeiconsIcon icon={CheckmarkCircle02Icon} strokeWidth={2} />
                  {isMatched ? "Matched" : "Selected"}
                </Badge>
                <span className="text-xs tabular-nums text-muted-foreground">
                  at {fmtMs(match.offset_ms)}
                </span>
              </div>

              <h1 className="truncate text-2xl font-semibold tracking-tight sm:text-3xl">
                {parsed.title}
              </h1>
              {parsed.artist && (
                <p className="truncate text-sm text-muted-foreground sm:text-base">
                  {parsed.artist}
                </p>
              )}
            </div>
          </div>

          <Separator />

          <div className="flex flex-col gap-3">
            <AudioPlayer
              seekRequest={seekRequest}
              matchOffsetMs={match.offset_ms}
              onTimeUpdate={onTimeUpdate}
            />

            {match.score > 0 && (
              <p className="text-xs tabular-nums text-muted-foreground">
                Score {match.score}
                {match.runner_up > 0 ? ` · Runner-up ${match.runner_up}` : ""}
              </p>
            )}
          </div>
        </CardContent>
      </Card>

      {/* Only rendered when score gap < 1.8×; winner is always excluded */}
      {suggestions.length > 0 && (
        <Card size="sm">
          <CardContent className="flex flex-col gap-2.5">
            <div className="flex items-baseline justify-between">
              <h2 className="text-sm font-medium">Close alternatives</h2>
              <span className="text-xs text-muted-foreground">Narrow score margin</span>
            </div>
            <div className="flex flex-col gap-1">
              {suggestions.map((c) => {
                const info = splitTitle(c.title)
                return (
                  <button
                    key={c.song_id}
                    type="button"
                    onClick={() => onSelectCandidate(c)}
                    className="group flex items-center justify-between gap-3 rounded-2xl px-3 py-2 text-left transition-colors hover:bg-accent"
                  >
                    <div className="flex min-w-0 items-center gap-2.5">
                      <span className="flex size-7 shrink-0 items-center justify-center rounded-full bg-muted text-muted-foreground transition-colors group-hover:bg-primary group-hover:text-primary-foreground">
                        <HugeiconsIcon
                          icon={PlayIcon}
                          strokeWidth={2}
                          className="size-3 translate-x-[0.5px]"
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
                      {fmtMs(c.offset_ms)} · {c.score}
                    </span>
                  </button>
                )
              })}
            </div>
          </CardContent>
        </Card>
      )}
    </div>
  )
}
