import { useCallback, useEffect, useState } from "react"
import { Link, NavLink, Outlet } from "react-router"
import { HugeiconsIcon } from "@hugeicons/react"
import {
  AudioWaveformIcon,
  LibraryIcon,
  Mic01Icon,
  Moon01Icon,
  Sun01Icon,
} from "@hugeicons/core-free-icons"
import { cn } from "cn"

import { useTheme } from "@/components/theme-provider"
import { Badge } from "@/components/ui/badge"
import { Button } from "@/components/ui/button"
import { Separator } from "@/components/ui/separator"
import { type Track, fetchTracks } from "@/lib/api"

export interface AppOutletContext {
  tracks: Track[]
  tracksLoading: boolean
  tracksError: string | null
  refreshTracks: () => Promise<void>
}

export function AppShell() {
  const { theme, setTheme } = useTheme()
  const [tracks, setTracks] = useState<Track[]>([])
  const [tracksLoading, setTracksLoading] = useState(true)
  const [tracksError, setTracksError] = useState<string | null>(null)

  const refreshTracks = useCallback(async () => {
    try {
      const list = await fetchTracks()
      setTracks(list)
      setTracksError(null)
    } catch {
      setTracksError("Could not reach fp-server — make sure it is running on :3100.")
    } finally {
      setTracksLoading(false)
    }
  }, [])

  useEffect(() => {
    let cancelled = false
    fetchTracks()
      .then((list) => {
        if (cancelled) return
        setTracks(list)
        setTracksError(null)
      })
      .catch(() => {
        if (cancelled) return
        setTracksError("Could not reach fp-server — make sure it is running on :3100.")
      })
      .finally(() => {
        if (cancelled) return
        setTracksLoading(false)
      })
    return () => {
      cancelled = true
    }
  }, [])

  const isDark =
    theme === "dark" ||
    (theme === "system" &&
      typeof window !== "undefined" &&
      window.matchMedia("(prefers-color-scheme: dark)").matches)

  const toggleTheme = () => {
    setTheme(isDark ? "light" : "dark")
  }

  return (
    <div className="min-h-svh bg-background text-foreground">
      <header className="sticky top-0 z-30 border-b border-border/60 bg-background/80 backdrop-blur-md">
        <div className="mx-auto flex h-16 max-w-5xl items-center justify-between gap-4 px-4 sm:px-6">
          <Link to="/" className="group flex items-center gap-2.5">
            <span className="flex size-9 items-center justify-center rounded-2xl bg-primary text-primary-foreground shadow-sm transition-transform duration-200 group-hover:scale-105">
              <HugeiconsIcon icon={AudioWaveformIcon} strokeWidth={2} className="size-4.5" />
            </span>
            <div className="flex items-baseline gap-2">
              <span className="text-lg font-semibold tracking-tight">Mazam</span>
            </div>
          </Link>

          <nav className="flex items-center gap-1">
            <NavLink
              to="/"
              end
              className={({ isActive }) =>
                cn(
                  "inline-flex h-8 items-center gap-1.5 rounded-full px-3 text-sm font-medium transition-colors",
                  isActive
                    ? "bg-secondary text-foreground"
                    : "text-muted-foreground hover:bg-muted/70 hover:text-foreground"
                )
              }
            >
              <HugeiconsIcon icon={Mic01Icon} strokeWidth={1.8} className="size-3.5" />
              <span>Match</span>
            </NavLink>

            <NavLink
              to="/admin"
              className={({ isActive }) =>
                cn(
                  "inline-flex h-8 items-center gap-1.5 rounded-full px-3 text-sm font-medium transition-colors",
                  isActive
                    ? "bg-secondary text-foreground"
                    : "text-muted-foreground hover:bg-muted/70 hover:text-foreground"
                )
              }
            >
              <HugeiconsIcon icon={LibraryIcon} strokeWidth={1.8} className="size-3.5" />
              <span>Admin</span>
              {tracks.length > 0 && (
                <Badge
                  variant="secondary"
                  className="ml-0.5 h-4 bg-background/80 px-1.5 text-[11px] tabular-nums text-muted-foreground"
                >
                  {tracks.length}
                </Badge>
              )}
            </NavLink>

            <Separator orientation="vertical" className="mx-1 h-4" />

            <Button
              type="button"
              variant="ghost"
              size="icon-sm"
              onClick={toggleTheme}
              aria-label={isDark ? "Switch to light mode" : "Switch to dark mode"}
              title="Toggle theme (D)"
              className="text-muted-foreground hover:text-foreground"
            >
              <HugeiconsIcon icon={isDark ? Sun01Icon : Moon01Icon} strokeWidth={1.8} />
            </Button>
          </nav>
        </div>
      </header>

      <main className="mx-auto flex w-full max-w-5xl flex-col px-4 py-8 sm:px-6 sm:py-10">
        <Outlet
          context={{
            tracks,
            tracksLoading,
            tracksError,
            refreshTracks,
          } satisfies AppOutletContext}
        />
      </main>
    </div>
  )
}
