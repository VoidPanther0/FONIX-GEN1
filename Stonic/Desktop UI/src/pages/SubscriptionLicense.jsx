// Settings -> Subscription tab: the whole license flow (status, activate, plans, request a key).
// Server-driven through the `license-status` / `license-activate` IPC channels. Tailwind classes match the other Settings tabs.
import { a as p } from "../bundle/icons-DBEHCk3H.js";
import { useLicense, usePublicConfig, formatKey, KEY_OK, errText, activateKey, openLink, copyText, buildRequest, pricingUrl, fmtDate } from "./licenseShared.js";

const CARD = "px-6 py-5 rounded-2xl border border-white/[0.08] bg-white/[0.02]";
const EYEBROW = "text-[13px] font-semibold uppercase tracking-[0.12em] text-white/40";
const BTN_PRIMARY = "inline-flex items-center justify-center gap-2 px-5 py-2.5 rounded-xl bg-white text-black text-[15px] font-semibold hover:bg-white/90 active:scale-[0.98] transition disabled:opacity-50 disabled:cursor-not-allowed shrink-0";
const BTN = "inline-flex items-center justify-center gap-2 px-4 py-2 rounded-xl border border-white/10 bg-white/[0.04] text-white/85 text-[14.5px] font-semibold hover:bg-white/[0.08] hover:text-white active:scale-[0.98] transition shrink-0 disabled:opacity-50";
const LINK = "inline-flex items-center gap-1.5 bg-transparent p-0 font-medium text-white/60 hover:text-white underline-offset-4 hover:underline transition-colors";
const TONES = {
  ok: "border-emerald-400/25 bg-emerald-400/10 text-emerald-300",
  warn: "border-amber-400/25 bg-amber-400/10 text-amber-300",
  bad: "border-rose-400/30 bg-rose-400/10 text-rose-300",
  mute: "border-white/10 bg-white/[0.06] text-white/60",
};
const Chip = ({ tone, children }) => <span className={"inline-flex items-center px-2.5 py-0.5 rounded-full border text-[13px] font-semibold " + TONES[tone]}>{children}</span>;

const Tick = ({ s = 16 }) => (
  <svg width={s} height={s} viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="3" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
    <path d="M20 6 9 17l-5-5" />
  </svg>
);

const Row = ({ label, children }) => (
  <div className="grid grid-cols-[150px_minmax(0,1fr)] gap-4 py-3 border-t border-white/[0.06] first:border-t-0">
    <dt className="text-[15px] text-white/45">{label}</dt>
    <dd className="min-w-0 text-[15.5px] font-medium text-white/90">{children}</dd>
  </div>
);

const price = (pl) => (pl.priceUsd != null ? "$" + pl.priceUsd : "") + (pl.priceUsd != null && pl.pricePkr != null ? " · " : "") + (pl.pricePkr != null ? "Rs " + pl.pricePkr : "");
const sinceLabel = (at) => {
  if (!at) return "";
  const m = Math.floor((Date.now() - at) / 60000);
  return m < 1 ? "just now" : m < 60 ? m + " min ago" : Math.floor(m / 60) + "h ago";
};

