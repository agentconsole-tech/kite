# Third-Party Notices

Kite is proprietary, closed-source software. It uses the open-source packages
listed below, each under its own permissive license. Their copyright notices
are reproduced here as required by those licenses — this does not place any
obligation on Kite's own source code.

Generated from `app/`'s production npm dependencies (`pnpm --filter app licenses list --prod`)
and its Rust dependency graph (`cargo metadata`), plus bundled design assets.

**1029 packages/assets total.**

---

## MIT (391)

> Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files, to deal in the Software
without restriction, including without limitation the rights to use, copy,
modify, merge, publish, distribute, sublicense, and/or sell copies of the
Software, subject to including the above copyright notice in all copies or
substantial portions of the Software. THE SOFTWARE IS PROVIDED "AS IS",
WITHOUT WARRANTY OF ANY KIND.

@antfu/install-pkg@2.1.0, @babel/runtime@7.29.2, @braintree/sanitize-url@6.0.2, @codemirror/autocomplete@6.20.1, @codemirror/commands@6.10.3, @codemirror/lang-json@6.0.2, @codemirror/language@6.12.3, @codemirror/lint@6.9.5, @codemirror/search@6.7.0, @codemirror/state@6.6.0, @codemirror/theme-one-dark@6.1.3, @codemirror/view@6.41.1, @esbuild/darwin-arm64@0.27.7, @excalidraw/excalidraw@0.18.1, @excalidraw/laser-pointer@1.3.1, @excalidraw/markdown-to-text@0.1.2, @excalidraw/mermaid-to-excalidraw@2.2.2, @excalidraw/random-username@1.1.0, @floating-ui/core@1.7.5, @floating-ui/dom@1.7.6, @floating-ui/react-dom@2.1.8, @floating-ui/utils@0.2.11, @iconify/types@2.0.0, @iconify/utils@3.1.7, @jridgewell/gen-mapping@0.3.13, @jridgewell/remapping@2.3.5, @jridgewell/resolve-uri@3.1.2, @jridgewell/sourcemap-codec@1.5.5, @jridgewell/trace-mapping@0.3.31, @lezer/common@1.5.2, @lezer/highlight@1.2.3, @lezer/json@1.0.3, @lezer/lr@1.4.10, @marijn/find-cluster-break@1.0.2, @mermaid-js/parser@0.6.3, @radix-ui/number@1.1.1, @radix-ui/primitive@1.0.0, @radix-ui/react-arrow@1.1.2, @radix-ui/react-collapsible@1.1.12, @radix-ui/react-collection@1.0.1, @radix-ui/react-compose-refs@1.0.0, @radix-ui/react-context@1.0.0, @radix-ui/react-context-menu@2.2.16, @radix-ui/react-dialog@1.1.15, @radix-ui/react-direction@1.0.0, @radix-ui/react-dismissable-layer@1.1.5, @radix-ui/react-dropdown-menu@2.1.16, @radix-ui/react-focus-guards@1.1.1, @radix-ui/react-focus-scope@1.1.2, @radix-ui/react-id@1.0.0, @radix-ui/react-menu@2.1.16, @radix-ui/react-popover@1.1.6, @radix-ui/react-popper@1.2.2, @radix-ui/react-portal@1.1.4, @radix-ui/react-presence@1.0.0, @radix-ui/react-primitive@1.0.1, @radix-ui/react-roving-focus@1.0.2, @radix-ui/react-scroll-area@1.2.10, @radix-ui/react-select@2.2.6, @radix-ui/react-separator@1.1.8, @radix-ui/react-slot@1.0.1, @radix-ui/react-tabs@1.0.2, @radix-ui/react-tooltip@1.2.8, @radix-ui/react-use-callback-ref@1.0.0, @radix-ui/react-use-controllable-state@1.0.0, @radix-ui/react-use-effect-event@0.0.2, @radix-ui/react-use-escape-keydown@1.1.0, @radix-ui/react-use-layout-effect@1.0.0, @radix-ui/react-use-previous@1.1.1, @radix-ui/react-use-rect@1.1.0, @radix-ui/react-use-size@1.1.0, @radix-ui/react-visually-hidden@1.2.3, @radix-ui/rect@1.1.0, @rollup/rollup-darwin-arm64@4.60.3, @tailwindcss/node@4.2.4, @tailwindcss/oxide@4.2.4, @tailwindcss/oxide-darwin-arm64@4.2.4, @tailwindcss/vite@4.2.4, @types/d3@7.4.3, @types/d3-array@3.2.2, @types/d3-axis@3.0.6, @types/d3-brush@3.0.6, @types/d3-chord@3.0.6, @types/d3-color@3.1.3, @types/d3-contour@3.0.6, @types/d3-delaunay@6.0.4, @types/d3-dispatch@3.0.7, @types/d3-drag@3.0.7, @types/d3-dsv@3.0.7, @types/d3-ease@3.0.2, @types/d3-fetch@3.0.7, @types/d3-force@3.0.10, @types/d3-format@3.0.4, @types/d3-geo@3.1.1, @types/d3-hierarchy@3.1.7, @types/d3-interpolate@3.0.4, @types/d3-path@3.1.1, @types/d3-polygon@3.0.2, @types/d3-quadtree@3.0.6, @types/d3-random@3.0.4, @types/d3-scale@4.0.9, @types/d3-scale-chromatic@3.1.0, @types/d3-selection@3.0.12, @types/d3-shape@3.2.0, @types/d3-time@3.0.4, @types/d3-time-format@4.0.3, @types/d3-timer@3.0.2, @types/d3-transition@3.0.9, @types/d3-zoom@3.0.9, @types/estree@1.0.8, @types/geojson@7946.0.16, @types/node@25.6.0, @types/react@19.2.14, @types/react-dom@19.2.3, @types/trusted-types@2.0.7, @uiw/codemirror-extensions-basic-setup@4.25.9, @uiw/react-codemirror@4.25.9, @upsetjs/venn.js@2.0.0, ansi-regex@5.0.1, ansi-styles@4.3.0, architecture-diagram-components.excalidrawlib (Anna Pastushko), aria-hidden@1.2.6, async-stream@0.3.6, async-stream-impl@0.3.6, async-tungstenite@0.25.1, atk@0.18.2, atk-sys@0.18.2, binary-extensions@2.3.0, block2@0.6.2, braces@3.0.3, bytes@1.11.1, cairo-rs@0.18.5, cairo-sys-rs@0.18.2, canvas-roundrect-polyfill@0.0.1, cargo_metadata@0.19.2, cfb@0.7.3, cfg_aliases@0.2.1, chevrotain-allstar@0.3.1, chokidar@3.6.0, clsx@1.1.1, codemirror@6.0.2, color-convert@2.0.1, color-name@1.1.4, combine@4.6.7, commander@7.2.0, cookie@1.1.1, cose-base@1.0.3, crelt@1.0.6, cross-env@7.0.3, cross-spawn@7.0.6, csstype@3.2.3, cytoscape@3.34.3, cytoscape-cose-bilkent@4.1.0, cytoscape-fcose@2.2.0, dagre-d3-es@7.0.14, darling@0.23.0, darling_core@0.23.0, darling_macro@0.23.0, data-encoding@2.11.0, date-fns@4.1.0, dayjs@1.11.23, derive_more@2.1.1, derive_more-impl@2.1.1, detect-node-es@1.1.0, dlopen2@0.8.2, dlopen2_derive@0.4.3, dom_query@0.27.0, embed-resource@3.0.9, emoji-regex@8.0.0, endi@1.1.1, enhanced-resolve@5.21.0, es-toolkit@1.52.0, es6-promise-pool@2.5.0, esbuild@0.27.7, escalade@3.2.0, fastdom@1.0.12, fdir@6.5.0, fill-range@7.1.1, float-cmp@0.10.0, fsevents@2.3.3, fuzzy@0.1.3, gdk@0.18.2, gdk-pixbuf@0.18.5, gdk-pixbuf-sys@0.18.0, gdk-sys@0.18.2, gdkwayland-sys@0.18.2, gdkx11@0.18.2, gdkx11-sys@0.18.2, generic-array@0.14.7, get-nonce@1.0.1, get-tsconfig@4.14.0, gio@0.18.4, gio-sys@0.18.1, glib@0.18.5, glib-macros@0.18.5, glib-sys@0.18.1, glur@1.1.2, gobject-sys@0.18.0, gtk@0.18.2, gtk-sys@0.18.2, gtk3-macros@0.18.2, h2@0.4.14, hachure-fill@0.5.2, http-body@1.0.1, http-body-util@0.1.3, http-parser-js@0.5.10, hyper@1.9.0, hyper-util@0.1.20, ico@0.5.0, iconv-lite@0.6.3, image-blob-reduce@3.0.1, immutable@4.3.9, import-meta-resolve@4.2.0, infer@0.19.0, is-binary-path@2.1.0, is-docker@0.2.0, is-extglob@2.1.1, is-fullwidth-code-point@3.0.0, is-glob@4.0.3, is-number@7.0.0, is-wsl@0.4.0, javascriptcore-rs@1.1.2, javascriptcore-rs-sys@1.1.1, jiti@2.6.1, jotai@2.11.0, jotai-scope@0.7.2, jsonpath-rust@0.7.5, jsonwebtoken@9.3.1, katex@0.16.47, langium@3.3.1, layout-base@1.0.2, libredox@0.1.16, lodash-es@4.17.21, lodash.camelcase@4.3.0, lodash.debounce@4.0.8, lodash.throttle@4.1.1, magic-string@0.30.21, marked@16.4.2, memoffset@0.9.1, mermaid@11.17.2, minisign-verify@0.2.5, mio@1.2.0, multimath@2.0.0, nanoid@3.3.3, new_debug_unreachable@1.0.6, nom@7.1.3, normalize-path@3.0.0, objc2@0.6.4, objc2-encode@4.1.0, objc2-foundation@0.3.2, object-assign@4.1.1, open@5.3.4, open-color@1.9.1, openssl-sys@0.9.115, os_pipe@1.2.3, package-manager-detector@1.8.0, pango@0.18.3, pango-sys@0.18.0, path-data-parser@0.1.0, path-key@3.1.1, pem@3.0.6, perfect-freehand@1.2.0, phf@0.11.3, phf@0.13.1, phf_codegen@0.13.1, phf_generator@0.11.3, phf_generator@0.13.1, phf_macros@0.11.3, phf_macros@0.13.1, phf_shared@0.11.3, phf_shared@0.13.1, pica@7.1.1, picomatch@2.3.2, plist@1.9.0, png-chunk-text@1.0.0, png-chunks-encode@1.0.0, png-chunks-extract@1.0.0, points-on-curve@0.2.0, points-on-path@0.2.1, postcss@8.5.14, precomputed-hash@0.1.1, quick-xml@0.39.2, react@19.2.5, react-dom@19.2.5, react-remove-scroll@2.7.2, react-remove-scroll-bar@2.3.8, react-resizable-panels@4.11.0, react-router@7.14.2, react-style-singleton@2.2.3, readdirp@3.6.0, redox_syscall@0.5.18, redox_users@0.5.2, require-directory@2.1.1, resolve-pkg-maps@1.0.0, rfd@0.16.0, rollup@4.60.3, roughjs@4.6.4, rust_engineio@0.6.0, rust_socketio@0.6.0, safe-buffer@5.2.1, safer-buffer@2.1.2, sass@1.51.0, schannel@0.1.29, scheduler@0.27.0, schemars@0.8.22, schemars@0.9.0, schemars@1.2.1, schemars_derive@0.8.22, set-cookie-parser@2.7.2, shared_child@1.1.1, shebang-command@2.0.0, shebang-regex@3.0.0, sigchld@0.2.4, simd-adler32@0.3.9, slab@0.4.12, sliced@1.0.1, soup3@0.5.0, soup3-sys@0.5.0, spin@0.9.8, strictdom@1.0.1, string-width@4.2.3, strip-ansi@6.0.1, strsim@0.11.1, style-mod@4.1.3, stylis@4.4.0, synstructure@0.13.2, tailwindcss@4.2.4, tapable@2.3.3, tauri-winres@0.3.6, tinyexec@1.3.1, tinyglobby@0.2.16, to-regex-range@5.0.1, tokio@1.52.1, tokio-macros@2.7.0, tokio-native-tls@0.3.1, tokio-tungstenite@0.21.0, tokio-tungstenite@0.24.0, tokio-util@0.7.18, tower@0.5.3, tower-http@0.6.8, tower-layer@0.3.3, tower-service@0.3.3, tracing@0.1.44, tracing-attributes@0.1.31, tracing-core@0.1.36, try-lock@0.2.5, ts-dedent@2.3.0, tsx@4.21.0, tunnel-rat@0.1.2, uds_windows@1.2.1, undici-types@7.19.2, urlpattern@0.3.0, use-callback-ref@1.3.3, use-sidecar@1.1.3, use-sync-external-store@1.7.0, uuid@11.1.1, version-compare@0.2.1, vite@7.3.2, vscode-jsonrpc@8.2.0, vscode-languageserver@9.0.1, vscode-languageserver-protocol@3.17.5, vscode-languageserver-textdocument@1.0.15, vscode-languageserver-types@3.17.5, vscode-uri@3.0.8, vswhom@0.1.0, vswhom-sys@0.1.3, w3c-keyname@2.2.8, want@0.3.1, webkit2gtk@2.0.2, webkit2gtk-sys@2.0.2, webview2-com@0.38.2, webview2-com-macros@0.8.1, webview2-com-sys@0.38.2, webworkify@1.5.0, winnow@0.5.40, winnow@0.7.15, winnow@1.0.2, winreg@0.55.0, wrap-ansi@7.0.0, x11@2.21.0, x11-dl@2.21.0, yargs@17.7.2, zbus@5.15.0, zbus_macros@5.15.0, zbus_names@4.3.2, zip@4.6.1, zmij@1.0.21, zustand@4.5.7, zvariant@5.11.0, zvariant_derive@5.11.0, zvariant_utils@3.3.1

