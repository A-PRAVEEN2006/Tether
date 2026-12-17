import React, { useEffect, useState } from "react";
import { Plus, Save, Trash2 } from "lucide-react";
import { getKeymapperConfig, saveKeymapperConfig } from "../api/tether";
import type { KeyBinding, KeymapperConfig } from "../types";

interface KeymapperEditorProps {
  onNotify: (kind: "success" | "error" | "info", text: string) => void;
}

export const KeymapperEditor: React.FC<KeymapperEditorProps> = ({
  onNotify,
}) => {
  const [config, setConfig] = useState<KeymapperConfig>({
    enabled: true,
    profile_name: "default",
    mouse_aim_enabled: false,
    mouse_sensitivity: 1.0,
    gamepad_enabled: true,
    bindings: [],
  });
  const [saving, setSaving] = useState(false);

  useEffect(() => {
    void (async () => {
      try {
        const loaded = await getKeymapperConfig();
        setConfig(loaded);
      } catch (err) {
        onNotify("error", `Failed to load keymapper config: ${String(err)}`);
      }
    })();
  }, []);

  const handleSave = async () => {
    setSaving(true);
    try {
      const msg = await saveKeymapperConfig(config);
      onNotify("success", msg);
    } catch (err) {
      onNotify("error", `Failed to save keymapper config: ${String(err)}`);
    } finally {
      setSaving(false);
    }
  };

  const addBinding = () => {
    const next: KeyBinding = {
      id: `bind-${Date.now()}`,
      key: "F",
      action: "tap",
      x: 0.5,
      y: 0.5,
      description: "Custom Touch Tap",
    };
    setConfig({ ...config, bindings: [...config.bindings, next] });
  };

  const updateBinding = (
    id: string,
    patch: Partial<KeyBinding>
  ) => {
    setConfig({
      ...config,
      bindings: config.bindings.map((b) =>
        b.id === id ? { ...b, ...patch } : b
      ),
    });
  };

  const removeBinding = (id: string) => {
    setConfig({
      ...config,
      bindings: config.bindings.filter((b) => b.id !== id),
    });
  };

  return (
    <div className="page-scroll">
      <div className="page-header">
        <div>
          <h1 className="page-title">Keymapper & Gamepad</h1>
          <p className="page-subtitle">
            Map keyboard keys, mouse aim, and XInput controllers to Android
            touch coordinates.
          </p>
        </div>

        <div style={{ display: "flex", gap: 8 }}>
          <button className="btn" onClick={addBinding}>
            <Plus size={15} />
            Add Binding
          </button>
          <button
            className="btn btn-primary"
            onClick={() => void handleSave()}
            disabled={saving}
          >
            <Save size={15} />
            {saving ? "Saving..." : "Save Config"}
          </button>
        </div>
      </div>

      <div
        className="card"
        style={{
          display: "grid",
          gridTemplateColumns: "repeat(auto-fit, minmax(220px, 1fr))",
          gap: 16,
          marginBottom: 18,
        }}
      >
        <label style={{ display: "flex", alignItems: "center", gap: 8 }}>
          <input
            type="checkbox"
            checked={config.enabled}
            onChange={(e) =>
              setConfig({ ...config, enabled: e.target.checked })
            }
          />
          Enable Keymapper Overlay
        </label>

        <label style={{ display: "flex", alignItems: "center", gap: 8 }}>
          <input
            type="checkbox"
            checked={config.gamepad_enabled}
            onChange={(e) =>
              setConfig({ ...config, gamepad_enabled: e.target.checked })
            }
          />
          XInput Gamepad Passthrough
        </label>

        <label style={{ display: "flex", alignItems: "center", gap: 8 }}>
          <input
            type="checkbox"
            checked={config.mouse_aim_enabled}
            onChange={(e) =>
              setConfig({ ...config, mouse_aim_enabled: e.target.checked })
            }
          />
          Mouse-Look / Aim Capture
        </label>

        <div>
          <label
            style={{
              display: "flex",
              justifyContent: "space-between",
              fontSize: 12,
              color: "var(--text-secondary)",
            }}
          >
            <span>Mouse Sensitivity</span>
            <span className="mono">{config.mouse_sensitivity.toFixed(1)}x</span>
          </label>
          <input
            type="range"
            min={0.2}
            max={3.0}
            step={0.1}
            value={config.mouse_sensitivity}
            onChange={(e) =>
              setConfig({
                ...config,
                mouse_sensitivity: Number(e.target.value),
              })
            }
            style={{ width: "100%" }}
          />
        </div>
      </div>

      <div className="card">
        <div style={{ fontWeight: 600, marginBottom: 12 }}>
          Key-to-Touch Bindings ({config.bindings.length})
        </div>

        {config.bindings.length === 0 ? (
          <div style={{ color: "var(--text-muted)", fontSize: 13 }}>
            No bindings configured. Click "Add Binding" to create one.
          </div>
        ) : (
          <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
            {config.bindings.map((b) => (
              <div
                key={b.id}
                style={{
                  display: "grid",
                  gridTemplateColumns: "90px 150px 85px 85px 1fr 38px",
                  gap: 8,
                  alignItems: "center",
                }}
              >
                <input
                  className="input mono"
                  value={b.key}
                  onChange={(e) => updateBinding(b.id, { key: e.target.value })}
                  title="Key"
                />
                <select
                  className="select"
                  value={b.action}
                  onChange={(e) =>
                    updateBinding(b.id, { action: e.target.value })
                  }
                >
                  <option value="tap">Tap</option>
                  <option value="hold">Hold</option>
                  <option value="touch_swipe_up">Swipe Up</option>
                  <option value="touch_swipe_down">Swipe Down</option>
                  <option value="touch_swipe_left">Swipe Left</option>
                  <option value="touch_swipe_right">Swipe Right</option>
                </select>
                <input
                  className="input mono"
                  type="number"
                  step={0.05}
                  min={0}
                  max={1}
                  value={b.x}
                  onChange={(e) =>
                    updateBinding(b.id, { x: Number(e.target.value) })
                  }
                  title="Normalized X (0..1)"
                />
                <input
                  className="input mono"
                  type="number"
                  step={0.05}
                  min={0}
                  max={1}
                  value={b.y}
                  onChange={(e) =>
                    updateBinding(b.id, { y: Number(e.target.value) })
                  }
                  title="Normalized Y (0..1)"
                />
                <input
                  className="input"
                  value={b.description}
                  onChange={(e) =>
                    updateBinding(b.id, { description: e.target.value })
                  }
                  placeholder="Description"
                />
                <button
                  className="btn btn-danger btn-sm"
                  onClick={() => removeBinding(b.id)}
                  title="Remove binding"
                >
                  <Trash2 size={14} />
                </button>
              </div>
            ))}
          </div>
        )}
      </div>
    </div>
  );
};
