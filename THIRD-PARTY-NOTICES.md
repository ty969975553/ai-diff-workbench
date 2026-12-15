# 第三方声明（THIRD-PARTY-NOTICES）

本文件记录随 `review-workbench.exe` 一起分发的第三方 Rust crate 的许可证与合规义务。所有许可证表达式均按 crate 元数据（`cargo metadata`）**原样**列出，不推测、不改写；若某个包的元数据缺少许可证，将如实写为 `unknown - check` 并阻止该包进入分发版本。

## 生成范围与方法

- **生成日期**：2026-12-15
- **目标平台**：`x86_64-pc-windows-msvc`
- **依赖图**：`rw-app`（二进制 `review-workbench`）的正常依赖图，命令为 `cargo tree -p rw-app --target x86_64-pc-windows-msvc -e normal --prefix none --format "{p}"`，并与 `cargo metadata --format-version 1 --filter-platform x86_64-pc-windows-msvc` 中的许可证字段关联。workspace 自身的 crate（`rw-*`）不计入。
- **规模**：**373** 个第三方包，**28** 种许可证表达式。所有包在元数据中均声明了许可证表达式，没有 `unknown - check`。
- 依赖来自 crates.io（经 rsproxy 镜像），精确版本由 `Cargo.lock` 锁定。本仓库不 vendor 第三方源码。
- **必须重新生成**：Phase 0 收尾时应用 crate 还可能新增少量直接依赖（例如 `tracing-appender`）；此后每次 `Cargo.toml` / `Cargo.lock` 变化后、以及每次发布前，都必须按文末步骤重新生成本文件并人工复核新增依赖的许可证与禁用依赖清单（spec §2.2、`docs/DECISIONS.md` D-001）。

### 直接依赖概览

| crate | 版本 | 许可证表达式 | 引入方 |
|---|---|---|---|
| `gpui-kit` | 1.0.0 | Apache-2.0 | `rw-app`、`rw-ui-diff`（经其默认 features 引入 GPUI 0.3.0、GPUI Base 1.0.0、GPUI Component 1.0.0、`gpui-kit-assets` 1.0.0 等） |
| `encoding_rs` | 0.8.44 | `(Apache-2.0 OR MIT) AND BSD-3-Clause` | `rw-diff-engine` |
| `chardetng` | 1.0.0 | `Apache-2.0 OR MIT` | `rw-diff-engine` |
| `thiserror` | 2.0.21 | `MIT OR Apache-2.0` | `rw-diff-engine` |
| `anyhow` | 1.0.105 | `MIT OR Apache-2.0` | `rw-app` |
| `tracing` | 0.1.45 | `MIT` | `rw-app`、`rw-ui-diff` |
| `tracing-subscriber` | 0.3.23 | `MIT` | `rw-app` |

> `gpui-kit` 默认 features 为 `gpui-pre`（官方 `gpui 0.3.0` / `gpui_platform 0.3.0`）、`component`、`assets`、`x11`、`web-threads`；本项目**未启用** `gpui-fast` feature，因此 `gpui-fast*` 不在本依赖图中。

## 合规义务说明

### Apache-2.0（20 个包）

包括 `gpui 0.3.0`、`gpui_platform 0.3.0`、`gpui_platform_windows 0.3.0`、`gpui_renderer_d3d11 0.3.0`、`gpui-kit 1.0.0`、`gpui-base 1.0.0`、`gpui-component 1.0.0`、`gpui-kit-assets 1.0.0`、`similar 2.7.0`、`unicode-linebreak 0.1.5` 等。

义务：

1. 分发时随附 **Apache License 2.0 全文**；
2. 保留源码中的版权、专利、商标与署名声明（例如 `gpui` 的 `LICENSE-APACHE` 声明 `Copyright 2022 - 2025 Zed Industries, Inc.`）；如修改了文件，须标明已修改；
3. 如被许可方提供 `NOTICE` 文件，须保留其内容。**核查情况**：检查本机 `.cargo/registry/src` 下上述 Apache-2.0 包的源码目录，GPUI / GPUI Kit / GPUI Base / GPUI Component 及其子 crate 均**未随包提供 `NOTICE` 文件**（`gpui-kit 1.0.0` 包内没有单独的 `LICENSE` 文件，但其 `Cargo.toml` 声明 `license = "Apache-2.0"`，仓库为 `longbridge/gpui-kit`；`gpui`、`gpui-base`、`gpui-component`、`gpui-component-macros` 等随附 `LICENSE-APACHE`）。将来升级依赖或新增带 `NOTICE` 的包时须重新核查；
4. `gpui-kit-assets 1.0.0` 附带 `LICENSE-LUCIDE`，其中包含图标许可（见下节）。

