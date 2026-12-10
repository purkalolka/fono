# Fono Study Copilot

Upstream: [`bogdanr/fono@bb20323aa7f379e90f49f063341ba9fc7f96ae29`](https://github.com/bogdanr/fono/commit/bb20323aa7f379e90f49f063341ba9fc7f96ae29), Fono 0.23.0. Fork: [`purkalolka/fono`](https://github.com/purkalolka/fono). Development branch: `feature/study-copilot`.

## Upstream architecture

Fono ships a single Rust daemon/CLI from its Cargo workspace. `fono-core` owns paths, TOML configuration, secret resolution, and the cloud provider catalogue. `fono-net` serves the browser settings and history pages on the daemon's local port with HTML, CSS, and vanilla JavaScript embedded in the binary. Daemon hooks connect the HTTP handlers to settings, secrets, audio, and other application services.

The global F8 hotkey drives the regular assistant. `fono-assistant` has both a staged pipeline and `gemini_live.rs`, which sends mono 16 kHz PCM and receives streamed 24 kHz PCM over a WebSocket. The client already handles server-side VAD, voice configuration, transcripts, and interruptions. `fono-audio` supplies the capture and playback engines. Linux distribution builds use PipeWire and PulseAudio command-line clients. Upstream stores assistant transcripts separately and can verify a speaker, but does not reliably distinguish multiple participants in a full-duplex conversation.

## Study Copilot

The Study Copilot page shares the settings shell and daemon. A local study profile holds its own prompt, response preferences, and material snapshots. Imports come from browser-selected files. The daemon extracts document text, assigns source IDs, retains PDF page and source line references, and builds the initial context before opening the microphone. The page shows the exact profile materials selected for transmission and the estimated context size.

The study session reuses the Gemini Live audio encoding, frame decoding, endpoint, and provider credentials. Study sends source text as initial Live history and configures a separate system instruction with no tool declarations. Resumption takes precedence on reconnect. A fresh connection seeds the profile and a bounded recent history. Study captures audio only after an explicit start and uses a separate output stream to route and cancel study audio without affecting regular assistant playback.

## Compatibility

- Gemini 4 Live (`gemini-4-live`) is the study default. The catalogue also allows explicit Gemini 3.8 Live and Gemini 3.1 Flash Live Preview selection. The configured upstream default is preserved for existing installations. Each model gets its supported setup parameters.
- Linux document import uses `pdftotext` (Poppler) plus `bsdtar` (libarchive) and `xsltproc` (libxslt). These are runtime tools for document import. They add no shared-library dependency to Fono. File size, subprocess runtime, and extracted output are bounded.
- Study's HTTP endpoints are for the local settings page. The daemon rejects remote study requests and cross-origin browser writes. Existing secrets stay in Fono's secret store and never appear in profile JSON.
- Check the release build and the upstream size budget independently of the functional tests. Real model availability, audio devices, and latency require an interactive machine and an authorized Gemini API key.

Protocol references: [Gemini models](https://aistudio.google.com/docs/live-api/capabilities#model-comparison), [Live WebSocket reference](https://aistudio.google.com/api-reference/live), [session management](https://aistudio.google.com/docs/live-api/session-management).

## Baseline verification

The detached worktree at the upstream commit passed formatting. The first build with Cargo's Git CLI fetch hit HTTP 403 on the pinned Whisper submodule. Cargo's built-in Git transport fetched the same revision successfully. The first test build then stopped at the missing static OpenMP archive on this Arch Linux host. The subsequent baseline build and test use the verified upstream ONNX runtime and a project-local `libgomp.a` extracted from Debian's GCC 14 development package. The source and dependency revisions are the same in both runs.

One baseline retry also triggered CMake to invalidate a cached compiler on switching from `cc` to `gcc`. Whisper's fallback CMake configuration attempted an install under `/usr/local` and was rejected by normal filesystem permissions. The build was retried with consistent compiler settings and the application version continued to use Cargo's private build directories.

With the local toolchain prerequisites in place, the upstream unit and integration test run completed with 2,270 passing, 28 ignored, and zero failures.
