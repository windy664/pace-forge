import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import {
  ApiError,
  apiFetch,
  CONSOLE_AUTH_EVENT,
  getConsoleToken,
  setConsoleToken,
} from '@/api/client';

function jsonResponse(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { 'content-type': 'application/json' },
  });
}

describe('apiFetch', () => {
  beforeEach(() => {
    setConsoleToken('tok-123');
  });

  afterEach(() => {
    setConsoleToken('');
    vi.unstubAllGlobals();
  });

  it('unwraps the {ok,data} envelope', async () => {
    vi.stubGlobal(
      'fetch',
      vi.fn(async () => jsonResponse({ ok: true, data: { version: '0.2.1' } })),
    );
    await expect(apiFetch<{ version: string }>('/api/health')).resolves.toEqual({
      version: '0.2.1',
    });
  });

  it('sends the console token in a header, never in the URL', async () => {
    const fetchMock = vi.fn(async () => jsonResponse({ ok: true, data: null }));
    vi.stubGlobal('fetch', fetchMock);
    await apiFetch('/api/me');
    const [url, init] = fetchMock.mock.calls[0] as unknown as [string, RequestInit];
    expect(url).toBe('/api/me');
    expect(url).not.toContain('token');
    expect(new Headers(init.headers).get('X-Pace-Token')).toBe('tok-123');
    expect(init.mode).toBe('same-origin');
  });

  it('keeps the server error message, kind and vendor code', async () => {
    vi.stubGlobal(
      'fetch',
      vi.fn(async () =>
        jsonResponse({ ok: false, error: '请先登录', kind: 'console_auth', vendor_code: -7 }, 401),
      ),
    );
    const err = await apiFetch('/api/overview').catch((e: unknown) => e);
    expect(err).toBeInstanceOf(ApiError);
    const apiErr = err as ApiError;
    expect(apiErr.message).toBe('请先登录');
    expect(apiErr.status).toBe(401);
    expect(apiErr.kind).toBe('console_auth');
    expect(apiErr.vendorCode).toBe(-7);
  });

  it('broadcasts the auth event on 401 console_auth so the app can re-prompt', async () => {
    const seen = vi.fn();
    window.addEventListener(CONSOLE_AUTH_EVENT, seen);
    vi.stubGlobal(
      'fetch',
      vi.fn(async () => jsonResponse({ ok: false, error: 'x', kind: 'console_auth' }, 401)),
    );
    await expect(apiFetch('/api/accounts')).rejects.toBeInstanceOf(ApiError);
    expect(seen).toHaveBeenCalledTimes(1);
    window.removeEventListener(CONSOLE_AUTH_EVENT, seen);
  });

  it('fails loudly on a non-JSON body instead of returning undefined', async () => {
    vi.stubGlobal(
      'fetch',
      vi.fn(async () => new Response('<html>502</html>', { status: 502 })),
    );
    const err = (await apiFetch('/api/health').catch((e: unknown) => e)) as ApiError;
    expect(err.status).toBe(502);
    expect(err.message).toContain('非 JSON');
  });

  it('turns a network failure into a typed error', async () => {
    vi.stubGlobal(
      'fetch',
      vi.fn(async () => {
        throw new Error('boom');
      }),
    );
    const err = (await apiFetch('/api/health').catch((e: unknown) => e)) as ApiError;
    expect(err.kind).toBe('network');
    expect(err.message).toContain('boom');
  });

  it('aborts a hung request and reports a timeout', async () => {
    vi.useFakeTimers();
    vi.stubGlobal(
      'fetch',
      vi.fn(
        (_url: string, init: RequestInit) =>
          new Promise((_resolve, reject) => {
            init.signal?.addEventListener('abort', () =>
              reject(new DOMException('aborted', 'AbortError')),
            );
          }),
      ),
    );
    const pending = apiFetch('/api/run');
    const assertion = expect(pending).rejects.toMatchObject({ status: 408, kind: 'timeout' });
    await vi.advanceTimersByTimeAsync(200_000);
    await assertion;
    vi.useRealTimers();
  });

  it('stores the token per tab and clears it on logout', () => {
    setConsoleToken('abc');
    expect(getConsoleToken()).toBe('abc');
    expect(sessionStorage.getItem('pace_console_token')).toBe('abc');
    setConsoleToken('');
    expect(getConsoleToken()).toBe('');
    expect(sessionStorage.getItem('pace_console_token')).toBeNull();
  });
});
