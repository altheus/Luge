## Dolby Vision FEL

Luge includes the C1 Dolby Vision FEL parser (`libgstdovifel.so`) from [DTS Restore Plus webos25-2.115.0](https://github.com/josippapez/dts_restore_plus/tree/88e78b78fffac3d7bcaa63606916d01b82b1e84e/webos25/restore), revision `88e78b78fffac3d7bcaa63606916d01b82b1e84e`. The parser source files carry the LGPL-2.1-or-later licence.

Luge modifies the upstream binary so the parser can use files inside the app sandbox. The patch replaces two equal-length paths, preserving their terminating zero bytes.

- `/run/dts25/fel` → `/tmp/plfel/fel`
- `/run/dts25/fel.log` → `/tmp/plfel/fel.log`

The [upstream build report](https://github.com/josippapez/dts_restore_plus/blob/88e78b78fffac3d7bcaa63606916d01b82b1e84e/webos25/restore/fel-114-out/BUILD-REPORT.txt) identifies the original binary. The Luge source archive includes the parser source and headers, upstream build script and Luge patch script.
