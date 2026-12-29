"""Use the supplied launcher exports as-is. The native startup owns the splash."""
from pathlib import Path
import shutil
import struct

BRAND = Path(__file__).resolve().parent
ART = BRAND / "straight-diamond"
STYLES = ("text-on", "text-off")
COLORS = {"midnight": "#10121D", "silo": "#010D9F", "black": "#050506"}
DEFAULT_STYLE = "text-on"
DEFAULT_COLOR = "midnight"
SIZES = {"icon.png": 80, "largeIcon.png": 130, "icon512.png": 512}


def launcher(style=DEFAULT_STYLE, color=DEFAULT_COLOR):
    """Return one complete webOS set, without changing the project's defaults."""
    if style not in STYLES or color not in COLORS:
        raise ValueError("Unknown Luge launcher style or color")
    folder = ART / style / color
    files = {}
    for name, size in SIZES.items():
        path = folder / f"{size}.png"
        if path.resolve() != path or not path.is_file():
            raise ValueError(f"Missing regular launcher file {path.name}")
        with path.open("rb") as stream:
            header = stream.read(26)
        if (header[:16] != b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR"
                or header[16:] != struct.pack(">IIBB", size, size, 8, 6)):
            raise ValueError(f"Expected {size} x {size} RGBA launcher icon for {name}")
        files[name] = path
    return files


def sync():
    """Refresh the default loose icons for designers and local tools."""
    files = launcher()
    vector = ART / DEFAULT_STYLE / DEFAULT_COLOR / "launcher.svg"
    (BRAND / "png").mkdir(exist_ok=True)
    for name, path in files.items():
        shutil.copyfile(path, BRAND / "png" / name)
    for name in ("launcher.svg", "icon.svg"):
        shutil.copyfile(vector, BRAND / name)


if __name__ == "__main__":
    sync()
