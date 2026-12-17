import React, { useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { FileSearch, ShieldAlert, Cpu } from "lucide-react";
import { inspectApk, isTauri } from "../api/tether";
import type { ApkMetadata } from "../types";

interface ApkInspectorProps {
  onNotify: (kind: "success" | "error" | "info", text: string) => void;
}

export const ApkInspector: React.FC<ApkInspectorProps> = ({ onNotify }) => {
  const [apkPath, setApkPath] = useState("");
  const [meta, setMeta] = useState<ApkMetadata | null>(null);
  const [loading, setLoading] = useState(false);

  const runInspect = async (path: string) => {
    if (!path.trim()) return;
    setLoading(true);
    try {
      const result = await inspectApk(path.trim());
      setMeta(result);
    } catch (err) {
      onNotify("error", `Inspection failed: ${String(err)}`);
    } finally {
      setLoading(false);
    }
  };

  const handleBrowse = async () => {
    if (!isTauri()) {
      onNotify("info", "File picker is available in the Tauri desktop app.");
      return;
    }
    const selected = await open({
      multiple: false,
      filters: [{ name: "Android Packages", extensions: ["apk", "xapk"] }],
    });
    if (typeof selected === "string") {
      setApkPath(selected);
      await runInspect(selected);
    }
  };

  return (
    <div className="page-scroll">
      <div className="page-header">
        <div>
          <h1 className="page-title">APK Inspector</h1>
          <p className="page-subtitle">
            Inspect package metadata, SDK targets, ABIs, and requested
            permissions before sideloading.
          </p>
        </div>

        <button
          className="btn btn-primary"
          onClick={() => void handleBrowse()}
          disabled={loading}
        >
          <FileSearch size={15} />
          {loading ? "Inspecting..." : "Select APK / XAPK"}
        </button>
      </div>

      <div
        className="card"
        style={{ display: "flex", gap: 10, marginBottom: 18 }}
      >
        <input
          className="input mono"
          placeholder="C:\path\to\app.apk"
          value={apkPath}
          onChange={(e) => setApkPath(e.target.value)}
        />
        <button
          className="btn"
          onClick={() => void runInspect(apkPath)}
          disabled={loading || !apkPath.trim()}
        >
          Inspect
        </button>
      </div>

      {meta ? (
        <div
          style={{
            display: "grid",
            gridTemplateColumns: "repeat(auto-fit, minmax(320px, 1fr))",
            gap: 16,
          }}
        >
          <div className="card">
            <div style={{ fontWeight: 600, marginBottom: 12 }}>
              Manifest Summary
            </div>
            <div style={{ display: "flex", flexDirection: "column", gap: 8, fontSize: 13 }}>
              <div style={{ display: "flex", justifyContent: "space-between" }}>
                <span style={{ color: "var(--text-secondary)" }}>Package</span>
                <span className="mono">{meta.package_name || "—"}</span>
              </div>
              <div style={{ display: "flex", justifyContent: "space-between" }}>
                <span style={{ color: "var(--text-secondary)" }}>Version</span>
                <span className="mono">
                  {meta.version_name || "—"} ({meta.version_code || "0"})
                </span>
              </div>
              <div style={{ display: "flex", justifyContent: "space-between" }}>
                <span style={{ color: "var(--text-secondary)" }}>SDK (min / target)</span>
                <span className="mono">
                  {meta.min_sdk || "?"} / {meta.target_sdk || "?"}
                </span>
              </div>
              <div style={{ display: "flex", justifyContent: "space-between" }}>
                <span style={{ color: "var(--text-secondary)" }}>Launch Activity</span>
                <span className="mono">{meta.launchable_activity || "—"}</span>
              </div>
              <div style={{ display: "flex", justifyContent: "space-between" }}>
                <span style={{ color: "var(--text-secondary)" }}>File Size</span>
                <span className="mono">
                  {(meta.file_size_bytes / (1024 * 1024)).toFixed(2)} MB
                </span>
              </div>
            </div>

            <div
              style={{
                display: "flex",
                alignItems: "center",
                gap: 6,
                marginTop: 16,
                marginBottom: 8,
                fontWeight: 600,
              }}
            >
              <Cpu size={15} style={{ color: "var(--accent)" }} />
              Native ABIs
            </div>
            <div style={{ display: "flex", flexWrap: "wrap", gap: 6 }}>
              {meta.abis.length > 0 ? (
                meta.abis.map((abi) => (
                  <span key={abi} className="badge mono">
                    {abi}
                  </span>
                ))
              ) : (
                <span style={{ color: "var(--text-muted)", fontSize: 12.5 }}>
                  Architecture-independent (no native libraries)
                </span>
              )}
            </div>
          </div>

          <div className="card">
            <div
              style={{
                display: "flex",
                alignItems: "center",
                justifyContent: "space-between",
                marginBottom: 12,
              }}
            >
              <span style={{ display: "flex", alignItems: "center", gap: 6, fontWeight: 600 }}>
                <ShieldAlert size={16} style={{ color: "var(--warning)" }} />
                Permissions
              </span>
              <span className="badge">{meta.permissions.length}</span>
            </div>

            <div
              style={{
                maxHeight: 320,
                overflowY: "auto",
                display: "flex",
                flexDirection: "column",
                gap: 6,
              }}
            >
              {meta.permissions.length > 0 ? (
                meta.permissions.map((perm) => (
                  <div
                    key={perm}
                    className="mono"
                    style={{
                      fontSize: 12,
                      padding: "6px 9px",
                      borderRadius: 6,
                      background: "rgba(255,255,255,0.03)",
                      border: "1px solid var(--border-subtle)",
                    }}
                  >
                    {perm}
                  </div>
                ))
              ) : (
                <div style={{ color: "var(--text-muted)", fontSize: 13 }}>
                  No permissions declared.
                </div>
              )}
            </div>
          </div>
        </div>
      ) : (
        <div className="card" style={{ textAlign: "center", padding: 36 }}>
          <div style={{ color: "var(--text-secondary)" }}>
            Choose an APK or XAPK file above to inspect its manifest, ABIs, and
            permissions.
          </div>
        </div>
      )}
    </div>
  );
};
