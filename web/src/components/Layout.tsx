import { useQuery, useQueryClient } from '@tanstack/react-query';
import {
  Activity,
  CalendarClock,
  ChevronDown,
  Globe,
  House,
  LogOut,
  Menu,
  Moon,
  PanelLeftClose,
  PanelLeftOpen,
  Plus,
  RefreshCw,
  Route as RouteIcon,
  ScrollText,
  Search,
  Settings2,
  Sun,
  Users,
  X,
} from 'lucide-react';
import { useEffect, useMemo, useState } from 'react';
import { Link, Outlet, useLocation, useNavigate } from 'react-router-dom';
import { api } from '@/api/client';
import type { AccountItem } from '@/api/types';
import { Button, cn, useToast } from '@/components/ui';
import { useTheme } from '@/lib/theme';
import { formatCooldown, useLiveCooldown } from '@/lib/useCooldown';

const NAV = [
  { key: 'dashboard', to: '/', label: '监控总览', icon: House },
  { key: 'run', to: '/run', label: '刷跑中心', icon: RouteIcon },
  { key: 'accounts', to: '/accounts', label: '账号管理', icon: Users },
  { key: 'audit', to: '/audit', label: '记录与审计', icon: ScrollText },
  { key: 'schedule', to: '/schedule', label: '定时任务', icon: CalendarClock },
];

function accountHealthRank(a: AccountItem): number {
  if (!a.loggedIn) return 0;
  if (!a.enabled) return 1;
  if ((a.cooldownLeftSec ?? 0) > 0) return 2;
  return 3;
}

