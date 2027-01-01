"""Build the Luge IPK from the exported tree and its compiled output."""
import argparse
import hashlib
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

root = Path(__file__).resolve().parent
sys.path.insert(0, str(root))
sys.path.insert(0, str(root / "plyn/ci"))
import mkipk
from brand import make as artwork

APP_ID = "io.github.altheus.luge"
CAPTION = "Luge for LG webOS TVs"
version = (root / "brand/version").read_text().strip()
player = root / "plyn"
pkg = player / "pkg"

def build(out, legacy, modern, work, *, icon_style=artwork.DEFAULT_STYLE,
          icon_color=artwork.DEFAULT_COLOR, international=False):
    icons = artwork.launcher(icon_style, icon_color)
    tree = work / "root"
    app = tree / "usr/palm/applications" / APP_ID
    app.mkdir(parents=True)
    package = tree / "usr/palm/packages" / APP_ID
    package.mkdir(parents=True)
    def copy(path, name=None):
        target = app / (name or path.name)
        if path.is_symlink() or not path.is_file():
            raise ValueError(path.name)
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(path, target)
    copy(out / "luge.small", "plxnative")
    (app / "plxnative").chmod(0o755)
    for name in ("libass-plx.so.0","libavcodec-plx.so.63","libavformat-plx.so.63","libavutil-plx.so.61"):
        copy(out / name)
    subprocess.run([sys.executable, "-IB", root / "fel/plugin.py", legacy, modern, app], check=True)
    for name in ("LICENSE","LUGE-NOTICES.md","FEL-NOTICE.md"):
        copy(root/name)
    for name in ("LICENSING.md","THIRD-PARTY-NOTICES.md"):
        copy(player/name)
    for path in [player/"LICENSE",player/"TRADEMARKS.md",*sorted((player/"licenses").glob("*.txt")),root/"notices/Luge.txt"]:
        copy(path, "licenses/"+path.name)
    for name in ("OFL.txt","OFL-subtitle-fonts.txt","subfont-arimo-bold.ttf","le-roots.pem"):
        copy(pkg/name)
    for font in sorted((root/"app").glob("appfont*.ttf")):
        copy(font)
    copy(root/"i18n/LICENSE", "licenses/Silo-translations.txt")
    if international:
        copy(pkg/"appfont-cjk.ttf")
    copy(pkg/"fonts/subs/manifest.json","fonts/subs/manifest.json")
    for weight in ("regular", "medium", "semibold", "bold", "black"):
        copy(pkg/f"inter-{weight}.otf")
    for font in sorted((pkg/"fonts/subs").glob("*.ttf")):
        copy(font, "fonts/subs/"+font.name)
    for name, path in icons.items():
        copy(path, name)
    copy(root / "brand/png/splash.png")
    label = "-international" if international else ""
    (app/"build.txt").write_text(f"v{version}-rc.2.3{label}\n")
    (app/"spool-storage.json").write_text(json.dumps({"silo-webos-local-settings":json.dumps({"player.native_player":True})}))
    info = dict(id=APP_ID,version=version,vendor="altheus",type="native",main="plxnative",
        title="Luge",appDescription=CAPTION,icon="icon.png",largeIcon="largeIcon.png",
        iconColor=artwork.COLORS[icon_color],splashBackground="splash.png",nativeLifeCycleInterfaceVersion=2,
        handlesRelaunch=False,transparent=True,requiredMemory=160,
        requiredPermissions=["database.operation","securitykey.operation"],visible=True,
        noSplashOnLaunch=False,spinnerOnLaunch=False)
    (app/"appinfo.json").write_text(json.dumps(info,indent=2))
    service = mkipk.stage_storage_service(out, tree, info)
    (package/"packageinfo.json").write_text(json.dumps(dict(app=APP_ID,services=[service.name],
        requiredPermissions=info["requiredPermissions"],id=APP_ID,loc_name="Luge",
        package_format_version=2,vendor="altheus",version=version)))
    control = f"""Package: {APP_ID}
Version: {version}
Section: misc
Priority: optional
Architecture: arm
Maintainer: altheus <2486167+altheus@users.noreply.github.com>
Description: {CAPTION}
webOS-Package-Format-Version: 2
"""
    empty = work/"empty"
    empty.mkdir()
    c,d = work/"control.tar.gz",work/"data.tar.gz"
    mkipk.write_targz(c,empty,"",extra={"control":control.encode()})
    mkipk.write_targz(d,tree,"")
    errors = mkipk.storage_archive_errors(d.read_bytes(), APP_ID)
    if errors:
        raise ValueError(", ".join(errors))
    suffix = "_international" if international else ""
    result = out/f"{APP_ID}_{version}_arm{suffix}.ipk"
    mkipk.write_ar(result,[("debian-binary",b"2.0\n"),(c.name,c.read_bytes()),(d.name,d.read_bytes())])
    print(hashlib.sha256(result.read_bytes()).hexdigest(),result.name)

if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=Path, metavar="OUT")
    parser.add_argument("legacy", type=Path, metavar="LEGACY_FEL")
    parser.add_argument("modern", type=Path, metavar="MODERN_FEL")
    parser.add_argument("--icon-style", choices=artwork.STYLES, default=artwork.DEFAULT_STYLE,
                        help="Launcher lettering (default: %(default)s)")
    parser.add_argument("--icon-color", choices=artwork.COLORS, default=artwork.DEFAULT_COLOR,
                        help="Launcher background (default: %(default)s)")
    parser.add_argument("--international", action="store_true",
                        help="Include the Chinese, Japanese and Korean fallback font")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as work:
        build(args.out, args.legacy, args.modern, Path(work),
              icon_style=args.icon_style, icon_color=args.icon_color, international=args.international)
