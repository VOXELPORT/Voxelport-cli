<div align="center">

<img src="https://voxelport.in/logo.png" width="100" alt="VoxelPort" />

# VoxelPort CLI

**Create, run and share a Minecraft server from a terminal.**

[![Website](https://img.shields.io/badge/Website-voxelport.in-5FAE3B?style=flat-square)](https://voxelport.in)
[![Discord](https://img.shields.io/badge/Discord-Join-5865F2?style=flat-square)](https://discord.gg/JAUfmey2fP)
[![License: MIT](https://img.shields.io/badge/License-MIT-5FAE3B?style=flat-square)](https://github.com/VOXELPORT/Voxelport-cli/blob/main/LICENSE)

<a href="https://discord.gg/JAUfmey2fP">Discord</a>

</div>

> [!IMPORTANT]
> **The terminal app is closed.** It gets no more releases, fixes or downloads. For a server you already run, use the
> [VoxelPort agent](https://cli.voxelport.in/agent/). On Windows, the [VoxelPort app](https://voxelport.in) makes and runs a server for you.
> What follows describes the app as it last was.

A terminal app for **Linux** and **Windows**. Create, run and share a Minecraft server without leaving the terminal. It uses the same core as the desktop app: servers, backups, add-ons, accounts and the relay tunnel.

Relays in **India**, **Europe** and **Los Angeles**: the app picks the closest one by itself, so friends anywhere get a low ping.

## What it does

- **Make a server** (Paper, Fabric or Vanilla) in a few keys. The right Java is downloaded for you.
- **Make it public** with one key: friends join with plain Minecraft, no port forwarding. Java and Bedrock (Geyser).
- **Auto-sleep:** an empty public server stops by itself and starts again when someone joins. The address stays.
- **Automatic backups** while people play and when the server stops, made safely while it runs. Keep as many as you like and restore with one key.
- **A live dashboard:** status, players online, uptime, the public address and a coloured console.
- **Control it from your phone:** once signed in, your running server shows on web.voxelport.in, where you can start, stop, restart, kick and watch the console. Only you, and free.
- Players and whitelist, server settings, plugins and mods from Modrinth, a file editor and custom addresses.

Set `NO_COLOR=1` for a plain black-and-white screen.

## Install

Linux (x86-64, ARM64):

```bash
curl -fsSL https://cli.voxelport.in/install.sh | sh
```

Windows (PowerShell):

```powershell
irm https://cli.voxelport.in/install.ps1 | iex
```

Then type `vp`. How to use it: [voxelport.in/terminal](https://voxelport.in/terminal)

## For developers

```bash
cargo test
cargo build --release -p voxelport-tui
```

| Folder | What it is |
|---|---|
| `crates/voxelport-tui` | the terminal app |
| `crates/voxelport-core` | servers, backups, add-ons, accounts, the relay tunnel |
| `tools` | installers, the download site and publishing |

Linux releases are static (`--target x86_64-unknown-linux-musl` or `aarch64-unknown-linux-musl`). Publish a folder holding the three builds with `bash tools/publish-cli.sh <folder>`.

Related: [VoxelPort-App](https://github.com/VOXELPORT/VoxelPort-App) · [voxelport-agent](https://github.com/VOXELPORT/voxelport-agent) · [relay](https://github.com/VOXELPORT/relay)

---

<div align="center">
<sub>Not affiliated with Mojang or Microsoft. Minecraft is a trademark of Mojang AB.<br />Made by <a href="https://github.com/trazhub">trazhub</a> · <a href="https://voxelport.in">voxelport.in</a></sub>
</div>