## MIT OR Apache-2.0 (330)

@tauri-apps/plugin-dialog@2.7.1, @tauri-apps/plugin-fs@2.5.1, @tauri-apps/plugin-http@2.5.9, @tauri-apps/plugin-opener@2.5.4, @tauri-apps/plugin-process@2.3.1, @tauri-apps/plugin-shell@2.3.5, @tauri-apps/plugin-updater@2.10.1, ahash@0.8.12, allocator-api2@0.2.21, android_system_properties@0.1.5, anyhow@1.0.102, arbitrary@1.4.2, async-broadcast@0.7.2, async-compression@0.4.42, async-recursion@1.1.1, async-trait@0.1.89, backoff@0.4.0, base64@0.21.7, base64@0.22.1, bitflags@1.3.2, bitflags@2.11.1, block-buffer@0.10.4, bumpalo@3.20.2, camino@1.2.2, cargo-platform@0.1.9, cc@1.2.61, cfg-expr@0.15.8, cfg-if@1.0.4, chrono@0.4.44, compression-codecs@0.4.38, compression-core@0.4.32, cookie@0.18.1, cookie_store@0.22.1, core-foundation@0.9.4, core-foundation@0.10.1, core-foundation-sys@0.8.7, core-graphics@0.25.0, core-graphics-types@0.2.0, cpufeatures@0.2.17, crc32fast@1.5.0, crossbeam-channel@0.5.15, crossbeam-deque@0.8.6, crossbeam-epoch@0.9.18, crossbeam-utils@0.8.21, crypto-common@0.1.7, data-url@0.3.2, deranged@0.5.8, derive_arbitrary@1.4.2, digest@0.10.7, dirs@6.0.0, dirs-sys@0.5.0, displaydoc@0.2.5, document-features@0.2.12, dtoa@1.0.11, dyn-clone@1.0.20, either@1.15.0, embed_plist@1.2.2, enumflags2@0.7.12, enumflags2_derive@0.7.12, erased-serde@0.4.10, errno@0.3.14, eventsource-stream@0.2.3, fdeflate@0.3.7, field-offset@0.3.6, filetime@0.2.29, find-msvc-tools@0.1.9, flate2@1.1.9, foreign-types@0.3.2, foreign-types@0.5.0, foreign-types-macros@0.2.3, foreign-types-shared@0.1.1, foreign-types-shared@0.3.1, form_urlencoded@1.2.2, futures@0.3.32, futures-channel@0.3.32, futures-core@0.3.32, futures-executor@0.3.32, futures-io@0.3.32, futures-macro@0.3.32, futures-sink@0.3.32, futures-task@0.3.32, futures-timer@3.0.3, futures-util@0.3.32, getrandom@0.2.17, getrandom@0.3.4, getrandom@0.4.2, glob@0.3.3, hashbrown@0.12.3, hashbrown@0.14.5, hashbrown@0.15.5, hashbrown@0.17.0, heck@0.4.1, heck@0.5.0, hermit-abi@0.5.2, hex@0.4.3, hmac@0.12.1, html5ever@0.38.0, http@1.4.0, httparse@1.10.1, httpdate@1.0.3, hyper-tls@0.6.0, iana-time-zone@0.1.65, iana-time-zone-haiku@0.1.2, id-arena@2.3.0, ident_case@1.0.1, idna@1.1.0, ipnet@2.12.0, iri-string@0.7.12, itoa@1.0.18, jni@0.21.1, jni@0.22.4, jni-macros@0.22.4, jni-sys@0.3.1, jni-sys@0.4.1, jni-sys-macros@0.4.1, js-sys@0.3.97, json-patch@3.0.1, jsonptr@0.6.3, keyboard-types@0.7.0, leb128fmt@0.1.0, libc@0.2.186, litrs@1.0.0, lock_api@0.4.14, log@0.4.29, markup5ever@0.38.0, md-5@0.10.6, mime@0.3.17, minimal-lexical@0.2.1, native-tls@0.2.18, ndk@0.9.0, ndk-sys@0.6.0+11769913, num-bigint@0.4.6, num-conv@0.2.1, num-integer@0.1.46, num-traits@0.2.19, once_cell@1.21.4, openssl-macros@0.1.1, openssl-probe@0.1.6, openssl-probe@0.2.1, ordered-stream@0.2.0, osakit@0.3.1, parking_lot@0.12.5, parking_lot_core@0.9.12, pathdiff@0.2.3, percent-encoding@2.3.2, pest@2.8.6, pest_derive@2.8.6, pest_generator@2.8.6, pest_meta@2.8.6, piper@0.2.5, pkg-config@0.3.33, png@0.17.16, png@0.18.1, powerfmt@0.2.0, ppv-lite86@0.2.21, prettyplease@0.2.37, proc-macro-crate@1.3.1, proc-macro-crate@2.0.2, proc-macro-crate@3.5.0, proc-macro-error@1.0.4, proc-macro-error-attr@1.0.4, proc-macro2@1.0.106, psl-types@2.0.11, publicsuffix@2.3.0, quinn@0.11.9, quinn-proto@0.11.14, quinn-udp@0.5.14, quote@1.0.45, rand@0.8.6, rand@0.9.4, rand_chacha@0.3.1, rand_chacha@0.9.0, rand_core@0.6.4, rand_core@0.9.5, rayon@1.12.0, rayon-core@1.13.0, ref-cast@1.0.25, ref-cast-impl@1.0.25, regex@1.12.3, regex-automata@0.4.14, regex-syntax@0.8.10, reqwest@0.12.28, reqwest@0.13.3, reqwest-eventsource@0.6.0, rustc_version@0.4.1, rustls-pki-types@1.14.1, rustls-platform-verifier@0.7.0, rustls-platform-verifier-android@0.1.1, rustversion@1.0.22, scopeguard@1.2.0, security-framework@2.11.1, security-framework@3.7.0, security-framework-sys@2.17.0, semver@1.0.28, serde@1.0.228, serde-untagged@0.1.9, serde_core@1.0.228, serde_derive@1.0.228, serde_derive_internals@0.29.1, serde_json@1.0.149, serde_repr@0.1.20, serde_spanned@0.6.9, serde_spanned@1.1.1, serde_urlencoded@0.7.1, serde_with@3.19.0, serde_with_macros@3.19.0, serialize-to-javascript@0.1.2, serialize-to-javascript-impl@0.1.2, servo_arc@0.4.3, sha1@0.10.6, sha2@0.10.9, shlex@1.3.0, signal-hook-registry@1.4.8, simdutf8@0.1.5, siphasher@1.0.3, smallvec@1.15.1, socket2@0.6.3, softbuffer@0.4.8, stable_deref_trait@1.2.1, string_cache@0.9.0, string_cache_codegen@0.6.1, swift-rs@1.0.7, syn@1.0.109, syn@2.0.117, system-configuration@0.7.0, system-configuration-sys@0.6.0, system-deps@6.2.2, tao-macros@0.1.3, tar@0.4.45, tempfile@3.27.0, tendril@0.5.0, thiserror@1.0.69, thiserror@2.0.18, thiserror-impl@1.0.69, thiserror-impl@2.0.18, time@0.3.47, time-core@0.1.8, time-macros@0.2.27, tokio-rustls@0.25.0, tokio-rustls@0.26.4, toml@0.8.2, toml@0.9.12+spec-1.1.0, toml@1.1.2+spec-1.1.0, toml_datetime@0.6.3, toml_datetime@0.7.5+spec-1.1.0, toml_datetime@1.1.1+spec-1.1.0, toml_edit@0.19.15, toml_edit@0.20.2, toml_edit@0.25.11+spec-1.1.0, toml_parser@1.1.2+spec-1.1.0, toml_writer@1.1.1+spec-1.1.0, tray-icon@0.23.1, tungstenite@0.21.0, tungstenite@0.24.0, typeid@1.0.3, typenum@1.20.0, ucd-trie@0.1.7, unic-char-property@0.9.0, unic-char-range@0.9.0, unic-common@0.9.0, unic-ucd-ident@0.9.0, unic-ucd-version@0.9.0, unicode-segmentation@1.13.2, unicode-xid@0.2.6, url@2.5.8, utf-8@0.7.6, vcpkg@0.2.15, version_check@0.9.5, wasm-bindgen@0.2.120, wasm-bindgen-futures@0.4.70, wasm-bindgen-macro@0.2.120, wasm-bindgen-macro-support@0.2.120, wasm-bindgen-shared@0.2.120, wasm-streams@0.4.2, wasm-streams@0.5.0, web-sys@0.3.97, web-time@1.1.0, web_atoms@0.2.4, winapi@0.3.9, winapi-i686-pc-windows-gnu@0.4.0, winapi-x86_64-pc-windows-gnu@0.4.0, windows@0.61.3, windows-collections@0.2.0, windows-core@0.61.2, windows-core@0.62.2, windows-future@0.2.1, windows-implement@0.60.2, windows-interface@0.59.3, windows-link@0.1.3, windows-link@0.2.1, windows-numerics@0.2.0, windows-registry@0.6.1, windows-result@0.3.4, windows-result@0.4.1, windows-strings@0.4.2, windows-strings@0.5.1, windows-sys@0.45.0, windows-sys@0.52.0, windows-sys@0.59.0, windows-sys@0.60.2, windows-sys@0.61.2, windows-targets@0.42.2, windows-targets@0.52.6, windows-targets@0.53.5, windows-threading@0.1.0, windows-version@0.1.7, windows_aarch64_gnullvm@0.42.2, windows_aarch64_gnullvm@0.52.6, windows_aarch64_gnullvm@0.53.1, windows_aarch64_msvc@0.42.2, windows_aarch64_msvc@0.52.6, windows_aarch64_msvc@0.53.1, windows_i686_gnu@0.42.2, windows_i686_gnu@0.52.6, windows_i686_gnu@0.53.1, windows_i686_gnullvm@0.52.6, windows_i686_gnullvm@0.53.1, windows_i686_msvc@0.42.2, windows_i686_msvc@0.52.6, windows_i686_msvc@0.53.1, windows_x86_64_gnu@0.42.2, windows_x86_64_gnu@0.52.6, windows_x86_64_gnu@0.53.1, windows_x86_64_gnullvm@0.42.2, windows_x86_64_gnullvm@0.52.6, windows_x86_64_gnullvm@0.53.1, windows_x86_64_msvc@0.42.2, windows_x86_64_msvc@0.52.6, windows_x86_64_msvc@0.53.1, xattr@1.6.1

