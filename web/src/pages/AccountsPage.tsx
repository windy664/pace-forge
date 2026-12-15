import { useQuery, useQueryClient } from '@tanstack/react-query';
import {
  Activity,
  Archive,
  CheckCircle2,
  Clock,
  Cpu,
  KeyRound,
  LogIn,
  LogOut,
  Play,
  Plus,
  Power,
  RefreshCw,
  Search,
  Trash2,
  Wand2,
} from 'lucide-react';
import { type FormEvent, useEffect, useMemo, useState } from 'react';
import { useNavigate, useSearchParams } from 'react-router-dom';
import { api } from '@/api/client';
import type { AccountItem, BatchResponse } from '@/api/types';
import { Badge, Button, Card, cn, EmptyState, Modal, Spinner, useToast } from '@/components/ui';
import { formatDateTime } from '@/lib/geo';

type FilterTab = 'all' | 'ready' | 'need_login' | 'disabled';

export function AccountsPage() {
  const [searchParams, setSearchParams] = useSearchParams();
  const navigate = useNavigate();
  const queryClient = useQueryClient();
  const toast = useToast();

  const [filter, setFilter] = useState<FilterTab>('all');
  const [keyword, setKeyword] = useState('');
  const [busyId, setBusyId] = useState<string | null>(null);
  const [loginAllBusy, setLoginAllBusy] = useState(false);
  const [autoDevBusy, setAutoDevBusy] = useState(false);

  // Add account modal
  const [addOpen, setAddOpen] = useState(false);
  const [newUser, setNewUser] = useState('');
  const [newPass, setNewPass] = useState('');
  const [addBusy, setAddBusy] = useState(false);
  const [addError, setAddError] = useState<string | null>(null);

  // Delete confirmation modal
  const [delTarget, setDelTarget] = useState<{ acc: AccountItem; forceWarning?: string } | null>(
    null,
  );
  const [delBusy, setDelBusy] = useState(false);

  // Batch run modal
  const [batchOpen, setBatchOpen] = useState(false);
  const [batchDist, setBatchDist] = useState('2.0');
  const [batchDur, setBatchDur] = useState('12');
  const [batchSport, setBatchSport] = useState('1');
  const [batchLat, setBatchLat] = useState('');
  const [batchLng, setBatchLng] = useState('');
  const [batchBusy, setBatchBusy] = useState(false);
  const [batchResult, setBatchResult] = useState<BatchResponse | null>(null);

  useEffect(() => {
    if (searchParams.get('create') === '1') {
      setAddOpen(true);
      searchParams.delete('create');
      setSearchParams(searchParams, { replace: true });
    }
  }, [searchParams, setSearchParams]);

  const { data, isPending } = useQuery({
    queryKey: ['accounts'],
    queryFn: api.accounts,
  });

  const accounts = data?.accounts ?? [];

  const filtered = useMemo(() => {
    const q = keyword.trim().toLowerCase();
    return accounts.filter((a) => {
      if (filter === 'ready' && (!a.loggedIn || !a.enabled)) return false;
      if (filter === 'need_login' && a.loggedIn) return false;
      if (filter === 'disabled' && a.enabled) return false;
      if (!q) return true;
      return (
        a.label.toLowerCase().includes(q) ||
        a.username.toLowerCase().includes(q) ||
        a.school.toLowerCase().includes(q) ||
        (a.cpuModel || '').toLowerCase().includes(q)
      );
    });
  }, [accounts, filter, keyword]);

  const refreshAll = async () => {
    await queryClient.invalidateQueries({ queryKey: ['accounts'] });
    await queryClient.invalidateQueries({ queryKey: ['account-summary'] });
    await queryClient.invalidateQueries({ queryKey: ['overview'] });
  };

  const runAction = async (id: string, fn: () => Promise<void>) => {
    if (busyId) return;
    setBusyId(id);
    try {
      await fn();
      await refreshAll();
    } catch (err) {
      toast.push(err instanceof Error ? err.message : '操作失败', 'error');
    } finally {
      setBusyId(null);
    }
  };

  const handleAdd = async (e: FormEvent) => {
    e.preventDefault();
    if (!newUser.trim() || !newPass) {
      toast.push('手机号和密码都要填', 'warn');
      return;
    }
    setAddBusy(true);
    setAddError(null);
    try {
      const res = await api.addAccount(newUser.trim(), newPass);
      setNewUser('');
      setNewPass('');
      setAddError(null);
      setAddOpen(false);
      await refreshAll();
      toast.push(`已添加并登录：${res.name || res.uid}`, 'success');
    } catch (err) {
      const msg = err instanceof Error ? err.message : '添加失败';
      setAddError(msg);
      toast.push(msg, 'error');
    } finally {
      setAddBusy(false);
    }
  };

  const handleLoginAll = async () => {
    setLoginAllBusy(true);
    try {
      const res = await api.loginAllAccounts();
      await refreshAll();
      toast.push(
        `批量登录完成：成功 ${res.ok} / ${res.total}`,
        res.ok === res.total ? 'success' : 'warn',
      );
    } catch (err) {
      toast.push(err instanceof Error ? err.message : '批量登录失败', 'error');
    } finally {
      setLoginAllBusy(false);
    }
  };

  const handleConfirmDelete = async (force: boolean) => {
    if (!delTarget) return;
    setDelBusy(true);
    try {
      const r = await api.deleteAccount(delTarget.acc.id, force);
      if (r.needConfirm && !force) {
        setDelTarget({ acc: delTarget.acc, forceWarning: r.warning });
        return;
      }
      setDelTarget(null);
      await refreshAll();
      toast.push(
        r.remoteLogout
          ? '已退出服务端会话并删除账号'
          : '已删除本地账号（服务端未确认退出，半小时内勿重登）',
        r.remoteLogout ? 'success' : 'warn',
      );
    } catch (err) {
      toast.push(err instanceof Error ? err.message : '删除失败', 'error');
    } finally {
      setDelBusy(false);
    }
  };

  const handleBatchSubmit = async (e: FormEvent) => {
    e.preventDefault();
    const distance = Number(batchDist);
    const duration = Number(batchDur);
    if (!(distance > 0) || !(duration > 0)) {
      toast.push('请填写有效的距离和时长', 'warn');
      return;
    }
    setBatchBusy(true);
    setBatchResult(null);
    try {
      const sportType = Number(batchSport) || 1;
      const body: Record<string, unknown> = {
        distance,
        duration,
        sportType,
        runMode: sportType === 1 ? 1 : 2,
        gapMs: 8000,
      };
      if (batchLat.trim() && batchLng.trim()) {
        body.lat = Number(batchLat);
        body.lng = Number(batchLng);
        body.coord = 'gcj02';
      }
      const res = await api.batch(body);
      setBatchResult(res);
      await refreshAll();
      toast.push(
        `批量提交完成：${res.submitted} / ${res.total}`,
        res.submitted === res.total ? 'success' : 'warn',
      );
    } catch (err) {
      toast.push(err instanceof Error ? err.message : '批量提交失败', 'error');
    } finally {
      setBatchBusy(false);
    }
  };

  const handleAutoDevicesAll = async () => {
    setAutoDevBusy(true);
    try {
      const res = await api.autoDevice({ all: true, onlyUnbound: true });
      await refreshAll();
      toast.push(res.note || '已为未绑定账号分配真实机型', 'success');
    } catch (err) {
      toast.push(err instanceof Error ? err.message : '批量配机失败', 'error');
    } finally {
      setAutoDevBusy(false);
    }
  };

  return (
    <div className="space-y-5">
      {/* Header */}
      <div className="flex flex-col gap-3 sm:flex-row sm:items-center sm:justify-between">
        <div>
          <h1 className="text-xl font-bold tracking-tight text-[var(--ink)]">账号管理</h1>
          <p className="text-xs text-[var(--muted)]">
            共 {data?.count ?? 0} 个账号 · {data?.ready ?? 0} 个就绪（每个账号独立 device_id 隔离）
          </p>
        </div>
        <div className="flex flex-wrap items-center gap-2">
          <Button
            variant="outline"
            size="sm"
            onClick={() => void handleAutoDevicesAll()}
            loading={autoDevBusy}
          >
            <Wand2 className="size-3.5 text-[var(--brand)]" />
            一键防撞机配真机
          </Button>
          <Button variant="outline" size="sm" onClick={() => navigate('/settings?tab=backup')}>
            <Archive className="size-3.5" />
            备份迁移
          </Button>
          <Button
            variant="outline"
            size="sm"
            onClick={() => void handleLoginAll()}
            loading={loginAllBusy}
          >
            <RefreshCw className="size-3.5" />
            全部重登
          </Button>
          <Button
            variant="outline"
            size="sm"
            onClick={() => {
              setBatchResult(null);
              setBatchOpen(true);
            }}
          >
            <Play className="size-3.5" />
            批量刷跑
          </Button>
          <Button variant="primary" size="sm" onClick={() => setAddOpen(true)}>
            <Plus className="size-3.5" />
            添加账号
          </Button>
        </div>
      </div>

      {/* Search & Filter Pills */}
      <div className="flex flex-col gap-3 sm:flex-row sm:items-center sm:justify-between">
        <div className="relative flex-1">
          <Search className="pointer-events-none absolute top-1/2 left-3 size-4 -translate-y-1/2 text-[var(--muted)]" />
          <input
            value={keyword}
            onChange={(e) => setKeyword(e.target.value)}
            placeholder="搜索姓名、手机号、学校或机型..."
            className="h-9 w-full rounded-xl border border-[var(--border)] bg-[var(--surface)] pr-3 pl-9 text-sm text-[var(--ink)] placeholder:text-[var(--muted)] focus:border-[var(--brand)] focus:outline-none"
          />
        </div>
        <div className="flex items-center gap-1 rounded-xl bg-[var(--subtle)] p-1">
          {(
            [
              ['all', '全部'],
              ['ready', '已就绪'],
              ['need_login', '需重登'],
              ['disabled', '已停用'],
            ] as const
          ).map(([key, label]) => (
            <button
              key={key}
              type="button"
              onClick={() => setFilter(key)}
              className={cn(
                'cursor-pointer rounded-lg px-3 py-1 text-xs font-medium transition-colors',
                filter === key
                  ? 'bg-[var(--surface)] text-[var(--ink)] shadow-2xs'
                  : 'text-[var(--muted)] hover:text-[var(--ink)]',
              )}
            >
              {label}
            </button>
          ))}
        </div>
      </div>

      {/* Account Cards Grid */}
      {isPending ? (
        <Spinner label="加载账号列表中…" />
      ) : filtered.length === 0 ? (
        <EmptyState
          title={accounts.length === 0 ? '还没有绑定账号' : '没有匹配的账号'}
          description="添加运动世界校园手机号和密码后，系统会自动为其分配独立设备标识。"
          action={
            <Button variant="primary" size="sm" onClick={() => setAddOpen(true)}>
              <Plus className="size-3.5" />
              添加第一个账号
            </Button>
          }
        />
      ) : (
        <div className="grid grid-cols-1 gap-4 md:grid-cols-2">
          {filtered.map((acc) => {
            const isBusy = busyId === acc.id;
            const cooling = (acc.cooldownLeftSec ?? 0) > 0;
            return (
              <Card
                key={acc.id}
                className={cn(
                  'p-5 transition-colors',
                  !acc.loggedIn && 'border-[var(--warn-border)]',
                  acc.current && 'ring-1 ring-[var(--brand)]/50',
                )}
              >
                {/* Card Top */}
                <div className="flex items-start justify-between gap-3">
                  <div className="flex min-w-0 items-center gap-3">
                    <span className="flex size-10 shrink-0 items-center justify-center rounded-2xl bg-[var(--subtle)] text-sm font-bold text-[var(--ink)]">
                      {acc.label.slice(0, 1)}
                    </span>
                    <div className="min-w-0">
                      <div className="flex flex-wrap items-center gap-1.5">
                        <span className="truncate text-sm font-semibold text-[var(--ink)]">
                          {acc.label}
                        </span>
                        {acc.loggedIn ? (
                          <Badge tone="success">已登录</Badge>
                        ) : (
                          <Badge tone="danger">需重新登录</Badge>
                        )}
                        {acc.current && <Badge tone="info">当前</Badge>}
                        {!acc.enabled && <Badge tone="neutral">已停用</Badge>}
                      </div>
                      <div className="font-mono-num mt-0.5 truncate text-xs text-[var(--muted)]">
                        {acc.username} · {acc.school || '—'}
                      </div>
                    </div>
                  </div>
                </div>

                {/* 2x2 Health Sub-Grid (Qjrxy-main inspired) */}
                <div className="mt-4 grid grid-cols-2 gap-2.5 text-xs">
                  <div className="rounded-xl border border-[var(--border)] bg-[var(--subtle)]/45 p-2.5">
                    <div className="flex items-center gap-1 text-[11px] text-[var(--muted)]">
                      <Cpu className="size-3" />
                      设备指纹 (cpuModel)
                    </div>
                    <div className="font-mono-num mt-1 truncate font-medium text-[var(--ink)]">
                      {acc.cpuModel || 'arm64-v8a'}
                    </div>
                    <button
                      type="button"
                      onClick={() => navigate('/settings?tab=device')}
                      className="mt-0.5 cursor-pointer text-[10px] text-[var(--brand-text)] hover:underline"
                    >
                      {acc.model ? `机型 ${acc.model}` : '去配置机型 →'}
                    </button>
                  </div>

                  <div className="rounded-xl border border-[var(--border)] bg-[var(--subtle)]/45 p-2.5">
                    <div className="flex items-center gap-1 text-[11px] text-[var(--muted)]">
                      <KeyRound className="size-3" />
                      凭据状态
                    </div>
                    <div className="mt-1 font-medium text-[var(--ink)]">
                      {acc.hasPassword ? '已加密保存密码' : '未保存密码'}
                    </div>
                    <div className="mt-0.5 text-[10px] text-[var(--muted)]">
                      {acc.hasPassword ? '支持一键自动重登' : '失效后需重新添加'}
                    </div>
                  </div>

                  <div className="rounded-xl border border-[var(--border)] bg-[var(--subtle)]/45 p-2.5">
                    <div className="flex items-center gap-1 text-[11px] text-[var(--muted)]">
                      <Clock className="size-3" />
                      静默冷却
                    </div>
                    <div
                      className={cn(
                        'font-mono-num mt-1 font-medium',
                        cooling ? 'text-[var(--warn-text)]' : 'text-[var(--brand-text)]',
                      )}
                    >
                      {cooling
                        ? `剩 ${Math.floor((acc.cooldownLeftSec ?? 0) / 60)}m ${(acc.cooldownLeftSec ?? 0) % 60}s`
                        : '窗口就绪'}
                    </div>
                  </div>

                  <div className="rounded-xl border border-[var(--border)] bg-[var(--subtle)]/45 p-2.5">
                    <div className="flex items-center gap-1 text-[11px] text-[var(--muted)]">
                      <CheckCircle2 className="size-3" />
                      最近登录
                    </div>
                    <div className="font-mono-num mt-1 truncate font-medium text-[var(--ink)]">
                      {formatDateTime(acc.lastLoginMs)}
                    </div>
                  </div>
                </div>

                {/* Live Today & Semester Progress (no account switch needed) */}
                {acc.loggedIn && <AccountProgressStrip accountId={acc.id} />}

                {/* Action Row */}
                <div className="mt-4 flex flex-wrap items-center gap-1.5 border-t border-[var(--border)] pt-3">
                  {!acc.current && (
                    <Button
                      variant="primary"
                      size="sm"
                      disabled={isBusy}
                      onClick={() =>
                        void runAction(acc.id, async () => {
                          await api.switchAccount(acc.id);
                          toast.push(`已切换到 ${acc.label}`, 'success');
                        })
                      }
                    >
                      设为当前
                    </Button>
                  )}
                  <Button
                    variant="outline"
                    size="sm"
                    disabled={isBusy || !acc.hasPassword}
                    loading={isBusy}
                    onClick={() =>
                      void runAction(acc.id, async () => {
                        const r = await api.loginAccount(acc.id);
                        toast.push(`重登成功：${r.name || r.uid}`, 'success');
                      })
                    }
                  >
                    <LogIn className="size-3.5" />
                    重登
                  </Button>
                  <Button
                    variant="outline"
                    size="sm"
                    disabled={isBusy || !acc.loggedIn}
                    onClick={() =>
                      void runAction(acc.id, async () => {
                        const r = await api.logoutAccount(acc.id);
                        toast.push(
                          r.remoteLogout
                            ? '已退出登录（密码保留）'
                            : '本地已退出，服务端未确认，请半小时后再登',
                          r.remoteLogout ? 'info' : 'warn',
                        );
                      })
                    }
                  >
                    <LogOut className="size-3.5" />
                    退出
                  </Button>
                  <Button
                    variant="ghost"
                    size="sm"
                    disabled={isBusy}
                    onClick={() =>
                      void runAction(acc.id, async () => {
                        const r = await api.toggleAccount(acc.id);
                        toast.push(r.enabled ? '已启用参与批量' : '已停用', 'info');
                      })
                    }
                  >
                    <Power className="size-3.5" />
                    {acc.enabled ? '停用' : '启用'}
                  </Button>
                  <Button
                    variant="ghost"
                    size="sm"
                    className="ml-auto text-[var(--danger-text)] hover:bg-[var(--danger-soft)]"
                    disabled={isBusy}
                    onClick={() => setDelTarget({ acc })}
                  >
                    <Trash2 className="size-3.5" />
                    删除
                  </Button>
                </div>
              </Card>
            );
          })}
        </div>
      )}

      {/* Add Account Modal */}
      <Modal
        open={addOpen}
        onClose={() => {
          setAddOpen(false);
          setAddError(null);
        }}
        title="添加账号"
        description="登录时自动本地求解极验滑块，并为该手机号分配独立设备指纹。"
      >
        <form onSubmit={(e) => void handleAdd(e)} className="space-y-3.5">
          {addError && (
            <div className="rounded-xl border border-[var(--danger-border)] bg-[var(--danger-soft)] px-3 py-2 text-xs leading-relaxed whitespace-pre-wrap text-[var(--danger-text)]">
              {addError}
            </div>
          )}
          <div>
            <label className="mb-1 block text-xs font-medium text-[var(--muted)]">手机号</label>
            <input
              type="tel"
              value={newUser}
              onChange={(e) => setNewUser(e.target.value)}
              placeholder="请输入手机号"
              required
              className="h-9 w-full rounded-xl border border-[var(--border)] bg-[var(--subtle)]/50 px-3 text-sm text-[var(--ink)] focus:border-[var(--brand)] focus:outline-none"
            />
          </div>
          <div>
            <label className="mb-1 block text-xs font-medium text-[var(--muted)]">密码</label>
            <input
              type="password"
              value={newPass}
              onChange={(e) => setNewPass(e.target.value)}
              placeholder="请输入密码"
              required
              className="h-9 w-full rounded-xl border border-[var(--border)] bg-[var(--subtle)]/50 px-3 text-sm text-[var(--ink)] focus:border-[var(--brand)] focus:outline-none"
            />
          </div>
          <div className="flex justify-end gap-2 pt-2">
            <Button variant="outline" size="sm" onClick={() => setAddOpen(false)}>
              取消
            </Button>
            <Button type="submit" variant="primary" size="sm" loading={addBusy}>
              登录并保存
            </Button>
          </div>
        </form>
      </Modal>

      {/* Safe Delete Modal */}
      <Modal
        open={delTarget !== null}
        onClose={() => setDelTarget(null)}
        title={delTarget?.forceWarning ? '服务端未确认退出' : '删除账号'}
        description={
          delTarget?.forceWarning
            ? delTarget.forceWarning
            : '将先通知服务端注销会话再删除本地凭据，避免下次登录触发 10121 锁号一小时。'
        }
      >
        <div className="flex justify-end gap-2 pt-2">
          <Button variant="outline" size="sm" onClick={() => setDelTarget(null)}>
            取消
          </Button>
          <Button
            variant="danger"
            size="sm"
            loading={delBusy}
            onClick={() => void handleConfirmDelete(Boolean(delTarget?.forceWarning))}
          >
            {delTarget?.forceWarning ? '仍要强制删除' : '确认退出并删除'}
          </Button>
        </div>
      </Modal>

      {/* Batch Run Modal */}
      <Modal
        open={batchOpen}
        onClose={() => setBatchOpen(false)}
        title="多账号批量刷跑"
        description="对所有「已启用且已登录」的账号依次执行提交，账号间自动间隔 8 秒防高频。"
      >
        <form onSubmit={(e) => void handleBatchSubmit(e)} className="space-y-3">
          <div className="grid grid-cols-2 gap-3">
            <div>
              <label className="mb-1 block text-xs text-[var(--muted)]">距离 (km)</label>
              <input
                type="number"
                step="0.1"
                min="0.5"
                max="21"
                value={batchDist}
                onChange={(e) => setBatchDist(e.target.value)}
                className="h-9 w-full rounded-xl border border-[var(--border)] bg-[var(--subtle)]/50 px-3 text-sm"
              />
            </div>
            <div>
              <label className="mb-1 block text-xs text-[var(--muted)]">时长 (分钟)</label>
              <input
                type="number"
                step="0.5"
                min="3"
                max="120"
                value={batchDur}
                onChange={(e) => setBatchDur(e.target.value)}
                className="h-9 w-full rounded-xl border border-[var(--border)] bg-[var(--subtle)]/50 px-3 text-sm"
              />
            </div>
          </div>
          <div>
            <label className="mb-1 block text-xs text-[var(--muted)]">跑法</label>
            <select
              value={batchSport}
              onChange={(e) => setBatchSport(e.target.value)}
              className="h-9 w-full rounded-xl border border-[var(--border)] bg-[var(--subtle)]/50 px-3 text-sm"
            >
              <option value="1">记分跑（校园跑）</option>
              <option value="4">户外跑（自由跑）</option>
            </select>
          </div>
          <div className="grid grid-cols-2 gap-3">
            <div>
              <label className="mb-1 block text-xs text-[var(--muted)]">
                锚点纬度（可选 GCJ-02）
              </label>
              <input
                type="number"
                step="0.000001"
                placeholder="留空=自动取围栏"
                value={batchLat}
                onChange={(e) => setBatchLat(e.target.value)}
                className="h-9 w-full rounded-xl border border-[var(--border)] bg-[var(--subtle)]/50 px-3 text-sm"
              />
            </div>
            <div>
              <label className="mb-1 block text-xs text-[var(--muted)]">
                锚点经度（可选 GCJ-02）
              </label>
              <input
                type="number"
                step="0.000001"
                placeholder="留空=自动取围栏"
                value={batchLng}
                onChange={(e) => setBatchLng(e.target.value)}
                className="h-9 w-full rounded-xl border border-[var(--border)] bg-[var(--subtle)]/50 px-3 text-sm"
              />
            </div>
          </div>
          {batchResult && (
            <div className="rounded-xl border border-[var(--border)] bg-[var(--subtle)]/60 p-3 text-xs">
              <div className="font-semibold text-[var(--ink)]">
                完成：{batchResult.submitted} / {batchResult.total} 已提交
              </div>
              <pre className="font-mono-num mt-1.5 max-h-40 overflow-y-auto whitespace-pre-wrap text-[11px] text-[var(--muted)]">
                {batchResult.results
                  .map((r) =>
                    r.ok && r.submitted
                      ? `✓ ${r.id} → rrid #${r.recordId ?? '—'}`
                      : r.ok
                        ? `· ${r.id} 未提交`
                        : `✗ ${r.id} → ${r.error || '失败'}`,
                  )
                  .join('\n')}
              </pre>
            </div>
          )}
          <div className="flex justify-end gap-2 pt-2">
            <Button variant="outline" size="sm" onClick={() => setBatchOpen(false)}>
              关闭
            </Button>
            <Button type="submit" variant="danger" size="sm" loading={batchBusy}>
              确认批量提交
            </Button>
          </div>
        </form>
      </Modal>
    </div>
  );
}

