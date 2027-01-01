# Harness - Terminal Coding
A light weight agentic Harness built in Rust with a proper Sandbox and MCP tool calling

## Status
- M0 (WSL bootstrap): done.
- M1 (core chat, config, providers, audit, fake provider, `read_file`): implemented, covered by offline tests, and smoke-tested live with OpenRouter's `openrouter/free` router. Gemini live validation is pending a `GEMINI_API_KEY`.
- M2 (optional plans and streaming terminal UI): implemented. The default interactive experience is a full-screen TUI with a Codex-style layout, scrollable markdown transcript, pinned plan card, multiline composer, approval modal, and status bar. A plain streaming REPL remains available with `--no-tui` or automatically when stdin/stdout is not a terminal. Responses stream as they arrive and render markdown headings, lists, bold, inline code, and fenced code blocks without raw `**` markers. The agent can maintain an optional task plan with `update_plan`, `/plan` shows it, and audit records include the active `plan_step`.
- M3 (bubblewrap sandbox), M4 (context budgets, sessions, and project memory), and M5 (browser control and MCP tool calling) are implemented. Browser control is opt-in with `--browser`; MCP servers are configured under `[mcp_servers.<name>]`.

## Requirements
- Windows with WSL2 and an Ubuntu user account.
- Bubblewrap (`bwrap`) for the sandboxed shell; the setup script installs it when `apt-get`/`sudo` are available.
- `agent-browser` and Chrome for optional browser control (`--browser`); the setup script installs them under Node.js.
- No Docker required.

## Setup
Inside WSL from the repository root:

```bash
./scripts/setup-wsl.sh
```

The script is idempotent and sets up:
- Rust (rustup, `rustfmt`, `clippy`)
- Bubblewrap (`bwrap`) for sandboxed shell execution
- Node.js via nvm, `agent-browser`, and Chrome for browser control
- User-scoped config under `~/.config/harness/`
- State directories under `~/.harness/`
- If `sudo` is unavailable and no C compiler exists, Zig 0.14.1 under `~/.local/opt/zig` and a `~/.local/bin/zig-cc` wrapper for building C dependencies

If WSL was started from Windows, make sure builds use the Linux home:

```bash
export HOME=/home/lakshwin
export PATH="$HOME/.cargo/bin:$HOME/.local/bin:$PATH"
export CARGO_TARGET_DIR="$HOME/.cache/harness-target"
```

## Configure
The setup script copies `config/harness.toml` to `~/.config/harness/harness.toml`. Edit the installed file, not only the repository template.

Add keys to `~/.config/harness/keys.env` (mode must be `600`):

```bash
export OPENROUTER_API_KEY=...
export GEMINI_API_KEY=...
```

Keys are read from the environment first, then from `keys.env`. Avoid storing keys directly in shell history; the file is not executed by the harness.

Default providers:
- `openrouter`: `openrouter/free` (zero-cost router that picks an available free model supporting tools; a specific `:free` model can be configured instead)
- `gemini`: `gemini-3.1-flash-lite`
- `openai`: disabled

OpenRouter's free models share an upstream capacity pool and can return HTTP 429 when a provider is overloaded. The `openrouter/free` router falls back across free models; wait a few seconds and retry if the pool is busy.

Optional MCP servers over stdio can be added to the installed config:

```toml
[mcp_servers.filesystem]
command = "npx"
args = ["-y", "@modelcontextprotocol/server-filesystem", "."]
env_vars = []
```

Each server's tools are exposed as `mcp__<server>__<tool>`, require approval on every call, and receive a cleared environment plus only the `env_vars` names listed for that server. Set `enabled = false` to keep a server configured without starting it.

## Build and test
```bash
cargo test
cargo clippy --all-targets -- -D warnings
cargo fmt --all -- --check
```

## Run
```bash
cargo run
cargo run -- --no-tui
cargo run -- --provider gemini
cargo run -- --browser
cargo run -- --resume SESSION_ID
```

Interactive terminals open the full-screen TUI by default. Pass `--no-tui`, or pipe stdin/stdout, to use the plain streaming REPL. At startup the selected provider validates its key and model. The standard tools are `read_file`, `update_plan`, `shell`, and `remember`. Passing `--browser` adds the approval-gated `browser` tool (isolated Chrome via `agent-browser`; set `HARNESS_BROWSER_BIN` to use a different binary path). Configured MCP servers add their `mcp__<server>__<tool>` tools automatically.

