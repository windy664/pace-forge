import { api } from '@/api/client';

export type CoordLatLng = [number, number];

export interface TrackPoint {
  lat: number;
  lng: number;
  timeMs?: number;
  totalTimeSec?: number;
  speed?: number;
}

export interface PaceSample {
  /** 相对起跑时刻的累计秒数 */
  timeSec: number;
  /** 配速（分/公里） */
  paceMinPerKm: number;
}

const PI = Math.PI;
const X_PI = (PI * 3000.0) / 180.0;
const A = 6378245.0;
const EE = 0.006693421622965943;

function outOfChina(lat: number, lng: number): boolean {
  return lng < 72.004 || lng > 137.8347 || lat < 0.8293 || lat > 55.8271;
}

function transformLat(x: number, y: number): number {
  let ret = -100.0 + 2.0 * x + 3.0 * y + 0.2 * y * y + 0.1 * x * y + 0.2 * Math.sqrt(Math.abs(x));
  ret += ((20.0 * Math.sin(6.0 * x * PI) + 20.0 * Math.sin(2.0 * x * PI)) * 2.0) / 3.0;
  ret += ((20.0 * Math.sin(y * PI) + 40.0 * Math.sin((y / 3.0) * PI)) * 2.0) / 3.0;
  ret += ((160.0 * Math.sin((y / 12.0) * PI) + 320.0 * Math.sin((y * PI) / 30.0)) * 2.0) / 3.0;
  return ret;
}

function transformLng(x: number, y: number): number {
  let ret = 300.0 + x + 2.0 * y + 0.1 * x * x + 0.1 * x * y + 0.1 * Math.sqrt(Math.abs(x));
  ret += ((20.0 * Math.sin(6.0 * x * PI) + 20.0 * Math.sin(2.0 * x * PI)) * 2.0) / 3.0;
  ret += ((20.0 * Math.sin(x * PI) + 40.0 * Math.sin((x / 3.0) * PI)) * 2.0) / 3.0;
  ret += ((150.0 * Math.sin((x / 12.0) * PI) + 300.0 * Math.sin((x / 30.0) * PI)) * 2.0) / 3.0;
  return ret;
}

export function wgs84ToGcj02(lat: number, lng: number): CoordLatLng {
  if (outOfChina(lat, lng)) return [lat, lng];
  let dLat = transformLat(lng - 105.0, lat - 35.0);
  let dLng = transformLng(lng - 105.0, lat - 35.0);
  const radLat = (lat / 180.0) * PI;
  let magic = Math.sin(radLat);
  magic = 1 - EE * magic * magic;
  const sqrtMagic = Math.sqrt(magic);
  dLat = (dLat * 180.0) / (((A * (1 - EE)) / (magic * sqrtMagic)) * PI);
  dLng = (dLng * 180.0) / ((A / sqrtMagic) * Math.cos(radLat) * PI);
  return [lat + dLat, lng + dLng];
}

export function bd09ToGcj02(lat: number, lng: number): CoordLatLng {
  const x = lng - 0.0065;
  const y = lat - 0.006;
  const z = Math.sqrt(x * x + y * y) - 0.00002 * Math.sin(y * X_PI);
  const theta = Math.atan2(y, x) - 0.000003 * Math.cos(x * X_PI);
  return [z * Math.sin(theta), z * Math.cos(theta)];
}

export function toGcj02(lat: number, lng: number, sys: 'gcj02' | 'bd09' | 'wgs84'): CoordLatLng {
  if (sys === 'bd09') return bd09ToGcj02(lat, lng);
  if (sys === 'wgs84') return wgs84ToGcj02(lat, lng);
  return [lat, lng];
}

export function haversineM(a: CoordLatLng, b: CoordLatLng): number {
  const r = 6371000;
  const dLat = ((b[0] - a[0]) * PI) / 180;
  const dLng = ((b[1] - a[1]) * PI) / 180;
  const la1 = (a[0] * PI) / 180;
  const la2 = (b[0] * PI) / 180;
  const h = Math.sin(dLat / 2) ** 2 + Math.cos(la1) * Math.cos(la2) * Math.sin(dLng / 2) ** 2;
  return 2 * r * Math.asin(Math.min(1, Math.sqrt(h)));
}

export function polylineLengthM(pts: CoordLatLng[]): number {
  let sum = 0;
  for (let i = 1; i < pts.length; i += 1) {
    sum += haversineM(pts[i - 1], pts[i]);
  }
  return sum;
}

export function isValidCoord(lat: number, lng: number): boolean {
  if (!Number.isFinite(lat) || !Number.isFinite(lng)) return false;
  if (Math.abs(lat) < 0.001 && Math.abs(lng) < 0.001) return false;
  if (lat === -1 && lng === -1) return false;
  return lat >= -90 && lat <= 90 && lng >= -180 && lng <= 180;
}

