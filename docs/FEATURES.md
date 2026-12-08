> **Backend migration (Dec 2026):** the website Worker and desktop app now use Neon Postgres + Neon Auth instead of Supabase. Rows below that mention Supabase describe earlier behavior; the current schema is `Fonix Ai Webside/neon/migrations/0001_fonix_schema.sql`. The phone-remote relay still needs a Neon redesign.

| File path | What it does | Added in Fonix? · UI or automatic · how it works |
|---|---|---|
| `Fonix/main.js` | Electron main process entry: creates the window, tray, local UI server and starts every background service. | Added in Fonix: Yes · Automatic (background) · starts on app launch; enforces a single instance, serves the UI over local HTTP port 45678, builds the service managers, registers IPC, handles tray, hide-to-background, quit (Face Lock aware), start-with-Windows quiet launch and the staged updater · [details](#sachin-main-js) |
| `Fonix/preload.js` | Safe bridge between the UI and the main process: only allow-listed IPC channels are exposed to the page. | Added in Fonix: Yes · Automatic (background) · loaded into every window; exposes `window.electronAPI` (invoke/send/on) and `window.stonic`, blocks channels not in a generated allowlist · [details](#sachin-preload-js) |
| `Fonix/main/bootstrap/stonic-bootstrap.js` | Creates the user's `Documents/Stonic Data` folder with default SOUL.md and MEMORY.md on first run. | Added in Fonix: Yes · Automatic (background) · runs at startup (`ensureStonicDirectories`); never overwrites existing files · [details](#sachin-main-bootstrap-stonic-bootstrap-js) |
| `Fonix/main/shared/paths.js` | One place that lists where app data files live (notes, chats, keys, history...). | Added in Fonix: Yes · Automatic (background) · `createPaths(app)` returns functions giving file paths under userData / Documents · [details](#sachin-main-shared-paths-js) |
| `Fonix/main/ipc/index.js` | Hub that registers all IPC handler modules and holds shared references (window and managers). | Added in Fonix: Yes · Automatic (background) · `registerDomainHandlers` runs before the window exists; managers are set later via setX/getX · [details](#sachin-main-ipc-index-js) |
| `Fonix/main/ipc/app-handlers.js` | Local account, settings and app-data backend (login, notes, chats, API tokens, MCP, payments) that replaces the old hosted service. | Added in Fonix: Partial · UI (Login screen, Settings, Notes/Tasks/Chat pages, Onboarding) + Automatic (background) · renderer calls IPC; data saved as JSON in userData and mirrored to the Fonix website API (Neon) when signed in · [details](#sachin-main-ipc-app-handlers-js) |
| `Fonix/main/ipc/awareness-handlers.js` | IPC for Awareness: turns screen/activity sensing on or off and gives snapshots. | Added in Fonix: Yes · UI (Settings: Proactive Presence / Awareness toggle) + Automatic (background) · renderer calls `awareness:*`; events come back on `awareness:event` · [details](#sachin-main-ipc-awareness-handlers-js) |
| `Fonix/main/ipc/computer-handlers.js` | IPC for computer-use: lets the AI run tasks that control the PC (Agent S3 sidecar). | Added in Fonix: Yes · UI (voice command / takeover HUD)  · assistant starts a `computer:run` task; progress returns on `computer:event` · [details](#sachin-main-ipc-computer-handlers-js) |
| `Fonix/main/ipc/facelock-handlers.js` | IPC for Face Lock: unlock the app by face or PIN. | Added in Fonix: Yes · UI (Settings → Profile → Face Lock, lock screen) · camera face print sent to main, which decides; only the main window may call it · [details](#sachin-main-ipc-facelock-handlers-js) |
| `Fonix/main/ipc/file-memory-handlers.js` | IPC for the new folder-based memory (notes saved as files). | Added in Fonix: Yes · UI (Memory page) + voice assistants · both voices and the Memory page read/write through `file-memory:*` · [details](#sachin-main-ipc-file-memory-handlers-js) |
| `Fonix/main/ipc/memory-handlers.js` | IPC for Memory Core: the assistant's long-term memory (remember, recall, forget, reminders). | Added in Fonix: Yes · UI (Memory page) + Automatic (background, during voice chats) · renderer sends conversation turns and queries over `memory:*` · [details](#sachin-main-ipc-memory-handlers-js) |
| `Fonix/main/ipc/neon-handlers.js` | IPC bridge for the Neon backend (Postgres, Auth, AI Gateway, Functions, Realtime). | Added in Fonix: Yes · UI · `neon:status`, `neon:db-health`, `neon:auth-*`, `neon:ai-*`, `neon:function-call`, `neon:realtime-seal`; each returns `{ ok, data \| error }` · [details](#sachin-main-ipc-neon-handlers-js) |
| `Fonix/main/ipc/onboarding-handlers.js` | IPC that gives the Onboarding screen real facts about this PC. | Added in Fonix: Yes · UI (Onboarding system scan screen) · `onboarding:machine-scan` reads CPU, RAM, OS, screen using Node `os` and Electron `screen` · [details](#sachin-main-ipc-onboarding-handlers-js) |
| `Fonix/main/ipc/skills-handlers.js` | IPC for user-made Skills (list, save, delete, toggle, open folder). | Added in Fonix: Yes · UI (Skills page) · skills live as folders in Documents/Stonic Data/skills; both voices read them · [details](#sachin-main-ipc-skills-handlers-js) |
| `Fonix/main/ipc/system-handlers.js` | IPC for PC control: run commands, files, clipboard, web search, processes, screenshots, notifications. | Added in Fonix: Yes · UI/voice tools (assistant actions)  · assistant tool calls reach these channels; guarded by `services/ipc-policy` · [details](#sachin-main-ipc-system-handlers-js) |
| `Fonix/main/ipc/tutorial-handlers.js` | IPC to check and open the tutorial videos shipped with the app. | Added in Fonix: Yes · UI (Settings → Tutorials) · renderer sends a video id, main resolves the file in the media folder · [details](#sachin-main-ipc-tutorial-handlers-js) |
| `Fonix/main/ipc/visual-memory-handlers.js` | IPC for photo memories and face recognition of people the user teaches. | Added in Fonix: Yes · UI (Memory page album) + voice `remember_photo` tool · photos stored on this PC; face teaching only from main window · [details](#sachin-main-ipc-visual-memory-handlers-js) |
| `Fonix/main/ipc/voice-beta-handlers.js` | IPC for Fonix Voice (Beta): second voice assistant using the user's own API keys. | Added in Fonix: Yes · UI (Voice Beta screen) · renderer starts/stops sessions; state returns on `voice-beta:state` · [details](#sachin-main-ipc-voice-beta-handlers-js) |
| `Fonix/main/ipc/weather-handlers.js` | IPC that fetches weather for the 'Around you' panel. | Added in Fonix: Yes · UI (Classic voice screen, 'Around you' panel) · renderer sends lat/lon, main fetches from MET Norway and caches · [details](#sachin-main-ipc-weather-handlers-js) |
| `Fonix/main/ipc/whatsapp-handlers.js` | IPC for typing and key presses used while sending WhatsApp messages. | Added in Fonix: Partial · UI/voice (WhatsApp command) · only keyboard helpers remain; the message itself goes through agent_task · [details](#sachin-main-ipc-whatsapp-handlers-js) |
| `Fonix/main/ipc/world-feed-handlers.js` | IPC for the 'Today's Headlines' news card. | Added in Fonix: Yes · UI (Dashboard headlines card) · main fetches news from GDELT, caches in userData/world-feed.json, makes thumbnails · [details](#sachin-main-ipc-world-feed-handlers-js) |
| `Fonix/services/account-profile.js` | Reads the user's email, name and avatar out of the saved login token for the title-bar account circle. | Added in Fonix: Yes · Automatic (background) · Decodes the Supabase JWT already on disk (user_metadata avatar_url/picture), no network call; used by the account IPC in app-handlers.js · [details](#sachin-services-account-profile-js) |
| `Fonix/services/awareness-focus-watch.js` | Holds the PowerShell/C# script that watches which window is in front, mic use, and whether the screen is kept awake. | Added in Fonix: Yes · Automatic (background) · One always-running PowerShell compiles C# once, then prints a JSON line only when something changes · [details](#sachin-services-awareness-focus-watch-js) |
| `Fonix/services/awareness-manager.js` | The main-process 'eyes' of proactive presence: collects idle, lock, sleep, battery and focused-window signals. | Added in Fonix: Yes · UI (Settings > Awareness toggle) + Automatic (background) · Uses Electron powerMonitor and the focus-watch script, writes a diary via the timeline, sends `awareness:event` to the window · [details](#sachin-services-awareness-manager-js) |
| `Fonix/services/awareness-timeline.js` | Turns raw focus signals into a readable day diary (segments, per-app time). | Added in Fonix: Yes · Automatic (background) · Pure data classes (Timeline, DayLedger) with no Electron, so it can be unit tested · [details](#sachin-services-awareness-timeline-js) |
| `Fonix/services/character-report.js` | Reports which character a paid user is on to the server so the team can see what is popular. | Added in Fonix: Partial · Automatic (background) · Builds a reporter that posts email + character with axios when the renderer asks · [details](#sachin-services-character-report-js) |
| `Fonix/services/chat-store.js` | Safely saves and loads the chat history file (`chats.json`) without freezing or corrupting it. | Added in Fonix: Yes · Automatic (background) · Async atomic writes plus checks that the file is a valid JSON array before it is trusted · [details](#sachin-services-chat-store-js) |
| `Fonix/services/computer-manager.js` | Runs the Agent S3 Python sidecar that lets the AI control the mouse and keyboard (computer use). | Added in Fonix: Yes · UI (voice/chat computer-use requests) + Automatic (background) · Spawns the Python runner, keeps it warm after sign-in, runs one task at a time, streams `computer:event` · [details](#sachin-services-computer-manager-js) |
| `Fonix/services/computer-overlay.js` | Shows the glow, cursor trail and status HUD on screen while the computer-use agent works. | Added in Fonix: Yes · Automatic (background) · Launches a separate Python process (`overlay_hud.py`) and talks to it over stdin/stdout · [details](#sachin-services-computer-overlay-js) |
| `Fonix/services/computer-runtime.js` | Finds the right Python, Tesseract and runner script for computer use, packaged or dev. | Added in Fonix: Yes · Automatic (background) · Checks the resources folder first, then dev lab paths, then system installs · [details](#sachin-services-computer-runtime-js) |
| `Fonix/services/desktop-manager.js` | Gives the AI tools to see and drive the desktop: screenshots, mouse, keyboard, windows, apps. | Added in Fonix: Yes · UI (AI tool calls from chat/voice) · Uses robotjs and screenshot-desktop; shrinks screenshots to JPEG to save tokens · [details](#sachin-services-desktop-manager-js) |
| `Fonix/services/desktop-presence-native.js` | Windows helper that puts the live wallpaper behind desktop icons and handles other native window tricks. | Added in Fonix: Yes · Automatic (background) · One PowerShell with compiled C# (WorkerW trick like Lively) controlled over a pipe, emits events · [details](#sachin-services-desktop-presence-native-js) |
| `Fonix/services/desktop-presence.js` | Lets the character live outside the app window: a notch overlay on minimize and an optional living wallpaper. | Added in Fonix: Yes · UI (title bar > Desktop; Settings presence options) · Creates a small always-on-top overlay window and a wallpaper window and relays state to the renderer · [details](#sachin-services-desktop-presence-js) |
| `Fonix/services/facelock-core.js` | The matching maths for Face Lock: compares face numbers with saved ones and PIN logic. | Added in Fonix: Yes · UI (Settings > Profile > Face Lock) · Pure Node code comparing 128-number embeddings with thresholds and coherence checks · [details](#sachin-services-facelock-core-js) |
| `Fonix/services/facelock-manager.js` | Owns the app lock state: enroll face, set/verify PIN, lock on start, PC lock or sleep. | Added in Fonix: Yes · UI (Settings > Profile > Face Lock, lock screen) · Keeps `locked` in main, saves encrypted data via key-store, unlocks only on a verified face or PIN · [details](#sachin-services-facelock-manager-js) |
| `Fonix/services/found-us-answer.js` | Cleans the 'Where did you hear about us?' answer before it is sent out. | Added in Fonix: Partial · UI (onboarding screen) · Regex and length checks on the source and note fields · [details](#sachin-services-found-us-answer-js) |
| `Fonix/services/frame-guard.js` | Security guard: stops Visual Hub iframes from navigating away and checks IPC senders. | Added in Fonix: Yes · Automatic (background) · Used by `will-frame-navigate` in main.js to block navigation, and checks IPC sender frames · [details](#sachin-services-frame-guard-js) |
| `Fonix/services/gesture-control.js` | Hand-gesture mouse control: the Electron side that opens the camera HUD window and applies commands. | Added in Fonix: Yes · UI (Gesture Control panel ON/OFF) + hotkey Ctrl+Alt+G to stop · Creates a click-through HUD window where the camera and MediaPipe run, then sends commands to the motor · [details](#sachin-services-gesture-control-js) |
| `Fonix/services/gesture-motor.js` | Moves the real cursor smoothly and presses buttons/keys from gesture commands. | Added in Fonix: Yes · Automatic (background) · Moves cursor ~60 times/s, yields when the user moves the mouse, releases stuck buttons via watchdog · [details](#sachin-services-gesture-motor-js) |
| `Fonix/services/ipc-policy.js` | Safety rules for risky IPC: shell commands, file access, open targets, fetch and kill. | Added in Fonix: Yes · Automatic (background) · Validates paths and commands, flags dangerous ones, asks for confirmation, blocks private-network URLs · [details](#sachin-services-ipc-policy-js) |
| `Fonix/services/key-store.js` | Stores provider API keys (Lifetime / Custom API) on disk encrypted with Windows DPAPI. | Added in Fonix: Yes · UI (Settings > Custom API keys) · Wraps Electron safeStorage; old plain files are upgraded on first read · [details](#sachin-services-key-store-js) |
| `Fonix/services/launch-at-login.js` | Lets the user choose to start the app with Windows (default off). | Added in Fonix: Yes · UI (Settings → Startup toggle) · sets the Windows login item (HKCU Run) via Electron and reads it back, so Task Manager changes are respected. · [details](#sachin-services-launch-at-login-js) |
| `Fonix/services/local-api.js` | Answers the local HTTP routes the UI calls (cloud AI, billing, feedback) without any backend. | Added in Fonix: Partial · Automatic (background) · small localhost HTTP handler; cloud routes return a clear "not configured" error so the app stays in BYOK/local mode. · [details](#sachin-services-local-api-js) |
| `Fonix/services/login-result-page.js` | Builds the HTML page shown in the browser after Google sign-in. | Added in Fonix: Yes · UI (browser page after Google login, "Back to Fonix app" button) · returns an escaped HTML string for the localhost OAuth callback. · [details](#sachin-services-login-result-page-js) |
| `Fonix/services/machine-id.js` | Gives one stable ID for this PC on every launch. | Added in Fonix: No · Automatic (background) · combines hardware identifiers (not "first disk serial") and saves it to a file so it never changes. · [details](#sachin-services-machine-id-js) |
| `Fonix/services/macos-permissions.js` | Asks macOS for microphone/accessibility/screen permissions on first launch. | Added in Fonix: No · Automatic (background) · calls Electron systemPreferences prompts on macOS only. · [details](#sachin-services-macos-permissions-js) |
| `Fonix/services/macos-updater.js` | Custom auto-updater for macOS (no Apple Developer ID). | Added in Fonix: No · Automatic (background) · reads latest-mac.yml, downloads the zip and checks SHA512, then installs itself. · [details](#sachin-services-macos-updater-js) |
| `Fonix/services/media-browser.js` | Plays songs/videos in the user's own browser and sends play/pause/next commands. | Added in Fonix: Yes · Automatic (voice or chat `play_media` tool) · finds the video with media-finder, opens it in the default browser, and controls it using Windows media keys / SMTC. · [details](#sachin-services-media-browser-js) |
| `Fonix/services/media-finder.js` | Searches YouTube for a song/video and builds links and "up next" lists. | Added in Fonix: Yes · Automatic (voice or chat `play_media` tool) · parses YouTube results page data (no API key), and turns YouTube/TikTok/Instagram/Vimeo links into official embeds. · [details](#sachin-services-media-finder-js) |
| `Fonix/services/neon/` | One client per Neon service: Postgres (`pg` pool), Auth (JWKS + session), AI Gateway, Functions and Realtime. | Added in Fonix: Yes · Automatic (background) + UI via IPC · reads the `NEON_*` vars `neon deploy` writes to `.env`; pooled `DATABASE_URL` for app traffic, unpooled for migrations; `npm run neon:smoke` tests every service end to end. · [details](#sachin-services-neon-index-js) |
| `Fonix/services/onboarding-answers.js` | Cleans onboarding Step 6 answers before they are saved as a lead. | Added in Fonix: No · Automatic (background) · checks id/length rules and drops junk so only clean `{q, question, a, answer}` items go out. · [details](#sachin-services-onboarding-answers-js) |
| `Fonix/services/platform-utils.js` | One place for OS checks (Windows/macOS/Linux) and OS-specific helpers. | Added in Fonix: Yes · Automatic (background) · exports `isWindows`, `isMac` etc. so services do not scatter `process.platform` checks. · [details](#sachin-services-platform-utils-js) |
| `Fonix/services/push-to-talk-gesture.js` | Works out press / hold / release / tap from Windows hotkey repeat signals. | Added in Fonix: Yes · Automatic (background; used by push-to-talk) · uses the timing of repeated WM_HOTKEY messages instead of a keyboard hook (avoids keylogger look). · [details](#sachin-services-push-to-talk-gesture-js) |
| `Fonix/services/push-to-talk-keys.js` | Key table and rules for which shortcuts are allowed for push-to-talk. | Added in Fonix: Yes · UI (Settings → AI Engine → shortcut picker) · maps KeyboardEvent.code to Windows virtual keys and blocks risky shortcuts like Ctrl+C. · [details](#sachin-services-push-to-talk-keys-js) |
| `Fonix/services/push-to-talk.js` | Push-to-talk: hold a global shortcut and Fonix listens, release and it answers. | Added in Fonix: Yes · UI (Settings → AI Engine → "How Fonix listens"; floating mic) · runs a small PowerShell/C# helper that calls Windows `RegisterHotKey`; saves choice in push-to-talk.json. · [details](#sachin-services-push-to-talk-js) |
| `Fonix/services/python-runtime.js` | Finds the bundled Python and launches venvs on it. | Added in Fonix: Yes · Automatic (background) · locates resources/python-runtime, fixes the venv `pyvenv.cfg` path on first run, or starts the interpreter directly if it cannot write. · [details](#sachin-services-python-runtime-js) |
| `Fonix/services/remote-control.js` | Lets a phone control the PC through Supabase Realtime. | Added in Fonix: Partial · UI (Settings → Fonix Remote) · opens a websocket to the user's private `remote-<userId>` channel; each new phone must be approved; session ends after 30 min idle. · [details](#sachin-services-remote-control-js) |
| `Fonix/services/server-clock.js` | Learns the gap between PC clock and server clock so token expiry is judged correctly. | Added in Fonix: No · Automatic (background) · records the difference from token `iat` and the server `Date` header. · [details](#sachin-services-server-clock-js) |
| `Fonix/services/shell-runner.js` | Runs the `os_exec` tool commands in real PowerShell. | Added in Fonix: Yes · Automatic (AI tool `os_exec`) · starts PowerShell with absolute path, -NoProfile, -NonInteractive, passes the command by env variable, and has a timeout. · [details](#sachin-services-shell-runner-js) |
| `Fonix/services/staged-updater.js` | Windows updater that finishes the update before restart. | Added in Fonix: Yes · UI (update banner: check / Restart to install) · downloads and pre-extracts the new version in the background, so restart is a quick swap. · [details](#sachin-services-staged-updater-js) |
| `Fonix/services/static-server.js` | Serves the built UI files from the local HTTP server and the media protocol. | Added in Fonix: Yes · Automatic (background) · static file handler plus a custom media scheme/protocol for bundled videos. · [details](#sachin-services-static-server-js) |
| `Fonix/services/telemetry.js` | Sends an "app opened" event and small per-task run counts. | Added in Fonix: Partial · Automatic (background) · sends email, anonymous install id, version, OS and counts only (no content) to a server. · [details](#sachin-services-telemetry-js) |
| `Fonix/services/visual-page-capture.js` | Takes a full-length PNG of the Visual Hub page. | Added in Fonix: Yes · UI (Visual Hub → Save) · re-mounts the page in a hidden window, measures full height, resizes with DevTools protocol, then captures. · [details](#sachin-services-visual-page-capture-js) |
| `Fonix/services/voice-beta-manager.js` | Owns the "Fonix Voice (Beta)" engine: start/stop, config, providers, work/visual/world/soul tasks. | Added in Fonix: Yes · UI (Voice Beta / "New" voice, Beta Settings) · spawns the Python engine and bridges the UI; routes use Fonix Cloud gateway or the user's own keys; Brain providers: Claude, OpenRouter, Gemini, Groq, xAI Grok and NVIDIA. · [details](#sachin-services-voice-beta-manager-js) |
| `Fonix/services/voice-reminders.js` | Reads the reminders list so Settings can show it. | Added in Fonix: Yes · UI (Settings → reminders list) · reads `.claude/scheduled_tasks.json` in the home folder; read-only. · [details](#sachin-services-voice-reminders-js) |
| `Fonix/services/voice-runtime.js` | Finds the Python and engine folder for Fonix Voice. | Added in Fonix: Yes · Automatic (background) · picks packaged resources/voice-runtime venv, or a dev venv, and the server.py path. · [details](#sachin-services-voice-runtime-js) |
| `Fonix/services/wake-word.js` | Runs a background listener for the wake word ("Fonix" or character name). | Added in Fonix: Yes · UI (Settings wake-word toggle and name) + Automatic · starts resources/wake_word_bg.py and reads its JSON lines; sends `wake-word-detected` to the UI. · [details](#sachin-services-wake-word-js) |
| `Fonix/services/weather.js` | Gets the weather forecast from MET Norway. | Added in Fonix: Yes · UI (weather card) · calls api.met.no with a User-Agent, caches by `Expires`, and rounds location to 2 decimals. · [details](#sachin-services-weather-js) |
| `Fonix/services/web-search.js` | Web search tool for Fonix Voice Beta. | Added in Fonix: Yes · Automatic (voice AI `web_search` tool) · uses the gateway `/v1/search` or the user's Gemini key, falling back to Claude's web search. · [details](#sachin-services-web-search-js) |
| `Fonix/services/world-feed.js` | Fetches news headlines for the "Today's Headlines" card. | Added in Fonix: Yes · UI (Today's Headlines card) · calls the GDELT DOC API, makes small thumbnails, caches 4 hours, and shows old news if a refresh fails. · [details](#sachin-services-world-feed-js) |
| `Fonix/services/memory/config.js` | Holds every tunable number (token budgets, weights, days) for Memory Core in one place. | Added in Fonix: Yes · Automatic (background) · plain constants object read by the other memory files; nothing runs here · [details](#sachin-services-memory-config-js) |
| `Fonix/services/memory/consolidate.js` | Runs safe, rule-based clean-up of memories when the PC is idle ("sleep"). | Added in Fonix: Yes · Automatic (background) · idle maintenance: expires old promises, promotes well-proven guesses, no AI rewriting · [details](#sachin-services-memory-consolidate-js) |
| `Fonix/services/memory/context.js` | Builds the "state card" and recall text that is shown to the voice model. | Added in Fonix: Yes · Automatic (background) · builds a short card (pinned, about user, open promises, last time) at connect time, within a token budget · [details](#sachin-services-memory-context-js) |
| `Fonix/services/memory/db.js` | Opens the SQLite memory database, checks it, and makes backups. No Electron code. | Added in Fonix: Yes · Automatic (background) · opens memory.db per account in WAL mode, runs quick check, daily/weekly/monthly backups with pruning · [details](#sachin-services-memory-db-js) |
| `Fonix/services/memory/digest.js` | After a chat ends, a cheap AI extracts memories, changes and promises, and code checks each one. | Added in Fonix: Yes · Automatic (background) · about 15 minutes after a chat ends, a job sends the chat to the model, then a code gate accepts or rejects each suggestion · [details](#sachin-services-memory-digest-js) |
| `Fonix/services/memory/jobs.js` | A background job queue saved in the database so work survives app restarts. | Added in Fonix: Yes · Automatic (background) · jobs table with idempotency keys and retries; unfinished jobs resume when the app reopens · [details](#sachin-services-memory-jobs-js) |
| `Fonix/services/memory/lexicon.js` | A small Urdu/Roman Urdu/Hindi/English word-group list so search finds the same idea in any language. | Added in Fonix: Yes · Automatic (background) · a query word is expanded to all words in its group (for example salary and tankhwa) · [details](#sachin-services-memory-lexicon-js) |
| `Fonix/services/memory/llm-relay.js` | Sends the digest AI request from the main process to the UI window, which makes the actual model call. | Added in Fonix: Yes · Automatic (background) · main sends a request, renderer calls the model with its own tokens/keys, and replies back · [details](#sachin-services-memory-llm-relay-js) |
| `Fonix/services/memory/normalize.js` | Turns text into one standard form so spelling or script changes do not lose a memory. | Added in Fonix: Yes · Automatic (background) · folds Urdu script, Roman Urdu, Hindi and English text into a stable search form and consonant skeleton · [details](#sachin-services-memory-normalize-js) |
| `Fonix/services/memory/recall-agent.js` | Voice "remember" helper: packs all memory into text and lets a model answer by meaning. | Added in Fonix: Yes · Automatic (background) · recall packs the person's memory, the renderer model answers, and the reply is parsed; falls back to word search · [details](#sachin-services-memory-recall-agent-js) |
| `Fonix/services/memory/schema.js` | Defines the SQLite tables and the migration list. | Added in Fonix: Yes · Automatic (background) · migrations only add (new tables, columns, indexes), never change old ones · [details](#sachin-services-memory-schema-js) |
| `Fonix/services/memory/search.js` | Finds memories without AI: words, word stems, name matches and scoring. | Added in Fonix: Yes · Automatic (background) · runs many channels (full word, stem, skeleton, entity, trigger) over memories, chats and episodes and ranks them · [details](#sachin-services-memory-search-js) |
| `Fonix/services/memory/secrets.js` | Removes passwords, OTPs and card numbers from chat text before it is saved. | Added in Fonix: Yes · Automatic (background) · pattern checks strip secrets on every write but leave phone numbers, dates and prices alone · [details](#sachin-services-memory-secrets-js) |
| `Fonix/services/memory/service.js` | The one front door to Memory Core for the rest of the app. | Added in Fonix: Yes · UI (Memory panel, voice recall, Awareness) and Automatic (background); reached by memory:* IPC · wires store, search, context, digest, jobs and backups together; never throws on start, goes ready:false if broken · [details](#sachin-services-memory-service-js) |
| `Fonix/services/memory/store.js` | The only place that writes and reads the memory database. | Added in Fonix: Yes · Automatic (background) · every write also redacts secrets, builds search forms, logs an event and checks for near-duplicates · [details](#sachin-services-memory-store-js) |
| `Fonix/services/memory/timefmt.js` | Turns timestamps into human words like "3 weeks ago (12 Sep 2026)" and back. | Added in Fonix: Yes · Automatic (background) · code does the date math so the model does not have to · [details](#sachin-services-memory-timefmt-js) |
| `Fonix/services/file-memory/migrate.js` | One-time copy of old memories (Memory Core, Hermes, old profile, memories.json) into the new notes folder. | Added in Fonix: Yes · Automatic (background) · once per account on first start: reads each legacy source, writes .md notes, backs up originals, writes a marker file · [details](#sachin-services-file-memory-migrate-js) |
| `Fonix/services/file-memory/official.js` | Copies the exact text and rules of Claude Code's official auto memory (CLI 2.1.318). | Added in Fonix: Yes · Automatic (background) · holds the official "# Memory" instructions, MEMORY.md size limits (200 lines / 25,000 chars) and index rebuild logic · [details](#sachin-services-file-memory-official-js) |
| `Fonix/services/file-memory/rules.js` | Builds the memory instructions given to each AI type. | Added in Fonix: Yes · Automatic (background) · joins official.js pieces into a prompt: Agent SDK rules, Classic (Gemini Live) card, Awareness index-only · [details](#sachin-services-file-memory-rules-js) |
| `Fonix/services/file-memory/service.js` | The one front door to the folder-of-notes memory, used by the app and voice engines. | Added in Fonix: Yes · Automatic (background) and UI (notes list); reached by file-memory:* IPC · memory lives in AppData\Fonix AI\Memory\<account>; AI writes MEMORY.md and notes, code watches the folder · [details](#sachin-services-file-memory-service-js) |
| `Fonix/services/file-memory/store.js` | Reads and writes the notes folder safely (MEMORY.md plus one .md per memory). | Added in Fonix: Yes · Automatic (background) · atomic writes, path safety checks, frontmatter parsing, hidden files blocked from the AI · [details](#sachin-services-file-memory-store-js) |
| `Fonix/services/visual-memory/faces.js` | Stores face numbers and a photo so the app can recognise people on camera, on this PC only. | Added in Fonix: Yes · UI (Faces / photo memory panel) and Automatic · saves 128-number face templates and a JPG per person; compares camera frames by a match threshold · [details](#sachin-services-visual-memory-faces-js) |
| `Fonix/services/visual-memory/photo-codec.js` | Prepares pictures for memory: resize, fix rotation, JPEG, and thumbnails. | Added in Fonix: Yes · UI (photo album) and Automatic · uses Electron nativeImage; reads the EXIF rotation flag by hand and rotates pixels · [details](#sachin-services-visual-memory-photo-codec-js) |
| `Fonix/services/visual-memory/photos.js` | Saves photo memories as a picture plus a note inside the memory folder (photo-memory/). | Added in Fonix: Yes · UI (photo album) · writes a .jpg and a .md note with image: in the header, and adds a line to MEMORY.md · [details](#sachin-services-visual-memory-photos-js) |
| `Fonix/services/visual-memory/service.js` | The one front door for photo memories and faces in the main process. | Added in Fonix: Yes · UI (photo album and face panel); reached by visual-memory:* IPC · takes photos from camera, chat or clipboard, saves through FileMemoryService, enrols and identifies faces · [details](#sachin-services-visual-memory-service-js) |
| `Fonix/services/skills/library.js` | Manages user skills as folders with SKILL.md in Claude Code's Agent Skills format. | Added in Fonix: Yes · UI (Skills screen: list, edit, save, delete, enable/disable, open folder); also used by voice engines · skills live in Documents\Stonic Data\skills\custom\<name>\SKILL.md; list, save, toggle, remove (to trash), repair old formats · [details](#sachin-services-skills-library-js) |
| `Fonix/services/subagents.js` | Runs the user's Agent Town workers: create/edit/delete profiles, per-agent skills, provider calls and run history. | Added in Fonix: Yes · UI (Settings → Agents, under Support) + Automatic (background) · one request per run to Gemini, OpenRouter, OpenAI, Groq, xAI or NVIDIA with the user's own key; skills are added to the agent's prompt; a new install starts with an empty team; keys are never written by this file. |
| `Fonix/services/routines.js` | The routines store and scheduler: when + what (reminder, instruction, background task). | Added in Fonix: Yes · UI (Settings → Routines) + Automatic (background) · rules once/weekly/monthly/interval, quiet hours, grace windows, atomic JSON at userData/routines.json; `node Fonix/services/routines.test.js` covers it. |
| `Fonix/main/ipc/subagent-handlers.js` | IPC for Agent Town: list, create, update, delete, run, cancel and read a result. | Added in Fonix: Yes · Automatic (background) · `subagents:*` channels, getters so managers can be created after handlers. |
| `Fonix/main/ipc/routine-handlers.js` | IPC for routines: list, add, update, remove, run now, quiet hours. | Added in Fonix: Yes · Automatic (background) · `routines:*` channels return `{ ok, result }` or `{ ok, error }`; emits `routines:event`. |
| `resources/stonic-voice/server.py` | Starts the Voice engine's local web server (FastAPI) that the app talks to. | Added in Fonix: Yes · Automatic (background) · launched as `python server.py` by `Fonix/services/voice-beta-manager.js` with a token and port; prints a JSON `ready` line · exposes /api/offer (WebRTC voice), /work/*, /beta/*, /soul/*, /visual/*, /world/*. · [details](#resources-stonic-voice-server-py) |
| `resources/stonic-voice/stonic_voice/__init__.py` | Marks the folder as a Python package and holds the version. | Added in Fonix: Yes · Automatic (background) · only sets `__version__ = 0.1.0`. · [details](#resources-stonic-voice-stonic-voice---init---py) |
| `resources/stonic-voice/stonic_voice/agent.py` | The 'brain': a Claude Agent SDK loop that thinks, runs tools (PowerShell, files, screen) and speaks results. | Added in Fonix: Yes · Automatic (background) · Core brain for both New and Classic voice. Biggest file (about 2100 lines) · Uses `claude-agent-sdk` with its bundled Claude Code CLI; uses safety.py, screen.py, schedules.py, bridge.py. · [details](#resources-stonic-voice-stonic-voice-agent-py) |
| `resources/stonic-voice/stonic_voice/agent_service.py` | Plugs the agent brain into the Pipecat voice pipeline in place of a normal LLM. | Added in Fonix: Yes · Automatic (background) · Used by New voice (pipeline.py) · Feeds finished user sentences to AgentBrain and streams its words to speech and captions. · [details](#resources-stonic-voice-stonic-voice-agent-service-py) |
| `resources/stonic-voice/stonic_voice/aim.py` | Asks the UI-TARS model 'where on screen is this thing?' and returns pixel coordinates. | Added in Fonix: Yes · Automatic (background) · Used by screen tools when aim mode is `uitars` · Calls OpenRouter `/chat/completions` with the user's own key. · [details](#resources-stonic-voice-stonic-voice-aim-py) |
| `resources/stonic-voice/stonic_voice/bridge.py` | Bridge between engine and app: engine asks the app to run its tools and waits for the answer. | Added in Fonix: Yes · Automatic (background) · Used for memory, web search, screenshot tools that live in the app · Sends `stonic-tool-call` over the WebRTC data channel; app replies via POST /beta/tool-result. · [details](#resources-stonic-voice-stonic-voice-bridge-py) |
| `resources/stonic-voice/stonic_voice/clip_ears.py` | Push-to-talk 'ears': records the whole clip while the key is held and transcribes it once. | Added in Fonix: Yes · Automatic (background) · Used by Push-to-talk (key hold) in New voice · Records Opus audio, then sends one transcription request; driven by `/beta/turn`. · [details](#resources-stonic-voice-stonic-voice-clip-ears-py) |
| `resources/stonic-voice/stonic_voice/cloud.py` | Routes listening, thinking and speaking through the Fonix Cloud gateway using the user's plan token. | Added in Fonix: Yes · Automatic (background) · Used when voice mode is `cloud` in Settings · Talks to gateway endpoints `/v1/voice-beta/listen`, `/v1/chat/completions`, `/v1/voice-beta/speech`. · [details](#resources-stonic-voice-stonic-voice-cloud-py) |
| `resources/stonic-voice/stonic_voice/config.py` | Holds engine settings: reads settings.toml and the config the app posts at runtime. | Added in Fonix: Yes · Automatic (background) · Used by every module; settings from Settings screen arrive via POST /beta/config · Keys stay in memory only, never written to disk. · [details](#resources-stonic-voice-stonic-voice-config-py) |
| `resources/stonic-voice/stonic_voice/ears.py` | Speech-to-text 'ears' that stay connected past Google's 10-minute Live limit by swapping connections. | Added in Fonix: Yes · Automatic (background) · Used by New voice conversation mode · Wraps Pipecat's Gemini STT and reconnects quietly. · [details](#resources-stonic-voice-stonic-voice-ears-py) |
| `resources/stonic-voice/stonic_voice/errors.py` | Turns pipeline errors into short codes (e.g. `gemini_key_invalid`) the app can show in plain words. | Added in Fonix: Yes · Automatic (background) · Error messages in the voice UI · Maps Pipecat error categories plus provider into a code. · [details](#resources-stonic-voice-stonic-voice-errors-py) |
| `resources/stonic-voice/stonic_voice/floor.py` | Decides 'is this person talking to me?' so the assistant ignores side conversations. | Added in Fonix: Yes · Automatic (background) · Used by New voice when the mic is always open · Adds a short moment line per heard sentence; the brain decides to reply or stay quiet. · [details](#resources-stonic-voice-stonic-voice-floor-py) |
| `resources/stonic-voice/stonic_voice/gemini_relay.py` | Translator so the Claude Code harness can run on free Gemini keys (Anthropic format in, Gemini REST out). | Added in Fonix: Yes · Automatic (background) · Used when the user picks the free Gemini key brain · Local bridge inside the engine; keeps the Gemini key out of the CLI's environment. · [details](#resources-stonic-voice-stonic-voice-gemini-relay-py) |
| `resources/stonic-voice/stonic_voice/hands.py` | Low-level screen hands: take screenshot, move/click mouse, type keys (Windows). | Added in Fonix: Yes · Automatic (background) · Used by screen.py tools · Uses ctypes and absolute mouse coordinates that survive display scaling. · [details](#resources-stonic-voice-stonic-voice-hands-py) |
| `resources/stonic-voice/stonic_voice/host.py` | Tells the app things by printing one JSON line on stdout (e.g. `ready` and port). | Added in Fonix: Yes · Automatic (background) · `voice-beta-manager.js` reads these lines · Prints `{"event": ...}` and flushes. · [details](#resources-stonic-voice-stonic-voice-host-py) |
| `resources/stonic-voice/stonic_voice/life.py` | Shared sense of time for characters (first talk, last talk) written by code, not AI. | Added in Fonix: Yes · Automatic (background) · Used when building the character prompt · Reads/writes `.talks.json` in the memory folder. · [details](#resources-stonic-voice-stonic-voice-life-py) |
| `resources/stonic-voice/stonic_voice/loudness_guard.py` | Stops the engine crashing if Windows Smart App Control blocks Pipecat's `loudness` DLL. | Added in Fonix: Yes · Automatic (background) · Automatic safety net at startup · Replaces the blocked module with a Python fallback for volume measuring. · [details](#resources-stonic-voice-stonic-voice-loudness-guard-py) |
| `resources/stonic-voice/stonic_voice/pipeline.py` | Builds one whole voice session: mic -> speech-to-text -> turn detection -> brain -> text-to-speech -> speaker. | Added in Fonix: Yes · Automatic (background) · Core of the New voice screen · Pipecat pipeline over WebRTC; uses ears.py, turns.py, agent_service.py, tts_gemini.py. · [details](#resources-stonic-voice-stonic-voice-pipeline-py) |
| `resources/stonic-voice/stonic_voice/providers.py` | Checks if an API key works and lists models for a provider. | Added in Fonix: Yes · Automatic (background) · Settings 'Check' button and model list · Uses the official anthropic, google-genai and openai libraries, imported lazily; NVIDIA goes through its OpenAI-compatible endpoint. · [details](#resources-stonic-voice-stonic-voice-providers-py) |
| `resources/stonic-voice/stonic_voice/safety.py` | Guard that looks at every PC action (PowerShell, file writes) before it runs: allow, redo or refuse. | Added in Fonix: Yes · Automatic (background) · Runs automatically before each tool call · Pattern checks on tool calls; mostly allows clear commands, blocks harmful ones such as wiping memory notes. · [details](#resources-stonic-voice-stonic-voice-safety-py) |
| `resources/stonic-voice/stonic_voice/schedules.py` | Reminders and timed tasks using Claude Code's own CronCreate/CronList/CronDelete tools. | Added in Fonix: Yes · Automatic (background) · Used by 'remind me at...' requests; app side `voice-reminders.js` relates · Only wires the harness tools in; the harness clock injects the prompt at the time. · [details](#resources-stonic-voice-stonic-voice-schedules-py) |
| `resources/stonic-voice/stonic_voice/screen.py` | Turns the screen hands into tools the brain can call (screenshot, click, type, scroll) with three aiming modes. | Added in Fonix: Yes · Automatic (background) · Used when the assistant controls the screen by voice · Aim modes: claude pixels, grid 0-1000 (Gemini), uitars (aim.py). Uses hands.py. · [details](#resources-stonic-voice-stonic-voice-screen-py) |
| `resources/stonic-voice/stonic_voice/desktop.py` | Desktop ke doosre programs ko naam se chalata hai: windows (minimize/maximize/snap/focus/move monitor), app kholna/band karna, installed apps, clipboard. | Added in Fonix: Yes · Automatic (voice/chat tool calls) · `DesktopTools.sdk_tools()` ek naye `desktop` MCP server par 5 tools deta hai; agent.py, pipeline.py (build_desktop), agent_service.py aur work.py se juda hua hai. Har kaam system se dobara parh kar batata hai; Fonix ki apni windows kabhi nishana nahi bantin. · [details](#resources-stonic-voice-stonic-voice-desktop-py) |
| `resources/stonic-voice/stonic_voice/soul.py` | Awareness 'soul': a background Claude run that reads, writes and tidies the user's memory notes. | Added in Fonix: Yes · Automatic (background) · Awareness feature (Sachin `awareness-manager.js` talks to it) · App calls POST /soul/think; steps and result come back as stdout JSON events. · [details](#resources-stonic-voice-stonic-voice-soul-py) |
| `resources/stonic-voice/stonic_voice/tts_gemini.py` | Text-to-speech with acting directions, using Gemini TTS (own key, or cloud). | Added in Fonix: Yes · Automatic (background) · Voice output in New voice · Splits '[soft] text' into style + words; has key and cloud speakers. · [details](#resources-stonic-voice-stonic-voice-tts-gemini-py) |
| `resources/stonic-voice/stonic_voice/turns.py` | Decides when the user's turn is finished: Smart Turn plus Google's full sentence. | Added in Fonix: Yes · Automatic (background) · Makes replies faster for short Urdu/Hindi phrases · Extends Pipecat turn logic. · [details](#resources-stonic-voice-stonic-voice-turns-py) |
| `resources/stonic-voice/stonic_voice/visual.py` | Visual Hub 'drawer': the same brain with no tools, only writes HTML for the Visual Hub page. | Added in Fonix: Yes · Automatic (background) · Visual Hub screen · App calls POST /visual/run; text streams back as stdout events. · [details](#resources-stonic-voice-stonic-voice-visual-py) |
| `resources/stonic-voice/stonic_voice/work.py` | Classic voice worker: a 'desk' that does PC tasks sent by Gemini Live and returns a short report. | Added in Fonix: Yes · Automatic (background) · Classic voice screen · POST /work/task -> AgentBrain (voice=False) -> report to Gemini Live via app. · [details](#resources-stonic-voice-stonic-voice-work-py) |
| `resources/stonic-voice/stonic_voice/world.py` | Daily 'Your world' brief: reads memories, searches the web, writes a JSON brief. | Added in Fonix: Yes · Automatic (background) · Left panel 'Your world' · App calls POST /world/run; limited number of searches. · [details](#resources-stonic-voice-stonic-voice-world-py) |
| `resources/stonic-voice/tests/selftest.py` | Post-install check that every Python package the engine needs can be imported. | Added in Fonix: Yes · Automatic (background) · run after `voice-runtime` setup · tries to import pipecat, anthropic, claude_agent_sdk, fastapi, etc. and lists failures. · [details](#resources-stonic-voice-tests-selftest-py) |
| `resources/stonic-voice/tests/test_desktop.py` | desktop.py ke bina-nuksan wale hisse: naam ka mel, apna process pehra, tools ka naqsha, clipboard round-trip. | Added in Fonix: Yes · Automatic (test only) · `python -m unittest discover -s tests -p "test_desktop.py"` voice-runtime venv se; 15 checks. · [details](#resources-stonic-voice-tests-test-desktop-py) |
| `resources/stonic-voice/requirements.txt` | Pinned Python packages for the voice engine. | Added in Fonix: Yes · Automatic (background) · installed with `--no-deps` into `voice-runtime/venv` by the setup script. · [details](#resources-stonic-voice-requirements-txt) |
| `resources/stonic-voice/settings.toml` | Engine's own tuning numbers (listening, turn timing, voice) the user does not change. | Added in Fonix: Yes · Automatic (background) · read by config.py at engine start. · [details](#resources-stonic-voice-settings-toml) |
| `resources/stonic-voice/prompt.md` | Main system prompt for the New voice assistant (placeholders {{NAME}}, {{CHARACTER}}). | Added in Fonix: Yes · Automatic (background) · loaded by the engine and filled with the chosen character. · [details](#resources-stonic-voice-prompt-md) |
| `resources/stonic-voice/agent_prompt.md` | Extra prompt describing what the assistant can do on the PC (PowerShell, files, screen). | Added in Fonix: Yes · Automatic (background) · appended to the prompt by agent.py. · [details](#resources-stonic-voice-agent-prompt-md) |
| `resources/stonic-voice/work_prompt.md` | Prompt for the Classic voice worker that does PC tasks and writes a short report. | Added in Fonix: Yes · Automatic (background) · loaded by work.py. · [details](#resources-stonic-voice-work-prompt-md) |
| `resources/stonic-voice/characters/female_soulmate.toml` | Voice acting settings for the 'Soulmate' character (dev only). | Added in Fonix: Partial · Automatic (background) · read when that character is chosen on the Characters screen. · [details](#resources-stonic-voice-characters-female-soulmate-toml) |
| `resources/stonic-voice/characters/male_jarvis.toml` | Voice acting settings for the 'Jarvis' character. | Added in Fonix: Yes · Automatic (background) · read when that character is chosen on the Characters screen. · [details](#resources-stonic-voice-characters-male-jarvis-toml) |
| `resources/stonic-computer/runner.py` | Fonix Computer sidecar: runs the Agent S3 brain that moves mouse and keyboard like a person. | Added in Fonix: Yes · Automatic (background) · started by `Fonix/services/computer-manager.js`; commands over stdin, events over stdout · uses `gui-agents`. · [details](#resources-stonic-computer-runner-py) |
| `resources/stonic-computer/overlay_hud.py` | Draws the screen border, glow, cursor comet and top HUD while the agent controls the PC. | Added in Fonix: Yes · Automatic (background) · started by `Fonix/services/computer-overlay.js` while a task runs. · [details](#resources-stonic-computer-overlay-hud-py) |
| `resources/stonic-computer/stonic_overlay.py` | Swaps the real Windows mouse cursor for the Fonix agent cursor during a task. | Added in Fonix: Yes · Automatic (background) · uses SetSystemCursor with the files in `cursors/`; restores user cursor when done. · [details](#resources-stonic-computer-stonic-overlay-py) |
| `resources/stonic-computer/esc_guard.py` | Makes only the real keyboard Esc stop the agent; Esc keys sent by the agent are ignored. | Added in Fonix: Yes · Automatic (background) · Windows low-level keyboard hook that checks the injected flag. · [details](#resources-stonic-computer-esc-guard-py) |
| `resources/stonic-computer/requirements.txt` | Pinned packages for the computer sidecar (gui-agents, openai, anthropic, pyautogui...). | Added in Fonix: Yes · Automatic (background) · installed `--no-deps` into `computer-runtime/venv` by setup script. · [details](#resources-stonic-computer-requirements-txt) |
| `resources/stonic-computer/cursors/` | Cursor image files (Bibata .cur and .png for pointer and text) used for the agent cursor. | Added in Fonix: Yes · Automatic (background) · loaded by stonic_overlay.py. · [details](#resources-stonic-computer-cursors) |
| `resources/wake_word_bg.py` | Background listener that hears the character's name or 'Fonix' and tells the app. | Added in Fonix: Yes · Automatic (background) · started by `Fonix/services/wake-word.js` with `--name`; prints JSON events on stdout. · [details](#resources-wake-word-bg-py) |
| `resources/app-update.yml` | Updater config pointing to the update server. | Added in Fonix: Partial · Automatic (background) · read by `Fonix/services/staged-updater.js`. · [details](#resources-app-update-yml) |
| `resources/stonic-gen3.marker` | Marker file so installers can tell Gen 3 folders from Gen 2 lifetime ones. | Added in Fonix: Yes · Automatic (background) · installer/repair scripts look for it; listed in package.json. · [details](#resources-stonic-gen3-marker) |
| `resources/computer-runtime/runtime.json` | Records how the computer Python runtime was built. | Added in Fonix: Partial · Automatic (background) · read by `Fonix/services/computer-runtime.js`. · [details](#resources-computer-runtime-runtime-json) |
| `resources/voice-runtime/runtime.json` | Records how the voice Python runtime was built. | Added in Fonix: Partial · Automatic (background) · read by `Fonix/services/voice-runtime.js`. · [details](#resources-voice-runtime-runtime-json) |
| `resources/voice-runtime/bytecode.json` | Report of precompiled Python bytecode for faster engine start. | Added in Fonix: Yes · Automatic (background) · written by the build step; read by the runtime. · [details](#resources-voice-runtime-bytecode-json) |
| `resources/computer-runtime/` | Folder: tesseract OCR (exe, DLLs, English data) and `venv` for the computer sidecar. Bulk binaries. | Added in Fonix: Yes · Automatic (background) · used by computer-runtime.js and runner.py for text on screen. · [details](#resources-computer-runtime) |
| `resources/voice-runtime/venv/` | Folder: the Python virtual environment with all voice engine packages. | Added in Fonix: Yes · Automatic (background) · python used to run server.py. · [details](#resources-voice-runtime-venv) |
| `resources/python-embedded/` | Folder: small embedded Python used by the app for helper scripts (e.g. wake word). | Added in Fonix: Yes · Automatic (background) · found by python-runtime.js. · [details](#resources-python-embedded) |
| `resources/python-runtime/` | Folder: full CPython 3.11 base used to build the two venvs. | Added in Fonix: Yes · Automatic (background) · base for voice-runtime and computer-runtime. · [details](#resources-python-runtime) |
| `resources/videos/README.md` | Notes about every video here and where it is used. | Added in Fonix: No · Not used by the app · developer notes only. · [details](#resources-videos-readme-md) |
| `resources/videos/light-female-1.mp4` | Living video of the light female character (Classic voice card). | Added in Fonix: Yes · UI (Classic voice card, avatar) · served by the local static server at `/videos/<name>`. · [details](#resources-videos-light-female-1-mp4) |
| `resources/videos/light-female-1r.mp4` | Same clip played backwards for a loop. | Added in Fonix: Yes · UI (Classic voice card, avatar) · served by the local static server at `/videos/<name>`. · [details](#resources-videos-light-female-1r-mp4) |
| `resources/videos/light-female-bob-1.mp4` | Bob hairstyle version of the character video. | Added in Fonix: Yes · UI (Classic voice card, avatar) · served by the local static server at `/videos/<name>`. · [details](#resources-videos-light-female-bob-1-mp4) |
| `resources/videos/light-female-bob-1r.mp4` | Reversed bob hairstyle video. | Added in Fonix: Yes · UI (Classic voice card, avatar) · served by the local static server at `/videos/<name>`. · [details](#resources-videos-light-female-bob-1r-mp4) |
| `resources/videos/light-female-silk-1.mp4` | Silk hairstyle version of the character video. | Added in Fonix: Yes · UI (Classic voice card, avatar) · served by the local static server at `/videos/<name>`. · [details](#resources-videos-light-female-silk-1-mp4) |
| `resources/videos/light-female-silk-1r.mp4` | Reversed silk hairstyle video. | Added in Fonix: Yes · UI (Classic voice card, avatar) · served by the local static server at `/videos/<name>`. · [details](#resources-videos-light-female-silk-1r-mp4) |
| `resources/videos/stonic-ai-engine-guide.mp4` | Tutorial video 'AI Engine guide' (8:48, Roman Urdu). | Added in Fonix: Partial · UI (Settings > Tutorials) · played in app, or opened in outside player. · [details](#resources-videos-stonic-ai-engine-guide-mp4) |
| `resources/public/logo.png` | App logo image. | Added in Fonix: Yes · UI (logo shown in app and installer) · static file. · [details](#resources-public-logo-png) |
| `resources/elevate.exe` | Small helper that runs a command as administrator (UAC). | Added in Fonix: Partial · Automatic (background) · launched when the app needs admin rights. · [details](#resources-elevate-exe) |
| `resources/swap-helper.exe` | Compiled helper that swaps in the new app files during an update. | Added in Fonix: Yes · Automatic (background) · launched by `Fonix/services/staged-updater.js` at update time. · [details](#resources-swap-helper-exe) |
| `Fonix/Desktop UI/src/main.jsx` | Entry point that loads the CSS and the bundle. | Added in Fonix: Yes · Automatic (background) · imports bundle/index.css and bundle/index.jsx, which mounts the app on #root. · [details](#sachin-desktop-ui-src-main-jsx) |
| `Fonix/Desktop UI/src/jsx-runtime-shim.js` | Makes compiled JSX use the one React copy inside the bundle. | Added in Fonix: Yes · Automatic (background) · vite alias maps react/jsx-runtime to the `j` export of markdown-*.js. · [details](#sachin-desktop-ui-src-jsx-runtime-shim-js) |
| `Fonix/Desktop UI/src/bundle/index.css` | All styling for the desktop UI (about 350 KB). | Added in Fonix: Yes · Automatic (background) · imported by main.jsx. · [details](#sachin-desktop-ui-src-bundle-index-css) |
| `Fonix/Desktop UI/src/bundle/markdown-BE2dNmuO.js` | Vendor chunk: React runtime plus markdown renderer. | Added in Fonix: Yes · Automatic (background) · imported by index.jsx and the jsx shim. · [details](#sachin-desktop-ui-src-bundle-markdown-be2dnmuo-js) |
| `Fonix/Desktop UI/src/bundle/react-iPBG5svX.js` | Vendor chunk: React helper exports. | Added in Fonix: Yes · Automatic (background) · imported by index.jsx. · [details](#sachin-desktop-ui-src-bundle-react-ipbg5svx-js) |
| `Fonix/Desktop UI/src/bundle/icons-DBEHCk3H.js` | Vendor chunk: the icon set used across the UI. | Added in Fonix: Yes · Automatic (background) · imported by index.jsx. · [details](#sachin-desktop-ui-src-bundle-icons-dbehck3h-js) |
| `Fonix/Desktop UI/src/bundle/particles.worker-BuS4w4Gk.js` | Web worker that animates the particle effects. | Added in Fonix: Yes · Automatic (background) · started by the orb/visual effects in index.jsx. · [details](#sachin-desktop-ui-src-bundle-particles-worker-bus4w4gk-js) |
| `Fonix/Desktop UI/src/bundle/ticker.worker-CVyXeOnM.js` | Tiny web worker that sends timer ticks. | Added in Fonix: Yes · Automatic (background) · posts regular ticks so timers keep running. · [details](#sachin-desktop-ui-src-bundle-ticker-worker-cvyxeonm-js) |
| `Fonix/Desktop UI/index.html` | HTML shell with the #root div and the Inter font link. | Added in Fonix: Yes · Automatic (background) · loads /src/main.jsx. · [details](#sachin-desktop-ui-index-html) |
| `Fonix/Desktop UI/vite.config.js` | Vite build settings for the UI. | Added in Fonix: Yes · Automatic (background) · base "./", port 5173, output to dist, jsx alias to the shim. · [details](#sachin-desktop-ui-vite-config-js) |
| `Fonix/Desktop UI/package.json` | Package file for the UI sub-project. | Added in Fonix: Yes · Automatic (background) · scripts dev, build, preview, format:bundle; only vite and prettier. · [details](#sachin-desktop-ui-package-json) |
| `Fonix/Desktop UI/public/facelock/` | Models and fonts for Face Lock (face detection and recognition). | Added in Fonix: Yes · UI (Settings → Face Lock, lock screen) · face_landmarker.task, sface.onnx and ONNX wasm run in the browser. · [details](#sachin-desktop-ui-public-facelock-) |
| `Fonix/Desktop UI/public/mediapipe/` | Hand-tracking model and wasm for gesture control. | Added in Fonix: Yes · UI (Settings → Gesture) · hand_landmarker.task via MediaPipe wasm. · [details](#sachin-desktop-ui-public-mediapipe-) |
| `Fonix/Desktop UI/public/onboarding/` | Voices, music, memory images and fonts for the first-run onboarding. | Added in Fonix: Yes · UI (Onboarding, Tutorials) · pre-recorded mp3 lines per character, score music, memory pictures. · [details](#sachin-desktop-ui-public-onboarding-) |
| `Fonix/Desktop UI/public/audio-processor-worklet.js` (audio worklet) | AudioWorklet that turns microphone sound into chunks for voice. | Added in Fonix: Yes · Automatic (background) · loaded when the mic starts for voice chat. · [details](#sachin-desktop-ui-public-audio-processor-worklet-js-audio-worklet) |
| `Fonix/Desktop UI/public/audio/` (sound effects) | UI sound effects (click, hover, boot, alert, mic, loading). | Added in Fonix: Yes · Automatic (background) · bundle fetches /audio/*.wav on actions. · [details](#sachin-desktop-ui-public-audio--sound-effects) |
| `Fonix/Desktop UI/public/avatar/ earth/ tour/ vendor/ logo files` (other public assets) | Avatar pictures, Earth textures, tour voice lines, mermaid.min.js, logos, remote QR. | Added in Fonix: Yes · UI (avatar, globe in Your world, diagrams, Fonix Remote) · static files. · [details](#sachin-desktop-ui-public-avatar--earth--tour--vendor--logo-files-other-public-assets) |
| `Fonix/Desktop UI/src/bundle/index.jsx` — Onboarding | First-run story where the user picks a character voice and answers questions. | Added in Fonix: Yes · UI (first launch screen; preview mode "stonicOnboarding") · plays recorded voice lines, saves answers and persona. · [details](#sachin-desktop-ui-src-bundle-index-jsx-onboarding) |
| `Fonix/Desktop UI/src/bundle/index.jsx` — AI Engine settings | Lets the user choose the AI brain and save API keys (Gemini, Claude/OpenRouter, Groq, Grok, OpenAI). | Added in Fonix: Yes · UI (Settings → AI Engine) · keys saved through save-*-token channels. · [details](#sachin-desktop-ui-src-bundle-index-jsx-ai-engine-settings) |
| `Fonix/Desktop UI/src/bundle/index.jsx` — Chat and voice assistant | Main talk screen: text chat and live voice with the assistant orb. | Added in Fonix: Yes · UI (home screen, "Talk to Fonix") · streams to Gemini/other models, speaks with voice runtime. · [details](#sachin-desktop-ui-src-bundle-index-jsx-chat-and-voice-assistant) |
| `Fonix/Desktop UI/src/bundle/index.jsx` — Assistant tools (agent tools) | Tools the AI can call: agent_task, manage_notes, manage_tasks, web_search, show_visual, generate_diagram, play_media, take_screenshot, look_at_camera, clipboard, recall/remember, notifications. | Added in Fonix: Partial · Automatic (background) · the model picks a tool, UI runs it through IPC. · [details](#sachin-desktop-ui-src-bundle-index-jsx-assistant-tools--agent-tools-) |
| `Fonix/Desktop UI/src/bundle/index.jsx` — Computer use (PC tasks) | AI controls the PC: clicks, types, screenshots (agent_task). | Added in Fonix: Partial · UI (chat command / agent task card) · calls computer:run, computer:status, computer:stop. · [details](#sachin-desktop-ui-src-bundle-index-jsx-computer-use--pc-tasks-) |
| `Fonix/Desktop UI/src/bundle/index.jsx` — Memory | Stores facts about the user and recalls them in chat ("Memories", MEMORY.md, soul diary). | Added in Fonix: Yes · UI (Memory / Memories panel) · memory-handlers.js stores locally. · [details](#sachin-desktop-ui-src-bundle-index-jsx-memory) |
| `Fonix/Desktop UI/src/bundle/index.jsx` — Vault | Private folder/notes area for imported files. | Added in Fonix: Partial · UI (Vault) · open-vault-folder, pick-folder, imported folders saved locally. · [details](#sachin-desktop-ui-src-bundle-index-jsx-vault) |
| `Fonix/Desktop UI/src/bundle/index.jsx` — Notes, Tasks and Dashboard | Notes and task lists plus a dashboard with settings. | Added in Fonix: Yes · UI (Notes, Tasks views; Dashboard) · load/save-notes, save-tasks, dashboard settings. · [details](#sachin-desktop-ui-src-bundle-index-jsx-notes--tasks-and-dashboard) |
| `Fonix/Desktop UI/src/bundle/index.jsx` — Face Lock | Locks the app with the user's face, with liveness check and face print. | Added in Fonix: Yes · UI (Face Lock screen, Settings → Face Lock) · camera plus sface model. · [details](#sachin-desktop-ui-src-bundle-index-jsx-face-lock) |
| `Fonix/Desktop UI/src/bundle/index.jsx` — Gesture control | Move the cursor, pinch to click and drag with the hand via camera, plus a command wheel. | Added in Fonix: Yes · UI (Settings → Gesture, HUD overlay) · MediaPipe hand tracking. · [details](#sachin-desktop-ui-src-bundle-index-jsx-gesture-control) |
| `Fonix/Desktop UI/src/bundle/index.jsx` — Awareness | Watches the active window and screen to give context-aware help. | Added in Fonix: Yes · UI (Settings → Awareness) · awareness:configure/snapshot/screenshot. · [details](#sachin-desktop-ui-src-bundle-index-jsx-awareness) |
| `Fonix/Desktop UI/src/bundle/index.jsx` — Push-to-talk and wake word | Hold a key or say a wake name to talk to the assistant. | Added in Fonix: Yes · UI (Settings → Push-to-talk, wake word name) · ptt:* and wake-word channels. · [details](#sachin-desktop-ui-src-bundle-index-jsx-push-to-talk-and-wake-word) |
| `Fonix/Desktop UI/src/bundle/index.jsx` — Start with Windows and auto-update | Start the app at login and update itself. | Added in Fonix: Partial · UI (Settings toggle "Start with Windows"; update prompt) · launch-at-login, check-for-updates, install-update. · [details](#sachin-desktop-ui-src-bundle-index-jsx-start-with-windows-and-auto-update) |
| `Fonix/Desktop UI/src/bundle/index.jsx` — Fonix Remote (phone) | Control the PC from a phone through the PWA. | Added in Fonix: Partial · UI (Settings → Fonix Remote, QR image) · remote-control-start/status/stop. · [details](#sachin-desktop-ui-src-bundle-index-jsx-stonic-remote--phone-) |
| `Fonix/Desktop UI/src/bundle/index.jsx` — WhatsApp | Send/receive WhatsApp from the assistant. | Added in Fonix: Yes · UI (WhatsApp panel) · whatsapp-handlers.js. · [details](#sachin-desktop-ui-src-bundle-index-jsx-whatsapp) |
| `Fonix/Desktop UI/src/bundle/index.jsx` — Your world (globe, weather, world feed) | Globe with day/night Earth, weather and news feed. | Added in Fonix: Yes · UI (Your world) · loads earth textures, calls weather and world-feed handlers. · [details](#sachin-desktop-ui-src-bundle-index-jsx-your-world--globe--weather--world-feed-) |
| `Fonix/Desktop UI/src/bundle/index.jsx` — Skills and MCP | Load user skills and add MCP servers. | Added in Fonix: Partial · UI (Skills list, MCP add/test) · skills-load-content, mcp-add/list/remove/test. · [details](#sachin-desktop-ui-src-bundle-index-jsx-skills-and-mcp) |
| `Fonix/Desktop UI/src/bundle/index.jsx` — Visual Hub and diagrams | AI draws visuals and mermaid diagrams on screen. | Added in Fonix: Yes · UI (Visual Hub panel; show_visual, generate_diagram) · uses OpenRouter or Gemini key. · [details](#sachin-desktop-ui-src-bundle-index-jsx-visual-hub-and-diagrams) |
| `Fonix/Desktop UI/src/bundle/index.jsx` — Media (YouTube and media control) | Play YouTube/music and control playback. | Added in Fonix: Yes · UI (play_media, media_control) · play-youtube-video, media finder. · [details](#sachin-desktop-ui-src-bundle-index-jsx-media--youtube-and-media-control-) |
| `Fonix/Desktop UI/src/bundle/index.jsx` — Tutorials and tour | Guided tour with voice lines. | Added in Fonix: Yes · UI (Tutorials) · tutorial-handlers.js, public/tour/voice. · [details](#sachin-desktop-ui-src-bundle-index-jsx-tutorials-and-tour) |
| `Fonix/Desktop UI/src/bundle/index.jsx` — Sign in, Fonix Cloud, plans and payments | Login, subscription, usage limits, RedotPay claim. | Added in Fonix: No · UI (Sign in, Settings → plan/portal, payment claim) · auth-*, polar-checkout, payment-claim-*. · [details](#sachin-desktop-ui-src-bundle-index-jsx-sign-in--stonic-cloud--plans-and-payments) |
| `Fonix/Desktop UI/src/bundle/index.jsx` — Settings tabs + Connect your AI | Agents is its own Settings tab (sidebar item under Support, next to Routines); Connect your AI has an NVIDIA key row (paste field, build.nvidia.com link). | Added in Fonix: Yes · UI (Settings → AI Engine, Settings → Agents, Settings → Routines, Agent Town tab) · renders agents-settings-panel.jsx / agent-town-panel.jsx / routines-panel.jsx and talks to `subagents:*` / `routines:*` / `get-save-nvidia-token`. |
| `Fonix/Desktop UI/src/agent-town-panel.jsx` + `.css` | Pixel-art Agent Town: the user's agents as characters in a large office, with zoom, refresh, task input, live runs and a status bar. | Added in Fonix: Yes · UI (Agents tab in the main screen) · uses the zero-dependency `agent-town` canvas library and talks to `subagents:*` IPC; click a character to select it. |
| `Fonix/Desktop UI/src/agents-settings-panel.jsx` + `.css` | Agent team editor, master-detail: left lists every agent, right edits name, brain, model (with paste), skills and purpose; add/delete/test; also exports the Brain model input. | Added in Fonix: Yes · UI (Settings → Agents; Brain field in Fonix Voice settings) · calls `subagents:*`; no model list is forced. |
| `Fonix/Desktop UI/src/routines-panel.jsx` + `.css` | Routine list and editor: quiet hours, new routine (say/do/task; daily, once, startup, idle), run/disable/delete. | Added in Fonix: Yes · UI (Settings → Routines) · calls `routines:*` and redraws on `routines:event`. |
| `Fonix/pwa/index.html` | Phone remote page layout. | Added in Fonix: Partial · UI (phone browser) · loads style.css and app.js, manifest. · [details](#sachin-pwa-index-html) |
| `Fonix/pwa/app.js` | Phone remote logic: connect, refresh token, send messages. | Added in Fonix: Partial · UI (phone browser) · StonicRemoteApp opens a websocket to Supabase Realtime. · [details](#sachin-pwa-app-js) |
| `Fonix/pwa/style.css` | Styles for the phone page. | Added in Fonix: Yes · UI (phone browser) · dark mobile layout. · [details](#sachin-pwa-style-css) |
| `Fonix/pwa/sw.js` | Service worker so the phone page works offline (UI only). | Added in Fonix: Yes · Automatic (background) · caches html, css, js, manifest, logo (cache v4). · [details](#sachin-pwa-sw-js) |
| `Fonix/pwa/manifest.json` | Makes the page installable as a phone app. | Added in Fonix: Yes · Automatic (background) · name "Fonix Remote", fullscreen, portrait. · [details](#sachin-pwa-manifest-json) |
| `Fonix/pwa/icon-192.png / icon-512.png / logo.png / logo_backup.png` (images) | App icons and logo for the phone page. | Added in Fonix: Yes · Automatic (background) · referenced by manifest and html. · [details](#sachin-pwa-icon-192-png---icon-512-png---logo-png---logo-backup-png-images) |
| `package.json` | Root project file: scripts, dependencies and electron-builder config. | Added in Fonix: Yes · Automatic (background) · npm start builds UI then runs Electron; build:win makes the installer. · [details](#package-json) |
| `README.md` | Short how-to for running the app. | Added in Fonix: Yes · Automatic (background) · docs only. · [details](#readme-md) |
| `FEATURES.md` | Feature checklist for the project. | Added in Fonix: Partial · Automatic (background) · docs only. · [details](#features-md) |
| `AGENTS.md` | Guide for AI agents working in the repo. | Added in Fonix: Yes · Automatic (background) · read by Claude Code. · [details](#agents-md) |
| `CLAUDE.md` | Points Claude Code at AGENTS.md. | Added in Fonix: Yes · Automatic (background) · one line `@AGENTS.md`. · [details](#claude-md) |
| `Fonix-Launcher.bat` | Double-click menu to install and run the app. | Added in Fonix: Yes · UI (console menu: Install / Run / Install and Run) · runs npm install and npm start. · [details](#stonic-launcher-bat) |
| `.gitignore` | Tells git to skip node_modules, dist and .stage. | Added in Fonix: Yes · Automatic (background) · git only. · [details](#-gitignore) |
| `scripts/start.js` | One helper script: launch app, smoke test, build Python runtimes, bytecode, prebuild. | Added in Fonix: Yes · Automatic (background) · run by npm scripts (test, build:*-runtime, prebuild). · [details](#scripts-start-js) |
| `scripts/protect-js.js` | Production hardening: compiles main JS to bytecode and obfuscates preload. | Added in Fonix: Yes · Automatic (background) · runs in prebuild:win. · [details](#scripts-protect-js-js) |
| `.github/workflows/build-windows-installer.yml` | CI: syntax-check JS then build the Windows installer. | Added in Fonix: Yes · Automatic (background) · runs on push to main, v* tags and manual dispatch. · [details](#-github-workflows-build-windows-installer-yml) |

---

## Details

<a id="sachin-main-js"></a>
### `Fonix/main.js`
- Runs at app start: single-instance lock, autoplay switch, local UI static server (UI_DIR = Desktop UI/dist, else old bundle), `stonic-media://` video protocol.
- Creates the main window, system tray, ComputerManager, AwarenessManager, FaceLockManager, memory services, VoiceBeta, push-to-talk, desktop presence, gesture control, wake word.
- Directly owns IPC: `startup:get-launch`, `startup:used`, `close-window`, `stonic-cloud-supabase-config`, `maya-cloud-supabase-config`, and update stubs `check-for-updates` / `install-update` when no updater exists; optional IPC trace via `STONIC_IPC_TRACE=1`.
- Closing the window sends the app to the tray; real quit only through requestQuit (waits for Face Lock check).
- Complete and in use. Notes: large (~800 lines) and comments are in Roman Urdu/Hindi; still contains `maya-cloud-supabase-config` legacy channel name.

<a id="sachin-preload-js"></a>
### `Fonix/preload.js`
- Uses contextBridge to expose `electronAPI`; renderer has no Node access.
- Holds a hand-maintained allowlist (`INVOKE_CHANNELS`) between `@generated-ipc-allowlist` markers; unknown channels return a 'No handler registered' style error.
- Forwards calls to the IPC trace when tracing is on; also exposes webFrame zoom helpers.
- Every UI screen depends on it; any new IPC channel must be added to the allowlist in the same change.
- Complete.

<a id="sachin-main-bootstrap-stonic-bootstrap-js"></a>
### `Fonix/main/bootstrap/stonic-bootstrap.js`
- Writes default persona (`SOUL.md`, a 'Loyal Butler') and `MEMORY.md` if missing.
- Exports `getStonicBootstrapDir` and `getStonicMemoryDir` used by app-handlers and memory code.
- Called from main.js.
- Complete. Folder is `Documents/Fonix Data` (the old `Stonic Data` folder is merged into it once at startup).

<a id="sachin-main-shared-paths-js"></a>
### `Fonix/main/shared/paths.js`
- Returns paths for memories, profile, notes, tasks, chats, history, contacts, API key files, voice mode, vault, Google auth, WhatsApp settings.
- Used by app-handlers and system code for reading/writing JSON.
- Complete. Some key files are stored as plain JSON in userData (check key-store for encryption).

<a id="sachin-main-ipc-index-js"></a>
### `Fonix/main/ipc/index.js`
- Registers system, skills, WhatsApp, desktop, computer, awareness, memory, face lock, onboarding, voice beta, file memory, visual memory, world feed, weather, tutorial and remote-control handlers.
- Managers are passed as getters because they are created after the handlers register.
- Called from main.js.
- Complete.

<a id="sachin-main-ipc-app-handlers-js"></a>
### `Fonix/main/ipc/app-handlers.js`
- Auth: Supabase email/password and Google login (`auth-*`, `access-check`, `license-passed`, session refresh, cloud device key).
- Local data: `load/save` notes, tasks, memories, chats, history, contacts, profile, dashboard settings, imported folders.
- API tokens for Gemini, Groq, Grok, OpenAI, OpenRouter, custom models, voice mode/provider, sub-agent config, auto-update toggle.
- Misc: window minimize, external links, neural browser, YouTube, vault folder, info panel, `mcp-list/add/remove/test`, bootstrap file read/write, found-us and lead forms.
- Licence/plan decisions come only from the Worker (`/api/me/entitlement`, fail closed): `access-check`, `license-passed`, `plan-menu`. New channel `auth-sign-in-password` (email + password). `polar-checkout` / `subscription-portal` open the website; `payment-claim-*` call `/api/me/payment-claim` (not on the Worker yet). `report-character` uses `character-report.js`; telemetry and device id (`machine-id.js`) and server clock (`server-clock.js`) are wired here.
- Very large (~900 lines); mixes many topics and would be easier to maintain if split.

<a id="sachin-main-ipc-awareness-handlers-js"></a>
### `Fonix/main/ipc/awareness-handlers.js`
- Channels: `awareness:configure`, `awareness:snapshot`, `awareness:screenshot`, `awareness:log`.
- Talks to AwarenessManager (services/awareness-manager).
- Returns `{ok:false}` if the manager is not ready.
- Complete and small.

<a id="sachin-main-ipc-computer-handlers-js"></a>
### `Fonix/main/ipc/computer-handlers.js`
- Channels: `computer:configure`, `status`, `run`, `stop`, `result`.
- Connects to ComputerManager and the Python computer-use runtime.
- Renderer passes cloud gateway and device key via configure.
- Complete as a thin bridge; real work is in services.

<a id="sachin-main-ipc-facelock-handlers-js"></a>
### `Fonix/main/ipc/facelock-handlers.js`
- Channels: `facelock:status`, `verify-face`, `verify-pin`, `enroll`, `change-pin`, `disable`, `lock-now`.
- Uses FaceLockManager; face prints and PIN hash never leave main process.
- Sub-windows are blocked except for read-only status.
- Complete.

<a id="sachin-main-ipc-file-memory-handlers-js"></a>
### `Fonix/main/ipc/file-memory-handlers.js`
- Channels: `status`, `card`, `agent`, `tool`, `grep`, `list`, `read`, `save`, `delete`, `open-folder`.
- Backed by FileMemoryService; broadcasts changes to all windows.
- Never throws; returns `{ok:false, reason}` when disabled or signed out.
- Complete.

<a id="sachin-main-ipc-memory-handlers-js"></a>
### `Fonix/main/ipc/memory-handlers.js`
- About 30 channels: append-turns, remember, recall, recall-pack, forget, pin, update, list, detail, intentions, sessions, backup, export, character events, LLM relay (`llm-ready`, `llm-reply`).
- Backed by MemoryService and LlmRelay.
- Never throws; if memory is off the renderer falls back to the old path.
- Complete.

<a id="sachin-main-ipc-neon-handlers-js"></a>
### `Fonix/main/ipc/neon-handlers.js`
- Channels: `neon:status`, `neon:db-health`, `neon:auth-config`, `neon:auth-session`, `neon:auth-verify`, `neon:ai-models`, `neon:ai-chat`, `neon:function-call`, `neon:realtime-seal`.
- Uses `Fonix/services/neon`; every reply is `{ ok, data }` or `{ ok, error, status }`, so the renderer never receives a raw exception or a secret.
- Registered in `main/ipc/index.js`; the channel names are also in the preload allowlist.

<a id="sachin-main-ipc-onboarding-handlers-js"></a>
### `Fonix/main/ipc/onboarding-handlers.js`
- One channel: `onboarding:machine-scan`.
- Fast, no child processes.
- Complete.

<a id="sachin-main-ipc-skills-handlers-js"></a>
### `Fonix/main/ipc/skills-handlers.js`
- Channels: `skills-get-all`, `skills-load-content`, `skills-save`, `skills-delete`, `skills-toggle`, `skills-open-folder`.
- Uses SkillsLibrary; also exports `getSkillsLibrary` used by main.js.
- Folder path must not change (existing installs depend on it).
- Complete.

<a id="sachin-main-ipc-system-handlers-js"></a>
### `Fonix/main/ipc/system-handlers.js`
- Channels include `system-exec-command`, `system-cancel-command`, `system-fs-op`, `system-open`, `web-search`, `search-files-content`, `read-file-content`, `pick-and-read-files`, `clipboard-read/write`, `send-notification`, `http-fetch`, `get-detailed-system-info`, `get-processes`, `kill-process`, `window-control`, `save-image`, `visual-hub-capture*`, `get-openrouter-models`.
- Heavy libraries (systeminformation, axios, mime-types) load lazily.
- Powerful (runs shell commands, kills processes): safety depends on ipc-policy; review before shipping.
- Complete; large file (~750 lines).

<a id="sachin-main-ipc-tutorial-handlers-js"></a>
### `Fonix/main/ipc/tutorial-handlers.js`
- Channels: `tutorial-video:info`, `tutorial-video:open-external`.
- Only ids from the renderer, never paths (safe).
- Uses `getMediaDir` from main.js (resources/videos).
- Complete; depends on videos existing in resources.

<a id="sachin-main-ipc-visual-memory-handlers-js"></a>
### `Fonix/main/ipc/visual-memory-handlers.js`
- Channels: `visual-memory:status/photos/thumb/open/save/update/forget` and `face-status/identify/photo/enroll/rename/forget`.
- Backed by VisualMemoryService.
- Separate from Face Lock.
- Complete.

<a id="sachin-main-ipc-voice-beta-handlers-js"></a>
### `Fonix/main/ipc/voice-beta-handlers.js`
- About 25 channels: config, provider check, start, hangup, web-search, stage-files, work-task/status/stop, visual-run, world-run, soul-think, reminders.
- Access is decided by the main process (`mgr.isAllowed`), not the UI.
- Uses VoiceBetaManager and voice-reminders.
- Complete.

<a id="sachin-main-ipc-weather-handlers-js"></a>
### `Fonix/main/ipc/weather-handlers.js`
- Channel: `weather:get`.
- Uses services/weather.js and Electron `net`.
- Returns cached or stale data on error.
- Complete.

<a id="sachin-main-ipc-whatsapp-handlers-js"></a>
### `Fonix/main/ipc/whatsapp-handlers.js`
- Channels: `keyboard-press`, `keyboard-type` using `@jitsi/robotjs`.
- Old blind `send-whatsapp-keyboard` was removed (6 Nov 2026).
- Name is misleading: it is now just a generic keyboard handler.
- Needs robotjs native module to be installed.

<a id="sachin-main-ipc-world-feed-handlers-js"></a>
### `Fonix/main/ipc/world-feed-handlers.js`
- Channels: `world-feed:get`, `world-feed:open`.
- Uses services/world-feed.js.
- Renderer never loads outside content directly.
- Complete.

<a id="sachin-services-account-profile-js"></a>
### `Fonix/services/account-profile.js`
- Exports `profileFromAuth({email, token})` and returns email, display name and picture link.
- Used by `main/ipc/app-handlers.js` to feed the title-bar account menu.
- No network calls; token refresh gives a new picture automatically.
- Complete and small. Comments are in Roman Urdu.

<a id="sachin-services-awareness-focus-watch-js"></a>
### `Fonix/services/awareness-focus-watch.js`
- Exports `FOCUS_WATCH_PS1`, a PowerShell source string (loop is compiled C#, to save CPU).
- Run only by `awareness-manager.js`.
- Windows only; mac uses AppleScript in the manager instead.
- Complete. If antivirus blocks PowerShell, awareness keeps running without window names.

<a id="sachin-services-awareness-manager-js"></a>
### `Fonix/services/awareness-manager.js`
- Class `AwarenessManager`; only runs when the user setting is ON.
- Handlers in `main/ipc/awareness-handlers.js`: `awareness:configure`, `awareness:snapshot`, `awareness:screenshot`, `awareness:log`.
- Uses `awareness-focus-watch.js`, `awareness-timeline.js`, `platform-utils.js`. Created in `main.js`.
- Screenshots only when the renderer asks; the 'decision' brain lives in the renderer.
- Complete; treats video watching as 'present', not 'away'.

<a id="sachin-services-awareness-timeline-js"></a>
### `Fonix/services/awareness-timeline.js`
- Exports `Timeline`, `DayLedger`, `dayKey`, `sanitizeFocus`, `humanMinutes` and timing constants.
- Used only by `awareness-manager.js`.
- Has a test file (`awareness-timeline.test.js`) according to the comments.
- Complete.

<a id="sachin-services-character-report-js"></a>
### `Fonix/services/character-report.js`
- Exports `createCharacterReporter`, `isCharacterId`, `CHARACTER_RE`.
- Nothing requires this file; the IPC `report-character` in `app-handlers.js` is a stub that just returns success.
- Needs a server table (`user_characters`) that is not in this repo yet.
- Written but not wired in, so it does nothing today.

<a id="sachin-services-chat-store-js"></a>
### `Fonix/services/chat-store.js`
- Exports `createChatStore`, `looksLikeJsonArray`, `parseChatsText`.
- Used by `main/ipc/app-handlers.js` for chat load/save IPC (path from `paths.getChatsPath`).
- Fixes an old bug where a crash mid-write erased all chats.
- Complete.

<a id="sachin-services-computer-manager-js"></a>
### `Fonix/services/computer-manager.js`
- Class `ComputerManager` plus `EMERGENCY_SHORTCUT` (a stop hotkey).
- IPC in `main/ipc/computer-handlers.js`: `computer:configure`, `status`, `run`, `stop`, `result`.
- Uses `computer-runtime.js`, `python-runtime.js`; the overlay is in `computer-overlay.js`. Created in `main.js`.
- Needs the bundled Python venv and Tesseract; large file (~1000 lines).

<a id="sachin-services-computer-overlay-js"></a>
### `Fonix/services/computer-overlay.js`
- Class `ComputerOverlay`, constant `LINGER_MS`.
- Created in `main.js` and fed by `computer-manager.js` events.
- HUD is click-through so the agent's clicks pass through.
- Depends on the Python runtime; not an Electron window.

<a id="sachin-services-computer-runtime-js"></a>
### `Fonix/services/computer-runtime.js`
- Exports `resolveLaunch`, `resolvePython`, `resolveTesseract`, `resolveRunnerScript`, `describeRuntime`, `restoreSystemCursors`, `killProcessTree`.
- Used by `computer-manager.js`, `computer-overlay.js` and `voice-beta-manager.js`.
- Dev fallback points at a personal lab venv path, which will not exist on other machines.
- Complete.

<a id="sachin-services-desktop-manager-js"></a>
### `Fonix/services/desktop-manager.js`
- Exports `registerDesktopHandlers`, registered from `main/ipc/index.js`.
- IPC channels: `desktop-screenshot`, `desktop-mouse-move`, `desktop-mouse-click`, `desktop-mouse-drag`, `desktop-mouse-toggle`, `desktop-scroll`, `desktop-get-screen-size`, `desktop-get-active-window`, `desktop-list-windows`, `desktop-open-application` and more.
- Native module robotjs must be built for Electron.
- Complete; this is the older, simpler path next to the Agent S3 sidecar.

<a id="sachin-services-desktop-presence-native-js"></a>
### `Fonix/services/desktop-presence-native.js`
- Exports `PresenceNative`, `PRESENCE_HELPER_PS1`, `hwndToString`.
- Used only by `desktop-presence.js`.
- Windows only.
- Complete but large and hard to test.

<a id="sachin-services-desktop-presence-js"></a>
### `Fonix/services/desktop-presence.js`
- Class `DesktopPresence`, helper `overlayBox`.
- IPC: `presence:get-state`, `presence:set-prefs`, `presence:go-desktop`, `presence:host-ready`, `presence:snapshot`, `presence:frame`, `presence:overlay-ready`, `presence:hit`, `presence:command`, `presence:open-main`, `presence:wallpaper-ready`.
- Uses `desktop-presence-native.js`; created in `main.js`.
- Complete; user opt-in only.

<a id="sachin-services-facelock-core-js"></a>
### `Fonix/services/facelock-core.js`
- Exports limits and thresholds (`MATCH_THRESHOLD`, `MIN_TEMPLATES` and so on) and match helpers.
- Used by `facelock-manager.js`.
- Face detection and embedding happen in the renderer; only the final match is here, so the unlock decision stays in main.
- Complete, with a test file per comments.

<a id="sachin-services-facelock-manager-js"></a>
### `Fonix/services/facelock-manager.js`
- Class `FaceLockManager`, `FILE_NAME`.
- IPC in `main/ipc/facelock-handlers.js`: `facelock:status`, `verify-face`, `verify-pin`, `enroll`, `change-pin`, `disable`, `lock-now`.
- Uses `facelock-core.js`, `key-store.js`; created in `main.js`.
- Does nothing when the user has it off. Complete.

<a id="sachin-services-found-us-answer-js"></a>
### `Fonix/services/found-us-answer.js`
- Exports `cleanFoundAnswer`, `acceptFoundUsConfig`.
- Nothing requires it. `found-us:save` in `app-handlers.js` handles the answer itself and `found-us:config` returns null.
- Written but not wired in, so the cleaning is skipped.

<a id="sachin-services-frame-guard-js"></a>
### `Fonix/services/frame-guard.js`
- Exports `shouldBlockFrameNavigation`, `isHubPageFrame`, `isAppTopFrame`, `installIpcSenderGuard`.
- Used by `main.js`.
- Stops hub pages from loading other sites or leaking data through URLs.
- Complete.

<a id="sachin-services-gesture-control-js"></a>
### `Fonix/services/gesture-control.js`
- Class `GestureControl`, `sanitizePrefs`, `sanitizeTelemetry`, `STOP_HOTKEY`.
- IPC: `gesture:get-state`, `start`, `stop`, `set-prefs`, `hud-init`, `gesture:hud`.
- Uses `gesture-motor.js`, robotjs; turns off on Face Lock, PC lock or sleep. Created in `main.js`.
- Does not start by itself. Complete.

<a id="sachin-services-gesture-motor-js"></a>
### `Fonix/services/gesture-motor.js`
- Class `GestureMotor`, `KEYS`, `YIELD_DIP`, `BUTTON_WATCHDOG_MS`.
- Used by `gesture-control.js`; has no Electron code so it is testable.
- Only a fixed allowed list of keys, nothing arbitrary from the renderer.
- Complete.

<a id="sachin-services-ipc-policy-js"></a>
### `Fonix/services/ipc-policy.js`
- Exports `assertFsAllowed`, `isDangerousCommand`, `classifyOpenTarget`, `confirmAction`, `isPrivateHost`, `assertPublicHttpUrl` and more.
- Used by `main/ipc/system-handlers.js`.
- Plain Node so it can be tested.
- Complete; this is the main guard against the AI doing harm.

<a id="sachin-services-key-store-js"></a>
### `Fonix/services/key-store.js`
- Exports `readKey`, `writeKeys`, `readObject`, `writeObject`, `encryptionAvailable`, `ENC_MARK`.
- Used by `main.js`, `main/ipc/app-handlers.js`, `system-handlers.js`, `facelock-manager.js`, `voice-beta-manager.js`.
- Same format as `auth.json`: only the same Windows user can decrypt.
- Complete.

<a id="sachin-services-launch-at-login-js"></a>
### `Fonix/services/launch-at-login.js`
- Handles IPC `startup:get-state` and `startup:set-enabled`.
- Used by main.js; supports a "quiet start" (only the floating widget shows).
- If the user turns it off in Windows Startup apps, the app shows OFF too.
- Looks complete. Comments are in Roman Urdu.

<a id="sachin-services-local-api-js"></a>
### `Fonix/services/local-api.js`
- Exports `createLocalApi`, `getApiBase`, `workerRequest`. `getApiBase()` is the one website/Worker address (default production site, override with env `STONIC_API_BASE`).
- `/balance`, `/v1/chat/completions`, `/v1/device-keys`, `/extra-usage`, `/feedback`, `/payment-config` forward to the Worker with the signed-in token; no token or any error = no cloud (fail closed, BYOK). `/payment-config` also returns `siteUrl` (the website base) so the UI's "Get key" link opens the real website, and `/terms`, `/refund`, `/changelog`, `/account`, `/checkout`, `/cloud`, `/pricing`, `/app`, `/download`, `/installer` 302-redirect to that website.
- Worker routes `/api/me/balance` and the `/v1/*` cloud AI routes do not exist yet (see server notes).

<a id="sachin-services-login-result-page-js"></a>
### `Fonix/services/login-result-page.js`
- Exports `loginResultPage` and `escapeHtml`.
- Used by main/ipc/app-handlers.js.
- Page does not auto-close or auto-focus the app; user clicks the button.
- Complete. Still says "Fonix" in text (not renamed).

<a id="sachin-services-machine-id-js"></a>
### `Fonix/services/machine-id.js`
- Exports `getMachineId`, `pickDisk`, `hardwareId`.
- Meant for device-slot, device key and telemetry identity.
- No `require` found in the source code (only in the old built bundle), so it looks unused in V3.
- Code itself looks finished; wiring is missing.

<a id="sachin-services-macos-permissions-js"></a>
### `Fonix/services/macos-permissions.js`
- Exports `bootstrapMacPermissions`.
- Nothing requires it, so it is not run.
- The app targets Windows, so this is leftover from Stonic V2.

<a id="sachin-services-macos-updater-js"></a>
### `Fonix/services/macos-updater.js`
- Registers IPC `install-update` and `check-for-updates` (same names as the Windows updater).
- Not required by any file; macOS is not a target.
- Would clash with staged-updater.js handlers if both were loaded.

<a id="sachin-services-media-browser-js"></a>
### `Fonix/services/media-browser.js`
- IPC `media:play` and `media:control`.
- Exports `createMediaBrowser`, `runMediaControl`, `buildSmtcScript`.
- Depends on media-finder.js.
- No require from main.js was found in source; check it is registered.

<a id="sachin-services-media-finder-js"></a>
### `Fonix/services/media-finder.js`
- Used by media-browser.js.
- Scrapes `ytInitialData`, so it can break if YouTube changes its page.
- Large file (~700 lines); looks complete.

<a id="sachin-services-neon-index-js"></a>
### `Fonix/services/neon/`
- Exports `config`, `postgres`, `auth`, `ai`, `functions`, `realtime`, `status`, `selfTest`, `shutdown`.
- `config.js` reads `DATABASE_URL(_UNPOOLED)`, `NEON_AUTH_BASE_URL`/`NEON_AUTH_JWKS_URL`, `NEON_AI_GATEWAY_BASE_URL`/`TOKEN`, `NEON_BRANCH_ID`/`NEON_FUNCTION_HOST_SUFFIX`, `NEON_REALTIME_URL`/`SECRET`; `status()` returns booleans only, never a secret.
- `postgres.js` keeps one small `pg` pool for the Electron main process (`DATABASE_URL`, pooled); `auth.js` verifies Better Auth EdDSA JWTs with jose against the branch JWKS and can read a session; `ai.js` speaks the OpenAI-compatible `/v1` gateway; `functions.js` builds `https://<branch>-<slug><host suffix>`; `realtime.js` seals and streams live queries with `@neon/realtime` (ESM loaded via dynamic import).
- Schema lives in `migrations/` and is applied to the direct URL with `npm run neon:migrate` (tracked in `_fonix_neon_migrations`).
- Self-test: `npm run neon:smoke`, or start the app with `FONIX_NEON_SELF_TEST=exit` (results also written to `%TEMP%\fonix-neon-self-test.json`).
- AI Gateway caveat: `/v1/models` works with the branch credential, but chat returns 403 until the organization has AI Gateway credits.

<a id="sachin-services-onboarding-answers-js"></a>
### `Fonix/services/onboarding-answers.js`
- Exports `cleanOnboardingAnswers`.
- Not required by any file here; the lead/save-lead flow is backend, which is out of scope.
- Likely unused until the lead report is wired.

<a id="sachin-services-platform-utils-js"></a>
### `Fonix/services/platform-utils.js`
- Used by awareness-manager, desktop-manager and macos-permissions.
- Rule in file: Windows behavior must never change.
- Complete.

<a id="sachin-services-push-to-talk-gesture-js"></a>
### `Fonix/services/push-to-talk-gesture.js`
- Exports `PttGesture`, `FIRST_REPEAT_MARGIN_MS`.
- Used by push-to-talk.js.
- Complete.

<a id="sachin-services-push-to-talk-keys-js"></a>
### `Fonix/services/push-to-talk-keys.js`
- Exports `validateShortcut`, `sameShortcut`, default and fallback shortcuts.
- Used by push-to-talk.js.
- Complete.

<a id="sachin-services-push-to-talk-js"></a>
### `Fonix/services/push-to-talk.js`
- IPC `ptt:get-state`, `ptt:set-prefs`, `ptt:recording`.
- Created in main.js; mic and voice logic live in the renderer.
- Uses push-to-talk-gesture.js and push-to-talk-keys.js.
- Windows only.

<a id="sachin-services-python-runtime-js"></a>
### `Fonix/services/python-runtime.js`
- Used by computer-manager, computer-overlay, computer-runtime and voice-beta-manager.
- Exports `venvLaunch`, `relocateVenv`, `pythonSpawnEnv`.
- Needs resources/python-runtime to exist (copied from V2).

<a id="sachin-services-remote-control-js"></a>
### `Fonix/services/remote-control.js`
- IPC `remote-control-start`, `remote-control-stop`, `remote-control-status`.
- Registered from main/ipc/index.js and main.js.
- Has a hardcoded Supabase project ref and publishable key (from V2); backend is out of scope so it may not work for V3.

<a id="sachin-services-server-clock-js"></a>
### `Fonix/services/server-clock.js`
- Exports clock-offset helpers.
- Fixes customers whose PC clock is hours off.
- No `require` found; unused until a login/access check uses it.

<a id="sachin-services-shell-runner-js"></a>
### `Fonix/services/shell-runner.js`
- Used by main/ipc/system-handlers.js (`system-exec-command`).
- Fixes old problem where exec used cmd.exe.
- Complete.

<a id="sachin-services-staged-updater-js"></a>
### `Fonix/services/staged-updater.js`
- IPC `install-update`, `check-for-updates`.
- Exports `setupStagedUpdater`, `recoverAfterBoot` and a `__test` object; used by main.js.
- Very large (~1900 lines); needs a feed URL / release bucket that V3 may not have yet.

<a id="sachin-services-static-server-js"></a>
### `Fonix/services/static-server.js`
- Exports `createStaticHandler`, `registerMediaScheme`, `registerMediaProtocol`.
- Used by main.js.
- A bug here means a blank window for everyone, so keep it tested.

<a id="sachin-services-telemetry-js"></a>
### `Fonix/services/telemetry.js`
- Used by main.js and voice-beta-manager.js.
- Needs a backend endpoint; backend is out of scope for now.
- Check privacy wording before enabling.

<a id="sachin-services-visual-page-capture-js"></a>
### `Fonix/services/visual-page-capture.js`
- IPC `visual-hub-capture-page` in system-handlers.js.
- Exports `captureVisualPage`, `freezeViewportUnits`.
- Complete.

<a id="sachin-services-voice-beta-manager-js"></a>
### `Fonix/services/voice-beta-manager.js`
- IPC via main/ipc/voice-beta-handlers.js: `voice-beta:get-config`, `status`, `save-config`, `start`, `hangup`, `web-search`, `work-*`, `visual-*`, `world-*`, `soul-*`.
- Sends events `voice-beta:state`, `visual`, `world`, `soul`, `work`.
- Uses python-runtime, voice-runtime, web-search, telemetry.
- Huge file (~2200 lines); Cloud path needs a backend that is out of scope.

<a id="sachin-services-voice-reminders-js"></a>
### `Fonix/services/voice-reminders.js`
- IPC `voice-beta:reminders`.
- Used by main/ipc/voice-beta-handlers.js.
- Only reads; creating or deleting is done by the voice brain.

<a id="sachin-services-voice-runtime-js"></a>
### `Fonix/services/voice-runtime.js`
- Used by main.js, computer-overlay, voice-beta-manager, wake-word.
- Depends on python-runtime.js.
- Needs the resources folder to exist.

<a id="sachin-services-wake-word-js"></a>
### `Fonix/services/wake-word.js`
- IPC `get-wake-word-enabled`, `set-wake-word-enabled`, `set-wake-word-name`.
- Created in main.js; uses voice-runtime.js.
- Needs the Python script and venv in resources.

<a id="sachin-services-weather-js"></a>
### `Fonix/services/weather.js`
- IPC `weather:get` via main/ipc/weather-handlers.js.
- Only sends about 36 small points to the UI.
- Shows "Weather: MET Norway" credit as required.
- Complete.

<a id="sachin-services-web-search-js"></a>
### `Fonix/services/web-search.js`
- Called by voice-beta-manager.js (`voice-beta:web-search`).
- Keys stay in the main process.
- Cloud route needs a backend; BYOK path works without it.

<a id="sachin-services-world-feed-js"></a>
### `Fonix/services/world-feed.js`
- IPC `world-feed:get` and `world-feed:open` via main/ipc/world-feed-handlers.js.
- Shows the required GDELT credit.
- Complete (~1000 lines).

<a id="sachin-services-memory-config-js"></a>
### `Fonix/services/memory/config.js`
- Central list of limits, scoring weights and time windows so tuning means editing one file.
- Used by search, context, digest, consolidate, jobs and service.
- No IPC and no UI of its own.
- Complete. Comments are written in Roman Urdu.

<a id="sachin-services-memory-consolidate-js"></a>
### `Fonix/services/memory/consolidate.js`
- Exports runMaintenance; only code rules, no LLM, so memory is never rewritten by a model.
- Called by MemoryService when the app is idle (set via memory:set-busy).
- Every step is non-destructive (marks expired, promotes confidence).
- Complete for this version; AI-based consolidation is intentionally left out.

<a id="sachin-services-memory-context-js"></a>
### `Fonix/services/memory/context.js`
- MemoryContext assembles ALWAYS KEEP IN MIND / ABOUT THEM / OPEN PROMISES / LAST TIME sections.
- Used by memory:context IPC and voice start-up so Gemini Live remembers across sessions.
- Reads from store.js and search results; exports sourceLabel and parseJson helpers.
- Complete.

<a id="sachin-services-memory-db-js"></a>
### `Fonix/services/memory/db.js`
- Database lives at userData/memory/<account>/memory.db with a backups/ folder.
- Exports openMemoryDb, closeMemoryDb, quickCheck, backupNow, mirrorBackup, pruneBackups, listBackups.
- Used by service.js; the memory:backup IPC reaches it.
- Loads the SQLite driver lazily; if the driver is missing the service goes to ready:false instead of crashing.

<a id="sachin-services-memory-digest-js"></a>
### `Fonix/services/memory/digest.js`
- Has the model SYSTEM_PROMPT and a MemoryDigest class with strict validation gates.
- Model only suggests; code decides what is stored (writes go through store.js).
- Calls the model through llm-relay.js; jobs come from jobs.js.
- Complete; quality depends on the renderer LLM being ready.

<a id="sachin-services-memory-jobs-js"></a>
### `Fonix/services/memory/jobs.js`
- JobQueue class on the same SQLite database.
- Used mainly to schedule digest runs after a session ends.
- Avoids duplicate jobs and lost work from crashes or power loss.
- Complete.

<a id="sachin-services-memory-lexicon-js"></a>
### `Fonix/services/memory/lexicon.js`
- Exports synonymsOf and GROUP_COUNT.
- Used by search.js to widen queries.
- Fixed hand-written list, so coverage is limited to the groups written.
- Complete but small; it can grow over time.

<a id="sachin-services-memory-llm-relay-js"></a>
### `Fonix/services/memory/llm-relay.js`
- LlmRelay class; the reason is that login tokens and API keys live in the renderer.
- IPC channels: memory:llm-ready and memory:llm-reply.
- Connects digest.js to the UI-side brain (comments mention src/lib/awareness/brain.ts).
- If no renderer is ready the call cannot run, so digest waits.

<a id="sachin-services-memory-normalize-js"></a>
### `Fonix/services/memory/normalize.js`
- Used on both stored text and search queries (fold and skel forms).
- Handles spellings like acha/achha/accha and nahi/nahin/nhi.
- No Electron or database code, so it is easy to test.
- Complete; large file (about 670 lines) of language rules.

<a id="sachin-services-memory-recall-agent-js"></a>
### `Fonix/services/memory/recall-agent.js`
- Needed because word search missed meaning (for example Japanese client vs Tanaka).
- IPC channels: memory:recall-pack, memory:recall-finish, memory:recall-usage.
- Exports RecallAgent, parseReply, INSTRUCTIONS.
- Complete; counts usage so cost can be tracked.

<a id="sachin-services-memory-schema-js"></a>
### `Fonix/services/memory/schema.js`
- Exports MIGRATIONS, SCHEMA_VERSION and migrate().
- Run by db.js/service.js when a memory database opens.
- Rule: old migration entries are never edited, so years of memory stay safe.
- Complete.

<a id="sachin-services-memory-search-js"></a>
### `Fonix/services/memory/search.js`
- MemorySearch class and stemOf helper.
- Used by memory:recall and by the voice/Awareness recall tool.
- Uses normalize.js and lexicon.js.
- Complete; comments say the golden-set score was only about 55-65 out of 100, which is why recall-agent.js exists.

<a id="sachin-services-memory-secrets-js"></a>
### `Fonix/services/memory/secrets.js`
- Exports redactSecrets, hasSecret, KINDS.
- Called by store.js on every write.
- Rule is "when in doubt, keep", to avoid deleting valid memories.
- Complete; big file (about 850 lines). Pattern checks can still miss new secret formats.

<a id="sachin-services-memory-service-js"></a>
### `Fonix/services/memory/service.js`
- Methods: appendTurns, sessionEnded, remember, forgetByQuery, followUp, recall, contextBlock, dueIntentions, list/update/pin/forget memories, intentions, sessions, setPaused, setDigestEnabled, characterEvent.
- IPC is in main/ipc/memory-handlers.js (memory:status, append-turns, remember, recall, context, list, pin, forget, backup, export and more).
- Emits changed events so the UI can refresh.
- Complete. A failed driver only disables memory; the app keeps running.

<a id="sachin-services-memory-store-js"></a>
### `Fonix/services/memory/store.js`
- MemoryStore class plus sessionKey, scopesFor, parseJson, wordOverlap.
- Used by search, digest, service and consolidate.
- Keeps an audit table (memory_events) of who changed what and why.
- Complete; large file.

<a id="sachin-services-memory-timefmt-js"></a>
### `Fonix/services/memory/timefmt.js`
- Exports relativeTime, absoluteDate, whenText, parseWhen, dueText, clockText and more.
- Used by context.js and recall-agent.js.
- English output only.
- Complete.

<a id="sachin-services-file-memory-migrate-js"></a>
### `Fonix/services/file-memory/migrate.js`
- Reads old memory.db, Hermes MEMORY.md/USER.md, Documents\Stonic Data\MEMORY.md and memories.json.
- Called by FileMemoryService._migrate.
- Exports runMigration, planMigration, readLegacyDb, parseEntries and others.
- Complete; backups go to a hidden .old-memory-backup folder.

<a id="sachin-services-file-memory-official-js"></a>
### `Fonix/services/file-memory/official.js`
- Text is kept word for word; nothing invented.
- Used by rules.js and store.js.
- Will go out of date if the bundled Claude CLI is upgraded.
- Complete for the pinned version.

<a id="sachin-services-file-memory-rules-js"></a>
### `Fonix/services/file-memory/rules.js`
- Exports buildAgentRules, buildClassicCard, buildIndexOnly.
- Used by FileMemoryService.card/agentSetup, which voice engines call.
- Small file (about 50 lines).
- Complete.

<a id="sachin-services-file-memory-service-js"></a>
### `Fonix/services/file-memory/service.js`
- IPC in main/ipc/file-memory-handlers.js: status, card, agent, tool, grep, list, read, save, delete, open-folder.
- Folder is outside the install folder, so updates do not erase it; a comment warns that setting deleteAppDataOnUninstall to true would wipe it.
- Watches the folder for changes and runs the migrate step first.
- Complete; main.js creates it and gives it to the voice manager.

<a id="sachin-services-file-memory-store-js"></a>
### `Fonix/services/file-memory/store.js`
- Works with MEMORY.md index and notes with name/description/metadata.type.
- Backs the memory tool commands that AI engines use.
- Used by service.js and visual-memory photos.js.
- Complete; large file (about 900 lines).

<a id="sachin-services-visual-memory-faces-js"></a>
### `Fonix/services/visual-memory/faces.js`
- Files go to AppData\Fonix AI\Faces\, outside the AI-readable memory folder; files are plain, not encrypted (comment: owner's decision).
- IPC: visual-memory:face-status, face-identify, face-photo, face-enroll, face-rename, face-forget.
- The AI only gets a line like "camera shows Usman", never the data.
- Complete. The face math itself runs in the UI, not here.

<a id="sachin-services-visual-memory-photo-codec-js"></a>
### `Fonix/services/visual-memory/photo-codec.js`
- Photos are capped at 1600 px, JPEG 85; thumbnails are returned as data URLs.
- Used by photos.js and visual-memory/service.js.
- Needed because nativeImage ignores the EXIF orientation.
- Complete; has no tests in this folder.

<a id="sachin-services-visual-memory-photos-js"></a>
### `Fonix/services/visual-memory/photos.js`
- Note format is the same as ordinary memories, so the AI sees only the index line.
- Only the app writes images; AI tools cannot touch them.
- Used by VisualMemoryService.
- Complete.

<a id="sachin-services-visual-memory-service-js"></a>
### `Fonix/services/visual-memory/service.js`
- IPC in main/ipc/visual-memory-handlers.js: status, photos, thumb, open, save, update, forget, and the face channels.
- Uses photo-codec.js, photos.js, faces.js and file-memory.
- Exports VisualMemoryService and bytesFrom.
- Complete.

<a id="sachin-services-skills-library-js"></a>
### `Fonix/services/skills/library.js`
- IPC in main/ipc/skills-handlers.js: skills-get-all, skills-load-content, skills-save, skills-delete, skills-toggle, skills-open-folder.
- forEngine and ensurePlugin expose skills to Claude Agent SDK and the voice engines.
- Migrates loose or legacy skill files into folders.
- Complete.

<a id="resources-stonic-voice-server-py"></a>
### `resources/stonic-voice/server.py`
- Front door for both voice modes: New voice (WebRTC) and Classic voice (Gemini Live sends `agent_task` to /work/*).
- Used by the voice screens in the UI (Beta/New voice, Visual Hub, Your world, awareness soul).
- Started and stopped by `voice-beta-manager.js`; needs `STONIC_VOICE_TOKEN` env var.
- Looks complete (about 630 lines). Comments are Roman Urdu. Needs the `voice-runtime/venv` to exist.

<a id="resources-stonic-voice-stonic-voice---init---py"></a>
### `resources/stonic-voice/stonic_voice/__init__.py`
- Tiny package marker.
- No UI. Imported by everything in this package.
- Complete.

<a id="resources-stonic-voice-stonic-voice-agent-py"></a>
### `resources/stonic-voice/stonic_voice/agent.py`
- The 'brain': a Claude Agent SDK loop that thinks, runs tools (PowerShell, files, screen) and speaks results.
- Used by: Core brain for both New and Classic voice. Biggest file (about 2100 lines).
- Connects to: Uses `claude-agent-sdk` with its bundled Claude Code CLI; uses safety.py, screen.py, schedules.py, bridge.py.
- Status: Looks complete; very large, so hard to maintain. Not changed for Fonix; copied from Stonic V2 (comments in Roman Urdu).

<a id="resources-stonic-voice-stonic-voice-agent-service-py"></a>
### `resources/stonic-voice/stonic_voice/agent_service.py`
- Plugs the agent brain into the Pipecat voice pipeline in place of a normal LLM.
- Used by: Used by New voice (pipeline.py).
- Connects to: Feeds finished user sentences to AgentBrain and streams its words to speech and captions.
- Status: Looks complete. Not changed for Fonix; copied from Stonic V2 (comments in Roman Urdu).

<a id="resources-stonic-voice-stonic-voice-aim-py"></a>
### `resources/stonic-voice/stonic_voice/aim.py`
- Asks the UI-TARS model 'where on screen is this thing?' and returns pixel coordinates.
- Used by: Used by screen tools when aim mode is `uitars`.
- Connects to: Calls OpenRouter `/chat/completions` with the user's own key.
- Status: Looks complete; optional feature. Not changed for Fonix; copied from Stonic V2 (comments in Roman Urdu).

<a id="resources-stonic-voice-stonic-voice-bridge-py"></a>
### `resources/stonic-voice/stonic_voice/bridge.py`
- Bridge between engine and app: engine asks the app to run its tools and waits for the answer.
- Used by: Used for memory, web search, screenshot tools that live in the app.
- Connects to: Sends `stonic-tool-call` over the WebRTC data channel; app replies via POST /beta/tool-result.
- Status: Small and complete. Needs the matching app-side handler in Sachin main process. Not changed for Fonix; copied from Stonic V2 (comments in Roman Urdu).

<a id="resources-stonic-voice-stonic-voice-clip-ears-py"></a>
### `resources/stonic-voice/stonic_voice/clip_ears.py`
- Push-to-talk 'ears': records the whole clip while the key is held and transcribes it once.
- Used by: Used by Push-to-talk (key hold) in New voice.
- Connects to: Records Opus audio, then sends one transcription request; driven by `/beta/turn`.
- Status: Looks complete. Not changed for Fonix; copied from Stonic V2 (comments in Roman Urdu).

<a id="resources-stonic-voice-stonic-voice-cloud-py"></a>
### `resources/stonic-voice/stonic_voice/cloud.py`
- Routes listening, thinking and speaking through the Fonix Cloud gateway using the user's plan token.
- Used by: Used when voice mode is `cloud` in Settings.
- Connects to: Talks to gateway endpoints `/v1/voice-beta/listen`, `/v1/chat/completions`, `/v1/voice-beta/speech`.
- Status: Looks complete, but the gateway/backend is out of scope for Fonix for now, so cloud mode may not work yet. Not changed for Fonix; copied from Stonic V2 (comments in Roman Urdu).

<a id="resources-stonic-voice-stonic-voice-config-py"></a>
### `resources/stonic-voice/stonic_voice/config.py`
- Holds engine settings: reads settings.toml and the config the app posts at runtime.
- Used by: Used by every module; settings from Settings screen arrive via POST /beta/config.
- Connects to: Keys stay in memory only, never written to disk.
- Status: Looks complete (about 1400 lines). Not changed for Fonix; copied from Stonic V2 (comments in Roman Urdu).

<a id="resources-stonic-voice-stonic-voice-ears-py"></a>
### `resources/stonic-voice/stonic_voice/ears.py`
- Speech-to-text 'ears' that stay connected past Google's 10-minute Live limit by swapping connections.
- Used by: Used by New voice conversation mode.
- Connects to: Wraps Pipecat's Gemini STT and reconnects quietly.
- Status: Looks complete; written to fix real long-call drop-outs. Not changed for Fonix; copied from Stonic V2 (comments in Roman Urdu).

<a id="resources-stonic-voice-stonic-voice-errors-py"></a>
### `resources/stonic-voice/stonic_voice/errors.py`
- Turns pipeline errors into short codes (e.g. `gemini_key_invalid`) the app can show in plain words.
- Used by: Error messages in the voice UI.
- Connects to: Maps Pipecat error categories plus provider into a code.
- Status: Complete. Not changed for Fonix; copied from Stonic V2 (comments in Roman Urdu).

<a id="resources-stonic-voice-stonic-voice-floor-py"></a>
### `resources/stonic-voice/stonic_voice/floor.py`
- Decides 'is this person talking to me?' so the assistant ignores side conversations.
- Used by: Used by New voice when the mic is always open.
- Connects to: Adds a short moment line per heard sentence; the brain decides to reply or stay quiet.
- Status: Looks complete. Not changed for Fonix; copied from Stonic V2 (comments in Roman Urdu).

<a id="resources-stonic-voice-stonic-voice-gemini-relay-py"></a>
### `resources/stonic-voice/stonic_voice/gemini_relay.py`
- Translator so the Claude Code harness can run on free Gemini keys (Anthropic format in, Gemini REST out).
- Used by: Used when the user picks the free Gemini key brain.
- Connects to: Local bridge inside the engine; keeps the Gemini key out of the CLI's environment.
- Status: Looks complete; complex (about 1100 lines). Not changed for Fonix; copied from Stonic V2 (comments in Roman Urdu).

<a id="resources-stonic-voice-stonic-voice-hands-py"></a>
### `resources/stonic-voice/stonic_voice/hands.py`
- Low-level screen hands: take screenshot, move/click mouse, type keys (Windows).
- Used by: Used by screen.py tools.
- Connects to: Uses ctypes and absolute mouse coordinates that survive display scaling.
- Status: Looks complete; Windows only. Not changed for Fonix; copied from Stonic V2 (comments in Roman Urdu).

<a id="resources-stonic-voice-stonic-voice-host-py"></a>
### `resources/stonic-voice/stonic_voice/host.py`
- Tells the app things by printing one JSON line on stdout (e.g. `ready` and port).
- Used by: `voice-beta-manager.js` reads these lines.
- Connects to: Prints `{"event": ...}` and flushes.
- Status: Tiny and complete. Not changed for Fonix; copied from Stonic V2 (comments in Roman Urdu).

<a id="resources-stonic-voice-stonic-voice-life-py"></a>
### `resources/stonic-voice/stonic_voice/life.py`
- Shared sense of time for characters (first talk, last talk) written by code, not AI.
- Used by: Used when building the character prompt.
- Connects to: Reads/writes `.talks.json` in the memory folder.
- Status: Looks complete. Real memory is Claude's own auto memory, not this file. Not changed for Fonix; copied from Stonic V2 (comments in Roman Urdu).

<a id="resources-stonic-voice-stonic-voice-loudness-guard-py"></a>
### `resources/stonic-voice/stonic_voice/loudness_guard.py`
- Stops the engine crashing if Windows Smart App Control blocks Pipecat's `loudness` DLL.
- Used by: Automatic safety net at startup.
- Connects to: Replaces the blocked module with a Python fallback for volume measuring.
- Status: Looks complete; a workaround for a real Windows 11 problem. Not changed for Fonix; copied from Stonic V2 (comments in Roman Urdu).

<a id="resources-stonic-voice-stonic-voice-pipeline-py"></a>
### `resources/stonic-voice/stonic_voice/pipeline.py`
- Builds one whole voice session: mic -> speech-to-text -> turn detection -> brain -> text-to-speech -> speaker.
- Used by: Core of the New voice screen.
- Connects to: Pipecat pipeline over WebRTC; uses ears.py, turns.py, agent_service.py, tts_gemini.py.
- Status: Looks complete (about 900 lines). Not changed for Fonix; copied from Stonic V2 (comments in Roman Urdu).

<a id="resources-stonic-voice-stonic-voice-providers-py"></a>
### `resources/stonic-voice/stonic_voice/providers.py`
- Checks if an API key works and lists models for a provider.
- Used by: Settings 'Check' button and model list.
- Connects to: Uses the official anthropic, google-genai and openai libraries, imported lazily. NVIDIA uses the OpenAI client with `https://integrate.api.nvidia.com/v1`.
- Status: Looks complete. Copied from Stonic V2 (comments in Roman Urdu); NVIDIA provider added in Fonix.

<a id="resources-stonic-voice-stonic-voice-safety-py"></a>
### `resources/stonic-voice/stonic_voice/safety.py`
- Guard that looks at every PC action (PowerShell, file writes) before it runs: allow, redo or refuse.
- Used by: Runs automatically before each tool call.
- Connects to: Pattern checks on tool calls; mostly allows clear commands, blocks harmful ones such as wiping memory notes.
- Status: Looks complete. Not changed for Fonix; copied from Stonic V2 (comments in Roman Urdu).

<a id="resources-stonic-voice-stonic-voice-schedules-py"></a>
### `resources/stonic-voice/stonic_voice/schedules.py`
- Reminders and timed tasks using Claude Code's own CronCreate/CronList/CronDelete tools.
- Used by: Used by 'remind me at...' requests; app side `voice-reminders.js` relates.
- Connects to: Only wires the harness tools in; the harness clock injects the prompt at the time.
- Status: Small and complete. Not changed for Fonix; copied from Stonic V2 (comments in Roman Urdu).

<a id="resources-stonic-voice-stonic-voice-screen-py"></a>
### `resources/stonic-voice/stonic_voice/screen.py`
- Turns the screen hands into tools the brain can call (screenshot, click, type, scroll) with three aiming modes.
- Used by: Used when the assistant controls the screen by voice.
- Connects to: Aim modes: claude pixels, grid 0-1000 (Gemini), uitars (aim.py). Uses hands.py.
- Status: Looks complete. Not changed for Fonix; copied from Stonic V2 (comments in Roman Urdu).

<a id="resources-stonic-voice-stonic-voice-desktop-py"></a>
### `resources/stonic-voice/stonic_voice/desktop.py`
- Five tools on a new `desktop` MCP server: `window_control` (list, focus, minimize, maximize, restore, snap_left, snap_right, move_to_monitor), `open_app`, `close_app`, `list_apps`, `clipboard` (get/set).
- Used by: New voice and Classic voice (AgentBrain), through `build_desktop()` in pipeline.py; Windows only (other systems get a clear sentence back).
- Connects to: ctypes + user32/dwmapi/kernel32, pywin32 (clipboard, shortcut target), Windows Start Menu (`Get-StartApps` + .lnk). No new package.
- Behaves like Mark-LVIII's window_control / open_app / close_app: an app is found by the name the user said (process name, window title, or installed name in any language), the assistant's own process tree is never a target, and every change is read back from the system before it is reported as done.
- Status: Working live on Windows: minimize / restore / snap / maximize / focus / close were exercised on a Notepad window, and open + close on Calculator. Unit tests in tests/test_desktop.py pass. Written fresh for Fonix (Mark-LVIII is CC BY-NC; no code copied).

<a id="resources-stonic-voice-stonic-voice-soul-py"></a>
### `resources/stonic-voice/stonic_voice/soul.py`
- Awareness 'soul': a background Claude run that reads, writes and tidies the user's memory notes.
- Used by: Awareness feature (Sachin `awareness-manager.js` talks to it).
- Connects to: App calls POST /soul/think; steps and result come back as stdout JSON events.
- Status: Looks complete; only runs while the app is open. Not changed for Fonix; copied from Stonic V2 (comments in Roman Urdu).

<a id="resources-stonic-voice-stonic-voice-tts-gemini-py"></a>
### `resources/stonic-voice/stonic_voice/tts_gemini.py`
- Text-to-speech with acting directions, using Gemini TTS (own key, or cloud).
- Used by: Voice output in New voice.
- Connects to: Splits '[soft] text' into style + words; has key and cloud speakers.
- Status: Looks complete; Gemini key rate limits noted in comments. Not changed for Fonix; copied from Stonic V2 (comments in Roman Urdu).

<a id="resources-stonic-voice-stonic-voice-turns-py"></a>
### `resources/stonic-voice/stonic_voice/turns.py`
- Decides when the user's turn is finished: Smart Turn plus Google's full sentence.
- Used by: Makes replies faster for short Urdu/Hindi phrases.
- Connects to: Extends Pipecat turn logic.
- Status: Looks complete. Not changed for Fonix; copied from Stonic V2 (comments in Roman Urdu).

<a id="resources-stonic-voice-stonic-voice-visual-py"></a>
### `resources/stonic-voice/stonic_voice/visual.py`
- Visual Hub 'drawer': the same brain with no tools, only writes HTML for the Visual Hub page.
- Used by: Visual Hub screen.
- Connects to: App calls POST /visual/run; text streams back as stdout events.
- Status: Looks complete. Not changed for Fonix; copied from Stonic V2 (comments in Roman Urdu).

<a id="resources-stonic-voice-stonic-voice-work-py"></a>
### `resources/stonic-voice/stonic_voice/work.py`
- Classic voice worker: a 'desk' that does PC tasks sent by Gemini Live and returns a short report.
- Used by: Classic voice screen.
- Connects to: POST /work/task -> AgentBrain (voice=False) -> report to Gemini Live via app.
- Status: Looks complete. Not changed for Fonix; copied from Stonic V2 (comments in Roman Urdu).

<a id="resources-stonic-voice-stonic-voice-world-py"></a>
### `resources/stonic-voice/stonic_voice/world.py`
- Daily 'Your world' brief: reads memories, searches the web, writes a JSON brief.
- Used by: Left panel 'Your world'.
- Connects to: App calls POST /world/run; limited number of searches.
- Status: Looks complete. Not changed for Fonix; copied from Stonic V2 (comments in Roman Urdu).

<a id="resources-stonic-voice-tests-selftest-py"></a>
### `resources/stonic-voice/tests/selftest.py`
- Install self-test, not part of the running app.
- Run by the voice-runtime setup script against `voice-runtime/venv`.
- Checks 10 modules and reports all failures, not just the first.
- Complete and tiny.

<a id="resources-stonic-voice-tests-test-desktop-py"></a>
### `resources/stonic-voice/tests/test_desktop.py`
- Unit tests for desktop.py (unittest; pytest is not in the voice venv).
- Covers: fold/words, matching scores, short-name exactness, `_best_match`, own-process protection, window listing, Start Menu list, shortcut target, clipboard round-trip (original content restored), tool specs and SDK tool construction.
- Run: `resources/voice-runtime/venv/Scripts/python.exe -m unittest discover -s tests -p "test_desktop.py"` from `resources/stonic-voice`. 15 tests, all pass.
- Live app launching/closing is not in the tests (it would touch the user's desktop); it was checked by hand once.

<a id="resources-stonic-voice-requirements-txt"></a>
### `resources/stonic-voice/requirements.txt`
- Versions are pinned to what Voice Lab tested (Oct 2026, pipecat 1.12.0).
- Used by `scripts/setup-voice-runtime.js` (if present in Fonix scripts).
- Complete; update only after testing.

<a id="resources-stonic-voice-settings-toml"></a>
### `resources/stonic-voice/settings.toml`
- Sections like [ears] with model `gemini-3.5-transcribe-live`.
- No UI; user-facing choices come from the app via /beta/config.
- Complete.

<a id="resources-stonic-voice-prompt-md"></a>
### `resources/stonic-voice/prompt.md`
- Tells the model who it is and how to talk in live voice.
- Character text comes from the app (Characters screen).
- Complete; it is content, so edit with care.

<a id="resources-stonic-voice-agent-prompt-md"></a>
### `resources/stonic-voice/agent_prompt.md`
- Explains tools to the brain.
- Used by the New voice brain.
- Complete.

<a id="resources-stonic-voice-work-prompt-md"></a>
### `resources/stonic-voice/work_prompt.md`
- Says the worker is the hands, and Gemini voice tells the user.
- Used by the Classic voice flow.
- Complete.

<a id="resources-stonic-voice-characters-female-soulmate-toml"></a>
### `resources/stonic-voice/characters/female_soulmate.toml`
- Original character, voice-style instructions only; real prompt comes from the app.
- Marked dev only in its comments.
- Complete as a config; the character may not be visible in release UI.

<a id="resources-stonic-voice-characters-male-jarvis-toml"></a>
### `resources/stonic-voice/characters/male_jarvis.toml`
- Holds the performance style parts that go into prompt.md.
- Prompt itself comes from the app.
- Complete.

<a id="resources-stonic-computer-runner-py"></a>
### `resources/stonic-computer/runner.py`
- Long-lived process; loads the agent brain at start and says `ready` when loaded.
- Used by the Computer-use feature (agent controls the PC).
- Launched by computer-manager.js using `computer-runtime/venv`.
- Looks complete (about 1100 lines).

<a id="resources-stonic-computer-overlay-hud-py"></a>
### `resources/stonic-computer/overlay_hud.py`
- The visible 'Fonix is in control' effect.
- Separate process from the runner.
- Looks complete (about 1400 lines); Windows only.

<a id="resources-stonic-computer-stonic-overlay-py"></a>
### `resources/stonic-computer/stonic_overlay.py`
- Only job: change system cursors, which Electron cannot do.
- Used by computer-overlay/runner flow.
- Looks complete.

<a id="resources-stonic-computer-esc-guard-py"></a>
### `resources/stonic-computer/esc_guard.py`
- Lets the user stop the agent safely.
- Runs while the agent controls the PC.
- Looks complete.

<a id="resources-stonic-computer-requirements-txt"></a>
### `resources/stonic-computer/requirements.txt`
- Dependencies written by hand to avoid about 700 MB of unused packages.
- Used by `scripts/setup-computer-runtime.js` (check it exists in Fonix).
- Complete.

<a id="resources-stonic-computer-cursors"></a>
### `resources/stonic-computer/cursors/`
- 4 files: Bibata-Modern-Classic-Pointer.cur, -Text.cur, Pointer.png, Text.png.
- Used only by the cursor takeover.
- Complete.

<a id="resources-wake-word-bg-py"></a>
### `resources/wake_word_bg.py`
- Used by the wake word toggle and the character name step.
- Restarted when the name changes.
- Looks complete (about 170 lines).

<a id="resources-app-update-yml"></a>
### `resources/app-update.yml`
- Provider generic; URL is `https://updates.invalid`, a placeholder.
- So auto-update cannot work until a real URL is set.
- Incomplete on purpose for now.

<a id="resources-stonic-gen3-marker"></a>
### `resources/stonic-gen3.marker`
- Text explains why: both generations share the same name.
- Protects old customers' installs from being overwritten.
- Complete.

<a id="resources-computer-runtime-runtime-json"></a>
### `resources/computer-runtime/runtime.json`
- Has pythonVersion 3.11 and tesseract true.
- basePythonHome still points to `Stonic V2` folder on this PC, which is wrong for Stonic.
- May need to be rebuilt.

<a id="resources-voice-runtime-runtime-json"></a>
### `resources/voice-runtime/runtime.json`
- Has requirements hash and pythonVersion 3.11.
- basePythonHome points to the `Stonic V2` folder; same problem as computer one.
- May need rebuild.

<a id="resources-voice-runtime-bytecode-json"></a>
### `resources/voice-runtime/bytecode.json`
- Lists roots compiled: 10401 files, 0 failed (built 2026-12-04).
- Speeds up engine startup.
- Generated file, do not edit.

<a id="resources-computer-runtime"></a>
### `resources/computer-runtime/`
- One row for the whole folder.
- Contains tesseract.exe, about 50 DLLs, tessdata (eng, osd), and venv.
- Generated by the setup script; large.

<a id="resources-voice-runtime-venv"></a>
### `resources/voice-runtime/venv/`
- Generated by setup; not source.
- Holds pipecat, claude-agent-sdk, etc.
- Large.

<a id="resources-python-embedded"></a>
### `resources/python-embedded/`
- Bulk binaries, one row.
- Not inspected file by file.
- Copied from Stonic V2.

<a id="resources-python-runtime"></a>
### `resources/python-runtime/`
- Bulk binaries, one row.
- Copied from Stonic V2.
- Large.

<a id="resources-videos-readme-md"></a>
### `resources/videos/README.md`
- Written in Roman Urdu.
- Mentions old Fonix paths such as `src/components/...` and `Fonix/main/...`; Fonix paths differ.
- Not code.

<a id="resources-videos-light-female-1-mp4"></a>
### `resources/videos/light-female-1.mp4`
- Living video of the light female character (Classic voice card).
- About 1.4 MB, 720p, 24fps, no sound; the avatar picks clips at random.
- Served by `Fonix/services/static-server.js`.
- Complete.

<a id="resources-videos-light-female-1r-mp4"></a>
### `resources/videos/light-female-1r.mp4`
- Same clip played backwards for a loop.
- About 1.4 MB, 720p, 24fps, no sound; the avatar picks clips at random.
- Served by `Fonix/services/static-server.js`.
- Complete.

<a id="resources-videos-light-female-bob-1-mp4"></a>
### `resources/videos/light-female-bob-1.mp4`
- Bob hairstyle version of the character video.
- About 1.4 MB, 720p, 24fps, no sound; the avatar picks clips at random.
- Served by `Fonix/services/static-server.js`.
- Complete.

<a id="resources-videos-light-female-bob-1r-mp4"></a>
### `resources/videos/light-female-bob-1r.mp4`
- Reversed bob hairstyle video.
- About 1.4 MB, 720p, 24fps, no sound; the avatar picks clips at random.
- Served by `Fonix/services/static-server.js`.
- Complete.

<a id="resources-videos-light-female-silk-1-mp4"></a>
### `resources/videos/light-female-silk-1.mp4`
- Silk hairstyle version of the character video.
- About 1.4 MB, 720p, 24fps, no sound; the avatar picks clips at random.
- Served by `Fonix/services/static-server.js`.
- Complete.

<a id="resources-videos-light-female-silk-1r-mp4"></a>
### `resources/videos/light-female-silk-1r.mp4`
- Reversed silk hairstyle video.
- About 1.4 MB, 720p, 24fps, no sound; the avatar picks clips at random.
- Served by `Fonix/services/static-server.js`.
- Complete.

<a id="resources-videos-stonic-ai-engine-guide-mp4"></a>
### `resources/videos/stonic-ai-engine-guide.mp4`
- About 9.6 MB, shown only to lifetime users in Stonic.
- Check that Fonix has the Tutorials card; the handler may not be copied.
- The file itself is complete.

<a id="resources-public-logo-png"></a>
### `resources/public/logo.png`
- 48 KB PNG.
- Served with public assets.
- Complete.

<a id="resources-elevate-exe"></a>
### `resources/elevate.exe`
- Binary, not read; role judged from its name and Stonic V2 use.
- Not referenced in Sachin code I searched, so may be unused.
- Source not in repo.

<a id="resources-swap-helper-exe"></a>
### `resources/swap-helper.exe`
- Windows-subsystem exe built from swap-helper.cs.
- Staged-updater expects it in `swap-helper-dist/` or resources.
- Updates cannot run end to end while app-update.yml has a placeholder URL.

<a id="sachin-desktop-ui-src-main-jsx"></a>
### Fonix/Desktop UI/src/main.jsx
- Two import lines only.
- Runs first when the window loads.
- No backend.
- Complete.

<a id="sachin-desktop-ui-src-jsx-runtime-shim-js"></a>
### Fonix/Desktop UI/src/jsx-runtime-shim.js
- Exports Fragment, jsx, jsxs, jsxDEV.
- Needed because there is no `react` npm package.
- No backend.
- Complete.

<a id="sachin-desktop-ui-src-bundle-index-css"></a>
### Fonix/Desktop UI/src/bundle/index.css
- Styles every screen in the bundle.
- Not hand-written: it comes from the old Fonix build.
- No backend.
- Complete.

<a id="sachin-desktop-ui-src-bundle-markdown-be2dnmuo-js"></a>
### Fonix/Desktop UI/src/bundle/markdown-BE2dNmuO.js
- Minified/prettified vendor code, do not edit by hand.
- Renders chat markdown in the UI.
- No backend.
- Complete.

<a id="sachin-desktop-ui-src-bundle-react-ipbg5svx-js"></a>
### Fonix/Desktop UI/src/bundle/react-iPBG5svX.js
- Small vendor file (6 KB).
- Do not edit by hand.
- No backend.
- Complete.

<a id="sachin-desktop-ui-src-bundle-icons-dbehck3h-js"></a>
### Fonix/Desktop UI/src/bundle/icons-DBEHCk3H.js
- Icon components for buttons and menus.
- Do not edit by hand.
- No backend.
- Complete.

<a id="sachin-desktop-ui-src-bundle-particles-worker-bus4w4gk-js"></a>
### Fonix/Desktop UI/src/bundle/particles.worker-BuS4w4Gk.js
- Keeps heavy particle maths off the main thread.
- Only visual.
- No backend.
- Complete.

<a id="sachin-desktop-ui-src-bundle-ticker-worker-cvyxeonm-js"></a>
### Fonix/Desktop UI/src/bundle/ticker.worker-CVyXeOnM.js
- 257 bytes.
- Used for timing, not shown on screen.
- No backend.
- Complete.

<a id="sachin-desktop-ui-index-html"></a>
### Fonix/Desktop UI/index.html
- Title is "Sachin Desktop".
- Fonts load from Google Fonts (needs internet, falls back offline).
- No backend.
- Complete.

<a id="sachin-desktop-ui-vite-config-js"></a>
### Fonix/Desktop UI/vite.config.js
- Run by `npm run build:ui` / `npm start`.
- Output in dist/ is what Electron loads.
- No backend.
- Complete.

<a id="sachin-desktop-ui-package-json"></a>
### Fonix/Desktop UI/package.json
- Version 1.0.3, type module.
- No runtime dependencies (React lives inside the bundle).
- No backend.
- Complete.

<a id="sachin-desktop-ui-public-facelock-"></a>
### Fonix/Desktop UI/public/facelock/
- Contains face_landmarker.task, sface.onnx, ort wasm + js, fonts.
- Used by the Face Lock screens in the bundle.
- Backend: facelock-handlers.js and services/facelock-*.js.
- Assets complete.

<a id="sachin-desktop-ui-public-mediapipe-"></a>
### Fonix/Desktop UI/public/mediapipe/
- Camera hand landmarks, pinch, click and drag.
- Backend: gesture:* channels (services/gesture-control.js, gesture-motor.js).
- Assets complete.
- Working in dev depends on camera access.

<a id="sachin-desktop-ui-public-onboarding-"></a>
### Fonix/Desktop UI/public/onboarding/
- Voice files named like female_assistant-ask.mp3.
- Plays during the onboarding story.
- Backend: onboarding-handlers.js, tutorial-handlers.js.
- Assets complete.

<a id="sachin-desktop-ui-public-audio-processor-worklet-js-audio-worklet"></a>
### Fonix/Desktop UI/public/audio-processor-worklet.js — audio worklet
- Feeds PCM audio to the voice session.
- Sound effects live in public/audio/.
- Backend: voice-beta-handlers.js / services/voice-*.
- Complete.

<a id="sachin-desktop-ui-public-audio--sound-effects"></a>
### Fonix/Desktop UI/public/audio/ — sound effects
- 17 wav files.
- Boot, hologram open, scan, access granted, errors.
- No backend.
- Complete.

<a id="sachin-desktop-ui-public-avatar--earth--tour--vendor--logo-files-other-public-assets"></a>
### Fonix/Desktop UI/public/avatar/ earth/ tour/ vendor/ logo files — other public assets
- avatar/*.jpg female looks; earth/ day and night maps.
- vendor/mermaid.min.js draws diagrams.
- remote-qr.png is a fixed image, not a live QR.
- Complete as assets.

<a id="sachin-desktop-ui-src-bundle-index-jsx-onboarding"></a>
### Fonix/Desktop UI/src/bundle/index.jsx — Onboarding
- Questions: name, age, profession, what to call the assistant, first contact.
- Shows memory pictures and score music.
- Backend: onboarding-handlers.js, services/onboarding-answers.js, found-us-answer.js.
- Working locally; some voice lines come from a script (gen-onboarding-voice.js) that is not in this repo.

<a id="sachin-desktop-ui-src-bundle-index-jsx-ai-engine-settings"></a>
### Fonix/Desktop UI/src/bundle/index.jsx — AI Engine settings
- Error messages across the bundle point here.
- PC tasks need Claude or Gemini keys.
- Backend: app-handlers.js has get/save token handlers (key-store.js).
- Works with own keys; Fonix Cloud path needs Supabase which is not built.

<a id="sachin-desktop-ui-src-bundle-index-jsx-chat-and-voice-assistant"></a>
### Fonix/Desktop UI/src/bundle/index.jsx — Chat and voice assistant
- Markdown replies, history, "Reading your memories" and "Searching the web" status cards.
- Backend: chat-store (load-chats/save-chats), voice-beta-handlers.js, web-search.js.
- Needs a user API key.
- Mostly complete; Python voice engine is copied under resources/.

<a id="sachin-desktop-ui-src-bundle-index-jsx-assistant-tools--agent-tools-"></a>
### Fonix/Desktop UI/src/bundle/index.jsx — Assistant tools (agent tools)
- Also query_user_profile, update_user_profile, query_recent_chat, load_skill, end_session, remember_photo/face.
- Backend: system, memory, skills, visual-memory, awareness handlers exist.
- Not tested end to end in this session.
- Partial: depends on keys and runtimes.

<a id="sachin-desktop-ui-src-bundle-index-jsx-computer-use--pc-tasks-"></a>
### Fonix/Desktop UI/src/bundle/index.jsx — Computer use (PC tasks)
- Needs Claude or Gemini key.
- Backend: computer-handlers.js, services/computer-manager.js, computer-runtime.js.
- Runs through resources/computer-use Python runtime.
- Partial: runtime must be installed.

<a id="sachin-desktop-ui-src-bundle-index-jsx-memory"></a>
### Fonix/Desktop UI/src/bundle/index.jsx — Memory
- Also file memory and visual memory (remember photo/face).
- Backend: memory-handlers.js, file-memory-handlers.js, visual-memory-handlers.js.
- Local sqlite based.
- Working locally; being worked on by another session.

<a id="sachin-desktop-ui-src-bundle-index-jsx-vault"></a>
### Fonix/Desktop UI/src/bundle/index.jsx — Vault
- Only a few references in the bundle.
- Backend: app-handlers.js has initialize-vault and folder handlers.
- Passcode/identity locks are separate features.
- Partial: thin UI.

<a id="sachin-desktop-ui-src-bundle-index-jsx-notes--tasks-and-dashboard"></a>
### Fonix/Desktop UI/src/bundle/index.jsx — Notes, Tasks and Dashboard
- Notes have an offline outbox.
- AI can edit them via manage_notes / manage_tasks.
- Backend: app-handlers.js handlers (local files).
- Cloud sync parts need Supabase (missing).

<a id="sachin-desktop-ui-src-bundle-index-jsx-face-lock"></a>
### Fonix/Desktop UI/src/bundle/index.jsx — Face Lock
- Steps: Face mesh, Face print, Liveness, Passcode fallback.
- Backend: facelock-handlers.js, services/facelock-core.js, facelock-manager.js.
- Works in the browser with models in public/facelock.
- Complete if camera allowed.

<a id="sachin-desktop-ui-src-bundle-index-jsx-gesture-control"></a>
### Fonix/Desktop UI/src/bundle/index.jsx — Gesture control
- Cards: Click & drag, Move, Pinching, Command wheel.
- Backend: gesture:* channels, services/gesture-control.js, gesture-motor.js.
- Needs camera.
- Complete in code; hardware dependent.

<a id="sachin-desktop-ui-src-bundle-index-jsx-awareness"></a>
### Fonix/Desktop UI/src/bundle/index.jsx — Awareness
- Timeline and focus watcher.
- Backend: awareness-handlers.js, services/awareness-*.js.
- Privacy sensitive: screenshots.
- Complete.

<a id="sachin-desktop-ui-src-bundle-index-jsx-push-to-talk-and-wake-word"></a>
### Fonix/Desktop UI/src/bundle/index.jsx — Push-to-talk and wake word
- Backend: system-handlers.js, services/push-to-talk*.js, wake-word.js.
- Also a gesture push-to-talk.
- Needs mic.
- Complete.

<a id="sachin-desktop-ui-src-bundle-index-jsx-start-with-windows-and-auto-update"></a>
### Fonix/Desktop UI/src/bundle/index.jsx — Start with Windows and auto-update
- Backend: services/launch-at-login.js, staged-updater.js, app-handlers.js.
- No update server is configured in this rebuild.
- Partial.
- Launch toggle should work.

<a id="sachin-desktop-ui-src-bundle-index-jsx-stonic-remote--phone-"></a>
### Fonix/Desktop UI/src/bundle/index.jsx — Fonix Remote (phone)
- Shows a static QR image (public/remote-qr.png).
- Backend: services/remote-control.js; phone side is Fonix/pwa.
- Relay uses Supabase Realtime, which is not built here.
- Partial.

<a id="sachin-desktop-ui-src-bundle-index-jsx-whatsapp"></a>
### Fonix/Desktop UI/src/bundle/index.jsx — WhatsApp
- Two handlers only.
- Contacts are saved locally.
- Backend: main/ipc/whatsapp-handlers.js.
- Partial depth; verify pairing flow.

<a id="sachin-desktop-ui-src-bundle-index-jsx-your-world--globe--weather--world-feed-"></a>
### Fonix/Desktop UI/src/bundle/index.jsx — Your world (globe, weather, world feed)
- Backend: weather-handlers.js, world-feed-handlers.js, services/weather.js, world-feed.js.
- Needs internet.
- Location label also exists.
- Complete.

<a id="sachin-desktop-ui-src-bundle-index-jsx-skills-and-mcp"></a>
### Fonix/Desktop UI/src/bundle/index.jsx — Skills and MCP
- Backend: skills-handlers.js and app-handlers.js.
- Skills live in services/skills.
- MCP handlers exist; depth not verified.
- Partial.

<a id="sachin-desktop-ui-src-bundle-index-jsx-visual-hub-and-diagrams"></a>
### Fonix/Desktop UI/src/bundle/index.jsx — Visual Hub and diagrams
- Mermaid from public/vendor.
- Photos via stonic-photo / page capture.
- Backend: services/visual-page-capture.js.
- Needs a key; "Fonix Cloud" mode needs Supabase.

<a id="sachin-desktop-ui-src-bundle-index-jsx-media--youtube-and-media-control-"></a>
### Fonix/Desktop UI/src/bundle/index.jsx — Media (YouTube and media control)
- Backend: services/media-browser.js, media-finder.js.
- Opens a browser window.
- Works locally.
- Complete.

<a id="sachin-desktop-ui-src-bundle-index-jsx-tutorials-and-tour"></a>
### Fonix/Desktop UI/src/bundle/index.jsx — Tutorials and tour
- Short interactive tutorials.
- Two handlers.
- Audio is bundled.
- Complete.

<a id="sachin-desktop-ui-src-bundle-index-jsx-sign-in--stonic-cloud--plans-and-payments"></a>
### Fonix/Desktop UI/src/bundle/index.jsx — Sign in, Fonix Cloud, plans and payments
- Handlers exist but cloud calls need Supabase, folder supabase/ does not exist yet.
- license-passed is true only when the Worker's `/api/me/entitlement` says approved; checkout and billing open the website.
- Errors like "Fonix Cloud could not verify your login" appear.
- Missing: backend out of scope for now.

<a id="sachin-pwa-index-html"></a>
### Fonix/pwa/index.html
- Title "Fonix Remote".
- Fields for token, model and message.
- Backend: relay via Supabase Realtime, not built here.
- Partial.

<a id="sachin-pwa-app-js"></a>
### Fonix/pwa/app.js
- Refreshes auth token and joins a channel.
- Pairs with services/remote-control.js on the PC.
- Needs Supabase project (missing).
- Partial.

<a id="sachin-pwa-style-css"></a>
### Fonix/pwa/style.css
- 686 lines.
- No backend.
- Complete.
- Matches app theme.

<a id="sachin-pwa-sw-js"></a>
### Fonix/pwa/sw.js
- Does not cache chats.
- No backend.
- Complete.
- Cache name still says stonic.

<a id="sachin-pwa-manifest-json"></a>
### Fonix/pwa/manifest.json
- Icons 192 and 512.
- No backend.
- Complete.
- Still uses Fonix branding.

<a id="sachin-pwa-icon-192-png---icon-512-png---logo-png---logo-backup-png-images"></a>
### Fonix/pwa/icon-192.png / icon-512.png / logo.png / logo_backup.png — images
- logo_backup.png is an unused spare.
- No backend.
- Complete.
- Static images.

<a id="package-json"></a>
### package.json
- Version 1.0.3, main is Fonix/main.js.
- Scripts call scripts/start.js and protect-js.js.
- Has NSIS Windows build config.
- Complete.

<a id="readme-md"></a>
### README.md
- Says npm install then npm start.
- Mentions the launcher .bat.
- Says "no build/exe needed" while npm start does build the UI.
- Short.

<a id="features-md"></a>
### FEATURES.md
- Currently 3 tiny lines.
- To be replaced by the merged file list.
- No backend.
- Needs update.

<a id="agents-md"></a>
### AGENTS.md
- Lists layout and rules.
- Currently modified (uncommitted).
- No backend.
- Complete.

<a id="claude-md"></a>
### CLAUDE.md
- 12 bytes.
- Docs only.
- No backend.
- Complete.

<a id="stonic-launcher-bat"></a>
### Fonix-Launcher.bat
- Checks Node.js first.
- Needs node_modules for Run.
- No backend.
- Complete; name is still Stonic.

<a id="-gitignore"></a>
### .gitignore
- Three lines.
- No backend.
- Complete.
- release/ output is not listed.

<a id="scripts-start-js"></a>
### scripts/start.js
- Commands: app, test, python-runtime, voice-runtime, computer-runtime, python-embed, prebuild.
- Needs uv and resources runtimes.
- Header mentions npm run start:node which does not exist.
- Mostly complete.

<a id="scripts-protect-js-js"></a>
### scripts/protect-js.js
- Copies Sachin to .stage, bytecode via bytenode.
- Comment says "Destop UI" (typo).
- CI check skips Desktop UI.
- Complete.

<a id="-github-workflows-build-windows-installer-yml"></a>
### .github/workflows/build-windows-installer.yml
- Job check: node --check on JS files.
- Job build: windows-latest, npm ci, build.
- Writes releases on tags.
- Complete.