function AccountProgressStrip({ accountId }: { accountId: string }) {
  const { data, isFetching, isError, error, refetch } = useQuery({
    queryKey: ['account-summary', accountId],
    queryFn: () => api.accountSummary(accountId),
    staleTime: 90_000,
    retry: false,
  });

  if (isFetching && !data) {
    return (
      <div className="mt-3 flex items-center gap-2 rounded-xl border border-[var(--border)] bg-[var(--subtle)]/35 px-3 py-2 text-[11px] text-[var(--muted)]">
        <Activity className="size-3.5 animate-pulse text-[var(--brand)]" />
        <span>正在拉取今日里程与学期进度…</span>
      </div>
    );
  }

  if (isError || !data) {
    return (
      <div className="mt-3 flex items-center justify-between gap-2 rounded-xl border border-[var(--border)] bg-[var(--subtle)]/35 px-3 py-2 text-[11px] text-[var(--muted)]">
        <span className="truncate">
          进度暂未获取{error instanceof Error ? `：${error.message}` : ''}
        </span>
        <button
          type="button"
          onClick={() => void refetch()}
          className="shrink-0 cursor-pointer text-[var(--brand-text)] hover:underline"
        >
          重试
        </button>
      </div>
    );
  }

  const sem = data.semester;
  let progressLabel = '—';
  let pct: number | null = null;
  if (sem) {
    if (sem.targetDis > 0) {
      const doneKm = sem.validDis / 1000;
      const goalKm = sem.targetDis / 1000;
      pct = Math.min(100, Math.max(0, (sem.validDis / sem.targetDis) * 100));
      progressLabel = `${doneKm.toFixed(2)} / ${goalKm.toFixed(0)} km`;
    } else if ((sem.targetCount ?? 0) > 0) {
      const done = sem.validCount ?? 0;
      const goal = sem.targetCount ?? 0;
      pct = Math.min(100, Math.max(0, (done / goal) * 100));
      progressLabel = `${done} / ${goal} 次`;
    } else if (sem.validCount !== undefined) {
      progressLabel = `${sem.validCount} 次有效${sem.totalCount !== undefined ? `（共 ${sem.totalCount} 次）` : ''}`;
    } else if (sem.validDis > 0) {
      progressLabel = `${(sem.validDis / 1000).toFixed(2)} km`;
    }
  }

  const todayText =
    data.todayKm !== undefined
      ? `${data.todayKm.toFixed(2)} km${(data.todayCount ?? 0) > 0 ? ` · ${data.todayCount} 次` : ''}`
      : data.todayError
        ? '查询失败'
        : '—';

  const daysText = sem && sem.daysLeft >= 0 ? `剩 ${sem.daysLeft} 天` : null;

  return (
    <div className="mt-3 rounded-xl border border-[var(--border)] bg-[var(--subtle)]/40 px-3 py-2.5 text-xs">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex items-center gap-3">
          <div>
            <span className="text-[11px] text-[var(--muted)]">今日 </span>
            <span
              className={cn(
                'font-mono-num font-semibold',
                (data.todayKm ?? 0) > 0 ? 'text-[var(--brand-text)]' : 'text-[var(--ink)]',
              )}
            >
              {todayText}
            </span>
          </div>
          <span className="text-[var(--border)]">|</span>
          <div>
            <span className="text-[11px] text-[var(--muted)]">学期 </span>
            <span className="font-mono-num font-semibold text-[var(--ink)]">
              {data.semesterError ? '查询失败' : progressLabel}
            </span>
            {pct !== null && (
              <span className="font-mono-num ml-1 text-[11px] text-[var(--muted)]">
                ({pct.toFixed(0)}%)
              </span>
            )}
          </div>
        </div>
        <div className="flex items-center gap-2 text-[11px] text-[var(--muted)]">
          {daysText && <span className="font-mono-num">{daysText}</span>}
          <button
            type="button"
            title="刷新该账号进度"
            onClick={() => void refetch()}
            disabled={isFetching}
            className="cursor-pointer rounded p-0.5 text-[var(--muted)] transition-colors hover:text-[var(--ink)] disabled:opacity-50"
          >
            <RefreshCw className={cn('size-3', isFetching && 'animate-spin')} />
          </button>
        </div>
      </div>
      {pct !== null && (
        <div className="mt-2 h-1.5 w-full overflow-hidden rounded-full bg-[var(--border)]/70">
          <div
            className="h-full rounded-full bg-[var(--brand)] transition-all"
            style={{ width: `${pct}%` }}
          />
        </div>
      )}
    </div>
  );
}
