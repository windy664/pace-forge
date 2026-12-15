import { useQueryClient } from '@tanstack/react-query';
import { Activity, KeyRound, Lock, LogIn, UserCheck } from 'lucide-react';
import { type FormEvent, useEffect, useState } from 'react';
import { useNavigate } from 'react-router-dom';
import { ApiError, api, getConsoleToken, setConsoleToken } from '@/api/client';
import type { AccountItem } from '@/api/types';
import { Button, Card, useToast } from '@/components/ui';

export function LoginPage() {
  const navigate = useNavigate();
  const queryClient = useQueryClient();
  const toast = useToast();

  const [needConsoleToken, setNeedConsoleToken] = useState(false);
  const [tokenInput, setTokenInput] = useState('');
  const [tokenError, setTokenError] = useState('');
  const [unlocking, setUnlocking] = useState(false);

  const [savedAccounts, setSavedAccounts] = useState<AccountItem[]>([]);
  const [showManualForm, setShowManualForm] = useState(false);
  const [username, setUsername] = useState('');
  const [password, setPassword] = useState('');
  const [busyId, setBusyId] = useState<string | null>(null);
  const [submitting, setSubmitting] = useState(false);
  const [errorMsg, setErrorMsg] = useState('');
  const [version, setVersion] = useState('');

  const bootstrap = async (candidateToken?: string) => {
    try {
      const h = await api.health();
      if (h?.version) setVersion(h.version);
    } catch {
      // ignore
    }

    try {
      await api.me(candidateToken);
      if (candidateToken) setConsoleToken(candidateToken);
      navigate('/', { replace: true });
      return;
    } catch (err) {
      if (err instanceof ApiError && err.status === 401 && err.kind === 'console_auth') {
        setNeedConsoleToken(true);
        if (candidateToken || getConsoleToken()) {
          setTokenError('控制台口令不正确，请重试');
        }
        setConsoleToken('');
        return;
      }
      // 已通过控制台鉴权，但尚未登录运动账号
      if (candidateToken) setConsoleToken(candidateToken);
      setNeedConsoleToken(false);
    }

    try {
      const acc = await api.accounts();
      const usable = (acc.accounts || []).filter((a) => a.hasPassword);
      setSavedAccounts(usable);
      if (usable.length === 0) setShowManualForm(true);
    } catch (err) {
      if (err instanceof ApiError && err.status === 401 && err.kind === 'console_auth') {
        setNeedConsoleToken(true);
      } else {
        setShowManualForm(true);
      }
    }
  };

  useEffect(() => {
    void bootstrap();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const handleUnlock = async (e: FormEvent) => {
    e.preventDefault();
    if (!tokenInput || unlocking) return;
    setUnlocking(true);
    setTokenError('');
    try {
      await bootstrap(tokenInput);
      setTokenInput('');
    } finally {
      setUnlocking(false);
    }
  };

  const handleQuickLogin = async (acc: AccountItem) => {
    if (busyId) return;
    setBusyId(acc.id);
    setErrorMsg('');
    try {
      await api.loginAccount(acc.id);
      await queryClient.invalidateQueries();
      toast.push(`欢迎回来，${acc.label}`, 'success');
      navigate('/', { replace: true });
    } catch (err) {
      setErrorMsg(err instanceof Error ? err.message : '登录失败');
    } finally {
      setBusyId(null);
    }
  };

  const handleManualLogin = async (e: FormEvent) => {
    e.preventDefault();
    if (!username.trim() || !password) {
      setErrorMsg('手机号和密码都需要填写');
      return;
    }
    setSubmitting(true);
    setErrorMsg('');
    try {
      await api.login(username.trim(), password);
      setPassword('');
      await queryClient.invalidateQueries();
      toast.push('登录成功，凭据已安全保存', 'success');
      navigate('/', { replace: true });
    } catch (err) {
      setErrorMsg(err instanceof Error ? err.message : '登录失败');
    } finally {
      setSubmitting(false);
    }
  };

  return (
    <div className="flex min-h-full flex-col items-center justify-center bg-[var(--canvas)] p-4">
      <Card className="w-full max-w-md p-6 sm:p-8">
        <div className="flex items-center gap-3">
          <span className="flex size-11 items-center justify-center rounded-2xl bg-[var(--primary)] text-[var(--primary-fg)]">
            <Activity className="size-6" />
          </span>
          <div>
            <h1 className="text-lg font-bold tracking-tight text-[var(--ink)]">pace-forge</h1>
            <p className="text-xs text-[var(--muted)]">
              {needConsoleToken ? '输入控制台口令以解锁访问' : '登录运动世界校园账号'}
            </p>
          </div>
        </div>

        {needConsoleToken ? (
          <form onSubmit={(e) => void handleUnlock(e)} className="mt-6 space-y-4">
            <div>
              <label className="mb-1.5 block text-xs font-medium text-[var(--muted)]">
                控制台口令（PACE_FORGE_TOKEN）
              </label>
              <div className="relative">
                <Lock className="pointer-events-none absolute top-1/2 left-3 size-4 -translate-y-1/2 text-[var(--muted)]" />
                <input
                  type="password"
                  value={tokenInput}
                  onChange={(e) => setTokenInput(e.target.value)}
                  placeholder="请输入访问口令"
                  autoFocus
                  required
                  className="h-10 w-full rounded-xl border border-[var(--border)] bg-[var(--subtle)]/50 pr-3 pl-9 text-sm text-[var(--ink)] focus:border-[var(--brand)] focus:bg-[var(--surface)] focus:outline-none"
                />
              </div>
            </div>
            {tokenError && (
              <div className="rounded-xl border border-[var(--danger-border)] bg-[var(--danger-soft)] px-3 py-2 text-xs text-[var(--danger-text)]">
                {tokenError}
              </div>
            )}
            <Button type="submit" variant="primary" className="h-10 w-full" loading={unlocking}>
              <KeyRound className="size-4" />
              解锁控制台
            </Button>
          </form>
        ) : savedAccounts.length > 0 && !showManualForm ? (
          <div className="mt-6 space-y-3">
            <p className="text-xs text-[var(--muted)]">
              本地账号库已有 {savedAccounts.length} 个已保存凭据的账号，点一下直接重登：
            </p>
            <div className="space-y-2">
              {savedAccounts.map((acc) => (
                <button
                  key={acc.id}
                  type="button"
                  disabled={busyId !== null}
                  onClick={() => void handleQuickLogin(acc)}
                  className="flex w-full cursor-pointer items-center justify-between rounded-xl border border-[var(--border)] bg-[var(--subtle)]/40 px-3.5 py-3 text-left transition-colors hover:border-[var(--border-strong)] hover:bg-[var(--subtle)] disabled:opacity-50"
                >
                  <div className="min-w-0">
                    <div className="truncate text-sm font-semibold text-[var(--ink)]">
                      {acc.label}
                    </div>
                    <div className="font-mono-num truncate text-xs text-[var(--muted)]">
                      {acc.username} · {acc.school || '—'}
                    </div>
                  </div>
                  <span className="inline-flex items-center gap-1 text-xs font-medium text-[var(--brand-text)]">
                    <UserCheck className="size-3.5" />
                    {busyId === acc.id ? '登录中…' : '登录'}
                  </span>
                </button>
              ))}
            </div>
            {errorMsg && (
              <div className="rounded-xl border border-[var(--danger-border)] bg-[var(--danger-soft)] px-3 py-2 text-xs text-[var(--danger-text)]">
                {errorMsg}
              </div>
            )}
            <Button
              variant="outline"
              className="w-full"
              onClick={() => {
                setErrorMsg('');
                setShowManualForm(true);
              }}
            >
              使用其他账号登录
            </Button>
          </div>
        ) : (
          <form onSubmit={(e) => void handleManualLogin(e)} className="mt-6 space-y-4">
            <div>
              <label className="mb-1.5 block text-xs font-medium text-[var(--muted)]">手机号</label>
              <input
                type="tel"
                value={username}
                onChange={(e) => setUsername(e.target.value)}
                placeholder="请输入运动世界校园手机号"
                autoComplete="username"
                className="h-10 w-full rounded-xl border border-[var(--border)] bg-[var(--subtle)]/50 px-3 text-sm text-[var(--ink)] focus:border-[var(--brand)] focus:bg-[var(--surface)] focus:outline-none"
              />
            </div>
            <div>
              <label className="mb-1.5 block text-xs font-medium text-[var(--muted)]">密码</label>
              <input
                type="password"
                value={password}
                onChange={(e) => setPassword(e.target.value)}
                placeholder="请输入密码（本地 AES 加密保存）"
                autoComplete="current-password"
                className="h-10 w-full rounded-xl border border-[var(--border)] bg-[var(--subtle)]/50 px-3 text-sm text-[var(--ink)] focus:border-[var(--brand)] focus:bg-[var(--surface)] focus:outline-none"
              />
            </div>
            {errorMsg && (
              <div className="rounded-xl border border-[var(--danger-border)] bg-[var(--danger-soft)] px-3 py-2 text-xs whitespace-pre-wrap text-[var(--danger-text)]">
                {errorMsg}
              </div>
            )}
            <Button type="submit" variant="primary" className="h-10 w-full" loading={submitting}>
              <LogIn className="size-4" />
              登录并进入控制台
            </Button>
            {savedAccounts.length > 0 && (
              <Button
                variant="ghost"
                className="w-full"
                onClick={() => {
                  setErrorMsg('');
                  setShowManualForm(false);
                }}
              >
                返回已有账号选择
              </Button>
            )}
          </form>
        )}

        <div className="font-mono-num mt-6 flex items-center justify-between border-t border-[var(--border)] pt-3 text-[11px] text-[var(--muted)]">
          <span>{version ? `v${version} · 本地控制台` : '本地控制台'}</span>
          <span>极验 v4 全本地求解</span>
        </div>
      </Card>
    </div>
  );
}
