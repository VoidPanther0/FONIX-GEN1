// Agents settings + the Brain model field.
//
// Two exports:
//   AgentsSettingsPanel  the "Agents" tab in Settings: every subagent's name,
//                        brain (provider) and model, plus the NVIDIA key.
//   BrainModelInput      a free-text model field used where a fixed model
//                        list used to be: type any model id, free or paid.
//
// Everything is stored through the existing IPC channels (subagents:*,
// get/save-nvidia-token) so the main process stays the only writer.
import { a as React } from "./bundle/icons-DBEHCk3H.js";
import "./agents-settings-panel.css";

const { useState, useEffect, useCallback } = React;

const PROVIDERS = [
  { id: "gemini", label: "Gemini" },
  { id: "openrouter", label: "OpenRouter" },
  { id: "openai", label: "OpenAI" },
  { id: "groq", label: "Groq" },
  { id: "grok", label: "xAI Grok" },
  { id: "nvidia", label: "NVIDIA" },
];

const PROVIDER_HINT = {
  gemini: "Free Gemini key works. Model example: gemini-2.5-flash",
  openrouter: "Hundreds of free and paid models. Example: anthropic/claude-sonnet-4.5",
  openai: "Example: gpt-4o-mini",
  groq: "Fast free tier. Example: llama-3.3-70b-versatile",
  grok: "Example: grok-3-mini",
  nvidia: "Free credits on build.nvidia.com. Example: meta/llama-3.3-70b-instruct",
};

function bridge() {
  return typeof window !== "undefined" ? window.electronAPI : null;
}

async function invoke(channel, ...args) {
  const api = bridge();
  if (!api || typeof api.invoke !== "function") throw new Error("Desktop bridge unavailable");
  return api.invoke(channel, ...args);
}

function unwrap(res) {
  if (res && res.ok === false) throw new Error(res.error || "request failed");
  return res && Object.prototype.hasOwnProperty.call(res, "ok") ? res.result : res;
}

// ── Brain model field ────────────────────────────────────────────────────────
// A text input, not a chooser: the user decides which model id to use.
export function BrainModelInput({
  value,
  onCommit,
  disabled = false,
  busy = false,
  placeholder = "Type any model id…",
}) {
  const [text, setText] = useState(typeof value === "string" ? value : "");

  useEffect(() => {
    setText(typeof value === "string" ? value : "");
  }, [value]);

  const commit = useCallback(() => {
    const next = text.trim();
    if (!next || next === value) return;
    onCommit?.(next);
  }, [text, value, onCommit]);

  return (
    <div className="bmi">
      <input
        className="bmi-input"
        value={text}
        onChange={(e) => setText(e.target.value)}
        onBlur={commit}
        onKeyDown={(e) => {
          if (e.key === "Enter") {
            e.preventDefault();
            commit();
          }
        }}
        placeholder={placeholder}
        disabled={disabled || busy}
        spellCheck={false}
        autoComplete="off"
      />
      <span className="bmi-hint">
        {busy ? "Saving…" : "Any model id, free or paid. Press Enter to apply."}
      </span>
    </div>
  );
}

