import { useQuery, useQueryClient } from '@tanstack/react-query';
import { type ReactNode, useEffect } from 'react';
import { Navigate, Route, Routes, useLocation, useNavigate } from 'react-router-dom';
import { ApiError, api, CONSOLE_AUTH_EVENT } from '@/api/client';
import { Layout } from '@/components/Layout';
import { Spinner } from '@/components/ui';
import { AccountsPage } from '@/pages/AccountsPage';
import { AuditPage } from '@/pages/AuditPage';
import { DashboardPage } from '@/pages/DashboardPage';
import { LoginPage } from '@/pages/LoginPage';
import { RunStudioPage } from '@/pages/RunStudioPage';
import { SchedulePage } from '@/pages/SchedulePage';
import { SettingsPage } from '@/pages/SettingsPage';

function AuthGate({ children }: { children: ReactNode }) {
  const {
    data: me,
    isPending,
    isError,
    error,
  } = useQuery({
    queryKey: ['me'],
    queryFn: () => api.me(),
    retry: false,
  });

  if (isPending) {
    return (
      <div className="flex min-h-full items-center justify-center bg-[var(--canvas)]">
        <Spinner label="正在检查会话状态…" />
      </div>
    );
  }

  if (isError || !me || !me.loggedIn) {
    if (error instanceof ApiError && error.status === 401 && error.kind === 'console_auth') {
      return <Navigate to="/login" replace />;
    }
    return <Navigate to="/login" replace />;
  }

  return <>{children}</>;
}

export default function App() {
  const navigate = useNavigate();
  const location = useLocation();
  const queryClient = useQueryClient();

  useEffect(() => {
    const onConsoleAuth = () => {
      queryClient.clear();
      if (location.pathname !== '/login') {
        navigate('/login', { replace: true });
      }
    };
    window.addEventListener(CONSOLE_AUTH_EVENT, onConsoleAuth);
    return () => window.removeEventListener(CONSOLE_AUTH_EVENT, onConsoleAuth);
  }, [navigate, location.pathname, queryClient]);

  return (
    <Routes>
      <Route path="/login" element={<LoginPage />} />
      <Route
        element={
          <AuthGate>
            <Layout />
          </AuthGate>
        }
      >
        <Route path="/" element={<DashboardPage />} />
        <Route path="/run" element={<RunStudioPage />} />
        <Route path="/accounts" element={<AccountsPage />} />
        <Route path="/audit" element={<AuditPage />} />
        <Route path="/schedule" element={<SchedulePage />} />
        <Route path="/settings" element={<SettingsPage />} />
      </Route>
      <Route path="*" element={<Navigate to="/" replace />} />
    </Routes>
  );
}
