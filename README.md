# Quillcord

A lightweight Discord client for Windows, written in Rust. Quillcord is a fork of
[Concord](https://github.com/chojs23/concord) that keeps Concord's Discord
backend and replaces its terminal UI with a [Slint](https://slint.dev) desktop
window drawn by the CPU renderer.

The goal is a client that stays under 25 MB of its own memory and close to 0%
CPU when idle. See [PLAN.md](PLAN.md) for scope, platforms and phases.

> **Warning:** Discord's terms forbid third-party clients and automating user
> accounts, and accounts that use them can be flagged. Use a spare account.

## Status

Phase 1 (skeleton), in progress:

- [x] Concord backend imported with full history; TUI and translation removed
- [x] Slint window with dark/light themes that follow Windows
- [x] QR-code login, token kept in Windows Credential Manager
- [x] Server rail, channel list, reading and sending text
- [x] Windows CI (fmt, clippy, tests, release build)
- [ ] Fake Discord server replaying recorded gateway data
- [ ] Memory check in CI against the fake server

## Building

Windows 10 22H2 or 11, x64. You need:

- Rust (MSVC toolchain): `rustup default stable-x86_64-pc-windows-msvc`
- Visual Studio 2022 Build Tools with the C++ workload (includes CMake)
- LLVM, for `libclang`: `winget install LLVM.LLVM`
- NASM: `winget install NASM.NASM`

BoringSSL is built from source, so CMake, NASM and libclang must be findable:

```powershell
$env:LIBCLANG_PATH = "C:\Program Files\LLVM\bin"
$env:PATH = "C:\Program Files\NASM;$env:PATH"
cargo build --release
```

If CMake is not on `PATH`, run the build from a "Developer PowerShell for VS 2022".
The exe lands in `target\release\quillcord.exe`.

## Data

Everything lives in `%APPDATA%\quillcord`: `config.toml`, `quillcord.log`, and
fallback credentials if Credential Manager is unavailable. Messages are never
written to disk.

Environment variables for development:

- `QUILLCORD_TOKEN`: use this token instead of logging in
- `QUILLCORD_DEBUG=1`: verbose logging
- `QUILLCORD_LOG_FILE`: log somewhere other than the default

## Staying in sync with Concord

Concord is the `upstream` remote. Backend files stay where Concord keeps them so
upstream fixes merge cleanly:

```powershell
git remote add upstream https://github.com/chojs23/concord.git
git fetch upstream
git merge upstream/main
```

Expect conflicts only in files Quillcord changed: `src/app*`, `src/main.rs`,
`src/lib.rs`, `src/support/{paths,token_store,version_check}.rs` and `Cargo.toml`.
Anything under `src/tui` or `src/translation` that upstream touches can be deleted
again.

## License

GPL-3.0-only, like Concord. See [LICENSE](LICENSE). Concord is copyright
chojs23 and its contributors.