// ── The Agents tab ──────────────────────────────────────────────────────────
export default function AgentsSettingsPanel({ playClick }) {
  const [profiles, setProfiles] = useState([]);
  const [keys, setKeys] = useState({});
  const [drafts, setDrafts] = useState({});
  const [saving, setSaving] = useState({});
  const [notice, setNotice] = useState("");
  const [error, setError] = useState("");
  const [nvidiaKey, setNvidiaKey] = useState("");
  const [nvidiaBusy, setNvidiaBusy] = useState(false);
  const [nvidiaSaved, setNvidiaSaved] = useState(false);
  const [tests, setTests] = useState({}); // agentId -> { runId, status, text }

  const load = useCallback(async () => {
    try {
      const value = unwrap(await invoke("subagents:list"));
      const list = value && Array.isArray(value.profiles) ? value.profiles : [];
      setProfiles(list);
      setKeys((value && value.keys) || {});
      setDrafts((prev) => {
        const next = {};
        for (const p of list) {
          next[p.id] = prev[p.id] || {
            name: p.name || "",
            provider: p.provider || "gemini",
            model: p.model || "",
          };
        }
        return next;
      });
      setError("");
    } catch (err) {
      setError(String((err && err.message) || err));
    }
  }, []);

  useEffect(() => {
    load();
  }, [load]);

  useEffect(() => {
    invoke("get-nvidia-token")
      .then((v) => setNvidiaKey(typeof v === "string" ? v : ""))
      .catch(() => {});
  }, []);

  // Live results of the per-agent Test runs.
  useEffect(() => {
    const api = bridge();
    if (!api || typeof api.on !== "function") return undefined;
    const off = api.on("subagent:event", (event) => {
      const run = event && event.run;
      if (!run || !run.id) return;
      setTests((prev) => {
        let agentId = null;
        for (const [id, t] of Object.entries(prev)) if (t.runId === run.id) agentId = id;
        if (!agentId) return prev;
        if (run.status === "running") {
          return { ...prev, [agentId]: { ...prev[agentId], status: "running", text: "Working…" } };
        }
        const text =
          run.status === "completed"
            ? run.finalText || "Done"
            : run.status === "failed"
              ? run.error || "Failed"
              : String(run.status || "done");
        return { ...prev, [agentId]: { ...prev[agentId], status: run.status, text } };
      });
    });
    return typeof off === "function" ? off : undefined;
  }, []);

  const setDraft = (id, field, value) => {
    setDrafts((prev) => ({ ...prev, [id]: { ...(prev[id] || {}), [field]: value } }));
  };

  const saveAgent = async (id) => {
    const draft = drafts[id] || {};
    setSaving((prev) => ({ ...prev, [id]: true }));
    setNotice("");
    setError("");
    try {
      unwrap(
        await invoke("subagents:update", {
          agentId: id,
          patch: {
            name: String(draft.name || "").trim(),
            provider: draft.provider,
            model: String(draft.model || "").trim(),
          },
        }),
      );
      setNotice(`${(draft.name || "Agent").trim()} saved`);
      playClick?.();
      await load();
    } catch (err) {
      setError(String((err && err.message) || err));
    } finally {
      setSaving((prev) => ({ ...prev, [id]: false }));
    }
  };

  const testAgent = async (id) => {
    setError("");
    setNotice("");
    try {
      const res = unwrap(await invoke("subagents:run", { agentId: id, task: "Reply with exactly one word: ready" }));
      const run = res && res.run ? res.run : res;
      if (!run || !run.id) throw new Error("run did not start");
      setTests((prev) => ({ ...prev, [id]: { runId: run.id, status: "running", text: "Working…" } }));
      playClick?.();
    } catch (err) {
      setError(String((err && err.message) || err));
    }
  };

  const saveNvidia = async () => {
    setNvidiaBusy(true);
    setNvidiaSaved(false);
    setError("");
    try {
      await invoke("save-nvidia-token", nvidiaKey);
      setNvidiaSaved(true);
      setNotice("NVIDIA key saved on this PC");
      playClick?.();
      await load();
    } catch (err) {
      setError(String((err && err.message) || err));
    } finally {
      setNvidiaBusy(false);
    }
  };

  const openNvidia = () => {
    invoke("open-external-link", "https://build.nvidia.com/models").catch(() => {});
  };

  return (
    <div className="aip-root">
      <div className="aip-head">
        <div className="aip-title">
          <span className="aip-dot" />
          AGENTS
          <span className="aip-count">{profiles.length}</span>
        </div>
        <div className="aip-state">YOUR TEAM</div>
      </div>

      <p className="aip-lead">
        Every agent is a worker you own: give it a name, pick its brain, and type the
        exact model it should use. Nothing is locked to a list.
      </p>

      <div className="aip-card">
        <div className="aip-card-head">
          <div>
            <div className="aip-card-title">NVIDIA API key</div>
            <div className="aip-card-sub">
              From build.nvidia.com. Stored only on this PC, never sent to Fonix.
            </div>
          </div>
          <button type="button" className="aip-link" onClick={openNvidia}>
            Get a key
          </button>
        </div>
        <div className="aip-row">
          <input
            className="aip-input"
            type="password"
            value={nvidiaKey}
            onChange={(e) => {
              setNvidiaKey(e.target.value);
              setNvidiaSaved(false);
            }}
            placeholder="nvapi-…"
            spellCheck={false}
            autoComplete="off"
          />
          <button
            type="button"
            className="aip-btn"
            onClick={saveNvidia}
            disabled={nvidiaBusy}
          >
            {nvidiaBusy ? "Saving…" : nvidiaSaved ? "Saved" : "Save"}
          </button>
        </div>
        <div className="aip-key-state">
          {keys.nvidia ? "NVIDIA key connected" : "No NVIDIA key yet"} · OpenAI-compatible
          endpoint integrate.api.nvidia.com
        </div>
      </div>

      {profiles.map((p) => {
        const draft = drafts[p.id] || {};
        const hasKey = Boolean(keys[draft.provider]);
        return (
          <div className="aip-card" key={p.id}>
            <div className="aip-card-head">
              <div className="aip-agent-title">
                <span className="aip-agent-dot" style={{ background: p.accent || "#22d3ee" }} />
                <span>{p.name}</span>
                <span className="aip-role">{p.role}</span>
              </div>
              <span className={"aip-key" + (hasKey ? " is-on" : "")}>
                {hasKey ? "key ready" : "key needed"}
              </span>
            </div>

            <label className="aip-label">Agent name</label>
            <input
              className="aip-input"
              value={draft.name || ""}
              onChange={(e) => setDraft(p.id, "name", e.target.value)}
              placeholder="e.g. Scout"
              maxLength={60}
            />

            <div className="aip-grid">
              <div>
                <label className="aip-label">Brain</label>
                <select
                  className="aip-input"
                  value={draft.provider || "gemini"}
                  onChange={(e) => setDraft(p.id, "provider", e.target.value)}
                >
                  {PROVIDERS.map((prov) => (
                    <option key={prov.id} value={prov.id}>
                      {prov.label}
                    </option>
                  ))}
                </select>
              </div>
              <div>
                <label className="aip-label">Model</label>
                <input
                  className="aip-input"
                  value={draft.model || ""}
                  onChange={(e) => setDraft(p.id, "model", e.target.value)}
                  placeholder="Type any model id…"
                  spellCheck={false}
                  autoComplete="off"
                />
              </div>
            </div>
            <div className="aip-hint">{PROVIDER_HINT[draft.provider] || ""}</div>

            <div className="aip-actions">
              {tests[p.id] && (
                <span className={"aip-test" + (tests[p.id].status === "failed" ? " is-error" : "")}>
                  {tests[p.id].text}
                </span>
              )}
              <button
                type="button"
                className="aip-btn aip-btn-ghost"
                onClick={() => testAgent(p.id)}
                disabled={tests[p.id]?.status === "running"}
              >
                {tests[p.id]?.status === "running" ? "Testing…" : "Test"}
              </button>
              <button
                type="button"
                className="aip-btn"
                onClick={() => saveAgent(p.id)}
                disabled={Boolean(saving[p.id])}
              >
                {saving[p.id] ? "Saving…" : "Save agent"}
              </button>
            </div>
          </div>
        );
      })}

      {!profiles.length && !error && <div className="aip-empty">Loading agents…</div>}
      {(notice || error) && (
        <div className={"aip-msg" + (error ? " is-error" : "")}>{error || notice}</div>
      )}
    </div>
  );
}
