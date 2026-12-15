import { clsx } from 'clsx';
import { AlertTriangle, CheckCircle2, Info, Loader2, X, XCircle } from 'lucide-react';
import {
  type ButtonHTMLAttributes,
  createContext,
  type ReactNode,
  useCallback,
  useContext,
  useState,
} from 'react';

export function cn(...inputs: (string | false | null | undefined)[]): string {
  return clsx(inputs);
}

/* ---------- Card ---------- */
export function Card({ className, children }: { className?: string; children: ReactNode }) {
  return (
    <div
      className={cn(
        'rounded-2xl border border-[var(--border)] bg-[var(--surface)] shadow-[var(--shadow-card)]',
        className,
      )}
    >
      {children}
    </div>
  );
}

/* ---------- Button ---------- */
type ButtonVariant = 'primary' | 'outline' | 'ghost' | 'danger' | 'brand';
type ButtonSize = 'sm' | 'md' | 'icon';

export function Button({
  variant = 'outline',
  size = 'md',
  loading = false,
  className,
  disabled,
  children,
  ...rest
}: ButtonHTMLAttributes<HTMLButtonElement> & {
  variant?: ButtonVariant;
  size?: ButtonSize;
  loading?: boolean;
}) {
  const base =
    'inline-flex items-center justify-center gap-1.5 rounded-xl font-medium transition-colors cursor-pointer disabled:opacity-50 disabled:cursor-not-allowed whitespace-nowrap select-none';
  const variants: Record<ButtonVariant, string> = {
    primary:
      'bg-[var(--primary)] text-[var(--primary-fg)] hover:bg-[var(--primary-hover)] border border-transparent',
    brand: 'bg-[var(--brand)] text-white hover:opacity-90 border border-transparent',
    outline:
      'bg-[var(--surface)] text-[var(--ink)] border border-[var(--border)] hover:bg-[var(--subtle)]',
    ghost:
      'bg-transparent text-[var(--muted)] hover:text-[var(--ink)] hover:bg-[var(--subtle)] border border-transparent',
    danger: 'bg-[var(--danger)] text-white hover:opacity-90 border border-transparent',
  };
  const sizes: Record<ButtonSize, string> = {
    sm: 'h-8 px-3 text-xs',
    md: 'h-9 px-4 text-sm',
    icon: 'size-8 p-0',
  };
  return (
    <button
      type={rest.type || 'button'}
      disabled={disabled || loading}
      className={cn(base, variants[variant], sizes[size], className)}
      {...rest}
    >
      {loading && <Loader2 className="size-3.5 animate-spin shrink-0" />}
      {children}
    </button>
  );
}

/* ---------- Badge ---------- */
export type BadgeTone = 'neutral' | 'success' | 'warn' | 'danger' | 'info';

export function Badge({
  tone = 'neutral',
  className,
  children,
}: {
  tone?: BadgeTone;
  className?: string;
  children: ReactNode;
}) {
  const styles: Record<BadgeTone, string> = {
    neutral: 'bg-[var(--subtle)] text-[var(--muted)] border-[var(--border)]',
    success: 'bg-[var(--brand-soft)] text-[var(--brand-text)] border-[var(--brand-border)]',
    warn: 'bg-[var(--warn-soft)] text-[var(--warn-text)] border-[var(--warn-border)]',
    danger: 'bg-[var(--danger-soft)] text-[var(--danger-text)] border-[var(--danger-border)]',
    info: 'bg-[var(--info-soft)] text-[var(--info-text)] border-[var(--info-border)]',
  };
  return (
    <span
      className={cn(
        'inline-flex items-center gap-1 rounded-full border px-2 py-0.5 text-[11px] font-medium whitespace-nowrap',
        styles[tone],
        className,
      )}
    >
      {children}
    </span>
  );
}

/* ---------- Spinner & EmptyState ---------- */
export function Spinner({ label }: { label?: string }) {
  return (
    <div className="flex items-center justify-center gap-2 py-10 text-sm text-[var(--muted)]">
      <Loader2 className="size-4 animate-spin" />
      {label && <span>{label}</span>}
    </div>
  );
}