export default function SubscriptionLicense({ email, playClick, onManageKeys }) {
  const { lic, loading, failed, at, refresh } = useLicense();
  const cfg = usePublicConfig();
  const [keyText, setKeyText] = p.useState("");
  const [touched, setTouched] = p.useState(false);
  const [busy, setBusy] = p.useState(false);
  const [msg, setMsg] = p.useState({ text: "", kind: "" });
  const [chosen, setChosen] = p.useState("monthly");
  const [copied, setCopied] = p.useState("");
  const [, tick] = p.useState(0);
  p.useEffect(() => {
    const t = setInterval(() => tick((n) => n + 1), 30000);
    return () => clearInterval(t);
  }, []);

  const click = () => playClick && playClick();
  const flash = (k) => {
    setCopied(k);
    setTimeout(() => setCopied((c) => (c === k ? "" : c)), 1600);
  };
  const first = loading && !at && !failed;
  const dev = lic.device;
  const valid = KEY_OK.test(keyText);
  const showInvalid = touched && keyText && !valid && !msg.text;
  const foreign = lic.active && !lic.match;
  const planObj = cfg.plans.find((x) => x.code === chosen) || cfg.plans[0];
  const req = buildRequest({ email, plan: planObj.name, device: dev, support: cfg.support });

  const status = lic.expired ? { t: "bad", l: "Expired" } : lic.active && !foreign ? { t: "ok", l: "Active" } : foreign ? { t: "warn", l: "Other PC" } : { t: "mute", l: "No license" };
  const barColor = lic.expired ? "bg-rose-400" : lic.days != null && lic.days <= 7 ? "bg-amber-400" : "bg-emerald-400";
  const pct = lic.days == null ? 0 : lic.expired ? 100 : Math.max(4, Math.min(100, Math.round((lic.days / (lic.duration || Math.max(lic.days, 30))) * 100)));

  const setKey = (v) => {
    setMsg({ text: "", kind: "" });
    setKeyText(formatKey(v));
  };
  const paste = async () => {
    click();
    try {
      setKey(await navigator.clipboard.readText());
      setTouched(true);
    } catch {
      setMsg({ text: "Could not read the clipboard. Press Ctrl+V in the box.", kind: "err" });
    }
  };
  const activate = async () => {
    click();
    if (busy) return;
    setTouched(true);
    if (!valid) {
      setMsg({ text: keyText ? "Keys look like FNX-XXXX-XXXX-XXXX-XXXX." : "Enter your license key first.", kind: "err" });
      return;
    }
    setBusy(true);
    setMsg({ text: "Checking your key…", kind: "" });
    const r = await activateKey(keyText);
    setBusy(false);
    if (r.ok) {
      setKeyText("");
      setTouched(false);
      setMsg({ text: "License activated" + (r.plan ? " · " + r.plan : "") + ".", kind: "good" });
      refresh();
    } else setMsg({ text: errText(r.code, r.message), kind: "err" });
  };
  const copy = async (k, text) => {
    click();
    if (await copyText(text)) flash(k);
  };

  const daysText = lic.lifetime ? "Lifetime license" : lic.expired ? "Expired" : lic.days == null ? "" : lic.days === 0 ? "Less than a day left" : lic.days + (lic.days === 1 ? " day left" : " days left");

  let body;
  if (first) {
    body = (
      <p className="py-6 text-[15px] text-white/55" role="status">
        Checking your license…
      </p>
    );
  } else {
    body = (
      <>
        <dl>
          <Row label="Key">{lic.hint ? "…" + lic.hint : <span className="text-white/45">None on this PC</span>}</Row>
          {lic.any && (
            <Row label="Status">
              {lic.lifetime ? (
                <span>Lifetime license</span>
              ) : lic.days != null || lic.expired ? (
                <div>
                  <div className={"text-[15.5px] font-medium " + (lic.expired ? "text-rose-300" : lic.days <= 7 ? "text-amber-300" : "text-white/90")}>{daysText}</div>
                  <div className="mt-2 h-1.5 rounded-full bg-white/[0.07] overflow-hidden" role="progressbar" aria-valuemin={0} aria-valuemax={100} aria-valuenow={pct}>
                    <div className={"h-full rounded-full transition-all duration-500 " + barColor} style={{ width: pct + "%" }} />
                  </div>
                </div>
              ) : (
                <span className="text-white/60">Active</span>
              )}
            </Row>
          )}
          {!lic.lifetime && lic.expiresAt && <Row label={lic.expired ? "Expired on" : "Valid until"}>{fmtDate(lic.expiresAt)}</Row>}
          <Row label="Device ID">
            <div className="flex flex-wrap items-center gap-x-3 gap-y-1.5">
              <span className="font-mono text-[14px] tracking-[0.02em] text-white/85 break-all select-text" style={{ userSelect: "text" }}>
                {(dev && dev.id) || "—"}
              </span>
              {dev && dev.id && (
                <button type="button" className={LINK + " text-[14px]"} onClick={() => copy("id", dev.id)} aria-live="polite">
                  {copied === "id" ? "Copied" : "Copy"}
                </button>
              )}
            </div>
          </Row>
          <Row label="PC name">{(dev && dev.name) || "This PC"}</Row>
        </dl>
        <p className="pt-3 text-[14px] text-white/45 border-t border-white/[0.06]">
          One key = one Google account = one device.
          {foreign ? " This license belongs to another PC — ask support to reset the device." : ""}
          {lic.expired ? " Ask " + cfg.support + " to renew, or enter a new key below." : ""}
        </p>
        <div className="pt-4 space-y-2.5">
          <p className={EYEBROW}>{lic.active && !foreign ? "Enter a new license key" : "License key"}</p>
          <div className="flex flex-col sm:flex-row gap-2.5">
            <div className="relative flex-1 min-w-0">
              <input
                value={keyText}
                onChange={(e) => setKey(e.target.value)}
                onPaste={(e) => {
                  e.preventDefault();
                  setKey(e.clipboardData.getData("text"));
                }}
                onBlur={() => keyText && setTouched(true)}
                onKeyDown={(e) => e.key === "Enter" && activate()}
                placeholder="FNX-XXXX-XXXX-XXXX-XXXX"
                aria-label="License key"
                aria-invalid={showInvalid ? "true" : "false"}
                maxLength={24}
                autoComplete="off"
                spellCheck={false}
                disabled={busy}
                className={"w-full h-11 pl-4 pr-24 rounded-xl bg-white/[0.04] border font-mono text-[15px] tracking-[0.08em] text-white placeholder:text-white/25 outline-none transition focus:border-white/40 " + (valid ? "border-emerald-400/50" : showInvalid || msg.kind === "err" ? "border-rose-400/50" : "border-white/10")}
              />
              <div className="absolute right-2 top-1/2 -translate-y-1/2 flex items-center gap-2">
                {valid && (
                  <span className="text-emerald-300" aria-label="Key format looks right">
                    <Tick />
                  </span>
                )}
                <button type="button" onClick={paste} disabled={busy} className="px-2.5 py-1 rounded-lg border border-white/10 bg-white/[0.05] text-[12.5px] font-semibold text-white/75 hover:text-white hover:bg-white/[0.1] transition disabled:opacity-50">
                  Paste
                </button>
              </div>
            </div>
            <button type="button" onClick={activate} disabled={busy} className={BTN_PRIMARY}>
              {busy ? "Checking…" : "Activate"}
            </button>
          </div>
          <p className={"min-h-[20px] text-[14px] " + (msg.kind === "err" || showInvalid ? "text-rose-300" : msg.kind === "good" ? "text-emerald-300" : "text-white/50")} role="status" aria-live="polite">
            {showInvalid ? "Keys look like FNX-XXXX-XXXX-XXXX-XXXX." : msg.text}
          </p>
        </div>
      </>
    );
  }

  return (
    <div className="w-full max-w-[880px] space-y-5 animate-in fade-in slide-in-from-bottom-4 duration-500 pb-10">
      <div>
        <h3 className="text-[22px] font-semibold text-white/90">Subscription</h3>
        <p className="text-[15px] text-white/50">Your license, plans and device.</p>
      </div>

      <div className={CARD + " flex items-center justify-between gap-4"}>
        <div className="min-w-0">
          <p className="text-[17px] font-semibold text-white">Your own API keys</p>
          <p className="text-[15.5px] text-white/55 mt-1">Fonix runs on the API keys you add.</p>
        </div>
        <button type="button" className={BTN} onClick={() => (click(), onManageKeys && onManageKeys())}>
          Manage API keys
        </button>
      </div>

      <section className={CARD + " space-y-4"} aria-label="License">
        <div className="flex items-start justify-between gap-4">
          <div className="min-w-0">
            <p className={EYEBROW}>License</p>
            <div className="mt-1 flex flex-wrap items-center gap-x-3 gap-y-1">
              <span className="text-[26px] font-semibold tracking-tight text-white">{first ? "Checking…" : lic.any ? lic.planName || "Fonix" : "No license"}</span>
              {!first && <Chip tone={status.t}>{status.l}</Chip>}
            </div>
          </div>
        </div>
        {failed && !first && <p className="text-[14.5px] text-amber-300">Could not read the license state just now. Showing the last known state.</p>}
        {body}
      </section>

      <section className={CARD + " space-y-4"} aria-label="Plans">
        <div>
          <p className={EYEBROW}>Plans</p>
          <p className="mt-1 text-[15px] text-white/55">Get a key on the website, then paste it above.</p>
        </div>
        <div className="grid grid-cols-1 sm:grid-cols-3 gap-3">
          {cfg.plans.map((pl) => (
            <div key={pl.code} role="radio" aria-checked={chosen === pl.code} tabIndex={0} onClick={() => setChosen(pl.code)} onKeyDown={(e) => (e.key === "Enter" || e.key === " ") && setChosen(pl.code)} className={"flex flex-col gap-3 p-4 rounded-xl border cursor-pointer transition " + (chosen === pl.code ? "border-white/30 bg-white/[0.06]" : "border-white/[0.08] bg-white/[0.02] hover:bg-white/[0.04]")}>
              <div className="min-h-[44px]">
                <p className="text-[16px] font-semibold text-white">{pl.name}</p>
                <p className="mt-0.5 text-[14px] text-white/50">{price(pl) || (pl.code === "monthly" ? "30 days" : pl.code === "yearly" ? "365 days" : "Pay once")}</p>
              </div>
              <button
                type="button"
                className={BTN + " w-full"}
                onClick={(e) => {
                  e.stopPropagation();
                  click();
                  openLink(pricingUrl(cfg));
                }}
              >
                Get key
              </button>
            </div>
          ))}
        </div>
        <div className="flex flex-wrap items-center gap-x-5 gap-y-2 pt-1">
          <button type="button" className={LINK} onClick={() => (click(), openLink(req.mailto))}>
            Request a key
          </button>
          <button type="button" className={LINK} onClick={() => copy("req", req.text)} aria-live="polite">
            {copied === "req" ? "Copied" : "Copy request message"}
          </button>
          <span className="text-[13.5px] text-white/40">For {planObj.name} · sent to {cfg.support}</span>
        </div>
      </section>

      <div className="flex flex-wrap items-center justify-between gap-x-8 gap-y-2 px-1 text-[14px] text-white/45">
        <span className="inline-flex items-center gap-2">
          <span>{loading ? "Checking…" : failed ? "Couldn't check just now" : "Checked " + sinceLabel(at)}</span>
          {!loading && (
            <button type="button" className={LINK + " text-[14px]"} onClick={() => (click(), refresh())}>
              Refresh
            </button>
          )}
        </span>
        <span className="inline-flex flex-wrap items-center gap-x-3 gap-y-1">
          <span>Billing questions?</span>
          <button type="button" className={LINK + " text-[14px]"} onClick={() => (click(), openLink("mailto:" + cfg.support))}>
            {cfg.support}
          </button>
        </span>
      </div>
    </div>
  );
}