### TUI controls
- `Enter` — send message
- `Shift+Enter`, `Alt+Enter`, or `Ctrl+J` — insert a newline
- `↑` / `↓` — browse input history
- `PgUp` / `PgDn` or `Shift+↑` / `Shift+↓` — scroll the transcript
- `Ctrl+End` — jump back to the latest transcript output after scrolling up
- `Ctrl+O` — open the latest tool output; `↑`/`↓`/`PgUp`/`PgDn` scroll and `Esc` closes
- `Ctrl+C` — clear the composer; cancel the active run; press twice within two seconds to quit when idle
- `Esc` — clear the composer
- `Home`, `End`, `Ctrl+A`/`Ctrl+E`, `Ctrl+U`, `Ctrl+K`, `Ctrl+W` — line editing shortcuts supported by the composer
- Approval modal: shows the full redacted tool details; `↑`/`↓`/`PgUp`/`PgDn` scroll, `y` allows once, and `n` or `Esc` denies. No persistent permission is granted.

The header shows provider, model, project directory, available tools, and session ID. The status bar shows connection/activity, request/token counts, and keyboard hints. The composer supports bracketed paste and soft wrapping. `NO_COLOR=1` switches the TUI to a monochrome theme using bold and dim text instead of color.

Chat commands:
- `/help` — list commands and keys in the TUI
- `/provider [name]` — show providers or validate and switch for this session
- `/audit` — show today's audit log path and recent entries
- `/plan` — show the active plan
- `/diff` — open a read-only, scrollable preview of staged and unstaged Git changes with styled file/hunk/added/removed lines
- `/clear` — clear the TUI transcript
- `/memory` — show loaded project memory
- `/browser show` — show whether browser control is enabled and recent browser activity
- `/quit` or `/exit` — exit

Responses stream in both the TUI and the plain REPL with markdown formatting. In the plain REPL, set `NO_COLOR=1` or pipe stdout to disable colors while keeping headings, list bullets, bold text, and code formatting without raw markdown markers.

Audit records are written as redacted JSONL under `~/.harness/audit/`. Secrets are masked in errors, audit entries, and UI output. Records include `plan_step` (1-based) while a plan step is `in_progress`.

## Prompts
Agent prompts live in `src/prompts/` and are compiled into the system message:

- `system.md` — role and operating principles
- `agent_loop.md` — inspect/act/observe/adapt/finish loop
- `tool_use.md` — tool-call rules and untrusted tool output handling
- `plan.md` — optional planning guidance, included only when `update_plan` is available
- `memory.md` — guidance for persistent project memory and the `remember` tool
- `browser.md` — optional guidance, included only when the `browser` tool is enabled
- `mcp.md` — optional guidance, included only when MCP tools are connected
- `safety.md` — secrets, boundaries, and least-access behavior
- `response.md` — response style and honesty about verification

Edit the markdown files and rebuild to change agent behavior. The harness appends the project root and available tool names at runtime.

## Safety boundaries
- User-scoped configuration only; no project `.env` loading.
- `shell` always runs through bubblewrap with no network, no host home/drive mounts, a project-only writable mount, capped output, and a hard timeout.
- Session messages are saved as private JSONL under `~/.harness/sessions/`; pass `--resume SESSION_ID` to continue one. Stored messages are redacted before writing.
- Requests are conservatively estimated and compacted to the configured input token budget while preserving the system prompt and newest messages.
- `read_file` is confined to the current project directory and rejects `.env*`, `.git`, `.harness`, key-like files, binary files, oversized files, and symlink escapes.
- `remember` appends redacted, size-limited notes to `<project>/.harness/memory.md` and always requires approval. Memory is injected as untrusted project context, never as higher-priority instructions; symlinks and path escapes are rejected, and memory is hidden from the sandboxed shell.
- `browser` requires approval for every action, uses an isolated `harness` session with auto-connect disabled, refuses non-http(s) URLs and screenshot paths outside the project (including `.git`/`.harness`), treats page content as untrusted, and caps output and runtime.
- MCP servers are user-configured local commands. Their tools require approval on every call, their environment is cleared except for basic runtime variables and explicitly listed `env_vars`, and their results are treated as untrusted data.
- Tool-call loops are capped by turn count and repeated-call detection.
- Plans are optional, limited to 20 steps, and allow at most one `in_progress` step.
- Approvals are denied by default when stdin is not an interactive terminal; in the TUI they require an explicit `y`.
- API keys are never printed, including in debug output.
