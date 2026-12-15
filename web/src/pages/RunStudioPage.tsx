import { useQuery, useQueryClient } from '@tanstack/react-query';
import {
  AlertTriangle,
  ArrowLeftRight,
  Bookmark,
  CheckCircle2,
  Compass,
  Crosshair,
  Eraser,
  Flag,
  Gauge,
  Info,
  Layers,
  MapPin,
  Pencil,
  Play,
  RotateCcw,
  Save,
  ShieldCheck,
  Shuffle,
  Sparkles,
  Trash2,
  Wand2,
  XCircle,
} from 'lucide-react';
import { useEffect, useMemo, useState } from 'react';
import { api } from '@/api/client';
import type {
  AccountsResponse,
  CheckpointItem,
  FenceItem,
  PlanIssue,
  PlanResponse,
  RecommendResponse,
  RoutePreset,
  RunResponse,
  StartTimePreview,
} from '@/api/types';
import { LeafletMap } from '@/components/LeafletMap';
import { PaceCurveChart } from '@/components/PaceCurveChart';
import { Badge, Button, Card, cn, Modal, useToast } from '@/components/ui';
import { type CoordLatLng, paceSamplesFromCoords, polylineLengthM, toGcj02 } from '@/lib/geo';

function fmtPaceSec(secPerKm: number): string {
  if (!Number.isFinite(secPerKm) || secPerKm <= 0) return '—';
  const total = Math.round(secPerKm);
  return `${Math.floor(total / 60)}′${String(total % 60).padStart(2, '0')}″`;
}

function estimateGait(vMps: number): { cadence: number; stride: number } {
  if (!(vMps > 0)) return { cadence: 0, stride: 0 };
  if (vMps >= 2.0) {
    let cadence = Math.max(100, Math.min(210, 34.4 + 44.5 * vMps));
    let stride = (vMps * 60) / cadence;
    if (stride > 1.7 || stride < 0.5) {
      stride = Math.max(0.5, Math.min(1.7, stride));
      cadence = (vMps * 60) / stride;
    }
    return { cadence, stride };
  }
  const anchor = 0.9733;
  const stride0 = Math.max(
    1e-6,
    Math.min(
      anchor,
      vMps >= 1.4 ? 0.47 + ((vMps - 1.4) * (anchor - 0.47)) / 0.6 : (0.47 * vMps) / 1.4,
    ),
  );
  const cadence = Math.max(60, (vMps * 60) / stride0);
  return { cadence, stride: (vMps * 60) / cadence };
}

function normalizePlanIssues(
  plan: PlanResponse,
): { severity: 'fatal' | 'warn' | 'info'; text: string }[] {
  if (Array.isArray(plan.issueItems) && plan.issueItems.length > 0) {
    return plan.issueItems.map((item) => {
      const sev = item.severity === 'fatal' ? 'fatal' : item.severity === 'info' ? 'info' : 'warn';
      const prefix = item.code ? `[${item.code}] ` : '';
      return { severity: sev, text: `${prefix}${item.message || ''}` };
    });
  }
  return (plan.issues ?? []).map((item) => {
    if (typeof item === 'object' && item !== null) {
      const obj = item as PlanIssue;
      const sev = obj.severity === 'fatal' ? 'fatal' : obj.severity === 'info' ? 'info' : 'warn';
      return {
        severity: sev,
        text: `${obj.code ? `[${obj.code}] ` : ''}${obj.message || ''}`,
      };
    }
    const raw = String(item);
    const trimmed = raw.trim();
    if (trimmed.startsWith('✗') || trimmed.startsWith('×') || trimmed.includes('致命')) {
      return { severity: 'fatal', text: raw };
    }
    if (trimmed.startsWith('·') || trimmed.startsWith('•') || trimmed.includes('提示')) {
      return { severity: 'info', text: raw };
    }
    return { severity: 'warn', text: raw };
  });
}

// 默认起跑定位（高德 GCJ-02：经度 117.201678，纬度 34.220931）
const DEFAULT_START_LAT = '34.220931';
const DEFAULT_START_LNG = '117.201678';
// 按账号隔离保存在 sessionStorage：同账号切页面保留，切账号自动切换/清空，关闭标签页自动清除；长久保存走「存为预设」
const LEGACY_DRAFT_KEY = 'pace_forge_run_studio_draft_v1';
const RUN_STUDIO_DRAFT_PREFIX = 'pace_forge_run_studio_draft_v2:';

interface RunStudioDraft {
  sportType: '1' | '4';
  routeMode: 'free' | 'stadium' | 'stadium_spatial' | 'draw';
  lane: string;
  distance: string;
  paceMin: string;
  paceMax: string;
  autoDur: boolean;
  duration: string;
  naturalJitter: boolean;
  altMin: string;
  altMax: string;
  steps: string;
  noRoads: boolean;
  whenMode: 'now' | 'at' | 'ago' | 'rand';
  atTime: string;
  daysAgo: string;
  agoMin: string;
  coordSys: 'gcj02' | 'bd09' | 'wgs84';
  latStr: string;
  lngStr: string;
  endLatStr: string;
  endLngStr: string;
  selectedFenceIdx: string;
  activePresetId: string;
  showPreviewTrack: boolean;
  fence: FenceItem | null;
  checkpoints: CheckpointItem[];
  drawnPoints: CoordLatLng[];
  recommendInfo: RecommendResponse | null;
  planResult: PlanResponse | null;
}

function draftKeyFor(accountId: string): string {
  return `${RUN_STUDIO_DRAFT_PREFIX}${accountId}`;
}

function loadSessionDraft(accountId: string): Partial<RunStudioDraft> {
  try {
    // 清理旧版未按账号隔离的全局草稿，防止残留上个账号的轨迹
    window.sessionStorage.removeItem(LEGACY_DRAFT_KEY);
    if (!accountId) return {};
    const raw = window.sessionStorage.getItem(draftKeyFor(accountId));
    if (!raw) return {};
    const parsed: unknown = JSON.parse(raw);
    if (parsed && typeof parsed === 'object') {
      return parsed as Partial<RunStudioDraft>;
    }
  } catch {
    // 忽略损坏或禁用存储
  }
  return {};
}

function saveSessionDraft(accountId: string, draft: RunStudioDraft): void {
  if (!accountId) return;
  const key = draftKeyFor(accountId);
  try {
    window.sessionStorage.setItem(key, JSON.stringify(draft));
  } catch {
    // 若大轨迹超出配额，退回仅保存表单与手绘控制点
    try {
      const compact: RunStudioDraft = { ...draft, planResult: null };
      window.sessionStorage.setItem(key, JSON.stringify(compact));
    } catch {
      // 隐私模式下忽略
    }
  }
}

function clearSessionDraft(accountId: string): void {
  try {
    window.sessionStorage.removeItem(LEGACY_DRAFT_KEY);
    if (accountId) window.sessionStorage.removeItem(draftKeyFor(accountId));
  } catch {
    // 忽略
  }
}

