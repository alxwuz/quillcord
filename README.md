# Quillcord

A lightweight Discord client for Windows, written in Rust with a [Slint](https://slint.dev)
UI and no GPU or web engine. Its goal is under 25 MB of memory and about 0% CPU while idle.

Status: early development (phase 1 of [the plan](PLAN.md)). Not ready for daily use.

> **Account risk:** Discord's rules forbid automating user accounts, and third-party
> clients can be flagged. Use a spare account while Quillcord is in development.

## Building (Windows 10/11 x64)

Needs Rust (MSVC toolchain), Visual Studio 2022 Build Tools with the C++ desktop
workload and Windows SDK, plus CMake, LLVM and NASM (`choco install cmake llvm nasm`).

```powershell
$env:LIBCLANG_PATH = "$env:ProgramFiles\LLVM\bin"
cargo build --release
./scripts/idle-budget.ps1   # checks the memory and idle CPU budget
```

## Credits

Quillcord's Discord backend comes from [Concord](https://github.com/chojs23/concord)
by chojs23, a terminal Discord client. Quillcord replaces Concord's terminal UI with a
desktop one and merges upstream Concord fixes regularly.

## License

GPL-3.0-only, the same as Concord. See [LICENSE](LICENSE).
