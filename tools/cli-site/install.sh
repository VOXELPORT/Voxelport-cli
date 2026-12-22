#!/bin/sh
# The VoxelPort terminal app is closed. This used to install it from https://cli.voxelport.in
printf '%s\n' \
    'The VoxelPort terminal app is closed, so there is nothing to install.' \
    '' \
    'For a server you already run, use the VoxelPort agent:' \
    '    curl -fsSL https://cli.voxelport.in/agent/install.sh | sh' \
    'On Windows, the VoxelPort app makes and runs a server for you: https://voxelport.in' >&2
exit 1
