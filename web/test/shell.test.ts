import { beforeEach, describe, expect, it } from 'vitest';
import { installDesktopShell } from '@/lib/desktop-shell';
import { formatCooldown } from '@/lib/useCooldown';

describe('formatCooldown', () => {
  it('pads to mm:ss and clamps negatives', () => {
    expect(formatCooldown(0)).toBe('00:00');
    expect(formatCooldown(9)).toBe('00:09');
    expect(formatCooldown(125)).toBe('02:05');
    expect(formatCooldown(-3)).toBe('00:00');
    expect(formatCooldown(59.9)).toBe('00:59');
  });
});

describe('desktop shell', () => {
  beforeEach(() => {
    localStorage.clear();
    document.documentElement.removeAttribute('data-shell');
    document.documentElement.style.removeProperty('zoom');
    window.history.replaceState(null, '', '/');
  });

  it('does nothing in the browser build', () => {
    installDesktopShell();
    expect(document.documentElement.dataset.shell).toBeUndefined();
  });

  it('marks the shell and clamps zoom into 0.8..1.6', () => {
    window.history.replaceState(null, '', '/?shell=desktop');
    localStorage.setItem('pace.zoom', '3');
    installDesktopShell();
    expect(document.documentElement.dataset.shell).toBe('desktop');
    expect(document.documentElement.style.getPropertyValue('zoom')).toBe('1.6');

    for (let i = 0; i < 20; i += 1) {
      window.dispatchEvent(new KeyboardEvent('keydown', { key: '-', ctrlKey: true }));
    }
    expect(document.documentElement.style.getPropertyValue('zoom')).toBe('0.8');

    window.dispatchEvent(new KeyboardEvent('keydown', { key: '0', ctrlKey: true }));
    expect(document.documentElement.style.getPropertyValue('zoom')).toBe('1');
    expect(localStorage.getItem('pace.zoom')).toBe('1');
  });
});
