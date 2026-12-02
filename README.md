# AI Usage Widget — native Rust edition

A Windows 10/11 taskbar widget that shows your real AI usage limits, with pixel pets. This is the native build of [AI Usage Widget](https://github.com/NithishRamamourthy/AI-Usage-Widget): Win32, Direct2D and DirectWrite, no PowerShell or WPF. It does what version 1.2.0 of the PowerShell widget does, in about **50 MB of memory and about 1% of one CPU core** while idle (the PowerShell widget: about 350 MB and 2–3%).

<p align="center">
  <img src="docs/media/card-space.gif" alt="The usage card in the Space theme" width="300">
  <img src="docs/media/card-christmas.gif" alt="The usage card in the Christmas theme" width="300">
</p>

## What it shows

- **Claude**: real 5-hour and weekly limits via `claude -p /usage` (needs the Claude Code CLI, signed in)
- **Antigravity**: real 5-hour and weekly quotas via `agy -p /usage` (needs the Antigravity CLI, signed in)
- **Codex**: real limits once Codex has replied in a session (shows `--` until then)
- **OpenChamber**: today's tokens and spend from OpenCode's own database

A pill on the taskbar shows the apps you are using right now; click it for the card.

| Terrarium | Mascots and bars | Rings | Capsules |
|---|---|---|---|
| <img src="docs/media/pill-terrarium.gif" alt="Terrarium pill with walking pets" width="200"> | <img src="docs/media/pill-mascot-bars.png" alt="Mascots and bars pill" width="200"> | <img src="docs/media/pill-rings.png" alt="Rings pill" width="200"> | <img src="docs/media/pill-capsules.png" alt="Capsules pill" width="200"> |

## Themes

Per-app colours, Classic, OLED black, Midnight, Mocha and Forest, plus five animated themes, or *By season* (Halloween in September–October, Christmas from November to 14 January). The sky row follows your real sunrise, sunset, moon phase and weather.

| Per-app | Halloween | Christmas |
|---|---|---|
| <img src="docs/media/card-auto.png" alt="Per-app colours" width="250"> | <img src="docs/media/card-halloween.png" alt="Halloween theme" width="250"> | <img src="docs/media/card-christmas.png" alt="Christmas theme" width="250"> |
| **Cyberpunk** | **Space** | **Ocean** |
| <img src="docs/media/card-cyberpunk.png" alt="Cyberpunk theme" width="250"> | <img src="docs/media/card-space.png" alt="Space theme" width="250"> | <img src="docs/media/card-ocean.png" alt="Ocean theme" width="250"> |

Two of them keep a secret for midnight (and for 21:17):

<p align="center">
  <img src="docs/media/halloween-secret.gif" alt="Halloween's midnight secret" width="300">
  <img src="docs/media/cyberpunk-secret.gif" alt="Cyberpunk's 21:17 secret" width="300">
</p>

## Clawd's panel

The ✦ on the card opens Clawd's panel:

<p align="center">
  <img src="docs/media/panel.png" alt="Clawd's panel" width="330">
  <img src="docs/media/reminder-popup.png" alt="Reminder pop-up" width="300">
</p>

- **Chat**: ask about your computer or for a reminder. Each message is a headless `claude -p` call in Clawd's folder (`%USERPROFILE%\Clawd`), read-only; a change comes as a script you see in full and approve with **Run** / **Refine** / **Not now**.
- **Reminders**: `tomorrow 10 call Alex`, `call Alex in 2 hours`, `mon 9:00 …`, in five languages. When one is due it pops up in the corner: put it off or mark it done.
- **Tasks**: recurring jobs Clawd runs in the background (`10m: check the inbox`, `09:00, 18:00: …`), telling you only what matters; they wait while your Claude usage is high.
- **Lists**, **Actions** (saved one-click commands) and **Tips** about this PC (low disk space, junk in Temp and caches, new startup apps, unused apps, a pending restart, memory or CPU hogs). The tips only read; nothing is changed.
- **Clawd's own session** (optional): a Claude Code session with Remote Control, so you can talk to him from your phone; the conversation shows in the panel.

## Settings

<p align="center"><img src="docs/media/settings.png" alt="Settings" width="420"></p>

Tabs for the look, the window, pets, apps, Clawd and a set of Claude Code's own `settings.json` options. English, Русский, Français, Português (Brasil) and Español. Everything is kept in `config.json` next to the exe.

## Install

1. Download `AIUsageWidget-Rust-<version>.zip` from [Releases](https://github.com/NithishRamamourthy/AI-Usage-Widget-Rust/releases) and unzip it anywhere.
2. Run `ai-usage-widget.exe`. No installer and no admin rights; to start it with Windows, put a shortcut in `shell:startup`.

The exe is not code-signed, so Windows SmartScreen may say "Windows protected your PC" the first time: click **More info > Run anyway**.

**Updates**: when a newer release is out, the card's version line offers it. A click downloads the release's `ai-usage-widget.exe`, swaps it in and restarts; your settings stay. Turn the check off in Settings > Window.

Only one copy runs at a time, and the PowerShell widget counts: exit one before starting the other.

## Privacy

Usage is read locally from the apps themselves. The widget contacts:

- **Weather**: Open-Meteo (met.no as fallback), and ipwho.is once per run for an approximate location. Off when the sky is set to each app's own sky; set `weatherLat` / `weatherLon` to skip the location lookup.
- **Service status**: status.claude.com and status.openai.com. Off in Settings > Window.
- **Updates**: this repository's releases on GitHub. Off in Settings > Window.
- **Claude Code version**: downloads.claude.ai, and GitHub for its changelog when an update is out.

Clawd's chat and tasks use your own Claude Code and your plan's limits.

## Build

Needs Rust (the `x86_64-pc-windows-gnu` or `-gnullvm` toolchain with MinGW / llvm-mingw on `PATH`, for `windres` and the linker).

```powershell
.\build.ps1 -Test -Smoke     # unit tests, release build, a short offline run
.\build.ps1 -Package         # dist\AIUsageWidget-Rust-<version>.zip and dist\ai-usage-widget.exe
.\build.ps1 -Run             # build and start it
```

The exe finds its `skins`, `themes` and prompt files beside itself or in a folder above it, so `target\release\ai-usage-widget.exe` runs from a checkout as is.

Smoke-test switches (with `AIW_SMOKE=1`): `AIW_OPEN_CARD=1`, `AIW_OPEN_SETTINGS=1`, `AIW_OPEN_PANEL=<tab>`, `AIW_SCENE_SECRET=halloween|cyberpunk`, `AIW_TEST_REMINDER=text|text`, `AIW_SCREENSHOT_DIR=<folder>` (saves each open window as a BMP when the run ends) `AIW_FRAMES_DIR=<folder>` (saves frames for animations) and `AIW_CLICK_ALL=settings` (clicks every Settings control through the normal mouse path, then exits; `AIW_CLICK_ONLY=<id>` for one control). The images above were made with them. A crash writes its reason and place to `widget-error.log` next to the exe.

### Source map

| File | What it does |
|---|---|
| `src/main.rs` | Message loop, windows, timers, single-instance lock |
| `src/render.rs` | Direct2D / DirectWrite drawing onto layered windows |
| `src/card_ui.rs`, `src/pill_ui.rs` | The usage card and the taskbar pill |
| `src/settings_ui.rs`, `src/panel.rs` | Settings and Clawd's panel (with the reminder pop-up) |
| `src/providers/` | Claude, Codex, Antigravity and OpenChamber |
| `src/mascot.rs`, `src/sky.rs`, `src/scenes.rs` | Pets, the real sky and weather, the animated themes |
| `src/clawd.rs`, `src/clawd_session.rs` | Chat and tasks engine; Clawd's own Remote Control session |
| `src/advisor.rs`, `src/when.rs` | PC tips; the reminder time parser |
| `src/online.rs`, `src/history.rs` | Service status, versions and self-update; the 7-day chart |
| `src/claude_settings.rs` | Claude Code's `settings.json` editor (backup first) |
| `src/i18n.rs` | Five languages |

## Credits

Based on [clawd-usage-winwidget](https://github.com/Enhed/clawd-usage-winwidget) by Enhed (MIT): Clawd, the skins, the themes and much of the behaviour come from it. Its licence and notice are in [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md). Clawd and Claude are Anthropic's; this project is not affiliated with Anthropic.

## Licence

[MIT](LICENSE).
