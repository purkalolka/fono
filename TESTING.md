# Study Copilot testing

## Linux build

The Fono build uses Clang, CMake, GCC's static OpenMP archive and the upstream pinned ONNX Runtime. On Debian or Ubuntu, use the build packages in `.github/workflows/ci.yml`. Study Copilot also needs `pactl`, `pw-cat` and `pw-play` for PipeWire, or `parec` and `paplay` for PulseAudio. File extraction uses `pdftotext`, `bsdtar` and `xsltproc`. Folder import with `.gitignore` rules uses Git.

```sh
export ORT_LIB_LOCATION="$(sh scripts/fetch-onnxruntime.sh)"
nice -n 10 cargo fmt --all -- --check
nice -n 10 cargo check --workspace
nice -n 10 cargo clippy --workspace --all-targets -- -D warnings
nice -n 10 cargo test --workspace
nice -n 10 cargo build --release
nice -n 10 ./tests/check.sh --size-budget
```

On an Arch Linux build host without `libgomp.a`, put a compatible static archive from your toolchain's distribution package in a private directory and include that directory in `LIBRARY_PATH` for the Cargo invocation. `gcc --print-file-name=libgomp.a` should resolve to the absolute archive path. The rest of the system toolchain can stay as installed.

## Automated checks

```sh
nice -n 10 cargo test -p fono-assistant gemini_live::study
nice -n 10 cargo test -p fono --lib study::
node --check crates/fono-net/src/web_settings/assets/study.js
```

The local mock sends setup completion, audio, interruption, a malformed audio part, a resumption handle and GoAway, then checks that the resumed connection receives no duplicate profile context. Additional mock cases cover authorization failure and quota exhaustion. The profile tests exercise persistence, Russian text in Windows-1251, source line numbering, nested Git ignore rules, secrets, malformed files, PDF pages and DOCX tables and headings.

The browser scenario exercised profile creation and saving, model selection, source import, and the missing-key error in headless Chromium against a local stub. The same scenario passed against a compiled Fono daemon in isolated XDG directories. That run also selected audio devices, imported PDF and DOCX files through the page, verified the extracted previews, and checked that the model, devices and materials were persisted locally. It also verified profile duplication, JSON export and re-import, deletion, and the empty transcript default.

## Opt-in voice evaluation

Use the ignored setup check only with an authorized Free Tier project.

```sh
nice -n 10 cargo test -p fono-assistant live_models_accept_study_setup -- --ignored
```


Use a Google AI Studio project with an authorized Gemini Developer API key and a Free Tier quota. Save the key through Gemini provider settings or supply `GEMINI_API_KEY` to the daemon process. Open the **Study** page in local Fono settings. Under **Gemini Live и звук**, run the connection, microphone and headphone checks. Import the `Array` source files and `oop.md` from `crates/fono/tests/fixtures/study`. Review the materials shown on the page before starting Voice Q&A.

Try Gemini 4 Live first and choose Gemini 3.8 Live explicitly for the fallback run. Complete the questions in `EVALUATION.md` in one conversation. Use a second session with the PDF and DOCX fixtures and a longer local document to verify context ingestion. Temporarily disconnect the network between questions, reconnect, and ask a follow-up about a previous answer. Unplug the selected headphones mid-response and verify that playback stops. Check the indicator and microphone device in each of listening, paused, reconnecting and stopped states. Stay on the Study page while testing. A missing page heartbeat closes capture and the session.

The page reports milliseconds from its local estimate of the end of speech to the first PCM received and the first write to the system audio client, plus response generation duration. For actual audible latency, capture a separate loopback measurement on a consented test run and compare the last spoken sample against the first reply audio sample. Record at least 20 queries per model and compute median and P95 from those observations. Run measurements at normal priority.

## Local verification results

On Linux x86-64, formatting, workspace checking and Clippy with `-D warnings` passed. `cargo test --workspace --locked --no-fail-fast` completed with 2,279 passed, 32 ignored and zero failures, including doctests. Upstream's `--tests --lib` baseline had 2,270 passed and 28 ignored. The study WebSocket tests used a local server. The opt-in model tests were ignored because the Gemini key was unavailable.
