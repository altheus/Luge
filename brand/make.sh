#!/bin/bash
# Render the local mark and the player's OFL Inter Bold outlines.
set -eu
cd "$(dirname "$0")"
exec uv run --offline --no-project --with fonttools==4.69.1 --with cairosvg==2.9.1 python make.py
