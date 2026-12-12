# Security Policy

Kite runs agents that can read your code, run commands and use your keys, so we
take security reports seriously.

## Reporting a vulnerability

**Please do not open a public issue.** Report it privately through GitHub:

1. Go to the [Security tab](https://github.com/agentconsole-tech/kite/security)
   of this repository.
2. Click **Report a vulnerability** and fill in the form.

Include what you found, how to reproduce it, and the impact you expect. A
proof of concept helps.

We aim to acknowledge reports within a few days, keep you updated while we
work on a fix, and credit you in the release notes unless you would rather stay
anonymous. Please give us reasonable time to ship a fix before you disclose it.

## Supported versions

Only the latest release gets security fixes. Kite updates itself, so staying
current is the best protection.

## In scope

Especially interesting:

- An agent getting past its permissions: acting without approval, exceeding
  its budget, or reaching folders it should never touch.
- Leaking secrets from the macOS Keychain, or any data leaving the machine
  without the user's say.
- The local MCP server or `kite` CLI accepting commands from somewhere it
  should not.
- The updater accepting an unsigned or tampered build.

Bugs in Claude Code, OpenCode or other third-party tools should go to their
maintainers.
