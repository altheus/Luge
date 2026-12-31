## Dolby Vision Profile 7 FEL

The `dovifelparse` plugin and FEL/SHVC processing are the work of Josip Papež and the [DTS Restore Plus (DTS Enabler) contributors](https://github.com/josippapez/dts_restore_plus). Both plugins are licensed under LGPL-2.1-or-later. See [the licence](fel/LICENSE) in the source tree or `licenses/LGPL-2.1.txt` in the package.

Luge packages two ARM builds under the same filename in separate directories. The player selects a compatible parser using platform and decoder evidence. The package does not require a separate DTS Enabler installation for the FEL parser. Both builds include the [reference-picture lifetime correction](https://github.com/josippapez/dts_restore_plus/commit/c194014531be0532bd05d025612a21706adc86dd) from DTS Restore Plus. Luge applied the changes to `felshvc.c` on 30 December 2026. Other changes in that commit, including decoder settings, are outside this backport. Neither build includes LG’s runtime RPU library.

### GStreamer 1.16 on compatible webOS 6 C1/G1 systems

- [Upstream source at webos25-2.115.0](https://github.com/josippapez/dts_restore_plus/tree/88e78b78fffac3d7bcaa63606916d01b82b1e84e/webos25/restore)
- [Source and headers](fel/src), [build script](fel/build-fel-114.sh) and [reference report](fel/BUILD-REPORT.txt)
- Rebuilt ARM plugin before sandbox substitutions, SHA-256 `d215f299562d7b4113cec1fdd856175caada144932e24eb730e11268c0602faf`
- Packaged `libgstdovifel.so` beside the executable, SHA-256 `a37913934b455246b424b20610e67d9b070f2a5c58d39ca0483e13a7e5433684`

Luge’s [packaging helper](fel/plugin.py) replaces `/run/dts25/fel` with `/tmp/plfel/fel` and `/run/dts25/fel.log` with `/tmp/plfel/fel.log` for sandbox access. Each replacement preserves the length and terminating zero. Only 16 bytes change. The player uses a spare buffer count of four for this build.

### GStreamer 1.24

- [Upstream source](https://github.com/josippapez/dts_restore_plus/tree/a808734dfdc0d75c039e1ddad35dd3f5e7a01102/webos25/restore)
- [Source and headers](fel/gst124/src), [build script](fel/gst124/build-fel.sh) and [reference report](fel/gst124/BUILD-REPORT.txt)
- Rebuilt and packaged `fel/gst124/libgstdovifel.so` SHA-256 `03cd876e6d786dff068ffdbfaf4472bae77289462523b77006e6e170df721dbb`

The packaging helper copies the rebuilt modern plugin without further changes.

You may replace either plugin with a compatible build of your own. See [Build Luge](BUILD.md#package-both-fel-parsers) for the build and packaging steps.
