import React from "react";
import {
  Cpu,
  FileSearch,
  Gamepad2,
  Grid,
  Play,
  Square,
  Terminal,
} from "lucide-react";
import type { DaemonStatus, NavTab } from "../types";

interface SidebarProps {
  activeTab: NavTab;
  onSelectTab: (tab: NavTab) => void;
  status: DaemonStatus;
  vmBusy: boolean;
  onToggleVm: () => void;
}

const NAV_ITEMS: { id: NavTab; label: string; icon: React.ReactNode }[] = [
  { id: "library", label: "App Library", icon: <Grid size={17} /> },
  { id: "vm", label: "VM & Settings", icon: <Cpu size={17} /> },
  { id: "inspector", label: "APK Inspector", icon: <FileSearch size={17} /> },
  { id: "logcat", label: "Live Logcat", icon: <Terminal size={17} /> },
  { id: "keymapper", label: "Keymapper", icon: <Gamepad2 size={17} /> },
];

export const Sidebar: React.FC<SidebarProps> = ({
  activeTab,
  onSelectTab,
  status,
  vmBusy,
  onToggleVm,
}) => {
  return (
    <aside className="sidebar">
      <div>
        <div className="brand">
          <div className="brand-logo" style={{ background: "transparent", padding: 0 }}>
            <svg width="36" height="36" viewBox="0 0 64 64" fill="none" xmlns="http://www.w3.org/2000/svg">
              <defs>
                <linearGradient id="tetherBg" x1="0" y1="0" x2="64" y2="64" gradientUnits="userSpaceOnUse">
                  <stop offset="0%" stopColor="#0F172A" />
                  <stop offset="100%" stopColor="#1E293B" />
                </linearGradient>
                <linearGradient id="tetherAccent" x1="12" y1="12" x2="52" y2="52" gradientUnits="userSpaceOnUse">
                  <stop offset="0%" stopColor="#38BDF8" />
                  <stop offset="100%" stopColor="#2563EB" />
                </linearGradient>
              </defs>
              <rect x="2" y="2" width="60" height="60" rx="16" fill="url(#tetherBg)" stroke="#38BDF8" strokeOpacity="0.35" strokeWidth="2" />
              <rect x="14" y="16" width="22" height="22" rx="6" stroke="url(#tetherAccent)" strokeWidth="4.5" />
              <rect x="28" y="26" width="22" height="22" rx="6" stroke="#38BDF8" strokeWidth="4.5" />
              <circle cx="32" cy="32" r="3.5" fill="#E0F2FE" />
            </svg>
          </div>
          <div>
            <div className="brand-title">Tether</div>
            <div className="brand-sub">Android App Runner</div>
          </div>
        </div>

        <nav className="nav-list">
          {NAV_ITEMS.map((item) => (
            <button
              key={item.id}
              className={`nav-item ${activeTab === item.id ? "active" : ""}`}
              onClick={() => onSelectTab(item.id)}
            >
              {item.icon}
              <span>{item.label}</span>
            </button>
          ))}
        </nav>
      </div>

      <div className="vm-status-card">
        <div className="status-row">
          <span style={{ color: "var(--text-secondary)" }}>Android VM</span>
          <span
            className={`status-pill ${
              status.vm_running
                ? status.adb_connected
                  ? "online"
                  : "booting"
                : "offline"
            }`}
          >
            <span className="dot" />
            {status.vm_running
              ? status.adb_connected
                ? "Ready"
                : "Booting Android..."
              : "Stopped"}
          </span>
        </div>

        <div className="status-row">
          <span style={{ color: "var(--text-secondary)" }}>ADB Bridge</span>
          <span
            style={{
              color: status.adb_connected
                ? "var(--success)"
                : "var(--text-muted)",
              fontWeight: 500,
            }}
          >
            {status.adb_connected ? "Connected" : "Offline"}
          </span>
        </div>

        <div className="status-row">
          <span style={{ color: "var(--text-secondary)" }}>tetherd IPC</span>
          <span
            style={{
              color: status.daemon_connected
                ? "var(--accent)"
                : "var(--text-muted)",
              fontWeight: 500,
            }}
          >
            {status.daemon_connected ? ":4450" : "CLI Mode"}
          </span>
        </div>

        <button
          className={`btn ${status.vm_running ? "btn-danger" : "btn-primary"}`}
          onClick={onToggleVm}
          disabled={vmBusy}
          style={{ width: "100%", marginTop: 2 }}
        >
          {status.vm_running ? <Square size={14} /> : <Play size={14} />}
          {vmBusy
            ? "Working..."
            : status.vm_running
              ? "Stop VM"
              : "Start VM"}
        </button>
      </div>
    </aside>
  );
};
