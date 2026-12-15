import { useQuery, useQueryClient } from '@tanstack/react-query';
import {
  AlertTriangle,
  Archive,
  ArrowRight,
  CheckCircle2,
  Circle,
  Clock,
  Cpu,
  FileWarning,
  Globe,
  Play,
  RefreshCw,
  ShieldAlert,
  ShieldCheck,
  Sparkles,
  Target,
  Users,
} from 'lucide-react';
import { useState } from 'react';
import { Link, useNavigate } from 'react-router-dom';
import { api } from '@/api/client';
import { Badge, Button, Card, cn, Spinner, useToast } from '@/components/ui';
import { formatCooldown, useLiveCooldown } from '@/lib/useCooldown';

export function DashboardPage() {
  const navigate = useNavigate();
  const queryClient = useQueryClient();
  const toast = useToast();
  const [hideOnboarding, setHideOnboarding] = useState<boolean>(() => {
    try {
      return localStorage.getItem('pace_hide_onboarding') === '1';
    } catch {
      return false;
    }
  });

  const { data: overview, isPending } = useQuery({
    queryKey: ['overview'],
    queryFn: api.overview,
  });

  const { data: accountsData } = useQuery({
    queryKey: ['accounts'],
    queryFn: api.accounts,
  });

  const {
    data: semester,
    isFetching: semLoading,
    refetch: refetchSemester,
  } = useQuery({
    queryKey: ['semester'],
    queryFn: api.semester,
    enabled: Boolean(overview?.current?.loggedIn),
    staleTime: 120_000,
  });

  const {
    data: cheat,
    isFetching: cheatLoading,
    refetch: refetchCheat,
  } = useQuery({
    queryKey: ['cheat'],
    queryFn: () => api.cheat(1),
    enabled: Boolean(overview?.current?.loggedIn),
    staleTime: 180_000,
  });

  const {
    data: gmt,
    isFetching: gmtLoading,
    refetch: refetchGmt,
  } = useQuery({
    queryKey: ['gmttime'],
    queryFn: api.gmtTime,
    enabled: Boolean(overview?.current?.loggedIn),
    staleTime: 120_000,
  });

  const { data: egress } = useQuery({
    queryKey: ['egress-ip'],
    queryFn: api.egressIp,
    staleTime: 120_000,
  });

  const liveCooldown = useLiveCooldown(overview?.current?.cooldownLeftSec ?? 0);

  if (isPending || !overview) {
    return <Spinner label="正在加载总览数据…" />;
  }

  const onboardingSteps = [
    {
      key: 'login',
      done: Boolean(overview.current?.loggedIn),
      title: '1. 登录账号',
      desc: '已获取有效会话与独立 device_id',
      to: '/accounts',
      action: '管理账号',
    },
    {
      key: 'device',
      done: Boolean(overview.currentCpu && overview.currentCpu !== 'arm64-v8a'),
      title: '2. 绑定真实机型',
      desc: '将 cpuModel 从 ABI 升级为真实 SoC',
      to: '/settings?tab=device',
      action: '去绑定',
    },
    {
      key: 'preset',
      done: (overview.presetCount ?? 0) > 0,
      title: '3. 保存校区路线预设',
      desc: '拉取围栏、设好海拔并存为常用方案',
      to: '/run',
      action: '去配置',
    },
    {
      key: 'network',
      done: Boolean(egress?.ok || gmt),
      title: '4. 确认出口与校时',
      desc: '核对出口 IP 同城与时钟偏差',
      to: '/settings?tab=network',
      action: '去核对',
    },
  ];
  const onboardingDone = onboardingSteps.filter((s) => s.done).length;

  const totalAcc = overview.accounts.total;
  const readyAcc = overview.accounts.ready;
  const readyPct = totalAcc > 0 ? Math.round((readyAcc / totalAcc) * 100) : 0;

  const doneM = semester?.summary?.semesterValidDis ?? 0;
  const targetM = semester?.goal?.targetDis ?? 0;
  const validCount = semester?.summary?.semesterValidCount ?? 0;
  const totalCount = semester?.summary?.semesterCount ?? 0;
  const targetCount = semester?.goal?.targetCount ?? 0;
  const countByDisOnly = semester?.goal?.goalMethod === 2 && !totalCount;
  const semPct =
    targetM > 0
      ? Math.min(100, (doneM / targetM) * 100)
      : targetCount > 0
        ? Math.min(100, (validCount / targetCount) * 100)
        : 0;

  const handleSwitch = async (id: string, label: string) => {
    try {
      await api.switchAccount(id);
      await queryClient.invalidateQueries();
      toast.push(`已切换到 ${label}`, 'success');
    } catch (err) {
      toast.push(err instanceof Error ? err.message : '切换失败', 'error');
    }
  };

  return (
    <div className="space-y-5">
      {/* Hero Readiness Banner */}
      <Card className="p-5 sm:p-6">
        <div className="flex flex-col gap-4 sm:flex-row sm:items-center sm:justify-between">
          <div className="flex items-start gap-3.5">
            <div className="flex size-11 shrink-0 items-center justify-center rounded-2xl border border-[var(--brand-border)] bg-[var(--brand-soft)] text-[var(--brand-text)]">
              <ShieldCheck className="size-5" />
            </div>
            <div>
              <div className="flex flex-wrap items-center gap-2">
                <h1 className="text-lg font-bold tracking-tight text-[var(--ink)]">
                  账号就绪率 <span className="font-mono-num">{readyPct}%</span>
                </h1>
                <Badge tone="success">极验本地求解在线</Badge>
                {overview.current && <Badge tone="neutral">当前：{overview.current.label}</Badge>}
                {liveCooldown > 0 && (
                  <Badge tone="warn">静默冷却 {formatCooldown(liveCooldown)}</Badge>
                )}
              </div>
              <p className="mt-1 text-xs text-[var(--muted)]">
                共 {totalAcc} 个受控账号，{readyAcc} 个已就绪，
                {overview.accounts.needLogin} 个待重登，{overview.accounts.cooling} 个处于 10
                分钟静默冷却。
              </p>
            </div>
          </div>
          <div className="flex items-center gap-2">
            <Button
              variant="outline"
              size="sm"
              onClick={() => void refetchSemester()}
              loading={semLoading}
            >
              查学期进度
            </Button>
            <Button variant="primary" size="sm" onClick={() => navigate('/run')}>
              <Play className="size-3.5" />
              前往刷跑
            </Button>
          </div>
        </div>
      </Card>

      {/* 新手 4 步就绪引导（未全部完成且未手动隐藏时展示） */}
      {!hideOnboarding && onboardingDone < onboardingSteps.length && (
        <Card className="p-5">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div className="flex items-center gap-2">
              <Sparkles className="size-4 text-[var(--brand)]" />
              <h2 className="text-sm font-semibold text-[var(--ink)]">新手 4 步就绪清单</h2>
              <Badge tone="info">
                已完成 {onboardingDone} / {onboardingSteps.length}
              </Badge>
            </div>
            <button
              type="button"
              onClick={() => {
                setHideOnboarding(true);
                try {
                  localStorage.setItem('pace_hide_onboarding', '1');
                } catch {
                  // ignore
                }
              }}
              className="cursor-pointer text-xs text-[var(--muted)] hover:text-[var(--ink)]"
            >
              暂时隐藏
            </button>
          </div>
          <div className="mt-3 grid grid-cols-1 gap-2.5 sm:grid-cols-2 lg:grid-cols-4">
            {onboardingSteps.map((step) => (
              <div
                key={step.key}
                className={cn(
                  'flex flex-col justify-between rounded-xl border p-3 text-xs',
                  step.done
                    ? 'border-[var(--brand-border)] bg-[var(--brand-soft)]/50'
                    : 'border-[var(--border)] bg-[var(--subtle)]/40',
                )}
              >
                <div>
                  <div className="flex items-center gap-1.5 font-semibold text-[var(--ink)]">
                    {step.done ? (
                      <CheckCircle2 className="size-3.5 text-[var(--brand)]" />
                    ) : (
                      <Circle className="size-3.5 text-[var(--muted)]" />
                    )}
                    {step.title}
                  </div>
                  <p className="mt-1 text-[11px] text-[var(--muted)]">{step.desc}</p>
                </div>
                {!step.done && (
                  <button
                    type="button"
                    onClick={() => navigate(step.to)}
                    className="mt-2.5 self-start cursor-pointer text-[11px] font-semibold text-[var(--brand-text)] hover:underline"
                  >
                    {step.action} →
                  </button>
                )}
              </div>
            ))}
          </div>
        </Card>
      )}

      {/* Smart Alert Banners */}
      {overview.accounts.needLogin > 0 && (
        <div className="flex flex-wrap items-center justify-between gap-3 rounded-2xl border border-[var(--danger-border)] bg-[var(--danger-soft)] px-4 py-3 text-xs text-[var(--danger-text)]">
          <div className="flex items-center gap-2.5">
            <AlertTriangle className="size-4 shrink-0" />
            <div>
              <span className="font-semibold">
                {overview.accounts.needLogin} 个账号登录态已失效
              </span>
              <span className="ml-2 opacity-85">请前往账号管理页重新登录，避免批量任务跳过。</span>
            </div>
          </div>
          <Button variant="outline" size="sm" onClick={() => navigate('/accounts')}>
            去处理
          </Button>
        </div>
      )}

      {cheat?.status === 'flagged' && (
        <div className="flex flex-wrap items-center justify-between gap-3 rounded-2xl border border-[var(--danger-border)] bg-[var(--danger-soft)] px-4 py-3 text-xs text-[var(--danger-text)]">
          <div className="flex items-center gap-2.5">
            <ShieldAlert className="size-4 shrink-0" />
            <div>
              <span className="font-semibold">当前账号命中违规名单</span>
              {cheat.reason && <span className="ml-2">原因：{cheat.reason}</span>}
            </div>
          </div>
          <Button variant="outline" size="sm" onClick={() => navigate('/audit?tab=cheat')}>
            查看详情
          </Button>
        </div>
      )}

      {overview.submissions.pending > 0 && (
        <div className="flex flex-wrap items-center justify-between gap-3 rounded-2xl border border-[var(--warn-border)] bg-[var(--warn-soft)] px-4 py-3 text-xs text-[var(--warn-text)]">
          <div className="flex items-center gap-2.5">
            <FileWarning className="size-4 shrink-0" />
            <div>
              <span className="font-semibold">
                本地台账有 {overview.submissions.pending} 条结果未知（pending）的提交
              </span>
              <span className="ml-2 opacity-85">同一时间段请先核对运动记录，切勿重复提交。</span>
            </div>
          </div>
          <Button variant="outline" size="sm" onClick={() => navigate('/audit?tab=ledger')}>
            核对台账
          </Button>
        </div>
      )}

      {gmt?.driftWarn && (
        <div className="flex flex-wrap items-center justify-between gap-3 rounded-2xl border border-[var(--warn-border)] bg-[var(--warn-soft)] px-4 py-3 text-xs text-[var(--warn-text)]">
          <div className="flex items-center gap-2.5">
            <Clock className="size-4 shrink-0" />
            <span>
              本机时间与服务端时钟偏差较大（{Math.round(gmt.offsetMs / 1000)}{' '}
              秒），可能导致提交时间戳被拒，建议校准系统时钟。
            </span>
          </div>
        </div>
      )}

      {/* 4 KPI Cards */}
      <div className="grid grid-cols-1 gap-4 sm:grid-cols-2 lg:grid-cols-4">
        <Card className="p-4">
          <div className="flex items-center justify-between">
            <span className="text-xs font-medium text-[var(--muted)]">受控账号</span>
            <span className="flex size-8 items-center justify-center rounded-xl bg-[var(--subtle)] text-[var(--ink)]">
              <Users className="size-4" />
            </span>
          </div>
          <div className="font-mono-num mt-3 text-2xl font-bold text-[var(--ink)]">
            {totalAcc} <span className="text-xs font-normal text-[var(--muted)]">个</span>
          </div>
          <div className="mt-1.5 flex items-center gap-2 text-[11px] text-[var(--muted)]">
            <span className="inline-flex items-center gap-1 text-[var(--brand-text)]">
              <span className="size-1.5 rounded-full bg-[var(--brand)]" />
              {readyAcc} 就绪
            </span>
            <span>·</span>
            <span>{overview.accounts.disabled} 停用</span>
          </div>
        </Card>

        <Card className="p-4">
          <div className="flex items-center justify-between">
            <span className="text-xs font-medium text-[var(--muted)]">学期有效进度</span>
            <span className="flex size-8 items-center justify-center rounded-xl bg-[var(--brand-soft)] text-[var(--brand-text)]">
              <Target className="size-4" />
            </span>
          </div>
          <div className="font-mono-num mt-3 text-2xl font-bold text-[var(--ink)]">
            {(doneM / 1000).toFixed(2)}
            <span className="text-xs font-normal text-[var(--muted)]">
              {targetM > 0 ? ` / ${(targetM / 1000).toFixed(1)} km` : ' km'}
            </span>
          </div>
          <div className="font-mono-num mt-1 text-[11px] text-[var(--muted)]">
            {semester?.summary
              ? countByDisOnly
                ? `按里程考核 · 有效率 ${((semester.summary.validRatio || 0) * 100).toFixed(1)}%`
                : `有效 ${validCount} 次（共 ${totalCount} 次${targetCount > 0 ? ` / 目标 ${targetCount} 次` : ''}）`
              : '点击「查学期进度」加载'}
          </div>
          <div className="mt-2 h-1.5 w-full overflow-hidden rounded-full bg-[var(--subtle)]">
            <div
              className="h-full rounded-full bg-[var(--brand)] transition-all"
              style={{ width: `${semPct}%` }}
            />
          </div>
          <div className="mt-1.5 flex items-center justify-between text-[11px] text-[var(--muted)]">
            <span className="truncate">{semester?.summary?.sname || '—'}</span>
            {semester?.goal && (
              <span className="font-mono-num shrink-0">
                {semester.goal.daysLeft >= 0 ? `剩 ${semester.goal.daysLeft} 天` : '已结束'}
              </span>
            )}
          </div>
        </Card>

        <Card className="p-4">
          <div className="flex items-center justify-between">
            <span className="text-xs font-medium text-[var(--muted)]">违规名单自查</span>
            <button
              type="button"
              onClick={() => void refetchCheat()}
              className="flex size-8 cursor-pointer items-center justify-center rounded-xl bg-[var(--subtle)] text-[var(--muted)] hover:text-[var(--ink)]"
              title="重新自查"
            >
              <RefreshCw className={cn('size-3.5', cheatLoading && 'animate-spin')} />
            </button>
          </div>
          <div className="mt-3 flex items-center gap-2">
            {cheat?.status === 'no_record' ? (
              <span className="text-xl font-bold text-[var(--brand-text)]">无违规记录</span>
            ) : cheat?.status === 'flagged' ? (
              <span className="text-xl font-bold text-[var(--danger-text)]">已被标记</span>
            ) : (
              <span className="text-xl font-bold text-[var(--muted)]">
                {cheat?.label || '待查询'}
              </span>
            )}
          </div>
          <div className="mt-1.5 text-[11px] text-[var(--muted)]">
            {cheat?.status === 'no_record'
              ? '服务端 cheatlist 未见异常'
              : cheat?.reason || '提交前会自动过违规闸门'}
          </div>
        </Card>

        <Card className="p-4">
          <div className="flex items-center justify-between">
            <span className="text-xs font-medium text-[var(--muted)]">本地提交台账</span>
            <span className="flex size-8 items-center justify-center rounded-xl bg-[var(--subtle)] text-[var(--ink)]">
              <CheckCircle2 className="size-4" />
            </span>
          </div>
          <div className="font-mono-num mt-3 text-2xl font-bold text-[var(--ink)]">
            {overview.submissions.accepted}
            <span className="text-xs font-normal text-[var(--muted)]"> 笔已入账</span>
          </div>
          <div className="mt-1.5 flex items-center gap-2 text-[11px] text-[var(--muted)]">
            <span
              className={cn(
                overview.submissions.pending > 0 && 'text-[var(--warn-text)] font-medium',
              )}
            >
              {overview.submissions.pending} 待核对
            </span>
            <span>·</span>
            <span>{overview.submissions.rejected} 已驳回</span>
          </div>
        </Card>
      </div>

      {/* Bottom Grid: Accounts Stream + Runtime Health */}
      <div className="grid grid-cols-1 gap-4 lg:grid-cols-3">
        <Card className="p-5 lg:col-span-2">
          <div className="mb-3 flex items-center justify-between">
            <div>
              <h2 className="text-sm font-semibold text-[var(--ink)]">账号节点状态</h2>
              <p className="text-xs text-[var(--muted)]">点击「切换」可设为当前工作账号</p>
            </div>
            <Link
              to="/accounts"
              className="inline-flex items-center gap-1 text-xs font-medium text-[var(--muted)] hover:text-[var(--ink)]"
            >
              全部账号
              <ArrowRight className="size-3.5" />
            </Link>
          </div>

          <div className="divide-y divide-[var(--border)]">
            {(accountsData?.accounts ?? []).slice(0, 6).map((acc) => {
              const cooling = (acc.cooldownLeftSec ?? 0) > 0;
              return (
                <div key={acc.id} className="flex items-center justify-between gap-3 py-3">
                  <div className="flex min-w-0 items-center gap-3">
                    <span className="flex size-9 shrink-0 items-center justify-center rounded-xl bg-[var(--subtle)] text-xs font-semibold text-[var(--ink)]">
                      {acc.label.slice(0, 1)}
                    </span>
                    <div className="min-w-0">
                      <div className="flex items-center gap-2">
                        <span className="truncate text-sm font-medium text-[var(--ink)]">
                          {acc.label}
                        </span>
                        {acc.current && <Badge tone="info">当前</Badge>}
                      </div>
                      <div className="font-mono-num truncate text-[11px] text-[var(--muted)]">
                        {acc.username} · {acc.school || '未知学校'} · {acc.cpuModel || 'arm64-v8a'}
                      </div>
                    </div>
                  </div>
                  <div className="flex shrink-0 items-center gap-2">
                    {!acc.loggedIn ? (
                      <Badge tone="danger">需重登</Badge>
                    ) : cooling ? (
                      <Badge tone="warn">冷却 {Math.ceil((acc.cooldownLeftSec ?? 0) / 60)}m</Badge>
                    ) : (
                      <Badge tone="success">已就绪</Badge>
                    )}
                    {!acc.current && (
                      <Button
                        variant="ghost"
                        size="sm"
                        onClick={() => void handleSwitch(acc.id, acc.label)}
                      >
                        切换
                      </Button>
                    )}
                  </div>
                </div>
              );
            })}
            {(accountsData?.accounts ?? []).length === 0 && (
              <div className="py-8 text-center text-xs text-[var(--muted)]">
                暂未绑定账号，请点击右上角「添加账号」
              </div>
            )}
          </div>
        </Card>

        <Card className="flex flex-col justify-between p-5">
          <div>
            <div className="mb-3 flex items-center justify-between">
              <h2 className="text-sm font-semibold text-[var(--ink)]">运行环境自检</h2>
              <button
                type="button"
                onClick={() => void refetchGmt()}
                className="cursor-pointer text-xs text-[var(--muted)] hover:text-[var(--ink)]"
              >
                <RefreshCw className={cn('size-3.5', gmtLoading && 'animate-spin')} />
              </button>
            </div>

            <div className="space-y-3 text-xs">
              <div className="flex items-center justify-between rounded-xl bg-[var(--subtle)]/70 px-3 py-2.5">
                <span className="flex items-center gap-2 text-[var(--muted)]">
                  <Globe className="size-3.5" />
                  公网出口 IP
                </span>
                <span className="font-mono-num font-medium text-[var(--ink)]">
                  {egress?.ok ? egress.ip : '未知'}
                </span>
              </div>

              <div className="flex items-center justify-between rounded-xl bg-[var(--subtle)]/70 px-3 py-2.5">
                <span className="flex items-center gap-2 text-[var(--muted)]">
                  <Clock className="size-3.5" />
                  服务端时钟偏差
                </span>
                <span
                  className={cn(
                    'font-mono-num font-medium',
                    gmt?.driftWarn ? 'text-[var(--warn-text)]' : 'text-[var(--brand-text)]',
                  )}
                >
                  {gmt ? `${gmt.offsetMs >= 0 ? '+' : ''}${gmt.offsetMs} ms` : '待探测'}
                </span>
              </div>

              <div className="flex items-center justify-between rounded-xl bg-[var(--subtle)]/70 px-3 py-2.5">
                <span className="flex items-center gap-2 text-[var(--muted)]">
                  <Cpu className="size-3.5" />
                  当前设备 cpuModel
                </span>
                <span className="font-mono-num font-medium text-[var(--ink)]">
                  {overview.currentCpu || 'arm64-v8a'}
                </span>
              </div>
            </div>
          </div>

          <div className="mt-4 grid grid-cols-2 gap-2 border-t border-[var(--border)] pt-4">
            <Button variant="outline" size="sm" onClick={() => navigate('/audit?tab=audit')}>
              在线体检
            </Button>
            <Button variant="outline" size="sm" onClick={() => navigate('/settings?tab=backup')}>
              <Archive className="size-3.5" />
              备份迁移
            </Button>
          </div>
        </Card>
      </div>
    </div>
  );
}
