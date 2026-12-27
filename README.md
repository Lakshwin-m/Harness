# Harness
A light weight agentic Harness built in Rust with a proper Sandbox and MCP tool calling

## Status
- M0 (WSL bootstrap): done.
- M1 (core chat, config, providers, audit, fake provider, `read_file`): implemented and covered by offline tests.
- Real-provider smoke tests are still needed once API keys are available.
- Later milestones add plans, shell under sandbox, memory, and browser/MCP support. No shell tool is exposed yet.

## Requirements
- Windows with WSL2 and an Ubuntu user account.
- No Docker required.

## Setup
Inside WSL from the repository root:

```bash
./scripts/setup-wsl.sh
```

The script is idempotent and sets up:
- Rust (rustup, `rustfmt`, `clippy`)
- Node.js via nvm, `agent-browser`, and Chrome for later browser support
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

## Build and test
```bash
cargo test
cargo clippy --all-targets -- -D warnings
cargo fmt --all -- --check
```

## Run
```bash
cargo run
cargo run -- --provider gemini
```

At startup the selected provider validates its key and model. In M1, the only model tool is `read_file`.

Chat commands:
- `/help` — list commands
- `/provider [name]` — show providers or validate and switch for this session
- `/audit` — show today's audit log path and recent entries
- `/plan` — active plan (M2 placeholder)
- `/memory` — project memory (M4 placeholder)
- `/browser show` — browser dashboard (M5 placeholder)
- `/quit` — exit

Audit records are written as redacted JSONL under `~/.harness/audit/`. Secrets are masked in errors, audit entries, and UI output.

## Prompts
Agent prompts live in `src/prompts/` and are compiled into the system message:

- `system.md` — role and operating principles
- `agent_loop.md` — inspect/act/observe/adapt/finish loop
- `tool_use.md` — tool-call rules and untrusted tool output handling
- `safety.md` — secrets, boundaries, and least-access behavior
- `response.md` — response style and honesty about verification

Edit the markdown files and rebuild to change agent behavior. The harness appends the project root and available tool names at runtime.

## M1 safety boundaries
- User-scoped configuration only; no project `.env` loading.
- Only `read_file` is available.
- `read_file` is confined to the current project directory and rejects `.env*`, `.git`, `.harness`, key-like files, binary files, oversized files, and symlink escapes.
- Tool-call loops are capped by turn count and repeated-call detection.
- Approvals are denied by default when stdin is not an interactive terminal.
- API keys are never printed, including in debug output.
