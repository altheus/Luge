#!/bin/sh
# RUSTC_WRAPPER of the spool flavour: the crates that don't touch film data are compiled small
# (Thumb-2, optimised for size). What reads, decodes, feeds and draws keeps the ordinary flags.
# Host code (build scripts, macros) has no --target and stays as it is.
rustc=$1; shift
name= target=
for a in "$@"; do
  case $p in --crate-name) name=$a;; --target) target=$a;; esac
  p=$a
done
[ "$target" = armv7-unknown-linux-gnueabi ] || exec "$rustc" "$@"
case $name in
  plx_media|plx_net|plx_play_feed|plx_media_codecs|plx_playback_contract|plx_gfx|plx_ui|plx_appkit|plx_base|plx_machine|\
  read_ahead|dolby_vision|bitstream_io|crc32fast|hashbrown|zune_*|png|fdeflate|miniz_oxide|flate2|memchr|libc|image) exec "$rustc" "$@";;
esac
exec "$rustc" "$@" -C opt-level=s -C target-feature=+thumb-mode
