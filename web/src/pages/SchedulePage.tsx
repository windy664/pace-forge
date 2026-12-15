import { useQuery, useQueryClient } from '@tanstack/react-query';
import { CalendarClock, Play, RefreshCw, SkipForward, Wand2 } from 'lucide-react';
import { useEffect, useState } from 'react';
import { api } from '@/api/client';
import type { SchedulePlan } from '@/api/types';
import { Badge, Button, Card, EmptyState, Spinner, useToast } from '@/components/ui';

const STATUS_TONE: Record<string, 'neutral' | 'success' | 'warn' | 'danger' | 'info'> = {
  pending: 'neutral',
  running: 'info',
  done: 'success',
  failed: 'danger',
  skipped: 'warn',
  missed: 'warn',
};

const STATUS_TEXT: Record<string, string> = {
  pending: '待执行',
  running: '执行中',
  done: '已完成',
  failed: '失败',
  skipped: '已跳过',
  missed: '错过',
};

/** 内置定时调度：每个账号一条计划，槽位串行提交（主干 #125）。 */
export function SchedulePage() {
  const toast = useToast();
  const queryClient = useQueryClient();
  const { data, isPending, refetch, isFetching } = useQuery({
    queryKey: ['schedules'],
    queryFn: api.schedules,
    refetchInterval: 30_000,
  });

  const [plans, setPlans] = useState<SchedulePlan[]>([]);
  const [gapMin, setGapMin] = useState(5);
  const [graceMin, setGraceMin] = useState(0);
  const [dryRun, setDryRun] = useState(true);
  const [dirty, setDirty] = useState(false);
  const [busy, setBusy] = useState(false);
  const [spreadStart, setSpreadStart] = useState('');

  // 首次加载成功前不让保存：否则会把空表格当成「删光所有计划」写回去。
  useEffect(() => {
    if (!data) return;
    setPlans(data.plans);
    setGapMin(data.gapMin);
    setGraceMin(data.graceMin);
    setDryRun(data.dryRun);
    setSpreadStart(data.spreadStart?.suggested ?? '');
    setDirty(false);
  }, [data]);

  const patch = (uid: string, next: Partial<SchedulePlan>) => {
    setPlans((prev) => prev.map((p) => (p.uid === uid ? { ...p, ...next } : p)));
    setDirty(true);
  };

  const save = async () => {
    setBusy(true);
    try {
      await api.saveSchedules({ plans, gapMin, graceMin, dryRun });
      toast.push('计划已保存', 'success');
      setDirty(false);
      await refetch();
    } catch (err) {
      toast.push(err instanceof Error ? err.message : '保存失败', 'error');
    } finally {
      setBusy(false);
    }
  };

  const spread = async () => {
    setBusy(true);
    try {
      const r = await api.spreadSchedules({
        gapMin,
        ...(spreadStart ? { start: spreadStart } : {}),
      });
      const slotOf = new Map(r.placed.map((p) => [p.uid, p.slot]));
      setPlans((prev) => prev.map((p) => ({ ...p, slot: slotOf.get(p.uid) ?? p.slot })));
      setDirty(true);
      const dropped = r.dropped.length ? `，${r.dropped.length} 条放不下` : '';
      toast.push(
        `已排 ${r.placed.length} 条（${r.first ?? '—'} ~ ${r.last ?? '—'}）${dropped}，确认后点保存`,
        r.dropped.length ? 'warn' : 'success',
      );
    } catch (err) {
      toast.push(err instanceof Error ? err.message : '一键分散失败', 'error');
    } finally {
      setBusy(false);
    }
  };

  const resample = async () => {
    setBusy(true);
    try {
      await api.resampleSchedules();
      await queryClient.invalidateQueries({ queryKey: ['schedules'] });
      toast.push('已按历史记录重采样距离与时长', 'success');
    } catch (err) {
      toast.push(err instanceof Error ? err.message : '重采样失败', 'error');
    } finally {
      setBusy(false);
    }
  };

  const rowAction = async (uid: string, action: 'run' | 'skip') => {
    setBusy(true);
    try {
      if (action === 'run') await api.runScheduleNow(uid);
      else await api.skipScheduleToday(uid);
      await refetch();
      toast.push(action === 'run' ? '已触发立即执行' : '今天已跳过', 'success');
    } catch (err) {
      toast.push(err instanceof Error ? err.message : '操作失败', 'error');
    } finally {
      setBusy(false);
    }
  };

  if (isPending) return <Spinner label="正在读取定时计划…" />;
  if (!data) return null;

  return (
    <div className="space-y-4">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <h1 className="flex items-center gap-2 text-lg font-semibold text-[var(--ink)]">
            <CalendarClock className="size-5" /> 定时任务
          </h1>
          <p className="mt-0.5 text-xs text-[var(--muted)]">
            今天 {data.today} · 学校共同窗口 {data.commonWindow.start}–{data.commonWindow.end}
            {data.windowsDay ? `（${data.windowsDay} 拉取）` : ''}
          </p>
        </div>
        <div className="flex flex-wrap items-center gap-2">
          <Button variant="ghost" size="sm" onClick={() => void refetch()} disabled={isFetching}>
            <RefreshCw className="size-3.5" /> 刷新
          </Button>
          <Button variant="outline" size="sm" onClick={resample} disabled={busy}>
            按历史重采样
          </Button>
          <Button variant="primary" size="sm" onClick={save} disabled={busy || !dirty}>
            {dirty ? '保存计划' : '已保存'}
          </Button>
        </div>
      </div>

      {data.loadError ? (
        <Card className="border-[var(--danger-border)] bg-[var(--danger-soft)] p-3 text-xs text-[var(--danger-text)]">
          计划文件读取失败：{data.loadError}（自动调度已暂停，修好文件后刷新）
        </Card>
      ) : null}

      <Card className="p-3">
        <div className="flex flex-wrap items-end gap-3">
          <label className="text-xs text-[var(--muted)]">
            相邻间隔（分钟）
            <input
              type="number"
              min={1}
              value={gapMin}
              onChange={(e) => {
                setGapMin(Number(e.target.value) || 1);
                setDirty(true);
              }}
              className="mt-1 h-8 w-24 rounded-lg border border-[var(--border)] bg-[var(--surface)] px-2 text-sm text-[var(--ink)]"
            />
          </label>
          <label className="text-xs text-[var(--muted)]">
            宽限（分钟）
            <input
              type="number"
              min={0}
              value={graceMin}
              onChange={(e) => {
                setGraceMin(Number(e.target.value) || 0);
                setDirty(true);
              }}
              className="mt-1 h-8 w-24 rounded-lg border border-[var(--border)] bg-[var(--surface)] px-2 text-sm text-[var(--ink)]"
            />
          </label>
          <label className="text-xs text-[var(--muted)]">
            分散起点
            <input
              value={spreadStart}
              onChange={(e) => setSpreadStart(e.target.value)}
              placeholder="06:30"
              className="mt-1 h-8 w-24 rounded-lg border border-[var(--border)] bg-[var(--surface)] px-2 font-mono-num text-sm text-[var(--ink)]"
            />
          </label>
          <Button variant="outline" size="sm" onClick={spread} disabled={busy}>
            <Wand2 className="size-3.5" /> 一键分散
          </Button>
          <label className="flex cursor-pointer items-center gap-2 text-xs text-[var(--ink)]">
            <input
              type="checkbox"
              checked={dryRun}
              onChange={(e) => {
                setDryRun(e.target.checked);
                setDirty(true);
              }}
            />
            干跑（只记日志不提交）
          </label>
          {data.spreadStart && !data.spreadStart.feasible ? (
            <Badge tone="warn">
              窗口放不下：需要 {data.spreadStart.need} 分钟，只有 {data.spreadStart.have} 分钟
            </Badge>
          ) : null}
        </div>
      </Card>

      {plans.length === 0 ? (
        <EmptyState
          title="还没有定时计划"
          description="命令行 `pace-forge schedule import` 可以从 crontab 生成草稿；导入后默认停用，核对无误再启用。"
        />
      ) : (
        <Card className="overflow-x-auto">
          <table className="w-full text-left text-xs">
            <thead className="text-[11px] text-[var(--muted)]">
              <tr className="border-b border-[var(--border)]">
                <th className="px-3 py-2">账号</th>
                <th className="px-3 py-2">槽位</th>
                <th className="px-3 py-2">星期</th>
                <th className="px-3 py-2">距离 km</th>
                <th className="px-3 py-2">时长 min</th>
                <th className="px-3 py-2">跑法</th>
                <th className="px-3 py-2">今日</th>
                <th className="px-3 py-2">启用</th>
                <th className="px-3 py-2">操作</th>
              </tr>
            </thead>
            <tbody>
              {plans.map((p) => (
                <tr key={p.uid} className="border-b border-[var(--border)] last:border-0">
                  <td className="px-3 py-2 text-[var(--ink)]">
                    {p.account?.label || p.account?.name || p.uid}
                  </td>
                  <td className="px-3 py-2">
                    <input
                      value={p.slot}
                      onChange={(e) => patch(p.uid, { slot: e.target.value })}
                      className="h-7 w-20 rounded-lg border border-[var(--border)] bg-[var(--surface)] px-2 font-mono-num text-[var(--ink)]"
                    />
                  </td>
                  <td className="px-3 py-2">
                    <input
                      value={p.daysOfWeek}
                      onChange={(e) => patch(p.uid, { daysOfWeek: e.target.value })}
                      className="h-7 w-20 rounded-lg border border-[var(--border)] bg-[var(--surface)] px-2 font-mono-num text-[var(--ink)]"
                    />
                  </td>
                  <td className="px-3 py-2 font-mono-num text-[var(--muted)]">
                    {p.distanceLo.toFixed(1)}–{p.distanceHi.toFixed(1)}
                  </td>
                  <td className="px-3 py-2 font-mono-num text-[var(--muted)]">
                    {p.durationLo.toFixed(0)}–{p.durationHi.toFixed(0)}
                  </td>
                  <td className="px-3 py-2 text-[var(--muted)]">
                    {p.mode}
                    {p.mode.startsWith('stadium') ? ` · ${p.lane} 道` : ''}
                  </td>
                  <td className="px-3 py-2">
                    {p.today ? (
                      <Badge tone={STATUS_TONE[p.today.status] ?? 'neutral'}>
                        {STATUS_TEXT[p.today.status] ?? p.today.status}
                      </Badge>
                    ) : (
                      <span className="text-[var(--muted)]">—</span>
                    )}
                  </td>
                  <td className="px-3 py-2">
                    <input
                      type="checkbox"
                      checked={p.enabled}
                      onChange={(e) => patch(p.uid, { enabled: e.target.checked })}
                      aria-label={`启用 ${p.uid}`}
                    />
                  </td>
                  <td className="px-3 py-2">
                    <div className="flex gap-1">
                      <Button
                        variant="ghost"
                        size="sm"
                        disabled={busy}
                        onClick={() => void rowAction(p.uid, 'run')}
                      >
                        <Play className="size-3.5" /> 立即
                      </Button>
                      <Button
                        variant="ghost"
                        size="sm"
                        disabled={busy}
                        onClick={() => void rowAction(p.uid, 'skip')}
                      >
                        <SkipForward className="size-3.5" /> 跳过
                      </Button>
                    </div>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </Card>
      )}

      <p className="text-[11px] leading-relaxed text-[var(--muted)]">
        内置调度与系统 crontab
        不能同时开着，否则一天提交两次。迁移时先导入并干跑对照一天，确认无误再启用、删掉 cron
        行。网页上的手动提交不经过这把调度闸门，迁移期间别同时手动提交同一账号。
      </p>
    </div>
  );
}