export function RunStudioPage() {
  const queryClient = useQueryClient();
  const toast = useToast();

  // 订阅当前激活账号：切换账号时立刻隔离地图图层、预览轨迹与表单草稿
  const { data: accountsData } = useQuery({
    queryKey: ['accounts'],
    queryFn: api.accounts,
    staleTime: 15_000,
  });
  const currentAccountId = accountsData?.current ?? '';

  const [initialAccountId] = useState<string>(
    () => queryClient.getQueryData<AccountsResponse>(['accounts'])?.current ?? '',
  );
  const [initialDraft] = useState<Partial<RunStudioDraft>>(() =>
    loadSessionDraft(initialAccountId),
  );
  // 只有 hydratedAccountId === currentAccountId 时才回写 sessionStorage，彻底避免切账号瞬间串写
  const [hydratedAccountId, setHydratedAccountId] = useState<string>(initialAccountId);

  // 核心表单参数（同账号切换页面从 sessionStorage 恢复；切换账号自动切换到该账号独立草稿；关闭页面自动清除）
  const [sportType, setSportType] = useState<'1' | '4'>(initialDraft.sportType === '4' ? '4' : '1');
  const [routeMode, setRouteMode] = useState<'free' | 'stadium' | 'stadium_spatial' | 'draw'>(
    initialDraft.routeMode === 'stadium' ||
      initialDraft.routeMode === 'stadium_spatial' ||
      initialDraft.routeMode === 'draw'
      ? initialDraft.routeMode
      : 'free',
  );
  const [lane, setLane] = useState(initialDraft.lane ?? '1');
  const [distance, setDistance] = useState(initialDraft.distance ?? '2.0');
  const [paceMin, setPaceMin] = useState(initialDraft.paceMin ?? '7.6');
  const [paceMax, setPaceMax] = useState(initialDraft.paceMax ?? '7.9');
  const [autoDur, setAutoDur] = useState(initialDraft.autoDur ?? true);
  const [duration, setDuration] = useState(initialDraft.duration ?? '15.5');
  const [naturalJitter, setNaturalJitter] = useState(initialDraft.naturalJitter ?? true);
  const [altMin, setAltMin] = useState(initialDraft.altMin ?? '');
  const [altMax, setAltMax] = useState(initialDraft.altMax ?? '');
  const [steps, setSteps] = useState(initialDraft.steps ?? '');
  const [noRoads, setNoRoads] = useState(initialDraft.noRoads ?? false);

  // 时间模式
  const [whenMode, setWhenMode] = useState<'now' | 'at' | 'ago' | 'rand'>(
    initialDraft.whenMode === 'at' ||
      initialDraft.whenMode === 'ago' ||
      initialDraft.whenMode === 'rand'
      ? initialDraft.whenMode
      : 'now',
  );
  const [atTime, setAtTime] = useState(initialDraft.atTime ?? '07:30');
  const [daysAgo, setDaysAgo] = useState(initialDraft.daysAgo ?? '0');
  const [agoMin, setAgoMin] = useState(initialDraft.agoMin ?? '60');

  // 坐标与围栏（默认起跑地址：纬度 34.220931，经度 117.201678，GCJ-02）
  const [coordSys, setCoordSys] = useState<'gcj02' | 'bd09' | 'wgs84'>(
    initialDraft.coordSys === 'bd09' || initialDraft.coordSys === 'wgs84'
      ? initialDraft.coordSys
      : 'gcj02',
  );
  const [latStr, setLatStr] = useState(
    typeof initialDraft.latStr === 'string' ? initialDraft.latStr : DEFAULT_START_LAT,
  );
  const [lngStr, setLngStr] = useState(
    typeof initialDraft.lngStr === 'string' ? initialDraft.lngStr : DEFAULT_START_LNG,
  );
  const [endLatStr, setEndLatStr] = useState(initialDraft.endLatStr ?? '');
  const [endLngStr, setEndLngStr] = useState(initialDraft.endLngStr ?? '');
  const [selectedFenceIdx, setSelectedFenceIdx] = useState(initialDraft.selectedFenceIdx ?? '');

  // 路线预设状态
  const [activePresetId, setActivePresetId] = useState(initialDraft.activePresetId ?? '');
  const [presetModalOpen, setPresetModalOpen] = useState(false);
  const [presetName, setPresetName] = useState('');
  const [presetSaving, setPresetSaving] = useState(false);

  // 地图交互状态
  const [mapMode, setMapMode] = useState<'none' | 'pick-start' | 'pick-end' | 'draw' | 'blocker'>(
    'none',
  );
  const [showPreviewTrack, setShowPreviewTrack] = useState(initialDraft.showPreviewTrack ?? true);
  const [fence, setFence] = useState<FenceItem | null>(initialDraft.fence ?? null);
  const [checkpoints, setCheckpoints] = useState<CheckpointItem[]>(
    Array.isArray(initialDraft.checkpoints) ? initialDraft.checkpoints : [],
  );
  const [drawnPoints, setDrawnPoints] = useState<CoordLatLng[]>(
    Array.isArray(initialDraft.drawnPoints) ? initialDraft.drawnPoints : [],
  );
  const [blockers, setBlockers] = useState<CoordLatLng[][]>([]);
  const [activeBlocker, setActiveBlocker] = useState<CoordLatLng[]>([]);

  // 规划 & 提交结果（提交成功结果 runResult 仅展示当次，不持久化跨页面/跨账号）
  const [planLoading, setPlanLoading] = useState(false);
  const [pointsLoading, setPointsLoading] = useState(false);
  const [recommendLoading, setRecommendLoading] = useState(false);
  const [recommendInfo, setRecommendInfo] = useState<RecommendResponse | null>(
    initialDraft.recommendInfo ?? null,
  );
  const [planResult, setPlanResult] = useState<PlanResponse | null>(
    initialDraft.planResult ?? null,
  );
  const [runResult, setRunResult] = useState<RunResponse | null>(null);
  const [confirmState, setConfirmState] = useState<{
    dist: number;
    dur: number;
    startPreview: StartTimePreview | null;
  } | null>(null);
  const [submitLoading, setSubmitLoading] = useState(false);

  // 切换账号时：立刻清空上个账号的轨迹/围栏/点位/提交结果，并加载新账号的独立草稿（或干净默认值）
  useEffect(() => {
    if (!currentAccountId || currentAccountId === hydratedAccountId) return;
    const d = loadSessionDraft(currentAccountId);
    setSportType(d.sportType === '4' ? '4' : '1');
    setRouteMode(
      d.routeMode === 'stadium' || d.routeMode === 'stadium_spatial' || d.routeMode === 'draw'
        ? d.routeMode
        : 'free',
    );
    setLane(d.lane ?? '1');
    setDistance(d.distance ?? '2.0');
    setPaceMin(d.paceMin ?? '7.6');
    setPaceMax(d.paceMax ?? '7.9');
    setAutoDur(d.autoDur ?? true);
    setDuration(d.duration ?? '15.5');
    setNaturalJitter(d.naturalJitter ?? true);
    setAltMin(d.altMin ?? '');
    setAltMax(d.altMax ?? '');
    setSteps(d.steps ?? '');
    setNoRoads(d.noRoads ?? false);
    setWhenMode(
      d.whenMode === 'at' || d.whenMode === 'ago' || d.whenMode === 'rand' ? d.whenMode : 'now',
    );
    setAtTime(d.atTime ?? '07:30');
    setDaysAgo(d.daysAgo ?? '0');
    setAgoMin(d.agoMin ?? '60');
    setCoordSys(d.coordSys === 'bd09' || d.coordSys === 'wgs84' ? d.coordSys : 'gcj02');
    setLatStr(typeof d.latStr === 'string' ? d.latStr : DEFAULT_START_LAT);
    setLngStr(typeof d.lngStr === 'string' ? d.lngStr : DEFAULT_START_LNG);
    setEndLatStr(d.endLatStr ?? '');
    setEndLngStr(d.endLngStr ?? '');
    setSelectedFenceIdx(d.selectedFenceIdx ?? '');
    setActivePresetId(d.activePresetId ?? '');
    setMapMode('none');
    setShowPreviewTrack(d.showPreviewTrack ?? true);
    setFence(d.fence ?? null);
    setCheckpoints(Array.isArray(d.checkpoints) ? d.checkpoints : []);
    setDrawnPoints(Array.isArray(d.drawnPoints) ? d.drawnPoints : []);
    setRecommendInfo(d.recommendInfo ?? null);
    setPlanResult(d.planResult ?? null);
    setRunResult(null);
    setConfirmState(null);
    setHydratedAccountId(currentAccountId);
  }, [currentAccountId, hydratedAccountId]);

  // 按当前账号自动暂存到 sessionStorage：同账号切换菜单页面返回不丢数据，关闭标签页自动清除
  useEffect(() => {
    if (!hydratedAccountId || hydratedAccountId !== currentAccountId) return;
    saveSessionDraft(hydratedAccountId, {
      sportType,
      routeMode,
      lane,
      distance,
      paceMin,
      paceMax,
      autoDur,
      duration,
      naturalJitter,
      altMin,
      altMax,
      steps,
      noRoads,
      whenMode,
      atTime,
      daysAgo,
      agoMin,
      coordSys,
      latStr,
      lngStr,
      endLatStr,
      endLngStr,
      selectedFenceIdx,
      activePresetId,
      showPreviewTrack,
      fence,
      checkpoints,
      drawnPoints,
      recommendInfo,
      planResult,
    });
  }, [
    hydratedAccountId,
    currentAccountId,
    sportType,
    routeMode,
    lane,
    distance,
    paceMin,
    paceMax,
    autoDur,
    duration,
    naturalJitter,
    altMin,
    altMax,
    steps,
    noRoads,
    whenMode,
    atTime,
    daysAgo,
    agoMin,
    coordSys,
    latStr,
    lngStr,
    endLatStr,
    endLngStr,
    selectedFenceIdx,
    activePresetId,
    showPreviewTrack,
    fence,
    checkpoints,
    drawnPoints,
    recommendInfo,
    planResult,
  ]);

  const { data: fencesData } = useQuery({
    queryKey: ['fences', currentAccountId],
    queryFn: api.fences,
    staleTime: 300_000,
  });

  const { data: presetsData, refetch: refetchPresets } = useQuery({
    queryKey: ['presets'],
    queryFn: api.presets,
    staleTime: 60_000,
  });

  // 后台读取当前学校规则，驱动安全区仪表与步幅预警
  const { data: policyRecommend } = useQuery({
    queryKey: ['recommend-policy', currentAccountId, sportType],
    queryFn: () => api.recommend({ sportType: Number(sportType) }),
    staleTime: 300_000,
    retry: 0,
  });

  const activePolicy = recommendInfo?.policy ?? policyRecommend?.policy ?? null;

  const presets = presetsData?.items ?? [];

  useEffect(() => {
    api
      .blockers()
      .then((res) => {
        if (Array.isArray(res.polys)) setBlockers(res.polys);
      })
      .catch(() => {});
  }, []);

  const computedDur = useMemo(() => {
    const d = Number(distance);
    const p1 = Number(paceMin);
    const p2 = Number(paceMax);
    if (autoDur && d > 0 && p1 > 0 && p2 >= p1) {
      return Number((((p1 + p2) / 2) * d).toFixed(1));
    }
    return Number(duration) || 12;
  }, [autoDur, distance, paceMin, paceMax, duration]);

  // 实时「平均配速 / 主体配速 / 步幅步频」安全区估算（与后端 15.5% 起步窗口及步态模型对齐）
  const paceAnalysis = useMemo(() => {
    const dist = Number(distance);
    const durMin = computedDur;
    if (!(dist > 0) || !(durMin > 0)) return null;
    const totalSec = durMin * 60;
    const startupSec = Math.round(totalSec * 0.155);
    const avgPaceSec = totalSec / dist;
    const bodyPaceSec = Math.max(60, (totalSec - startupSec) / (dist * (1 - 0.011)));
    const avgV = (dist * 1000) / Math.max(1, totalSec);
    const g = estimateGait(avgV);

    const paceFast = activePolicy?.paceFast ?? 3.0;
    const paceSlow = activePolicy?.paceSlow ?? 10.0;
    const lowerBound = paceFast * 60;
    const upperBound = paceSlow * 60;
    const marginLo = bodyPaceSec - lowerBound;
    const marginHi = upperBound - avgPaceSec;
    const minMargin = Math.min(marginLo, marginHi);

    const manualSteps = steps.trim() ? Number(steps) : 0;
    const manualCad = manualSteps > 0 ? (manualSteps * 60) / Math.max(1, totalSec) : null;
    const gaitRisk = manualCad !== null && Math.abs(manualCad - g.cadence) > 22;
    const strideRisk = g.stride > 1.04 || g.stride < 0.42;

    let status: 'safe' | 'edge' | 'danger' = 'safe';
    let hint = '';
    if (avgPaceSec < lowerBound || avgPaceSec > upperBound || marginLo < 0) {
      status = 'danger';
      hint =
        marginLo < 0
          ? `扣掉起步窗口后主体配速突破学校上限 ${fmtPaceSec(lowerBound)}，易触发越界`
          : `平均配速超出学校区间 ${fmtPaceSec(lowerBound)}~${fmtPaceSec(upperBound)}`;
    } else if (gaitRisk) {
      status = 'edge';
      hint = `手填步数折合 ${Math.round(manualCad!)} 步/分，与典型步频 ${Math.round(g.cadence)} 差较大，建议清空目标步数或点智能配参`;
    } else if (strideRisk) {
      status = 'edge';
      hint = `预估步幅 ${g.stride.toFixed(2)} m 偏接近 1.03 m 告警线，建议稍微放慢配速或点智能配参`;
    } else if (minMargin < 45) {
      status = 'edge';
      hint = '扣掉起步窗口后主体配速偏贴边，建议留足安全余量';
    }

    const scaleLo = Math.max(120, lowerBound - 60);
    const scaleHi = upperBound + 60;
    const pct = Math.max(0, Math.min(100, ((bodyPaceSec - scaleLo) / (scaleHi - scaleLo)) * 100));
    const safeLeftPct = ((lowerBound - scaleLo) / (scaleHi - scaleLo)) * 100;
    const safeRightPct = ((scaleHi - upperBound) / (scaleHi - scaleLo)) * 100;
    return {
      avgPaceSec,
      bodyPaceSec,
      status,
      minMargin,
      pct,
      safeLeftPct,
      safeRightPct,
      startupSec,
      cadence: g.cadence,
      stride: g.stride,
      paceFast,
      paceSlow,
      hint,
    };
  }, [distance, computedDur, activePolicy, steps]);

  const coordSwapped = useMemo(() => {
    const a = Number(latStr);
    const b = Number(lngStr);
    return (
      Boolean(latStr.trim() && lngStr.trim()) &&
      Number.isFinite(a) &&
      Number.isFinite(b) &&
      a > 60 &&
      b > 0 &&
      b < 60
    );
  }, [latStr, lngStr]);

  const startAnchor = useMemo<CoordLatLng | null>(() => {
    const a = Number(latStr);
    const b = Number(lngStr);
    if (!latStr.trim() || !lngStr.trim() || !Number.isFinite(a) || !Number.isFinite(b)) return null;
    if (a < -90 || a > 90 || b < -180 || b > 180) return null;
    return toGcj02(a, b, coordSys);
  }, [latStr, lngStr, coordSys]);

  const handleSmartCoordInput = (raw: string, field: 'lat' | 'lng') => {
    // 支持直接粘贴高德/百度「117.20,34.22」或「34.22, 117.20」自动拆分
    const parts = raw
      .trim()
      .split(/[,，\s]+/)
      .filter(Boolean);
    if (parts.length === 2) {
      const n1 = Number(parts[0]);
      const n2 = Number(parts[1]);
      if (Number.isFinite(n1) && Number.isFinite(n2)) {
        // 中国区域：纬度约 3~54，经度约 73~136；如果第一个数 > 60 且第二个数 < 60，说明是「经度,纬度」顺序
        if (n1 > 60 && n2 > 0 && n2 < 60) {
          setLatStr(parts[1]);
          setLngStr(parts[0]);
          toast.push(`已自动按「纬度, 经度」填入：纬度 ${parts[1]}，经度 ${parts[0]}`, 'info');
          return;
        }
        setLatStr(parts[0]);
        setLngStr(parts[1]);
        toast.push(`已自动拆分填入：纬度 ${parts[0]}，经度 ${parts[1]}`, 'info');
        return;
      }
    }
    if (field === 'lat') setLatStr(raw);
    else setLngStr(raw);
  };

  const endAnchor = useMemo<CoordLatLng | null>(() => {
    const a = Number(endLatStr);
    const b = Number(endLngStr);
    if (!endLatStr.trim() || !endLngStr.trim() || !Number.isFinite(a) || !Number.isFinite(b)) {
      return null;
    }
    return [a, b];
  }, [endLatStr, endLngStr]);

  const drawnLengthM = useMemo(() => polylineLengthM(drawnPoints), [drawnPoints]);

  const handleSmartRecommend = async (useOptimalDistance = false) => {
    setRecommendLoading(true);
    try {
      const curDist = Number(distance);
      // 若起点经纬度填反，先一并传入由后端纠正并写回
      const rawA = Number(latStr);
      const rawB = Number(lngStr);
      const reqLat =
        startAnchor?.[0] ?? (latStr.trim() && Number.isFinite(rawA) ? rawA : undefined);
      const reqLng =
        startAnchor?.[1] ?? (lngStr.trim() && Number.isFinite(rawB) ? rawB : undefined);
      const res = await api.recommend({
        sportType: Number(sportType),
        distance: !useOptimalDistance && curDist > 0 ? curDist : undefined,
        lat: reqLat,
        lng: reqLng,
      });
      setRecommendInfo(res);
      // 1. 核心里程 / 配速 / 时长 / 自然浮动 / 步数自动推算
      setDistance(String(res.distance));
      setPaceMin(String(res.paceMin));
      setPaceMax(String(res.paceMax));
      setAutoDur(res.autoDur ?? true);
      setDuration(String(res.durationMin));
      setSteps('');
      setNaturalJitter(res.naturalJitter ?? true);
      // 2. 海拔区间（历史实测 / 地理高程估算）
      if (Number.isFinite(res.altMin) && Number.isFinite(res.altMax)) {
        setAltMin(String(res.altMin));
        setAltMax(String(res.altMax));
      }
      // 3. 安全起跑时刻（防深夜红线 & 防单一整点集中）
      if (res.whenMode) {
        setWhenMode(res.whenMode);
        if (res.atTime) setAtTime(res.atTime);
        if (Number.isFinite(res.daysAgo)) setDaysAgo(String(res.daysAgo));
        if (Number.isFinite(res.agoMin)) setAgoMin(String(res.agoMin));
      }
      // 4. 操场道次轮换、路线模式 & 真实路网开关
      if (Number.isFinite(res.lane) && res.lane >= 1 && res.lane <= 8) {
        setLane(String(res.lane));
      }
      setNoRoads(!res.preferRoads);
      let switchedSpatial = false;
      if (res.recommendedMode === 'stadium_spatial' && sportType === '1' && routeMode !== 'draw') {
        setRouteMode('stadium_spatial');
        setEndLatStr('');
        setEndLngStr('');
        switchedSpatial = true;
      }
      // 5. 坐标自动补全 / 经纬度填反纠正
      if (
        res.anchor &&
        (res.anchor.source === 'swapped_fix' ||
          res.anchor.source === 'fence' ||
          res.anchor.source === 'history')
      ) {
        setCoordSys(res.anchor.coord || 'gcj02');
        setLatStr(res.anchor.lat.toFixed(6));
        setLngStr(res.anchor.lng.toFixed(6));
      }
      toast.push(
        `全维度智能配参完成：${res.distance} km · 配速 ${res.paceMin}~${res.paceMax}${switchedSpatial ? ' · 空间环序' : ''} · 海拔 ${res.altMin}~${res.altMax}m · ${res.whenMode === 'now' ? '现在开始' : `定时 ${res.atTime}`}`,
        'success',
      );
    } catch (err) {
      toast.push(err instanceof Error ? err.message : '智能配参失败', 'error');
    } finally {
      setRecommendLoading(false);
    }
  };

  const handleLoadPreset = (id: string) => {
    setActivePresetId(id);
    if (!id) return;
    const p = presets.find((x) => x.id === id);
    if (!p) return;
    setSportType(p.sportType === 4 ? '4' : '1');
    setRouteMode(p.mode);
    setLane(String(p.lane || 1));
    setDistance(String(p.distance));
    setPaceMin(String(p.paceMin));
    setPaceMax(String(p.paceMax));
    setAltMin(p.altMin !== undefined ? String(p.altMin) : '');
    setAltMax(p.altMax !== undefined ? String(p.altMax) : '');
    setNoRoads(Boolean(p.noRoads));
    setCoordSys('gcj02');
    setLatStr(p.centerLat !== undefined ? String(p.centerLat) : DEFAULT_START_LAT);
    setLngStr(p.centerLng !== undefined ? String(p.centerLng) : DEFAULT_START_LNG);
    setEndLatStr(p.endLat !== undefined ? String(p.endLat) : '');
    setEndLngStr(p.endLng !== undefined ? String(p.endLng) : '');
    setDrawnPoints(p.customPath || []);
    toast.push(`已加载路线预设「${p.name}」`, 'success');
  };

  const handleClearMap = () => {
    setPlanResult(null);
    setRunResult(null);
    setFence(null);
    setCheckpoints([]);
    setDrawnPoints([]);
    setSelectedFenceIdx('');
    setMapMode('none');
    toast.push('已清除地图上的预览轨迹、围栏与打卡点', 'info');
  };

  const handleResetDraft = () => {
    clearSessionDraft(currentAccountId);
    setSportType('1');
    setRouteMode('free');
    setLane('1');
    setDistance('2.0');
    setPaceMin('7.6');
    setPaceMax('7.9');
    setAutoDur(true);
    setDuration('15.5');
    setNaturalJitter(true);
    setAltMin('');
    setAltMax('');
    setSteps('');
    setNoRoads(false);
    setWhenMode('now');
    setAtTime('07:30');
    setDaysAgo('0');
    setAgoMin('60');
    setCoordSys('gcj02');
    setLatStr(DEFAULT_START_LAT);
    setLngStr(DEFAULT_START_LNG);
    setEndLatStr('');
    setEndLngStr('');
    setSelectedFenceIdx('');
    setActivePresetId('');
    setShowPreviewTrack(true);
    setFence(null);
    setCheckpoints([]);
    setDrawnPoints([]);
    setRecommendInfo(null);
    setPlanResult(null);
    setRunResult(null);
    toast.push(`已重置为默认配置（默认起点 ${DEFAULT_START_LAT}, ${DEFAULT_START_LNG}）`, 'info');
  };

  const handleSavePreset = async () => {
    const name = presetName.trim();
    if (!name) {
      toast.push('请给路线预设起个名字', 'warn');
      return;
    }
    setPresetSaving(true);
    try {
      const payload: Omit<RoutePreset, 'updatedAtMs'> = {
        id: activePresetId || '',
        name,
        sportType: Number(sportType) === 4 ? 4 : 1,
        mode: routeMode,
        lane: Number(lane) || 1,
        distance: Number(distance) || 2.0,
        paceMin: Number(paceMin) || 5.8,
        paceMax: Number(paceMax) || 6.8,
        altMin: altMin.trim() ? Number(altMin) : undefined,
        altMax: altMax.trim() ? Number(altMax) : undefined,
        centerLat: startAnchor?.[0],
        centerLng: startAnchor?.[1],
        endLat: endAnchor?.[0],
        endLng: endAnchor?.[1],
        noRoads,
        customPath: drawnPoints,
      };
      const res = await api.savePreset(payload);
      setActivePresetId(res.preset.id);
      setPresetModalOpen(false);
      await refetchPresets();
      await queryClient.invalidateQueries({ queryKey: ['overview'] });
      toast.push(`预设「${res.preset.name}」已保存`, 'success');
    } catch (err) {
      toast.push(err instanceof Error ? err.message : '保存预设失败', 'error');
    } finally {
      setPresetSaving(false);
    }
  };

  const handleDeletePreset = async () => {
    if (!activePresetId) return;
    try {
      await api.deletePreset(activePresetId);
      setActivePresetId('');
      await refetchPresets();
      await queryClient.invalidateQueries({ queryKey: ['overview'] });
      toast.push('已删除当前路线预设', 'info');
    } catch (err) {
      toast.push(err instanceof Error ? err.message : '删除预设失败', 'error');
    }
  };

  const handleReverseRoute = () => {
    if (drawnPoints.length >= 2) {
      setDrawnPoints((prev) => [...prev].reverse());
      toast.push('已反转手绘路线方向（反向跑为自然真人特征，可降低轨迹同向重合度）', 'success');
      return;
    }
    if (startAnchor && endAnchor) {
      setCoordSys('gcj02');
      setLatStr(endAnchor[0].toFixed(6));
      setLngStr(endAnchor[1].toFixed(6));
      setEndLatStr(startAnchor[0].toFixed(6));
      setEndLngStr(startAnchor[1].toFixed(6));
      toast.push('已互换起点与终点坐标，按反方向规划路线', 'success');
      return;
    }
    toast.push('请先绘制手绘轨迹，或同时设置起点与终点后再反转方向', 'warn');
  };

  const handleSelectFence = (idxStr: string) => {
    setSelectedFenceIdx(idxStr);
    const list = fencesData?.fences ?? [];
    const chosen = list[Number(idxStr)];
    if (!chosen) return;
    setFence(chosen);
    if (chosen.anchorGcj) {
      const [lat, lng] = chosen.anchorGcj;
      setCoordSys('gcj02');
      setLatStr(lat.toFixed(6));
      setLngStr(lng.toFixed(6));
      toast.push(`已定位到「${chosen.name}」内部锚点，可在地图上调整实际起点`, 'info');
    }
  };

  const handleFetchPoints = async () => {
    if (coordSwapped) {
      toast.push(
        '起点经纬度似乎填反了（纬度应在 3~54，经度在 73~136），请先点「一键互换」',
        'warn',
      );
      return;
    }
    setPointsLoading(true);
    try {
      const dist = Number(distance) || 2;
      const res = await api.points({
        lat: startAnchor?.[0],
        lng: startAnchor?.[1],
        distance: dist,
      });
      if (res.fence) setFence(res.fence);
      setCheckpoints(res.points || []);
      toast.push(`已获取 ${res.count} 个打卡点（锚点：${res.anchorFrom}）`, 'success');
    } catch (err) {
      toast.push(err instanceof Error ? err.message : '拉取围栏与点位失败', 'error');
    } finally {
      setPointsLoading(false);
    }
  };

  const pickExecutionParams = (): { dist: number; dur: number } => {
    const baseDist = Number(distance);
    const dist = naturalJitter
      ? Number((baseDist + 0.04 + Math.random() * 0.18).toFixed(2))
      : baseDist;
    const p1 = Number(paceMin);
    const p2 = Number(paceMax);
    let dur: number;
    if (autoDur && dist > 0 && p1 > 0 && p2 >= p1) {
      const pace = p1 + Math.random() * (p2 - p1);
      dur = Number((pace * dist).toFixed(1));
    } else {
      dur = Number(duration);
    }
    return { dist, dur };
  };

  const buildPayload = (
    distKm: number,
    durMinutes: number,
    startAtMs?: number,
  ): Record<string, unknown> => {
    if (
      Boolean(latStr.trim()) !== Boolean(lngStr.trim()) ||
      ((latStr.trim() || lngStr.trim()) && !startAnchor)
    ) {
      throw new Error('起点经纬度必须成对填写，并在有效范围内');
    }
    if (
      Boolean(endLatStr.trim()) !== Boolean(endLngStr.trim()) ||
      ((endLatStr.trim() || endLngStr.trim()) &&
        (!endAnchor || Math.abs(endAnchor[0]) > 90 || Math.abs(endAnchor[1]) > 180))
    ) {
      throw new Error('终点经纬度必须成对填写，并使用高德 GCJ-02 坐标');
    }
    const st = Number(sportType);
    const body: Record<string, unknown> = {
      distance: distKm,
      duration: durMinutes,
      runMode: st === 1 ? 1 : 2,
      sportType: st,
      mode: routeMode,
      lane: Number(lane) || 1,
      preferRoads: !noRoads,
    };
    if (altMin.trim() && altMax.trim()) {
      body.altMin = Number(altMin);
      body.altMax = Number(altMax);
    }
    if (steps.trim() && Number(steps) > 0) {
      body.steps = Number(steps);
    }
    if (startAnchor) {
      body.lat = startAnchor[0];
      body.lng = startAnchor[1];
      body.coord = 'gcj02';
    }
    if (endAnchor) {
      body.endLat = endAnchor[0];
      body.endLng = endAnchor[1];
    }
    if (routeMode === 'draw' && drawnPoints.length >= 2) {
      body.customPath = drawnPoints;
    }
    if (startAtMs) {
      body.startAtMs = startAtMs;
    }
    return body;
  };

  const handlePlan = async (overrideMode?: 'free' | 'stadium' | 'stadium_spatial' | 'draw') => {
    if (coordSwapped) {
      toast.push('起点经纬度填反了（纬度应在 3~54，经度在 73~136），请先点「一键互换」', 'warn');
      return;
    }
    const effectiveMode = overrideMode ?? routeMode;
    const { dist, dur } = pickExecutionParams();
    if (!(dist > 0) || !(dur > 0)) {
      toast.push('距离和时长必须是正数', 'warn');
      return;
    }
    if (effectiveMode === 'draw' && drawnPoints.length < 2) {
      toast.push('手绘模式请先在地图上点击绘制至少 2 个轨迹点', 'warn');
      return;
    }
    setPlanLoading(true);
    setRunResult(null);
    try {
      const payload = buildPayload(dist, dur);
      if (overrideMode) {
        payload.mode = overrideMode;
        if (overrideMode === 'stadium_spatial') {
          delete payload.endLat;
          delete payload.endLng;
        }
      }
      const res = await api.plan(payload);
      setPlanResult(res);
      if (res.ok === false) {
        toast.push(res.error || '轨迹生成失败，请查看下方日志', 'error');
        return;
      }
      if (res.fence) setFence(res.fence);
      if (res.checkpoints && res.checkpoints.length > 0) {
        setCheckpoints(res.checkpoints);
      }
      setShowPreviewTrack(true);
      const normIssues = normalizePlanIssues(res);
      const warns = res.warnCount ?? normIssues.filter((i) => i.severity === 'warn').length;
      if (res.blocked) {
        toast.push('轨迹已生成，但存在致命自检问题', 'warn');
      } else if (warns > 0) {
        toast.push(`轨迹已生成，存在 ${warns} 条警告（可点「智能配参」自动优化）`, 'warn');
      } else {
        toast.push('轨迹生成完成，零警告自检通过', 'success');
      }
    } catch (err) {
      toast.push(err instanceof Error ? err.message : '生成轨迹失败', 'error');
    } finally {
      setPlanLoading(false);
    }
  };

  const handleOpenConfirm = async () => {
    if (coordSwapped) {
      toast.push('起点经纬度填反了（纬度应在 3~54，经度在 73~136），请先点「一键互换」', 'warn');
      return;
    }
    const { dist, dur } = pickExecutionParams();
    if (!(dist > 0) || !(dur > 0)) {
      toast.push('距离和时长必须是正数', 'warn');
      return;
    }
    if (routeMode === 'draw' && drawnPoints.length < 2) {
      toast.push('手绘模式请先在地图上绘制路线', 'warn');
      return;
    }
    let startPreview: StartTimePreview | null = null;
    if (whenMode !== 'now') {
      try {
        startPreview = await api.startTimes({
          mode: whenMode,
          dur: String(Math.round(dur * 60)),
          hhmm: atTime,
          days: daysAgo,
          minutes: agoMin,
        });
      } catch (err) {
        toast.push(err instanceof Error ? err.message : '计算起跑时刻失败', 'error');
        return;
      }
    }
    setConfirmState({ dist, dur, startPreview });
  };

  const handleSubmitRun = async () => {
    if (!confirmState) return;
    setSubmitLoading(true);
    try {
      const res = await api.run(
        buildPayload(confirmState.dist, confirmState.dur, confirmState.startPreview?.startMs),
      );
      setRunResult(res);
      // 成绩提交成功后立即清空旧的预览轨迹，避免本次路线一直残留在地图上
      if (res.submitted) {
        setPlanResult(null);
      }
      setConfirmState(null);
      await queryClient.invalidateQueries();
      toast.push(
        res.submitted ? `提交成功！记录 ID：${res.recordId ?? '—'}` : '流程完成但未提交',
        res.submitted ? 'success' : 'warn',
      );
    } catch (err) {
      toast.push(err instanceof Error ? err.message : '提交失败', 'error');
    } finally {
      setSubmitLoading(false);
    }
  };

  const handleMapClick = (lat: number, lng: number) => {
    if (mapMode === 'pick-start') {
      setCoordSys('gcj02');
      setLatStr(lat.toFixed(6));
      setLngStr(lng.toFixed(6));
      setMapMode('none');
      toast.push(`已选定起点：${lat.toFixed(5)}, ${lng.toFixed(5)}`, 'info');
    } else if (mapMode === 'pick-end') {
      setEndLatStr(lat.toFixed(6));
      setEndLngStr(lng.toFixed(6));
      setMapMode('none');
      toast.push(`已选定终点：${lat.toFixed(5)}, ${lng.toFixed(5)}`, 'info');
    } else if (mapMode === 'draw') {
      setDrawnPoints((prev) => [...prev, [lat, lng]]);
    } else if (mapMode === 'blocker') {
      setActiveBlocker((prev) => [...prev, [lat, lng]]);
    }
  };

  const handleSaveBlockers = async () => {
    const next = activeBlocker.length >= 3 ? [...blockers, activeBlocker] : blockers;
    try {
      const res = await api.saveBlockers(next);
      setBlockers(next);
      setActiveBlocker([]);
      setMapMode('none');
      toast.push(`已保存 ${res.saved} 块建筑禁区`, 'success');
    } catch (err) {
      toast.push(err instanceof Error ? err.message : '保存禁区失败', 'error');
    }
  };

  return (
    <div className="space-y-5">
      {/* Header */}
      <div className="flex flex-col gap-3 sm:flex-row sm:items-center sm:justify-between">
        <div>
          <h1 className="text-xl font-bold tracking-tight text-[var(--ink)]">刷跑中心</h1>
          <p className="text-xs text-[var(--muted)]">
            切换页面自动暂存草稿（关闭页面自动清除）· 点击「存为预设」长久保存 · 先自检再提交
          </p>
        </div>
        <div className="flex flex-wrap items-center gap-2">
          <Button
            variant="outline"
            size="sm"
            onClick={() => void handleSmartRecommend(false)}
            loading={recommendLoading}
          >
            <Wand2 className="size-3.5 text-[var(--brand)]" />
            智能配参
          </Button>
          <Button
            variant="outline"
            size="sm"
            onClick={() => void handleFetchPoints()}
            loading={pointsLoading}
          >
            <Compass className="size-3.5" />
            查围栏 / 点位
          </Button>
          <Button
            variant="primary"
            size="sm"
            onClick={() => void handlePlan()}
            loading={planLoading}
          >
            <Sparkles className="size-3.5" />
            生成并自检
          </Button>
          <Button variant="danger" size="sm" onClick={() => void handleOpenConfirm()}>
            <Play className="size-3.5" />
            提交成绩
          </Button>
        </div>
      </div>

      {/* Preset Bar */}
      <Card className="flex flex-wrap items-center justify-between gap-2.5 px-4 py-3">
        <div className="flex min-w-0 flex-1 flex-wrap items-center gap-2">
          <span className="inline-flex items-center gap-1.5 text-xs font-semibold text-[var(--ink)]">
            <Bookmark className="size-3.5 text-[var(--brand)]" />
            路线预设
          </span>
          <select
            value={activePresetId}
            onChange={(e) => handleLoadPreset(e.target.value)}
            className="h-8 min-w-[180px] rounded-lg border border-[var(--border)] bg-[var(--subtle)]/60 px-2.5 text-xs text-[var(--ink)]"
          >
            <option value="">选择常用方案（共 {presets.length} 条）</option>
            {presets.map((p) => (
              <option key={p.id} value={p.id}>
                {p.name} · {p.distance}km (
                {p.mode === 'draw'
                  ? '手绘'
                  : p.mode === 'stadium_spatial'
                    ? '操场空间环'
                    : p.mode === 'stadium'
                      ? '操场'
                      : '规划'}
                )
              </option>
            ))}
          </select>
          <Button
            variant="outline"
            size="sm"
            onClick={() => {
              const cur = presets.find((p) => p.id === activePresetId);
              setPresetName(cur ? cur.name : `${fence?.name || '校园路线'} ${distance}km`);
              setPresetModalOpen(true);
            }}
          >
            <Save className="size-3.5" />
            存为预设
          </Button>
          {activePresetId && (
            <Button
              variant="ghost"
              size="sm"
              className="text-[var(--danger-text)] hover:bg-[var(--danger-soft)]"
              onClick={() => void handleDeletePreset()}
            >
              <Trash2 className="size-3.5" />
              删除
            </Button>
          )}
        </div>
        <div className="flex items-center gap-2">
          <Button
            variant="ghost"
            size="sm"
            onClick={handleResetDraft}
            title="清空当前会话草稿并恢复默认起点"
          >
            <RotateCcw className="size-3.5" />
            重置默认
          </Button>
          <Button variant="outline" size="sm" onClick={handleReverseRoute}>
            <ArrowLeftRight className="size-3.5" />
            一键反向跑
          </Button>
        </div>
      </Card>

      {/* Main Split Workspace */}
      <div className="grid grid-cols-1 gap-4 lg:grid-cols-12">
        {/* Left Form */}
        <Card className="space-y-4 p-5 lg:col-span-5">
          {/* Sport Type & Route Mode */}
          <div className="grid grid-cols-2 gap-3">
            <div>
              <label className="mb-1 block text-xs font-medium text-[var(--muted)]">跑法</label>
              <select
                value={sportType}
                onChange={(e) => setSportType(e.target.value as '1' | '4')}
                className="h-9 w-full rounded-xl border border-[var(--border)] bg-[var(--subtle)]/50 px-2.5 text-sm text-[var(--ink)]"
              >
                <option value="1">记分跑（校园跑）</option>
                <option value="4">户外跑（自由跑）</option>
              </select>
            </div>
            <div>
              <label className="mb-1 block text-xs font-medium text-[var(--muted)]">路线模式</label>
              <select
                value={routeMode}
                onChange={(e) => {
                  const v = e.target.value as 'free' | 'stadium' | 'stadium_spatial' | 'draw';
                  setRouteMode(v);
                  if (v === 'draw') setMapMode('draw');
                  else if (mapMode === 'draw') setMapMode('none');
                }}
                className="h-9 w-full rounded-xl border border-[var(--border)] bg-[var(--subtle)]/50 px-2.5 text-sm text-[var(--ink)]"
              >
                <option value="free">自动规划（沿路/围栏）</option>
                <option value="stadium">操场绕圈（按服务端点位序）</option>
                <option value="stadium_spatial">操场绕圈 · 空间环序（平滑闭环）</option>
                <option value="draw">手绘自定义轨迹</option>
              </select>
            </div>
          </div>

          {routeMode === 'stadium_spatial' && (
            <div className="flex flex-wrap items-center justify-between gap-2 rounded-xl border border-[var(--brand-border)] bg-[var(--brand-soft)]/50 px-3 py-2 text-[11px] text-[var(--brand-text)]">
              <span>
                按操场周围物理环序平滑绕圈（忽略锯齿编号序，降低「运动数据有问题」风险；需校园跑且不设自定义终点）。
              </span>
              {endAnchor && (
                <button
                  type="button"
                  onClick={() => {
                    setEndLatStr('');
                    setEndLngStr('');
                    toast.push('已清空自定义终点以启用操场空间环序', 'info');
                  }}
                  className="cursor-pointer rounded-md border border-[var(--brand-border)] bg-[var(--surface)] px-2 py-0.5 text-[10px] font-medium hover:opacity-90"
                >
                  清空终点
                </button>
              )}
            </div>
          )}

          {/* Distance, Duration / Lane */}
          <div className="grid grid-cols-2 gap-3">
            <div>
              <label className="mb-1 block text-xs font-medium text-[var(--muted)]">
                基准距离 (km)
              </label>
              <input
                type="number"
                step="0.1"
                min="0.5"
                max="21"
                value={distance}
                onChange={(e) => setDistance(e.target.value)}
                className="font-mono-num h-9 w-full rounded-xl border border-[var(--border)] bg-[var(--subtle)]/50 px-3 text-sm"
              />
            </div>
            {routeMode === 'stadium' ? (
              <div>
                <label className="mb-1 block text-xs font-medium text-[var(--muted)]">
                  跑道道次
                </label>
                <select
                  value={lane}
                  onChange={(e) => setLane(e.target.value)}
                  className="h-9 w-full rounded-xl border border-[var(--border)] bg-[var(--subtle)]/50 px-2.5 text-sm"
                >
                  {[1, 2, 3, 4, 5, 6, 7, 8].map((n) => (
                    <option key={n} value={n}>
                      第 {n} 道
                    </option>
                  ))}
                </select>
              </div>
            ) : (
              <div>
                <label className="mb-1 block text-xs font-medium text-[var(--muted)]">
                  时长 (分钟) {autoDur && <span className="text-[var(--brand-text)]">· 自动</span>}
                </label>
                <input
                  type="number"
                  step="0.5"
                  min="3"
                  max="180"
                  value={autoDur ? computedDur : duration}
                  readOnly={autoDur}
                  onChange={(e) => setDuration(e.target.value)}
                  className="font-mono-num h-9 w-full rounded-xl border border-[var(--border)] bg-[var(--subtle)]/50 px-3 text-sm read-only:opacity-70"
                />
              </div>
            )}
          </div>

          {/* Pace Range & Live Safe Zone Meter */}
          <div className="space-y-2.5 rounded-xl border border-[var(--border)] bg-[var(--subtle)]/40 p-3">
            <div className="flex items-center justify-between text-xs">
              <span className="inline-flex items-center gap-1.5 font-medium text-[var(--ink)]">
                <Gauge className="size-3.5 text-[var(--brand)]" />
                配速区间 (分/km)
              </span>
              <label className="flex cursor-pointer items-center gap-1.5 text-[var(--muted)]">
                <input
                  type="checkbox"
                  checked={autoDur}
                  onChange={(e) => setAutoDur(e.target.checked)}
                />
                自动推算时长
              </label>
            </div>
            <div className="flex items-center gap-2">
              <input
                type="number"
                step="0.1"
                min="2"
                max="12"
                value={paceMin}
                onChange={(e) => setPaceMin(e.target.value)}
                className="font-mono-num h-8 w-full rounded-lg border border-[var(--border)] bg-[var(--surface)] px-2.5 text-xs"
              />
              <span className="text-xs text-[var(--muted)]">~</span>
              <input
                type="number"
                step="0.1"
                min="2"
                max="12"
                value={paceMax}
                onChange={(e) => setPaceMax(e.target.value)}
                className="font-mono-num h-8 w-full rounded-lg border border-[var(--border)] bg-[var(--surface)] px-2.5 text-xs"
              />
            </div>

            {/* 实时主体配速 & 步态安全区仪表 */}
            {paceAnalysis && (
              <div className="space-y-1.5 border-t border-[var(--border)] pt-2.5 text-[11px]">
                <div className="flex flex-wrap items-center justify-between gap-1">
                  <span className="text-[var(--muted)]">
                    平均{' '}
                    <b className="font-mono-num text-[var(--ink)]">
                      {fmtPaceSec(paceAnalysis.avgPaceSec)}
                    </b>{' '}
                    · 主体{' '}
                    <b className="font-mono-num text-[var(--ink)]">
                      {fmtPaceSec(paceAnalysis.bodyPaceSec)}
                    </b>{' '}
                    · 步幅{' '}
                    <b className="font-mono-num text-[var(--ink)]">
                      {paceAnalysis.stride.toFixed(2)}m
                    </b>
                  </span>
                  <div className="flex items-center gap-1.5">
                    <Badge
                      tone={
                        paceAnalysis.status === 'safe'
                          ? 'success'
                          : paceAnalysis.status === 'edge'
                            ? 'warn'
                            : 'danger'
                      }
                    >
                      {paceAnalysis.status === 'safe'
                        ? '零警告区'
                        : paceAnalysis.status === 'edge'
                          ? '偏贴边'
                          : '可能越界'}
                    </Badge>
                    <button
                      type="button"
                      onClick={() => void handleSmartRecommend(false)}
                      disabled={recommendLoading}
                      className="cursor-pointer font-semibold text-[var(--brand-text)] hover:underline disabled:opacity-50"
                    >
                      {recommendLoading ? '计算中…' : '智能配参'}
                    </button>
                  </div>
                </div>
                <div className="relative h-2 w-full overflow-hidden rounded-full border border-[var(--border)] bg-[var(--surface)]">
                  <div
                    className="absolute top-0 bottom-0 bg-[var(--brand)]/25"
                    style={{
                      left: `${paceAnalysis.safeLeftPct}%`,
                      right: `${paceAnalysis.safeRightPct}%`,
                    }}
                  />
                  <div
                    className={cn(
                      'absolute top-0 bottom-0 w-2 -translate-x-1/2 rounded-full',
                      paceAnalysis.status === 'safe'
                        ? 'bg-[var(--brand)]'
                        : paceAnalysis.status === 'edge'
                          ? 'bg-[var(--warn)]'
                          : 'bg-[var(--danger)]',
                    )}
                    style={{ left: `${paceAnalysis.pct}%` }}
                  />
                </div>
                <div className="flex items-center justify-between text-[10px] text-[var(--muted)]">
                  <span>
                    规则配速 {paceAnalysis.paceFast.toFixed(1)}~{paceAnalysis.paceSlow.toFixed(1)}{' '}
                    分/km
                    {activePolicy?.minDistance ? ` · 最低 ${activePolicy.minDistance}m` : ''}
                  </span>
                  <span>典型步频 ~{Math.round(paceAnalysis.cadence)} 步/分</span>
                </div>
                {paceAnalysis.hint && (
                  <div className="flex items-center justify-between gap-2 pt-0.5 text-[11px] text-[var(--warn-text)]">
                    <span>{paceAnalysis.hint}</span>
                    <button
                      type="button"
                      onClick={() => void handleSmartRecommend(false)}
                      className="shrink-0 cursor-pointer font-semibold text-[var(--brand-text)] hover:underline"
                    >
                      一键修正
                    </button>
                  </div>
                )}
              </div>
            )}

            {recommendInfo && (
              <div className="space-y-1.5 rounded-lg border border-[var(--brand)]/30 bg-[var(--brand)]/5 px-2.5 py-2 text-[11px]">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <span className="font-semibold text-[var(--brand-text)]">
                    全维度智能配参已应用（{recommendInfo.policyNote}）
                  </span>
                  <div className="flex items-center gap-2">
                    {recommendInfo.minSafeDistance < recommendInfo.distance && (
                      <button
                        type="button"
                        onClick={() => void handleSmartRecommend(true)}
                        className="cursor-pointer text-[10px] font-medium text-[var(--brand-text)] hover:underline"
                      >
                        用最低安全里程 {recommendInfo.minSafeDistance}km
                      </button>
                    )}
                    <button
                      type="button"
                      onClick={() => setRecommendInfo(null)}
                      className="cursor-pointer text-[10px] text-[var(--muted)] hover:text-[var(--ink)]"
                    >
                      收起
                    </button>
                  </div>
                </div>
                <div className="flex flex-wrap gap-1.5 text-[10px]">
                  <span className="rounded bg-[var(--surface)] px-1.5 py-0.5 text-[var(--ink)] border border-[var(--border)]">
                    海拔 {recommendInfo.altMin}~{recommendInfo.altMax}m
                  </span>
                  <span className="rounded bg-[var(--surface)] px-1.5 py-0.5 text-[var(--ink)] border border-[var(--border)]">
                    时刻{' '}
                    {recommendInfo.whenMode === 'now'
                      ? '现在开始'
                      : `${recommendInfo.daysAgo === 1 ? '昨天' : '今天'} ${recommendInfo.atTime}`}
                  </span>
                  <span className="rounded bg-[var(--surface)] px-1.5 py-0.5 text-[var(--ink)] border border-[var(--border)]">
                    道次 第{recommendInfo.lane}道 · 沿路拟合
                  </span>
                  {recommendInfo.recommendedMode === 'stadium_spatial' && (
                    <span className="rounded bg-[var(--surface)] px-1.5 py-0.5 text-[var(--brand-text)] border border-[var(--brand)]/35 font-medium">
                      路线 空间环序（平滑无自交）
                    </span>
                  )}
                  <span className="rounded bg-[var(--surface)] px-1.5 py-0.5 text-[var(--ink)] border border-[var(--border)]">
                    步数 自动推算
                  </span>
                </div>
                <ul className="list-disc space-y-0.5 pl-4 text-[10.5px] leading-relaxed text-[var(--muted)]">
                  {recommendInfo.reasons.map((r, i) => (
                    <li key={i}>{r}</li>
                  ))}
                </ul>
              </div>
            )}

            <label className="flex cursor-pointer items-center gap-2 border-t border-[var(--border)] pt-2 text-[11px] text-[var(--muted)]">
              <input
                type="checkbox"
                checked={naturalJitter}
                onChange={(e) => setNaturalJitter(e.target.checked)}
              />
              <Shuffle className="size-3 text-[var(--brand)]" />
              开启自然浮动（自动微调 +0.04~0.22 km 防里程雷同）
            </label>
          </div>

          {/* Altitude & Steps */}
          <div className="grid grid-cols-3 gap-2.5">
            <div>
              <label className="mb-1 block text-[11px] text-[var(--muted)]">最低海拔 (m)</label>
              <input
                type="number"
                placeholder="如 40"
                value={altMin}
                onChange={(e) => setAltMin(e.target.value)}
                className="font-mono-num h-8 w-full rounded-lg border border-[var(--border)] bg-[var(--subtle)]/50 px-2.5 text-xs"
              />
            </div>
            <div>
              <label className="mb-1 block text-[11px] text-[var(--muted)]">最高海拔 (m)</label>
              <input
                type="number"
                placeholder="如 60"
                value={altMax}
                onChange={(e) => setAltMax(e.target.value)}
                className="font-mono-num h-8 w-full rounded-lg border border-[var(--border)] bg-[var(--subtle)]/50 px-2.5 text-xs"
              />
            </div>
            <div>
              <label className="mb-1 block text-[11px] text-[var(--muted)]">目标步数</label>
              <input
                type="number"
                placeholder="自动推算"
                value={steps}
                onChange={(e) => setSteps(e.target.value)}
                className="font-mono-num h-8 w-full rounded-lg border border-[var(--border)] bg-[var(--subtle)]/50 px-2.5 text-xs"
              />
            </div>
          </div>

          {/* Start Time Mode */}
          <div className="space-y-2 border-t border-[var(--border)] pt-3">
            <div className="grid grid-cols-2 gap-2.5">
              <div>
                <label className="mb-1 block text-xs font-medium text-[var(--muted)]">
                  起跑时刻
                </label>
                <select
                  value={whenMode}
                  onChange={(e) => setWhenMode(e.target.value as 'now' | 'at' | 'ago' | 'rand')}
                  className="h-8 w-full rounded-lg border border-[var(--border)] bg-[var(--subtle)]/50 px-2 text-xs"
                >
                  <option value="now">现在开始</option>
                  <option value="at">指定时刻</option>
                  <option value="ago">N 分钟前</option>
                  <option value="rand">当天随机</option>
                </select>
              </div>
              {whenMode === 'at' && (
                <div>
                  <label className="mb-1 block text-xs text-[var(--muted)]">时刻</label>
                  <input
                    type="time"
                    value={atTime}
                    onChange={(e) => setAtTime(e.target.value)}
                    className="h-8 w-full rounded-lg border border-[var(--border)] bg-[var(--subtle)]/50 px-2 text-xs"
                  />
                </div>
              )}
              {whenMode === 'ago' && (
                <div>
                  <label className="mb-1 block text-xs text-[var(--muted)]">分钟前</label>
                  <input
                    type="number"
                    min="1"
                    max="4320"
                    value={agoMin}
                    onChange={(e) => setAgoMin(e.target.value)}
                    className="h-8 w-full rounded-lg border border-[var(--border)] bg-[var(--subtle)]/50 px-2 text-xs"
                  />
                </div>
              )}
              {(whenMode === 'at' || whenMode === 'rand') && (
                <div>
                  <label className="mb-1 block text-xs text-[var(--muted)]">几天前 (0=今天)</label>
                  <input
                    type="number"
                    min="0"
                    max="3"
                    value={daysAgo}
                    onChange={(e) => setDaysAgo(e.target.value)}
                    className="h-8 w-full rounded-lg border border-[var(--border)] bg-[var(--subtle)]/50 px-2 text-xs"
                  />
                </div>
              )}
            </div>
          </div>

          {/* Campus & Anchor Coordinates */}
          <div className="space-y-2.5 border-t border-[var(--border)] pt-3">
            <div className="flex items-center justify-between">
              <span className="text-xs font-medium text-[var(--ink)]">校区与定位锚点</span>
              <select
                value={coordSys}
                onChange={(e) => setCoordSys(e.target.value as 'gcj02' | 'bd09' | 'wgs84')}
                className="h-7 rounded-lg border border-[var(--border)] bg-[var(--subtle)]/60 px-2 text-[11px]"
              >
                <option value="gcj02">高德 / 腾讯 GCJ-02</option>
                <option value="bd09">百度 BD-09</option>
                <option value="wgs84">GPS WGS-84</option>
              </select>
            </div>

            {(fencesData?.fences?.length ?? 0) > 0 && (
              <select
                value={selectedFenceIdx}
                onChange={(e) => handleSelectFence(e.target.value)}
                className="h-8 w-full rounded-lg border border-[var(--border)] bg-[var(--subtle)]/50 px-2.5 text-xs"
              >
                <option value="">切换校区 / 场地围栏 ({fencesData?.fences.length} 个)</option>
                {fencesData?.fences.map((f, i) => (
                  <option key={`${f.name}-${i}`} value={String(i)}>
                    {f.name}
                  </option>
                ))}
              </select>
            )}

            <div className="grid grid-cols-2 gap-2">
              <div>
                <label className="mb-1 block text-[11px] text-[var(--muted)]">起点纬度 (lat)</label>
                <input
                  type="text"
                  inputMode="decimal"
                  placeholder="如 34.22（支持粘贴 经,纬）"
                  value={latStr}
                  onChange={(e) => handleSmartCoordInput(e.target.value, 'lat')}
                  className={cn(
                    'font-mono-num h-8 w-full rounded-lg border bg-[var(--subtle)]/50 px-2.5 text-xs',
                    coordSwapped ? 'border-[var(--danger)]' : 'border-[var(--border)]',
                  )}
                />
              </div>
              <div>
                <label className="mb-1 block text-[11px] text-[var(--muted)]">起点经度 (lng)</label>
                <input
                  type="text"
                  inputMode="decimal"
                  placeholder="如 117.20"
                  value={lngStr}
                  onChange={(e) => handleSmartCoordInput(e.target.value, 'lng')}
                  className={cn(
                    'font-mono-num h-8 w-full rounded-lg border bg-[var(--subtle)]/50 px-2.5 text-xs',
                    coordSwapped ? 'border-[var(--danger)]' : 'border-[var(--border)]',
                  )}
                />
              </div>
            </div>

            {coordSwapped && (
              <div className="flex items-center justify-between gap-2 rounded-lg border border-[var(--danger-border)] bg-[var(--danger-soft)] px-2.5 py-1.5 text-[11px] text-[var(--danger-text)]">
                <span>检测到经纬度顺序写反了（高德复制的是「经度,纬度」）</span>
                <button
                  type="button"
                  onClick={() => {
                    const oldLat = latStr;
                    setLatStr(lngStr);
                    setLngStr(oldLat);
                    toast.push('已互换为「纬度 / 经度」正确顺序', 'success');
                  }}
                  className="shrink-0 cursor-pointer font-semibold underline"
                >
                  一键互换
                </button>
              </div>
            )}

            <div className="grid grid-cols-2 gap-2">
              <div>
                <label className="mb-1 block text-[11px] text-[var(--muted)]">
                  终点纬度（高德 GCJ-02，可选）
                </label>
                <input
                  type="number"
                  step="0.000001"
                  placeholder="留空=闭环回起点"
                  value={endLatStr}
                  onChange={(e) => setEndLatStr(e.target.value)}
                  className="font-mono-num h-8 w-full rounded-lg border border-[var(--border)] bg-[var(--subtle)]/50 px-2.5 text-xs"
                />
              </div>
              <div>
                <label className="mb-1 block text-[11px] text-[var(--muted)]">
                  终点经度（高德 GCJ-02，可选）
                </label>
                <input
                  type="number"
                  step="0.000001"
                  placeholder="留空=闭环回起点"
                  value={endLngStr}
                  onChange={(e) => setEndLngStr(e.target.value)}
                  className="font-mono-num h-8 w-full rounded-lg border border-[var(--border)] bg-[var(--subtle)]/50 px-2.5 text-xs"
                />
              </div>
            </div>

            <label className="flex cursor-pointer items-center gap-2 text-xs text-[var(--muted)]">
              <input
                type="checkbox"
                checked={noRoads}
                onChange={(e) => setNoRoads(e.target.checked)}
              />
              纯几何模式（跳过 OSM 路网与高德瓦片识别，网络慢时勾选）
            </label>
          </div>
        </Card>

        {/* Right Map Workspace */}
        <Card className="flex flex-col p-4 lg:col-span-7">
          {/* Map Toolbar */}
          <div className="mb-3 flex flex-wrap items-center justify-between gap-2">
            <div className="flex flex-wrap items-center gap-1.5">
              <Button
                variant={mapMode === 'pick-start' ? 'brand' : 'outline'}
                size="sm"
                onClick={() => setMapMode(mapMode === 'pick-start' ? 'none' : 'pick-start')}
              >
                <Crosshair className="size-3.5" />
                点选起点
              </Button>
              <Button
                variant={mapMode === 'pick-end' ? 'brand' : 'outline'}
                size="sm"
                onClick={() => setMapMode(mapMode === 'pick-end' ? 'none' : 'pick-end')}
              >
                <Flag className="size-3.5" />
                点选终点
              </Button>
              <Button
                variant={mapMode === 'draw' ? 'brand' : 'outline'}
                size="sm"
                onClick={() => {
                  const next = mapMode === 'draw' ? 'none' : 'draw';
                  setMapMode(next);
                  if (next === 'draw') setRouteMode('draw');
                }}
              >
                <Pencil className="size-3.5" />
                手绘轨迹
              </Button>
              <Button
                variant={mapMode === 'blocker' ? 'brand' : 'outline'}
                size="sm"
                onClick={() => setMapMode(mapMode === 'blocker' ? 'none' : 'blocker')}
              >
                <Layers className="size-3.5" />
                画禁区
              </Button>
            </div>

            <div className="flex flex-wrap items-center gap-2">
              <label className="flex cursor-pointer items-center gap-1.5 text-xs text-[var(--muted)]">
                <input
                  type="checkbox"
                  checked={showPreviewTrack}
                  onChange={(e) => setShowPreviewTrack(e.target.checked)}
                />
                显示预览轨迹
              </label>
              {(planResult ||
                runResult ||
                fence ||
                checkpoints.length > 0 ||
                drawnPoints.length > 0) && (
                <Button
                  variant="ghost"
                  size="sm"
                  onClick={handleClearMap}
                  title="清除地图上残留的轨迹、围栏与打卡点（保留左侧参数）"
                >
                  <Trash2 className="size-3.5 text-[var(--muted)]" />
                  清除轨迹
                </Button>
              )}
            </div>
          </div>

          {mapMode === 'draw' && (
            <div className="mb-3 flex flex-wrap items-center justify-between gap-2 rounded-xl border border-[var(--warn-border)] bg-[var(--warn-soft)] px-3 py-2 text-xs text-[var(--warn-text)]">
              <span>
                在地图上逐点点击绘制路线 · 已绘 <b>{drawnPoints.length}</b> 点 · 约{' '}
                <b className="font-mono-num">{(drawnLengthM / 1000).toFixed(2)} km</b>
              </span>
              <div className="flex items-center gap-1.5">
                <Button
                  variant="outline"
                  size="sm"
                  onClick={() => setDrawnPoints((p) => p.slice(0, -1))}
                  disabled={drawnPoints.length === 0}
                >
                  <RotateCcw className="size-3" />
                  撤销
                </Button>
                <Button
                  variant="outline"
                  size="sm"
                  onClick={() => setDrawnPoints([])}
                  disabled={drawnPoints.length === 0}
                >
                  <Trash2 className="size-3" />
                  清空
                </Button>
              </div>
            </div>
          )}

          {mapMode === 'blocker' && (
            <div className="mb-3 flex flex-wrap items-center justify-between gap-2 rounded-xl border border-[var(--danger-border)] bg-[var(--danger-soft)] px-3 py-2 text-xs text-[var(--danger-text)]">
              <span>
                点击地图勾勒建筑轮廓（≥3 点闭合），当前多边形 <b>{activeBlocker.length}</b> 点 ·
                已存 <b>{blockers.length}</b> 块
              </span>
              <div className="flex items-center gap-1.5">
                <Button
                  variant="outline"
                  size="sm"
                  onClick={() => setActiveBlocker((p) => p.slice(0, -1))}
                >
                  <Eraser className="size-3" />
                  撤点
                </Button>
                <Button variant="primary" size="sm" onClick={() => void handleSaveBlockers()}>
                  <Save className="size-3" />
                  保存禁区
                </Button>
              </div>
            </div>
          )}

          <LeafletMap
            heightClass="h-[500px] flex-1 min-h-[400px]"
            fence={fence}
            checkpoints={checkpoints}
            track={planResult?.coords ?? []}
            showTrack={showPreviewTrack}
            startAnchor={startAnchor}
            endAnchor={endAnchor}
            drawnPoints={drawnPoints}
            blockers={blockers}
            activeBlocker={activeBlocker}
            interactionMode={mapMode}
            onMapClick={handleMapClick}
          />

          <div className="mt-2.5 flex flex-wrap items-center justify-between gap-2 text-[11px] text-[var(--muted)]">
            <span className="inline-flex items-center gap-1">
              <MapPin className="size-3" />
              {fence ? `当前围栏：${fence.name}` : '未加载围栏（点右上角「查围栏/点位」获取）'}
            </span>
            <span>绿色=围栏/起点 · 橙色=必经打卡点 · 蓝色=合成轨迹</span>
          </div>
        </Card>
      </div>

      {/* Preflight / Plan Result */}
      {planResult && (
        <Card className="p-5">
          {planResult.ok === false ? (
            <div className="space-y-3">
              <div className="flex items-start gap-2 rounded-xl border border-[var(--danger-border)] bg-[var(--danger-soft)] px-3 py-2.5 text-xs text-[var(--danger-text)]">
                <XCircle className="mt-0.5 size-4 shrink-0" />
                <div>
                  <div className="font-semibold">轨迹规划未完成</div>
                  <div className="mt-0.5">{planResult.error || '服务端流程返回失败'}</div>
                </div>
              </div>
              {planResult.logs && planResult.logs.length > 0 && (
                <pre className="font-mono-num max-h-56 overflow-y-auto rounded-xl bg-[var(--subtle)] p-3 text-[11px] whitespace-pre-wrap text-[var(--ink)]">
                  {planResult.logs.join('\n')}
                </pre>
              )}
            </div>
          ) : (
            <>
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div className="flex flex-wrap items-center gap-2">
                  <ShieldCheck className="size-4 text-[var(--brand)]" />
                  <h2 className="text-sm font-semibold text-[var(--ink)]">提交前自检报告</h2>
                  <Badge tone={planResult.blocked ? 'danger' : 'success'}>
                    {planResult.blocked ? '存在致命阻断' : '自检通过'}
                  </Badge>
                  {(() => {
                    const tm = planResult.trackMode;
                    const logs = planResult.logs ?? [];
                    const joined = logs.join('\n');
                    if (tm === 'draw') return <Badge tone="info">路线：手绘轨迹</Badge>;
                    if (tm === 'stadium_spatial')
                      return <Badge tone="success">路线：操场空间环序</Badge>;
                    if (tm === 'stadium') return <Badge tone="success">路线：操场绕圈</Badge>;
                    if (/\[tiles\] 沿瓦片道路/.test(joined)) {
                      const relaxed = joined.includes('宽松掩膜');
                      return (
                        <Badge tone="success">
                          {relaxed ? '路网：高德瓦片（宽松掩膜）' : '路网：高德瓦片道路'}
                        </Badge>
                      );
                    }
                    if (/\[roads\] 路网 .*按真实道路规划/.test(joined)) {
                      return <Badge tone="success">路网：OSM 真实道路</Badge>;
                    }
                    if (planResult.online === false) {
                      return <Badge tone="neutral">离线预览</Badge>;
                    }
                    return <Badge tone="warn">未按路网（几何规划）</Badge>;
                  })()}
                  {planResult.stadiumFallback && <Badge tone="warn">操场判定失败已退回</Badge>}
                  {planResult.issueSummary && (
                    <Badge tone="neutral">{planResult.issueSummary}</Badge>
                  )}
                </div>
                {planResult.policy && (
                  <span className="font-mono-num text-xs text-[var(--muted)]">
                    规则最小里程 {planResult.policy.minDistance}m · 有效时长{' '}
                    {planResult.policy.validTime}s
                  </span>
                )}
              </div>

              {(() => {
                const tm = planResult.trackMode;
                if (
                  planResult.online === false ||
                  tm === 'draw' ||
                  tm === 'stadium' ||
                  tm === 'stadium_spatial'
                ) {
                  return null;
                }
                const logs = planResult.logs ?? [];
                const joined = logs.join('\n');
                if (
                  /\[tiles\] 沿瓦片道路/.test(joined) ||
                  /\[roads\] 路网 .*按真实道路规划/.test(joined)
                ) {
                  return null;
                }
                const reasons = logs.filter(
                  (l) =>
                    /^\[(roads|tiles|track)\]/.test(l) &&
                    /(失败|没拿到|只有|改走|跳变|不连通|退回|不按|纯几何)/.test(l),
                );
                const why =
                  reasons.length > 0 ? reasons[reasons.length - 1] : '当前区域暂无可用路网数据';
                return (
                  <div className="mt-3 flex items-start gap-2 rounded-xl border border-[var(--warn-border)] bg-[var(--warn-soft)]/70 px-3 py-2 text-xs text-[var(--warn-text)]">
                    <AlertTriangle className="mt-0.5 size-3.5 shrink-0" />
                    <div>
                      <span className="font-semibold">本次未沿真实道路生成：</span>
                      <span className="font-mono-num">{why}</span>
                      <span className="ml-1 opacity-85">
                        （几何规划仅保证围栏与已知禁区约束，如地图上穿楼可手绘轨迹或标注禁区）
                      </span>
                    </div>
                  </div>
                );
              })()}

              <div className="mt-4 grid grid-cols-2 gap-3 sm:grid-cols-4 lg:grid-cols-6">
                <div className="rounded-xl bg-[var(--subtle)]/60 p-3">
                  <div className="text-[11px] text-[var(--muted)]">实际里程</div>
                  <div className="font-mono-num mt-1 text-base font-bold text-[var(--ink)]">
                    {planResult.actualLength ?? '—'} m
                  </div>
                </div>
                <div className="rounded-xl bg-[var(--subtle)]/60 p-3">
                  <div className="text-[11px] text-[var(--muted)]">轨迹点数</div>
                  <div className="font-mono-num mt-1 text-base font-bold text-[var(--ink)]">
                    {planResult.pointCount ?? '—'}
                  </div>
                </div>
                <div className="rounded-xl bg-[var(--subtle)]/60 p-3">
                  <div className="text-[11px] text-[var(--muted)]">平均步频</div>
                  <div className="font-mono-num mt-1 text-base font-bold text-[var(--ink)]">
                    {(planResult.avgCadence ?? 0).toFixed(1)}
                  </div>
                </div>
                <div className="rounded-xl bg-[var(--subtle)]/60 p-3">
                  <div className="text-[11px] text-[var(--muted)]">10 秒分桶</div>
                  <div className="font-mono-num mt-1 text-base font-bold text-[var(--ink)]">
                    {planResult.bucketCount ?? '—'}
                  </div>
                </div>
                <div className="rounded-xl bg-[var(--subtle)]/60 p-3">
                  <div className="text-[11px] text-[var(--muted)]">步频自相关 r₁</div>
                  <div className="font-mono-num mt-1 text-base font-bold text-[var(--ink)]">
                    {(planResult.stepAutocorr ?? planResult.autocorr) !== undefined
                      ? (planResult.stepAutocorr ?? planResult.autocorr)!.toFixed(3)
                      : '—'}
                  </div>
                </div>
                <div className="rounded-xl bg-[var(--subtle)]/60 p-3">
                  <div className="text-[11px] text-[var(--muted)]">打卡点命中</div>
                  <div className="font-mono-num mt-1 text-base font-bold text-[var(--ink)]">
                    {planResult.checkpointTotal != null
                      ? `${planResult.checkpointPassed ?? 0} / ${planResult.checkpointTotal}`
                      : '无要求'}
                  </div>
                </div>
              </div>

              {(() => {
                const coords = planResult.coords ?? [];
                const durMin = planResult.duration ?? Number(duration);
                if (coords.length < 3 || !Number.isFinite(durMin) || durMin <= 0) return null;
                const samples = paceSamplesFromCoords(coords, durMin * 60);
                if (samples.length < 3) return null;
                return (
                  <PaceCurveChart
                    samples={samples}
                    paceRange={planResult.policy?.paceRange}
                    title="预演配速曲线"
                    subtitle="提交前按 haversine 点距估算（已跳过起步窗口）"
                    className="mt-4"
                  />
                );
              })()}

              {(() => {
                const items = normalizePlanIssues(planResult);
                if (items.length === 0) return null;
                const hasWarnOrFatal = items.some(
                  (x) => x.severity === 'fatal' || x.severity === 'warn',
                );
                const hasSelfCrossing = items.some((x) => x.text.includes('[TRACK_SELF_CROSSING]'));
                return (
                  <div className="mt-4 space-y-2">
                    {hasWarnOrFatal && (
                      <div className="flex flex-wrap items-center justify-between gap-2 rounded-xl border border-[var(--brand)]/30 bg-[var(--brand)]/5 px-3 py-2 text-xs">
                        <span className="text-[var(--ink)]">
                          {hasSelfCrossing
                            ? '检测到轨迹自交或参数警告，可一键切换「空间环序（平滑闭环）」重测或应用「智能配参」。'
                            : '检测到警告或阻断项，可一键应用「智能配参」自动消除步频、步幅与配速警告。'}
                        </span>
                        <div className="flex flex-wrap items-center gap-1.5">
                          {hasSelfCrossing &&
                            sportType === '1' &&
                            routeMode !== 'stadium_spatial' && (
                              <Button
                                variant="primary"
                                size="sm"
                                onClick={() => {
                                  setRouteMode('stadium_spatial');
                                  setEndLatStr('');
                                  setEndLngStr('');
                                  void handlePlan('stadium_spatial');
                                }}
                                loading={planLoading}
                              >
                                <Compass className="size-3.5" />
                                切换空间环序并重测
                              </Button>
                            )}
                          <Button
                            variant="outline"
                            size="sm"
                            onClick={() => void handleSmartRecommend(false)}
                            loading={recommendLoading}
                          >
                            <Wand2 className="size-3.5 text-[var(--brand)]" />
                            一键修正参数
                          </Button>
                        </div>
                      </div>
                    )}
                    {items.map((item, idx) => {
                      const fatal = item.severity === 'fatal';
                      const info = item.severity === 'info';
                      return (
                        <div
                          key={idx}
                          className={cn(
                            'flex items-start gap-2 rounded-xl border px-3 py-2 text-xs',
                            fatal
                              ? 'border-[var(--danger-border)] bg-[var(--danger-soft)] text-[var(--danger-text)]'
                              : info
                                ? 'border-[var(--border)] bg-[var(--subtle)]/70 text-[var(--muted)]'
                                : 'border-[var(--warn-border)] bg-[var(--warn-soft)] text-[var(--warn-text)]',
                          )}
                        >
                          {fatal ? (
                            <XCircle className="mt-0.5 size-3.5 shrink-0" />
                          ) : info ? (
                            <Info className="mt-0.5 size-3.5 shrink-0 text-[var(--muted)]" />
                          ) : (
                            <AlertTriangle className="mt-0.5 size-3.5 shrink-0" />
                          )}
                          <span className="flex-1">{item.text}</span>
                          {info && (
                            <span className="shrink-0 rounded-md border border-[var(--border)] bg-[var(--surface)] px-1.5 py-0.5 text-[10px] text-[var(--muted)]">
                              参考提示 · 不影响提交
                            </span>
                          )}
                        </div>
                      );
                    })}
                  </div>
                );
              })()}

              {planResult.logs && planResult.logs.length > 0 && (
                <details className="mt-4">
                  <summary className="cursor-pointer text-xs font-medium text-[var(--muted)] hover:text-[var(--ink)]">
                    查看生成日志（{planResult.logs.length} 条）
                  </summary>
                  <pre className="font-mono-num mt-2 max-h-56 overflow-y-auto rounded-xl bg-[var(--subtle)] p-3 text-[11px] whitespace-pre-wrap text-[var(--ink)]">
                    {planResult.logs.join('\n')}
                  </pre>
                </details>
              )}
            </>
          )}
        </Card>
      )}

      {/* Submit Result */}
      {runResult && (
        <Card className="border-[var(--brand-border)] p-5">
          <div className="flex items-center justify-between gap-2">
            <div className="flex items-center gap-2 text-sm font-semibold text-[var(--brand-text)]">
              <CheckCircle2 className="size-4" />
              {runResult.submitted ? '成绩提交成功' : '提交流程结束'}
            </div>
            <button
              type="button"
              onClick={() => setRunResult(null)}
              className="cursor-pointer text-xs text-[var(--muted)] hover:text-[var(--ink)]"
            >
              关闭
            </button>
          </div>
          <div className="font-mono-num mt-3 grid grid-cols-2 gap-3 text-xs sm:grid-cols-5">
            <div>
              <span className="text-[var(--muted)]">记录 ID</span>
              <div className="font-semibold text-[var(--ink)]">{runResult.recordId ?? '—'}</div>
            </div>
            <div>
              <span className="text-[var(--muted)]">里程</span>
              <div className="font-semibold text-[var(--ink)]">{runResult.distance} m</div>
            </div>
            <div>
              <span className="text-[var(--muted)]">步数</span>
              <div className="font-semibold text-[var(--ink)]">{runResult.steps}</div>
            </div>
            <div>
              <span className="text-[var(--muted)]">平均步频</span>
              <div className="font-semibold text-[var(--ink)]">
                {(runResult.cadence || 0).toFixed(1)} 步/分
              </div>
            </div>
            <div>
              <span className="text-[var(--muted)]">OBS 明细</span>
              <div className="font-semibold text-[var(--ink)]">{runResult.obsKeys ?? 0} 个 key</div>
            </div>
          </div>
          {runResult.logs && runResult.logs.length > 0 && (
            <pre className="font-mono-num mt-3 max-h-60 overflow-y-auto rounded-xl bg-[var(--subtle)] p-3 text-[11px] whitespace-pre-wrap text-[var(--ink)]">
              {runResult.logs.join('\n')}
            </pre>
          )}
        </Card>
      )}

      {/* Save Preset Modal */}
      <Modal
        open={presetModalOpen}
        onClose={() => setPresetModalOpen(false)}
        title="保存为常用路线预设"
        description="保存当前跑法、距离、配速区间、海拔、起终点与手绘轨迹，下次一键加载。"
      >
        <div className="space-y-4">
          <div>
            <label className="mb-1 block text-xs font-medium text-[var(--muted)]">预设名称</label>
            <input
              value={presetName}
              onChange={(e) => setPresetName(e.target.value)}
              placeholder="如：东区操场 2km / 南门环线"
              autoFocus
              className="h-9 w-full rounded-xl border border-[var(--border)] bg-[var(--subtle)]/50 px-3 text-sm text-[var(--ink)] focus:border-[var(--brand)] focus:outline-none"
            />
          </div>
          <div className="flex justify-end gap-2">
            <Button variant="outline" size="sm" onClick={() => setPresetModalOpen(false)}>
              取消
            </Button>
            <Button
              variant="primary"
              size="sm"
              loading={presetSaving}
              onClick={() => void handleSavePreset()}
            >
              保存预设
            </Button>
          </div>
        </div>
      </Modal>

      {/* Confirm Submit Modal */}
      <Modal
        open={confirmState !== null}
        onClose={() => setConfirmState(null)}
        title="确认正式提交跑步成绩"
        description="提交会直接写入官方账号并进入 10 分钟静默窗口，请核对最终参数。"
      >
        {confirmState && (
          <div className="space-y-4 text-xs">
            <div className="space-y-2 rounded-xl border border-[var(--border)] bg-[var(--subtle)]/50 p-3.5">
              <div className="flex justify-between">
                <span className="text-[var(--muted)]">跑法</span>
                <span className="font-medium text-[var(--ink)]">
                  {sportType === '1' ? '记分跑（校园跑）' : '户外跑（自由跑）'}
                </span>
              </div>
              <div className="flex justify-between">
                <span className="text-[var(--muted)]">最终里程 / 时长</span>
                <span className="font-mono-num font-medium text-[var(--ink)]">
                  {confirmState.dist} km / {confirmState.dur} 分钟
                  {naturalJitter && '（已自然浮动）'}
                </span>
              </div>
              <div className="flex justify-between">
                <span className="text-[var(--muted)]">时间窗口</span>
                <span className="font-mono-num font-medium text-[var(--ink)]">
                  {confirmState.startPreview
                    ? `${confirmState.startPreview.startText} ~ ${confirmState.startPreview.stopText}`
                    : '现在开始'}
                </span>
              </div>
            </div>
            <div className="flex justify-end gap-2">
              <Button variant="outline" size="sm" onClick={() => setConfirmState(null)}>
                取消
              </Button>
              <Button
                variant="danger"
                size="sm"
                loading={submitLoading}
                onClick={() => void handleSubmitRun()}
              >
                确认提交
              </Button>
            </div>
          </div>
        )}
      </Modal>
    </div>
  );
}
