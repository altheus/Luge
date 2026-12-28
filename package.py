"""Build the Luge IPK from the exported tree and its compiled output."""
import hashlib
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

root = Path(__file__).resolve().parent
sys.path.insert(0, str(root / "plyn/ci"))
import mkipk

APP_ID = "io.github.altheus.luge"
CAPTION = "Luge for LG webOS TVs"
version = (root / "brand/version").read_text().strip()
player = root / "plyn"
pkg = player / "pkg"

def build(out, upstream, work):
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
    subprocess.run([sys.executable,"-I",root/"fel/plugin.py",upstream,app/"libgstdovifel.so"],check=True)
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
    copy(pkg/"fonts/subs/manifest.json","fonts/subs/manifest.json")
    for directory in (root/"app/fit",pkg/"fit",pkg/"fonts/subs"):
        for font in sorted(directory.glob("*.ttf")):
            copy(font, ("fit/" if directory.name=="fit" else "fonts/subs/")+font.name)
    for name in ("icon.png","largeIcon.png","splash.png"):
        copy(root/"brand/png"/name)
    (app/"build.txt").write_text("v0.1.2-alpha.3\n")
    (app/"spool-storage.json").write_text(json.dumps({"silo-webos-local-settings":json.dumps({"player.native_player":True})}))
    info = dict(id=APP_ID,version=version,vendor="altheus",type="native",main="plxnative",
        title="Luge",appDescription=CAPTION,icon="icon.png",largeIcon="largeIcon.png",
        iconColor="#1a4b2c",splashBackground="splash.png",nativeLifeCycleInterfaceVersion=2,
        handlesRelaunch=False,transparent=True,requiredMemory=160,
        requiredPermissions=["database.operation","securitykey.operation"],visible=True,
        noSplashOnLaunch=True,spinnerOnLaunch=False)
    (app/"appinfo.json").write_text(json.dumps(info,indent=2))
    (package/"packageinfo.json").write_text(json.dumps(dict(app=APP_ID,services=[],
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
    result = out/f"{APP_ID}_{version}_arm.ipk"
    mkipk.write_ar(result,[("debian-binary",b"2.0\n"),(c.name,c.read_bytes()),(d.name,d.read_bytes())])
    print(hashlib.sha256(result.read_bytes()).hexdigest(),result.name)

if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as work:
        build(Path(sys.argv[1]),Path(sys.argv[2]),Path(work))