export function EmptyState({
  title,
  description,
  action,
}: {
  title: string;
  description?: string;
  action?: ReactNode;
}) {
  return (
    <div className="flex flex-col items-center justify-center rounded-2xl border border-dashed border-[var(--border-strong)] bg-[var(--subtle)]/40 px-6 py-12 text-center">
      <p className="text-sm font-medium text-[var(--ink)]">{title}</p>
      {description && <p className="mt-1 max-w-md text-xs text-[var(--muted)]">{description}</p>}
      {action && <div className="mt-4">{action}</div>}
    </div>
  );
}

/* ---------- Modal ---------- */
export function Modal({
  open,
  onClose,
  title,
  description,
  children,
}: {
  open: boolean;
  onClose: () => void;
  title: string;
  description?: string;
  children: ReactNode;
}) {
  if (!open) return null;
  return (
    <div
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/45 p-4 backdrop-blur-xs"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
    >
      <div className="w-full max-w-md rounded-2xl border border-[var(--border)] bg-[var(--surface)] p-5 shadow-xl">
        <div className="flex items-start justify-between gap-3">
          <div>
            <h3 className="text-base font-semibold text-[var(--ink)]">{title}</h3>
            {description && <p className="mt-0.5 text-xs text-[var(--muted)]">{description}</p>}
          </div>
          <Button variant="ghost" size="icon" onClick={onClose} aria-label="关闭">
            <X className="size-4" />
          </Button>
        </div>
        <div className="mt-4">{children}</div>
      </div>
    </div>
  );
}

/* ---------- Toast ---------- */
type ToastTone = 'success' | 'error' | 'warn' | 'info';

interface ToastItem {
  id: number;
  tone: ToastTone;
  message: string;
}

interface ToastCtx {
  push: (message: string, tone?: ToastTone) => void;
}

const ToastContext = createContext<ToastCtx | null>(null);

export function ToastProvider({ children }: { children: ReactNode }) {
  const [items, setItems] = useState<ToastItem[]>([]);

  const dismiss = useCallback((id: number) => {
    setItems((prev) => prev.filter((item) => item.id !== id));
  }, []);

  const push = useCallback((message: string, tone: ToastTone = 'info') => {
    const id = Date.now() + Math.random();
    setItems((prev) => [...prev.slice(-4), { id, tone, message }]);
    // 错误/警告停留更久（8s），避免长报错文案（如 10121 锁号说明）来不及看完
    const ttl = tone === 'error' ? 8500 : tone === 'warn' ? 6000 : 3800;
    window.setTimeout(() => {
      setItems((prev) => prev.filter((item) => item.id !== id));
    }, ttl);
  }, []);

  return (
    <ToastContext.Provider value={{ push }}>
      {children}
      <div className="pointer-events-none fixed right-4 bottom-4 z-[60] flex max-w-md flex-col gap-2">
        {items.map((item) => {
          const Icon =
            item.tone === 'success'
              ? CheckCircle2
              : item.tone === 'error'
                ? XCircle
                : item.tone === 'warn'
                  ? AlertTriangle
                  : Info;
          const toneStyle: Record<ToastTone, string> = {
            success: 'border-[var(--brand-border)] bg-[var(--surface)] text-[var(--brand-text)]',
            error: 'border-[var(--danger-border)] bg-[var(--surface)] text-[var(--danger-text)]',
            warn: 'border-[var(--warn-border)] bg-[var(--surface)] text-[var(--warn-text)]',
            info: 'border-[var(--border)] bg-[var(--surface)] text-[var(--ink)]',
          };
          return (
            <div
              key={item.id}
              className={cn(
                'pointer-events-auto flex items-start gap-2 rounded-xl border px-3.5 py-2.5 text-xs shadow-lg',
                toneStyle[item.tone],
              )}
            >
              <Icon className="mt-0.5 size-4 shrink-0" />
              <span className="flex-1 leading-relaxed whitespace-pre-wrap">{item.message}</span>
              <button
                type="button"
                onClick={() => dismiss(item.id)}
                className="ml-1 shrink-0 cursor-pointer opacity-60 hover:opacity-100"
                aria-label="关闭提示"
              >
                <X className="size-3.5" />
              </button>
            </div>
          );
        })}
      </div>
    </ToastContext.Provider>
  );
}

export function useToast() {
  const ctx = useContext(ToastContext);
  if (!ctx) throw new Error('useToast must be used inside ToastProvider');
  return ctx;
}
