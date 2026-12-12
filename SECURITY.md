# Security policy

## Supported versions

Only the latest released version receives security fixes.

| Version | Supported |
| :--- | :--- |
| 0.8.x (latest) | ✅ |
| < 0.8 | ❌ |

## Reporting a vulnerability

Please **do not** open public issues for security concerns. Use GitHub's private reporting instead:

1. Go to the repository's **Security** tab.
2. Click **"Report a vulnerability"** to open a private security advisory.

Include: a description of the issue, reproduction steps or a proof of concept, affected versions, and the potential impact.

## Scope notes

- **Audio/video parsing is the primary attack surface.** SeamForge decodes untrusted files through `symphonia`, platform decoders (Windows Media Foundation, macOS `afconvert`), and optional system `ffmpeg`. Malformed-container reports are welcome; include the offending file if possible (or a minimized generator).
- The app is fully offline: it makes no network requests, has no telemetry, and only touches the filesystem through user-chosen paths (open/save dialogs) and decoder temp files (RAII-cleaned).
- The DSP engine runs in-process on user-provided audio; memory-safety-sensitive code paths are covered by the Rust type system and the E2E suite.

We aim to acknowledge reports within a few days and publish fixes through the normal release process.