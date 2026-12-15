import { describe, expect, it } from 'vitest';
import {
  bd09ToGcj02,
  formatDuration,
  formatPace,
  haversineM,
  isValidCoord,
  paceSamplesFromCoords,
  polylineLengthM,
  toGcj02,
  wgs84ToGcj02,
} from '@/lib/geo';

// Qiqihar Medical University area, used as a stable fixture.
const GCJ: [number, number] = [47.3543, 123.9181];

describe('coordinate systems', () => {
  it('treats gcj02 input as already converted', () => {
    expect(toGcj02(GCJ[0], GCJ[1], 'gcj02')).toEqual(GCJ);
  });

  it('shifts wgs84 inside China and leaves foreign points alone', () => {
    const [lat, lng] = wgs84ToGcj02(GCJ[0], GCJ[1]);
    expect(Math.abs(lat - GCJ[0])).toBeGreaterThan(0.0005);
    expect(Math.abs(lng - GCJ[1])).toBeGreaterThan(0.0005);
    expect(wgs84ToGcj02(51.5074, -0.1278)).toEqual([51.5074, -0.1278]);
  });

  it('keeps bd09 -> gcj02 within a few tens of metres', () => {
    const back = bd09ToGcj02(GCJ[0] + 0.006, GCJ[1] + 0.0065);
    expect(haversineM(back, GCJ)).toBeLessThan(120);
  });

  it('rejects out-of-range coordinates', () => {
    expect(isValidCoord(47.35, 123.91)).toBe(true);
    expect(isValidCoord(91, 123.91)).toBe(false);
    expect(isValidCoord(47.35, 181)).toBe(false);
    expect(isValidCoord(Number.NaN, 123.91)).toBe(false);
  });
});

describe('distance and pace', () => {
  it('measures a known 0.01 degree latitude step at ~1.11 km', () => {
    const d = haversineM([47.0, 123.0], [47.01, 123.0]);
    expect(d).toBeGreaterThan(1100);
    expect(d).toBeLessThan(1120);
  });

  it('sums a polyline and returns zero for degenerate input', () => {
    const pts: [number, number][] = [
      [47.0, 123.0],
      [47.01, 123.0],
      [47.01, 123.01],
    ];
    expect(polylineLengthM(pts)).toBeGreaterThan(1800);
    expect(polylineLengthM([])).toBe(0);
    expect(polylineLengthM([[47, 123]])).toBe(0);
  });

  it('spreads a duration evenly over the track', () => {
    const pts: [number, number][] = [
      [47.0, 123.0],
      [47.005, 123.0],
      [47.01, 123.0],
    ];
    const samples = paceSamplesFromCoords(pts, 600);
    expect(samples).toHaveLength(2);
    expect(samples[0].timeSec).toBe(300);
    expect(samples[1].timeSec).toBeCloseTo(600, 5);
    expect(samples[1].paceMinPerKm).toBeGreaterThan(0);
  });

  it('drops the startup window from the curve and rejects degenerate input', () => {
    const pts: [number, number][] = Array.from({ length: 11 }, (_, i) => [47 + i * 0.001, 123]);
    const samples = paceSamplesFromCoords(pts, 1000);
    // 15.5% of 1000s is the startup window; the first 100s sample is dropped.
    expect(samples[0].timeSec).toBe(200);
    expect(samples).toHaveLength(9);
    expect(paceSamplesFromCoords(pts.slice(0, 2), 600)).toEqual([]);
    expect(paceSamplesFromCoords(pts, 0)).toEqual([]);
  });

  it('formats duration and pace, and shows a dash for nonsense input', () => {
    expect(formatDuration(0)).toBe('—');
    expect(formatDuration(754)).toBe('12′34″');
    expect(formatDuration(3725)).toBe('1:02:05');
    expect(formatPace(1, 450)).toBe('7′30″/km');
    expect(formatPace(0, 450)).toBe('—');
  });
});
