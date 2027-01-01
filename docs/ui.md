# Codex TUI UI Specification

> Repository-grounded UI reference for the OpenAI Codex CLI TUI. This document is intended to describe the actual implementation in the checked repository revision, not a generic Ratatui design. Source paths and symbols should be rechecked against the current `main` branch before implementation because Codex changes frequently.

## Repository

- Repository: https://github.com/openai/codex
- Rust workspace: `codex-rs/`
- TUI crate: `codex-rs/tui/`

## Source-first reading map

The UI is distributed across application orchestration, chat composition, bottom-pane overlays, rendering helpers and terminal management. Start with these source files:

| Area | Source path | Inspect for |
|---|---|---|
| TUI crate entry and wiring | `codex-rs/tui/src/lib.rs` | Public entry points and module wiring |
| App orchestration | `codex-rs/tui/src/app.rs` | Main app state, event handling, screen lifecycle |
| Chat widget | `codex-rs/tui/src/chatwidget.rs` | Conversation surface, composer, chat interaction |
| Bottom pane | `codex-rs/tui/src/bottom_pane/` | Input area, overlays, selection and approval flows |
| Approval overlay | `codex-rs/tui/src/bottom_pane/approval_overlay.rs` | Approval request presentation and decisions |
| Diff rendering | `codex-rs/tui/src/diff_render.rs` | Diff formatting and terminal rendering |
| Markdown rendering | `codex-rs/tui/src/markdown_render.rs` | Markdown and code rendering |
| Terminal wrapper | `codex-rs/tui/src/custom_terminal.rs` | Terminal drawing and lifecycle |
| UI styles | `codex-rs/tui/src/` style/theme modules | Shared color and text styling |
| Tests | `codex-rs/tui/tests/` and module tests | Expected layout and interaction behavior |

**Important:** Treat the source tree as authoritative. File names can move between revisions. Use repository search for symbols such as `ChatWidget`, `ApprovalOverlay`, `DiffRender`, and `CustomTerminal` if a path changes.

## 1. Actual UI composition model

Codex's TUI is not simply a static set of four boxed panels. Its primary experience is a chat-oriented application with a persistent bottom interaction area and contextual overlays. The main app coordinates the chat widget and other UI surfaces; the bottom pane is used for prompt entry and contextual interactions.

When studying the implementation, trace these layers separately:

1. App-level state and event dispatch in `app.rs`.
2. Chat conversation and composer behavior in `chatwidget.rs`.
3. Bottom-pane layout and overlay selection in `bottom_pane/`.
4. Specialized renderers such as diff and Markdown.
5. Terminal drawing and lifecycle in `custom_terminal.rs`.

Do not invent a permanent right-hand file explorer or fixed IDE-style split unless you intentionally add one as a product extension. The Codex terminal experience is more contextual and chat-led.

## 2. Main conversation surface

### Source to inspect

`codex-rs/tui/src/chatwidget.rs`

### UI responsibilities

The chat widget is the primary interaction surface. Inspect how it:

- Presents user and assistant turns.
- Renders streamed assistant output.
- Displays tool activity and tool results in the conversation.
- Maintains conversation scroll behavior.
- Integrates the bottom pane.
- Handles active-turn and completed-turn states.
- Coordinates transient notices and contextual UI.

### Implementation guidance

When reproducing the behavior, preserve the event semantics rather than storing only rendered text. A tool call, tool result, assistant message and approval prompt are different event types and should remain distinct in application state.

## 3. Bottom pane and composer

### Source to inspect

`codex-rs/tui/src/bottom_pane/` and `chatwidget.rs`

The bottom interaction region is a major part of the Codex UX. It should be studied as a component system rather than recreated as a generic one-line input.

Inspect:

- Prompt editor behavior and multiline input.
- Input focus and cursor handling.
- Contextual status and hint rows.
- Overlay presentation.
- Selection lists and transient prompts.
- How the pane changes according to current application state.

### UX details to preserve

- Prompt entry remains easy to reach.
- Multi-line prompts are readable.
- Keyboard hints are contextual.
- The user can inspect an overlay and return to the conversation.
- Opening an overlay should not unexpectedly destroy the current draft or conversation position.

Do not assume a specific shortcut from this document. Read the current keybinding definitions and help UI in the repository.

## 4. Approval UI

### Source to inspect

`codex-rs/tui/src/bottom_pane/approval_overlay.rs`

This is the source of truth for the approval overlay's current visual structure and interaction. Inspect:

- How the requested operation is summarized.
- How command details are shown.
- Which choices are offered.
- How the selected choice is navigated.
- How the overlay communicates permission scope.
- How the result is returned to app state.

### Reproduction requirements

The approval surface should make the action understandable before the user chooses. Preserve the exact operation details supplied by the runtime. Do not replace them with a vague “Allow tool?” message.

The available options and their semantics must match the permission backend. Never add a persistent allow option unless the backend implements that scope.

## 5. Diff rendering

### Source to inspect

`codex-rs/tui/src/diff_render.rs`