## Apache-2.0 (67)

> Licensed under the Apache License, Version 2.0. You may obtain a copy at
http://www.apache.org/licenses/LICENSE-2.0. Distributed on an "AS IS" BASIS,
WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND.

@chevrotain/cst-dts-gen@11.0.3, @chevrotain/gast@11.0.3, @chevrotain/regexp-to-ast@11.0.3, @chevrotain/types@11.0.3, @chevrotain/utils@11.0.3, @firebase/ai@2.11.1, @firebase/analytics@0.10.21, @firebase/analytics-compat@0.2.27, @firebase/analytics-types@0.8.3, @firebase/app@0.14.11, @firebase/app-check@0.11.2, @firebase/app-check-compat@0.4.2, @firebase/app-check-interop-types@0.3.3, @firebase/app-check-types@0.5.3, @firebase/app-compat@0.5.11, @firebase/app-types@0.9.4, @firebase/auth@1.13.0, @firebase/auth-compat@0.6.5, @firebase/auth-interop-types@0.2.4, @firebase/auth-types@0.13.0, @firebase/component@0.7.2, @firebase/data-connect@0.6.0, @firebase/database@1.1.2, @firebase/database-compat@2.1.3, @firebase/database-types@1.0.19, @firebase/firestore@4.14.0, @firebase/firestore-compat@0.4.8, @firebase/firestore-types@3.0.3, @firebase/functions@0.13.3, @firebase/functions-compat@0.4.3, @firebase/functions-types@0.6.3, @firebase/installations@0.6.21, @firebase/installations-compat@0.2.21, @firebase/installations-types@0.5.3, @firebase/logger@0.5.0, @firebase/messaging@0.12.25, @firebase/messaging-compat@0.2.25, @firebase/messaging-interop-types@0.2.3, @firebase/performance@0.7.11, @firebase/performance-compat@0.2.24, @firebase/performance-types@0.2.3, @firebase/remote-config@0.8.2, @firebase/remote-config-compat@0.2.23, @firebase/remote-config-types@0.5.0, @firebase/storage@0.14.2, @firebase/storage-compat@0.4.2, @firebase/storage-types@0.8.3, @firebase/util@1.15.0, @firebase/webchannel-wrapper@1.0.5, @grpc/grpc-js@1.9.15, @grpc/proto-loader@0.7.15, browser-fs-access@0.29.1, chevrotain@11.0.3, crc-32@0.3.0, detect-libc@2.1.2, faye-websocket@0.11.4, firebase@12.12.1, long@5.3.2, openssl@0.10.79, pwacompat@2.0.17, rumqttc@0.24.0, similar@2.7.0, sync_wrapper@1.0.2, tao@0.35.0, web-vitals@4.2.4, websocket-driver@0.7.4, websocket-extensions@0.1.4

