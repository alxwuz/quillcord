# Quillcord: plan

A lightweight Discord client in Rust. Concord's Discord backend with a new Slint desktop UI.

## Decisions

### Base and license
- Fork [Concord](https://github.com/chojs23/concord) (GPL-3.0). Quillcord is GPL-3.0 too, in a public repo: `alxwuz/quillcord`.
- Keep Concord's backend files where they are (`src/discord`, `src/config`, `src/support`, `src/app`). `src/tui` is replaced by `src/gui` (Slint, `ui/app.slint`). Translation code stays in the backend with no UI, to keep upstream merges clean. Merge upstream Concord fixes regularly (`git fetch upstream && git merge upstream/main`; resolve `src/tui` conflicts by deleting).

### Platforms
- **v1: Windows only.** Windows 10 22H2 and 11, x64. ARM PCs run it under emulation.
- **v2: Linux, macOS, Android.**
- Linux is dropped until v2: no Linux CI, builds or tests. All live testing happens on the Windows PC or in Windows CI.
- Shipped as a single unsigned `quillcord.exe` on GitHub Releases. Data lives in `%APPDATA%\quillcord`. No installer, no auto-updater: one request at startup shows a notice when a new release exists.

### UI
- Slint with the software (CPU) renderer, no GPU.
- Discord-like layout: server rail, channel list, chat, member list.
- Dark and light themes, following the OS. No custom themes.
- English only.
- Fully keyboard-navigable and screen-reader accessible (AccessKit).
- Avatars, emoji and GIFs show their first frame and animate only on hover.
- Closing the window quits. Minimized, it keeps running and sends notifications. No tray icon.

### Resource budget
- **Under 25 MB of the app's own memory (the "Memory" column in Task Manager) and about 0% CPU when idle.** Scenario: one account logged in, about 20 servers, one text channel open, window visible, idle for 60 s. Total RSS is reported but doesn't fail the check.
- Measured in CI by `quillcord --bench-idle` (`scripts/idle-budget.ps1`): the real window and view code, filled from a synthetic READY payload (20 servers, 100 messages) with an idle Tokio runtime, and no network. It leaves out the gateway connection and TLS, so before each release also run a manual check against real Discord on the Windows PC. Build a fake Discord server only if the two numbers ever disagree.
- Measured fact: a bare Slint CPU-rendered window uses 2.4 MB of its own memory (17 MB RSS) and 0 CPU when idle.
- No message storage on disk. Messages are fetched when a channel opens, and only a capped number stay in memory.

### Accounts and login
- QR-code login only.
- Multiple accounts, switching between them with one connected at a time. Tokens are kept in Windows Credential Manager.
- Switching sits in a menu on the user panel at the bottom-left: "Add account" (QR) and "Log out" (deletes that token).

### Features in 1.0
- **Text:** servers, channels, DMs, threads, forum channels, announcement channels, polls (view and vote), send/edit/delete, replies, mentions, reactions, unread markers, search.
- **Media:** images, embeds, uploads and downloads, emoji and stickers, GIF picker (Klipy, from Concord).
- **Voice:** voice activity and push-to-talk with a global hotkey. Noise suppression is available but off by default.
- **Video:** watch streams and webcams, share your screen with system audio. Stage channels are listen-only. Video code runs only while in use.
- **Social and moderation:** friends and friend requests, status and custom status, delete others' messages, pin, timeout, kick and ban.
- **Notifications:** follow Discord's settings for each server and channel (default: mentions and DMs, honoring mutes), shown as native Windows notifications.

### Later
- **1.1:** send your own webcam.
- **v2:** Linux, macOS, Android, and a native ARM Windows build.
- **Never:** Activities, Shop and Quests, Nitro purchases, Now Playing detection and Rich Presence, translation. Server admin screens and profile editing stay in the official client.

### Development and testing
- Live testing on your Windows 11 PC through a Remote Control folder (e.g. `C:\dev\quillcord`), built locally with MSVC Rust and VS 2022 Build Tools (check they're installed).
- Use a spare Discord account until at least phase 2 is stable.

## Phases
1. **Skeleton:** strip Concord's TUI, Slint window, QR login, server and channel list, read and send text (newest 200 messages), and Windows CI with the idle-budget check.
2. **Text complete:** scroll-back, server folders, DMs, threads, forums, replies, edits, reactions, polls, unreads, search, notifications, multiple accounts.
3. **Media:** images, embeds, uploads, emoji and stickers, GIFs, within the memory budget.
4. **Voice:** join and leave, mute and deafen, devices, push-to-talk, noise suppression toggle.
5. **Video:** watch streams and webcams, screen share with system audio, stage listen-only.
6. **Release 1.0:** manual real-Discord memory check, then release the exe.

## Risks
- **Account bans:** Discord forbids automating user accounts, and third-party clients can be flagged.
- **25 MB is tight.** It's expected to hold for idle text use, not during video calls.
- Upstream Concord is Linux-first, so its Windows code paths may need fixes.
- Unsigned exe: Windows SmartScreen warns on first run.
