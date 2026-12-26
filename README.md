<h1 align="center">Koharu (soluna fork)</h1>

<p align="center">Enhanced ML-powered manga translator in <b>Rust</b> — with multi-endpoint LLM configuration, side-by-side source comparison, and global layout policies.</p>

<p align="center">
  <b>English</b> | <a href="README.zh-CN.md">简体中文</a>
</p>

<p align="center">
  <a href="https://github.com/soluna/koharu/releases">Releases</a> ·
  <a href="https://github.com/soluna/koharu/issues">Issues</a> ·
  <a href="https://github.com/koharu-rs/koharu">Upstream (koharu-rs/koharu)</a>
</p>

> [!NOTE]
> This repository is a personal / community fork based on [**koharu-rs/koharu `v0.127.3`**](https://github.com/koharu-rs/koharu/releases/tag/0.127.3) (`MIT OR Apache-2.0`). It retains upstream attribution and dual licensing. This build reads older 1.x projects, including 1.4.0. The first successful write upgrades a project to **1.8.0**. Keep a copy to work with earlier builds.

---

## What's New in This Fork

| Area | Enhancements over upstream `v0.127.3` |
| --- | --- |
| **Generic Multi-Endpoint LLM Configuration** | Add any number of API endpoints across **OpenAI Chat / Responses, Anthropic, Gemini, relays, and local servers** (Ollama / LM Studio). Enter arbitrary model IDs manually, attach custom headers and session-key mappings (header or body, e.g., OpenCode Go), discover models from `/models`, and ping-test any draft profile before saving. Built-in local GGUF models are grouped in a collapsible section. All 4 upstream sign-ins (**ChatGPT, GitHub Copilot, Grok, Google Antigravity**) are preserved. |
| **Side-by-Side Source Comparison** | Toggle a synchronized source-page preview pane right next to the active canvas, following pan, zoom, and rotation in real time. Coexists with upstream's Hold Show Original shortcut. |
| **Project Glossary, Chinese Punctuation Normalization & Per-Project Translation Profiles** | Stores per-project glossary entries, style presets (`Default` / `Natural` / `Faithful` / `Light novel`), honorifics and SFX policies (`Keep original` skips SFX blocks completely), custom instructions, and Chinese punctuation rules in a sidecar `<project>.khr.translation.json` file. Supports proper-noun candidate discovery, page-prioritized prompt injection, previewed single-pass batch glossary apply, and undoable Chinese punctuation normalization. |
| **Typography & Layout Complements** | Built on top of upstream `v0.127.3`'s native `Kernel × Script` font matrix, live-drag leading/tracking/border-width, Saved Styles, Find & Replace, and Free Transform: adds **global default layout policies** (direction, alignment, line height, tracking in thousandths of an em, balloon inset, stroke policy/color/width), **one-click Re-layout Page** (undoable, no LLM call), **frame fit / anchor / balloon inset** controls, **precise rotation** (preserving 3×3 perspective transforms), **block-level Keep Original** toggle (hides block without erasing translation or cleanup), and **Apply Style to Page**. |
| **Resume a chapter** | Ask the built-in Agent or an [MCP client](.agents/skills/koharu-manga/references/batch-recovery.md) to continue unfinished pages. Review the planned blocks first. Reopening preserves original lettering decisions, linked notes and confirmed text-free pages. |
| **Signed desktop updates** | Windows x64 and Apple Silicon builds check this fork's [dev-latest release](https://github.com/soluna/koharu/releases/tag/dev-latest) on startup or via **Help → Check for Updates**. Koharu verifies the download and its signed version before offering to install and restart. [Release guide](docs/self-updates.md) |

---

## Core Features (from Upstream `v0.127.3`)

- **Project & Format Management**: Import PNG, JPEG, WebP, AVIF, JPEG XL, CBZ, CBR, and PDF; export PNG, JPEG, WebP, AVIF, JPEG XL, CBZ, PDF, and layered editable PSD (`craft-psd`).
- **Detection, Layout & OCR**: Finds panels, speech bubbles, text, and SFX with glyph masks; supports **PaddleOCR-VL 1.8 (manga fine-tune)**, Manga OCR AR, Baberu OCR, and Hayai OCR.
- **Inpainting**: Source-text removal via **LaMa**, **FLUX.3 Image Klein**, **Qwen-Image 2.1 Turbo / Uncensored**, and Ideogram 4.6.
- **Local & Cloud LLMs**: Built-in local GGUF inference (Index-Translate, PLaMo 3 Translate, Sakura 14B, Qwen 3.5/3.6/3.8, Gemma 4, Muse Glimmer 1.5, etc.), subscription sign-ins, and custom multi-endpoint API profiles.
- **GPU Canvas & Typesetting**: `Kernel × Script` font mapping, vertical CJK & RTL layout, live-drag typography fields, Saved Styles, rulers/grid snapping, perspective/distort text transforms, Find & Replace, and multi-select context menus.
- **Agent & MCP**: Built-in agent workflow and local MCP server for automation.

---

## Hardware Acceleration

- **CUDA** (Windows / Linux): NVIDIA Turing+ GPUs (CUDA 13.0+ compatible drivers).
- **ROCm / HIP** (x86-64 Windows / Linux): Supported AMD GPUs.
- **Metal** (macOS): Apple Silicon Macs.
- **Vulkan** (Windows / Linux): Cross-vendor fallback (some models may fall back to CPU).

---

## Installation

Install the current version linked in the [dev-latest release notes](https://github.com/soluna/koharu/releases/tag/dev-latest). Builds through `0.127.3` require this manual step once. For future updates, close your project and wait for running tasks to finish before downloading.

- **Windows x64**: `*-setup.exe` (NSIS installer)
- **macOS Apple Silicon (ARM64)**: `*.dmg`

> [!TIP]
> macOS builds from GitHub Actions are unsigned. If Gatekeeper reports the app as damaged or from an unidentified developer after moving it to `/Applications`, clear the quarantine attribute:
> ```bash
> xattr -cr /Applications/Koharu.app
> ```

---

## Building from Source

### Prerequisites
- **Rust** (2024 edition, `1.97+`)
- **Bun** (`1.4+`)
- **CMake**
- **NASM** (required on Windows and Linux for AVIF x86 assembly)
- **Linux system packages** (Ubuntu 24.04): `libgtk-4-dev build-essential llvm curl wget file libxdo-dev libssl-dev libayatana-appindicator3-dev librsvg2-dev nasm`

### Commands
```bash
git clone https://github.com/soluna/koharu.git
cd koharu
bun install
bun run dev        # Development mode
bun run tauri build # Production installer bundle
```

If you edit any Rust Tauri command signatures or types, regenerate the TypeScript IPC bindings:
```bash
cargo run -p koharu-desktop --bin ipc
bun x oxfmt packages/ipc/src/protocol.ts
```

---

## Privacy & Local-First Design

- **No telemetry by default**: Sentry reporting is compiled out unless `SENTRY_DSN` is explicitly provided at build time.
- **Encrypted credentials**: API keys and subscription tokens are stored locally in `secrets.age`, encrypted via your OS credential store. They are never logged, committed, or sent to any third party other than the endpoint you configure.
- **Local-first models**: Detection, OCR, inpainting, and GGUF translation run entirely on your machine. Remote LLM calls occur only when you configure and select a remote endpoint or subscription.

---

## License & Acknowledgments

This project is dual-licensed under the **MIT License** ([LICENSE-MIT](LICENSE-MIT)) or the **Apache License 2.0** ([LICENSE-APACHE](LICENSE-APACHE)), at your option.

All core architecture, vision/ML pipelines, renderer, and upstream features are created and maintained by **Mayo Takanashi** and the contributors of [**koharu-rs/koharu**](https://github.com/koharu-rs/koharu). Individual ML models and fonts follow their respective upstream licenses.
