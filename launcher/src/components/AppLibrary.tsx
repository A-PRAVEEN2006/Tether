import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { listen } from "@tauri-apps/api/event";
import {
  AppWindow,
  BookmarkPlus,
  PackagePlus,
  RefreshCw,
  Search,
  Trash2,
  UploadCloud,
} from "lucide-react";
import {
  createShortcut,
  installApk,
  isTauri,
  launchApp,
  listApps,
  uninstallApp,
} from "../api/tether";
import type { AppEntry, DaemonStatus } from "../types";

interface AppLibraryProps {
  status: DaemonStatus;
  onNotify: (kind: "success" | "error" | "info", text: string) => void;
}

export const AppLibrary: React.FC<AppLibraryProps> = ({ status, onNotify }) => {
  const isBooting = status.vm_running && !status.adb_connected;
  const bootingTooltip = "Booting Android... Please wait until ADB is ready.";
  const [apps, setApps] = useState<AppEntry[]>([]);
  const [loading, setLoading] = useState(false);
  const [installing, setInstalling] = useState(false);
  const [dragging, setDragging] = useState(false);
  const [search, setSearch] = useState("");
  const [includeSystem, setIncludeSystem] = useState(false);
  const [shortcutTarget, setShortcutTarget] = useState<
    "desktop" | "start_menu" | "both"
  >("both");

  const isBootingRef = useRef(isBooting);
  isBootingRef.current = isBooting;
  const prevAdbConnectedRef = useRef(status.adb_connected);

  const refreshApps = useCallback(async () => {
    setLoading(true);
    try {
      const list = await listApps(includeSystem);
      setApps(list);
    } catch (err) {
      onNotify("error", `Failed to load apps: ${String(err)}`);
    } finally {
      setLoading(false);
    }
  }, [includeSystem, onNotify]);

  useEffect(() => {
    void refreshApps();
  }, [refreshApps]);

  useEffect(() => {
    if (status.adb_connected && !prevAdbConnectedRef.current) {
      void refreshApps();
    }
    prevAdbConnectedRef.current = status.adb_connected;
  }, [status.adb_connected, refreshApps]);

  const handleInstallPath = useCallback(
    async (filePath: string) => {
      if (isBootingRef.current) {
        onNotify("info", bootingTooltip);
        return;
      }
      const lower = filePath.toLowerCase();
      if (!lower.endsWith(".apk") && !lower.endsWith(".xapk")) {
        onNotify("error", "Please select a valid .apk or .xapk file.");
        return;
      }
      setInstalling(true);
      onNotify("info", `Installing ${filePath.split(/[\\/]/).pop()}...`);
      try {
        const msg = await installApk(filePath);
        onNotify("success", msg || "APK installed successfully.");
        await refreshApps();
      } catch (err) {
        onNotify("error", `Install failed: ${String(err)}`);
      } finally {
        setInstalling(false);
      }
    },
    [onNotify, refreshApps]
  );

  // Listen for Tauri v2 native drag-drop events so we get the full filesystem path
  useEffect(() => {
    if (!isTauri()) return;
    let unlistenDrop: (() => void) | undefined;
    let unlistenEnter: (() => void) | undefined;
    let unlistenLeave: (() => void) | undefined;

    void (async () => {
      unlistenEnter = await listen("tauri://drag-enter", () =>
        setDragging(true)
      );
      unlistenLeave = await listen("tauri://drag-leave", () =>
        setDragging(false)
      );
      unlistenDrop = await listen<{ paths: string[] }>(
        "tauri://drag-drop",
        (event) => {
          setDragging(false);
          const first = event.payload?.paths?.[0];
          if (first) {
            void handleInstallPath(first);
          }
        }
      );
    })();

    return () => {
      unlistenDrop?.();
      unlistenEnter?.();
      unlistenLeave?.();
    };
  }, [handleInstallPath]);

  const handleBrowseApk = async () => {
    if (!isTauri()) {
      onNotify("info", "File picker is available in the Tauri desktop app.");
      return;
    }
    const selected = await open({
      multiple: false,
      filters: [{ name: "Android Packages", extensions: ["apk", "xapk"] }],
    });
    if (typeof selected === "string") {
      await handleInstallPath(selected);
    }
  };

  const handleLaunch = async (pkg: string) => {
    try {
      const res = await launchApp(pkg);
      onNotify("success", res);
    } catch (err) {
      onNotify("error", `Launch failed: ${String(err)}`);
    }
  };

  const handleShortcut = async (app: AppEntry) => {
    try {
      const res = await createShortcut(
        app.package,
        app.label,
        shortcutTarget
      );
      onNotify("success", res);
    } catch (err) {
      onNotify("error", `Shortcut creation failed: ${String(err)}`);
    }
  };

  const handleUninstall = async (app: AppEntry) => {
    try {
      const res = await uninstallApp(app.package);
      onNotify("success", res);
      await refreshApps();
    } catch (err) {
      onNotify("error", `Uninstall failed: ${String(err)}`);
    }
  };

  const filtered = useMemo(() => {
    const q = search.trim().toLowerCase();
    if (!q) return apps;
    return apps.filter(
      (a) =>
        a.label.toLowerCase().includes(q) ||
        a.package.toLowerCase().includes(q)
    );
  }, [apps, search]);

  return (
    <div className="page-scroll">
      <div className="page-header">
        <div>
          <h1 className="page-title">App Library</h1>
          <p className="page-subtitle">
            Launch installed Android apps in standalone Windows windows or
            sideload APK / XAPK bundles.
          </p>
        </div>

        <div style={{ display: "flex", gap: 10, alignItems: "center" }}>
          <select
            className="select"
            value={shortcutTarget}
            onChange={(e) =>
              setShortcutTarget(
                e.target.value as "desktop" | "start_menu" | "both"
              )
            }
            style={{ width: 175 }}
            title="Default shortcut destination"
          >
            <option value="both">Desktop + Start Menu</option>
            <option value="desktop">Desktop Only</option>
            <option value="start_menu">Start Menu Only</option>
          </select>

          <button
            className="btn"
            onClick={() => void refreshApps()}
            disabled={loading}
          >
            <RefreshCw size={15} />
            {loading ? "Refreshing..." : "Refresh"}
          </button>

          <button
            className="btn btn-primary"
            onClick={() => void handleBrowseApk()}
            disabled={installing || isBooting}
            title={isBooting ? bootingTooltip : "Sideload an .apk or .xapk file"}
          >
            <PackagePlus size={15} />
            {installing
              ? "Installing..."
              : isBooting
                ? "Booting Android..."
                : "Sideload APK / XAPK"}
          </button>
        </div>
      </div>

      {isBooting && (
        <div
          className="card"
          style={{
            marginBottom: 16,
            padding: "12px 16px",
            borderColor: "rgba(251, 191, 36, 0.35)",
            background: "rgba(251, 191, 36, 0.08)",
            display: "flex",
            alignItems: "center",
            justifyContent: "space-between",
          }}
        >
          <span style={{ fontSize: 13, color: "var(--warning)" }}>
            Booting Android... Install and Launch actions will unlock as soon as
            Android finishes booting.
          </span>
          <span className="status-pill booting">
            <span className="dot" />
            Booting Android...
          </span>
        </div>
      )}

      <div
        className={`dropzone ${dragging ? "dragging" : ""}`}
        onClick={() => void handleBrowseApk()}
        onDragOver={(e) => {
          e.preventDefault();
          setDragging(true);
        }}
        onDragLeave={() => setDragging(false)}
        onDrop={(e) => {
          e.preventDefault();
          setDragging(false);
        }}
      >
        <UploadCloud
          size={28}
          style={{ color: "var(--accent)", marginBottom: 6 }}
        />
        <div style={{ fontWeight: 600, fontSize: 14 }}>
          {installing
            ? "Installing package into Android VM..."
            : "Drag & drop .apk or .xapk here to sideload"}
        </div>
        <div style={{ fontSize: 12, color: "var(--text-secondary)", marginTop: 2 }}>
          Supports split APKs (.xapk) via adb install-multiple, or click to
          browse.
        </div>
      </div>

      <div
        style={{
          display: "flex",
          alignItems: "center",
          gap: 10,
          marginBottom: 16,
        }}
      >
        <div style={{ position: "relative", flex: 1, maxWidth: 360 }}>
          <Search
            size={15}
            style={{
              position: "absolute",
              left: 10,
              top: "50%",
              transform: "translateY(-50%)",
              color: "var(--text-muted)",
            }}
          />
          <input
            className="input"
            style={{ paddingLeft: 32 }}
            placeholder="Filter apps by name or package..."
            value={search}
            onChange={(e) => setSearch(e.target.value)}
          />
        </div>
        <span className="badge">{filtered.length} apps</span>
        <label
          style={{
            display: "flex",
            alignItems: "center",
            gap: 6,
            fontSize: 13,
            color: "var(--text-secondary)",
            cursor: "pointer",
            marginLeft: "auto",
          }}
        >
          <input
            type="checkbox"
            checked={includeSystem}
            onChange={(e) => setIncludeSystem(e.target.checked)}
          />
          Show System Apps
        </label>
      </div>

      {filtered.length === 0 ? (
        <div className="card" style={{ textAlign: "center", padding: 36 }}>
          <div style={{ fontWeight: 600, marginBottom: 4 }}>
            No Android apps found
          </div>
          <div style={{ color: "var(--text-secondary)", fontSize: 13 }}>
            Start the Android VM and connect ADB, or drag an APK/XAPK above to
            sideload your first app.
          </div>
        </div>
      ) : (
        <div className="app-grid">
          {filtered.map((app) => (
            <div key={app.package} className="app-card">
              <div style={{ display: "flex", gap: 12, alignItems: "center" }}>
                <div className="app-icon">
                  {app.icon ? (
                    <img
                      src={app.icon}
                      alt={app.label}
                      style={{
                        width: 38,
                        height: 38,
                        borderRadius: 10,
                        objectFit: "cover",
                      }}
                    />
                  ) : (
                    (app.label || app.package).slice(0, 1).toUpperCase()
                  )}
                </div>
                <div style={{ minWidth: 0 }}>
                  <div
                    style={{
                      fontWeight: 600,
                      fontSize: 14.5,
                      whiteSpace: "nowrap",
                      overflow: "hidden",
                      textOverflow: "ellipsis",
                    }}
                  >
                    {app.label}
                  </div>
                  <div
                    className="mono"
                    style={{
                      fontSize: 11.5,
                      color: "var(--text-secondary)",
                      whiteSpace: "nowrap",
                      overflow: "hidden",
                      textOverflow: "ellipsis",
                    }}
                  >
                    {app.package}
                  </div>
                </div>
              </div>

              <div
                style={{
                  display: "flex",
                  alignItems: "center",
                  justifyContent: "space-between",
                  gap: 8,
                }}
              >
                <button
                  className="btn btn-primary btn-sm"
                  style={{ flex: 1 }}
                  onClick={() => void handleLaunch(app.package)}
                  disabled={isBooting}
                  title={isBooting ? bootingTooltip : "Launch in native Windows window"}
                >
                  <AppWindow size={14} />
                  {isBooting ? "Booting..." : "Launch Window"}
                </button>
                <button
                  className="btn btn-sm"
                  title="Create Start Menu / Desktop shortcut"
                  onClick={() => void handleShortcut(app)}
                >
                  <BookmarkPlus size={14} />
                </button>
                <button
                  className="btn btn-sm"
                  title="Uninstall app"
                  disabled={!status.adb_connected}
                  onClick={() => void handleUninstall(app)}
                >
                  <Trash2 size={14} />
                </button>
              </div>
            </div>
          ))}
        </div>
      )}
    </div>
  );
};
