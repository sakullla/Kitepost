# 第三方依赖与许可证（THIRD_PARTY）

本文件由 `node scripts/third-party.mjs` 根据 `Cargo.lock`（`cargo metadata --locked`）与 `package-lock.json` 生成。

Kitepost 本仓库代码按 GNU GPL v3（SPDX：`GPL-3.0-only`）发布；下方第三方组件分别保留其各自许可证。分发桌面端或 CLI 二进制、安装包或源码时，请同时遵守各第三方许可证的署名、许可证副本与再分发要求。各组件完整许可证文本位于对应 crate 源码包或 `node_modules/<package>/` 目录中。

## Rust 依赖（483 个第三方 crate）

工作区自有 crate 不计入第三方列表：`kitepost-app` 0.1.0、`kitepost-cli` 0.1.0、`kitepost-core` 0.1.0。列表覆盖 `Cargo.lock` 中解析到的全部第三方依赖（含平台相关、构建期与测试依赖）。

| Crate | 版本 | 许可证 |
| --- | --- | --- |
| adler2 | 2.0.1 | 0BSD OR MIT OR Apache-2.0 |
| adler32furious | 0.1.2 | MIT OR Apache-2.0 |
| aead | 0.5.2 | MIT OR Apache-2.0 |
| aes | 0.8.4 | MIT OR Apache-2.0 |
| aes-gcm | 0.10.3 | Apache-2.0 OR MIT |
| aho-corasick | 1.1.5 | Unlicense OR MIT |
| alloc-no-stdlib | 3.0.0 | BSD-3-Clause |
| alloc-stdlib | 0.3.0 | BSD-3-Clause |
| allocator-api2 | 0.2.22 | MIT OR Apache-2.0 |
| anyhow | 1.0.105 | MIT OR Apache-2.0 |
| argon2 | 0.5.3 | MIT OR Apache-2.0 |
| arraydeque | 0.5.1 | MIT/Apache-2.0 |
| asn1-rs | 0.7.2 | MIT OR Apache-2.0 |
| asn1-rs-derive | 0.6.0 | MIT OR Apache-2.0 |
| asn1-rs-impl | 0.2.0 | MIT/Apache-2.0 |
| async-channel | 2.5.0 | Apache-2.0 OR MIT |
| atk | 0.19.0 | MIT |
| atk-sys | 0.19.0 | MIT |
| atomic-waker | 1.1.2 | Apache-2.0 OR MIT |
| autocfg | 1.5.2 | Apache-2.0 OR MIT |
| aws-lc-rs | 1.20.0 | ISC AND (Apache-2.0 OR ISC) |
| aws-lc-sys | 0.48.0 | ISC AND (Apache-2.0 OR ISC) AND Apache-2.0 AND MIT AND BSD-3-Clause AND (Apache-2.0 OR ISC OR MIT) AND (Apache-2.0 OR ISC OR MIT-0) |
| axum | 0.8.9 | MIT |
| axum-core | 0.5.6 | MIT |
| base64 | 0.21.7 | MIT OR Apache-2.0 |
| base64 | 0.22.1 | MIT OR Apache-2.0 |
| base64 | 0.23.1 | MIT OR Apache-2.0 |
| base64ct | 1.8.3 | Apache-2.0 OR MIT |
| bit-set | 0.11.1 | Apache-2.0 OR MIT |
| bit-vec | 0.10.2 | Apache-2.0 OR MIT |
| bit-vec | 0.9.1 | Apache-2.0 OR MIT |
| bitflags | 2.13.4 | MIT OR Apache-2.0 |
| blake2 | 0.10.6 | MIT OR Apache-2.0 |
| block-buffer | 0.10.4 | MIT OR Apache-2.0 |
| block-buffer | 0.12.3 | MIT OR Apache-2.0 |
| block2 | 0.6.2 | MIT |
| brotli | 9.1.6 | BSD-3-Clause AND MIT |
| brotli-decompressor | 6.4.2 | BSD-3-Clause/MIT |
| bumpalo | 3.20.4 | MIT OR Apache-2.0 |
| byteorder | 1.5.1 | Unlicense OR MIT |
| bytes | 1.12.2 | MIT |
| cairo-rs | 0.22.11 | MIT |
| cairo-sys-rs | 0.22.9 | MIT |
| camino | 1.2.6 | MIT OR Apache-2.0 |
| cargo_metadata | 0.23.1 | MIT |
| cargo_toml | 1.0.1 | Apache-2.0 OR MIT |
| cargo-platform | 0.3.5 | MIT OR Apache-2.0 |
| cc | 1.16.0 | MIT OR Apache-2.0 |
| cesu8 | 1.1.0 | Apache-2.0/MIT |
| cfb | 0.14.0 | MIT |
| cfg_aliases | 0.2.2 | MIT |
| cfg-expr | 0.20.11 | MIT OR Apache-2.0 |
| cfg-if | 1.0.5 | MIT OR Apache-2.0 |
| chacha20 | 0.10.2 | MIT OR Apache-2.0 |
| cipher | 0.4.4 | MIT OR Apache-2.0 |
| cmake | 0.1.58 | MIT OR Apache-2.0 |
| combine | 4.6.10 | MIT |
| concurrent-queue | 2.5.0 | Apache-2.0 OR MIT |
| const-oid | 0.10.3 | Apache-2.0 OR MIT |
| cookie | 0.18.4 | MIT OR Apache-2.0 |
| cpufeatures | 0.2.17 | MIT OR Apache-2.0 |
| cpufeatures | 0.3.2 | MIT OR Apache-2.0 |
| crc32fast | 1.5.6 | MIT OR Apache-2.0 |
| crossbeam-channel | 0.5.17 | MIT OR Apache-2.0 |
| crossbeam-utils | 0.8.23 | MIT OR Apache-2.0 |
| crypto-common | 0.1.7 | MIT OR Apache-2.0 |
| crypto-common | 0.2.2 | MIT OR Apache-2.0 |
| cssparser | 0.38.0 | MPL-2.0 |
| cssparser-macros | 0.7.1 | MPL-2.0 |
| ctor | 1.0.15 | Apache-2.0 OR MIT |
| ctr | 0.9.2 | MIT OR Apache-2.0 |
| darling | 0.24.1 | MIT |
| darling_core | 0.24.1 | MIT |
| darling_macro | 0.24.1 | MIT |
| data-encoding | 2.12.0 | MIT |
| dbus | 0.9.12 | Apache-2.0/MIT |
| der-parser | 10.0.0 | MIT OR Apache-2.0 |
| deranged | 0.5.9 | MIT OR Apache-2.0 |
| derive_more | 2.1.1 | MIT |
| derive_more-impl | 2.1.1 | MIT |
| digest | 0.10.7 | MIT OR Apache-2.0 |
| digest | 0.11.3 | MIT OR Apache-2.0 |
| dirs | 7.0.0 | MIT OR Apache-2.0 |
| dirs-sys | 0.5.0 | MIT OR Apache-2.0 |
| dispatch2 | 0.3.1 | Zlib OR Apache-2.0 OR MIT |
| displaydoc | 0.2.7 | MIT OR Apache-2.0 |
| dlopen2 | 0.8.2 | MIT |
| dlopen2_derive | 0.4.3 | MIT |
| dom_query | 0.30.1 | MIT |
| dpi | 0.1.2 | Apache-2.0 AND MIT |
| dtoa | 1.0.11 | MIT OR Apache-2.0 |
| dtoa-short | 0.3.5 | MPL-2.0 |
| dunce | 1.0.5 | CC0-1.0 OR MIT-0 OR Apache-2.0 |
| dyn-clone | 1.0.20 | MIT OR Apache-2.0 |
| embed_plist | 1.2.2 | MIT OR Apache-2.0 |
| embed-resource | 3.0.12 | MIT |
| equivalent | 1.0.3 | Apache-2.0 OR MIT |
| erased-serde | 0.4.12 | MIT OR Apache-2.0 |
| errno | 0.3.15 | MIT OR Apache-2.0 |
| event-listener | 5.4.2 | Apache-2.0 OR MIT |
| event-listener-strategy | 0.5.4 | Apache-2.0 OR MIT |
| fastrand | 2.5.0 | Apache-2.0 OR MIT |
| fdeflate | 0.3.7 | MIT OR Apache-2.0 |
| field-offset | 0.3.8 | MIT OR Apache-2.0 |
| find-msvc-tools | 0.1.18 | MIT OR Apache-2.0 |
| flate2 | 1.2.0 | MIT OR Apache-2.0 |
| fnv | 1.0.7 | Apache-2.0 / MIT |
| foldhash | 0.2.0 | Zlib |
| form_urlencoded | 1.2.3 | MIT OR Apache-2.0 |
| futures-channel | 0.3.34 | MIT OR Apache-2.0 |
| futures-core | 0.3.34 | MIT OR Apache-2.0 |
| futures-executor | 0.3.34 | MIT OR Apache-2.0 |
| futures-io | 0.3.34 | MIT OR Apache-2.0 |
| futures-macro | 0.3.34 | MIT OR Apache-2.0 |
| futures-sink | 0.3.34 | MIT OR Apache-2.0 |
| futures-task | 0.3.34 | MIT OR Apache-2.0 |
| futures-util | 0.3.34 | MIT OR Apache-2.0 |
| gdk | 0.19.0 | MIT |
| gdk-pixbuf | 0.22.11 | MIT |
| gdk-pixbuf-sys | 0.22.9 | MIT |
| gdk-sys | 0.19.0 | MIT |
| gdkwayland-sys | 0.19.0 | MIT |
| gdkx11 | 0.19.0 | MIT |
| gdkx11-sys | 0.19.0 | MIT |
| generic-array | 0.14.7 | MIT |
| getrandom | 0.2.17 | MIT OR Apache-2.0 |
| getrandom | 0.3.4 | MIT OR Apache-2.0 |
| getrandom | 0.4.4 | MIT OR Apache-2.0 |
| ghash | 0.5.1 | Apache-2.0 OR MIT |
| gio | 0.22.11 | MIT |
| gio-sys | 0.22.11 | MIT |
| glib | 0.22.11 | MIT |
| glib-macros | 0.22.11 | MIT |
| glib-sys | 0.22.11 | MIT |
| glob | 0.3.4 | MIT OR Apache-2.0 |
| gobject-sys | 0.22.9 | MIT |
| gtk | 0.19.0 | MIT |
| gtk-sys | 0.19.0 | MIT |
| gtk3-macros | 0.19.0 | MIT |
| hashbrown | 0.12.3 | MIT OR Apache-2.0 |
| hashbrown | 0.17.2 | MIT OR Apache-2.0 |
| hashlink | 0.12.3 | MIT OR Apache-2.0 |
| heck | 0.5.0 | MIT OR Apache-2.0 |
| html5ever | 0.40.1 | MIT OR Apache-2.0 |
| http | 1.6.0 | MIT OR Apache-2.0 |
| http-body | 1.1.0 | MIT |
| http-body-util | 0.1.5 | MIT |
| httparse | 1.10.1 | MIT OR Apache-2.0 |
| httpdate | 1.0.4 | MIT OR Apache-2.0 |
| hybrid-array | 0.4.16 | MIT OR Apache-2.0 |
| hyper | 1.13.1 | MIT |
| hyper-rustls | 0.27.11 | Apache-2.0 OR ISC OR MIT |
| hyper-util | 0.1.23 | MIT |
| ico | 0.6.0 | MIT |
| icu_collections | 2.4.0 | Unicode-3.0 |
| icu_locale_core | 2.4.0 | Unicode-3.0 |
| icu_normalizer | 2.4.0 | Unicode-3.0 |
| icu_normalizer_data | 2.4.0 | Unicode-3.0 |
| icu_properties | 2.4.0 | Unicode-3.0 |
| icu_properties_data | 2.4.0 | Unicode-3.0 |
| icu_provider | 2.4.0 | Unicode-3.0 |
| ident_case | 1.0.1 | MIT/Apache-2.0 |
| idna | 1.1.0 | MIT OR Apache-2.0 |
| idna_adapter | 1.2.2 | Apache-2.0 OR MIT |
| indexmap | 1.9.3 | Apache-2.0 OR MIT |
| indexmap | 2.15.0 | Apache-2.0 OR MIT |
| infer | 0.22.0 | MIT |
| inout | 0.1.4 | MIT OR Apache-2.0 |
| ipnet | 2.12.3 | MIT OR Apache-2.0 |
| itoa | 1.0.19 | MIT OR Apache-2.0 |
| javascriptcore-rs | 2.1.0 | MIT |
| javascriptcore-rs-sys | 2.1.0 | MIT |
| jni | 0.21.1 | MIT/Apache-2.0 |
| jni-sys | 0.3.1 | MIT OR Apache-2.0 |
| jni-sys | 0.4.1 | MIT OR Apache-2.0 |
| jni-sys-macros | 0.4.1 | MIT OR Apache-2.0 |
| jobserver | 0.1.36 | MIT OR Apache-2.0 |
| js-sys | 0.3.109 | MIT OR Apache-2.0 |
| json-patch | 5.0.0 | MIT/Apache-2.0 |
| jsonptr | 0.8.2 | MIT OR Apache-2.0 |
| keyboard-types | 0.8.3 | MIT OR Apache-2.0 |
| lazy_static | 1.5.1 | MIT OR Apache-2.0 |
| libappindicator | 0.10.0 | Apache-2.0 OR MIT |
| libappindicator-sys | 0.10.0 | Apache-2.0 OR MIT |
| libc | 0.2.192 | MIT OR Apache-2.0 |
| libdbus-sys | 0.2.7 | Apache-2.0/MIT |
| libloading | 0.9.1 | ISC |
| libredox | 0.1.25 | MIT |
| link-section | 0.19.5 | Apache-2.0 OR MIT |
| linux-raw-sys | 0.12.1 | Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT |
| litemap | 0.8.3 | Unicode-3.0 |
| lock_api | 0.4.14 | MIT OR Apache-2.0 |
| log | 0.4.35 | MIT OR Apache-2.0 |
| lru-slab | 0.1.3 | MIT OR Apache-2.0 OR Zlib |
| markup5ever | 0.40.0 | MIT OR Apache-2.0 |
| matchit | 0.8.4 | MIT AND BSD-3-Clause |
| memchr | 2.8.4 | Unlicense OR MIT |
| memoffset | 0.9.1 | MIT |
| mime | 0.3.18 | MIT OR Apache-2.0 |
| mime_guess | 2.0.5 | MIT |
| minimal-lexical | 0.2.1 | MIT/Apache-2.0 |
| miniz_oxide | 0.8.9 | MIT OR Zlib OR Apache-2.0 |
| miniz_oxide | 0.9.1 | MIT OR Zlib OR Apache-2.0 |
| mio | 1.2.6 | MIT |
| muda | 0.22.3 | Apache-2.0 OR MIT |
| ndk | 0.9.0 | MIT OR Apache-2.0 |
| ndk-context | 0.1.1 | MIT OR Apache-2.0 |
| ndk-sys | 0.6.0+11769913 | MIT OR Apache-2.0 |
| new_debug_unreachable | 1.0.6 | MIT |
| nom | 7.1.3 | MIT |
| num_enum | 0.7.7 | BSD-3-Clause OR MIT OR Apache-2.0 |
| num_enum_derive | 0.7.7 | BSD-3-Clause OR MIT OR Apache-2.0 |
| num-bigint | 0.4.8 | MIT OR Apache-2.0 |
| num-conv | 0.2.2 | MIT OR Apache-2.0 |
| num-integer | 0.1.47 | MIT OR Apache-2.0 |
| num-traits | 0.2.19 | MIT OR Apache-2.0 |
| objc2 | 0.6.5 | MIT |
| objc2-app-kit | 0.3.2 | Zlib OR Apache-2.0 OR MIT |
| objc2-cloud-kit | 0.3.2 | Zlib OR Apache-2.0 OR MIT |
| objc2-core-data | 0.3.2 | Zlib OR Apache-2.0 OR MIT |
| objc2-core-foundation | 0.3.2 | Zlib OR Apache-2.0 OR MIT |
| objc2-core-graphics | 0.3.2 | Zlib OR Apache-2.0 OR MIT |
| objc2-core-image | 0.3.2 | Zlib OR Apache-2.0 OR MIT |
| objc2-core-location | 0.3.2 | Zlib OR Apache-2.0 OR MIT |
| objc2-core-text | 0.3.2 | Zlib OR Apache-2.0 OR MIT |
| objc2-core-video | 0.3.2 | Zlib OR Apache-2.0 OR MIT |
| objc2-encode | 4.1.0 | MIT |
| objc2-exception-helper | 0.1.1 | Zlib OR Apache-2.0 OR MIT |
| objc2-foundation | 0.3.2 | MIT |
| objc2-io-surface | 0.3.2 | Zlib OR Apache-2.0 OR MIT |
| objc2-quartz-core | 0.3.2 | Zlib OR Apache-2.0 OR MIT |
| objc2-ui-kit | 0.3.2 | Zlib OR Apache-2.0 OR MIT |
| objc2-uniform-type-identifiers | 0.3.2 | Zlib OR Apache-2.0 OR MIT |
| objc2-user-notifications | 0.3.2 | Zlib OR Apache-2.0 OR MIT |
| objc2-web-kit | 0.3.2 | Zlib OR Apache-2.0 OR MIT |
| oid-registry | 0.8.1 | MIT OR Apache-2.0 |
| once_cell | 1.21.4 | MIT OR Apache-2.0 |
| opaque-debug | 0.3.1 | MIT OR Apache-2.0 |
| option-ext | 0.2.0 | MPL-2.0 |
| pango | 0.22.9 | MIT |
| pango-sys | 0.22.11 | MIT |
| parking | 2.2.1 | Apache-2.0 OR MIT |
| parking_lot | 0.12.5 | MIT OR Apache-2.0 |
| parking_lot_core | 0.9.12 | MIT OR Apache-2.0 |
| password-hash | 0.5.0 | MIT OR Apache-2.0 |
| pem | 4.0.1 | MIT |
| percent-encoding | 2.3.2 | MIT OR Apache-2.0 |
| phf | 0.14.0 | MIT |
| phf_codegen | 0.14.0 | MIT |
| phf_generator | 0.14.0 | MIT |
| phf_macros | 0.14.0 | MIT |
| phf_shared | 0.14.0 | MIT |
| pin-project-lite | 0.2.19 | Apache-2.0 OR MIT |
| pkg-config | 0.3.34 | MIT OR Apache-2.0 |
| plist | 1.11.1 | MIT |
| png | 0.18.1 | MIT OR Apache-2.0 |
| polyval | 0.6.2 | Apache-2.0 OR MIT |
| potential_utf | 0.1.6 | Unicode-3.0 |
| powerfmt | 0.2.1 | MIT OR Apache-2.0 |
| precomputed-hash | 0.1.1 | MIT |
| proc-macro-crate | 3.5.0 | MIT OR Apache-2.0 |
| proc-macro2 | 1.0.113 | MIT OR Apache-2.0 |
| quick-xml | 0.43.0 | MIT |
| quinn | 0.11.12 | MIT OR Apache-2.0 |
| quinn-proto | 0.11.19 | MIT OR Apache-2.0 |
| quinn-udp | 0.5.16 | MIT OR Apache-2.0 |
| quote | 1.0.47 | MIT OR Apache-2.0 |
| r-efi | 5.3.0 | MIT OR Apache-2.0 OR LGPL-2.1-or-later |
| r-efi | 7.2.0 | MIT OR Apache-2.0 OR LGPL-2.1-or-later |
| rand | 0.10.5 | MIT OR Apache-2.0 |
| rand_core | 0.10.1 | MIT OR Apache-2.0 |
| rand_core | 0.6.4 | MIT OR Apache-2.0 |
| rand_pcg | 0.10.3 | MIT OR Apache-2.0 |
| raw-window-handle | 0.6.2 | MIT OR Apache-2.0 OR Zlib |
| rcgen | 0.14.12 | MIT OR Apache-2.0 |
| redox_syscall | 0.5.18 | MIT |
| redox_users | 0.5.3 | MIT |
| regex | 1.13.2 | MIT OR Apache-2.0 |
| regex-automata | 0.4.19 | MIT OR Apache-2.0 |
| regex-syntax | 0.8.12 | MIT OR Apache-2.0 |
| relative-path | 2.1.0 | MIT OR Apache-2.0 |
| reqwest | 0.12.28 | MIT OR Apache-2.0 |
| reqwest | 0.13.6 | MIT OR Apache-2.0 |
| rfd | 0.18.0 | MIT |
| ring | 0.17.14 | Apache-2.0 AND ISC |
| rquickjs | 0.15.0 | MIT |
| rquickjs-core | 0.15.0 | MIT |
| rquickjs-sys | 0.15.0 | MIT |
| rustc_version | 0.4.1 | MIT OR Apache-2.0 |
| rustc-hash | 2.1.5 | Apache-2.0 OR MIT |
| rusticata-macros | 4.1.0 | MIT/Apache-2.0 |
| rustix | 1.1.7 | Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT |
| rustls | 0.23.49 | Apache-2.0 OR ISC OR MIT |
| rustls-pki-types | 1.16.0 | MIT OR Apache-2.0 |
| rustls-webpki | 0.103.17 | ISC |
| rustversion | 1.0.23 | MIT OR Apache-2.0 |
| ryu | 1.0.23 | Apache-2.0 OR BSL-1.0 |
| same-file | 1.0.6 | Unlicense/MIT |
| schemars | 0.8.22 | MIT |
| schemars_derive | 0.8.22 | MIT |
| scopeguard | 1.2.0 | MIT OR Apache-2.0 |
| selectors | 0.41.0 | MPL-2.0 |
| semver | 1.0.28 | MIT OR Apache-2.0 |
| serde | 1.0.230 | MIT OR Apache-2.0 |
| serde_core | 1.0.230 | MIT OR Apache-2.0 |
| serde_derive | 1.0.230 | MIT OR Apache-2.0 |
| serde_derive_internals | 0.29.1 | MIT OR Apache-2.0 |
| serde_ignored | 0.1.14 | MIT OR Apache-2.0 |
| serde_json | 1.0.158 | MIT OR Apache-2.0 |
| serde_path_to_error | 0.1.20 | MIT OR Apache-2.0 |
| serde_repr | 0.1.21 | MIT OR Apache-2.0 |
| serde_spanned | 1.1.3 | MIT OR Apache-2.0 |
| serde_urlencoded | 0.7.1 | MIT/Apache-2.0 |
| serde_with | 3.25.0 | MIT OR Apache-2.0 |
| serde_with_macros | 3.25.0 | MIT OR Apache-2.0 |
| serde-untagged | 0.1.9 | MIT OR Apache-2.0 |
| serialize-to-javascript | 0.1.2 | MIT OR Apache-2.0 |
| serialize-to-javascript-impl | 0.1.2 | MIT OR Apache-2.0 |
| servo_arc | 0.5.0 | MIT OR Apache-2.0 |
| sha2 | 0.10.9 | MIT OR Apache-2.0 |
| sha2 | 0.11.3 | MIT OR Apache-2.0 |
| shlex | 2.0.1 | MIT OR Apache-2.0 |
| signal-hook-registry | 1.4.9 | MIT OR Apache-2.0 |
| simd-adler32 | 0.3.10 | MIT |
| siphasher | 1.0.6 | MIT OR Apache-2.0 |
| sirocco | 0.4.3 | MIT OR Apache-2.0 |
| slab | 0.4.12 | MIT |
| smallvec | 1.16.7 | MIT OR Apache-2.0 |
| socket2 | 0.6.7 | MIT OR Apache-2.0 |
| soup3 | 0.9.0 | MIT |
| soup3-sys | 0.9.0 | MIT |
| stable_deref_trait | 1.2.1 | MIT OR Apache-2.0 |
| static_vcruntime | 3.0.0 | MIT OR Apache-2.0 OR Zlib |
| string_cache | 0.11.0 | MIT OR Apache-2.0 |
| string_cache_codegen | 0.11.2 | MIT OR Apache-2.0 |
| strsim | 0.11.1 | MIT |
| subtle | 2.6.1 | BSD-3-Clause |
| swift-rs | 1.0.9 | MIT OR Apache-2.0 |
| syn | 2.0.119 | MIT OR Apache-2.0 |
| syn | 3.0.14 | MIT OR Apache-2.0 |
| sync_wrapper | 1.0.3 | Apache-2.0 |
| synstructure | 0.13.2 | MIT |
| synstructure | 0.14.0 | MIT |
| system-deps | 7.0.8 | MIT OR Apache-2.0 |
| system-deps | 9.0.1 | MIT OR Apache-2.0 |
| tao | 0.38.1 | Apache-2.0 |
| tao-macros | 0.1.4 | MIT OR Apache-2.0 |
| target-lexicon | 0.13.5 | Apache-2.0 WITH LLVM-exception |
| tauri | 2.13.1 | Apache-2.0 OR MIT |
| tauri-build | 2.8.1 | Apache-2.0 OR MIT |
| tauri-codegen | 2.8.1 | Apache-2.0 OR MIT |
| tauri-macros | 2.8.1 | Apache-2.0 OR MIT |
| tauri-plugin | 2.8.1 | Apache-2.0 OR MIT |
| tauri-plugin-dialog | 2.9.0 | Apache-2.0 OR MIT |
| tauri-plugin-fs | 2.8.0 | Apache-2.0 OR MIT |
| tauri-runtime | 2.13.1 | Apache-2.0 OR MIT |
| tauri-runtime-wry | 2.14.0 | Apache-2.0 OR MIT |
| tauri-utils | 2.11.1 | Apache-2.0 OR MIT |
| tauri-winres | 0.3.7 | MIT |
| tempfile | 3.27.0 | MIT OR Apache-2.0 |
| tendril | 0.5.1 | MIT OR Apache-2.0 |
| thiserror | 1.0.69 | MIT OR Apache-2.0 |
| thiserror | 2.0.28 | MIT OR Apache-2.0 |
| thiserror-impl | 1.0.69 | MIT OR Apache-2.0 |
| thiserror-impl | 2.0.28 | MIT OR Apache-2.0 |
| time | 0.3.55 | MIT OR Apache-2.0 |
| time-core | 0.1.9 | MIT OR Apache-2.0 |
| time-macros | 0.2.32 | MIT OR Apache-2.0 |
| tinystr | 0.8.5 | Unicode-3.0 |
| tinyvec | 1.13.3 | Zlib OR Apache-2.0 OR MIT |
| tokio | 1.55.1 | MIT |
| tokio-macros | 2.7.2 | MIT |
| tokio-rustls | 0.26.6 | MIT OR Apache-2.0 |
| tokio-util | 0.7.20 | MIT |
| toml | 1.2.3+spec-1.1.0 | MIT OR Apache-2.0 |
| toml_datetime | 1.1.3+spec-1.1.0 | MIT OR Apache-2.0 |
| toml_edit | 0.25.22+spec-1.1.0 | MIT OR Apache-2.0 |
| toml_parser | 1.1.7+spec-1.1.0 | MIT OR Apache-2.0 |
| toml_writer | 1.2.0+spec-1.1.0 | MIT OR Apache-2.0 |
| tower | 0.5.3 | MIT |
| tower-http | 0.6.11 | MIT |
| tower-http | 0.7.1 | MIT |
| tower-layer | 0.3.3 | MIT |
| tower-service | 0.3.3 | MIT |
| tracing | 0.1.45 | MIT |
| tracing-core | 0.1.37 | MIT |
| tray-icon | 0.27.0 | MIT OR Apache-2.0 |
| try-lock | 0.2.5 | MIT |
| typeid | 1.0.3 | MIT OR Apache-2.0 |
| typenum | 1.20.1 | MIT OR Apache-2.0 |
| unicase | 2.10.0 | MIT OR Apache-2.0 |
| unicode-ident | 1.0.27 | (MIT OR Apache-2.0) AND Unicode-3.0 |
| unicode-segmentation | 1.14.0 | MIT OR Apache-2.0 |
| universal-hash | 0.5.1 | MIT OR Apache-2.0 |
| untrusted | 0.9.0 | ISC |
| url | 2.5.9 | MIT OR Apache-2.0 |
| urlpattern | 0.6.0 | MIT |
| utf_types | 1.0.0 | Apache-2.0 OR MIT |
| utf8_iter | 1.1.0 | Apache-2.0 OR MIT |
| uuid | 1.30.1 | Apache-2.0 OR MIT |
| version_check | 0.9.5 | MIT/Apache-2.0 |
| version-compare | 0.2.2 | MIT |
| vswhom | 0.1.0 | MIT |
| vswhom-sys | 0.1.3 | MIT |
| walkdir | 2.5.1 | Unlicense/MIT |
| want | 0.3.2 | MIT |
| wasi | 0.11.1+wasi-snapshot-preview1 | Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT |
| wasip2 | 1.0.4+wasi-0.2.12 | Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT |
| wasm-bindgen | 0.2.132 | MIT OR Apache-2.0 |
| wasm-bindgen-futures | 0.4.82 | MIT OR Apache-2.0 |
| wasm-bindgen-macro | 0.2.132 | MIT OR Apache-2.0 |
| wasm-bindgen-macro-support | 0.2.132 | MIT OR Apache-2.0 |
| wasm-bindgen-shared | 0.2.132 | MIT OR Apache-2.0 |
| wasm-streams | 0.4.2 | MIT OR Apache-2.0 |
| wasm-streams | 0.5.0 | MIT OR Apache-2.0 |
| web_atoms | 0.3.0 | MIT OR Apache-2.0 |
| web-sys | 0.3.109 | MIT OR Apache-2.0 |
| web-time | 1.1.0 | MIT OR Apache-2.0 |
| webkit2gtk | 3.1.0 | MIT |
| webkit2gtk-sys | 3.1.0 | MIT |
| webpki-roots | 1.0.12 | CDLA-Permissive-2.0 |
| webview2-com | 0.39.1 | MIT |
| webview2-com-macros | 0.8.1 | MIT |
| webview2-com-sys | 0.39.1 | MIT |
| winapi | 0.3.9 | MIT/Apache-2.0 |
| winapi-i686-pc-windows-gnu | 0.4.0 | MIT/Apache-2.0 |
| winapi-util | 0.1.11 | Unlicense OR MIT |
| winapi-x86_64-pc-windows-gnu | 0.4.0 | MIT/Apache-2.0 |
| window-vibrancy | 0.8.1 | Apache-2.0 OR MIT |
| windows | 0.62.2 | MIT OR Apache-2.0 |
| windows_aarch64_gnullvm | 0.42.2 | MIT OR Apache-2.0 |
| windows_aarch64_gnullvm | 0.52.6 | MIT OR Apache-2.0 |
| windows_aarch64_msvc | 0.42.2 | MIT OR Apache-2.0 |
| windows_aarch64_msvc | 0.52.6 | MIT OR Apache-2.0 |
| windows_i686_gnu | 0.42.2 | MIT OR Apache-2.0 |
| windows_i686_gnu | 0.52.6 | MIT OR Apache-2.0 |
| windows_i686_gnullvm | 0.52.6 | MIT OR Apache-2.0 |
| windows_i686_msvc | 0.42.2 | MIT OR Apache-2.0 |
| windows_i686_msvc | 0.52.6 | MIT OR Apache-2.0 |
| windows_x86_64_gnu | 0.42.2 | MIT OR Apache-2.0 |
| windows_x86_64_gnu | 0.52.6 | MIT OR Apache-2.0 |
| windows_x86_64_gnullvm | 0.42.2 | MIT OR Apache-2.0 |
| windows_x86_64_gnullvm | 0.52.6 | MIT OR Apache-2.0 |
| windows_x86_64_msvc | 0.42.2 | MIT OR Apache-2.0 |
| windows_x86_64_msvc | 0.52.6 | MIT OR Apache-2.0 |
| windows-collections | 0.3.2 | MIT OR Apache-2.0 |
| windows-core | 0.62.2 | MIT OR Apache-2.0 |
| windows-future | 0.3.2 | MIT OR Apache-2.0 |
| windows-implement | 0.60.2 | MIT OR Apache-2.0 |
| windows-interface | 0.59.3 | MIT OR Apache-2.0 |
| windows-link | 0.101.0 | MIT OR Apache-2.0 |
| windows-link | 0.2.1 | MIT OR Apache-2.0 |
| windows-numerics | 0.3.1 | MIT OR Apache-2.0 |
| windows-result | 0.4.1 | MIT OR Apache-2.0 |
| windows-strings | 0.5.1 | MIT OR Apache-2.0 |
| windows-sys | 0.101.0 | MIT OR Apache-2.0 |
| windows-sys | 0.45.0 | MIT OR Apache-2.0 |
| windows-sys | 0.52.0 | MIT OR Apache-2.0 |
| windows-sys | 0.61.2 | MIT OR Apache-2.0 |
| windows-targets | 0.42.2 | MIT OR Apache-2.0 |
| windows-targets | 0.52.6 | MIT OR Apache-2.0 |
| windows-threading | 0.2.1 | MIT OR Apache-2.0 |
| windows-version | 0.1.7 | MIT OR Apache-2.0 |
| winnow | 1.0.5 | MIT |
| winreg | 0.56.0 | MIT |
| wit-bindgen | 0.57.1 | Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT |
| writeable | 0.6.4 | Unicode-3.0 |
| wry | 0.58.3 | Apache-2.0 OR MIT |
| x11 | 2.21.0 | MIT |
| x11-dl | 2.21.0 | MIT |
| x509-parser | 0.18.1 | MIT OR Apache-2.0 |
| yaml-rust2 | 0.13.2 | MIT OR Apache-2.0 |
| yasna | 0.6.0 | MIT OR Apache-2.0 |
| yoke | 0.8.4 | Unicode-3.0 |
| yoke-derive | 0.8.4 | Unicode-3.0 |
| zerofrom | 0.1.8 | Unicode-3.0 |
| zerofrom-derive | 0.1.8 | Unicode-3.0 |
| zeroize | 1.9.2 | Apache-2.0 OR MIT |
| zerotrie | 0.2.5 | Unicode-3.0 |
| zerovec | 0.11.9 | Unicode-3.0 |
| zerovec-derive | 0.11.7 | Unicode-3.0 |
| zlib-rs | 0.6.10 | Zlib |
| zmij | 1.0.23 | MIT |