## Apache-2.0 OR MIT (64)

@tauri-apps/api@2.11.0, async-channel@2.5.0, async-executor@1.14.0, async-io@2.6.0, async-lock@3.4.2, async-process@2.5.0, async-signal@0.2.14, async-task@4.7.1, atomic-waker@1.1.2, autocfg@1.5.0, bit-set@0.8.0, bit-vec@0.8.0, blocking@1.6.2, cargo_toml@0.22.3, cesu8@1.1.0, concurrent-queue@2.5.0, ctor@0.8.0, ctor-proc-macro@0.0.7, dbus@0.9.11, dtor@0.3.0, dtor-proc-macro@0.0.6, equivalent@1.0.2, event-listener@5.4.1, event-listener-strategy@0.5.4, fastrand@2.4.1, flume@0.11.1, fnv@1.0.7, futures-lite@2.6.1, halfbrown@0.2.5, idna_adapter@1.2.2, indexmap@1.9.3, indexmap@2.14.0, libappindicator@0.9.0, libappindicator-sys@0.9.0, libdbus-sys@0.2.7, muda@0.19.1, parking@2.2.1, pin-project-lite@0.2.17, polling@3.11.0, rustc-hash@2.1.2, signal-hook@0.3.18, simd-json@0.14.3, simd_cesu8@1.1.1, tauri@2.11.0, tauri-build@2.6.0, tauri-codegen@2.6.0, tauri-macros@2.6.0, tauri-plugin@2.6.0, tauri-plugin-dialog@2.7.1, tauri-plugin-fs@2.5.1, tauri-plugin-http@2.5.9, tauri-plugin-opener@2.5.4, tauri-plugin-process@2.3.1, tauri-plugin-shell@2.3.5, tauri-plugin-updater@2.10.1, tauri-runtime@2.11.0, tauri-runtime-wry@2.11.0, tauri-utils@2.9.0, utf8_iter@1.0.4, uuid@1.23.1, value-trait@0.10.1, window-vibrancy@0.6.0, wry@0.55.0, zeroize@1.8.2