Study the actual diff renderer for:

- How unified diff lines are represented.
- Added, removed and context-line styling.
- Hunk and file headers.
- Line number handling.
- Wrapping and width constraints.
- Integration with the chat or bottom-pane presentation.

Do not assume that every diff is rendered in a permanent side-by-side editor. Follow the current call sites to understand where the diff appears and how the user reaches it.

### Reproduction requirements

- Keep added and removed lines visually distinct.
- Preserve line and hunk context.
- Handle narrow terminal widths.
- Make long paths inspectable.
- Distinguish a preview from a change applied to the working tree.
- Keep navigation consistent with the surrounding conversation.

## 6. Markdown and code rendering

### Source to inspect

`codex-rs/tui/src/markdown_render.rs`

Inspect the renderer's handling of:

- Paragraphs and headings.
- Lists and nested lists.
- Inline code and fenced code blocks.
- Tables.
- Links and other supported Markdown constructs.
- Width-aware wrapping.
- Code block styling and syntax treatment.

A faithful implementation should use the repository's actual supported Markdown behavior rather than assuming a browser-like Markdown renderer.

## 7. Terminal rendering and lifecycle

### Source to inspect

`codex-rs/tui/src/custom_terminal.rs`

Trace:

- How the terminal backend is initialized.
- How drawing is scheduled.
- How terminal dimensions are obtained.
- How rendering errors are handled.
- How terminal state is restored.
- How alternate-screen and raw-mode behavior is managed.

The terminal wrapper is a critical reliability boundary. Ensure restoration happens on normal exit and failure paths.

## 8. Visual language

Read the current style definitions and component renderers rather than hardcoding a palette from screenshots. Extract the actual semantic roles used in the current revision:

- Primary text
- Secondary / muted text
- User and assistant message distinctions
- Tool activity
- Success and failure
- Warning and approval
- Selection and focus
- Borders and separators
- Diff additions and removals

Build a shared theme module in your implementation, but populate it from the current source. Avoid adding gradients, glow effects or GUI-style decoration that does not belong in a terminal UI.

## 9. Interaction model to trace in source

For each interaction, follow the complete path from key event to state change to rendering:

| Interaction | Trace |
|---|---|
| Submit prompt | Key mapping → composer → app action → runtime |
| Stream response | Runtime event → chat state → redraw |
| Tool execution | Tool event → timeline presentation → output |
| Request approval | Runtime permission event → approval overlay |
| Resolve approval | Overlay selection → permission decision → runtime |
| Inspect diff | Change event → diff renderer → navigation |
| Scroll conversation | Input event → scroll state → chat rendering |
| Open contextual UI | Key/action → bottom pane state → overlay render |
| Exit | App shutdown → terminal restoration |

This trace is more useful than copying screenshots because it captures the real UX and state transitions.

## 10. Repository inspection checklist

Before coding, inspect the current revision and record:

- [ ] TUI crate manifest and Ratatui version.
- [ ] `lib.rs` module declarations and public entry point.
- [ ] `app.rs` state and event loop.
- [ ] `chatwidget.rs` rendering and input handling.
- [ ] Bottom-pane module tree.
- [ ] `approval_overlay.rs` choices and layout.
- [ ] `diff_render.rs` line and hunk rendering.
- [ ] `markdown_render.rs` supported Markdown features.
- [ ] `custom_terminal.rs` terminal lifecycle.
- [ ] Theme/style definitions.
- [ ] Keybinding definitions and help display.
- [ ] Tests and snapshots for the relevant widgets.

## 11. How to verify against the repository

From a local clone:

```bash
git clone https://github.com/openai/codex.git
cd codex/codex-rs

# Locate the TUI crate and relevant modules
find tui/src -maxdepth 4 -type f

# Search for important UI components and behavior
rg -n "ChatWidget|ApprovalOverlay|DiffRender|CustomTerminal" tui/src

# Find keybindings and approval labels
rg -n "keybind|approval|approve|reject|diff|bottom_pane" tui/src
```

Then inspect the call sites, not just the component file. For example, reading `approval_overlay.rs` tells you how the overlay renders; tracing its caller tells you when it appears and how its decision is handled.

## 12. What is intentionally not asserted here

This specification does not claim exact current terminal dimensions, exact colors, exact keybindings, exact approval option labels, or a complete list of Codex widgets. Those are revision-sensitive details and must be read from the checked-out source and its tests.

It also does not claim that Codex uses every suggested architecture or module name in the companion implementation plan. The implementation plan is a proposed architecture for your own project; this document is a source-reading map for Codex's actual TUI.

---

## Deliverable

Use this document alongside `codex_tui_design.md` and `implementation.md`:

- `codex_tui_design.md`: overall UX and design concepts.
- `implementation.md`: proposed architecture and phased build plan.
- `ui.md`: Codex repository source map and the actual UI areas to inspect and reproduce.

For source-accurate work, pin the Codex repository to a commit SHA and update this document with line-level references from that exact revision.
