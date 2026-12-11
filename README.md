# Kite

**Your AI team, on a leash.** Run a company with AI agents as the team and
yourself as the Board.

You set goals. A lead agent turns each goal into projects and tasks and hands
them to the agents that own each area. Agents do real work (code in your repo,
documents, diagrams) inside budgets and permissions, and anything risky
(a merge, spending, a message to someone) stops in one **Inbox** for your yes
or no. The **Map** shows the company as one picture: the agents, the systems
they build and the vendors they touch.

Kite is a desktop app that runs entirely on your machine, on the agent CLI you
already pay for (Claude Code or OpenCode). There is no server, no account and
no sign-in; your code, keys and data never leave your laptop.

## What's in the app

- **Company:** goals, projects, tasks (list, board, timeline), sprints, agents
  and the org chart, Routines, Flows, Cases, Artifacts, Skills, Channels,
  Connectors (Composio) and Secrets (macOS Keychain).
- **Inbox:** every risky action waits for you. Approve with ⌘↵, deny with ⌫.
- **Safety:** per-agent autonomy (Shadow, Supervised, Autonomous), a monthly
  budget with a hard stop, a git worktree per run, and folders agents can
  never touch.
- **Ledger and Audit:** every run, cost and decision, hash-chained.
- **Map:** a read-only scan of your repos draws services, data and vendors;
  agents draw system designs and data flows, rendered in Rust as SVG.
- **Chats and Code:** Claude Code / OpenCode chats with a live transcript, a
  terminal pane, and a code view of each task's worktree.
- **Office:** your agents at work in a 2D building.
- **Ask bar (⌘L):** Brain, your assistant: daily brief, goals, reminders and
  memory, with optional voice input.
- **`kite` CLI and MCP tools:** agents and scripts talk to the running app
  through `kite-mcp` and the `kite` command line.

## Repository

| Folder | What it is |
|---|---|
| `app/` | Tauri 2 + React 19 desktop app; `src-tauri` binds the Rust crates below |
| `org/` | Company engine: orgs, agents, tasks, approvals, budgets, Ledger, MCP server, `kite` CLI, Composio + Keychain |
| `agent/` | Agent runtime: Claude Code / OpenCode adapters, supervisor, terminal, skills, Map scanner, code graph |
| `brain/` | Brain assistant: chat, memory, goals, reminders |
| `editor/` | Rust crates behind the code view (core, LSP, search) |
| `library/` | Diagram icon kit (`assets/`) and the Kite Code editor (`editor/`) |
| `api-client/` | The HTTP engine Connectors use |
| `voice/` | Local speech-to-text sidecar (Moonshine, `127.0.0.1:8787`), only for the mic |
| `cdn/` | Optional ONNX models and runtime for semantic code search (`cdn/prepare.sh`) |
| `shared/` | Shared TypeScript types |

## Getting started

Requirements: macOS, Node 22+, pnpm 10, Rust (stable), and an agent CLI
signed in: Claude Code (`npm install -g @anthropic-ai/claude-code && claude`)
or OpenCode (`npm install -g @opencode/cli && opencode auth login`).

```bash
pnpm install
pnpm dev:tauri      # run the desktop app (./start.sh does the same)
pnpm lint           # typecheck + doc checks for the app
```

Optional:

- **Semantic code search:** `./cdn/prepare.sh`, then run with
  `./start.sh -- --features semantic`.
- **Engine tests:** `cd org && cargo test --workspace`.

The app opens straight into your companies; everything is stored in its local
data folder. There is no billing, sync, sharing or team mode.

## License

[Apache License 2.0](LICENSE). See [NOTICE](NOTICE) for third-party code.