## ISC (50)

> Permission to use, copy, modify, and/or distribute this software for any
purpose with or without fee is hereby granted, provided the above copyright
notice and this permission notice appear in all copies. THE SOFTWARE IS
PROVIDED "AS IS".

anymatch@3.1.3, cliui@8.0.1, d3@7.9.0, d3-array@3.2.4, d3-axis@3.0.0, d3-brush@3.0.0, d3-chord@3.0.1, d3-color@3.1.0, d3-contour@4.0.2, d3-delaunay@6.0.4, d3-dispatch@3.0.1, d3-drag@3.0.0, d3-dsv@3.0.1, d3-fetch@3.0.1, d3-force@3.0.0, d3-format@3.1.2, d3-geo@3.1.1, d3-hierarchy@3.1.2, d3-interpolate@3.0.1, d3-path@3.1.0, d3-polygon@3.0.1, d3-quadtree@3.0.1, d3-random@3.0.1, d3-scale@4.0.2, d3-scale-chromatic@3.1.0, d3-selection@3.0.0, d3-shape@3.2.0, d3-time@3.1.0, d3-time-format@4.1.0, d3-timer@3.0.1, d3-transition@3.0.1, d3-zoom@3.0.0, delaunator@5.1.0, get-caller-file@2.0.5, glob-parent@5.1.2, graceful-fs@4.2.11, idb@7.1.1, inherits@2.0.4, internmap@1.0.1, isexe@2.0.0, libloading@0.7.4, lucide-react@1.14.0, picocolors@1.1.1, rustls-webpki@0.102.8, rustls-webpki@0.103.13, simple_asn1@0.6.4, untrusted@0.9.0, which@2.0.2, y18n@5.0.8, yargs-parser@21.1.1

