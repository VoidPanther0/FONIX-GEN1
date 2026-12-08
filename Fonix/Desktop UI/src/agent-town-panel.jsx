// Agent Town — pixel-art office for Fonix subagents.
// Renders the user's real subagent profiles/runs (main process `subagents:*` IPC)
// with the zero-dependency `agent-town` canvas library.
import { AgentTown } from "agent-town";
import { a as React } from "./bundle/icons-DBEHCk3H.js";
import "./agent-town-panel.css";

const { useState, useEffect, useRef, useMemo, useCallback } = React;

const ROLE_STATUS = {
  planner: "thinking",
  researcher: "reading",
  coder: "typing",
  reviewer: "reading",
  writer: "typing",
  analyst: "thinking",
};

const PROVIDER_LABEL = {
  gemini: "Gemini",
  openrouter: "OpenRouter",
  openai: "OpenAI",
  groq: "Groq",
  grok: "xAI",
  nvidia: "NVIDIA",
};

const EMPTY = { profiles: [], runs: [], keys: {} };

function api() {
  return typeof window !== "undefined" ? window.electronAPI : null;
}

async function invoke(channel, ...args) {
  const bridge = api();
  if (!bridge || typeof bridge.invoke !== "function") {
    throw new Error("Desktop bridge unavailable");
  }
  return bridge.invoke(channel, ...args);
}

function statusFor(profile, run, keys) {
  if (run) {
    if (run.status === "failed") return "error";
    if (run.status === "completed") return "success";
    if (run.status === "cancelled") return "waiting";
    return ROLE_STATUS[profile.role?.toLowerCase()] || "typing";
  }
  if (!keys[profile.provider]) return "waiting";
  return "idle";
}

function messageFor(profile, run, keys) {
  if (run) {
    if (run.status === "running") return run.task;
    if (run.status === "completed") return "Done";
    if (run.status === "failed") return "Failed";
    if (run.status === "cancelled") return "Cancelled";
  }
  return profile.role;
}

/** Turn a raw provider error into one short, readable line. */
function friendlyError(raw) {
  const text = String(raw || "").trim();
  if (!text) return "Task failed";
  const missing = text.match(/missing_key:(\w+)/);
  if (missing) return "Missing API key for " + (PROVIDER_LABEL[missing[1]] || missing[1]);
  const http = text.match(/(\w+)_http_(\d{3})/);
  if (http) {
    const provider = PROVIDER_LABEL[http[1]] || http[1];
    const status = http[2];
    if (status === "429") return provider + " rate limit / quota reached (429). Try again later.";
    if (status === "401" || status === "403") return provider + " rejected the API key (" + status + ").";
    if (status === "404") return provider + " model not found (404) — check the model name.";
    return provider + " request failed (" + status + ").";
  }
  if (/timed out/i.test(text)) return "Request timed out. Try a shorter task.";
  return text.length > 180 ? text.slice(0, 177) + "…" : text;
}

function money(n) {
  const v = Number(n) || 0;
  if (v <= 0) return "$0.00";
  return "$" + v.toFixed(v < 0.01 ? 4 : 2);
}

