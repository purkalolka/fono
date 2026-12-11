# Study Copilot

Study Copilot is available from **Study** in the local Fono settings header on Linux. It opens a Gemini Live conversation about the code and notes in a laboratory profile. Replies are streamed as native audio. A session is started and stopped from the same page.

## Install and configure

Build Fono using the upstream Linux instructions in `README.md` and the checks in `TESTING.md`. Run `fono` to start the daemon and `fono config web` in a second terminal to open settings. Install `pactl` plus the PipeWire or PulseAudio client tools for your desktop audio server. Install `pdftotext` from Poppler, `bsdtar` from libarchive and `xsltproc` from libxslt if you import documents. Git is used for `.gitignore` rules when importing a directory.

Add a Gemini Developer API key through Fono's Gemini provider settings or `fono keys add GEMINI_API_KEY`. The daemon also recognizes `GEMINI_API_KEY` in its process environment. The **Проверить Gemini API** button verifies that the chosen model accepts a WebSocket setup without sending your materials or opening the microphone. Gemini 4 Live is the default for new Study Copilot profiles. You can explicitly select Gemini 3.8 Live or Gemini 3.1 Flash Live Preview in the profile. Check model availability and Free Tier quota in your Google AI Studio project.

## Use a profile

1. Open Fono settings and choose **Study**. Create a profile and describe the lab.
2. Add files or a folder. Text and code are stored locally as snapshots. PDF pages keep their numbers. DOCX imports include headings, paragraphs and tables. Review the extracted text and remove any file you do not want sent to Google.
3. Set the answer language, length, prompt, and optional current file or symbol. Select your microphone and output. Run the separate audio checks if needed. Enable voice interruption only with headphones.
4. Click **Запустить Voice Q&A** to open the microphone and the Live session. Speak naturally and ask follow-up questions. Use **Пауза**, **Продолжить**, **Прервать ответ** or **Остановить** from the Study page as needed.
5. The normal Fono assistant and global hotkeys are configured separately. During a study session, normal Fono hotkeys can also open their own capture path. Use the Study page to control the study session.

Profiles are kept under `$XDG_DATA_HOME/fono/study` or `~/.local/share/fono/study`. Exported profiles contain the material snapshots and preferences. The key stays in Fono's existing secret store. Audio is streamed to Gemini and is never saved by Study Copilot. The last session's transcript is saved locally only when enabled in its profile. Clear it from the profile page or delete the profile to remove its local data.

The app accepts up to 96 files, each up to 8 MiB, and at most 2 MiB of extracted profile text. The context estimate reserves half the model window for the conversation and rejects an over-budget session before opening the microphone. Shorten materials manually by removing files or importing the needed sections as text. Scanned PDFs require OCR before import. The initial text history can eventually be trimmed by Live context compression during especially long conversations.

The first release focuses on Voice Q&A. Structured mock defenses, explicit-request group discussion, and automatic code-symbol indexing are separate stages in the specification. A named output is pinned for the whole session, including reconnects. PipeWire playback requests that WirePlumber keep the stream on that device. On PulseAudio, Fono checks that the named sink is still present. Physical headphone and Bluetooth switching are part of the manual evaluation.