## BSD-3-Clause (22)

> Redistribution and use in source and binary forms, with or without
modification, are permitted provided the copyright notice, conditions list,
and disclaimer are retained, and the project/contributor names are not used
to endorse derived products without permission.

@protobufjs/aspromise@1.1.2, @protobufjs/base64@1.1.2, @protobufjs/codegen@2.0.5, @protobufjs/eventemitter@1.1.0, @protobufjs/fetch@1.1.0, @protobufjs/float@1.0.2, @protobufjs/inquire@1.1.1, @protobufjs/path@1.1.2, @protobufjs/pool@1.1.0, @protobufjs/utf8@1.1.1, alloc-no-stdlib@2.0.4, alloc-stdlib@0.2.2, d3-array@2.12.1, d3-ease@3.0.1, d3-path@1.0.9, d3-sankey@0.12.3, d3-shape@1.3.7, instant@0.1.13, protobufjs@7.5.6, rw@1.3.3, source-map-js@1.2.1, subtle@2.6.1

## Zlib OR Apache-2.0 OR MIT (18)

bytemuck@1.25.0, dispatch2@0.3.1, objc2-app-kit@0.3.2, objc2-cloud-kit@0.3.2, objc2-core-data@0.3.2, objc2-core-foundation@0.3.2, objc2-core-graphics@0.3.2, objc2-core-image@0.3.2, objc2-core-location@0.3.2, objc2-core-text@0.3.2, objc2-exception-helper@0.1.1, objc2-io-surface@0.3.2, objc2-osa-kit@0.3.2, objc2-quartz-core@0.3.2, objc2-ui-kit@0.3.2, objc2-user-notifications@0.3.2, objc2-web-kit@0.3.2, tinyvec@1.11.0

