import { useQuery } from '@tanstack/react-query';
import {
  Activity,
  AlertTriangle,
  CheckCircle2,
  ChevronLeft,
  ChevronRight,
  Copy,
  Dumbbell,
  FileText,
  Pause,
  Play,
  RefreshCw,
  ShieldAlert,
  ShieldCheck,
  Stethoscope,
} from 'lucide-react';
import { useEffect, useMemo, useRef, useState } from 'react';
import { useSearchParams } from 'react-router-dom';
import { api } from '@/api/client';
import type { AuditResponse } from '@/api/types';
import { LeafletMap } from '@/components/LeafletMap';
import { PaceCurveChart } from '@/components/PaceCurveChart';
import { Badge, Button, Card, cn, EmptyState, Spinner, useToast } from '@/components/ui';
import {
  extractTrackPoints,
  fetchObsTrack,
  formatDateTime,
  formatDuration,
  formatPace,
  paceSamplesFromTrack,
  type TrackPoint,
} from '@/lib/geo';

type AuditTab = 'records' | 'cheat' | 'audit' | 'ledger' | 'ai';

function pickRecordRows(d: Record<string, unknown> | undefined): Record<string, unknown>[] {
  if (!d) return [];
  if (Array.isArray(d)) return d as Record<string, unknown>[];
  for (const k of ['records', 'list', 'rows', 'data', 'items']) {
    if (Array.isArray(d[k])) return d[k] as Record<string, unknown>[];
  }
  return [];
}

function rawToKm(v: number, timeSec: number): number {
  if (!Number.isFinite(v) || v <= 0) return 0;
  // 校园跑单次不可能 ≥ 50km；若按公里折算速度 > 12 m/s 也必然原本就是米（如 191m/102s）
  if (v >= 50) return v / 1000;
  if (timeSec > 0 && (v * 1000) / timeSec > 12) return v / 1000;
  return v;
}

function distKm(r: Record<string, unknown>): number {
  if (typeof r.distanceKm === 'number' && r.distanceKm > 0) return r.distanceKm;
  if (typeof r.totalDistance === 'number' && r.totalDistance > 0) return r.totalDistance / 1000;
  const secs = Number(r.totalTime ?? r.total_time ?? r.runTime ?? 0);
  for (const k of ['totalDis', 'total_distance', 'distance']) {
    const v = Number(r[k]);
    if (Number.isFinite(v) && v > 0) return rawToKm(v, Number.isFinite(secs) ? secs : 0);
  }
  return 0;
}

function nonScoringLabel(r: Record<string, unknown>): string | null {
  const st = Number(r.sportType ?? r.sport_type ?? 0);
  if (st === 6) return '户外跑·不计学分';
  if (st === 4) return '自由跑·不计学分';
  if (st > 0 && st !== 1) return `类型#${st}·不计学分`;
  return null;
}

