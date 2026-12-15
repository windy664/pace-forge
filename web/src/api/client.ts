import type {
  AccountSummaryResponse,
  AccountsResponse,
  AiSportItem,
  AuditResponse,
  BackupExportResponse,
  BackupImportResponse,
  BatchResponse,
  CheatResponse,
  DeviceAutoResponse,
  DeviceResponse,
  EgressIpResponse,
  FenceItem,
  GatesResponse,
  GmtTimeResponse,
  HealthResponse,
  MeResponse,
  NetCheckResponse,
  OverviewResponse,
  PlanResponse,
  PointsResponse,
  RecommendResponse,
  RoutePreset,
  RunResponse,
  SchedulePlan,
  SchedulesResponse,
  SemesterResponse,
  SpreadPreview,
  StartTimePreview,
  SubmissionsResponse,
} from './types';

const CONSOLE_TOKEN_KEY = 'pace_console_token';
const API_TIMEOUT_MS = 180_000;

export const CONSOLE_AUTH_EVENT = 'pace:console-auth-required';

let memoryToken = '';

// 初始化时清除旧链接上的 ?token= 查询参数并恢复当前标签页口令
(() => {
  try {
    const url = new URL(window.location.href);
    if (url.searchParams.has('token')) {
      url.searchParams.delete('token');
      window.history.replaceState(null, '', url.href);
    }
    sessionStorage.removeItem('pf_token');
    memoryToken = sessionStorage.getItem(CONSOLE_TOKEN_KEY) || '';
  } catch {
    // 忽略存储受限环境
  }
})();

export function getConsoleToken(): string {
  return memoryToken;
}

export function setConsoleToken(token: string): void {
  memoryToken = token;
  try {
    if (token) sessionStorage.setItem(CONSOLE_TOKEN_KEY, token);
    else sessionStorage.removeItem(CONSOLE_TOKEN_KEY);
  } catch {
    // ignore
  }
}

export class ApiError extends Error {
  status: number;
  kind?: string;
  vendorCode?: number;

  constructor(message: string, status = 0, kind?: string, vendorCode?: number) {
    super(message);
    this.name = 'ApiError';
    this.status = status;
    this.kind = kind;
    this.vendorCode = vendorCode;
  }
}

export async function apiFetch<T>(
  url: string,
  init?: RequestInit & { tokenOverride?: string },
): Promise<T> {
  const ctrl = new AbortController();
  const timer = window.setTimeout(() => ctrl.abort(), API_TIMEOUT_MS);
  const token = init?.tokenOverride !== undefined ? init.tokenOverride : memoryToken;

  let res: Response;
  try {
    const headers = new Headers(init?.headers);
    if (token) headers.set('X-Pace-Token', token);
    if (init?.body && !headers.has('Content-Type')) {
      headers.set('Content-Type', 'application/json');
    }
    res = await fetch(url, {
      ...init,
      mode: 'same-origin',
      signal: ctrl.signal,
      headers,
    });
  } catch (err) {
    window.clearTimeout(timer);
    if (err instanceof DOMException && err.name === 'AbortError') {
      throw new ApiError('请求超时：后端长时间未响应，请稍后重试', 408, 'timeout');
    }
    throw new ApiError(
      `网络请求失败：${err instanceof Error ? err.message : String(err)}`,
      0,
      'network',
    );
  }
  window.clearTimeout(timer);

  const json = (await res.json().catch(() => null)) as {
    ok?: boolean;
    data?: T;
    error?: string;
    kind?: string;
    vendor_code?: number;
  } | null;

  if (!json) {
    throw new ApiError(
      `HTTP ${res.status}：服务端返回非 JSON 内容（${res.headers.get('content-type') || '未知类型'}）`,
      res.status,
    );
  }

  if (!res.ok || !json.ok) {
    const err = new ApiError(
      json.error || `请求失败（HTTP ${res.status}）`,
      res.status,
      json.kind,
      json.vendor_code,
    );
    if (res.status === 401 && json.kind === 'console_auth') {
      window.dispatchEvent(new CustomEvent(CONSOLE_AUTH_EVENT));
    }
    throw err;
  }

  return json.data as T;
}