export default function AgentTownPanel({ compact = false }) {
  const [data, setData] = useState(EMPTY);
  const [selected, setSelected] = useState(null);
  const [task, setTask] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [ready, setReady] = useState(false);
  const [notice, setNotice] = useState("");

  const townRef = useRef(null);
  const hostRef = useRef(null);
  const dataRef = useRef(EMPTY);

  dataRef.current = data;

  // ── IPC: load + live events ────────────────────────────────────────────────
  useEffect(() => {
    let alive = true;
    const bridge = api();

    const load = () => {
      invoke("subagents:list")
        .then((res) => {
          if (!alive) return;
          if (res && res.ok === false) throw new Error(res.error || "list failed");
          const value = res && res.ok ? res.result : res;
          if (value && Array.isArray(value.profiles)) setData(value);
          setError("");
        })
        .catch((err) => {
          if (alive) setError(String((err && err.message) || err));
        });
    };

    load();

    const off = bridge && typeof bridge.on === "function"
      ? bridge.on("subagent:event", (event) => {
          if (!alive || !event || !event.type) return;
          setData((prev) => {
            const profiles = prev.profiles || [];
            const runs = (prev.runs || []).slice();
            const run = event.run;
            if (run) {
              const at = runs.findIndex((r) => r.id === run.id);
              const finished = run.status && run.status !== "running";
              if (at >= 0) {
                if (finished) runs.splice(at, 1);
                else runs[at] = run;
              } else if (!finished) {
                runs.unshift(run);
              }
            }
            let nextProfiles = profiles;
            if (event.type === "subagent:profile" && event.profile) {
              nextProfiles = profiles.map((p) => (p.id === event.profile.id ? { ...p, ...event.profile } : p));
            }
            return { ...prev, profiles: nextProfiles, runs };
          });
          if (event.type === "subagent:completed") {
            setNotice("Task completed");
            setError("");
          } else if (event.type === "subagent:failed") {
            setError(friendlyError(event.run && event.run.error));
            setNotice("");
          } else if (event.type === "subagent:started") {
            setError("");
            setNotice("");
          }
          if (event.type === "subagent:completed" || event.type === "subagent:failed") {
            invoke("subagents:list").then((res) => {
              const value = res && res.ok ? res.result : res;
              if (alive && value && Array.isArray(value.profiles)) setData(value);
            }).catch(() => {});
          }
        })
      : null;

    return () => {
      alive = false;
      if (typeof off === "function") off();
    };
  }, []);

  // ── Town lifecycle ────────────────────────────────────────────────────────
  useEffect(() => {
    const host = hostRef.current;
    if (!host) return;
    let town;
    try {
      town = new AgentTown({
        container: host,
        environment: "office",
        officeSize: compact ? "small" : "medium",
        theme: "hybrid",
        autoSize: true,
        onAgentClick: (id) => setSelected(id),
      });
      townRef.current = town;
      setReady(true);
    } catch (err) {
      setError(String((err && err.message) || err));
      return;
    }
    return () => {
      townRef.current = null;
      setReady(false);
      try {
        town.destroy();
      } catch {}
    };
  }, [compact]);

  // Sync profiles/runs into the town.
  useEffect(() => {
    const town = townRef.current;
    if (!town || !ready) return;
    const profiles = data.profiles || [];
    const runs = data.runs || [];
    const keys = data.keys || {};
    const known = new Set((town.getAgents() || []).map((a) => a.id));

    for (const profile of profiles) {
      const run = runs.find((r) => r.agentId === profile.id && r.status === "running");
      const status = statusFor(profile, run, keys);
      const message = messageFor(profile, run, keys);
      if (!known.has(profile.id)) {
        town.addAgent({ id: profile.id, name: profile.name, role: profile.role, status, message });
      } else {
        town.updateAgent(profile.id, { status, message });
      }
    }
    for (const id of known) {
      if (!profiles.some((p) => p.id === id)) town.removeAgent(id);
    }
  }, [data, ready]);

  const profiles = data.profiles || [];
  const runs = data.runs || [];
  const keys = data.keys || {};

  const selectedProfile = useMemo(
    () => profiles.find((p) => p.id === selected) || null,
    [profiles, selected],
  );

  const activeRun = useMemo(
    () => (selectedProfile ? runs.find((r) => r.agentId === selectedProfile.id && r.status === "running") : null),
    [runs, selectedProfile],
  );

  const totals = useMemo(() => {
    let tokens = 0;
    let cost = 0;
    let completed = 0;
    let failed = 0;
    for (const p of profiles) {
      const s = p.stats || {};
      tokens += Number(s.tokens) || 0;
      cost += Number(s.costUsd) || 0;
      completed += Number(s.completed) || 0;
      failed += Number(s.failed) || 0;
    }
    return { tokens, cost, completed, failed };
  }, [profiles]);

  const runTask = useCallback(async () => {
    const text = task.trim();
    if (!selectedProfile) {
      setError("Pick an agent first");
      return;
    }
    if (!text) {
      setError("Type a task for the agent");
      return;
    }
    if (!keys[selectedProfile.provider]) {
      setError("Add a " + (PROVIDER_LABEL[selectedProfile.provider] || selectedProfile.provider) + " API key in Settings first");
      return;
    }
    setBusy(true);
    setError("");
    setNotice("");
    try {
      const res = await invoke("subagents:run", { agentId: selectedProfile.id, task: text });
      if (!res || res.ok === false) {
        setError(friendlyError((res && res.error) || "run failed"));
      } else {
        setTask("");
        setNotice(selectedProfile.name + " started");
      }
    } catch (err) {
      setError(friendlyError((err && err.message) || err));
    } finally {
      setBusy(false);
    }
  }, [selectedProfile, task, keys]);

  const cancelRun = useCallback(async () => {
    if (!activeRun) return;
    try {
      await invoke("subagents:cancel", activeRun.id);
      setNotice("Cancelling…");
    } catch (err) {
      setError(String((err && err.message) || err));
    }
  }, [activeRun]);

  const status = error ? "ERROR" : runs.some((r) => r.status === "running") ? "WORKING" : ready ? "READY" : "BOOT";

  return (
    <div className="agt-root">
      <div className="agt-head">
        <div className="agt-title">
          <span className="agt-dot" data-state={status.toLowerCase()} />
          AGENT TOWN
          <span className="agt-count">{profiles.length}</span>
        </div>
        <div className="agt-state" data-state={status.toLowerCase()}>{status}</div>
      </div>

      <div className="agt-stage" ref={hostRef} />

      <div className="agt-roster">
        {profiles.map((p) => {
          const run = runs.find((r) => r.agentId === p.id && r.status === "running");
          const state = statusFor(p, run, keys);
          return (
            <button
              key={p.id}
              type="button"
              className={"agt-chip" + (selected === p.id ? " is-active" : "")}
              data-state={state}
              onClick={() => setSelected(selected === p.id ? null : p.id)}
              title={p.model}
            >
              <span className="agt-chip-dot" style={{ background: p.accent || "#22d3ee" }} />
              <span className="agt-chip-name">{p.name}</span>
              <span className="agt-chip-role">{run ? "running" : state}</span>
            </button>
          );
        })}
        {!profiles.length && <div className="agt-empty">Loading agents…</div>}
      </div>

      {selectedProfile && (
        <div className="agt-task">
          <div className="agt-task-head">
            <span className="agt-task-name">{selectedProfile.name}</span>
            <span className="agt-task-model">
              {PROVIDER_LABEL[selectedProfile.provider] || selectedProfile.provider} · {selectedProfile.model}
            </span>
          </div>
          {!keys[selectedProfile.provider] && (
            <div className="agt-keyhint">
              {PROVIDER_LABEL[selectedProfile.provider] || selectedProfile.provider} key missing — add it in Settings to run {selectedProfile.name}.
            </div>
          )}
          {activeRun ? (
            <div className="agt-running">
              <div className="agt-running-task">{activeRun.task}</div>
              <button type="button" className="agt-btn agt-btn-stop" onClick={cancelRun}>Stop</button>
            </div>
          ) : (
            <div className="agt-task-row">
              <input
                className="agt-input"
                value={task}
                onChange={(e) => setTask(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "Enter" && !e.shiftKey) {
                    e.preventDefault();
                    runTask();
                  }
                }}
                placeholder={"Give " + selectedProfile.name + " a task…"}
                maxLength={12000}
                disabled={busy}
              />
              <button type="button" className="agt-btn" onClick={runTask} disabled={busy || !task.trim() || !keys[selectedProfile.provider]}>
                {busy ? "…" : "Run"}
              </button>
            </div>
          )}
        </div>
      )}

      {(error || notice) && (
        <div className={"agt-msg" + (error ? " is-error" : "")}>{error || notice}</div>
      )}

      <div className="agt-bar">
        <span className="agt-bar-item"><i>MODEL</i>{selectedProfile ? selectedProfile.model : (profiles[0] && profiles[0].model) || "—"}</span>
        <span className="agt-bar-item"><i>TOKENS</i>{totals.tokens.toLocaleString()}</span>
        <span className="agt-bar-item"><i>COST</i>{money(totals.cost)}</span>
        <span className="agt-bar-item"><i>DONE</i>{totals.completed}/{totals.completed + totals.failed}</span>
      </div>
    </div>
  );
}
