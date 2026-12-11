# lapce-editor-core

Vendored copy of `floem-editor-core` from [lapce/floem](https://github.com/lapce/floem) at commit
`31fa8f444c37f4c314f47d88c23ffdbc25f2ab53` (`editor-core/`), MIT-licensed (see `LICENSE-MIT`).

Why it's here (GPUI migration, Phase 1.1): this is the UI-free editing core (buffer, rope helpers,
cursor, selection, commands, movement, registers) shared by `lapce-core`, `lapce-proxy` and the
GPUI UI (`lapce-app`). Vendoring removed the last Floem dependency from the non-UI crates; the
Floem UI itself was removed at the Phase 10.7 cutover.

Local changes vs upstream: none yet (only `Cargo.toml`, which inlines the upstream workspace
values). Verify with `diff -r <floem checkout>/editor-core/src lapce-editor-core/src`.