export const api = {
  health: () => apiFetch<HealthResponse>('/api/health', { cache: 'no-store' }),
  overview: () => apiFetch<OverviewResponse>('/api/overview', { cache: 'no-store' }),
  me: (tokenOverride?: string) =>
    apiFetch<MeResponse>('/api/me', { cache: 'no-store', tokenOverride }),
  login: (username: string, password: string) =>
    apiFetch<Record<string, unknown>>('/api/login', {
      method: 'POST',
      body: JSON.stringify({ username, password }),
    }),
  logout: () =>
    apiFetch<{ ok: boolean; remoteLogout: boolean }>('/api/logout', {
      method: 'POST',
      cache: 'no-store',
    }),

  accounts: () => apiFetch<AccountsResponse>('/api/accounts', { cache: 'no-store' }),
  accountSummary: (id: string) =>
    apiFetch<AccountSummaryResponse>(`/api/accounts/${encodeURIComponent(id)}/summary`, {
      cache: 'no-store',
    }),
  addAccount: (username: string, password: string) =>
    apiFetch<{ id: string; name: string; school: string; uid: string }>('/api/accounts', {
      method: 'POST',
      body: JSON.stringify({ username, password }),
    }),
  switchAccount: (id: string) =>
    apiFetch<{ current: string }>(`/api/accounts/${encodeURIComponent(id)}/switch`, {
      method: 'POST',
    }),
  loginAccount: (id: string) =>
    apiFetch<{ id: string; name: string; uid: string }>(
      `/api/accounts/${encodeURIComponent(id)}/login`,
      { method: 'POST' },
    ),
  logoutAccount: (id: string) =>
    apiFetch<{ ok: boolean; remoteLogout: boolean; wasCurrent: boolean }>(
      `/api/accounts/${encodeURIComponent(id)}/logout`,
      { method: 'POST' },
    ),
  toggleAccount: (id: string) =>
    apiFetch<{ id: string; enabled: boolean }>(`/api/accounts/${encodeURIComponent(id)}/toggle`, {
      method: 'POST',
    }),
  deleteAccount: (id: string, force = false) =>
    apiFetch<{ removed: boolean; remoteLogout: boolean; needConfirm: boolean; warning?: string }>(
      `/api/accounts/${encodeURIComponent(id)}${force ? '?force=1' : ''}`,
      { method: 'DELETE' },
    ),
  loginAllAccounts: () =>
    apiFetch<{
      total: number;
      ok: number;
      results: { id: string; ok: boolean; name?: string; error?: string }[];
    }>('/api/accounts/login-all', { method: 'POST' }),

  semester: () => apiFetch<SemesterResponse>('/api/semester', { cache: 'no-store' }),
  fences: () => apiFetch<{ count: number; fences: FenceItem[] }>('/api/fences'),
  points: (params: { lat?: number; lng?: number; distance?: number }) => {
    const qs = new URLSearchParams();
    if (params.lat !== undefined && params.lng !== undefined) {
      qs.set('lat', String(params.lat));
      qs.set('lng', String(params.lng));
    }
    if (params.distance !== undefined) qs.set('distance', String(params.distance));
    return apiFetch<PointsResponse>(`/api/points?${qs.toString()}`);
  },
  plan: (body: Record<string, unknown>) =>
    apiFetch<PlanResponse>('/api/plan', { method: 'POST', body: JSON.stringify(body) }),
  recommend: (params?: { sportType?: number; distance?: number; lat?: number; lng?: number }) => {
    const qs = new URLSearchParams();
    if (params?.sportType !== undefined) qs.set('sportType', String(params.sportType));
    if (params?.distance !== undefined && Number.isFinite(params.distance) && params.distance > 0) {
      qs.set('distance', String(params.distance));
    }
    if (
      params?.lat !== undefined &&
      params?.lng !== undefined &&
      Number.isFinite(params.lat) &&
      Number.isFinite(params.lng)
    ) {
      qs.set('lat', String(params.lat));
      qs.set('lng', String(params.lng));
    }
    const suffix = qs.toString() ? `?${qs.toString()}` : '';
    return apiFetch<RecommendResponse>(`/api/recommend${suffix}`, { cache: 'no-store' });
  },
  run: (body: Record<string, unknown>) =>
    apiFetch<RunResponse>('/api/run', { method: 'POST', body: JSON.stringify(body) }),
  batch: (body: Record<string, unknown>) =>
    apiFetch<BatchResponse>('/api/batch', { method: 'POST', body: JSON.stringify(body) }),
  startTimes: (params: Record<string, string>) => {
    const qs = new URLSearchParams(params);
    return apiFetch<StartTimePreview>(`/api/starttimes?${qs.toString()}`);
  },

  records: (page = 1, size = 20, type = 1) =>
    apiFetch<Record<string, unknown>>(`/api/records?page=${page}&size=${size}&type=${type}`),
  recordDetail: (rrid: number | string) =>
    apiFetch<Record<string, unknown>>(`/api/record/${encodeURIComponent(String(rrid))}`),
  obsFetch: (key: string) =>
    apiFetch<Record<string, unknown>>('/api/obs/fetch', {
      method: 'POST',
      body: JSON.stringify({ key }),
    }),

  cheat: (page = 1) => apiFetch<CheatResponse>(`/api/cheat?page=${page}`, { cache: 'no-store' }),
  submissions: () => apiFetch<SubmissionsResponse>('/api/submissions', { cache: 'no-store' }),
  audit: (limit = 15, type = 1) =>
    apiFetch<AuditResponse>('/api/audit', {
      method: 'POST',
      body: JSON.stringify({ limit, type }),
    }),
  gmtTime: () => apiFetch<GmtTimeResponse>('/api/gmttime', { cache: 'no-store' }),

  aiList: () => apiFetch<{ items: AiSportItem[] }>('/api/ai/list'),
  aiRecords: (sportId: number, pageSize = 20) =>
    apiFetch<Record<string, unknown>>(`/api/ai/records?sportId=${sportId}&pageSize=${pageSize}`),
  aiSubmit: (payload: {
    sportId: number;
    mode: 'count' | 'minutes';
    value: number;
    atMs?: number;
  }) =>
    apiFetch<Record<string, unknown>>('/api/ai/submit', {
      method: 'POST',
      body: JSON.stringify(payload),
    }),

  blockers: () => apiFetch<{ count: number; polys: [number, number][][] }>('/api/blockers'),
  saveBlockers: (polys: [number, number][][]) =>
    apiFetch<{ saved: number }>('/api/blockers', {
      method: 'POST',
      body: JSON.stringify({ polys }),
    }),

  device: (params?: { q?: string; brand?: string }) => {
    const qs = new URLSearchParams();
    if (params?.q) qs.set('q', params.q);
    if (params?.brand) qs.set('brand', params.brand);
    const suffix = qs.toString() ? `?${qs.toString()}` : '';
    return apiFetch<DeviceResponse>(`/api/device${suffix}`);
  },
  saveDevice: (payload: { model: string | null; platform?: string }) =>
    apiFetch<Record<string, unknown>>('/api/device', {
      method: 'POST',
      body: JSON.stringify(payload),
    }),
  autoDevice: (payload?: { all?: boolean; onlyUnbound?: boolean }) =>
    apiFetch<DeviceAutoResponse>('/api/device/auto', {
      method: 'POST',
      body: JSON.stringify(payload ?? {}),
    }),

  egressIp: () => apiFetch<EgressIpResponse>('/api/egress-ip', { cache: 'no-store' }),
  saveEgress: (proxy: string) =>
    apiFetch<{ proxy: string | null; desc: string | null; rebuilt: number; note: string }>(
      '/api/egress',
      {
        method: 'POST',
        body: JSON.stringify({ proxy }),
      },
    ),
  netCheck: () => apiFetch<NetCheckResponse>('/api/netcheck', { cache: 'no-store' }),

  gates: () => apiFetch<GatesResponse>('/api/gates', { cache: 'no-store' }),
  saveGates: (payload: { ignoreDailyLimit?: boolean; ignoreCheatFlag?: boolean }) =>
    apiFetch<GatesResponse>('/api/gates', {
      method: 'POST',
      body: JSON.stringify(payload),
    }),

  presets: () =>
    apiFetch<{ count: number; items: RoutePreset[] }>('/api/presets', { cache: 'no-store' }),
  savePreset: (preset: Omit<RoutePreset, 'updatedAtMs'> & { updatedAtMs?: number }) =>
    apiFetch<{ preset: RoutePreset; count: number }>('/api/presets', {
      method: 'POST',
      body: JSON.stringify(preset),
    }),
  deletePreset: (id: string) =>
    apiFetch<{ removed: boolean; count: number }>(`/api/presets/${encodeURIComponent(id)}`, {
      method: 'DELETE',
    }),

  /* ---------- 内置定时调度（主干 #125） ---------- */
  schedules: () => apiFetch<SchedulesResponse>('/api/schedules', { cache: 'no-store' }),
  saveSchedules: (payload: {
    plans: SchedulePlan[];
    gapMin: number;
    graceMin: number;
    dryRun: boolean;
  }) =>
    apiFetch<{ ok: boolean; plans: number; gapMin: number }>('/api/schedules', {
      method: 'POST',
      body: JSON.stringify(payload),
    }),
  spreadSchedules: (payload: { gapMin?: number; start?: string }) =>
    apiFetch<SpreadPreview>('/api/schedules/spread', {
      method: 'POST',
      body: JSON.stringify(payload),
    }),
  resampleSchedules: (uid?: string) =>
    apiFetch<Record<string, unknown>>('/api/schedules/resample', {
      method: 'POST',
      body: JSON.stringify(uid ? { uid } : {}),
    }),
  runScheduleNow: (uid: string) =>
    apiFetch<Record<string, unknown>>(`/api/schedules/${encodeURIComponent(uid)}/run-now`, {
      method: 'POST',
    }),
  skipScheduleToday: (uid: string) =>
    apiFetch<Record<string, unknown>>(`/api/schedules/${encodeURIComponent(uid)}/skip`, {
      method: 'POST',
    }),

  backupExport: (passphrase: string) =>
    apiFetch<BackupExportResponse>('/api/backup/export', {
      method: 'POST',
      body: JSON.stringify({ passphrase }),
    }),
  backupImport: (payload: { passphrase: string; content: string; overwrite?: boolean }) =>
    apiFetch<BackupImportResponse>('/api/backup/import', {
      method: 'POST',
      body: JSON.stringify(payload),
    }),
};