export function AuditPage() {
  const [searchParams, setSearchParams] = useSearchParams();
  const toast = useToast();
  const tab = (searchParams.get('tab') as AuditTab) || 'records';

  const setTab = (next: AuditTab) => {
    setSearchParams({ tab: next }, { replace: true });
  };

  /* ---------- 1. 跑步记录 + 轨迹回放 ---------- */
  const [sportType, setSportType] = useState<1 | 4>(1);
  const [page, setPage] = useState(1);
  const [selectedRrid, setSelectedRrid] = useState<number | null>(null);
  const [detailData, setDetailData] = useState<Record<string, unknown> | null>(null);
  const [trackPts, setTrackPts] = useState<TrackPoint[]>([]);
  const [trackStatus, setTrackStatus] = useState('');
  const [detailLoading, setDetailLoading] = useState(false);
  const reqSeqRef = useRef(0);

  // 回放播放器
  const [playing, setPlaying] = useState(false);
  const [playIdx, setPlayIdx] = useState(0);
  const [playSpeed, setPlaySpeed] = useState<1 | 4 | 16>(4);

  const { data: accountsData } = useQuery({
    queryKey: ['accounts'],
    queryFn: api.accounts,
    staleTime: 15_000,
  });
  const currentAccountId = accountsData?.current ?? '';

  const {
    data: recordsRaw,
    isPending: recordsPending,
    refetch: refetchRecords,
  } = useQuery({
    queryKey: ['records', currentAccountId, page, sportType],
    queryFn: () => api.records(page, 15, sportType),
    enabled: tab === 'records',
  });

  const {
    data: semesterData,
    isFetching: semFetching,
    refetch: refetchSemester,
  } = useQuery({
    queryKey: ['semester', currentAccountId],
    queryFn: api.semester,
    enabled: tab === 'records',
    staleTime: 120_000,
  });

  const rows = useMemo(() => pickRecordRows(recordsRaw), [recordsRaw]);

  const pageStats = useMemo(() => {
    let validCount = 0;
    let totalKm = 0;
    for (const r of rows) {
      if (r.complete ?? r.completed ?? r.isValid ?? r.is_valid ?? false) {
        validCount += 1;
      }
      totalKm += distKm(r);
    }
    const rawTotal = Number(
      recordsRaw?.total ?? recordsRaw?.totalCount ?? recordsRaw?.totalElements ?? 0,
    );
    return {
      count: rows.length,
      validCount,
      invalidCount: rows.length - validCount,
      totalKm,
      serverTotal: Number.isFinite(rawTotal) && rawTotal > 0 ? rawTotal : null,
    };
  }, [rows, recordsRaw]);

  // 切换账号时立刻清空上个账号的选中记录与地图回放轨迹，避免旧账号轨迹残留
  const prevAccountRef = useRef<string>(currentAccountId);
  useEffect(() => {
    if (!currentAccountId || prevAccountRef.current === currentAccountId) return;
    prevAccountRef.current = currentAccountId;
    reqSeqRef.current += 1;
    autoSelectedRef.current = '';
    setPage(1);
    setSelectedRrid(null);
    setDetailData(null);
    setTrackPts([]);
    setTrackStatus('');
    setPlaying(false);
    setPlayIdx(0);
  }, [currentAccountId]);

  const autoSelectedRef = useRef<string>('');
  useEffect(() => {
    if (tab !== 'records' || rows.length === 0) return;
    const first = rows[0];
    const rrid = Number(first?.rrid ?? first?.recordId ?? first?.id ?? 0);
    const key = `${currentAccountId}-${sportType}-${page}-${rrid}`;
    if (autoSelectedRef.current === key) return;
    if (rrid > 0) {
      autoSelectedRef.current = key;
      void loadRecordDetail(rrid);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [tab, currentAccountId, sportType, page, rows]);

  const loadRecordDetail = async (rrid: number) => {
    const seq = ++reqSeqRef.current;
    setSelectedRrid(rrid);
    setPlaying(false);
    setPlayIdx(0);
    setDetailLoading(true);
    setTrackStatus('正在加载记录详情…');
    try {
      const detail = await api.recordDetail(rrid);
      if (seq !== reqSeqRef.current) return;
      setDetailData(detail);
      let pts = extractTrackPoints(detail);
      if (pts.length < 2) {
        setTrackStatus('服务端详情无坐标，尝试从 OBS 对象存储拉取…');
        const obsPts = await fetchObsTrack(rrid, detail);
        if (seq !== reqSeqRef.current) return;
        if (obsPts.length >= 2) pts = obsPts;
      }
      setTrackPts(pts);
      setTrackStatus(pts.length >= 2 ? `已加载 ${pts.length} 个轨迹点` : '无可用轨迹点');
    } catch (err) {
      if (seq !== reqSeqRef.current) return;
      setTrackStatus(err instanceof Error ? err.message : '加载失败');
      setTrackPts([]);
    } finally {
      if (seq === reqSeqRef.current) setDetailLoading(false);
    }
  };

  useEffect(() => {
    if (!playing || trackPts.length < 2) return;
    const stepMs = Math.max(40, Math.round(400 / playSpeed));
    const timer = window.setInterval(() => {
      setPlayIdx((prev) => {
        if (prev + 1 >= trackPts.length) {
          setPlaying(false);
          return prev;
        }
        return prev + 1;
      });
    }, stepMs);
    return () => window.clearInterval(timer);
  }, [playing, playSpeed, trackPts.length]);

  /* ---------- 2. 违规自查 ---------- */
  const {
    data: cheatData,
    isFetching: cheatFetching,
    refetch: refetchCheat,
  } = useQuery({
    queryKey: ['cheat'],
    queryFn: () => api.cheat(1),
    enabled: tab === 'cheat',
  });

  /* ---------- 3. 在线体检 ---------- */
  const [auditLimit, setAuditLimit] = useState(15);
  const [auditLoading, setAuditLoading] = useState(false);
  const [auditReport, setAuditReport] = useState<AuditResponse | null>(null);

  const runOnlineAudit = async () => {
    setAuditLoading(true);
    try {
      const res = await api.audit(auditLimit, 1);
      setAuditReport(res);
      toast.push(`已完成最近 ${res.metrics.count} 条记录体检`, 'success');
    } catch (err) {
      toast.push(err instanceof Error ? err.message : '体检失败', 'error');
    } finally {
      setAuditLoading(false);
    }
  };

  /* ---------- 4. 提交台账 ---------- */
  const {
    data: ledgerData,
    isPending: ledgerPending,
    refetch: refetchLedger,
  } = useQuery({
    queryKey: ['submissions'],
    queryFn: api.submissions,
    enabled: tab === 'ledger',
  });

  /* ---------- 5. AI 运动 ---------- */
  const [selectedAiId, setSelectedAiId] = useState<number | null>(null);
  const [aiMode, setAiMode] = useState<'count' | 'minutes'>('count');
  const [aiValue, setAiValue] = useState('100');
  const [aiSubmitting, setAiSubmitting] = useState(false);

  const { data: aiListData, isPending: aiListPending } = useQuery({
    queryKey: ['ai-list'],
    queryFn: api.aiList,
    enabled: tab === 'ai',
  });

  const { data: aiRecs, refetch: refetchAiRecs } = useQuery({
    queryKey: ['ai-records', selectedAiId],
    queryFn: () => api.aiRecords(selectedAiId!, 20),
    enabled: tab === 'ai' && selectedAiId !== null,
  });

  const handleAiSubmit = async () => {
    if (!selectedAiId) {
      toast.push('请先选择一个 AI 运动项目', 'warn');
      return;
    }
    const v = Number(aiValue);
    if (!Number.isInteger(v) || v <= 0) {
      toast.push('请输入正整数', 'warn');
      return;
    }
    setAiSubmitting(true);
    try {
      await api.aiSubmit({ sportId: selectedAiId, mode: aiMode, value: v });
      toast.push('AI 运动成绩已提交', 'success');
      void refetchAiRecs();
    } catch (err) {
      toast.push(err instanceof Error ? err.message : '提交失败', 'error');
    } finally {
      setAiSubmitting(false);
    }
  };

  const copyText = async (text: string) => {
    try {
      await navigator.clipboard.writeText(text);
      toast.push(`已复制 ${text}`, 'info');
    } catch {
      toast.push('复制失败，请手动选中复制', 'warn');
    }
  };

  const coordsOnly = useMemo<[number, number][]>(
    () => trackPts.map((p) => [p.lat, p.lng]),
    [trackPts],
  );
  const currentPlayPt = trackPts[playIdx];
  const recordTotalSec = Number(
    detailData?.totalTime ?? detailData?.total_time ?? detailData?.runTime ?? 0,
  );
  const paceSamples = useMemo(
    () =>
      paceSamplesFromTrack(trackPts, Number.isFinite(recordTotalSec) ? recordTotalSec : undefined),
    [trackPts, recordTotalSec],
  );
  const highlightPlaySec = useMemo<number | null>(() => {
    if (!currentPlayPt || trackPts.length < 2) return null;
    if (typeof currentPlayPt.totalTimeSec === 'number') {
      const t0 = typeof trackPts[0].totalTimeSec === 'number' ? trackPts[0].totalTimeSec : 0;
      return Math.max(0, currentPlayPt.totalTimeSec - t0);
    }
    if (typeof currentPlayPt.timeMs === 'number' && typeof trackPts[0].timeMs === 'number') {
      return Math.max(0, (currentPlayPt.timeMs - trackPts[0].timeMs) / 1000);
    }
    if (recordTotalSec > 0) {
      return (playIdx / Math.max(1, trackPts.length - 1)) * recordTotalSec;
    }
    return null;
  }, [currentPlayPt, trackPts, playIdx, recordTotalSec]);

  return (
    <div className="space-y-5">
      <div className="flex flex-col gap-3 sm:flex-row sm:items-center sm:justify-between">
        <div>
          <h1 className="text-xl font-bold tracking-tight text-[var(--ink)]">记录与审计</h1>
          <p className="text-xs text-[var(--muted)]">
            历史轨迹回放、服务端违规自查、跨记录风控体检、本地提交台账与 AI 运动
          </p>
        </div>

        {/* Sub-tab Pill Switcher */}
        <div className="flex flex-wrap items-center gap-1 rounded-xl bg-[var(--subtle)] p-1">
          {(
            [
              ['records', '跑步记录', Activity],
              ['cheat', '违规自查', ShieldAlert],
              ['audit', '账号体检', Stethoscope],
              ['ledger', '提交台账', FileText],
              ['ai', 'AI 运动', Dumbbell],
            ] as const
          ).map(([key, label, Icon]) => (
            <button
              key={key}
              type="button"
              onClick={() => setTab(key)}
              className={cn(
                'inline-flex cursor-pointer items-center gap-1.5 rounded-lg px-3 py-1.5 text-xs font-medium transition-colors',
                tab === key
                  ? 'bg-[var(--surface)] text-[var(--ink)] shadow-2xs'
                  : 'text-[var(--muted)] hover:text-[var(--ink)]',
              )}
            >
              <Icon className="size-3.5" />
              {label}
            </button>
          ))}
        </div>
      </div>

      {/* TAB 1: 跑步记录 */}
      {tab === 'records' && (
        <div className="space-y-4">
          {/* 记分跑 · 学期进度与统计次数（还原原项目 #semPanel 全量字段） */}
          <Card className="p-5">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <div className="flex flex-wrap items-center gap-2">
                <h2 className="text-sm font-semibold text-[var(--ink)]">
                  记分跑 · 学期进度与次数统计
                </h2>
                {semesterData?.summary?.sname && (
                  <Badge tone="info">{semesterData.summary.sname}</Badge>
                )}
                {semesterData?.goal && (
                  <Badge
                    tone={
                      semesterData.goal.daysLeft < 0
                        ? 'neutral'
                        : semesterData.goal.daysLeft < 7
                          ? 'danger'
                          : 'success'
                    }
                  >
                    {semesterData.goal.daysLeft >= 0
                      ? `学期剩余 ${semesterData.goal.daysLeft} 天`
                      : '本学期已结束'}
                  </Badge>
                )}
              </div>
              <Button
                variant="outline"
                size="sm"
                loading={semFetching}
                onClick={() => void refetchSemester()}
              >
                <RefreshCw className="size-3.5" />
                刷新学期统计
              </Button>
            </div>

            {semesterData?.summaryError ? (
              <div className="mt-3 rounded-xl border border-[var(--danger-border)] bg-[var(--danger-soft)] px-3 py-2 text-xs text-[var(--danger-text)]">
                {semesterData.summaryError}
              </div>
            ) : semesterData?.summary ? (
              (() => {
                const sm = semesterData.summary;
                const g = semesterData.goal;
                const doneM = sm.semesterValidDis || 0;
                const totalM = sm.semesterDis || 0;
                const targetM = g?.targetDis || 0;
                const targetCnt = g?.targetCount || 0;
                const validCnt = sm.semesterValidCount || 0;
                const totalCnt = sm.semesterCount || 0;
                const ratio = sm.validRatio || 0;
                const countByDisOnly = g?.goalMethod === 2 && !totalCnt;
                const pct =
                  targetM > 0
                    ? Math.min(100, (doneM / targetM) * 100)
                    : targetCnt > 0
                      ? Math.min(100, (validCnt / targetCnt) * 100)
                      : 0;
                const remainKm = Math.max(0, targetM - doneM) / 1000;
                const remainCnt = Math.max(0, targetCnt - validCnt);
                return (
                  <div className="mt-4 space-y-3">
                    <div className="grid grid-cols-2 gap-3 sm:grid-cols-3 lg:grid-cols-6">
                      <div className="rounded-xl bg-[var(--subtle)]/60 p-3">
                        <div className="text-[11px] text-[var(--muted)]">有效次数 / 累计次数</div>
                        {countByDisOnly ? (
                          <div className="mt-1 text-xs font-semibold text-[var(--warn-text)]">
                            按里程考核（不计次数）
                          </div>
                        ) : (
                          <>
                            <div className="font-mono-num mt-1 text-base font-bold text-[var(--ink)]">
                              {validCnt}{' '}
                              <span className="text-xs font-normal text-[var(--muted)]">
                                / {totalCnt} 次
                              </span>
                            </div>
                            {targetCnt > 0 && (
                              <div className="font-mono-num mt-0.5 text-[10px] text-[var(--muted)]">
                                目标 {targetCnt} 次 · 差 {remainCnt} 次
                              </div>
                            )}
                          </>
                        )}
                      </div>

                      <div className="rounded-xl bg-[var(--subtle)]/60 p-3">
                        <div className="text-[11px] text-[var(--muted)]">有效里程</div>
                        <div className="font-mono-num mt-1 text-base font-bold text-[var(--brand-text)]">
                          {(doneM / 1000).toFixed(2)}{' '}
                          <span className="text-xs font-normal">km</span>
                        </div>
                        <div className="font-mono-num mt-0.5 text-[10px] text-[var(--muted)]">
                          累计 {(totalM / 1000).toFixed(2)} km
                        </div>
                      </div>

                      <div className="rounded-xl bg-[var(--subtle)]/60 p-3">
                        <div className="text-[11px] text-[var(--muted)]">有效率</div>
                        <div
                          className={cn(
                            'font-mono-num mt-1 text-base font-bold',
                            ratio < 0.9 ? 'text-[var(--warn-text)]' : 'text-[var(--brand-text)]',
                          )}
                        >
                          {(ratio * 100).toFixed(1)}%
                        </div>
                        <div className="mt-0.5 text-[10px] text-[var(--muted)]">
                          有效 / 累计里程比
                        </div>
                      </div>

                      <div className="rounded-xl bg-[var(--subtle)]/60 p-3">
                        <div className="text-[11px] text-[var(--muted)]">学期目标</div>
                        <div className="font-mono-num mt-1 text-base font-bold text-[var(--ink)]">
                          {targetM > 0 ? `${(targetM / 1000).toFixed(1)} km` : '—'}
                        </div>
                        <div className="font-mono-num mt-0.5 text-[10px] text-[var(--muted)]">
                          {targetCnt > 0
                            ? `目标次数 ${targetCnt} 次`
                            : g
                              ? '无次数目标'
                              : '未取到目标'}
                        </div>
                      </div>

                      <div className="rounded-xl bg-[var(--subtle)]/60 p-3">
                        <div className="text-[11px] text-[var(--muted)]">还差</div>
                        <div
                          className={cn(
                            'font-mono-num mt-1 text-base font-bold',
                            pct >= 100 ? 'text-[var(--brand-text)]' : 'text-[var(--warn-text)]',
                          )}
                        >
                          {targetM > 0
                            ? `${remainKm.toFixed(2)} km`
                            : targetCnt > 0
                              ? `${remainCnt} 次`
                              : '—'}
                        </div>
                        <div className="font-mono-num mt-0.5 text-[10px] text-[var(--muted)]">
                          {pct >= 100 ? '已达标' : `已完成 ${pct.toFixed(1)}%`}
                        </div>
                      </div>

                      <div className="rounded-xl bg-[var(--subtle)]/60 p-3">
                        <div className="text-[11px] text-[var(--muted)]">学期剩余</div>
                        <div
                          className={cn(
                            'font-mono-num mt-1 text-base font-bold',
                            g && g.daysLeft >= 0 && g.daysLeft < 7
                              ? 'text-[var(--danger-text)]'
                              : 'text-[var(--ink)]',
                          )}
                        >
                          {g ? (g.daysLeft >= 0 ? `${g.daysLeft} 天` : '已结束') : '—'}
                        </div>
                        <div className="mt-0.5 text-[10px] text-[var(--muted)]">
                          {g?.inTerm ? '进行中' : g ? '非学期时段' : '待加载'}
                        </div>
                      </div>
                    </div>

                    {(targetM > 0 || targetCnt > 0) && (
                      <div className="space-y-1">
                        <div className="h-2 w-full overflow-hidden rounded-full bg-[var(--subtle)]">
                          <div
                            className="h-full rounded-full bg-[var(--brand)] transition-all"
                            style={{ width: `${pct}%` }}
                          />
                        </div>
                        <div className="flex items-center justify-between text-[11px] text-[var(--muted)]">
                          <span>{sm.text || `${sm.sname || '本学期'} 进度`}</span>
                          <span className="font-mono-num font-medium text-[var(--ink)]">
                            完成 {pct.toFixed(1)}%
                          </span>
                        </div>
                      </div>
                    )}

                    {semesterData.goalError && (
                      <div className="rounded-xl border border-[var(--warn-border)] bg-[var(--warn-soft)] px-3 py-2 text-xs text-[var(--warn-text)]">
                        目标查询提示：{semesterData.goalError}
                      </div>
                    )}
                  </div>
                );
              })()
            ) : (
              <div className="mt-3 text-xs text-[var(--muted)]">
                {semFetching
                  ? '正在查询学期进度与统计次数…'
                  : '暂无学期统计数据，点击右上角「刷新学期统计」获取'}
              </div>
            )}
          </Card>

          <div className="grid grid-cols-1 gap-4 lg:grid-cols-12">
            <Card className="flex flex-col p-4 lg:col-span-5">
              <div className="mb-2 flex items-center justify-between gap-2">
                <div className="flex items-center gap-1 rounded-lg bg-[var(--subtle)] p-0.5 text-xs">
                  <button
                    type="button"
                    onClick={() => {
                      setSportType(1);
                      setPage(1);
                    }}
                    className={cn(
                      'cursor-pointer rounded-md px-2.5 py-1 font-medium',
                      sportType === 1
                        ? 'bg-[var(--surface)] text-[var(--ink)]'
                        : 'text-[var(--muted)]',
                    )}
                  >
                    记分跑
                  </button>
                  <button
                    type="button"
                    onClick={() => {
                      setSportType(4);
                      setPage(1);
                    }}
                    className={cn(
                      'cursor-pointer rounded-md px-2.5 py-1 font-medium',
                      sportType === 4
                        ? 'bg-[var(--surface)] text-[var(--ink)]'
                        : 'text-[var(--muted)]',
                    )}
                  >
                    户外跑
                  </button>
                </div>
                <Button variant="ghost" size="icon" onClick={() => void refetchRecords()}>
                  <RefreshCw className="size-3.5" />
                </Button>
              </div>

              {!recordsPending && rows.length > 0 && (
                <div className="font-mono-num mb-3 flex flex-wrap items-center gap-x-2 gap-y-1 rounded-lg bg-[var(--subtle)]/60 px-2.5 py-1.5 text-[11px] text-[var(--muted)]">
                  <span>
                    本页 <b className="text-[var(--ink)]">{pageStats.count}</b> 条
                    {pageStats.serverTotal ? `（共 ${pageStats.serverTotal} 条）` : ''}
                  </span>
                  <span>·</span>
                  <span className="text-[var(--brand-text)]">有效 {pageStats.validCount}</span>
                  {pageStats.invalidCount > 0 && (
                    <>
                      <span>·</span>
                      <span className="text-[var(--danger-text)]">
                        未达标 {pageStats.invalidCount}
                      </span>
                    </>
                  )}
                  <span>·</span>
                  <span>本页合计 {pageStats.totalKm.toFixed(2)} km</span>
                </div>
              )}

              {recordsPending ? (
                <Spinner label="加载记录中…" />
              ) : rows.length === 0 ? (
                <EmptyState title="暂无跑步记录" description="该分类下还没有已提交的运动记录。" />
              ) : (
                <div className="thin-scrollbar max-h-[520px] flex-1 space-y-2 overflow-y-auto pr-1">
                  {rows.map((r, idx) => {
                    const rrid = Number(r.rrid ?? r.recordId ?? r.id ?? 0);
                    const km = distKm(r);
                    const secs = Number(r.totalTime ?? r.total_time ?? r.runTime ?? 0);
                    const valid = Boolean(r.complete ?? r.completed ?? r.isValid ?? false);
                    const selected = selectedRrid === rrid && rrid > 0;
                    return (
                      <div
                        key={`${rrid}-${idx}`}
                        role="button"
                        tabIndex={0}
                        onClick={() => rrid > 0 && void loadRecordDetail(rrid)}
                        onKeyDown={(e) => {
                          if ((e.key === 'Enter' || e.key === ' ') && rrid > 0) {
                            e.preventDefault();
                            void loadRecordDetail(rrid);
                          }
                        }}
                        className={cn(
                          'cursor-pointer rounded-xl border p-3 transition-colors',
                          selected
                            ? 'border-[var(--brand)] bg-[var(--brand-soft)]/40'
                            : 'border-[var(--border)] bg-[var(--subtle)]/30 hover:bg-[var(--subtle)]/70',
                        )}
                      >
                        <div className="flex items-center justify-between gap-2">
                          <span className="font-mono-num text-base font-bold text-[var(--ink)]">
                            {km.toFixed(2)} km
                          </span>
                          <div className="flex items-center gap-1">
                            {nonScoringLabel(r) && (
                              <Badge tone="neutral">{nonScoringLabel(r)}</Badge>
                            )}
                            <Badge tone={valid ? 'success' : 'danger'}>
                              {valid ? '有效' : '未达标'}
                            </Badge>
                          </div>
                        </div>
                        <div className="font-mono-num mt-1 flex flex-wrap items-center gap-2 text-[11px] text-[var(--muted)]">
                          <span>{formatDateTime((r.startTime ?? r.start_time) as number)}</span>
                          <span>·</span>
                          <span>{formatDuration(secs)}</span>
                          <span>·</span>
                          <span>{formatPace(km, secs)}</span>
                        </div>
                        {rrid > 0 && (
                          <div className="mt-1.5 flex items-center justify-between">
                            <button
                              type="button"
                              onClick={(e) => {
                                e.stopPropagation();
                                void copyText(String(rrid));
                              }}
                              className="font-mono-num inline-flex cursor-pointer items-center gap-1 text-[10px] text-[var(--muted)] hover:text-[var(--ink)]"
                            >
                              rrid #{rrid}
                              <Copy className="size-2.5" />
                            </button>
                          </div>
                        )}
                      </div>
                    );
                  })}
                </div>
              )}

              <div className="mt-3 flex items-center justify-between border-t border-[var(--border)] pt-3 text-xs">
                <Button
                  variant="outline"
                  size="sm"
                  disabled={page <= 1}
                  onClick={() => setPage((p) => Math.max(1, p - 1))}
                >
                  <ChevronLeft className="size-3.5" />
                  上一页
                </Button>
                <span className="font-mono-num text-[var(--muted)]">第 {page} 页</span>
                <Button
                  variant="outline"
                  size="sm"
                  disabled={rows.length < 15}
                  onClick={() => setPage((p) => p + 1)}
                >
                  下一页
                  <ChevronRight className="size-3.5" />
                </Button>
              </div>
            </Card>

            <Card className="flex flex-col p-4 lg:col-span-7">
              <div className="mb-3 flex flex-wrap items-center justify-between gap-2">
                <div className="text-sm font-semibold text-[var(--ink)]">
                  轨迹与时间轴回放 {selectedRrid ? `· #${selectedRrid}` : ''}
                </div>
                <span className="text-xs text-[var(--muted)]">
                  {detailLoading ? '加载中…' : trackStatus || '在左侧选择一条记录'}
                </span>
              </div>

              <LeafletMap
                heightClass="h-[360px]"
                track={coordsOnly}
                showTrack
                playbackPoint={currentPlayPt ? [currentPlayPt.lat, currentPlayPt.lng] : null}
              />

              {/* Playback Controls */}
              {trackPts.length >= 2 && (
                <div className="mt-3 flex flex-wrap items-center gap-3 rounded-xl border border-[var(--border)] bg-[var(--subtle)]/50 px-3 py-2">
                  <Button
                    variant="primary"
                    size="icon"
                    onClick={() => {
                      if (playIdx >= trackPts.length - 1) setPlayIdx(0);
                      setPlaying((v) => !v);
                    }}
                  >
                    {playing ? <Pause className="size-3.5" /> : <Play className="size-3.5" />}
                  </Button>
                  <input
                    type="range"
                    min={0}
                    max={trackPts.length - 1}
                    value={playIdx}
                    onChange={(e) => {
                      setPlaying(false);
                      setPlayIdx(Number(e.target.value));
                    }}
                    className="flex-1 accent-[var(--brand)]"
                  />
                  <span className="font-mono-num text-[11px] text-[var(--muted)]">
                    {playIdx + 1}/{trackPts.length}
                    {currentPlayPt?.speed ? ` · ${currentPlayPt.speed.toFixed(2)}′/km` : ''}
                  </span>
                  <div className="flex items-center gap-1">
                    {([1, 4, 16] as const).map((spd) => (
                      <button
                        key={spd}
                        type="button"
                        onClick={() => setPlaySpeed(spd)}
                        className={cn(
                          'font-mono-num cursor-pointer rounded px-1.5 py-0.5 text-[10px]',
                          playSpeed === spd
                            ? 'bg-[var(--primary)] text-[var(--primary-fg)]'
                            : 'bg-[var(--surface)] text-[var(--muted)]',
                        )}
                      >
                        {spd}x
                      </button>
                    ))}
                  </div>
                </div>
              )}

              {/* Per-point Pace Curve (synced with playback cursor) */}
              {paceSamples.length >= 3 && (
                <PaceCurveChart
                  samples={paceSamples}
                  title="逐点配速曲线"
                  subtitle="OBS 真实采样配速"
                  highlightTimeSec={highlightPlaySec}
                  className="mt-3"
                />
              )}

              {/* Detail KV（补全原项目 detailHtml 全部字段 + 逐条规则裁定） */}
              {detailData &&
                (() => {
                  const totalKmVal = distKm(detailData);
                  const totalSec = Math.round(
                    Number(
                      detailData.totalTime ?? detailData.total_time ?? detailData.runTime ?? 0,
                    ),
                  );
                  const validSec = Math.round(
                    Number(detailData.validTime ?? detailData.valid_time ?? 0),
                  );
                  const validKmVal =
                    typeof detailData.validDistance === 'number' && detailData.validDistance > 0
                      ? detailData.validDistance / 1000
                      : rawToKm(
                          Number(detailData.validDis ?? detailData.valid_distance ?? 0),
                          validSec || totalSec,
                        );
                  const nonScoreTag = nonScoringLabel(detailData);
                  const freq = Math.round(
                    Number(
                      detailData.avgStepFreq ??
                        detailData.avg_step_freq ??
                        detailData.stepFreq ??
                        0,
                    ),
                  );
                  const cal = Math.round(Number(detailData.calorie ?? 0));
                  const rid =
                    detailData.rrid ?? detailData.recordId ?? detailData.id ?? selectedRrid;
                  const unCompleteReason =
                    detailData.unCompleteReason ?? detailData.uncomplete_reason ?? null;
                  const statusInfo =
                    typeof detailData.statusInfo === 'string' && detailData.statusInfo.trim()
                      ? detailData.statusInfo.trim()
                      : null;
                  const reasonList = Array.isArray(detailData.reasonList)
                    ? (detailData.reasonList as {
                        complete?: boolean;
                        reason?: string;
                        completeStatus?: number;
                      }[])
                    : [];
                  const failedReasons = reasonList
                    .filter((x) => x && x.complete === false && x.reason)
                    .map((x) => x.reason!);
                  return (
                    <div className="mt-4 space-y-3 text-xs">
                      <div className="flex flex-wrap items-center justify-between gap-2">
                        {rid && (
                          <button
                            type="button"
                            onClick={() => void copyText(String(rid))}
                            className="font-mono-num inline-flex cursor-pointer items-center gap-1 rounded-lg bg-[var(--subtle)] px-2.5 py-1 text-[11px] font-medium text-[var(--ink)] hover:bg-[var(--border)]"
                            title="点击复制记录编号 rrid"
                          >
                            记录编号 rrid #{String(rid)}
                            <Copy className="size-3 text-[var(--muted)]" />
                          </button>
                        )}
                        {statusInfo && (
                          <span className="text-[11px] text-[var(--muted)]">{statusInfo}</span>
                        )}
                      </div>

                      {nonScoreTag && (
                        <div className="rounded-xl border border-[var(--border)] bg-[var(--subtle)]/70 px-3 py-2 text-[11px] text-[var(--muted)]">
                          该记录为 <b className="text-[var(--ink)]">{nonScoreTag}</b>
                          ：服务端对户外/自由跑不设最低距离与打卡点门槛，因此只要正常结束都会标为「有效」，但不会计入学期有效次数。
                        </div>
                      )}

                      <div className="grid grid-cols-2 gap-2.5 sm:grid-cols-4">
                        <div className="rounded-xl bg-[var(--subtle)]/50 p-2.5">
                          <div className="text-[11px] text-[var(--muted)]">总距离</div>
                          <div className="font-mono-num mt-0.5 font-semibold text-[var(--ink)]">
                            {totalKmVal.toFixed(2)} km
                          </div>
                        </div>
                        <div className="rounded-xl bg-[var(--subtle)]/50 p-2.5">
                          <div className="text-[11px] text-[var(--muted)]">有效距离</div>
                          <div className="font-mono-num mt-0.5 font-semibold text-[var(--ink)]">
                            {validKmVal.toFixed(2)} km
                          </div>
                        </div>
                        <div className="rounded-xl bg-[var(--subtle)]/50 p-2.5">
                          <div className="text-[11px] text-[var(--muted)]">总时长</div>
                          <div className="font-mono-num mt-0.5 font-semibold text-[var(--ink)]">
                            {formatDuration(totalSec)}
                          </div>
                        </div>
                        <div className="rounded-xl bg-[var(--subtle)]/50 p-2.5">
                          <div className="text-[11px] text-[var(--muted)]">有效时长</div>
                          <div className="font-mono-num mt-0.5 font-semibold text-[var(--ink)]">
                            {formatDuration(validSec)}
                          </div>
                        </div>
                        <div className="rounded-xl bg-[var(--subtle)]/50 p-2.5">
                          <div className="text-[11px] text-[var(--muted)]">配速</div>
                          <div className="font-mono-num mt-0.5 font-semibold text-[var(--ink)]">
                            {formatPace(totalKmVal, totalSec)}
                          </div>
                        </div>
                        <div className="rounded-xl bg-[var(--subtle)]/50 p-2.5">
                          <div className="text-[11px] text-[var(--muted)]">平均步频</div>
                          <div className="font-mono-num mt-0.5 font-semibold text-[var(--ink)]">
                            {freq ? `${freq} 步/分` : '—'}
                          </div>
                        </div>
                        <div className="rounded-xl bg-[var(--subtle)]/50 p-2.5">
                          <div className="text-[11px] text-[var(--muted)]">消耗</div>
                          <div className="font-mono-num mt-0.5 font-semibold text-[var(--ink)]">
                            {cal ? `${cal} 千卡` : '—'}
                          </div>
                        </div>
                        <div className="rounded-xl bg-[var(--subtle)]/50 p-2.5">
                          <div className="text-[11px] text-[var(--muted)]">轨迹点数</div>
                          <div className="font-mono-num mt-0.5 font-semibold text-[var(--ink)]">
                            {trackPts.length > 0 ? `${trackPts.length} 个` : '无'}
                          </div>
                        </div>
                      </div>

                      {reasonList.length > 0 && (
                        <div className="rounded-xl border border-[var(--border)] bg-[var(--subtle)]/40 p-3">
                          <div className="mb-2 text-[11px] font-semibold text-[var(--ink)]">
                            服务端逐条规则裁定
                            {failedReasons.length > 0 && (
                              <span className="ml-2 text-[var(--danger-text)]">
                                （{failedReasons.length} 项未通过）
                              </span>
                            )}
                          </div>
                          <div className="flex flex-wrap gap-1.5">
                            {reasonList
                              .filter((x) => x && x.reason)
                              .map((x, i) => (
                                <Badge key={i} tone={x.complete === false ? 'danger' : 'success'}>
                                  {x.complete === false ? '✗ ' : '✓ '}
                                  {x.reason}
                                </Badge>
                              ))}
                          </div>
                        </div>
                      )}

                      {failedReasons.length === 0 &&
                        unCompleteReason !== null &&
                        String(unCompleteReason) !== '0' &&
                        String(unCompleteReason) !== '' && (
                          <div className="rounded-xl border border-[var(--danger-border)] bg-[var(--danger-soft)] px-3 py-2 text-[var(--danger-text)]">
                            未达标原因：{String(unCompleteReason)}
                          </div>
                        )}

                      {detailData.jsonFromObs === 1 && trackPts.length === 0 && (
                        <div className="rounded-xl border border-[var(--border)] bg-[var(--subtle)]/50 px-3 py-2 text-[11px] text-[var(--muted)]">
                          轨迹来源：App 本地库（服务端不存轨迹点，OBS 中未命中该记录对象）
                        </div>
                      )}
                    </div>
                  );
                })()}
            </Card>
          </div>
        </div>
      )}

      {/* TAB 2: 违规自查 */}
      {tab === 'cheat' && (
        <Card className="p-6">
          <div className="flex flex-wrap items-center justify-between gap-3">
            <div>
              <h2 className="text-base font-semibold text-[var(--ink)]">
                服务端违规名单自查（cheatlist）
              </h2>
              <p className="text-xs text-[var(--muted)]">
                服务端存在事后跑批判定；「未知」绝不等于清白，需核对字段完整返回。
              </p>
            </div>
            <Button
              variant="primary"
              size="sm"
              onClick={() => void refetchCheat()}
              loading={cheatFetching}
            >
              <RefreshCw className="size-3.5" />
              立即自查
            </Button>
          </div>

          {cheatData && (
            <div className="mt-5 space-y-4">
              <div
                className={cn(
                  'flex items-center gap-3 rounded-2xl border p-4',
                  cheatData.status === 'no_record'
                    ? 'border-[var(--brand-border)] bg-[var(--brand-soft)] text-[var(--brand-text)]'
                    : cheatData.status === 'flagged'
                      ? 'border-[var(--danger-border)] bg-[var(--danger-soft)] text-[var(--danger-text)]'
                      : 'border-[var(--warn-border)] bg-[var(--warn-soft)] text-[var(--warn-text)]',
                )}
              >
                {cheatData.status === 'no_record' ? (
                  <ShieldCheck className="size-6 shrink-0" />
                ) : (
                  <AlertTriangle className="size-6 shrink-0" />
                )}
                <div>
                  <div className="text-sm font-bold">当前状态：{cheatData.label}</div>
                  <div className="mt-0.5 text-xs opacity-90">
                    检查时间：{formatDateTime(cheatData.checkedAtMs)} · 违规计数：
                    {cheatData.count ?? '未知'}
                  </div>
                </div>
              </div>

              {cheatData.status === 'flagged' && (
                <div className="grid grid-cols-1 gap-3 text-xs sm:grid-cols-2">
                  <div className="rounded-xl bg-[var(--subtle)] p-3">
                    <div className="text-[var(--muted)]">标记原因</div>
                    <div className="mt-1 font-medium text-[var(--ink)]">
                      {cheatData.reason || '—'}
                    </div>
                  </div>
                  <div className="rounded-xl bg-[var(--subtle)] p-3">
                    <div className="text-[var(--muted)]">发生时间 / 关联 rrid</div>
                    <div className="font-mono-num mt-1 font-medium text-[var(--ink)]">
                      {cheatData.occurredAt || '—'} · #{cheatData.rrid ?? '—'}
                    </div>
                  </div>
                  <div className="rounded-xl bg-[var(--subtle)] p-3 sm:col-span-2">
                    <div className="text-[var(--muted)]">申诉状态</div>
                    <div className="mt-1 font-medium text-[var(--ink)]">
                      {cheatData.appeal || '—'}
                    </div>
                  </div>
                </div>
              )}
            </div>
          )}
        </Card>
      )}

      {/* TAB 3: 在线账号体检 */}
      {tab === 'audit' && (
        <div className="space-y-4">
          <Card className="flex flex-wrap items-center justify-between gap-3 p-5">
            <div>
              <h2 className="text-base font-semibold text-[var(--ink)]">跨记录风控体检（Audit）</h2>
              <p className="text-xs text-[var(--muted)]">
                在线拉取最近 N
                条记录与轨迹，检测连续打卡天数、整点集中度、里程/配速离散度及轨迹重合矩阵。
              </p>
            </div>
            <div className="flex items-center gap-2">
              <select
                value={auditLimit}
                onChange={(e) => setAuditLimit(Number(e.target.value))}
                className="h-8 rounded-xl border border-[var(--border)] bg-[var(--subtle)] px-2.5 text-xs"
              >
                <option value={10}>最近 10 条</option>
                <option value={15}>最近 15 条</option>
                <option value={25}>最近 25 条</option>
              </select>
              <Button
                variant="primary"
                size="sm"
                onClick={() => void runOnlineAudit()}
                loading={auditLoading}
              >
                <Stethoscope className="size-3.5" />
                开始体检
              </Button>
            </div>
          </Card>

          {auditReport && (
            <>
              <div className="grid grid-cols-2 gap-3 sm:grid-cols-3 lg:grid-cols-5">
                <Card className="p-4">
                  <div className="text-xs text-[var(--muted)]">样本数 / 含轨迹</div>
                  <div className="font-mono-num mt-1 text-xl font-bold text-[var(--ink)]">
                    {auditReport.metrics.count} / {auditReport.tracksLoaded}
                  </div>
                </Card>
                <Card className="p-4">
                  <div className="text-xs text-[var(--muted)]">当前 / 最长连续</div>
                  <div className="font-mono-num mt-1 text-xl font-bold text-[var(--ink)]">
                    {auditReport.metrics.streakCur} / {auditReport.metrics.streakBest} 天
                  </div>
                </Card>
                <Card className="p-4">
                  <div className="text-xs text-[var(--muted)]">起跑整点集中度</div>
                  <div className="font-mono-num mt-1 text-xl font-bold text-[var(--ink)]">
                    {(auditReport.metrics.hourShare * 100).toFixed(0)}%
                  </div>
                  <div className="text-[11px] text-[var(--muted)]">
                    峰值 {String(auditReport.metrics.hour).padStart(2, '0')}:00
                  </div>
                </Card>
                <Card className="p-4">
                  <div className="text-xs text-[var(--muted)]">里程离散 CV</div>
                  <div className="font-mono-num mt-1 text-xl font-bold text-[var(--ink)]">
                    {(auditReport.metrics.distCv * 100).toFixed(1)}%
                  </div>
                  <div className="text-[11px] text-[var(--muted)]">
                    均值 {(auditReport.metrics.distMean / 1000).toFixed(2)} km
                  </div>
                </Card>
                <Card className="p-4">
                  <div className="text-xs text-[var(--muted)]">配速离散 CV</div>
                  <div className="font-mono-num mt-1 text-xl font-bold text-[var(--ink)]">
                    {(auditReport.metrics.paceCv * 100).toFixed(1)}%
                  </div>
                  <div className="text-[11px] text-[var(--muted)]">
                    均速 {auditReport.metrics.paceText}
                  </div>
                </Card>
              </div>

              <div className="grid grid-cols-1 gap-4 lg:grid-cols-2">
                <Card className="p-5">
                  <h3 className="text-sm font-semibold text-[var(--ink)]">审计发现与行动建议</h3>
                  <div className="mt-3 space-y-2">
                    {auditReport.findings.length === 0 ? (
                      <div className="flex items-center gap-2 rounded-xl border border-[var(--brand-border)] bg-[var(--brand-soft)] px-3 py-2.5 text-xs text-[var(--brand-text)]">
                        <CheckCircle2 className="size-4" />
                        未命中明显异常指纹，记录分布较为自然。
                      </div>
                    ) : (
                      auditReport.findings.map((f, i) => (
                        <div
                          key={i}
                          className={cn(
                            'rounded-xl border px-3 py-2 text-xs',
                            f.level === 'warn'
                              ? 'border-[var(--warn-border)] bg-[var(--warn-soft)] text-[var(--warn-text)]'
                              : 'border-[var(--border)] bg-[var(--subtle)] text-[var(--ink)]',
                          )}
                        >
                          <span className="font-mono-num mr-1.5 font-semibold">[{f.code}]</span>
                          {f.text}
                        </div>
                      ))
                    )}
                  </div>
                  {auditReport.suggestions.length > 0 && (
                    <div className="mt-4 border-t border-[var(--border)] pt-3">
                      <div className="mb-2 text-xs font-semibold text-[var(--ink)]">下一步建议</div>
                      <ul className="list-disc space-y-1 pl-4 text-xs text-[var(--muted)]">
                        {auditReport.suggestions.map((s, i) => (
                          <li key={i}>{s}</li>
                        ))}
                      </ul>
                    </div>
                  )}
                </Card>

                <Card className="p-5">
                  <h3 className="text-sm font-semibold text-[var(--ink)]">两两轨迹重合度 Top 20</h3>
                  {auditReport.pairs.length === 0 ? (
                    <p className="mt-4 text-xs text-[var(--muted)]">
                      服务端详情未包含足够轨迹点（或仅 1 条记录），暂无法计算重合矩阵。
                    </p>
                  ) : (
                    <div className="mt-3 overflow-x-auto">
                      <table className="w-full text-left text-xs">
                        <thead className="border-b border-[var(--border)] text-[var(--muted)]">
                          <tr>
                            <th className="py-2">记录对</th>
                            <th className="py-2">重合度</th>
                            <th className="py-2">方向判定</th>
                          </tr>
                        </thead>
                        <tbody className="divide-y divide-[var(--border)]">
                          {auditReport.pairs.map((p, i) => (
                            <tr key={i}>
                              <td className="font-mono-num py-2">
                                #{p.aIndex} vs #{p.bIndex}
                              </td>
                              <td className="font-mono-num py-2 font-semibold">
                                {(p.overlap * 100).toFixed(1)}%
                              </td>
                              <td className="py-2">
                                {p.reversed ? (
                                  <Badge tone="info">反向（自然）</Badge>
                                ) : p.overlap >= 0.9 ? (
                                  <Badge tone="danger">同向高重合</Badge>
                                ) : (
                                  <Badge tone="success">正常</Badge>
                                )}
                              </td>
                            </tr>
                          ))}
                        </tbody>
                      </table>
                    </div>
                  )}
                </Card>
              </div>
            </>
          )}
        </div>
      )}

      {/* TAB 4: 本地提交台账 */}
      {tab === 'ledger' && (
        <Card className="p-5">
          <div className="mb-4 flex items-center justify-between">
            <div>
              <h2 className="text-base font-semibold text-[var(--ink)]">
                本地提交防重台账（JSONL）
              </h2>
              <p className="text-xs text-[var(--muted)]">
                每次发包前预写 pending，防止超时重试产生同时间段重复记录。
              </p>
            </div>
            <Button variant="outline" size="sm" onClick={() => void refetchLedger()}>
              <RefreshCw className="size-3.5" />
              刷新
            </Button>
          </div>
          {ledgerPending ? (
            <Spinner />
          ) : !ledgerData || ledgerData.items.length === 0 ? (
            <EmptyState
              title="暂无本地提交台账"
              description="通过本工具提交过记录后会自动落盘记录。"
            />
          ) : (
            <div className="overflow-x-auto">
              <table className="w-full text-left text-xs">
                <thead className="border-b border-[var(--border)] text-[var(--muted)]">
                  <tr>
                    <th className="py-2">状态</th>
                    <th className="py-2">时间段</th>
                    <th className="py-2">记录 rrid</th>
                    <th className="py-2">本地 UUID</th>
                  </tr>
                </thead>
                <tbody className="divide-y divide-[var(--border)]">
                  {ledgerData.items.map((item) => (
                    <tr key={item.uuid}>
                      <td className="py-2.5">
                        {item.state === 'accepted' ? (
                          <Badge tone="success">已入账</Badge>
                        ) : item.state === 'pending' ? (
                          <Badge tone="warn">待核对</Badge>
                        ) : (
                          <Badge tone="danger">已驳回</Badge>
                        )}
                      </td>
                      <td className="font-mono-num py-2.5">
                        {formatDateTime(item.startMs)} ~ {formatDateTime(item.stopMs)}
                      </td>
                      <td className="font-mono-num py-2.5">{item.rrid ?? '—'}</td>
                      <td className="font-mono-num py-2.5 text-[var(--muted)]">
                        {item.uuid.slice(0, 12)}…
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )}
        </Card>
      )}

      {/* TAB 5: AI 运动 */}
      {tab === 'ai' && (
        <div className="grid grid-cols-1 gap-4 lg:grid-cols-12">
          <Card className="p-5 lg:col-span-5">
            <h2 className="text-sm font-semibold text-[var(--ink)]">AI 运动项目</h2>
            {aiListPending ? (
              <Spinner />
            ) : (
              <div className="mt-3 space-y-2">
                {(aiListData?.items ?? []).map((item) => (
                  <button
                    key={item.id}
                    type="button"
                    onClick={() => setSelectedAiId(item.id)}
                    className={cn(
                      'flex w-full cursor-pointer items-center justify-between rounded-xl border px-3 py-2.5 text-left text-xs transition-colors',
                      selectedAiId === item.id
                        ? 'border-[var(--brand)] bg-[var(--brand-soft)]/50 font-semibold text-[var(--ink)]'
                        : 'border-[var(--border)] bg-[var(--subtle)]/40 hover:bg-[var(--subtle)]',
                    )}
                  >
                    <span>{item.name}</span>
                    <span className="font-mono-num text-[var(--muted)]">ID {item.id}</span>
                  </button>
                ))}
                {(aiListData?.items ?? []).length === 0 && (
                  <EmptyState title="未获取到 AI 运动项目" />
                )}
              </div>
            )}
          </Card>

          <Card className="space-y-4 p-5 lg:col-span-7">
            <h2 className="text-sm font-semibold text-[var(--ink)]">提交 AI 运动记录</h2>
            <div className="grid grid-cols-1 gap-3 sm:grid-cols-3">
              <select
                value={aiMode}
                onChange={(e) => setAiMode(e.target.value as 'count' | 'minutes')}
                className="h-9 rounded-xl border border-[var(--border)] bg-[var(--subtle)]/50 px-3 text-sm"
              >
                <option value="count">按次数提交</option>
                <option value="minutes">按分钟提交</option>
              </select>
              <input
                type="number"
                min="1"
                value={aiValue}
                onChange={(e) => setAiValue(e.target.value)}
                placeholder={aiMode === 'count' ? '次数' : '分钟'}
                className="font-mono-num h-9 rounded-xl border border-[var(--border)] bg-[var(--subtle)]/50 px-3 text-sm"
              />
              <Button
                variant="primary"
                onClick={() => void handleAiSubmit()}
                loading={aiSubmitting}
                disabled={selectedAiId === null}
              >
                提交记录
              </Button>
            </div>
            {aiRecs && (
              <div>
                <div className="mb-2 text-xs font-medium text-[var(--muted)]">该项目最近记录</div>
                <pre className="font-mono-num max-h-72 overflow-y-auto rounded-xl bg-[var(--subtle)] p-3 text-[11px] whitespace-pre-wrap text-[var(--ink)]">
                  {JSON.stringify(aiRecs, null, 2)}
                </pre>
              </div>
            )}
          </Card>
        </div>
      )}
    </div>
  );
}
