# Contributing to Kite

Thanks for helping. Kite is a small project, so a few habits keep things moving.

## Before you start

- **Bugs:** open an issue with what you did, what you expected, what happened,
  your macOS version and Kite version, and any logs.
- **Features and larger changes:** open an issue first and describe the
  problem. Agreeing on the approach before you write code saves you a rewrite.
- **Small fixes** (typos, docs, an obvious bug) can go straight to a pull
  request.
- **Security issues:** do not open a public issue; see [SECURITY.md](SECURITY.md).

## Setting up

You need macOS, Node 22+, pnpm 10, Rust (stable), and Claude Code or OpenCode
signed in. Then:

```bash
pnpm install
pnpm dev:tauri
```

See the [README](README.md#repository) for what each folder holds.

## Making a change

1. Fork the repo and branch from `main`.
2. Keep the pull request to one change. Unrelated cleanups go in their own PR.
3. Run the checks for what you touched:

   ```bash
   pnpm lint                              # app: typecheck + doc checks
   cd org && cargo test --workspace       # engine
   cd app/src-tauri && cargo check        # desktop shell
   ```

4. If you add or remove a dependency of the app, regenerate the license list:
   `cd app && pnpm licenses:gen`, and commit the result.
5. In the pull request, say what changed and why, and how you tested it.
   Add a screenshot or short clip for anything visible in the app.

## Style

- Match the code around you. Rust is formatted with `cargo fmt`; TypeScript
  follows the existing patterns in `app/src`.
- Write user-facing text in plain, short sentences.
- Prefer small, readable functions over clever ones, and comment the *why*.

## License

By contributing, you agree that your contributions are licensed under the
[Apache License 2.0](LICENSE), the same license as the project.
