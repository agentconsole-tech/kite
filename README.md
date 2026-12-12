<div align="center">

<img src=".github/assets/logo.png" alt="Kite" width="88" height="88" />

# Kite

### Your AI team, on a leash.

Kite runs the Claude Code you already pay for as a small company on your Mac.<br />
Agents plan, code and report inside a budget, and nothing ships, spends or<br />
messages anyone without your yes.

[**Get started**](#get-started) · [How the leash works](#the-leash-is-the-product) · [Contributing](CONTRIBUTING.md) · [Security](SECURITY.md)

<sub>Free and open source · macOS · Needs Claude Code or OpenCode · Code and keys stay on your Mac</sub>

<br />

<img src=".github/assets/hero.jpg" alt="Kite: your AI team, on a leash. The Inbox shows a merge waiting for approval." width="100%" />

</div>

<br />

<table>
<tr>
<td align="center" width="25%"><b>Hard stop</b><br /><sub>One switch pauses every agent at the budget</sub></td>
<td align="center" width="25%"><b>2 h</b><br /><sub>Longest run before an agent stops and asks</sub></td>
<td align="center" width="25%"><b>1 Inbox</b><br /><sub>For every merge, spend and message</sub></td>
<td align="center" width="25%"><b>~5 min</b><br /><sub>From install to a first win in Shadow mode</sub></td>
</tr>
</table>

## A small company, with you as the Board.

An org chart up to five levels deep. You stay at the top.

- **You are the Board.** Set the budget, read the brief, approve or deny.
- **Agents with jobs.** Engineer, writer, QA and more, each with a manager.
- **Intake routing.** You file the task. The lead triages and hands it on.
- **Pause anything.** One agent, or the whole company. Many companies, too.

<img src=".github/assets/company.jpg" alt="Org chart: you as the Board, Ren the lead, Ada the engineer, Ilse in QA and Theo the writer" width="100%" />

## The leash is the product.

Every agent has an autonomy level. Risky actions wait for you.

<img src=".github/assets/leash.jpg" alt="What an agent may do at each autonomy level: Shadow, Supervised, Autonomous" width="100%" />

<details>
<summary>The same table as text</summary>

<br />

| Action | Shadow | Supervised | Autonomous |
|---|---|---|---|
| Read your repo | Runs | Runs | Runs |
| Edit files in its own worktree | Plans only | Runs | Runs |
| Fetch the web, read outside the repo | Plans only | Asks you | Runs |
| Merge into your branch | Plans only | Asks you | Asks you |
| Deploy, spend, or message someone | Plans only | Asks you | Asks you |
| Touch Kite's keys or your credential folders | Never | Never | Never |
| Start a run past a hard-stop budget | Never | Never | Never |

</details>

**Shadow** reads and plans, and changes nothing. **Supervised** works in a git
worktree, and risky actions ask. **Autonomous** works alone, but merges still ask.

## One place to say yes.

Merges, spend, messages and web fetches wait in the **Inbox**, each with what,
why and what it cost. Move with <kbd>J</kbd> <kbd>K</kbd>, approve with
<kbd>⌘</kbd><kbd>↵</kbd>, deny with <kbd>⌫</kbd>.

<img src=".github/assets/inbox.jpg" alt="The Inbox: merges, plans, spend and messages waiting, with the diff and cost of each" width="100%" />

## Know what happened, without watching.

Every run, cost and decision lands in the **Ledger**, hash-chained, with the
chain head kept in your Keychain so outside edits show up. One brief each
morning tells you what needs you, and Kite nudges you at 80% of your Claude
quota.

<img src=".github/assets/ledger.jpg" alt="The Ledger with a verified hash chain, the morning brief and quota meters" width="100%" />

## Five minutes to a first win.

1. **Pick a repo.** Kite uses your Claude Code sign-in.
2. **Kite draws your Map.** A read-only scan of services, data and vendors.
3. **Hire three agents.** Lead, engineer, QA.
4. **Get a first win.** Three quick wins, planned in Shadow mode.
5. **Review in your Inbox.** Keep them, or dismiss.

<img src=".github/assets/first-run.jpg" alt="The five first-run steps, and Kite compared with five terminals and a self-hosted agent company" width="100%" />

|  | Five terminals | Self-hosted | **Kite** |
|---|---|---|---|
| First result | Minutes, each | Days | **~5 minutes** |
| Risky actions | Watch every terminal | Depends | **One Inbox, ⌘↵** |
| Proof | Scrollback | Server logs | **Hash-chained Ledger** |
| Runs on | Your Mac | Your server | **Your Mac, native** |
| Price | Your Claude plan | Free + hosting | **Free + your Claude plan** |

## Also in the box

- **Work:** goals, projects, tasks (list, board, timeline), sprints, Routines,
  Flows, Cases, Artifacts, Skills and Channels.
- **Map:** agents draw system designs and data flows, rendered in Rust as SVG.
- **Chats and Code:** Claude Code / OpenCode chats with a live transcript, a
  terminal pane, and the Kite Code editor on each task's worktree.
- **Office:** your agents at work in a 2D building.
- **Ask bar (⌘L):** Brain, your assistant: daily brief, goals, reminders and
  memory, with optional voice input.
- **Connectors and Secrets:** Composio connectors, secrets in the macOS Keychain.
- **`kite` CLI and MCP tools:** agents and scripts talk to the running app
  through `kite-mcp` and the `kite` command line.

No server, no account, no sign-in. No token resale, no per-agent fees.

## Get started

Requirements: macOS, Node 22+, pnpm 10, Rust (stable), and an agent CLI signed
in: Claude Code (`npm install -g @anthropic-ai/claude-code && claude`) or
OpenCode (`npm install -g @opencode/cli && opencode auth login`).

```bash
git clone https://github.com/agentconsole-tech/kite.git
cd kite
pnpm install
pnpm dev:tauri      # run the desktop app (./start.sh does the same)
```

Optional:

- **Semantic code search:** `./cdn/prepare.sh`, then run with
  `./start.sh -- --features semantic`.
- **Engine tests:** `cd org && cargo test --workspace`.

Everything is stored in the app's local data folder.

<details>
<summary><b>Repository layout</b></summary>

<br />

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

</details>

<br />

<div align="center">

<img src=".github/assets/closing.jpg" alt="Hire your first three agents tonight. They start in Shadow mode and change nothing until you say yes." width="100%" />

**Hire your first three agents tonight.** They start in Shadow mode and change nothing until you say yes.

</div>

## Contributing

Bug reports, ideas and pull requests are welcome. Read
[CONTRIBUTING.md](CONTRIBUTING.md) before you open one. To report a security
issue, follow [SECURITY.md](SECURITY.md) instead of opening a public issue.

## License

[Apache License 2.0](LICENSE). See [NOTICE](NOTICE) and
[app/THIRD_PARTY_NOTICES.md](app/THIRD_PARTY_NOTICES.md) for third-party code.
