import { useCallback, useMemo, useRef, useState } from "react"
import { useOutletContext } from "react-router"
import { HugeiconsIcon } from "@hugeicons/react"
import {
  AlertCircleIcon,
  CheckmarkCircle02Icon,
  FingerPrintIcon,
  PlayIcon,
  RefreshIcon,
  Search01Icon,
  Upload04Icon,
} from "@hugeicons/core-free-icons"
import { cn } from "cn"

import type { AppOutletContext } from "@/components/app-shell"
import { AudioPlayer, type SeekRequest } from "@/components/audio-player"
import { Badge } from "@/components/ui/badge"
import { Button } from "@/components/ui/button"
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card"
import { Input } from "@/components/ui/input"
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table"
import { type Track, fmtMs, splitTitle, uploadTrack } from "@/lib/api"

interface UploadEntry {
  id: string
  fileName: string
  status: "uploading" | "indexed" | "duplicate" | "error"
  detail: string
  fingerprintCount?: number
  songId?: number
}

export function AdminPage() {
  const { tracks, tracksLoading, tracksError, refreshTracks } =
    useOutletContext<AppOutletContext>()

  const [dragOver, setDragOver] = useState(false)
  const [uploads, setUploads] = useState<UploadEntry[]>([])
  const [query, setQuery] = useState("")
  const [activeTrack, setActiveTrack] = useState<Track | null>(null)
  const [seekRequest, setSeekRequest] = useState<SeekRequest | null>(null)
  const fileInputRef = useRef<HTMLInputElement>(null)
  const seekCounterRef = useRef(0)

  const totalFingerprints = useMemo(
    () => tracks.reduce((sum, t) => sum + t.fingerprint_count, 0),
    [tracks]
  )
  const totalDurationMs = useMemo(
    () => tracks.reduce((sum, t) => sum + t.duration_ms, 0),
    [tracks]
  )

  const filteredTracks = useMemo(() => {
    const q = query.trim().toLowerCase()
    if (!q) return tracks
    return tracks.filter(
      (t) => t.title.toLowerCase().includes(q) || String(t.song_id).includes(q)
    )
  }, [tracks, query])

  const handleFiles = useCallback(
    async (fileList: FileList | File[] | null) => {
      if (!fileList || fileList.length === 0) return
      const files = Array.from(fileList)

      for (const file of files) {
        const id = `${file.name}-${Date.now()}-${Math.random().toString(36).slice(2, 7)}`
        setUploads((prev) => [
          {
            id,
            fileName: file.name,
            status: "uploading",
            detail: "Decoding & computing fingerprints…",
          },
          ...prev,
        ])

        try {
          const created = await uploadTrack(file)
          setUploads((prev) =>
            prev.map((u) =>
              u.id === id
                ? {
                    ...u,
                    status: created.duplicate ? "duplicate" : "indexed",
                    songId: created.song_id,
                    fingerprintCount: created.fingerprint_count,
                    detail: created.duplicate
                      ? `Already in library (song #${created.song_id})`
                      : `Indexed as song #${created.song_id}`,
                  }
                : u
            )
          )
          await refreshTracks()
        } catch (err) {
          setUploads((prev) =>
            prev.map((u) =>
              u.id === id
                ? {
                    ...u,
                    status: "error",
                    detail: err instanceof Error ? err.message : "Upload failed.",
                  }
                : u
            )
          )
        }
      }
    },
    [refreshTracks]
  )

  const playTrack = (track: Track) => {
    setActiveTrack(track)
    seekCounterRef.current += 1
    setSeekRequest({
      songId: track.song_id,
      offsetMs: 0,
      key: seekCounterRef.current,
      autoplay: true,
    })
  }

  return (
    <div className="flex flex-col gap-6">
      <div className="flex flex-wrap items-end justify-between gap-4">
        <div className="flex flex-col gap-1">
          <h1 className="text-2xl font-semibold tracking-tight sm:text-3xl">Library Admin</h1>
          <p className="text-sm text-muted-foreground">
            Upload audio to generate fingerprints and manage indexed songs.
          </p>
        </div>

        <div className="flex items-center gap-6 text-sm">
          <div className="flex flex-col">
            <span className="text-xs text-muted-foreground">Songs</span>
            <span className="font-semibold tabular-nums">{tracks.length}</span>
          </div>
          <div className="flex flex-col">
            <span className="text-xs text-muted-foreground">Fingerprints</span>
            <span className="font-semibold tabular-nums">
              {totalFingerprints.toLocaleString()}
            </span>
          </div>
          <div className="flex flex-col">
            <span className="text-xs text-muted-foreground">Total audio</span>
            <span className="font-semibold tabular-nums">{fmtMs(totalDurationMs)}</span>
          </div>
        </div>
      </div>

      {tracksError && (
        <div className="flex items-center gap-2.5 rounded-2xl border border-destructive/30 bg-destructive/10 px-4 py-3 text-sm text-destructive">
          <HugeiconsIcon icon={AlertCircleIcon} strokeWidth={1.8} className="size-4 shrink-0" />
          <span>{tracksError}</span>
        </div>
      )}

      {/* Upload & Fingerprint Card */}
      <Card
        onDragOver={(e) => {
          e.preventDefault()
          setDragOver(true)
        }}
        onDragLeave={() => setDragOver(false)}
        onDrop={(e) => {
          e.preventDefault()
          setDragOver(false)
          void handleFiles(e.dataTransfer.files)
        }}
        className={cn(
          "transition-all",
          dragOver && "ring-2 ring-primary bg-primary/[0.03]"
        )}
      >
        <CardHeader>
          <CardTitle className="flex items-center gap-2">
            <HugeiconsIcon icon={FingerPrintIcon} strokeWidth={1.8} className="size-4 text-primary" />
            Upload &amp; fingerprint
          </CardTitle>
          <CardDescription>
            Drop one or more audio files (MP3, WAV, FLAC, OGG, M4A, WebM) to extract and store fingerprints.
          </CardDescription>
        </CardHeader>
        <CardContent className="flex flex-col gap-4">
          <button
            type="button"
            onClick={() => fileInputRef.current?.click()}
            className={cn(
              "flex flex-col items-center justify-center gap-2.5 rounded-3xl border border-dashed border-border px-6 py-10 text-center transition-colors hover:border-primary/50 hover:bg-muted/40",
              dragOver && "border-primary bg-primary/5"
            )}
          >
            <span className="flex size-11 items-center justify-center rounded-full bg-primary/10 text-primary">
              <HugeiconsIcon icon={Upload04Icon} strokeWidth={1.8} className="size-5" />
            </span>
            <div className="flex flex-col gap-0.5">
              <span className="text-sm font-medium">Drop audio files here or click to browse</span>
              <span className="text-xs text-muted-foreground">
                Duplicate files are detected automatically by content hash.
              </span>
            </div>
          </button>

          <input
            ref={fileInputRef}
            type="file"
            accept="audio/*,.webm"
            multiple
            className="hidden"
            onChange={(e) => {
              void handleFiles(e.target.files)
              e.target.value = ""
            }}
          />

          {uploads.length > 0 && (
            <div className="flex flex-col gap-2">
              {uploads.map((u) => (
                <div
                  key={u.id}
                  className="flex flex-wrap items-center justify-between gap-2 rounded-2xl bg-muted/50 px-3.5 py-2.5 text-sm"
                >
                  <div className="flex min-w-0 items-center gap-2.5">
                    {u.status === "uploading" ? (
                      <span className="size-2 shrink-0 rounded-full bg-primary animate-pulse" />
                    ) : u.status === "error" ? (
                      <HugeiconsIcon
                        icon={AlertCircleIcon}
                        strokeWidth={1.8}
                        className="size-4 shrink-0 text-destructive"
                      />
                    ) : (
                      <HugeiconsIcon
                        icon={CheckmarkCircle02Icon}
                        strokeWidth={1.8}
                        className="size-4 shrink-0 text-primary"
                      />
                    )}
                    <span className="truncate font-medium">{u.fileName}</span>
                  </div>

                  <div className="flex items-center gap-2">
                    <span className="text-xs text-muted-foreground">{u.detail}</span>
                    {typeof u.fingerprintCount === "number" && (
                      <Badge variant={u.status === "duplicate" ? "secondary" : "default"}>
                        {u.fingerprintCount.toLocaleString()} fp
                      </Badge>
                    )}
                  </div>
                </div>
              ))}
            </div>
          )}
        </CardContent>
      </Card>

      {/* Indexed Songs Library */}
      <Card>
        <CardHeader className="flex flex-col gap-3 sm:flex-row sm:items-center sm:justify-between">
          <div>
            <CardTitle>Indexed songs</CardTitle>
            <CardDescription>Click any track to preview and scrub through the audio.</CardDescription>
          </div>
          <div className="flex items-center gap-2">
            <div className="relative w-full sm:w-64">
              <HugeiconsIcon
                icon={Search01Icon}
                strokeWidth={1.8}
                className="pointer-events-none absolute left-3 top-1/2 size-3.5 -translate-y-1/2 text-muted-foreground"
              />
              <Input
                value={query}
                onChange={(e) => setQuery(e.target.value)}
                placeholder="Search title or ID…"
                className="pl-8"
              />
            </div>
            <Button
              type="button"
              variant="outline"
              size="icon"
              onClick={() => void refreshTracks()}
              aria-label="Refresh library"
              title="Refresh library"
            >
              <HugeiconsIcon icon={RefreshIcon} strokeWidth={1.8} />
            </Button>
          </div>
        </CardHeader>

        <CardContent className="flex flex-col gap-4">
          {activeTrack && (
            <div className="flex flex-col gap-2 rounded-3xl border border-border/70 bg-muted/40 p-3.5">
              <div className="flex items-center justify-between gap-2 px-1">
                <span className="truncate text-sm font-medium">
                  {splitTitle(activeTrack.title).title}
                  {splitTitle(activeTrack.title).artist && (
                    <span className="font-normal text-muted-foreground">
                      {" "}
                      — {splitTitle(activeTrack.title).artist}
                    </span>
                  )}
                </span>
                <span className="shrink-0 text-xs tabular-nums text-muted-foreground">
                  {activeTrack.fingerprint_count.toLocaleString()} fingerprints
                </span>
              </div>
              <AudioPlayer seekRequest={seekRequest} compact />
            </div>
          )}

          {tracksLoading ? (
            <p className="py-8 text-center text-sm text-muted-foreground">Loading library…</p>
          ) : filteredTracks.length === 0 ? (
            <p className="py-8 text-center text-sm text-muted-foreground">
              {tracks.length === 0
                ? "No songs indexed yet. Upload an audio file above to get started."
                : "No songs match your search."}
            </p>
          ) : (
            <Table>
              <TableHeader>
                <TableRow>
                  <TableHead className="w-12">#</TableHead>
                  <TableHead>Track</TableHead>
                  <TableHead className="hidden text-right sm:table-cell">
                    Fingerprints
                  </TableHead>
                  <TableHead className="w-20 text-right">Duration</TableHead>
                  <TableHead className="w-12" aria-label="Play" />
                </TableRow>
              </TableHeader>
              <TableBody>
                {filteredTracks.map((t) => {
                  const info = splitTitle(t.title)
                  const isActive = activeTrack?.song_id === t.song_id
                  return (
                    <TableRow
                      key={t.song_id}
                      data-state={isActive ? "selected" : undefined}
                      className="group cursor-pointer"
                      onClick={() => playTrack(t)}
                    >
                      <TableCell className="text-xs tabular-nums text-muted-foreground">
                        {t.song_id}
                      </TableCell>
                      <TableCell className="max-w-xs sm:max-w-md">
                        <p className="truncate font-medium">{info.title}</p>
                        {info.artist && (
                          <p className="truncate text-xs text-muted-foreground">
                            {info.artist}
                          </p>
                        )}
                      </TableCell>
                      <TableCell className="hidden text-right tabular-nums text-muted-foreground sm:table-cell">
                        {t.fingerprint_count.toLocaleString()}
                      </TableCell>
                      <TableCell className="text-right tabular-nums text-muted-foreground">
                        {fmtMs(t.duration_ms)}
                      </TableCell>
                      <TableCell className="text-right">
                        <span
                          className={cn(
                            "inline-flex size-7 items-center justify-center rounded-full transition-colors",
                            isActive
                              ? "bg-primary text-primary-foreground"
                              : "text-muted-foreground group-hover:bg-primary/10 group-hover:text-primary"
                          )}
                        >
                          <HugeiconsIcon
                            icon={PlayIcon}
                            strokeWidth={2}
                            className="size-3 translate-x-[0.5px]"
                          />
                        </span>
                      </TableCell>
                    </TableRow>
                  )
                })}
              </TableBody>
            </Table>
          )}
        </CardContent>
      </Card>
    </div>
  )
}