## npm 依赖（180 个包）

列表覆盖 `package-lock.json` 中全部已锁定包（含运行时、开发与可选平台包）；`Scope` 中 `dev` 表示仅开发/测试/构建期使用。

| 包 | 版本 | 许可证 | Scope |
| --- | --- | --- | --- |
| node_modules/@adobe/css-tools | 4.5.0 | MIT | dev |
| node_modules/@babel/code-frame | 7.29.20 | MIT | dev |
| node_modules/@babel/helper-validator-identifier | 7.29.20 | MIT | dev |
| node_modules/@babel/runtime | 7.29.20 | MIT | dev |
| node_modules/@codemirror/autocomplete | 6.20.4 | MIT | runtime |
| node_modules/@codemirror/commands | 6.11.2 | MIT | runtime |
| node_modules/@codemirror/lang-javascript | 6.2.5 | MIT | runtime |
| node_modules/@codemirror/lang-json | 6.0.2 | MIT | runtime |
| node_modules/@codemirror/language | 6.13.1 | MIT | runtime |
| node_modules/@codemirror/lint | 6.9.8 | MIT | runtime |
| node_modules/@codemirror/search | 6.7.3 | MIT | runtime |
| node_modules/@codemirror/state | 6.7.6 | MIT | runtime |
| node_modules/@codemirror/streamparser | 6.0.0 | MIT | runtime |
| node_modules/@codemirror/view | 6.44.5 | MIT | runtime |
| node_modules/@exodus/bytes | 1.16.0 | MIT | dev |
| node_modules/@jridgewell/resolve-uri | 3.1.3 | MIT | dev |
| node_modules/@jridgewell/sourcemap-codec | 1.6.0 | MIT | dev |
| node_modules/@jridgewell/trace-mapping | 0.3.31 | MIT | dev |
| node_modules/@lezer/common | 1.5.7 | MIT | runtime |
| node_modules/@lezer/highlight | 1.2.5 | MIT | runtime |
| node_modules/@lezer/javascript | 1.5.8 | MIT | runtime |
| node_modules/@lezer/json | 1.0.3 | MIT | runtime |
| node_modules/@lezer/lr | 1.4.14 | MIT | runtime |
| node_modules/@marijn/find-cluster-break | 1.0.4 | MIT | runtime |
| node_modules/@oxc-project/types | 0.164.0 | MIT | dev |
| node_modules/@rolldown/binding-android-arm-eabi | 1.6.0 | MIT | dev/optional |
| node_modules/@rolldown/binding-android-arm64 | 1.6.0 | MIT | dev/optional |
| node_modules/@rolldown/binding-darwin-arm64 | 1.6.0 | MIT | dev/optional |
| node_modules/@rolldown/binding-darwin-x64 | 1.6.0 | MIT | dev/optional |
| node_modules/@rolldown/binding-freebsd-x64 | 1.6.0 | MIT | dev/optional |
| node_modules/@rolldown/binding-linux-arm-gnueabihf | 1.6.0 | MIT | dev/optional |
| node_modules/@rolldown/binding-linux-arm64-gnu | 1.6.0 | MIT | dev/optional |
| node_modules/@rolldown/binding-linux-arm64-musl | 1.6.0 | MIT | dev/optional |
| node_modules/@rolldown/binding-linux-ppc64-gnu | 1.6.0 | MIT | dev/optional |
| node_modules/@rolldown/binding-linux-s390x-gnu | 1.6.0 | MIT | dev/optional |
| node_modules/@rolldown/binding-linux-x64-gnu | 1.6.0 | MIT | dev/optional |
| node_modules/@rolldown/binding-linux-x64-musl | 1.6.0 | MIT | dev/optional |
| node_modules/@rolldown/binding-openharmony-arm64 | 1.6.0 | MIT | dev/optional |
| node_modules/@rolldown/binding-wasm32-wasi | 1.6.0 | MIT | dev/optional |
| node_modules/@rolldown/binding-win32-arm64-msvc | 1.6.0 | MIT | dev/optional |
| node_modules/@rolldown/binding-win32-x64-msvc | 1.6.0 | MIT | dev/optional |
| node_modules/@rolldown/pluginutils | 1.1.2 | MIT | dev |
| node_modules/@tauri-apps/api | 2.13.0 | Apache-2.0 OR MIT | runtime |
| node_modules/@tauri-apps/cli | 2.13.1 | Apache-2.0 OR MIT | dev |
| node_modules/@tauri-apps/cli-darwin-arm64 | 2.13.1 | Apache-2.0 OR MIT | dev/optional |
| node_modules/@tauri-apps/cli-darwin-x64 | 2.13.1 | Apache-2.0 OR MIT | dev/optional |
| node_modules/@tauri-apps/cli-linux-arm-gnueabihf | 2.13.1 | Apache-2.0 OR MIT | dev/optional |
| node_modules/@tauri-apps/cli-linux-arm64-gnu | 2.13.1 | Apache-2.0 OR MIT | dev/optional |
| node_modules/@tauri-apps/cli-linux-arm64-musl | 2.13.1 | Apache-2.0 OR MIT | dev/optional |
| node_modules/@tauri-apps/cli-linux-riscv64-gnu | 2.13.1 | Apache-2.0 OR MIT | dev/optional |
| node_modules/@tauri-apps/cli-linux-x64-gnu | 2.13.1 | Apache-2.0 OR MIT | dev/optional |
| node_modules/@tauri-apps/cli-linux-x64-musl | 2.13.1 | Apache-2.0 OR MIT | dev/optional |
| node_modules/@tauri-apps/cli-win32-arm64-msvc | 2.13.1 | Apache-2.0 OR MIT | dev/optional |
| node_modules/@tauri-apps/cli-win32-ia32-msvc | 2.13.1 | Apache-2.0 OR MIT | dev/optional |
| node_modules/@tauri-apps/cli-win32-x64-msvc | 2.13.1 | Apache-2.0 OR MIT | dev/optional |
| node_modules/@testing-library/dom | 10.4.2 | MIT | dev |
| node_modules/@testing-library/jest-dom | 8.0.0 | MIT | dev |
| node_modules/@testing-library/jest-dom/node_modules/dom-accessibility-api | 0.6.3 | MIT | dev |
| node_modules/@testing-library/react | 16.3.3 | MIT | dev |
| node_modules/@testing-library/user-event | 14.6.15 | MIT | dev |
| node_modules/@types/aria-query | 5.0.4 | MIT | dev |
| node_modules/@types/chai | 5.2.3 | MIT | dev |
| node_modules/@types/deep-eql | 4.0.2 | MIT | dev |
| node_modules/@types/estree | 1.0.11 | MIT | dev |
| node_modules/@types/node | 26.6.12 | MIT | dev |
| node_modules/@types/react | 19.3.4 | MIT | runtime |
| node_modules/@types/react-dom | 19.3.0 | MIT | dev |
| node_modules/@typescript/typescript-aix-ppc64 | 7.1.2 | Apache-2.0 | dev/optional |
| node_modules/@typescript/typescript-android-arm64 | 7.1.2 | Apache-2.0 | dev/optional |
| node_modules/@typescript/typescript-darwin-arm64 | 7.1.2 | Apache-2.0 | dev/optional |
| node_modules/@typescript/typescript-darwin-x64 | 7.1.2 | Apache-2.0 | dev/optional |
| node_modules/@typescript/typescript-freebsd-arm64 | 7.1.2 | Apache-2.0 | dev/optional |
| node_modules/@typescript/typescript-freebsd-x64 | 7.1.2 | Apache-2.0 | dev/optional |
| node_modules/@typescript/typescript-linux-arm | 7.1.2 | Apache-2.0 | dev/optional |
| node_modules/@typescript/typescript-linux-arm64 | 7.1.2 | Apache-2.0 | dev/optional |
| node_modules/@typescript/typescript-linux-loong64 | 7.1.2 | Apache-2.0 | dev/optional |
| node_modules/@typescript/typescript-linux-mips64el | 7.1.2 | Apache-2.0 | dev/optional |
| node_modules/@typescript/typescript-linux-ppc64 | 7.1.2 | Apache-2.0 | dev/optional |
| node_modules/@typescript/typescript-linux-riscv64 | 7.1.2 | Apache-2.0 | dev/optional |
| node_modules/@typescript/typescript-linux-s390x | 7.1.2 | Apache-2.0 | dev/optional |
| node_modules/@typescript/typescript-linux-x64 | 7.1.2 | Apache-2.0 | dev/optional |
| node_modules/@typescript/typescript-netbsd-arm64 | 7.1.2 | Apache-2.0 | dev/optional |
| node_modules/@typescript/typescript-netbsd-x64 | 7.1.2 | Apache-2.0 | dev/optional |
| node_modules/@typescript/typescript-openbsd-arm64 | 7.1.2 | Apache-2.0 | dev/optional |
| node_modules/@typescript/typescript-openbsd-x64 | 7.1.2 | Apache-2.0 | dev/optional |
| node_modules/@typescript/typescript-sunos-x64 | 7.1.2 | Apache-2.0 | dev/optional |
| node_modules/@typescript/typescript-win32-arm64 | 7.1.2 | Apache-2.0 | dev/optional |
| node_modules/@typescript/typescript-win32-x64 | 7.1.2 | Apache-2.0 | dev/optional |
| node_modules/@vitejs/plugin-react | 6.4.0 | MIT | dev |
| node_modules/@vitest/mocker | 5.1.2 | MIT | dev |
| node_modules/@vitest/spy | 5.1.2 | MIT | dev |
| node_modules/ansi-regex | 5.0.1 | MIT | dev |
| node_modules/ansi-styles | 5.2.0 | MIT | dev |
| node_modules/aria-query | 5.3.0 | Apache-2.0 | dev |
| node_modules/assertion-error | 2.0.1 | MIT | dev |
| node_modules/bcp-47 | 3.0.1 | MIT | dev |
| node_modules/bcp-47-match | 3.0.0 | MIT | dev |
| node_modules/chai | 6.3.0 | MIT | dev |
| node_modules/character-entities | 2.0.2 | MIT | dev |
| node_modules/codemirror | 6.0.2 | MIT | runtime |
| node_modules/crelt | 1.0.7 | MIT | runtime |
| node_modules/css.escape | 1.5.1 | MIT | dev |
| node_modules/csstype | 3.2.4 | MIT | runtime |
| node_modules/data-urls | 8.0.0 | MIT | dev |
| node_modules/decimal.js | 10.6.0 | MIT | dev |
| node_modules/dequal | 2.0.3 | MIT | dev |
| node_modules/detect-libc | 2.1.2 | Apache-2.0 | dev |
| node_modules/dom-accessibility-api | 0.5.16 | MIT | dev |
| node_modules/entities | 9.0.0 | BSD-2-Clause | dev |
| node_modules/es-module-lexer | 2.3.2 | MIT | dev |
| node_modules/estree-walker | 3.0.3 | MIT | dev |
| node_modules/expect-type | 1.4.0 | Apache-2.0 | dev |
| node_modules/fdir | 6.5.0 | MIT | dev |
| node_modules/fsevents | 2.3.3 | MIT | dev/optional |
| node_modules/html-encoding-sniffer | 7.0.0 | MIT | dev |
| node_modules/indent-string | 4.0.0 | MIT | dev |
| node_modules/is-alphabetical | 2.0.1 | MIT | dev |
| node_modules/is-alphanumerical | 2.0.1 | MIT | dev |
| node_modules/is-decimal | 2.0.1 | MIT | dev |
| node_modules/is-potential-custom-element-name | 1.0.1 | MIT | dev |
| node_modules/js-tokens | 4.0.0 | MIT | dev |
| node_modules/jsdom | 31.3.0 | MIT | dev |
| node_modules/lightningcss | 1.33.0 | MPL-2.0 | dev |
| node_modules/lightningcss-android-arm64 | 1.33.0 | MPL-2.0 | dev/optional |
| node_modules/lightningcss-darwin-arm64 | 1.33.0 | MPL-2.0 | dev/optional |
| node_modules/lightningcss-darwin-x64 | 1.33.0 | MPL-2.0 | dev/optional |
| node_modules/lightningcss-freebsd-x64 | 1.33.0 | MPL-2.0 | dev/optional |
| node_modules/lightningcss-linux-arm-gnueabihf | 1.33.0 | MPL-2.0 | dev/optional |
| node_modules/lightningcss-linux-arm64-gnu | 1.33.0 | MPL-2.0 | dev/optional |
| node_modules/lightningcss-linux-arm64-musl | 1.33.0 | MPL-2.0 | dev/optional |
| node_modules/lightningcss-linux-x64-gnu | 1.33.0 | MPL-2.0 | dev/optional |
| node_modules/lightningcss-linux-x64-musl | 1.33.0 | MPL-2.0 | dev/optional |
| node_modules/lightningcss-win32-arm64-msvc | 1.33.0 | MPL-2.0 | dev/optional |
| node_modules/lightningcss-win32-x64-msvc | 1.33.0 | MPL-2.0 | dev/optional |
| node_modules/lru-cache | 11.6.8 | BlueOak-1.0.0 | dev |
| node_modules/lucide-react | 1.98.0 | ISC | runtime |
| node_modules/lz-string | 1.5.0 | MIT | dev |
| node_modules/magic-string | 1.5.4 | MIT | dev |
| node_modules/min-indent | 1.0.1 | MIT | dev |
| node_modules/nanoid | 3.3.20 | MIT | dev |
| node_modules/napi-windows-process-start-time | 0.1.0 | MIT | dev/optional |
| node_modules/obug | 3.0.0 | MIT | dev |
| node_modules/parse5 | 8.1.1 | MIT | dev |
| node_modules/parse5-parser-stream | 8.1.1 | MIT | dev |
| node_modules/picocolors | 1.1.1 | ISC | dev |
| node_modules/picomatch | 4.0.7 | MIT | dev |
| node_modules/postcss | 8.5.35 | MIT | dev |
| node_modules/pretty-format | 27.5.1 | MIT | dev |
| node_modules/punycode | 2.3.1 | MIT | dev |
| node_modules/react | 19.3.1 | MIT | runtime |
| node_modules/react-dom | 19.3.1 | MIT | runtime |
| node_modules/react-is | 17.0.2 | MIT | dev |
| node_modules/redent | 3.0.0 | MIT | dev |
| node_modules/rolldown | 1.6.0 | MIT | dev |
| node_modules/saxes | 6.0.0 | ISC | dev |
| node_modules/scheduler | 0.28.0 | MIT | runtime |
| node_modules/source-map-js | 1.3.0 | BSD-3-Clause | dev |
| node_modules/std-env | 4.3.0 | MIT | dev |
| node_modules/strip-indent | 3.0.0 | MIT | dev |
| node_modules/style-mod | 4.1.5 | MIT | runtime |
| node_modules/tinybench | 6.2.6 | MIT | dev |
| node_modules/tinyexec | 1.6.0 | MIT | dev |
| node_modules/tinyglobby | 0.2.17 | MIT | dev |
| node_modules/tldts | 7.6.10 | MIT | dev |
| node_modules/tldts-core | 7.6.10 | MIT | dev |
| node_modules/tough-cookie | 6.1.1 | BSD-3-Clause | dev |
| node_modules/tr46 | 7.0.0 | MIT | dev |
| node_modules/typescript | 7.1.2 | Apache-2.0 | dev |
| node_modules/undici | 8.14.1 | MIT | dev |
| node_modules/undici-types | 8.9.0 | MIT | dev |
| node_modules/vite | 8.4.6 | MIT | dev |
| node_modules/vitest | 5.1.2 | MIT | dev |
| node_modules/w3c-keyname | 2.2.8 | MIT | runtime |
| node_modules/w3c-xmlserializer | 6.0.0 | MIT | dev |
| node_modules/webidl-conversions | 8.0.1 | BSD-2-Clause | dev |
| node_modules/whatwg-mimetype | 5.0.0 | MIT | dev |
| node_modules/whatwg-url | 17.3.2 | MIT | dev |
| node_modules/why-is-node-running | 3.2.1 | MIT | dev |
| node_modules/xml-name-validator | 5.0.0 | Apache-2.0 | dev |
| node_modules/xmlchars | 2.2.0 | MIT | dev |
