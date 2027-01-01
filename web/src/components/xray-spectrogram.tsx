import { type RefObject, useEffect, useRef } from "react"

import { Badge } from "@/components/ui/badge"
import { Card, CardContent } from "@/components/ui/card"
import type { XrayData } from "@/lib/api"

interface XraySpectrogramProps {
  analyserRef: RefObject<AnalyserNode | null>
  isListening: boolean
  xray: XrayData | null
  sessionKey: number
}

const SPEC_BG = "#08080f"
const SCROLL_PX = 2

/** Precomputed 256-entry LUT matching Mazam's indigo/violet palette. */
const COLOR_LUT: [number, number, number][] = Array.from({ length: 256 }, (_, i) => {
  const t = i / 255
  if (t < 0.25) {
    const k = t / 0.25
    return [Math.round(8 + k * 24), Math.round(8 + k * 18), Math.round(15 + k * 85)]
  }
  if (t < 0.55) {
    const k = (t - 0.25) / 0.3
    return [Math.round(32 + k * 66), Math.round(26 + k * 54), Math.round(100 + k * 140)]
  }
  if (t < 0.82) {
    const k = (t - 0.55) / 0.27
    return [Math.round(98 + k * 74), Math.round(80 + k * 112), Math.round(240 + k * 15)]
  }
  const k = (t - 0.82) / 0.18
  return [Math.round(172 + k * 83), Math.round(192 + k * 63), 255]
})

function drawConstellationOverlay(
  ctx: CanvasRenderingContext2D,
  w: number,
  h: number,
  xray: XrayData | null
) {
  if (!xray || xray.peaks.length === 0) return

  const numBins = Math.max(1, xray.num_bins)
  let minFrame = Infinity
  let maxFrame = -Infinity
  for (const [f] of xray.peaks) {
    if (f < minFrame) minFrame = f
    if (f > maxFrame) maxFrame = f
  }
  const frameSpan = Math.max(24, maxFrame - minFrame + 1)

  const toX = (frame: number) => 12 + ((frame - minFrame) / frameSpan) * (w - 24)
  const toY = (bin: number) => h - 6 - (Math.min(bin, numBins) / numBins) * (h - 12)

  // Anchor -> target constellation lines
  ctx.save()
  ctx.lineWidth = 1
  ctx.strokeStyle = "rgba(165, 180, 252, 0.38)"
  ctx.beginPath()
  for (const [f1, b1, f2, b2] of xray.pairs) {
    ctx.moveTo(toX(f1), toY(b1))
    ctx.lineTo(toX(f2), toY(b2))
  }
  ctx.stroke()

  // Glowing peak dots
  for (const [f, b] of xray.peaks) {
    const x = toX(f)
    const y = toY(b)

    ctx.fillStyle = "rgba(129, 140, 248, 0.28)"
    ctx.beginPath()
    ctx.arc(x, y, 5.2, 0, Math.PI * 2)
    ctx.fill()

    ctx.fillStyle = "#eef2ff"
    ctx.beginPath()
    ctx.arc(x, y, 2, 0, Math.PI * 2)
    ctx.fill()
  }
  ctx.restore()
}