export function Layout() {
  const location = useLocation();
  const navigate = useNavigate();
  const queryClient = useQueryClient();
  const toast = useToast();
  const { resolved, setMode } = useTheme();

  const [collapsed, setCollapsed] = useState(false);
  const [mobileOpen, setMobileOpen] = useState(false);
  const [sublistOpen, setSublistOpen] = useState(true);
  const [search, setSearch] = useState('');
  const [switchingId, setSwitchingId] = useState<string | null>(null);
  const [refreshing, setRefreshing] = useState(false);

  const { data: overview } = useQuery({
    queryKey: ['overview'],
    queryFn: api.overview,
    refetchInterval: 30_000,
  });

  const { data: accountsData } = useQuery({
    queryKey: ['accounts'],
    queryFn: api.accounts,
    refetchInterval: 30_000,
  });

  const { data: egress } = useQuery({
    queryKey: ['egress-ip'],
    queryFn: api.egressIp,
    staleTime: 60_000,
  });

  const accounts = accountsData?.accounts ?? [];
  const filteredAccounts = useMemo(() => {
    const sorted = [...accounts].sort((a, b) => accountHealthRank(a) - accountHealthRank(b));
    const q = search.trim().toLowerCase();
    if (!q) return sorted;
    return sorted.filter(
      (a) =>
        a.label.toLowerCase().includes(q) ||
        a.username.toLowerCase().includes(q) ||
        a.school.toLowerCase().includes(q),
    );
  }, [accounts, search]);

  useEffect(() => {
    setMobileOpen(false);
  }, [location.pathname]);

  const isActive = (to: string) =>
    to === '/'
      ? location.pathname === '/'
      : location.pathname === to || location.pathname.startsWith(`${to}/`);

  const handleQuickSwitch = async (acc: AccountItem) => {
    if (acc.current || switchingId) return;
    setSwitchingId(acc.id);
    try {
      await api.switchAccount(acc.id);
      await queryClient.invalidateQueries();
      toast.push(`已切换至 ${acc.label}`, 'success');
    } catch (err) {
      toast.push(err instanceof Error ? err.message : '切换失败', 'error');
    } finally {
      setSwitchingId(null);
    }
  };

  const handleLogout = async () => {
    try {
      const r = await api.logout();
      await queryClient.invalidateQueries();
      if (!r.remoteLogout) {
        toast.push('本地已退出，但服务端未确认注销，半小时内请勿重复登录以防触发 10121', 'warn');
      } else {
        toast.push('已安全退出当前账号', 'success');
      }
      navigate('/login', { replace: true });
    } catch (err) {
      toast.push(err instanceof Error ? err.message : '退出失败', 'error');
    }
  };

  const handleGlobalRefresh = async () => {
    setRefreshing(true);
    try {
      await queryClient.invalidateQueries();
      toast.push('数据已刷新', 'info');
    } finally {
      window.setTimeout(() => setRefreshing(false), 400);
    }
  };

  const cooldown = useLiveCooldown(overview?.current?.cooldownLeftSec ?? 0, () => {
    toast.push('静默冷却已结束，当前账号可以提交新记录', 'success');
    void queryClient.invalidateQueries({ queryKey: ['overview'] });
  });

  const sidebarContent = (isCompact: boolean) => (
    <div className="flex h-full flex-col">
      {/* Brand */}
      <div className="flex h-16 shrink-0 items-center justify-between px-3">
        <Link to="/" className="flex items-center gap-2.5 overflow-hidden">
          <span className="flex size-9 shrink-0 items-center justify-center rounded-xl bg-[var(--primary)] text-[var(--primary-fg)]">
            <Activity className="size-5" />
          </span>
          {!isCompact && (
            <div className="min-w-0 leading-tight">
              <div className="truncate text-[15px] font-bold tracking-tight text-[var(--ink)]">
                pace-forge
              </div>
              <div className="truncate text-[11px] font-medium text-[var(--muted)]">运动控制台</div>
            </div>
          )}
        </Link>
        {mobileOpen && (
          <Button
            variant="ghost"
            size="icon"
            className="lg:hidden"
            onClick={() => setMobileOpen(false)}
            aria-label="关闭菜单"
          >
            <X className="size-4" />
          </Button>
        )}
      </div>

      {/* Navigation */}
      <div className="thin-scrollbar flex-1 overflow-y-auto px-2.5 py-2">
        {!isCompact && (
          <div className="px-2 pb-1.5 text-[10px] font-semibold tracking-wider text-[var(--muted)] uppercase">
            Navigation
          </div>
        )}
        <nav className="space-y-1">
          {NAV.map((item) => {
            const Icon = item.icon;
            const active = isActive(item.to);
            const isAccounts = item.key === 'accounts';
            return (
              <div key={item.key}>
                <div className="relative flex items-center">
                  <Link
                    to={item.to}
                    title={isCompact ? item.label : undefined}
                    className={cn(
                      'flex w-full items-center gap-2.5 rounded-xl px-2.5 py-2 text-[13px] font-medium transition-colors',
                      isCompact && 'justify-center px-0',
                      isAccounts && !isCompact && 'pr-8',
                      active
                        ? 'border border-[var(--border)] bg-[var(--surface)] text-[var(--ink)] shadow-xs'
                        : 'border border-transparent text-[var(--muted)] hover:bg-[var(--subtle)] hover:text-[var(--ink)]',
                    )}
                  >
                    <Icon className="size-4 shrink-0" />
                    {!isCompact && <span className="flex-1 truncate">{item.label}</span>}
                    {!isCompact && isAccounts && accounts.length > 0 && (
                      <span className="font-mono-num rounded-md bg-[var(--subtle)] px-1.5 py-0.5 text-[10px] text-[var(--muted)]">
                        {accounts.length}
                      </span>
                    )}
                  </Link>
                  {!isCompact && isAccounts && accounts.length > 0 && (
                    <button
                      type="button"
                      onClick={() => setSublistOpen((v) => !v)}
                      aria-label={sublistOpen ? '折叠账号列表' : '展开账号列表'}
                      className="absolute right-1.5 flex size-6 cursor-pointer items-center justify-center rounded-lg text-[var(--muted)] hover:bg-[var(--subtle)] hover:text-[var(--ink)]"
                    >
                      <ChevronDown
                        className={cn(
                          'size-3.5 transition-transform',
                          !sublistOpen && '-rotate-90',
                        )}
                      />
                    </button>
                  )}
                </div>

                {/* 账号快捷子列表（参考 Qjrxy-main） */}
                {!isCompact && isAccounts && sublistOpen && accounts.length > 0 && (
                  <div className="mt-1.5 pl-3">
                    <div className="relative mb-1.5">
                      <Search className="pointer-events-none absolute top-1/2 left-2 size-3 -translate-y-1/2 text-[var(--muted)]" />
                      <input
                        value={search}
                        onChange={(e) => setSearch(e.target.value)}
                        placeholder="快搜账号..."
                        aria-label="快搜账号"
                        className="w-full rounded-lg border border-[var(--border)] bg-[var(--surface)]/80 py-1 pr-2 pl-6 text-[11px] text-[var(--ink)] placeholder:text-[var(--muted)] focus:border-[var(--border-strong)] focus:outline-none"
                      />
                    </div>
                    <div className="thin-scrollbar max-h-48 space-y-0.5 overflow-y-auto pr-0.5">
                      {filteredAccounts.length === 0 ? (
                        <div className="px-2 py-1.5 text-[11px] text-[var(--muted)]">
                          无匹配账号
                        </div>
                      ) : (
                        filteredAccounts.map((acc) => {
                          const dot = !acc.loggedIn
                            ? 'bg-[var(--danger)]'
                            : !acc.enabled
                              ? 'bg-[var(--muted)]'
                              : (acc.cooldownLeftSec ?? 0) > 0
                                ? 'bg-[var(--warn)]'
                                : 'bg-[var(--brand)]';
                          return (
                            <button
                              key={acc.id}
                              type="button"
                              disabled={switchingId === acc.id}
                              onClick={() => void handleQuickSwitch(acc)}
                              title={`${acc.label} (${acc.username}) · ${acc.school || '未知学校'}`}
                              className={cn(
                                'flex w-full cursor-pointer items-center justify-between gap-2 rounded-lg px-2 py-1.5 text-left text-xs transition-colors',
                                acc.current
                                  ? 'bg-[var(--surface)] font-semibold text-[var(--ink)] shadow-2xs'
                                  : 'text-[var(--muted)] hover:bg-[var(--subtle)] hover:text-[var(--ink)]',
                              )}
                            >
                              <span className="flex min-w-0 items-center gap-2">
                                <span className={cn('size-1.5 shrink-0 rounded-full', dot)} />
                                <span className="truncate">{acc.label}</span>
                              </span>
                              {!acc.loggedIn && (
                                <span className="shrink-0 rounded bg-[var(--danger-soft)] px-1 text-[9px] font-medium text-[var(--danger-text)]">
                                  重登
                                </span>
                              )}
                            </button>
                          );
                        })
                      )}
                    </div>
                  </div>
                )}
              </div>
            );
          })}
        </nav>

        <div className="my-3 border-t border-[var(--border)]" />

        <Link
          to="/settings"
          title={isCompact ? '系统设置' : undefined}
          className={cn(
            'flex w-full items-center gap-2.5 rounded-xl px-2.5 py-2 text-[13px] font-medium transition-colors',
            isCompact && 'justify-center px-0',
            isActive('/settings')
              ? 'border border-[var(--border)] bg-[var(--surface)] text-[var(--ink)] shadow-xs'
              : 'border border-transparent text-[var(--muted)] hover:bg-[var(--subtle)] hover:text-[var(--ink)]',
          )}
        >
          <Settings2 className="size-4 shrink-0" />
          {!isCompact && <span>系统设置</span>}
        </Link>
      </div>

      {/* Footer: Runtime Card + Active Account */}
      <div className="shrink-0 space-y-2 border-t border-[var(--border)] p-2.5">
        {!isCompact ? (
          <div className="rounded-xl border border-[var(--border)] bg-[var(--surface)] p-3 shadow-2xs">
            <div className="flex items-center justify-between">
              <span className="text-[10px] font-bold tracking-wider text-[var(--muted)] uppercase">
                Runtime Guard
              </span>
              <span
                className={cn(
                  'size-2 rounded-full',
                  cooldown > 0 ? 'bg-[var(--warn)] pulse-dot' : 'bg-[var(--brand)] pulse-dot',
                )}
              />
            </div>
            <div className="font-mono-num mt-1.5 text-[11px] text-[var(--ink)]">
              {cooldown > 0 ? `静默冷却 ${formatCooldown(cooldown)}` : '静默窗口就绪 · 可提交'}
            </div>
            <div className="mt-2 flex items-center justify-between border-t border-[var(--border)] pt-2 text-[11px]">
              <span className="text-[var(--muted)]">出口</span>
              <span className="font-mono-num truncate font-medium text-[var(--ink)]">
                {overview?.proxy ? 'HTTP 代理' : '本机直连'}
              </span>
            </div>
          </div>
        ) : (
          <div
            className="mx-auto flex size-9 items-center justify-center"
            title={cooldown > 0 ? `静默冷却中 (${cooldown}s)` : '运行就绪'}
          >
            <span
              className={cn(
                'size-2.5 rounded-full',
                cooldown > 0 ? 'bg-[var(--warn)] pulse-dot' : 'bg-[var(--brand)] pulse-dot',
              )}
            />
          </div>
        )}

        {!isCompact && (
          <div className="font-mono-num flex items-center justify-between px-1 text-[11px] text-[var(--muted)]">
            <span>{overview?.version ? `v${overview.version}` : 'v—'}</span>
            <span>{overview?.authEnabled ? '口令保护' : '仅限本机'}</span>
          </div>
        )}

        <div
          className={cn(
            'flex items-center gap-2 rounded-xl px-2 py-1.5',
            isCompact && 'justify-center px-0',
          )}
        >
          <span className="flex size-8 shrink-0 items-center justify-center rounded-full bg-[var(--subtle)] text-xs font-semibold text-[var(--ink)]">
            {(overview?.current?.label || '?').slice(0, 1)}
          </span>
          {!isCompact && (
            <>
              <div className="min-w-0 flex-1 leading-tight">
                <div className="truncate text-xs font-semibold text-[var(--ink)]">
                  {overview?.current?.label || '未登录'}
                </div>
                <div className="truncate text-[10px] text-[var(--muted)]">
                  {overview?.current?.school || overview?.current?.username || '点击添加账号'}
                </div>
              </div>
              <Button
                variant="ghost"
                size="icon"
                onClick={() => void handleLogout()}
                title="退出当前账号"
                aria-label="退出当前账号"
              >
                <LogOut className="size-3.5" />
              </Button>
            </>
          )}
        </div>
      </div>
    </div>
  );

  return (
    <div className="flex h-full min-h-0 bg-[var(--canvas)] text-[var(--ink)]">
      {/* Desktop Sidebar */}
      <aside
        className={cn(
          'hidden shrink-0 transition-[width] duration-200 lg:block',
          collapsed ? 'w-[68px]' : 'w-[244px]',
        )}
      >
        {sidebarContent(collapsed)}
      </aside>

      {/* Mobile Drawer */}
      {mobileOpen && (
        <div
          className="fixed inset-0 z-50 bg-black/40 lg:hidden"
          onMouseDown={(e) => {
            if (e.target === e.currentTarget) setMobileOpen(false);
          }}
        >
          <aside className="h-full w-[264px] bg-[var(--canvas)] shadow-2xl">
            {sidebarContent(false)}
          </aside>
        </div>
      )}

      {/* Main White Floating Sheet */}
      <div className="flex min-w-0 flex-1 flex-col lg:py-2 lg:pr-2">
        <div className="flex min-h-0 flex-1 flex-col overflow-hidden border-[var(--border)] bg-[var(--surface)] shadow-[var(--shadow-sheet)] lg:rounded-2xl lg:border">
          {/* TopBar */}
          <header className="flex h-14 shrink-0 items-center justify-between gap-3 border-b border-[var(--border)] bg-[var(--surface)]/85 px-4 backdrop-blur-md sm:px-6">
            <div className="flex min-w-0 items-center gap-2.5">
              <Button
                variant="ghost"
                size="icon"
                className="lg:hidden"
                onClick={() => setMobileOpen(true)}
                aria-label="打开菜单"
              >
                <Menu className="size-4" />
              </Button>
              <Button
                variant="ghost"
                size="icon"
                className="hidden lg:inline-flex"
                onClick={() => setCollapsed((v) => !v)}
                aria-label={collapsed ? '展开侧栏' : '收起侧栏'}
              >
                {collapsed ? (
                  <PanelLeftOpen className="size-4" />
                ) : (
                  <PanelLeftClose className="size-4" />
                )}
              </Button>

              <span className="inline-flex items-center gap-1.5 rounded-full border border-[var(--brand-border)] bg-[var(--brand-soft)] px-2.5 py-1 text-[11px] font-medium whitespace-nowrap text-[var(--brand-text)]">
                <span className="size-1.5 rounded-full bg-[var(--brand)] pulse-dot" />
                <span>协议基线 7.4.21</span>
              </span>

              <span
                className="hidden items-center gap-1.5 rounded-lg bg-[var(--subtle)] px-2.5 py-1 text-[11px] whitespace-nowrap text-[var(--muted)] sm:inline-flex"
                title={
                  egress?.ok
                    ? `公网出口 IP（${egress.source}）${egress.proxy ? ` · ${egress.proxy}` : ''}`
                    : '公网出口探测失败（不影响本地提交）'
                }
              >
                <Globe className="size-3.5 shrink-0" />
                <span className="font-mono-num text-[var(--ink)]">
                  {egress?.ok ? egress.ip : '出口未知'}
                </span>
              </span>
            </div>

            <div className="flex items-center gap-1.5">
              <Button
                variant="outline"
                size="sm"
                onClick={() => void handleGlobalRefresh()}
                disabled={refreshing}
              >
                <RefreshCw className={cn('size-3.5', refreshing && 'animate-spin')} />
                <span className="hidden sm:inline">刷新</span>
              </Button>
              <Button variant="primary" size="sm" onClick={() => navigate('/accounts?create=1')}>
                <Plus className="size-3.5" />
                <span className="hidden sm:inline">添加账号</span>
              </Button>
              <Button
                variant="ghost"
                size="icon"
                onClick={() => setMode(resolved === 'dark' ? 'light' : 'dark')}
                title="切换浅色 / 深色外观"
                aria-label="切换外观"
              >
                {resolved === 'dark' ? <Sun className="size-4" /> : <Moon className="size-4" />}
              </Button>
            </div>
          </header>

          {/* Content Scroll Area */}
          <main className="thin-scrollbar min-h-0 flex-1 overflow-x-hidden overflow-y-auto">
            <div className="mx-auto w-full max-w-6xl p-4 sm:p-6 lg:p-8">
              <Outlet />
            </div>
          </main>
        </div>
      </div>
    </div>
  );
}
