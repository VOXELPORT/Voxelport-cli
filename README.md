# VoxelPort

Create, run and share a Minecraft server from a terminal, on Linux or Windows. Friends join without port forwarding.

Linux (x86-64, ARM64):

    curl -fsSL https://cli.voxelport.in/install.sh | sh

Windows (PowerShell):

    irm https://cli.voxelport.in/install.ps1 | iex

Then type `vp`. How to use it: https://voxelport.in/terminal

## Layout

| Folder | What it is |
|---|---|
| `crates/voxelport-tui` | the terminal app |
| `crates/voxelport-core` | servers, backups, add-ons, accounts, the relay tunnel |
| `tools` | installers, the download site and publishing |

## Build and test

    cargo test
    cargo build --release -p voxelport-tui

Linux releases are static (`--target x86_64-unknown-linux-musl` or `aarch64-unknown-linux-musl`). Publish a folder holding
the three builds with `bash tools/publish-cli.sh <folder>`.

The relay is in https://github.com/VOXELPORT/relay.
