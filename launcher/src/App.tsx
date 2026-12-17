import React, { useCallback, useEffect, useState } from "react";
import { bootVm, getDaemonStatus, shutdownVm } from "./api/tether";
import { ApkInspector } from "./components/ApkInspector";
import { AppLibrary } from "./components/AppLibrary";
import { KeymapperEditor } from "./components/KeymapperEditor";
import { LogcatViewer } from "./components/LogcatViewer";
import { Sidebar } from "./components/Sidebar";
import { VmSettings } from "./components/VmSettings";
import type { DaemonStatus, NavTab, ToastMessage } from "./types";

export const App: React.FC = () => {
  const [activeTab, setActiveTab] = useState<NavTab>("library");
  const [status, setStatus] = useState<DaemonStatus>({
    daemon_connected: false,
    vm_running: false,
    adb_connected: false,
    message: "Checking...",
  });
  const [vmBusy, setVmBusy] = useState(false);
  const [toasts, setToasts] = useState<ToastMessage[]>([]);

  const notify = useCallback(
    (kind: "success" | "error" | "info", rawText: string) => {
      let text = rawText;
      if (text.trim().startsWith("{")) {
        try {
          const parsed = JSON.parse(text) as { message?: string };
          if (typeof parsed.message === "string" && parsed.message.length > 0) {
            text = parsed.message;
          }
        } catch {
          // Keep original text if not valid JSON
        }
      }
      const id = `${Date.now()}-${Math.random()}`;
      setToasts((prev) => [...prev, { id, kind, text }]);
      setTimeout(() => {
        setToasts((prev) => prev.filter((t) => t.id !== id));
      }, 4200);
    },
    []
  );

  const refreshStatus = useCallback(async () => {
    try {
      const s = await getDaemonStatus();
      setStatus(s);
    } catch {
      // Ignore transient polling errors
    }
  }, []);

  useEffect(() => {
    void refreshStatus();
    const timer = setInterval(() => void refreshStatus(), 4000);
    return () => clearInterval(timer);
  }, [refreshStatus]);

  const handleToggleVm = async () => {
    setVmBusy(true);
    try {
      if (status.vm_running) {
        const msg = await shutdownVm("default");
        notify("info", msg);
      } else {
        const msg = await bootVm("default");
        notify("success", msg);
      }
      await refreshStatus();
    } catch (err) {
      notify("error", String(err));
    } finally {
      setVmBusy(false);
    }
  };

  return (
    <div className="app-shell">
      <Sidebar
        activeTab={activeTab}
        onSelectTab={setActiveTab}
        status={status}
        vmBusy={vmBusy}
        onToggleVm={() => void handleToggleVm()}
      />

      <main className="main-content">
        {activeTab === "library" && (
          <AppLibrary status={status} onNotify={notify} />
        )}
        {activeTab === "vm" && (
          <VmSettings
            status={status}
            onNotify={notify}
            onRefreshStatus={() => void refreshStatus()}
          />
        )}
        {activeTab === "inspector" && <ApkInspector onNotify={notify} />}
        {activeTab === "logcat" && <LogcatViewer onNotify={notify} />}
        {activeTab === "keymapper" && <KeymapperEditor onNotify={notify} />}
      </main>

      <div className="toast-stack">
        {toasts.map((t) => (
          <div key={t.id} className={`toast ${t.kind}`}>
            {t.text}
          </div>
        ))}
      </div>
    </div>
  );
};

export default App;
