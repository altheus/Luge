"""Reproduce Luge's two C1 sandbox path substitutions and verify both plugins."""
from hashlib import sha256
from pathlib import Path
import sys

UPSTREAM = 'e008b8d8b3c95b2a5f9031eb89872472172a88cc849b4999eec233a6dc1a8373'
C1 = '4d99b393c1c2960c19ca89a77675d1c3302f77651c33edda9789de7e93302407'
MODERN = '674208ce7134040f0c3b2e34d70bf9eb7069c797b051d591571dae6ade86085e'


def verify(data, expected):
    if sha256(data).hexdigest() != expected:
        raise ValueError(f'Expected SHA-256 {expected}')


def replay(original, modern):
    verify(original, UPSTREAM)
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
