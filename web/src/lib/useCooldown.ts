import { useEffect, useRef, useState } from 'react';

/**
 * 每秒平滑递减的静默冷却倒计时 Hook。
 * 当服务端刷新返回新的剩余秒数时自动同步；归零瞬间触发可选 onFinish 回调。
 */
export function useLiveCooldown(serverLeftSec: number, onFinish?: () => void): number {
  const [left, setLeft] = useState<number>(() => Math.max(0, Math.floor(serverLeftSec)));
  const prevRef = useRef<number>(left);
  const cbRef = useRef(onFinish);
  cbRef.current = onFinish;

  useEffect(() => {
    const next = Math.max(0, Math.floor(serverLeftSec));
    setLeft(next);
    prevRef.current = next;
  }, [serverLeftSec]);

  useEffect(() => {
    if (left <= 0) return;
    const timer = window.setInterval(() => {
      setLeft((curr) => {
        const next = Math.max(0, curr - 1);
        if (curr > 0 && next === 0 && prevRef.current > 0) {
          prevRef.current = 0;
          cbRef.current?.();
        }
        return next;
      });
    }, 1000);
    return () => window.clearInterval(timer);
  }, [left > 0]);

  return left;
}

export function formatCooldown(sec: number): string {
  const s = Math.max(0, Math.floor(sec));
  const m = Math.floor(s / 60);
  const r = s % 60;
  return `${String(m).padStart(2, '0')}:${String(r).padStart(2, '0')}`;
}
