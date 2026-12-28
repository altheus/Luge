"""Copies DTS Enabler's C1 FEL plugin, with its two /run/dts25 paths pointed at /tmp/plfel, which an
app's jail can reach. Same length, nothing else changes. Usage: plugin.py in out"""
import hashlib, sys
KNOWN = "e008b8d8b3c95b2a5f9031eb89872472172a88cc849b4999eec233a6dc1a8373"  # 2.113.3 to 2.115.1
data = open(sys.argv[1], "rb").read()
assert hashlib.sha256(data).hexdigest() == KNOWN, "not the plugin that was tested"
out = data
for name in (b"/run/dts25/fel\0", b"/run/dts25/fel.log\0"):
    new = name.replace(b"/run/dts25/", b"/tmp/plfel/")
    assert out.count(name) == 1 and len(new) == len(name)
    out = out.replace(name, new)
print(sum(a != b for a, b in zip(data, out)), "bytes differ of", len(data))
open(sys.argv[2], "wb").write(out)