function asNum(v: unknown): number {
  if (typeof v === 'number') return Number.isFinite(v) ? v : 0;
  if (typeof v === 'string') {
    const n = Number(v.trim());
    return Number.isFinite(n) ? n : 0;
  }
  return 0;
}

function parseGainTime(raw: unknown): number | undefined {
  if (typeof raw === 'number' && raw > 1e11) return raw;
  if (typeof raw !== 'string' || !raw.trim()) return undefined;
  const normalized = raw.trim().replace(' ', 'T');
  const parsed = Date.parse(normalized);
  return Number.isFinite(parsed) ? parsed : undefined;
}

function extractPointFromItem(item: unknown): TrackPoint | null {
  if (Array.isArray(item) && item.length >= 2) {
    const a = asNum(item[0]);
    const b = asNum(item[1]);
    if (isValidCoord(a, b)) return { lat: a, lng: b };
    if (isValidCoord(b, a)) return { lat: b, lng: a };
    return null;
  }
  if (!item || typeof item !== 'object') return null;
  const o = item as Record<string, unknown>;
  // 真机记录常见 gLat/gLng 有效而 lat/lng 为 -1，优先高德 GCJ-02 坐标
  const gLat = asNum(o.gLat ?? o.glat);
  const gLng = asNum(o.gLng ?? o.glng ?? o.gLon ?? o.glon);
  let lat = gLat;
  let lng = gLng;
  if (!isValidCoord(lat, lng)) {
    lat = asNum(o.lat ?? o.latitude);
    lng = asNum(o.lng ?? o.lon ?? o.longitude);
  }
  if (!isValidCoord(lat, lng)) return null;
  const gainMs = parseGainTime(o.gainTime ?? o.gain_time);
  const flagMs = asNum(o.flag);
  const timeMs = gainMs ?? (flagMs > 1e11 ? flagMs : undefined);
  const rawTotalTime = o.totalTime ?? o.total_time;
  const parsedTotalTime =
    rawTotalTime !== undefined && rawTotalTime !== null ? asNum(rawTotalTime) : NaN;
  const totalTimeSec =
    Number.isFinite(parsedTotalTime) && parsedTotalTime >= 0 ? parsedTotalTime : undefined;
  const speed = asNum(o.speed);
  return { lat, lng, timeMs, totalTimeSec, speed: speed > 0 ? speed : undefined };
}

/**
 * 从已加载的轨迹点提取逐点配速序列（优先读取 OBS 真实 `speed` 字段，
 * 若缺失则用相邻坐标的 haversine 距离 + 时间差估算）。
 */
export function paceSamplesFromTrack(
  points: TrackPoint[],
  fallbackDurationSec?: number,
): PaceSample[] {
  if (points.length < 3) return [];
  const hasNativeSpeed = points.some((p) => typeof p.speed === 'number' && p.speed > 0);
  const firstMs = points.find((p) => typeof p.timeMs === 'number')?.timeMs;
  const totalFallback =
    fallbackDurationSec && fallbackDurationSec > 0 ? fallbackDurationSec : (points.length - 1) * 5;
  const dtFallback = totalFallback / Math.max(1, points.length - 1);

  const timeOf = (p: TrackPoint, idx: number): number => {
    if (typeof p.totalTimeSec === 'number') return p.totalTimeSec;
    if (typeof p.timeMs === 'number' && firstMs !== undefined && p.timeMs >= firstMs) {
      return (p.timeMs - firstMs) / 1000;
    }
    return idx * dtFallback;
  };

  if (hasNativeSpeed) {
    const t0 = timeOf(points[0], 0);
    const out: PaceSample[] = [];
    for (let i = 0; i < points.length; i += 1) {
      const sp = points[i].speed;
      if (typeof sp !== 'number' || !Number.isFinite(sp) || sp <= 0) continue;
      out.push({ timeSec: Math.max(0, timeOf(points[i], i) - t0), paceMinPerKm: sp });
    }
    return out;
  }

  return paceSamplesFromCoords(
    points.map((p) => [p.lat, p.lng]),
    totalFallback,
  );
}

/**
 * 提交前预演：按相邻坐标的 haversine 距离估算逐点配速（分/公里）。
 * 跳过前约 15.5% 的起步未测速窗口，并将极慢点上限钳在真机最慢档 364'/km。
 */