### `gpui-kit-assets` 图标许可（Lucide ISC / Feather MIT）

`gpui-kit-assets 1.0.0` 的 crate 代码为 Apache-2.0；其捆绑的 SVG 图标来自 [Lucide](https://lucide.dev)，适用以下许可（原文见 crate 内 `LICENSE-LUCIDE`）：

- **Lucide 图标：ISC License**，`Copyright (c) 2026 Lucide Icons and Contributors`；
- **源自 Feather 的图标：MIT License**，`Copyright (c) 2013-present Cole Bemis`（`LICENSE-LUCIDE` 列出了具体由 Feather 派生的图标名称）。

`gpui-kit` 默认启用 `assets` feature，`gpui-kit-assets` 以 `bundled` 方式嵌入默认组件图标（101 个）；若显式使用 `AllAssets`，则会嵌入完整图标目录（1,818 个 Lucide 图标 + 12 个 GPUI Kit 保留图标）。分发产品时须保留 `LICENSE-LUCIDE` 的完整文本（含 ISC 与 Feather MIT 两部分）。未来若复制或移植其他上游代码（例如 Phase 1 起可能参考或移植的 Lenz MIT 代码、diffie-rs 设计等，见 `docs/DECISIONS.md` D-015），须在此追加相应版权与许可声明。

### BSD-3-Clause 与含 BSD-3-Clause 的组合表达式

- `encoding_rs 0.8.44`：`(Apache-2.0 OR MIT) AND BSD-3-Clause`。该包包含派生自 WHATWG Encoding Standard 数据文件的代码，须遵守 **BSD 3-Clause**（`Copyright © WHATWG (Apple, Google, Mozilla, Microsoft)`，原文见包内 `LICENSE-WHATWG`）以及 Apache-2.0 / MIT（包内 `COPYRIGHT`、`LICENSE-APACHE`、`LICENSE-MIT`）。BSD 3-Clause 要求：源码再分发保留版权声明、条件列表与免责声明；二进制再分发在文档/材料中复现上述内容；未经书面许可不得用版权人名称或贡献者名称为衍生作品背书。
- 纯 `BSD-3-Clause` 包：`exr 1.74.3`、`lebe 0.5.3`、`sha1_smol 1.0.1`、`tiny-skia 0.12.0`、`tiny-skia-path 0.12.0`；另有 `BSD-3-Clause OR Apache-2.0`（`moxcms`、`pxfm`）及三选表达式（见列表）。同样须满足版权声明、条件与免责声明的保留义务。其他 BSD 变体：`BSD-2-Clause`（`arrayref`）及多选表达式对应包按所选许可履行保留声明与免责声明义务。

### Unicode-3.0（22 个包 + `unicode-ident`）

22 个 `Unicode-3.0` 包为 ICU4X 及其数据组件（`icu_*`、`litemap`、`potential_utf`、`tinystr`、`writeable`、`yoke*`、`zerofrom*`、`zerotrie`、`zerovec*`）；`unicode-ident 1.0.27` 的表达式为 `(MIT OR Apache-2.0) AND Unicode-3.0`。分发时须附带 Unicode License v3 文本并保留其版权与许可声明。

### MPL-2.0（1 个包）

`option-ext 0.2.0`（经 `dirs-sys` 间接引入）为 **MPL-2.0**（文件级弱 copyleft）。分发二进制时须：随附 MPL-2.0 许可文本并说明对应源码的获取方式（`Cargo.lock` 锁定的 crates.io 源码）；若修改了受 MPL-2.0 覆盖的文件，须公开修改后的该文件源码。本仓库当前未修改该 crate。

### 其他宽松许可

- **MIT / Apache-2.0 及各种 OR 组合**（`MIT OR Apache-2.0`、`Apache-2.0 OR MIT`、`MIT/Apache-2.0` 等）：按任一适用许可履行义务；MIT 要求保留版权声明与许可声明，Apache-2.0 要求见上文。元数据中的 `MIT/Apache-2.0` 是上游沿用旧式 SPDX 写法，语义等同于 `MIT OR Apache-2.0`，本文件保留原始表达式。
- **0BSD / 0BSD OR MIT OR Apache-2.0**：无署名义务，仍建议保留声明。
- **BSL-1.0**（`xxhash-rust 0.8.21`、`ryu 1.0.23` 可选）：随附 Boost Software License 文本。
- **Zlib / 含 Zlib 的组合**：保留版权与许可声明，不得以作者名义为衍生品背书。
- **CC0-1.0 / CC0-1.0 OR ...**：无版权相关义务（仍随附声明以便审计）。
- **Unlicense OR MIT / Unlicense/MIT**：选择 MIT 并保留版权与许可声明。
- **Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT**（`rustix 1.1.6`）：按所选许可履行义务。

### 分发前检查清单（当前尚未执行到发布步骤）

1. 重新生成本文件的依赖列表并确认没有 `unknown - check`；
2. 为列表中的每个包收集其 `LICENSE*` / `COPYRIGHT*` / `NOTICE*` 原文（位于 `%USERPROFILE%\.cargo\registry\src\<registry>\<name>-<version>\`，或通过 `cargo vendor` / 发布流程归档），随安装包放入文档目录；
3. 对 Apache-2.0 包附 Apache License 2.0 全文；对 `gpui-kit-assets` 附 `LICENSE-LUCIDE`；对 `encoding_rs` 附 `LICENSE-WHATWG`；对 Unicode-3.0 包附 Unicode License v3；对 `option-ext` 附 MPL-2.0；
4. 若新增或修改了带 `NOTICE` 的包、或复制/移植了上游代码，更新本文件对应章节。

---

## 第三方包列表（按许可证表达式分组）

以下分组顺序为：包数量从多到少，数量相同按表达式字典序；组内按包名字典序。表达式为 `cargo metadata` 原样输出。

### `MIT OR Apache-2.0`（172）

| 包 | 版本 |
|---|---|
| `accesskit` | 0.24.1 |
| `accesskit_consumer` | 0.38.0 |
| `accesskit_windows` | 0.34.0 |
| `annotate-snippets` | 0.12.18 |
| `anstyle` | 1.0.15 |
| `anyhow` | 1.0.105 |
| `arc-swap` | 1.9.5 |
| `arrayvec` | 0.7.9 |
| `backtrace` | 0.3.77 |
| `base64` | 0.23.1 |
| `bit_field` | 0.10.4 |
| `bitflags` | 2.13.2 |
| `block-buffer` | 0.12.2 |
| `bstr` | 1.14.0 |
| `cfg-if` | 1.0.5 |
| `cpufeatures` | 0.3.2 |
| `crc32fast` | 1.5.6 |
| `crossbeam-deque` | 0.8.8 |
| `crossbeam-epoch` | 0.9.21 |
| `crossbeam-utils` | 0.8.23 |
| `crypto-common` | 0.2.2 |
| `data-url` | 0.3.2 |
| `digest` | 0.11.3 |
| `dirs` | 6.0.0 |
| `dirs-sys` | 0.5.0 |
| `displaydoc` | 0.2.7 |
| `dyn-clone` | 1.0.20 |
| `either` | 1.19.0 |
| `encoding_rs_io` | 0.1.8 |
| `enumn` | 0.1.14 |
| `errno` | 0.3.15 |
| `euclid` | 0.22.14 |
| `fdeflate` | 0.3.7 |
| `flate2` | 1.1.11 |
| `font-types` | 0.12.7 |
| `form_urlencoded` | 1.2.3 |
| `futures` | 0.3.34 |
| `futures-channel` | 0.3.34 |
| `futures-core` | 0.3.34 |
| `futures-executor` | 0.3.34 |
| `futures-io` | 0.3.34 |
| `futures-macro` | 0.3.34 |
| `futures-sink` | 0.3.34 |
| `futures-task` | 0.3.34 |
| `futures-util` | 0.3.34 |
| `getrandom` | 0.3.4 |
| `getrandom` | 0.4.4 |
| `gif` | 0.14.2 |
| `glob` | 0.3.4 |
| `granit-parser` | 1.3.0 |
| `half` | 2.7.1 |
| `hash32` | 0.3.1 |
| `hashbrown` | 0.16.1 |
| `hashbrown` | 0.17.2 |
| `heapless` | 0.9.4 |
| `heck` | 0.5.0 |
| `html5ever` | 0.27.0 |
| `http` | 1.6.0 |
| `hybrid-array` | 0.4.16 |
| `idna` | 1.1.0 |
| `image` | 0.25.10 |
| `image-webp` | 0.2.5 |
| `inventory` | 0.3.25 |
| `itertools` | 0.11.0 |
| `itertools` | 0.14.0 |
| `itoa` | 1.0.19 |
| `lazy_static` | 1.5.1 |
| `libc` | 0.2.191 |
| `lock_api` | 0.4.14 |
| `log` | 0.4.35 |
| `lyon_geom` | 1.0.20 |
| `lyon_path` | 1.0.19 |
| `markup5ever` | 0.12.1 |
| `markup5ever_rcdom` | 0.3.0 |
| `memmap2` | 0.9.12 |
| `mime` | 0.3.18 |
| `multiversion` | 0.8.1 |
| `multiversion-macros` | 0.8.1 |
| `normpath` | 1.5.2 |
| `notify-types` | 2.3.1 |
| `num-traits` | 0.2.19 |
| `num_cpus` | 1.17.0 |
| `once_cell` | 1.21.4 |
| `parking_lot` | 0.12.5 |
| `parking_lot_core` | 0.9.12 |
| `paste` | 1.0.15 |
| `percent-encoding` | 2.3.2 |
| `piper` | 0.2.5 |
| `png` | 0.18.1 |
| `polycool` | 0.4.0 |
| `ppv-lite86` | 0.2.21 |
| `proc-macro-crate` | 3.5.0 |
| `proc-macro2` | 1.0.107 |
| `profiling` | 1.0.18 |
| `profiling-procmacros` | 1.0.18 |
| `quote` | 1.0.47 |
| `rand` | 0.9.5 |
| `rand_chacha` | 0.9.0 |
| `rand_core` | 0.9.5 |
| `rayon` | 1.12.0 |
| `rayon-core` | 1.13.0 |
| `read-fonts` | 0.41.0 |
| `ref-cast` | 1.0.27 |
| `ref-cast-impl` | 1.0.27 |
| `regex` | 1.13.2 |
| `regex-automata` | 0.4.19 |
| `regex-syntax` | 0.8.12 |
| `ropey` | 2.0.0-beta.1 |
| `roxmltree` | 0.21.3 |
| `rustversion` | 1.0.23 |
| `scopeguard` | 1.2.0 |
| `serde` | 1.0.230 |
| `serde-saphyr` | 1.3.0 |
| `serde_core` | 1.0.230 |
| `serde_derive` | 1.0.230 |
| `serde_derive_internals` | 0.30.0 |
| `serde_json` | 1.0.157 |
| `serde_repr` | 0.1.21 |
| `serde_spanned` | 0.6.9 |
| `sha2` | 0.11.3 |
| `simdutf8` | 0.1.5 |
| `siphasher` | 1.0.5 |
| `skrifa` | 0.44.0 |
| `smallvec` | 1.16.6 |
| `smol_str` | 0.3.7 |
| `stable_deref_trait` | 1.2.1 |
| `static_assertions` | 1.1.0 |
| `str_indices` | 0.4.4 |
| `string_cache` | 0.8.9 |
| `syn` | 2.0.119 |
| `syn` | 3.0.10 |
| `sys-locale` | 0.3.2 |
| `target-features` | 0.1.6 |
| `thiserror` | 2.0.21 |
| `thiserror-impl` | 2.0.21 |
| `thread_local` | 1.1.10 |
| `toml` | 0.8.23 |
| `toml_datetime` | 0.6.11 |
| `toml_datetime` | 1.1.3+spec-1.1.0 |
| `toml_edit` | 0.22.27 |
| `toml_edit` | 0.25.21+spec-1.1.0 |
| `toml_parser` | 1.1.7+spec-1.1.0 |
| `toml_write` | 0.1.2 |
| `triomphe` | 0.1.17 |
| `ttf-parser` | 0.25.1 |
| `typenum` | 1.20.1 |
| `unicase` | 2.10.0 |
| `unicode-bidi` | 0.3.18 |
| `unicode-id` | 0.3.7 |
| `unicode-script` | 0.5.9 |
| `unicode-segmentation` | 1.14.0 |
| `unicode-width` | 0.2.3 |
| `url` | 2.5.9 |
| `utf-8` | 0.7.6 |
| `web-time` | 1.1.0 |
| `weezl` | 0.1.12 |
| `windows` | 0.62.2 |
| `windows-collections` | 0.3.2 |
| `windows-core` | 0.62.2 |
| `windows-future` | 0.3.2 |
| `windows-implement` | 0.60.2 |
| `windows-interface` | 0.59.3 |
| `windows-link` | 0.101.0 |
| `windows-link` | 0.2.1 |
| `windows-numerics` | 0.3.1 |
| `windows-registry` | 0.6.1 |
| `windows-result` | 0.4.1 |
| `windows-strings` | 0.5.1 |
| `windows-sys` | 0.101.0 |
| `windows-sys` | 0.61.2 |
| `windows-threading` | 0.2.1 |
| `xml5ever` | 0.18.1 |

### `MIT`（56）

| 包 | 版本 |
|---|---|
| `base62` | 2.2.6 |
| `bytes` | 1.12.2 |
| `color_quant` | 1.1.0 |
| `convert_case` | 0.10.0 |
| `derive_more` | 2.1.1 |
| `derive_more-impl` | 2.1.1 |
| `fax` | 0.2.7 |
| `float-cmp` | 0.9.0 |
| `fluent-uri` | 0.1.4 |
| `fontdb` | 0.24.0 |
| `globwalk` | 0.8.1 |
| `harfrust` | 0.12.0 |
| `http-body` | 1.1.0 |
| `imagesize` | 0.15.0 |
| `libm` | 0.2.16 |
| `lsp-types` | 0.97.0 |
| `markdown` | 1.0.0 |
| `matchers` | 0.2.0 |
| `mime_guess` | 2.0.5 |
| `new_debug_unreachable` | 1.0.6 |
| `nu-ansi-term` | 0.50.3 |
| `phf` | 0.11.3 |
| `phf_shared` | 0.11.3 |
| `pico-args` | 0.5.0 |
| `precomputed-hash` | 0.1.1 |
| `rgb` | 0.8.53 |
| `rust-embed` | 8.14.0 |
| `rust-embed-impl` | 8.14.0 |
| `rust-embed-utils` | 8.14.0 |
| `rust-i18n` | 4.2.4 |
| `rust-i18n-macro` | 4.2.4 |
| `rust-i18n-support` | 4.2.4 |
| `schemars` | 1.2.3 |
| `schemars_derive` | 1.2.3 |
| `seahash` | 4.1.0 |
| `sharded-slab` | 0.1.7 |
| `simd-adler32` | 0.3.10 |
| `slab` | 0.4.12 |
| `spin` | 0.10.1 |
| `spin` | 0.9.9 |
| `strict-num` | 0.1.1 |
| `strum` | 0.28.0 |
| `strum_macros` | 0.28.0 |
| `synstructure` | 0.14.0 |
| `taffy` | 0.16.1 |
| `tiff` | 0.11.3 |
| `tracing` | 0.1.45 |
| `tracing-attributes` | 0.1.32 |
| `tracing-core` | 0.1.37 |
| `tracing-log` | 0.2.0 |
| `tracing-subscriber` | 0.3.23 |
| `which` | 8.0.7 |
| `winnow` | 0.7.15 |
| `winnow` | 1.0.5 |
| `xmlwriter` | 0.1.0 |
| `zmij` | 1.0.23 |

### `Apache-2.0 OR MIT`（38）

| 包 | 版本 |
|---|---|
| `async-channel` | 2.5.0 |
| `async-executor` | 1.14.1 |
| `async-fs` | 2.3.0 |
| `async-io` | 2.6.0 |
| `async-lock` | 3.5.0 |
| `async-net` | 2.0.0 |
| `async-process` | 2.6.0 |
| `async-task` | 4.8.0 |
| `atomic-waker` | 1.1.2 |
| `blocking` | 1.7.0 |
| `chardetng` | 1.0.0 |
| `concurrent-queue` | 2.5.0 |
| `const-oid` | 0.10.3 |
| `equivalent` | 1.0.3 |
| `event-listener` | 5.4.2 |
| `event-listener-strategy` | 0.5.4 |
| `fastrand` | 2.5.0 |
| `futures-lite` | 2.7.0 |
| `idna_adapter` | 1.2.2 |
| `indexmap` | 2.15.0 |
| `kurbo` | 0.13.1 |
| `multiversion_no_op` | 1.0.0 |
| `nohash-hasher` | 0.2.0 |
| `parking` | 2.2.1 |
| `pin-project` | 1.2.0 |
| `pin-project-internal` | 1.2.0 |
| `pin-project-lite` | 0.2.19 |
| `polling` | 3.12.0 |
| `resvg` | 0.49.0 |
| `rustc-hash` | 2.1.4 |
| `simplecss` | 0.2.2 |
| `smol` | 2.0.2 |
| `svgtypes` | 0.16.2 |
| `usvg` | 0.49.0 |
| `utf8_iter` | 1.1.0 |
| `utf_types` | 1.0.0 |
| `uuid` | 1.29.3 |
| `waker-fn` | 1.2.0 |

### `Unicode-3.0`（22）

| 包 | 版本 |
|---|---|
| `icu_collections` | 2.4.0 |
| `icu_locale_core` | 2.4.0 |
| `icu_locale_fallback` | 2.4.0 |
| `icu_locale_fallback_data` | 2.4.0 |
| `icu_normalizer` | 2.4.0 |
| `icu_normalizer_data` | 2.4.0 |
| `icu_properties` | 2.4.0 |
| `icu_properties_data` | 2.4.0 |
| `icu_provider` | 2.4.0 |
| `icu_segmenter` | 2.4.0 |
| `icu_segmenter_data` | 2.4.0 |
| `litemap` | 0.8.3 |
| `potential_utf` | 0.1.6 |
| `tinystr` | 0.8.5 |
| `writeable` | 0.6.4 |
| `yoke` | 0.8.4 |
| `yoke-derive` | 0.8.4 |
| `zerofrom` | 0.1.8 |
| `zerofrom-derive` | 0.1.8 |
| `zerotrie` | 0.2.5 |
| `zerovec` | 0.11.9 |
| `zerovec-derive` | 0.11.7 |

### `Apache-2.0`（20）

| 包 | 版本 |
|---|---|
| `gpui` | 0.3.0 |
| `gpui-base` | 1.0.0 |
| `gpui-component` | 1.0.0 |
| `gpui-component-macros` | 1.0.0 |
| `gpui-kit` | 1.0.0 |
| `gpui-kit-assets` | 1.0.0 |
| `gpui-macros` | 0.3.0 |
| `gpui-pre-macros` | 0.3.16 |
| `gpui_derive_refineable` | 0.3.0 |
| `gpui_http_client` | 0.3.0 |
| `gpui_platform` | 0.3.0 |
| `gpui_platform_windows` | 0.3.0 |
| `gpui_refineable` | 0.3.0 |
| `gpui_renderer_d3d11` | 0.3.0 |
| `gpui_scheduler` | 0.3.0 |
| `gpui_shared_string` | 0.3.0 |
| `gpui_sum_tree` | 0.3.0 |
| `gpui_util` | 0.3.0 |
| `similar` | 2.7.0 |
| `unicode-linebreak` | 0.1.5 |

### `Unlicense OR MIT`（15）

| 包 | 版本 |
|---|---|
| `aho-corasick` | 1.1.5 |
| `byteorder` | 1.5.1 |
| `byteorder-lite` | 0.1.0 |
| `globset` | 0.4.22 |
| `ignore` | 0.4.35 |
| `jiff` | 0.2.46 |
| `jiff` | 1.1.1 |
| `jiff-core` | 0.1.8 |
| `jiff-core` | 1.1.1 |
| `jiff-tzdb` | 0.1.10 |
| `jiff-tzdb` | 1.0.0 |
| `jiff-tzdb-platform` | 0.1.3 |
| `jiff-tzdb-platform` | 1.0.0 |
| `memchr` | 2.8.4 |
| `winapi-util` | 0.1.11 |

### `MIT/Apache-2.0`（13）

| 包 | 版本 |
|---|---|
| `arraydeque` | 0.5.1 |
| `bitflags` | 1.3.2 |
| `core_detect` | 1.0.0 |
| `etagere` | 0.2.15 |
| `mac` | 0.1.1 |
| `qoi` | 0.4.1 |
| `quick-error` | 2.0.1 |
| `rustc-demangle` | 0.1.28 |
| `serde_urlencoded` | 0.7.1 |
| `shellexpand` | 3.1.2 |
| `svg_fmt` | 0.4.5 |
| `tendril` | 0.4.3 |
| `unicode-vo` | 0.1.0 |

### `BSD-3-Clause`（5）

| 包 | 版本 |
|---|---|
| `exr` | 1.74.3 |
| `lebe` | 0.5.3 |
| `sha1_smol` | 1.0.1 |
| `tiny-skia` | 0.12.0 |
| `tiny-skia-path` | 0.12.0 |

### `MIT OR Apache-2.0 OR Zlib`（4）

| 包 | 版本 |
|---|---|
| `raw-window-handle` | 0.6.2 |
| `zune-core` | 0.5.4 |
| `zune-inflate` | 0.2.54 |
| `zune-jpeg` | 0.5.15 |

### `Zlib OR Apache-2.0 OR MIT`（3）

| 包 | 版本 |
|---|---|
| `bytemuck` | 1.25.2 |
| `bytemuck_derive` | 1.12.1 |
| `tinyvec` | 1.13.3 |

### `0BSD`（2）

| 包 | 版本 |
|---|---|
| `enum-iterator` | 2.3.0 |
| `enum-iterator-derive` | 1.5.0 |

### `Apache-2.0/MIT`（2）

| 包 | 版本 |
|---|---|
| `flume` | 0.12.0 |
| `pollster` | 0.4.0 |

### `BSD-2-Clause OR Apache-2.0 OR MIT`（2）

| 包 | 版本 |
|---|---|
| `zerocopy` | 0.8.66 |
| `zerocopy-derive` | 0.8.66 |

### `BSD-3-Clause OR Apache-2.0`（2）

| 包 | 版本 |
|---|---|
| `moxcms` | 0.8.2 |
| `pxfm` | 0.2.2 |

### `MIT OR Zlib OR Apache-2.0`（2）

| 包 | 版本 |
|---|---|
| `miniz_oxide` | 0.8.9 |
| `miniz_oxide` | 0.9.1 |

### `Unlicense/MIT`（2）

| 包 | 版本 |
|---|---|
| `same-file` | 1.0.6 |
| `walkdir` | 2.5.1 |

### `Zlib`（2）

| 包 | 版本 |
|---|---|
| `foldhash` | 0.2.0 |
| `slotmap` | 1.1.1 |

### `(Apache-2.0 OR MIT) AND BSD-3-Clause`（1）

| 包 | 版本 |
|---|---|
| `encoding_rs` | 0.8.44 |

### `(MIT OR Apache-2.0) AND Unicode-3.0`（1）

| 包 | 版本 |
|---|---|
| `unicode-ident` | 1.0.27 |

### `0BSD OR MIT OR Apache-2.0`（1）

| 包 | 版本 |
|---|---|
| `adler2` | 2.0.1 |

### `Apache-2.0 OR BSL-1.0`（1）

| 包 | 版本 |
|---|---|
| `ryu` | 1.0.23 |

### `Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT`（1）

| 包 | 版本 |
|---|---|
| `rustix` | 1.1.6 |

### `BSD-2-Clause`（1）

| 包 | 版本 |
|---|---|
| `arrayref` | 0.3.9 |

### `BSL-1.0`（1）

| 包 | 版本 |
|---|---|
| `xxhash-rust` | 0.8.21 |

### `CC0-1.0`（1）

| 包 | 版本 |
|---|---|
| `notify` | 9.0.0 |

### `CC0-1.0 OR MIT-0 OR Apache-2.0`（1）

| 包 | 版本 |
|---|---|
| `dunce` | 1.0.5 |

### `MIT / Apache-2.0`（1）

| 包 | 版本 |
|---|---|
| `futf` | 0.1.5 |

### `MPL-2.0`（1）

| 包 | 版本 |
|---|---|
| `option-ext` | 0.2.0 |

---

## 如何重新生成

依赖变更后，在仓库根目录（Windows PowerShell 5.1 或 PowerShell 7）执行以下步骤。它使用 Cargo 自身的元数据与依赖树，不依赖额外工具。

1. 更新依赖并确认构建通过：

   ```powershell
   cargo update    # 或编辑 Cargo.toml 后 cargo build；版本变化会反映到 Cargo.lock
   cargo tree -p rw-app --target x86_64-pc-windows-msvc -e normal --prefix none --format "{p}"
   ```

2. 按下面的脚本重新计算第三方包及其许可证表达式。脚本读取 `cargo metadata` 的许可证字段，按表达式分组，并输出 `unknown - check` 标记缺少许可证的包：

   ```powershell
   $meta = (cargo metadata --format-version 1 --filter-platform x86_64-pc-windows-msvc | Out-String) | ConvertFrom-Json
   $lines = cargo tree -p rw-app --target x86_64-pc-windows-msvc -e normal --prefix none --format "{p}"

   $packages = @{}
   foreach ($p in $meta.packages) { $packages["$($p.name) $($p.version)"] = $p }

   $keys = New-Object System.Collections.Generic.HashSet[string]
   foreach ($line in $lines) {
       if ($line -match '^(\S+) v(\S+)') { [void]$keys.Add("$($Matches[1]) $($Matches[2])") }
   }

   $rows = foreach ($key in $keys) {
       $p = $packages[$key]
       if ($null -eq $p) { throw "missing metadata for $key" }
       if ($null -eq $p.source) { continue }   # 跳过 workspace 内部的 rw-* crate
       $license = 'unknown - check'
       if ($p.license) { $license = $p.license }
       [pscustomobject]@{ Name = $p.name; Version = $p.version; License = $license }
   }

   $rows | Group-Object License | Sort-Object @{ Expression = 'Count'; Descending = $true }, Name |
       ForEach-Object {
           "### ``$($_.Name)``（$($_.Count)）"
           foreach ($r in ($_.Group | Sort-Object Name)) { "| ``$($r.Name)`` | $($r.Version) |" }
       }
   ```

3. 用新结果替换本文档“第三方包列表”一节，并同步更新顶部的规模数字（包数、许可证表达式种数）与生成日期。
4. 人工复核：
   - 若出现 `unknown - check`，在该包的许可证确认之前不得进入分发版本，并在本文件中说明处理结果；**永远不要猜测或编造许可证**；
   - 若出现新的许可证类型（尤其是 copyleft 类），在“合规义务说明”中补充义务；
   - 检查新增包是否命中禁用依赖清单（WebView / CEF / Electron / tao / `gpui-fast*` 等，见 `docs/ARCHITECTURE.md` 第 3 节与 `docs/DECISIONS.md` D-001）；
   - 检查新 Apache-2.0 包是否带 `NOTICE` / `LICENSE` 文件（`.cargo/registry/src/<registry>/<name>-<version>/`），必要时更新义务说明。
5. 如在分发前使用 `cargo vendor` 或安装包脚本归档许可证文本，确保本文件的包列表与归档内容一致。

### 生成命令（本次生成时使用）

```powershell
cargo metadata --format-version 1 --filter-platform x86_64-pc-windows-msvc
cargo tree -p rw-app --target x86_64-pc-windows-msvc -e normal --prefix none --format "{p}"
```

统计口径：`cargo tree -e normal` 包含正常依赖与被 proc-macro 依赖引入的编译期 crate；`build.rs` 专用依赖（如 `cc`、`embed-resource` 若仅作为 build-dependencies）不在此口径内，但若它们同时出现在正常依赖图中则计入。发布前如需覆盖 `-e normal,build` 的完整构建图，可将第 2 步命令中的 `-e normal` 改为 `-e normal,build` 并同步更新本文件。
