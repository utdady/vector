# Vector

A small native app for goals, tasks and daily effort. Rust + egui, local SQLite, no network unless you turn on update checks (off by default). Published downloads are Windows, Linux, and Android. The desktop app also builds on macOS; that download is not published yet. An iPhone, iPad and iPhone Duo app lives in [`apple/`](apple/README.md), and an Android app lives in [`android/`](android/README.md). Both use the same Rust core and keep their own local database. Local-first with idle CPU near zero on the Windows laptop and Ubuntu VM idle runs, and lower idle memory than the Electron and Store apps tested on one Windows machine — numbers in [BENCHMARKS.md](BENCHMARKS.md) (Windows laptop, a macOS virtual-machine run, and one Ubuntu Cloud VM; re-run `bench/` scripts, including `linux.py` and `macos.py`, to refresh). The Mac VM did not stay near-zero CPU while the window was focused and open. No memory growth in an 8-hour minimized idle soak (private memory flat, 0 MiB/h slope) on that Windows 11 laptop and on the Ubuntu VM — idle only, those machines only. The macOS virtual-machine soak stopped before 8 hours; see BENCHMARKS.md. Comfortably sized for roughly **≤10k open tasks** on a laptop; larger sets still idle fine but reload cost grows with the open set.

**Screens (1–6):** Dashboard (effort, habits, goals summary) · Inbox (triage + due today) · Today / My Day (tasks + upcoming) · Goals · Data (import/export, recurring) · Settings (Preferences, Help, About; `Ctrl+,` / `6`). Focus mode (`F`) is tasks-only on Today.

**Habits vs recurring tasks:** Habits are check-ins with weekly targets and streaks on the Dashboard. Recurring tasks are a separate series (Repeat in quick-add) that materializes dated task rows; editing an instance detaches it, and deleting one skips that date.

## Download

