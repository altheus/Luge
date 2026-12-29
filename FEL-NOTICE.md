## Dolby Vision Profile 7 FEL

The `dovifelparse` plugin and FEL/SHVC processing are the work of Josip Papež and the [DTS Restore Plus (DTS Enabler) contributors](https://github.com/josippapez/dts_restore_plus). Both plugins are licensed under LGPL-2.1-or-later. See [the licence](fel/LICENSE) in the source tree or `licenses/LGPL-2.1.txt` in the package.

Luge packages two ARM builds under the same filename in separate directories. The player selects a compatible parser using platform and decoder evidence. The package does not require a separate DTS Enabler installation for the FEL parser. Neither build includes LG’s runtime RPU library.

### GStreamer 1.16 on compatible webOS 6 C1/G1 systems

- [Upstream source at webos25-2.115.0](https://github.com/josippapez/dts_restore_plus/tree/88e78b78fffac3d7bcaa63606916d01b82b1e84e/webos25/restore) and [original ARM plugin](https://github.com/josippapez/dts_restore_plus/blob/88e78b78fffac3d7bcaa63606916d01b82b1e84e/webos25/restore/fel-114-out/libgstdovifel.so)
- [Source and headers](fel/src), [build script](fel/build-fel-114.sh) and [reference report](fel/BUILD-REPORT.txt)
- Original SHA-256 `e008b8d8b3c95b2a5f9031eb89872472172a88cc849b4999eec233a6dc1a8373`
- Packaged `libgstdovifel.so` beside the executable, SHA-256 `4d99b393c1c2960c19ca89a77675d1c3302f77651c33edda9789de7e93302407`

Luge’s [packaging helper](fel/plugin.py) replaces `/run/dts25/fel` with `/tmp/plfel/fel` and `/run/dts25/fel.log` with `/tmp/plfel/fel.log` for sandbox access. Each replacement preserves the length and terminating zero. Only 16 bytes change. The player uses a spare buffer count of four for this build.

### GStreamer 1.24

- [Upstream source](https://github.com/josippapez/dts_restore_plus/tree/a808734dfdc0d75c039e1ddad35dd3f5e7a01102/webos25/restore) and [original ARM plugin](https://github.com/josippapez/dts_restore_plus/blob/a808734dfdc0d75c039e1ddad35dd3f5e7a01102/webos25/restore/fel-out/libgstdovifel.so)
- [Source and headers](fel/gst124/src), [build script](fel/gst124/build-fel.sh) and [reference report](fel/gst124/BUILD-REPORT.txt)
- Original and packaged `fel/gst124/libgstdovifel.so` SHA-256 `674208ce7134040f0c3b2e34d70bf9eb7069c797b051d591571dae6ade86085e`

Luge ships this binary unchanged. The reference report omits one trailing space.

You may replace either plugin with a compatible build of your own. See [Build Luge](BUILD.md#package-both-fel-parsers) for the build and packaging steps.
