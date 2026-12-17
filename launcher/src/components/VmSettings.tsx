import React, { useEffect, useState } from "react";
import {
  Camera,
  Cpu,
  HardDrive,
  Play,
  RotateCcw,
  Save,
  Square,
} from "lucide-react";
import {
  bootVm,
  getVmProfile,
  loadSnapshot,
  saveSnapshot,
  saveVmProfile,
  shutdownVm,
} from "../api/tether";
import type { DaemonStatus, VmProfile } from "../types";

interface VmSettingsProps {
  status: DaemonStatus;
  onNotify: (kind: "success" | "error" | "info", text: string) => void;
  onRefreshStatus: () => void;
}

export const VmSettings: React.FC<VmSettingsProps> = ({
  status,
  onNotify,
  onRefreshStatus,
}) => {
  const [profile, setProfile] = useState<VmProfile>({
    name: "default",
    cpus: 4,
    memory_mb: 4096,
    disk_image: "data/profiles/default/android.qcow2",
    adb_port: 15555,
    qmp_port: 4444,
    gpu_mode: "virgl",
    headless: true,
    fps_limit: 60,
  });
  const [snapshotTag, setSnapshotTag] = useState("clean-boot");
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    void (async () => {
      try {
        const loaded = await getVmProfile("default");
        setProfile(loaded);
      } catch (err) {
        onNotify("error", `Could not load VM profile: ${String(err)}`);
      }
    })();
  }, []);

  const handleSaveProfile = async () => {
    setBusy(true);
    try {
      const msg = await saveVmProfile(profile);
      onNotify("success", msg);
    } catch (err) {
      onNotify("error", `Failed to save profile: ${String(err)}`);
    } finally {
      setBusy(false);
    }
  };

  const handleBoot = async () => {
    setBusy(true);
    try {
      const msg = await bootVm(profile.name);
      onNotify("success", msg);
      onRefreshStatus();
    } catch (err) {
      onNotify("error", `Boot failed: ${String(err)}`);
    } finally {
      setBusy(false);
    }
  };

  const handleShutdown = async () => {
    setBusy(true);
    try {
      const msg = await shutdownVm(profile.name);
      onNotify("info", msg);
      onRefreshStatus();
    } catch (err) {
      onNotify("error", `Shutdown failed: ${String(err)}`);
    } finally {
      setBusy(false);
    }
  };

  const handleSaveSnapshot = async () => {
    if (!snapshotTag.trim()) return;
    setBusy(true);
    try {
      const msg = await saveSnapshot(snapshotTag.trim());
      onNotify("success", msg);
    } catch (err) {
      onNotify("error", `Snapshot save failed: ${String(err)}`);
    } finally {
      setBusy(false);
    }
  };

  const handleLoadSnapshot = async () => {
    if (!snapshotTag.trim()) return;
    setBusy(true);
    try {
      const msg = await loadSnapshot(snapshotTag.trim());
      onNotify("success", msg);
    } catch (err) {
      onNotify("error", `Snapshot load failed: ${String(err)}`);
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="page-scroll">
      <div className="page-header">
        <div>
          <h1 className="page-title">VM Profile & Settings</h1>
          <p className="page-subtitle">
            Configure QEMU + WHPX resources, GPU acceleration, and QMP
            snapshots.
          </p>
        </div>

        <div style={{ display: "flex", gap: 10 }}>
          {status.vm_running ? (
            <button
              className="btn btn-danger"
              onClick={() => void handleShutdown()}
              disabled={busy}
            >
              <Square size={15} />
              Stop VM
            </button>
          ) : (
            <button
              className="btn btn-primary"
              onClick={() => void handleBoot()}
              disabled={busy}
            >
              <Play size={15} />
              Start VM
            </button>
          )}
          <button
            className="btn"
            onClick={() => void handleSaveProfile()}
            disabled={busy}
          >
            <Save size={15} />
            Save Profile
          </button>
        </div>
      </div>

      <div
        style={{
          display: "grid",
          gridTemplateColumns: "repeat(auto-fit, minmax(340px, 1fr))",
          gap: 16,
        }}
      >
        <div className="card">
          <div
            style={{
              display: "flex",
              alignItems: "center",
              gap: 8,
              fontWeight: 600,
              marginBottom: 14,
            }}
          >
            <Cpu size={17} style={{ color: "var(--accent)" }} />
            Compute & GPU
          </div>

          <div style={{ display: "flex", flexDirection: "column", gap: 14 }}>
            <div>
              <label
                style={{
                  display: "flex",
                  justifyContent: "space-between",
                  fontSize: 12.5,
                  color: "var(--text-secondary)",
                  marginBottom: 6,
                }}
              >
                <span>vCPU Cores</span>
                <span className="mono" style={{ color: "var(--text-primary)" }}>
                  {profile.cpus} cores
                </span>
              </label>
              <input
                type="range"
                min={1}
                max={16}
                value={profile.cpus}
                onChange={(e) =>
                  setProfile({ ...profile, cpus: Number(e.target.value) })
                }
                style={{ width: "100%" }}
              />
            </div>

            <div>
              <label
                style={{
                  display: "flex",
                  justifyContent: "space-between",
                  fontSize: 12.5,
                  color: "var(--text-secondary)",
                  marginBottom: 6,
                }}
              >
                <span>Memory (RAM)</span>
                <span className="mono" style={{ color: "var(--text-primary)" }}>
                  {profile.memory_mb} MB
                </span>
              </label>
              <input
                type="range"
                min={1024}
                max={16384}
                step={512}
                value={profile.memory_mb}
                onChange={(e) =>
                  setProfile({ ...profile, memory_mb: Number(e.target.value) })
                }
                style={{ width: "100%" }}
              />
            </div>

            <div>
              <label
                style={{
                  display: "block",
                  fontSize: 12.5,
                  color: "var(--text-secondary)",
                  marginBottom: 6,
                }}
              >
                GPU Acceleration Mode
              </label>
              <select
                className="select"
                value={profile.gpu_mode}
                onChange={(e) =>
                  setProfile({ ...profile, gpu_mode: e.target.value })
                }
              >
                <option value="virgl">
                  VirGL / ANGLE Hardware Acceleration
                </option>
                <option value="swift_shader">
                  SwiftShader Software Fallback
                </option>
              </select>
            </div>

            <div>
              <label
                style={{
                  display: "block",
                  fontSize: 12.5,
                  color: "var(--text-secondary)",
                  marginBottom: 6,
                }}
              >
                FPS Limiter
              </label>
              <select
                className="select"
                value={profile.fps_limit ?? 60}
                onChange={(e) =>
                  setProfile({ ...profile, fps_limit: Number(e.target.value) })
                }
              >
                <option value={15}>15 FPS (Power Saver)</option>
                <option value={30}>30 FPS</option>
                <option value={45}>45 FPS</option>
                <option value={60}>60 FPS (Default)</option>
                <option value={90}>90 FPS</option>
                <option value={120}>120 FPS</option>
                <option value={0}>Unlimited</option>
              </select>
            </div>

            <label
              style={{
                display: "flex",
                alignItems: "center",
                gap: 8,
                fontSize: 13,
                cursor: "pointer",
              }}
            >
              <input
                type="checkbox"
                checked={profile.headless}
                onChange={(e) =>
                  setProfile({ ...profile, headless: e.target.checked })
                }
              />
              Run QEMU headless (per-app native windows; uncheck for Display #0 Window to view FLAG_SECURE apps)
            </label>
          </div>
        </div>

        <div className="card">
          <div
            style={{
              display: "flex",
              alignItems: "center",
              gap: 8,
              fontWeight: 600,
              marginBottom: 14,
            }}
          >
            <HardDrive size={17} style={{ color: "var(--accent)" }} />
            Storage, Ports & Snapshots
          </div>

          <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
            <div>
              <label
                style={{
                  display: "block",
                  fontSize: 12.5,
                  color: "var(--text-secondary)",
                  marginBottom: 5,
                }}
              >
                Disk Image (.qcow2)
              </label>
              <input
                className="input mono"
                value={profile.disk_image}
                onChange={(e) =>
                  setProfile({ ...profile, disk_image: e.target.value })
                }
              />
            </div>

            <div style={{ display: "grid", gridTemplateColumns: "1fr 1fr", gap: 10 }}>
              <div>
                <label
                  style={{
                    display: "block",
                    fontSize: 12.5,
                    color: "var(--text-secondary)",
                    marginBottom: 5,
                  }}
                >
                  ADB Port
                </label>
                <input
                  className="input mono"
                  type="number"
                  value={profile.adb_port}
                  onChange={(e) =>
                    setProfile({
                      ...profile,
                      adb_port: Number(e.target.value),
                    })
                  }
                />
              </div>
              <div>
                <label
                  style={{
                    display: "block",
                    fontSize: 12.5,
                    color: "var(--text-secondary)",
                    marginBottom: 5,
                  }}
                >
                  QMP Port
                </label>
                <input
                  className="input mono"
                  type="number"
                  value={profile.qmp_port}
                  onChange={(e) =>
                    setProfile({
                      ...profile,
                      qmp_port: Number(e.target.value),
                    })
                  }
                />
              </div>
            </div>

            <hr
              style={{
                border: 0,
                borderTop: "1px solid var(--border-subtle)",
                margin: "4px 0",
              }}
            />

            <div>
              <label
                style={{
                  display: "block",
                  fontSize: 12.5,
                  color: "var(--text-secondary)",
                  marginBottom: 6,
                }}
              >
                QMP Snapshot Tag (Instant Resume)
              </label>
              <div style={{ display: "flex", gap: 8 }}>
                <input
                  className="input mono"
                  value={snapshotTag}
                  onChange={(e) => setSnapshotTag(e.target.value)}
                  placeholder="snapshot-tag"
                />
                <button
                  className="btn"
                  onClick={() => void handleSaveSnapshot()}
                  disabled={busy}
                >
                  <Camera size={14} />
                  Save
                </button>
                <button
                  className="btn"
                  onClick={() => void handleLoadSnapshot()}
                  disabled={busy}
                >
                  <RotateCcw size={14} />
                  Load
                </button>
              </div>
            </div>
          </div>
        </div>
      </div>
    </div>
  );
};