## Unicode-3.0 (18)

icu_collections@2.2.0, icu_locale_core@2.2.0, icu_normalizer@2.2.0, icu_normalizer_data@2.2.0, icu_properties@2.2.0, icu_properties_data@2.2.0, icu_provider@2.2.0, litemap@0.8.2, potential_utf@0.1.5, tinystr@0.8.3, writeable@0.6.3, yoke@0.8.2, yoke-derive@0.8.2, zerofrom@0.1.7, zerofrom-derive@0.1.7, zerotrie@0.2.4, zerovec@0.11.6, zerovec-derive@0.11.3

## Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT (15)

linux-raw-sys@0.12.1, rustix@1.1.4, wasi@0.11.1+wasi-snapshot-preview1, wasip2@1.0.3+wasi-0.2.9, wasip3@0.4.0+wasi-0.3.0-rc-2026-01-06, wasm-encoder@0.244.0, wasm-metadata@0.244.0, wasmparser@0.244.0, wit-bindgen@0.51.0, wit-bindgen@0.57.1, wit-bindgen-core@0.51.0, wit-bindgen-rust@0.51.0, wit-bindgen-rust-macro@0.51.0, wit-component@0.244.0, wit-parser@0.244.0

## MPL-2.0 (7)

> Licensed under the Mozilla Public License 2.0. Source for this component
(unmodified by Kite) is available at its upstream repository; MPL-2.0 is a
file-level copyleft license and does not extend to code that merely links
against or depends on it.

