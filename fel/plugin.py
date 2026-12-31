"""Reproduce Luge's two C1 sandbox path substitutions and verify both plugins."""
from hashlib import sha256
from pathlib import Path
import sys

LEGACY = 'd215f299562d7b4113cec1fdd856175caada144932e24eb730e11268c0602faf'
C1 = 'a37913934b455246b424b20610e67d9b070f2a5c58d39ca0483e13a7e5433684'
MODERN = '03cd876e6d786dff068ffdbfaf4472bae77289462523b77006e6e170df721dbb'


def verify(data, expected):
    if sha256(data).hexdigest() != expected:
        raise ValueError(f'Expected SHA-256 {expected}')


def replay(original, modern):
    verify(original, LEGACY)
    verify(modern, MODERN)
    data = original
    for old in (b'/run/dts25/fel\0', b'/run/dts25/fel.log\0'):
        if data.count(old) != 1:
            raise ValueError('Expected one occurrence of each C1 path')
        data = data.replace(old, old.replace(b'/run/dts25/', b'/tmp/plfel/'))
    if len(original) != len(data) or sum(a != b for a,b in zip(original,data)) != 16:
        raise ValueError('Unexpected C1 changes')
    verify(data, C1)
    return data


def read_plugin(path):
    if path.is_symlink() or not path.is_file():
        raise ValueError("Expected a regular FEL plugin file")
    return path.read_bytes()


def stage(legacy, modern, app):
    newer = read_plugin(modern)
    patched = replay(read_plugin(legacy), newer)
    for name, data in (("libgstdovifel.so", patched), ("fel/gst124/libgstdovifel.so", newer)):
        target = app / name
        target.parent.mkdir(parents=True, exist_ok=True)
        with target.open("xb") as f:
            f.write(data)


if __name__ == "__main__":
    if len(sys.argv) != 4:
        raise SystemExit("usage: plugin.py LEGACY MODERN APP_DIRECTORY")
    stage(*map(Path, sys.argv[1:]))
