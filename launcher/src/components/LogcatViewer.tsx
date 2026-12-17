import React, { useEffect, useMemo, useRef, useState } from "react";
import { Pause, Play, Search, Trash2 } from "lucide-react";
import { onLogcatLine, startLogcat, stopLogcat } from "../api/tether";

interface LogcatViewerProps {
  onNotify: (kind: "success" | "error" | "info", text: string) => void;
}

const LEVELS = ["ALL", "V", "D", "I", "W", "E", "F"] as const;

export const LogcatViewer: React.FC<LogcatViewerProps> = ({ onNotify }) => {
  const [lines, setLines] = useState<string[]>([]);
  const [streaming, setStreaming] = useState(false);
  const [autoScroll, setAutoScroll] = useState(true);
  const [level, setLevel] = useState<(typeof LEVELS)[number]>("ALL");
  const [query, setQuery] = useState("");
  const containerRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    let unlisten: (() => void) | undefined;
    void (async () => {
      unlisten = await onLogcatLine((line) => {
        setLines((prev) => {
          const next = [...prev, line];
          return next.length > 1500 ? next.slice(next.length - 1500) : next;
        });
      });
    })();
    return () => {
      unlisten?.();
    };
  }, []);

  useEffect(() => {
    if (autoScroll && containerRef.current) {
      containerRef.current.scrollTop = containerRef.current.scrollHeight;
    }
  }, [lines, autoScroll]);

  const toggleStream = async () => {
    try {
      if (streaming) {
        await stopLogcat();
        setStreaming(false);
      } else {
        await startLogcat();
        setStreaming(true);
      }
    } catch (err) {
      onNotify("error", `Logcat error: ${String(err)}`);
    }
  };

  const filteredLines = useMemo(() => {
    const q = query.trim().toLowerCase();
    return lines.filter((line) => {
      if (level !== "ALL" && !line.includes(` ${level} `)) {
        return false;
      }
      if (q && !line.toLowerCase().includes(q)) {
        return false;
      }
      return true;
    });
  }, [lines, level, query]);

  const colorForLine = (line: string): string => {
    if (line.includes(" E ") || line.includes(" F ")) return "var(--danger)";
    if (line.includes(" W ")) return "var(--warning)";
    if (line.includes(" I ")) return "var(--success)";
    if (line.includes(" D ")) return "var(--accent)";
    return "var(--text-secondary)";
  };

  return (
    <div
      className="page-scroll"
      style={{ display: "flex", flexDirection: "column", height: "100%" }}
    >
      <div className="page-header">
        <div>
          <h1 className="page-title">Live Logcat</h1>
          <p className="page-subtitle">
            Stream real-time Android system and application logs from the VM.
          </p>
        </div>

        <div style={{ display: "flex", gap: 8 }}>
          <button
            className={`btn ${streaming ? "btn-danger" : "btn-primary"}`}
            onClick={() => void toggleStream()}
          >
            {streaming ? <Pause size={15} /> : <Play size={15} />}
            {streaming ? "Stop Stream" : "Start Stream"}
          </button>
          <button className="btn" onClick={() => setLines([])}>
            <Trash2 size={15} />
            Clear
          </button>
        </div>
      </div>

      <div
        style={{
          display: "flex",
          gap: 10,
          alignItems: "center",
          marginBottom: 12,
        }}
      >
        <div style={{ position: "relative", flex: 1 }}>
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
            className="input mono"
            style={{ paddingLeft: 32 }}
            placeholder="Filter by tag, PID, or message..."
            value={query}
            onChange={(e) => setQuery(e.target.value)}
          />
        </div>

        <select
          className="select"
          style={{ width: 110 }}
          value={level}
          onChange={(e) =>
            setLevel(e.target.value as (typeof LEVELS)[number])
          }
        >
          {LEVELS.map((lvl) => (
            <option key={lvl} value={lvl}>
              Level: {lvl}
            </option>
          ))}
        </select>

        <label
          style={{
            display: "flex",
            alignItems: "center",
            gap: 6,
            fontSize: 12.5,
            color: "var(--text-secondary)",
          }}
        >
          <input
            type="checkbox"
            checked={autoScroll}
            onChange={(e) => setAutoScroll(e.target.checked)}
          />
          Auto-scroll
        </label>
      </div>

      <div
        ref={containerRef}
        className="card mono"
        style={{
          flex: 1,
          overflowY: "auto",
          padding: 12,
          fontSize: 12,
          lineHeight: 1.5,
          background: "rgba(10, 12, 18, 0.88)",
          userSelect: "text",
        }}
      >
        {filteredLines.length === 0 ? (
          <div style={{ color: "var(--text-muted)" }}>
            {streaming
              ? "Waiting for logcat output..."
              : "Click 'Start Stream' to attach to adb logcat."}
          </div>
        ) : (
          filteredLines.map((line, i) => (
            <div
              key={i}
              style={{
                color: colorForLine(line),
                whiteSpace: "pre-wrap",
                wordBreak: "break-all",
              }}
            >
              {line}
            </div>
          ))
        )}
      </div>
    </div>
  );
};