cssparser@0.36.0, cssparser-macros@0.6.1, dtoa-short@0.3.5, lightningcss@1.32.0, lightningcss-darwin-arm64@1.32.0, option-ext@0.2.0, selectors@0.36.1

## Unlicense OR MIT (6)

aho-corasick@1.1.4, byteorder@1.5.0, memchr@2.8.0, same-file@1.0.6, walkdir@2.5.0, winapi-util@0.1.11

## Apache-2.0 OR ISC OR MIT (6)

hyper-rustls@0.27.9, rustls@0.22.4, rustls@0.23.40, rustls-native-certs@0.7.3, rustls-native-certs@0.8.3, rustls-pemfile@2.2.0

## Unlicense (4)

> This software is released into the public domain. No restrictions.

async_io_stream@0.3.3, pharos@0.5.3, robust-predicates@3.0.3, ws_stream_tungstenite@0.13.0

## Zlib (3)

adler32@1.2.0, foldhash@0.1.5, foldhash@0.2.0

## MIT OR Apache-2.0 OR Zlib (3)

lru-slab@0.1.2, raw-window-handle@0.6.2, tinyvec_macros@0.1.1

## CDLA-Permissive-2.0 (3)

webpki-root-certs@1.0.7, webpki-roots@0.26.11, webpki-roots@1.0.7

## BSD-3-Clause OR MIT OR Apache-2.0 (2)

num_enum@0.7.6, num_enum_derive@0.7.6

## MIT OR Apache-2.0 OR LGPL-2.1-or-later (2)

r-efi@5.3.0, r-efi@6.0.0

## BSD-2-Clause OR Apache-2.0 OR MIT (2)

zerocopy@0.8.48, zerocopy-derive@0.8.48

## 0BSD OR MIT OR Apache-2.0 (1)

adler2@2.0.1

## BSD-3-Clause AND MIT (1)

brotli@8.0.2

## BSD-3-Clause OR MIT (1)

brotli-decompressor@5.0.0

## Apache-2.0 AND MIT (1)

dpi@0.1.2

## CC0-1.0 OR MIT-0 OR Apache-2.0 (1)

dunce@1.0.5

## Apache-2.0 OR MIT AND BSD-3-Clause (1)

encoding_rs@0.8.35

## MIT OR Zlib OR Apache-2.0 (1)

miniz_oxide@0.8.9

## Apache-2.0 AND ISC (1)

ring@0.17.14

## Apache-2.0 OR BSL-1.0 (1)

ryu@1.0.23

## Apache-2.0 WITH LLVM-exception (1)

target-lexicon@0.12.16

## MIT OR Apache-2.0 AND Unicode-3.0 (1)

unicode-ident@1.0.24

## MPL-2.0 OR Apache-2.0 (1)

dompurify@3.4.16

## CC0-1.0 (1)

> Dedicated to the public domain via Creative Commons CC0 1.0.

fractional-indexing@3.2.0

## Unknown (1)

khroma@2.1.0

## MIT AND Zlib (1)

pako@2.0.3

## 0BSD (1)

> Permission to use, copy, modify, and/or distribute this software for any
purpose with or without fee is hereby granted.

tslib@2.8.1

---

## Bundled applications

### Kite Code — a fork of Lapce

`Kite Code.app`, bundled inside Kite, is derived from Lapce 0.4.6
(https://github.com/lapce/lapce), Copyright the Lapce contributors, licensed
under the Apache License, Version 2.0. The full license text and the fork's
source are in `library/editor/LICENSE` and `library/editor/`.

Kite Code also bundles the Codicons icon set (CC-BY-4.0, Microsoft) and
tree-sitter grammars, each under its own upstream license.