export function XraySpectrogram({
  analyserRef,
  isListening,
  xray,
  sessionKey,
}: XraySpectrogramProps) {
  const canvasRef = useRef<HTMLCanvasElement>(null)
  const offscreenRef = useRef<HTMLCanvasElement | null>(null)
  const xrayRef = useRef<XrayData | null>(xray)
  const listeningRef = useRef(isListening)

  useEffect(() => {
    xrayRef.current = xray
  }, [xray])

  useEffect(() => {
    listeningRef.current = isListening
  }, [isListening])

  // Clear spectrogram buffer when a new listen session starts.
  useEffect(() => {
    const off = offscreenRef.current
    if (!off) return
    const ctx = off.getContext("2d")
    if (!ctx) return
    ctx.fillStyle = SPEC_BG
    ctx.fillRect(0, 0, off.width, off.height)
  }, [sessionKey])

  // Main render loop: scrolls spectrogram while listening, keeps last frame frozen otherwise.
  useEffect(() => {
    const canvas = canvasRef.current
    if (!canvas) return
    const ctx = canvas.getContext("2d")
    if (!ctx) return

    const w = canvas.width
    const h = canvas.height

    if (!offscreenRef.current) {
      const off = document.createElement("canvas")
      off.width = w
      off.height = h
      const octx = off.getContext("2d")
      if (octx) {
        octx.fillStyle = SPEC_BG
        octx.fillRect(0, 0, w, h)
      }
      offscreenRef.current = off
    }

    const off = offscreenRef.current
    const octx = off.getContext("2d")
    if (!octx) return

    let rafId = 0
    let freqBuf: Uint8Array<ArrayBuffer> | null = null
    let colImage = octx.createImageData(SCROLL_PX, h)

    const renderFrame = () => {
      const analyser = analyserRef.current
      if (listeningRef.current && analyser) {
        if (!freqBuf || freqBuf.length !== analyser.frequencyBinCount) {
          freqBuf = new Uint8Array(new ArrayBuffer(analyser.frequencyBinCount))
        }
        analyser.getByteFrequencyData(freqBuf)

        // Shift existing spectrogram left by SCROLL_PX
        octx.drawImage(off, -SCROLL_PX, 0)

        // Paint new frequency column at the right edge (low freqs at bottom)
        const data = colImage.data
        const binCount = freqBuf.length
        for (let y = 0; y < h; y++) {
          const norm = 1 - y / Math.max(1, h - 1)
          const binIdx = Math.min(binCount - 1, Math.floor(norm * norm * binCount * 0.92 + norm * binCount * 0.08))
          const val = freqBuf[binIdx]
          const [r, g, b] = COLOR_LUT[val]
          for (let dx = 0; dx < SCROLL_PX; dx++) {
            const p = (y * SCROLL_PX + dx) * 4
            data[p] = r
            data[p + 1] = g
            data[p + 2] = b
            data[p + 3] = 255
          }
        }
        octx.putImageData(colImage, w - SCROLL_PX, 0)
      }

      // Composite spectrogram + crisp constellation overlay
      ctx.drawImage(off, 0, 0)

      // Subtle frequency guide lines
      ctx.save()
      ctx.strokeStyle = "rgba(255, 255, 255, 0.06)"
      ctx.lineWidth = 1
      for (const frac of [0.25, 0.5, 0.75]) {
        const y = Math.round(h * frac) + 0.5
        ctx.beginPath()
        ctx.moveTo(0, y)
        ctx.lineTo(w, y)
        ctx.stroke()
      }
      ctx.restore()

      drawConstellationOverlay(ctx, w, h, xrayRef.current)

      if (listeningRef.current) {
        rafId = requestAnimationFrame(renderFrame)
      }
    }

    // Draw once immediately (for frozen/post-match updates too).
    renderFrame()
    return () => {
      if (rafId) cancelAnimationFrame(rafId)
      colImage = octx.createImageData(SCROLL_PX, h)
    }
  }, [analyserRef, isListening, xray, sessionKey])

  const peakCount = xray?.peaks.length ?? 0
  const pairCount = xray?.pairs.length ?? 0

  return (
    <Card size="sm" className="overflow-hidden">
      <CardContent className="flex flex-col gap-3">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="flex items-center gap-2">
            <h2 className="text-sm font-medium">Spectrogram &amp; Constellation Peaks</h2>
            <Badge variant={isListening ? "default" : "outline"} className="text-[11px]">
              {isListening ? "Live" : xray ? "Snapshot" : "Standby"}
            </Badge>
          </div>
          <div className="flex items-center gap-3 text-[11px] tabular-nums text-muted-foreground">
            <span className="inline-flex items-center gap-1.5">
              <span className="size-2 rounded-full bg-indigo-100 ring-2 ring-indigo-400/50" />
              {peakCount} peaks
            </span>
            <span className="inline-flex items-center gap-1.5">
              <span className="h-0.5 w-3 rounded-full bg-indigo-300/70" />
              {pairCount} pairs
            </span>
          </div>
        </div>

        <div className="relative overflow-hidden rounded-2xl border border-border/60 bg-[#08080f]">
          <canvas
            ref={canvasRef}
            width={720}
            height={210}
            className="block h-44 w-full sm:h-52"
          />
          {!isListening && !xray && (
            <div className="pointer-events-none absolute inset-0 flex items-center justify-center">
              <span className="rounded-full border border-white/10 bg-black/45 px-3 py-1 text-xs text-white/70 backdrop-blur-sm">
                Start listening to stream spectrogram &amp; constellation pairs
              </span>
            </div>
          )}
          <div className="pointer-events-none absolute inset-y-2 left-2.5 flex flex-col justify-between font-mono text-[9px] text-white/40">
            <span>5.5 kHz</span>
            <span>2.7 kHz</span>
            <span>160 Hz</span>
          </div>
        </div>
      </CardContent>
    </Card>
  )
}
