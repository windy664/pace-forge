import { Activity } from 'lucide-react';
import { useEffect, useMemo, useRef, useState } from 'react';
import { cn } from '@/components/ui';
import type { PaceSample } from '@/lib/geo';

interface PaceCurveChartProps {
  samples: PaceSample[];
  /** 合规配速区间 [最快, 最慢]（分/公里），默认 [4, 10] */
  paceRange?: [number, number] | null;
  title?: string;
  subtitle?: string;
  /** 可选高亮时刻（秒），用于轨迹回放联动 */
  highlightTimeSec?: number | null;
  className?: string;
}

const DEFAULT_FLOOR = 4.0;
const DEFAULT_CEIL = 10.0;
const BODY_MAX = 20.0;

function fmtPaceMin(v: number): string {
  if (!Number.isFinite(v) || v <= 0) return '—';
  const totalSec = Math.round(v * 60);
  const m = Math.floor(totalSec / 60);
  const s = totalSec % 60;
  return `${m}′${String(s).padStart(2, '0')}″`;
}

export function PaceCurveChart({
  samples,
  paceRange,
  title = '逐点配速曲线',
  subtitle,
  highlightTimeSec,
  className,
}: PaceCurveChartProps) {
  const [mode, setMode] = useState<'detail' | 'full'>('detail');
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const wrapRef = useRef<HTMLDivElement | null>(null);
  const [widthPx, setWidthPx] = useState(520);

  const [floorPace, ceilPace] = useMemo<[number, number]>(() => {
    if (
      paceRange &&
      paceRange.length === 2 &&
      Number.isFinite(paceRange[0]) &&
      Number.isFinite(paceRange[1]) &&
      paceRange[0] > 0 &&
      paceRange[1] > 0
    ) {
      return [Math.min(paceRange[0], paceRange[1]), Math.max(paceRange[0], paceRange[1])];
    }
    return [DEFAULT_FLOOR, DEFAULT_CEIL];
  }, [paceRange]);

  const stats = useMemo(() => {
    if (samples.length < 3) return null;
    const vals = samples.map((s) => s.paceMinPerKm).sort((a, b) => a - b);
    const minV = vals[0];
    const maxV = vals[vals.length - 1];
    const medianV = vals[Math.floor(vals.length / 2)];
    const outCount = samples.filter(
      (s) => s.paceMinPerKm < floorPace || s.paceMinPerKm > ceilPace,
    ).length;
    return { minV, maxV, medianV, outCount };
  }, [samples, floorPace, ceilPace]);

  useEffect(() => {
    const el = wrapRef.current;
    if (!el) return;
    const update = () => {
      const w = el.clientWidth;
      if (w > 0) setWidthPx(w);
    };
    update();
    const ro = new ResizeObserver(update);
    ro.observe(el);
    return () => ro.disconnect();
  }, []);

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas || !stats || samples.length < 3) return;
    const ctx = canvas.getContext('2d');
    if (!ctx) return;

    const dpr = Math.min(window.devicePixelRatio || 1, 2);
    const cssW = Math.max(240, widthPx);
    const cssH = 148;
    canvas.width = Math.round(cssW * dpr);
    canvas.height = Math.round(cssH * dpr);
    canvas.style.width = `${cssW}px`;
    canvas.style.height = `${cssH}px`;
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.clearRect(0, 0, cssW, cssH);

    const padL = 36;
    const padR = 10;
    const padT = 10;
    const padB = 22;
    const w = cssW - padL - padR;
    const h = cssH - padT - padB;

    const maxT = Math.max(1, samples[samples.length - 1].timeSec);
    const fullView = mode === 'full';
    const bodyMax = Math.max(BODY_MAX, ceilPace + 4);
    const maxV = stats.maxV;
    const yMax = fullView ? Math.max(maxV, ceilPace) : bodyMax;

    // 细节视图下：纵轴越慢越靠下，超过 bodyMax 的极端点收纳在底部压缩带，
    // 既看清合规区间内的主体波动，又不至于把极端慢点画反方向。
    const hasTail = !fullView && maxV > bodyMax;
    const tailH = hasTail ? Math.max(18, h * 0.2) : 0;
    const bodyH = h - tailH;

    const sx = (t: number) => padL + (t / maxT) * w;
    const sy = (v: number) => {
      if (fullView) return padT + (Math.min(v, yMax) / yMax) * h;
      if (v <= bodyMax) return padT + (v / bodyMax) * bodyH;
      const span = Math.max(1e-6, maxV - bodyMax);
      const frac = Math.min(1, (v - bodyMax) / span);
      return padT + bodyH + tailH * (0.28 + frac * 0.72);
    };

    const cs = getComputedStyle(document.documentElement);
    const color = (name: string, fallback: string) => cs.getPropertyValue(name).trim() || fallback;
    const mutedColor = color('--muted', '#64748b');
    const borderColor = color('--border', '#e2e8f0');
    const brandColor = color('--brand', '#10b981');
    const dangerColor = color('--danger-text', '#ef4444');
    const warnColor = color('--warn-text', '#d97706');

    // 底部 >20' 压缩带底色
    if (hasTail) {
      ctx.fillStyle = 'rgba(217, 119, 6, 0.09)';
      ctx.fillRect(padL, padT + bodyH, w, tailH);
      ctx.strokeStyle = 'rgba(217, 119, 6, 0.35)';
      ctx.lineWidth = 1;
      ctx.beginPath();
      ctx.moveTo(padL, padT + bodyH);
      ctx.lineTo(padL + w, padT + bodyH);
      ctx.stroke();
    }

    // 合规配速区间带
    const yTopBand = sy(floorPace);
    const yBotBand = sy(ceilPace);
    ctx.fillStyle = 'rgba(16, 185, 129, 0.10)';
    ctx.fillRect(padL, yTopBand, w, Math.max(1, yBotBand - yTopBand));

    // 水平参考刻度线
    ctx.font = '10px ui-monospace, SFMono-Regular, Menlo, monospace';
    ctx.textBaseline = 'middle';
    const ticks = fullView
      ? [0, ceilPace, Math.round(yMax / 2), Math.round(yMax)]
      : [0, floorPace, ceilPace, bodyMax];
    const uniqTicks = Array.from(new Set(ticks.filter((v) => v <= yMax + 0.01))).sort(
      (a, b) => a - b,
    );

    for (const tv of uniqTicks) {
      const y = sy(tv);
      ctx.save();
      ctx.strokeStyle =
        tv === floorPace || tv === ceilPace ? 'rgba(16, 185, 129, 0.35)' : borderColor;
      ctx.setLineDash(tv === floorPace || tv === ceilPace ? [3, 3] : []);
      ctx.lineWidth = 1;
      ctx.beginPath();
      ctx.moveTo(padL, y);
      ctx.lineTo(padL + w, y);
      ctx.stroke();
      ctx.restore();

      ctx.fillStyle = mutedColor;
      ctx.textAlign = 'right';
      ctx.fillText(`${tv.toFixed(0)}′`, padL - 5, y);
    }

    // 底部压缩带标签
    if (hasTail) {
      ctx.fillStyle = warnColor;
      ctx.textBaseline = 'alphabetic';
      ctx.textAlign = 'left';
      ctx.fillText(`↓ 最慢 ${maxV.toFixed(0)}′`, padL + 4, padT + h - 3);
      ctx.textAlign = 'right';
      ctx.fillText(`＞${bodyMax.toFixed(0)}′ 压缩带`, padL + w - 4, padT + bodyH + 11);
    }

    // sx 轴时间刻度
    ctx.fillStyle = mutedColor;
    ctx.textBaseline = 'top';
    const xSteps = 4;
    for (let k = 0; k <= xSteps; k += 1) {
      const t = (maxT * k) / xSteps;
      const x = sx(t);
      ctx.textAlign = k === 0 ? 'left' : k === xSteps ? 'right' : 'center';
      const mm = Math.floor(t / 60);
      const ss = Math.round(t % 60);
      ctx.fillText(`${mm}:${String(ss).padStart(2, '0')}`, x, padT + h + 5);
    }

    // 逐段绘制配速折线（越界段标红，区间内用品牌色）
    for (let i = 1; i < samples.length; i += 1) {
      const a = samples[i - 1];
      const b = samples[i];
      const outA = a.paceMinPerKm < floorPace || a.paceMinPerKm > ceilPace;
      const outB = b.paceMinPerKm < floorPace || b.paceMinPerKm > ceilPace;
      ctx.beginPath();
      ctx.moveTo(sx(a.timeSec), sy(a.paceMinPerKm));
      ctx.lineTo(sx(b.timeSec), sy(b.paceMinPerKm));
      ctx.strokeStyle = outA || outB ? dangerColor : brandColor;
      ctx.lineWidth = outA || outB ? 1.3 : 1.8;
      ctx.stroke();
    }

    // 回放联动光标
    if (typeof highlightTimeSec === 'number' && Number.isFinite(highlightTimeSec)) {
      const clampedT = Math.max(0, Math.min(maxT, highlightTimeSec));
      const x = sx(clampedT);
      ctx.save();
      ctx.strokeStyle = 'rgba(59, 130, 246, 0.7)';
      ctx.setLineDash([2, 2]);
      ctx.lineWidth = 1.2;
      ctx.beginPath();
      ctx.moveTo(x, padT);
      ctx.lineTo(x, padT + h);
      ctx.stroke();
      ctx.restore();
    }
  }, [samples, stats, mode, widthPx, floorPace, ceilPace, highlightTimeSec]);

  if (!stats || samples.length < 3) return null;

  return (
    <div
      className={cn(
        'rounded-xl border border-[var(--border)] bg-[var(--subtle)]/35 p-3',
        className,
      )}
    >
      <div className="mb-2 flex flex-wrap items-center justify-between gap-2 text-xs">
        <div className="flex flex-wrap items-center gap-2">
          <span className="inline-flex items-center gap-1.5 font-semibold text-[var(--ink)]">
            <Activity className="size-3.5 text-[var(--brand)]" />
            {title}
          </span>
          {subtitle && <span className="text-[11px] text-[var(--muted)]">{subtitle}</span>}
        </div>
        <div className="flex flex-wrap items-center gap-2 text-[11px]">
          <span className="font-mono-num text-[var(--muted)]">
            中位 <b className="text-[var(--ink)]">{fmtPaceMin(stats.medianV)}</b> · 最快{' '}
            <b className="text-[var(--ink)]">{fmtPaceMin(stats.minV)}</b> · 最慢{' '}
            <b className={stats.maxV > ceilPace ? 'text-[var(--warn-text)]' : 'text-[var(--ink)]'}>
              {fmtPaceMin(stats.maxV)}
            </b>
          </span>
          <button
            type="button"
            onClick={() => setMode((m) => (m === 'detail' ? 'full' : 'detail'))}
            className="cursor-pointer rounded-lg border border-[var(--border)] bg-[var(--surface)] px-2 py-0.5 text-[11px] font-medium text-[var(--ink)] transition-colors hover:border-[var(--brand)]"
          >
            {mode === 'detail' ? '看全览' : '看细节'}
          </button>
        </div>
      </div>
      <div ref={wrapRef} className="w-full">
        <canvas ref={canvasRef} className="block w-full" />
      </div>
      <div className="mt-1.5 flex flex-wrap items-center justify-between gap-2 text-[10px] text-[var(--muted)]">
        <span>
          绿色阴影：合规区间 {floorPace.toFixed(1)}′～{ceilPace.toFixed(1)}′/km（纵轴越靠下越慢）
        </span>
        <span className="font-mono-num">
          有效点 {samples.length} 个
          {stats.outCount > 0 ? ` · 区间外 ${stats.outCount} 点（红线）` : ' · 全程区间内'}
        </span>
      </div>
    </div>
  );
}
