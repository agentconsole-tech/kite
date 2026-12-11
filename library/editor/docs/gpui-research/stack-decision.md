# Stack decision

## GPUI distributions available (crates.io, 2026-11-20)

| Crate | Version | Source | Verdict |
|---|---|---|---|
| `gpui` | 0.2.2 | Zed, official crates.io release | **Reject.** Months behind upstream; ecosystem has moved off it |
| `gpui-pre` | 0.3.12 / 0.3.13 | Snapshot of Zed `crates/gpui` at a recorded commit, republished for crates.io | **Choose.** Closest to upstream; versioned; used by gpui-component |
| `gpui-ce` | 0.3.x | Community fork that accepts features Zed rejects | Fallback if we hit an upstream-rejected need |
| `gpui-fast` | 0.1.17 | longbridge fork | Optional; gpui-component has a `gpui-fast` feature |
| git dep on `zed-industries/zed` | — | upstream main | Reject for now: can't publish, pulls huge workspace |

**Pin exactly** (`=0.3.12`) and bump only in dedicated PRs. GPUI is pre-1.0 with frequent breaking changes.

## Crate layout of gpui-pre

- `gpui-pre`: core (elements, entities, text system, window, keymap, actions)
- `gpui-pre-platform`: `application()` constructor that picks the OS backend
  - features: `font-kit` (macOS glyph rasterization, **required on macOS**), `runtime_shaders`, `wayland`, `x11`, `screen-capture`, `test-support`, `inspector`
- `gpui-pre-macos` / `-apple` / `-linux` / `-windows`: backends
- `gpui-component =0.10.0` depends on `gpui-pre =0.3.12` (so we must use 0.3.12, not 0.3.13)

## Verified on this machine

Spike at `spikes/s00-hello` (window + button + `cx.notify()`):

```toml
gpui           = { package = "gpui-pre",          version = "=0.3.12" }
gpui_platform  = { package = "gpui-pre-platform", version = "=0.3.12", features = ["font-kit", "runtime_shaders"] }
gpui-component = "=0.10.0"
```

- `cargo build` ✅ (1m08s clean), app launched and stayed alive ✅
- Rust 1.98.0 ✅ (same toolchain as Lapce)

### macOS toolchain finding
`xcode-select -p` → `/Library/Developer/CommandLineTools`; `xcrun -f metal` fails.
GPUI precompiles Metal shaders by default, which needs **full Xcode**. Options:
1. Dev: enable `runtime_shaders` (shaders compiled at app start; slightly slower startup). **Used now.**
2. Release/CI: install Xcode, `sudo xcode-select -s /Applications/Xcode.app`, drop `runtime_shaders`.

### Linux / Windows (to verify in spike S10)
- Linux: `gpui_platform` features `wayland,x11`; renderer is wgpu-based. System deps differ from Floem's (verify `libxkbcommon`, `vulkan`, `wayland` packages; update `docs/building-from-source.md`).
- Windows: DirectX/DirectWrite, no features required.

## Licenses
- gpui-pre: Apache-2.0 ✅
- gpui-component: Apache-2.0 ✅
- Zed `editor`, `terminal_view`, `workspace`, `project`: **GPL-3, do not copy.** Reading for ideas is fine.