export function paceSamplesFromCoords(coords: CoordLatLng[], durationSec: number): PaceSample[] {
  if (coords.length < 3 || !Number.isFinite(durationSec) || durationSec <= 0) return [];
  const n = coords.length;
  const dt = durationSec / (n - 1);
  if (dt <= 0) return [];
  // 与后端 startup 窗口一致（15.5% 时长起步低速区在真机报文里写 0，不进曲线）
  const startupSec = Math.min(durationSec * 0.155, Math.max(0, durationSec - dt * 4));
  const out: PaceSample[] = [];
  for (let i = 1; i < n; i += 1) {
    const t = i * dt;
    if (t < startupSec) continue;
    const d = haversineM(coords[i - 1], coords[i]);
    const v = d / dt;
    const pace = v > 1000 / (60 * 364) ? 1000 / (60 * v) : 364;
    out.push({ timeSec: t, paceMinPerKm: pace });
  }
  return out;
}

export function extractTrackPoints(obj: unknown): TrackPoint[] {
  let best: TrackPoint[] = [];

  const visit = (val: unknown, depth: number) => {
    if (depth > 6 || val == null) return;
    if (typeof val === 'string') {
      const trimmed = val.trim();
      if (trimmed.startsWith('[')) {
        try {
          visit(JSON.parse(trimmed), depth + 1);
        } catch {
          // ignore
        }
      }
      return;
    }
    if (Array.isArray(val)) {
      const pts: TrackPoint[] = [];
      for (const item of val) {
        const pt = extractPointFromItem(item);
        if (pt) pts.push(pt);
      }
      if (pts.length > best.length) best = pts;
      if (pts.length === 0) {
        for (const item of val) visit(item, depth + 1);
      }
      return;
    }
    if (typeof val === 'object') {
      for (const child of Object.values(val as Record<string, unknown>)) {
        visit(child, depth + 1);
      }
    }
  };

  visit(obj, 0);
  return best;
}

async function ungzipBase64(b64: string): Promise<string> {
  const bin = Uint8Array.from(atob(b64), (c) => c.charCodeAt(0));
  const stream = new Blob([bin]).stream().pipeThrough(new DecompressionStream('gzip'));
  return new Response(stream).text();
}

function stampHour(ms: number, offsetSec: number): string {
  const d = new Date(ms + offsetSec * 1000);
  const pad = (n: number) => String(n).padStart(2, '0');
  return (
    String(d.getUTCFullYear()) +
    pad(d.getUTCMonth() + 1) +
    pad(d.getUTCDate()) +
    pad(d.getUTCHours())
  );
}

export async function fetchObsTrack(
  rrid: number,
  detail: Record<string, unknown>,
): Promise<TrackPoint[]> {
  const uuid = String(detail.uuid || detail.runUuid || detail.run_uuid || detail.fileId || '');
  const st = asNum(detail.startTime ?? detail.start_time);
  const candidates: string[] = [`run_data/${Math.floor(rrid / 1_000_000)}/${rrid}.json`];
  if (uuid && st > 0) {
    candidates.push(`run_data/${stampHour(st, 8 * 3600)}/${uuid}.json`);
    candidates.push(`run_data/${stampHour(st, 0)}/${uuid}.json`);
  }
  candidates.push(`run_data/${Math.floor(rrid / 10_000)}/${rrid}.json`);
  if (uuid && st > 0) {
    candidates.push(
      `runData/${String(detail.uid || '')}/${String(detail.sportType || 1)}/${Math.floor(st / 1000)}_${uuid}.txt`,
    );
  }

  for (const key of candidates) {
    try {
      const raw = await api.obsFetch(key);
      const runData = raw.run_data;
      if (typeof runData !== 'string' || !runData) continue;
      const unzipped = await ungzipBase64(runData);
      const parsed = JSON.parse(unzipped) as Record<string, unknown>;
      const pts = extractTrackPoints(parsed.allLocJson ?? parsed);
      if (pts.length >= 2) return pts;
    } catch {
      // 尝试下一个候选 key
    }
  }
  return [];
}

export function formatDuration(sec: number): string {
  if (!Number.isFinite(sec) || sec <= 0) return '—';
  const total = Math.round(sec);
  const h = Math.floor(total / 3600);
  const m = Math.floor((total % 3600) / 60);
  const s = total % 60;
  if (h > 0) return `${h}:${String(m).padStart(2, '0')}:${String(s).padStart(2, '0')}`;
  return `${m}′${String(s).padStart(2, '0')}″`;
}

export function formatPace(km: number, sec: number): string {
  if (km <= 0.05 || sec <= 0) return '—';
  const spk = Math.round(sec / km);
  return `${Math.floor(spk / 60)}′${String(spk % 60).padStart(2, '0')}″/km`;
}

export function formatDateTime(ms: number | string | undefined): string {
  if (!ms) return '—';
  const n = typeof ms === 'string' ? Number(ms) : ms;
  if (!Number.isFinite(n) || n <= 0) return '—';
  const d = new Date(n < 1e11 ? n * 1000 : n);
  const pad = (x: number) => String(x).padStart(2, '0');
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())}`;
}