The product site is [vector.utdady.workers.dev](https://vector.utdady.workers.dev). Its source lives in [`site/`](site/README.md). Downloads below come from the [Releases](../../releases) page:

| Platform | File | Notes |
|---|---|---|
| Windows | `vector-windows-x86_64.exe` | Single file, no installer. |
| Linux | `vector-linux-x86_64.tar.gz` | Binary, `vector.desktop` and icon. Needs OpenGL, X11 or Wayland, `libxkbcommon-x11` (package `libxkbcommon-x11-0` on Debian/Ubuntu), plus `xdg-desktop-portal` for the import/export file dialogs. |
| Android | `vector-android.apk` | Signed APK on the latest GitHub release. Android 8 or later. Not on the Play Store; allow the install when the phone asks. |

Desktop and Android downloads come from the same GitHub release. CI still compiles on macOS; a macOS app zip is not published until that build has more real-machine testing. On macOS and Linux the window keeps its native frame, and the pin-to-background button is Windows-only. Each release also includes a `SHA256SUMS` file for checking a download.

## Run and test

```
cargo run          # debug build; keeps a console for panics on Windows
cargo test
cargo clippy --all-targets -- -D warnings
```

## Release build

```
cargo build --release
```

On Windows the result is a single file, `target\release\vector.exe` (no console window, icon embedded).

- Needs the stable Rust toolchain (1.92 or newer). On Windows: the MSVC target and Visual Studio Build Tools.
- On Linux, install `libxkbcommon-dev libxcb-render0-dev libxcb-shape0-dev libxcb-xfixes0-dev` first.
- The Windows SDK (`rc.exe`) embeds the icon in the exe. Without it the build still succeeds and prints a warning.
- Every push to `main` is checked on all three platforms by CI.
- Pushing a tag such as `v0.1.0` runs the Release workflow, which builds the Windows and Linux downloads and publishes a pre-release. "Run workflow" on the Actions page builds them without publishing.

## Licenses

Vector is licensed under the [MIT License](LICENSE). The UI embeds **Inter**, **Space Grotesk** and **JetBrains Mono** under the SIL Open Font License 1.1; see `assets/fonts/`. Optional update checks use **ureq** (MIT/Apache-2.0) with **rustls** / **webpki-roots** (CDLA-Permissive-2.0) for TLS.

## Data

Everything is stored in one SQLite file, `vector.db`:

| OS | Folder |
|---|---|
| Windows | `%APPDATA%\Vector` |
| macOS | `~/Library/Application Support/Vector` |
| Linux | `$XDG_DATA_HOME/vector` (usually `~/.local/share/vector`) |

Window size, position and the pin setting are saved by the app's UI framework in a `data/app.ron` file under the same folder. Only one copy of the app runs at a time; on Windows, starting a second one brings the first to the front.

### Environment variables

| Variable / flag | Purpose |
|---|---|
| `VECTOR_DATA_DIR` | Use this folder for `vector.db`, backups, `vector.events`, and window layout (`data/app.ron`) instead of the OS default. Bench scripts use a throwaway path so your real data is never touched. When set, Vector also skips HKCU `vector://` / AUMID registration and Task Scheduler wakes so sandbox runs cannot retarget the real install. On Linux/macOS the single-instance lock file lives here too; on Windows the session mutex name includes a hash of this folder, so a sandbox run can start next to a normal Vector (two runs with the same folder still block each other). |
| `VECTOR_AGENT` | Name used for a CLI or MCP write when `--as` is omitted. `--as` wins over this variable, and this variable wins over the MCP client name. GUI writes ignore it. |
| `VECTOR_SCREEN` | Start on a given screen: `dashboard` / `1`, `inbox` / `2`, `today` / `3` (default), `goals` / `4`, `data` / `5`, `settings` / `6`. |
| `vector --import <file.json>` | Headless import into the active data dir, then exit. Same merge rules as Data → Import. |
| `vector --import-todo <list.json>` | Same as Data → Import To Do list… (headless). |
| `vector --handoff` | Print the current plan handoff Markdown to stdout (saved dialog options). Read-only: fails if the DB is missing or needs a migrate (open the app once first). `--out path.md` / `-o` writes a file instead and **overwrites without prompting**. |
| `vector --version` / `-V` | Print `vector X.Y.Z` and exit (no GUI). |
| `vector --help` / `-h` | Print CLI usage and exit (no GUI). |
| `vector mcp [--read-only]` | MCP stdio server (newline-delimited JSON-RPC). Tools: `handoff`, `tasks_today`, `habits_week`, `task_done`, `tasks_done`, `task_add`, `inbox_add`, `habit_log`, `habits_log`, `reschedule_overdue`, `metric_log`, `daily_get`, `daily_set` — same handlers as the CLI / `--handoff`. Honors `VECTOR_DATA_DIR`. `--read-only` lists and allows only `handoff`, `tasks_today`, `habits_week`, and `daily_get`; tools carry MCP annotations (read-only / destructive) so clients can auto-approve reads and confirm writes. `reschedule_overdue` is marked destructive because it overwrites due dates. |
| `vector tasks today` | Compact Markdown of open overdue and due-today tasks, plus tasks done yesterday and any agent status note (read-only; same migrate guard as `--handoff`). |
| `vector habits week` | Compact Markdown of this week's habits on active goals, including yesterday's status note when present (read-only). |
| `vector task done <id>` | Complete an open task by id (`t:123` or `123`). Optional `[--note]` stores an agent status note (schema V16). Successful mutations snapshot to `backups/agent-*.db` (60s coalesce, keep 20) and append one NDJSON line to `vector.events`. CLI and MCP writes share a cap of 30 mutated rows per rolling 60 seconds. A batch charges one slot per completed task, logged habit, or rescheduled due date. |
| `vector tasks done <id>…` | Complete several open tasks in one write (`[--note]`, `[--json]`; max 30 ids). Validates every id first and applies the batch in one transaction (all or nothing). The same note is stored on every completed id. |
| `vector tasks reschedule-overdue --to YYYY-MM-DD` | Move overdue one-off / detached tasks to that date (today or later), oldest first, at most 100 per call (`remaining` says how many are left). Skips non-detached recurring instances and inactive-goal tasks. The result lists each moved task's previous due date (`moved_from`). |
| `vector task add --title … --goal <id>` | Add a goal-linked task (`[--due]`, `[--priority]`, `[--json]`). |
| `vector inbox add --title …` | Add an inbox task (no goal). |
| `vector habit log <id>` | Ensure a habit is logged for today (`[--date]`, `[--note]`, `[--json]`; idempotent). A `--note` on an already-logged day updates that check-in's status note. |
| `vector habits log <id>…` | Log several habits for a date (`[--date]`, `[--note]`, `[--json]`; idempotent; max 30 ids). Applies the batch in one transaction. |
| `vector metric log <id> <value>` | Append a metric entry (`[--note]`, `[--date]`, `[--json]`). |
| `vector daily get` | Read the daily log for today (`[--date]`, `[--json]`). Missing rows print empty fields. Read-only. |
| `vector daily set` | Merge daily-log fields for today (`[--date]`, `[--effort N]`, `[--high]`, `[--low]`, `[--stress]`, `[--action]`, `[--json]`). Omitted fields stay unchanged. An empty text flag clears that field. `--effort` must be an integer 0–100. Text is trimmed and capped at 300 characters. |

`vector task done` also stops and saves a running timer on that task (the result includes `timer_saved_minutes`). Agent creates (`task add`, `inbox add`, `habit log`, `metric log`) store a `source=agent` marker (schema V15). The marker means **created by** an agent, and later edits do not clear it. When the client names itself, the row also stores that agent (schema V19). The name comes from `--as`, then `VECTOR_AGENT`, then the MCP `clientInfo` name or title. `cursor` and names starting with `cursor-` show as Cursor. `codex` and names starting with `codex-` show as Codex. Claude, Claude Code, and Muse get those display names; any other name is kept as given. Unnamed agent writes still show **via agent**. Settings → Preferences lists agents so you can rename or recolor them; the tag follows the current name. Names are self-reported. GUI writes stay `source=user` and ignore `--as` and `VECTOR_AGENT`. Status notes live on `habit_logs.note` and `tasks.agent_note` (schema V16); they are separate from human task notes. Successful CLI/MCP writes append to `vector.events` in the data dir (last 1000 lines). When an agent name was known, the line includes that display name in the `agent` field. Reads and no-op already-logged habit checks do not append.

`--handoff`, `tasks today`, `habits week`, `daily get`, and the matching MCP reads are read-only and refuse a database that still needs a migrate (`open the Vector app once to migrate`). CLI and MCP writes open the file and migrate it. A database migrated by this build will not open in older Vector releases (the schema guard refuses it).

**MCP client config** (replace the path). Start with `"--read-only"` so the client can only read the plan. Drop that flag when you want writes. Writes go straight to the live database and show up in the app when you refocus its window.

```json
{
  "mcpServers": {
    "vector": { "command": "C:\\path\\to\\vector.exe", "args": ["mcp", "--read-only"] }
  }
}
```

That block works in Cursor (`.cursor/mcp.json`) and Claude Desktop (`claude_desktop_config.json`).

**Import** (Data screen) never deletes rows. Matching titles/names update existing goals and children; omitted, null, and blank/whitespace optional fields are preserved (not blanked); duplicate task titles inside one file keep the first; several open tasks with the same title under one goal are skipped. Anything removed from the JSON stays in the database. Renaming a goal in the file creates a new goal (no stable ids). Before each import of an on-disk database, Vector writes a `vector.db.bak-import-<timestamp>` backup and aborts if that fails.

**Microsoft To Do** (Data → Import To Do list…, or `--import-todo`): one list per file (Graph JSON with a `value` array of tasks). Optional `displayName` becomes the tag (otherwise `todo` — Graph Explorer’s list-tasks response has no name). Checklist items become steps. Only **adds** tasks not seen before (matched by Graph id). Re-import keeps local title, notes, due, remind, steps, and done state. Bad JSON, empty lists, and all-lists dumps error clearly instead of importing nothing. Multi-list import waits on Microsoft's export. Tasks you deleted in Vector are created again on the next import.

**Recurring tasks:** Edit a generated task as *This instance* (detaches), *This and following* (ends the old series and starts a new one), or *Whole series*. Data → Recurring: Edit, pause, delete, lead days, end date, and “Reset lead days to 0”. New series default to lead 0 (materialize when due); raise lead days to plan ahead. Missed open instances roll forward (marked missed). Upcoming shows one-off futures plus a computed next date per series. Custom Repeat supports monthly last-day / nth-weekday and after-completion anchoring.

**Notifications:** Rules engine with quiet hours and a daily cap (Settings → Preferences). Cap counts only toasts that were **shown** (Done/Snooze clicks do not consume slots). Snooze clears the day’s shown row so a due toast can re-fire after `snooze_until`. Timed reminders bypass the cap, respect quiet hours (backlog collapses to one summary toast at quiet end), and use Done / 10m / 1h buttons. In-app banner on open/reload (ambient); on non-Windows, reminders also use the in-app banner. On Windows, `vector.exe --notify` shows toasts under Vector’s AUMID; Task Scheduler registers a one-shot wake plus a daily fallback. Toast Done / Snooze use the `vector://` protocol (HKCU) so buttons work after `--notify` exits. Both the protocol handler and the scheduled wake use **whichever `vector.exe` path last registered them** (usually the build you launched). If you move or delete that file, launch Vector again from the new location so toast buttons and closed-app wakes retarget. Due times that pass during Modern Standby (lid closed) typically toast on wake, not while asleep — expected, not a bug. Schema upgrades auto-copy `vector.db.pre-v8` before the tasks AUTOINCREMENT rebuild.

## Copy plan for AI

Local-only Markdown export of your current plan for any LLM or agent. Vector does not send the document anywhere — you copy or save it, then paste it yourself.

1. On **Today**, click **Copy plan for AI** (or press **H** on Today or Goals; not available in focus mode).
2. Pick scope (today / this week / …), ask mode, and optional context. Scope, ask, context, and include toggles are remembered; notes and reflection default off until you turn them on.
3. **Copy** (or Ctrl/Cmd+Enter) to the clipboard, or **Save as `.md`**, then paste into ChatGPT, Claude, Cursor, or another model. If Save adds `.md` and that file already exists, Vector asks before overwriting.

The export already includes instructions for the model (ask mode, rules, optional one template JSON block for Data → Import). You can paste it as-is, or add a short line above it:

```text
Use this Vector handoff. Keep the plan under 2 hours on weekdays.
```

```text
Review only — don’t propose new tasks. Call out the riskiest goal.
```

```text
Prioritize the backlog. Say which items to schedule, drop, or leave undated.
```

Format details and caps live in [`docs/handoff.md`](docs/handoff.md). From a shell (agent hooks): `vector --handoff` or `vector --handoff -o plan.md` (`-o` / `--out` overwrites an existing file). Feedback and paste examples from real use: [GitHub Discussions](https://github.com/utdady/vector/discussions).
