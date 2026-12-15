import { useQuery, useQueryClient } from '@tanstack/react-query';
import {
  AlertTriangle,
  Archive,
  CheckCircle2,
  Cpu,
  Download,
  Globe,
  Info,
  Lock,
  Monitor,
  Palette,
  RefreshCw,
  Search,
  Shield,
  Smartphone,
  Upload,
  Wand2,
  Wifi,
} from 'lucide-react';
import { type ChangeEvent, useEffect, useMemo, useState } from 'react';
import { useSearchParams } from 'react-router-dom';
import { api } from '@/api/client';
import type { BackupExportResponse, BackupImportResponse, NetCheckResponse } from '@/api/types';
import { Badge, Button, Card, cn, Spinner, useToast } from '@/components/ui';
import { type ThemeMode, useTheme } from '@/lib/theme';

type SettingsTab = 'appearance' | 'device' | 'network' | 'backup' | 'security';

export function SettingsPage() {
  const [searchParams, setSearchParams] = useSearchParams();
  const queryClient = useQueryClient();
  const toast = useToast();
  const { mode, setMode } = useTheme();

  const tab = (searchParams.get('tab') as SettingsTab) || 'appearance';
  const setTab = (next: SettingsTab) => setSearchParams({ tab: next }, { replace: true });

  /* ---------- 设备机型 ---------- */
  const [devQuery, setDevQuery] = useState('');
  const [selectedBrand, setSelectedBrand] = useState('');
  const [selectedModel, setSelectedModel] = useState('');
  const [selectedPlatform, setSelectedPlatform] = useState('');
  const [presetBrand, setPresetBrand] = useState('全部');
  const [devSaving, setDevSaving] = useState(false);
  const [devAutoBusy, setDevAutoBusy] = useState(false);

  const {
    data: devMeta,
    isPending: devPending,
    refetch: refetchDev,
  } = useQuery({
    queryKey: ['device-meta'],
    queryFn: () => api.device(),
    enabled: tab === 'device',
  });

  const { data: devBrandRes } = useQuery({
    queryKey: ['device-brand', selectedBrand],
    queryFn: () => api.device({ brand: selectedBrand }),
    enabled: tab === 'device' && Boolean(selectedBrand),
  });

  const { data: devSearchRes } = useQuery({
    queryKey: ['device-search', devQuery],
    queryFn: () => api.device({ q: devQuery.trim() }),
    enabled: tab === 'device' && devQuery.trim().length >= 2,
  });

  const curatedList = devMeta?.curated ?? [];
  const curatedBrands = useMemo(() => {
    const set = new Set<string>();
    for (const item of curatedList) set.add(item.brand);
    return ['全部', ...Array.from(set)];
  }, [curatedList]);

  const filteredCurated = useMemo(() => {
    if (presetBrand === '全部') return curatedList;
    return curatedList.filter((c) => c.brand === presetBrand);
  }, [curatedList, presetBrand]);

  // 检测用户当前选中的型号是否缺少内置芯片映射（防止静默落回 arm64-v8a）
  const pendingModelCode = (selectedModel || devQuery.trim()).trim();
  const pendingNeedsPlatform = useMemo(() => {
    if (!pendingModelCode || selectedPlatform) return false;
    const hitCurated = curatedList.some(
      (c) => c.model.toLowerCase() === pendingModelCode.toLowerCase(),
    );
    if (hitCurated) return false;
    const hitPlatform = (devMeta?.platforms ?? []).some(
      (p) => p.code.toLowerCase() === pendingModelCode.toLowerCase(),
    );
    if (hitPlatform) return false;
    const hitSearch = (devSearchRes?.results ?? []).find((r) => r.model === pendingModelCode);
    if (hitSearch?.hasSoc) return false;
    const hitBrand = (devBrandRes?.results ?? []).find((r) => r.model === pendingModelCode);
    if (hitBrand?.hasSoc) return false;
    return true;
  }, [
    pendingModelCode,
    selectedPlatform,
    curatedList,
    devMeta?.platforms,
    devSearchRes,
    devBrandRes,
  ]);

  const handleSaveDevice = async (clear = false, directModel?: string) => {
    setDevSaving(true);
    try {
      const targetModel = clear
        ? null
        : (directModel ?? (selectedModel || devQuery.trim() || null));
      await api.saveDevice(
        clear
          ? { model: null }
          : {
              model: targetModel,
              platform: directModel ? undefined : selectedPlatform || undefined,
            },
      );
      if (directModel) {
        setSelectedModel(directModel);
        setDevQuery(directModel);
        setSelectedPlatform('');
      }
      await refetchDev();
      await queryClient.invalidateQueries({ queryKey: ['overview'] });
      await queryClient.invalidateQueries({ queryKey: ['accounts'] });
      toast.push(
        clear ? '已恢复默认 ABI（arm64-v8a）' : '整套设备指纹已更新并立即生效（device_id 未变）',
        'success',
      );
    } catch (err) {
      toast.push(err instanceof Error ? err.message : '保存机型失败', 'error');
    } finally {
      setDevSaving(false);
    }
  };

  const handleAutoDevice = async (all = false) => {
    setDevAutoBusy(true);
    try {
      const res = await api.autoDevice({ all, onlyUnbound: true });
      await refetchDev();
      await queryClient.invalidateQueries({ queryKey: ['overview'] });
      await queryClient.invalidateQueries({ queryKey: ['accounts'] });
      if (!all && res.model) {
        setSelectedModel(res.model);
        setDevQuery(res.model);
        setSelectedPlatform('');
      }
      toast.push(res.note || '已自动匹配主流真机', 'success');
    } catch (err) {
      toast.push(err instanceof Error ? err.message : '自动匹配机型失败', 'error');
    } finally {
      setDevAutoBusy(false);
    }
  };

  /* ---------- 网络与出口代理 ---------- */
  const [proxyInput, setProxyInput] = useState('');
  const [proxySaving, setProxySaving] = useState(false);
  const [netChecking, setNetChecking] = useState(false);
  const [netCheckRes, setNetCheckRes] = useState<NetCheckResponse | null>(null);

  const { data: egress, refetch: refetchEgress } = useQuery({
    queryKey: ['egress-ip'],
    queryFn: api.egressIp,
    enabled: tab === 'network',
  });

  const { data: overview } = useQuery({
    queryKey: ['overview'],
    queryFn: api.overview,
  });

  useEffect(() => {
    if (overview?.proxy && !proxyInput) {
      setProxyInput(overview.proxy);
    }
  }, [overview?.proxy, proxyInput]);

  const handleSaveProxy = async (val: string) => {
    setProxySaving(true);
    try {
      const r = await api.saveEgress(val.trim());
      await queryClient.invalidateQueries({ queryKey: ['egress-ip'] });
      await queryClient.invalidateQueries({ queryKey: ['overview'] });
      toast.push(r.note || '出口代理已更新', 'success');
    } catch (err) {
      toast.push(err instanceof Error ? err.message : '保存代理失败', 'error');
    } finally {
      setProxySaving(false);
    }
  };

  const handleNetCheck = async () => {
    setNetChecking(true);
    try {
      const r = await api.netCheck();
      setNetCheckRes(r);
      toast.push('网络链路探测完成', 'info');
    } catch (err) {
      toast.push(err instanceof Error ? err.message : '链路探测失败', 'error');
    } finally {
      setNetChecking(false);
    }
  };

  /* ---------- 硬跑闸门 ---------- */
  const [gatesSaving, setGatesSaving] = useState(false);
  const {
    data: gatesData,
    isPending: gatesPending,
    refetch: refetchGates,
  } = useQuery({
    queryKey: ['gates'],
    queryFn: api.gates,
    enabled: tab === 'security',
  });

  const handleToggleGate = async (patch: {
    ignoreDailyLimit?: boolean;
    ignoreCheatFlag?: boolean;
  }) => {
    setGatesSaving(true);
    try {
      const res = await api.saveGates(patch);
      await refetchGates();
      toast.push(res.note || '硬跑闸门已更新，下一次提交生效', 'success');
    } catch (err) {
      toast.push(err instanceof Error ? err.message : '保存硬跑闸门失败', 'error');
    } finally {
      setGatesSaving(false);
    }
  };

  /* ---------- 防锁号加密备份迁移 ---------- */
  const [expPass, setExpPass] = useState('');
  const [expPass2, setExpPass2] = useState('');
  const [expLoading, setExpLoading] = useState(false);
  const [expSummary, setExpSummary] = useState<BackupExportResponse['summary'] | null>(null);

  const [impPass, setImpPass] = useState('');
  const [impContent, setImpContent] = useState('');
  const [impFileName, setImpFileName] = useState('');
  const [impOverwrite, setImpOverwrite] = useState(false);
  const [impLoading, setImpLoading] = useState(false);
  const [impResult, setImpResult] = useState<BackupImportResponse | null>(null);

  const handleBackupExport = async () => {
    if (expPass.length < 6) {
      toast.push('加密口令至少需要 6 个字符', 'warn');
      return;
    }
    if (expPass !== expPass2) {
      toast.push('两次输入的加密口令不一致', 'warn');
      return;
    }
    setExpLoading(true);
    try {
      const res = await api.backupExport(expPass);
      setExpSummary(res.summary);
      const blob = new Blob([res.content], { type: 'text/plain;charset=utf-8' });
      const url = URL.createObjectURL(blob);
      const a = document.createElement('a');
      a.href = url;
      a.download = res.filename;
      a.click();
      URL.revokeObjectURL(url);
      setExpPass('');
      setExpPass2('');
      toast.push(`已导出加密迁移包：${res.filename}`, 'success');
    } catch (err) {
      toast.push(err instanceof Error ? err.message : '导出失败', 'error');
    } finally {
      setExpLoading(false);
    }
  };

  const handleFilePick = (ev: ChangeEvent<HTMLInputElement>) => {
    const file = ev.target.files?.[0];
    if (!file) return;
    setImpFileName(file.name);
    const reader = new FileReader();
    reader.onload = () => {
      if (typeof reader.result === 'string') setImpContent(reader.result.trim());
    };
    reader.readAsText(file);
  };

  const handleBackupImport = async () => {
    if (!impContent.trim() || !impPass) {
      toast.push('请选择迁移包文件并输入解密口令', 'warn');
      return;
    }
    setImpLoading(true);
    try {
      const res = await api.backupImport({
        passphrase: impPass,
        content: impContent.trim(),
        overwrite: impOverwrite,
      });
      setImpResult(res);
      setImpPass('');
      await queryClient.invalidateQueries();
      toast.push(
        `恢复成功：${res.importedAccounts} 个账号、${res.restoredDeviceIds} 个 device_id、${res.restoredPresets} 条预设`,
        'success',
      );
    } catch (err) {
      toast.push(err instanceof Error ? err.message : '导入失败', 'error');
    } finally {
      setImpLoading(false);
    }
  };

  return (
    <div className="space-y-5">
      <div>
        <h1 className="text-xl font-bold tracking-tight text-[var(--ink)]">系统设置</h1>
        <p className="text-xs text-[var(--muted)]">
          当前账号：{overview?.current?.label || '未登录'} · 版本 v{overview?.version || '—'}
        </p>
      </div>

      {/* Horizontal Tab Pill Bar (Qjrxy-main style) */}
      <div className="grid grid-cols-2 gap-1 rounded-2xl bg-[var(--subtle)] p-1 sm:grid-cols-5">
        {(
          [
            ['appearance', '外观主题', Palette],
            ['device', '设备机型', Cpu],
            ['network', '网络出口', Globe],
            ['backup', '备份迁移', Archive],
            ['security', '安全与关于', Shield],
          ] as const
        ).map(([key, label, Icon]) => (
          <button
            key={key}
            type="button"
            onClick={() => setTab(key)}
            className={cn(
              'inline-flex cursor-pointer items-center justify-center gap-1.5 rounded-xl py-2 text-xs font-medium transition-colors',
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

      {/* TAB 1: 外观主题 */}
      {tab === 'appearance' && (
        <Card className="p-6">
          <h2 className="text-base font-semibold text-[var(--ink)]">外观主题</h2>
          <p className="mt-0.5 text-xs text-[var(--muted)]">
            采用灰画布 + 浮层白卡设计，支持浅色、深色与跟随系统自动切换。
          </p>

          <div className="mt-5 grid grid-cols-1 gap-4 sm:grid-cols-3">
            {[
              {
                key: 'light' as ThemeMode,
                title: '浅色',
                desc: '灰画布 + 纯白浮层，日间高可读',
                previewBg: 'bg-[#f7f8fa]',
                previewCard: 'bg-white border-[#e6e7eb]',
                bar: 'bg-[#10b981]',
              },
              {
                key: 'dark' as ThemeMode,
                title: '深色',
                desc: '深炭灰界面，夜间低眩光',
                previewBg: 'bg-[#0e1015]',
                previewCard: 'bg-[#161922] border-[#262b36]',
                bar: 'bg-[#34d399]',
              },
              {
                key: 'system' as ThemeMode,
                title: '跟随系统',
                desc: '自动匹配操作系统深浅模式',
                previewBg: 'bg-gradient-to-r from-[#f7f8fa] to-[#0e1015]',
                previewCard: 'bg-white/90 dark:bg-[#161922] border-[var(--border)]',
                bar: 'bg-[#10b981]',
              },
            ].map((opt) => (
              <button
                key={opt.key}
                type="button"
                onClick={() => setMode(opt.key)}
                className={cn(
                  'cursor-pointer rounded-2xl border p-4 text-left transition-all',
                  mode === opt.key
                    ? 'border-[var(--brand)] ring-2 ring-[var(--brand)]/25'
                    : 'border-[var(--border)] hover:border-[var(--border-strong)]',
                )}
              >
                <div className={cn('rounded-xl p-3', opt.previewBg)}>
                  <div className={cn('space-y-1.5 rounded-lg border p-2.5', opt.previewCard)}>
                    <div className={cn('h-2 w-14 rounded-full', opt.bar)} />
                    <div className="h-1.5 w-full rounded-full bg-gray-300/60" />
                    <div className="h-1.5 w-2/3 rounded-full bg-gray-300/40" />
                  </div>
                </div>
                <div className="mt-3 flex items-center justify-between">
                  <span className="text-sm font-semibold text-[var(--ink)]">{opt.title}</span>
                  {mode === opt.key && <Badge tone="success">当前</Badge>}
                </div>
                <p className="mt-0.5 text-[11px] text-[var(--muted)]">{opt.desc}</p>
              </button>
            ))}
          </div>
        </Card>
      )}

      {/* TAB 2: 设备机型 */}
      {tab === 'device' && (
        <Card className="space-y-5 p-6">
          <div className="flex flex-wrap items-center justify-between gap-3">
            <div>
              <h2 className="text-base font-semibold text-[var(--ink)]">账号设备机型与硬件指纹</h2>
              <p className="text-xs text-[var(--muted)]">
                一账号一机独立落盘，联动 cpuModel / deviceName / 系统版本 /
                屏幕分辨率与合理安装时间，原 device_id 绝不改变（不触发 10121 锁号）。
              </p>
            </div>
            <div className="flex flex-wrap items-center gap-2">
              <Button
                variant="primary"
                size="sm"
                loading={devAutoBusy}
                onClick={() => void handleAutoDevice(false)}
              >
                <Wand2 className="size-3.5" />
                一键智能匹配真机
              </Button>
              {(devMeta?.accountCount ?? 0) > 1 && (
                <Button
                  variant="outline"
                  size="sm"
                  loading={devAutoBusy}
                  onClick={() => void handleAutoDevice(true)}
                >
                  <Smartphone className="size-3.5" />
                  多号防撞机分配{devMeta?.unboundCount ? ` (${devMeta.unboundCount} 未绑)` : ''}
                </Button>
              )}
            </div>
          </div>

          {devPending ? (
            <Spinner />
          ) : (
            <>
              {/* 风险体检条 */}
              {(devMeta?.health?.warnings?.length ?? 0) > 0 ? (
                <div className="space-y-1.5 rounded-xl border border-[var(--warn-border)] bg-[var(--warn-soft)] p-3 text-xs text-[var(--warn-text)]">
                  <div className="flex items-center justify-between gap-2 font-semibold">
                    <span className="inline-flex items-center gap-1.5">
                      <AlertTriangle className="size-4 shrink-0" />
                      当前设备指纹存在 {devMeta!.health!.warnings.length} 项优化建议
                    </span>
                    <button
                      type="button"
                      onClick={() => void handleAutoDevice(false)}
                      className="cursor-pointer font-semibold text-[var(--brand-text)] hover:underline"
                    >
                      一键修复
                    </button>
                  </div>
                  <ul className="list-disc space-y-0.5 pl-5 text-[11px]">
                    {devMeta!.health!.warnings.map((w, i) => (
                      <li key={i}>{w}</li>
                    ))}
                  </ul>
                </div>
              ) : (
                <div className="flex items-center justify-between gap-2 rounded-xl border border-[var(--brand)]/30 bg-[var(--brand)]/5 px-3 py-2 text-xs text-[var(--brand-text)]">
                  <span className="inline-flex items-center gap-1.5 font-medium">
                    <CheckCircle2 className="size-4 shrink-0" />
                    完整真机指纹已生效（
                    {devMeta?.fingerprint?.brand ? `${devMeta.fingerprint.brand} ` : ''}
                    {devMeta?.fingerprint?.marketingName || devMeta?.model}）· 无 ABI 兜底与撞机风险
                  </span>
                  <Badge tone="success">{devMeta?.cpuModel}</Badge>
                </div>
              )}

              {/* 实时请求头指纹预览（所见即所得） */}
              {devMeta?.fingerprint && (
                <div className="space-y-2 rounded-xl border border-[var(--border)] bg-[var(--subtle)]/40 p-3.5">
                  <div className="flex items-center justify-between text-xs">
                    <span className="inline-flex items-center gap-1.5 font-semibold text-[var(--ink)]">
                      <Cpu className="size-3.5 text-[var(--brand)]" />
                      当前实际发出请求头预览（所见即所得）
                    </span>
                    <span className="font-mono-num text-[11px] text-[var(--muted)]">
                      App v{devMeta.fingerprint.appVersion}
                    </span>
                  </div>
                  <div className="grid grid-cols-2 gap-2.5 text-xs sm:grid-cols-3">
                    <div className="rounded-lg bg-[var(--surface)] px-2.5 py-2 border border-[var(--border)]/60">
                      <div className="text-[10px] text-[var(--muted)]">deviceName</div>
                      <div className="font-mono-num mt-0.5 font-semibold text-[var(--ink)]">
                        {devMeta.fingerprint.deviceName}
                      </div>
                    </div>
                    <div className="rounded-lg bg-[var(--surface)] px-2.5 py-2 border border-[var(--border)]/60">
                      <div className="text-[10px] text-[var(--muted)]">cpuModel</div>
                      <div className="font-mono-num mt-0.5 font-semibold text-[var(--ink)]">
                        {devMeta.fingerprint.cpuModel}
                      </div>
                    </div>
                    <div className="rounded-lg bg-[var(--surface)] px-2.5 py-2 border border-[var(--border)]/60">
                      <div className="text-[10px] text-[var(--muted)]">osVersion</div>
                      <div className="font-mono-num mt-0.5 font-semibold text-[var(--ink)]">
                        Android {devMeta.fingerprint.osVersion}
                      </div>
                    </div>
                    <div className="rounded-lg bg-[var(--surface)] px-2.5 py-2 border border-[var(--border)]/60">
                      <div className="text-[10px] text-[var(--muted)]">
                        physicPixel / logicPixel
                      </div>
                      <div className="font-mono-num mt-0.5 font-semibold text-[var(--ink)]">
                        {devMeta.fingerprint.physicPixel} · {devMeta.fingerprint.logicPixel}
                      </div>
                    </div>
                    <div className="rounded-lg bg-[var(--surface)] px-2.5 py-2 border border-[var(--border)]/60">
                      <div className="text-[10px] text-[var(--muted)]">DeviceId（锁定不变）</div>
                      <div className="font-mono-num mt-0.5 font-semibold text-[var(--ink)]">
                        {devMeta.fingerprint.deviceIdMasked || '—'}
                      </div>
                    </div>
                    <div className="rounded-lg bg-[var(--surface)] px-2.5 py-2 border border-[var(--border)]/60">
                      <div className="text-[10px] text-[var(--muted)]">
                        appInstallTime（对齐上市年）
                      </div>
                      <div className="font-mono-num mt-0.5 font-semibold text-[var(--ink)]">
                        {devMeta.fingerprint.appInstallTime
                          ? new Date(devMeta.fingerprint.appInstallTime).toISOString().slice(0, 10)
                          : '—'}
                      </div>
                    </div>
                  </div>
                </div>
              )}

              {/* 主流国行真机预设快选 */}
              {curatedList.length > 0 && (
                <div className="space-y-3 border-t border-[var(--border)] pt-4">
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <div>
                      <h3 className="text-xs font-semibold text-[var(--ink)]">
                        主流国行真机预设（共 {curatedList.length} 款 · 点击即整套绑定）
                      </h3>
                      <p className="text-[11px] text-[var(--muted)]">
                        已内置完整 SoC、系统版本与屏幕分辨率，无需手工查平台代号
                      </p>
                    </div>
                  </div>
                  <div className="flex flex-wrap gap-1.5">
                    {curatedBrands.map((b) => (
                      <button
                        key={b}
                        type="button"
                        onClick={() => setPresetBrand(b)}
                        className={cn(
                          'cursor-pointer rounded-lg px-2.5 py-1 text-xs font-medium transition-colors',
                          presetBrand === b
                            ? 'bg-[var(--brand)] text-white'
                            : 'bg-[var(--subtle)] text-[var(--muted)] hover:text-[var(--ink)]',
                        )}
                      >
                        {b}
                      </button>
                    ))}
                  </div>
                  <div className="grid max-h-60 grid-cols-1 gap-2 overflow-y-auto pr-1 sm:grid-cols-2 lg:grid-cols-3">
                    {filteredCurated.map((item) => {
                      const active = devMeta?.model === item.model;
                      return (
                        <button
                          key={item.model}
                          type="button"
                          disabled={devSaving}
                          onClick={() => void handleSaveDevice(false, item.model)}
                          className={cn(
                            'cursor-pointer rounded-xl border p-2.5 text-left transition-all',
                            active
                              ? 'border-[var(--brand)] bg-[var(--brand)]/8'
                              : 'border-[var(--border)] bg-[var(--subtle)]/30 hover:border-[var(--brand)]/60 hover:bg-[var(--subtle)]/70',
                          )}
                        >
                          <div className="flex items-center justify-between gap-1.5">
                            <span className="truncate text-xs font-semibold text-[var(--ink)]">
                              {item.name}
                            </span>
                            <span className="font-mono-num shrink-0 rounded bg-[var(--surface)] px-1.5 py-0.5 text-[10px] font-medium text-[var(--brand-text)] border border-[var(--border)]">
                              {item.soc}
                            </span>
                          </div>
                          <div className="font-mono-num mt-1 flex items-center justify-between text-[10px] text-[var(--muted)]">
                            <span>{item.model}</span>
                            <span>
                              A{item.osVersion} · {item.physicPixel}
                            </span>
                          </div>
                        </button>
                      );
                    })}
                  </div>
                </div>
              )}

              {/* 高级：官方目录搜索 / 冷门机型自定义芯片绑定 */}
              <div className="space-y-3 border-t border-[var(--border)] pt-4">
                <div className="text-xs font-semibold text-[var(--ink)]">
                  高级：从 {devMeta?.devices ?? 0} 条官方目录搜索或手动绑定冷门机型
                </div>
                <div className="relative">
                  <Search className="pointer-events-none absolute top-1/2 left-3 size-4 -translate-y-1/2 text-[var(--muted)]" />
                  <input
                    value={devQuery}
                    onChange={(e) => setDevQuery(e.target.value)}
                    placeholder="搜索机型、营销名或代号，如 Xiaomi 15 / Mate 60 / PJD110..."
                    className="h-9 w-full rounded-xl border border-[var(--border)] bg-[var(--subtle)]/50 pr-3 pl-9 text-sm"
                  />
                </div>

                {(devSearchRes?.results?.length ?? 0) > 0 && (
                  <div className="flex flex-wrap gap-1.5">
                    {devSearchRes!.results.map((r) => (
                      <button
                        key={r.model}
                        type="button"
                        onClick={() => {
                          setSelectedModel(r.model);
                          setDevQuery(r.model);
                        }}
                        className="inline-flex cursor-pointer items-center gap-1.5 rounded-lg border border-[var(--border)] bg-[var(--subtle)]/60 px-2.5 py-1 text-xs hover:border-[var(--brand)]"
                      >
                        <span>
                          {r.brand} {r.name}{' '}
                          <span className="font-mono-num text-[var(--muted)]">({r.model})</span>
                        </span>
                        {r.hasSoc && r.soc ? (
                          <span className="rounded bg-[var(--brand)]/15 px-1 text-[10px] font-medium text-[var(--brand-text)]">
                            {r.soc}
                          </span>
                        ) : (
                          <span className="rounded bg-[var(--warn-soft)] px-1 text-[10px] text-[var(--warn-text)]">
                            需选芯片
                          </span>
                        )}
                      </button>
                    ))}
                  </div>
                )}

                <div className="grid grid-cols-1 gap-3 sm:grid-cols-3">
                  <select
                    value={selectedBrand}
                    onChange={(e) => {
                      setSelectedBrand(e.target.value);
                      setSelectedModel('');
                    }}
                    className="h-9 rounded-xl border border-[var(--border)] bg-[var(--subtle)]/50 px-3 text-sm"
                  >
                    <option value="">按品牌筛选…</option>
                    {(devMeta?.brands ?? []).map((b) => (
                      <option key={b.name} value={b.name}>
                        {b.name} ({b.count})
                      </option>
                    ))}
                  </select>

                  <select
                    value={selectedModel}
                    onChange={(e) => {
                      setSelectedModel(e.target.value);
                      setDevQuery(e.target.value);
                    }}
                    className="h-9 rounded-xl border border-[var(--border)] bg-[var(--subtle)]/50 px-3 text-sm"
                  >
                    <option value="">选择机型…</option>
                    {(devBrandRes?.results ?? []).map((m) => (
                      <option key={m.model} value={m.model}>
                        {m.name} ({m.model}){m.hasSoc && m.soc ? ` · ${m.soc}` : ' · 需选芯片'}
                      </option>
                    ))}
                  </select>

                  <select
                    value={selectedPlatform}
                    onChange={(e) => setSelectedPlatform(e.target.value)}
                    className="h-9 rounded-xl border border-[var(--border)] bg-[var(--subtle)]/50 px-3 text-sm"
                  >
                    <option value="">芯片平台（冷门机型必选）</option>
                    {(devMeta?.platforms ?? []).map((p) => (
                      <option key={p.code} value={p.code}>
                        {p.code} → {p.soc} ({p.name})
                      </option>
                    ))}
                  </select>
                </div>

                {pendingNeedsPlatform && (
                  <div className="flex items-center gap-2 rounded-xl border border-[var(--warn-border)] bg-[var(--warn-soft)] px-3 py-2 text-xs text-[var(--warn-text)]">
                    <AlertTriangle className="size-3.5 shrink-0" />
                    <span>
                      型号 <b className="font-mono-num">{pendingModelCode}</b>{' '}
                      不在内置主流表里，请在右侧「芯片平台」选择对应芯片（否则 cpuModel 仍会回退
                      arm64-v8a）。
                    </span>
                  </div>
                )}

                <div className="flex flex-wrap gap-2">
                  <Button
                    variant="primary"
                    size="sm"
                    loading={devSaving}
                    onClick={() => void handleSaveDevice(false)}
                  >
                    应用机型配置
                  </Button>
                  <Button
                    variant="outline"
                    size="sm"
                    loading={devSaving}
                    onClick={() => void handleSaveDevice(true)}
                  >
                    恢复默认 ABI
                  </Button>
                </div>
              </div>
            </>
          )}
        </Card>
      )}

      {/* TAB 3: 网络出口与链路诊断 */}
      {tab === 'network' && (
        <Card className="space-y-5 p-6">
          <div>
            <h2 className="text-base font-semibold text-[var(--ink)]">出口代理与网络诊断</h2>
            <p className="text-xs text-[var(--muted)]">
              配置 HTTP CONNECT 代理后，业务提交、OBS 轨迹上传与极验 v4 请求将统一通过该出口发送。
            </p>
          </div>

          <div className="grid grid-cols-1 gap-3 text-xs sm:grid-cols-2">
            <div className="rounded-xl bg-[var(--subtle)]/60 p-3">
              <span className="text-[var(--muted)]">探测公网 IP</span>
              <div className="font-mono-num mt-1 font-semibold text-[var(--ink)]">
                {egress?.ok ? `${egress.ip} (${egress.source})` : '探测失败 / 离线'}
              </div>
            </div>
            <div className="rounded-xl bg-[var(--subtle)]/60 p-3">
              <span className="text-[var(--muted)]">当前代理状态</span>
              <div className="font-mono-num mt-1 font-semibold text-[var(--ink)]">
                {overview?.proxyDesc || '直连（未启用代理）'}
              </div>
            </div>
          </div>

          <div className="flex flex-col gap-2 sm:flex-row">
            <input
              value={proxyInput}
              onChange={(e) => setProxyInput(e.target.value)}
              placeholder="http://127.0.0.1:7890（留空清空回到直连）"
              className="font-mono-num h-9 flex-1 rounded-xl border border-[var(--border)] bg-[var(--subtle)]/50 px-3 text-sm"
            />
            <Button
              variant="primary"
              size="sm"
              loading={proxySaving}
              onClick={() => void handleSaveProxy(proxyInput)}
            >
              保存代理
            </Button>
            <Button
              variant="outline"
              size="sm"
              loading={proxySaving}
              onClick={() => {
                setProxyInput('');
                void handleSaveProxy('');
              }}
            >
              清除
            </Button>
            <Button variant="ghost" size="sm" onClick={() => void refetchEgress()}>
              <RefreshCw className="size-3.5" />
              重测 IP
            </Button>
          </div>

          <div className="border-t border-[var(--border)] pt-4">
            <div className="flex items-center justify-between">
              <span className="text-xs font-semibold text-[var(--ink)]">
                路网与瓦片源连通性测试
              </span>
              <Button
                variant="outline"
                size="sm"
                loading={netChecking}
                onClick={() => void handleNetCheck()}
              >
                <Wifi className="size-3.5" />
                运行链路自检
              </Button>
            </div>
            {netCheckRes && (
              <pre className="font-mono-num mt-3 overflow-x-auto rounded-xl bg-[var(--subtle)] p-3 text-[11px] text-[var(--ink)]">
                {JSON.stringify(netCheckRes, null, 2)}
              </pre>
            )}
          </div>
        </Card>
      )}

      {/* TAB 4: 防锁号加密备份迁移 */}
      {tab === 'backup' && (
        <div className="grid grid-cols-1 gap-4 lg:grid-cols-2">
          <Card className="space-y-4 p-6">
            <div>
              <div className="flex items-center gap-2">
                <Download className="size-4 text-[var(--brand)]" />
                <h2 className="text-base font-semibold text-[var(--ink)]">
                  导出加密迁移包（.pfbackup）
                </h2>
              </div>
              <p className="mt-1 text-xs text-[var(--muted)]">
                将账号密码、各账号专属 <code>device_id</code>（换机不触发 10121
                锁号）、设备机型、建筑禁区与路线预设打包，经 10 万轮迭代 KDF + AES-CBC + HMAC-SHA256
                认证加密导出。
              </p>
            </div>

            <div className="space-y-3">
              <div>
                <label className="mb-1 block text-xs font-medium text-[var(--muted)]">
                  设置导出加密口令（至少 6 位）
                </label>
                <div className="relative">
                  <Lock className="pointer-events-none absolute top-1/2 left-3 size-3.5 -translate-y-1/2 text-[var(--muted)]" />
                  <input
                    type="password"
                    value={expPass}
                    onChange={(e) => setExpPass(e.target.value)}
                    placeholder="请牢记此口令，导入新机时需要"
                    className="h-9 w-full rounded-xl border border-[var(--border)] bg-[var(--subtle)]/50 pr-3 pl-8 text-sm"
                  />
                </div>
              </div>
              <div>
                <label className="mb-1 block text-xs font-medium text-[var(--muted)]">
                  确认加密口令
                </label>
                <input
                  type="password"
                  value={expPass2}
                  onChange={(e) => setExpPass2(e.target.value)}
                  placeholder="再次输入口令"
                  className="h-9 w-full rounded-xl border border-[var(--border)] bg-[var(--subtle)]/50 px-3 text-sm"
                />
              </div>
              <Button
                variant="primary"
                className="w-full"
                loading={expLoading}
                onClick={() => void handleBackupExport()}
              >
                <Download className="size-4" />
                生成并下载 .pfbackup 迁移包
              </Button>
            </div>

            {expSummary && (
              <div className="rounded-xl border border-[var(--brand-border)] bg-[var(--brand-soft)]/60 p-3 text-xs text-[var(--brand-text)]">
                <div className="flex items-center gap-1.5 font-semibold">
                  <CheckCircle2 className="size-3.5" />
                  上次导出已包含：
                </div>
                <div className="font-mono-num mt-1">
                  {expSummary.accounts} 账号 · {expSummary.deviceIds} 个 device_id ·{' '}
                  {expSummary.deviceModels} 个机型 · {expSummary.presets} 条预设 ·{' '}
                  {expSummary.blockers} 块禁区
                </div>
              </div>
            )}
          </Card>

          <Card className="space-y-4 p-6">
            <div>
              <div className="flex items-center gap-2">
                <Upload className="size-4 text-[var(--brand)]" />
                <h2 className="text-base font-semibold text-[var(--ink)]">
                  从迁移包恢复（换机无痛导入）
                </h2>
              </div>
              <p className="mt-1 text-xs text-[var(--muted)]">
                导入时会自动校验 HMAC 完整性，并用当前新机器的本机密钥重新加密保存所有账号密码。
              </p>
            </div>

            <div className="space-y-3">
              <div>
                <label className="mb-1 block text-xs font-medium text-[var(--muted)]">
                  选择 .pfbackup 文件
                </label>
                <input
                  type="file"
                  accept=".pfbackup,.txt"
                  onChange={handleFilePick}
                  className="block w-full cursor-pointer rounded-xl border border-[var(--border)] bg-[var(--subtle)]/40 px-3 py-2 text-xs text-[var(--ink)]"
                />
                {impFileName && (
                  <div className="mt-1 text-[11px] text-[var(--brand-text)]">
                    已载入：{impFileName}
                  </div>
                )}
              </div>

              <div>
                <label className="mb-1 block text-xs font-medium text-[var(--muted)]">
                  或直接粘贴迁移包文本（PFBACKUP1:...）
                </label>
                <textarea
                  rows={3}
                  value={impContent}
                  onChange={(e) => setImpContent(e.target.value)}
                  placeholder="PFBACKUP1:..."
                  className="font-mono-num w-full rounded-xl border border-[var(--border)] bg-[var(--subtle)]/50 p-2.5 text-xs"
                />
              </div>

              <div>
                <label className="mb-1 block text-xs font-medium text-[var(--muted)]">
                  解密口令
                </label>
                <input
                  type="password"
                  value={impPass}
                  onChange={(e) => setImpPass(e.target.value)}
                  placeholder="输入导出时设置的口令"
                  className="h-9 w-full rounded-xl border border-[var(--border)] bg-[var(--subtle)]/50 px-3 text-sm"
                />
              </div>

              <label className="flex cursor-pointer items-center gap-2 text-xs text-[var(--muted)]">
                <input
                  type="checkbox"
                  checked={impOverwrite}
                  onChange={(e) => setImpOverwrite(e.target.checked)}
                />
                覆盖模式（勾选会清空本机原有账号和预设；默认安全合并）
              </label>

              <Button
                variant="brand"
                className="w-full"
                loading={impLoading}
                onClick={() => void handleBackupImport()}
              >
                <Upload className="size-4" />
                验证并导入恢复
              </Button>
            </div>

            {impResult && (
              <div className="rounded-xl border border-[var(--brand-border)] bg-[var(--brand-soft)]/60 p-3 text-xs text-[var(--brand-text)]">
                <div className="font-semibold">恢复完成</div>
                <div className="font-mono-num mt-1">
                  导入 {impResult.importedAccounts} 账号 · 恢复 {impResult.restoredDeviceIds} 个
                  device_id · {impResult.restoredModels} 个机型 · {impResult.restoredPresets} 条预设
                </div>
              </div>
            )}
          </Card>
        </div>
      )}

      {/* TAB 5: 安全与关于 */}
      {tab === 'security' && (
        <div className="space-y-4">
          <Card className="space-y-4 p-6 text-xs">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <div className="flex items-center gap-2 text-sm font-semibold text-[var(--ink)]">
                <AlertTriangle className="size-4 text-[var(--warn-text)]" />
                硬跑闸门（提交拦截开关）
              </div>
              <Badge tone="warn">持久化到 gates.json · 重启有效</Badge>
            </div>
            <p className="leading-relaxed text-[var(--muted)]">
              默认情况下，超过服务端每日里程上限或账号处于服务端违规名单时会在本地拦截提交，避免白跑或加重风控。确认需要强制提交时可在此临时开启；若已在{' '}
              <code>config.toml</code> 或环境变量中开启，则由配置层兜底生效，网页端无法撤销。
            </p>
            {gatesPending ? (
              <Spinner label="加载硬跑闸门状态…" />
            ) : (
              <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
                <label
                  className={cn(
                    'flex items-start justify-between gap-3 rounded-xl border p-3.5 transition-colors',
                    gatesData?.ignoreDailyLimit
                      ? 'border-[var(--warn-border)] bg-[var(--warn-soft)]/60'
                      : 'border-[var(--border)] bg-[var(--subtle)]/40',
                    gatesData?.fromConfig.ignoreDailyLimit || gatesSaving
                      ? 'cursor-not-allowed opacity-80'
                      : 'cursor-pointer',
                  )}
                >
                  <div className="space-y-1">
                    <div className="flex items-center gap-1.5 font-semibold text-[var(--ink)]">
                      忽略每日里程上限
                      {gatesData?.fromConfig.ignoreDailyLimit && (
                        <Badge tone="info">由配置开启</Badge>
                      )}
                    </div>
                    <p className="text-[11px] leading-relaxed text-[var(--muted)]">
                      今日累计超过学校 <code>dayGoal</code>（或默认
                      5000m）时仍允许提交；超出部分可能不计入有效成绩。
                    </p>
                  </div>
                  <input
                    type="checkbox"
                    className="mt-1 size-4 shrink-0 accent-[var(--brand)]"
                    checked={Boolean(gatesData?.ignoreDailyLimit)}
                    disabled={gatesSaving || Boolean(gatesData?.fromConfig.ignoreDailyLimit)}
                    onChange={(e) => void handleToggleGate({ ignoreDailyLimit: e.target.checked })}
                  />
                </label>

                <label
                  className={cn(
                    'flex items-start justify-between gap-3 rounded-xl border p-3.5 transition-colors',
                    gatesData?.ignoreCheatFlag
                      ? 'border-[var(--danger-border)] bg-[var(--danger-soft)]/50'
                      : 'border-[var(--border)] bg-[var(--subtle)]/40',
                    gatesData?.fromConfig.ignoreCheatFlag || gatesSaving
                      ? 'cursor-not-allowed opacity-80'
                      : 'cursor-pointer',
                  )}
                >
                  <div className="space-y-1">
                    <div className="flex items-center gap-1.5 font-semibold text-[var(--ink)]">
                      忽略服务端违规名单
                      {gatesData?.fromConfig.ignoreCheatFlag && (
                        <Badge tone="info">由配置开启</Badge>
                      )}
                    </div>
                    <p className="text-[11px] leading-relaxed text-[var(--muted)]">
                      账号已在违规名单时仍允许提交。请先确认违规记录属于旧轨迹且当前轨迹已修正后再开启。
                    </p>
                  </div>
                  <input
                    type="checkbox"
                    className="mt-1 size-4 shrink-0 accent-[var(--brand)]"
                    checked={Boolean(gatesData?.ignoreCheatFlag)}
                    disabled={gatesSaving || Boolean(gatesData?.fromConfig.ignoreCheatFlag)}
                    onChange={(e) => void handleToggleGate({ ignoreCheatFlag: e.target.checked })}
                  />
                </label>
              </div>
            )}
          </Card>

          <Card className="space-y-3 p-6 text-xs">
            <div className="flex items-center gap-2 text-sm font-semibold text-[var(--ink)]">
              <Shield className="size-4 text-[var(--brand)]" />
              控制台安全防护状态
            </div>
            <div className="grid grid-cols-1 gap-2.5 sm:grid-cols-2">
              <div className="rounded-xl bg-[var(--subtle)]/60 p-3">
                <div className="text-[var(--muted)]">访问模式</div>
                <div className="mt-1 font-semibold text-[var(--ink)]">
                  {overview?.authEnabled
                    ? '已开启口令保护（X-Pace-Token + 防爆破限流）'
                    : '仅限本机回环访问（已开启 Host 防 DNS Rebinding 校验）'}
                </div>
              </div>
              <div className="rounded-xl bg-[var(--subtle)]/60 p-3">
                <div className="text-[var(--muted)]">响应安全头</div>
                <div className="mt-1 font-semibold text-[var(--ink)]">
                  CSP / X-Frame-Options: DENY / nosniff 已启用
                </div>
              </div>
            </div>
            <p className="leading-relaxed text-[var(--muted)]">
              安全提醒：本地账号库（<code>~/.pace-forge/accounts.json</code>）与会话（
              <code>session.json</code>
              ）保存着登录态与机器绑定加密后的密码。如需局域网或公网远程访问，请务必设置强{' '}
              <code>PACE_FORGE_TOKEN</code> 并套用 HTTPS 反向代理，切勿在明文 HTTP
              下暴露给不可信网络。
            </p>
          </Card>

          <Card className="space-y-2 p-6 text-xs">
            <div className="flex items-center gap-2 text-sm font-semibold text-[var(--ink)]">
              <Info className="size-4" />
              关于 pace-forge
            </div>
            <div className="flex flex-wrap gap-2">
              <Badge tone="neutral">版本 v{overview?.version || '—'}</Badge>
              <Badge tone="info">协议基线 7.4.30</Badge>
              <Badge tone="neutral">前端 React 19 + TypeScript + Tailwind v4</Badge>
              <Badge tone="warn">混合许可：主体 MIT + 4 个核心文件 CC BY-NC 4.0（禁止商用）</Badge>
            </div>
            <p className="pt-1 leading-relaxed text-[var(--muted)]">
              <Monitor className="mr-1 inline size-3.5" />
              本项目为非官方协议研究客户端，所有请求由本机直发官方域名，无遥测、无中转。许可边界详见仓库{' '}
              <code>THIRD-PARTY.md</code>。
            </p>
          </Card>
        </div>
      )}
    </div>
  );
}
