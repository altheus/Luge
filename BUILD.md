# Build Luge

Use Docker on an ARM64 machine, Python 3 and the matching source for v0.1.11-rc.2.3. The webOS package version is 0.1.11. The app ID is `io.github.altheus.luge`. Luge stores its settings separately from Plyn.

Each IPK covers all supported models. It includes the native storage service `io.github.altheus.luge.storage` for LG OLED CX and GX TVs running webOS 5. The build compiles `plxnative-storage` alongside the player and checks the service descriptor during packaging. Other models keep their existing storage path.

Run these commands from the extracted source directory. The first build downloads the compiler and dependencies. The build verifies the pinned zlib archive, builds it with the font stack and links it privately into the subtitle renderer and FFmpeg. It leaves the TV’s system libraries in place.

```sh
docker build --platform linux/arm64 -t luge-build .
mkdir -p out
docker run --rm --platform linux/arm64 -v "$PWD:/source:ro" -v "$PWD/out:/out" luge-build bash /source/build-tv.sh
```

### Package both FEL parsers

Build both ARM plugins from the included sources. They contain the reference-picture correction described in [FEL-NOTICE.md](FEL-NOTICE.md). Use Bash, Docker or Podman on ARM64, and network access to the Debian snapshots. Run from the extracted source directory.

```sh
bash fel/build-fel-114.sh "$PWD/out/fel-legacy"
bash fel/gst124/build-fel.sh "$PWD/out/fel-modern"
export LEGACY_FEL="$PWD/out/fel-legacy/libgstdovifel.so"
export MODERN_FEL="$PWD/out/fel-modern/libgstdovifel.so"
```

Compare each `libgstdovifel.so` and its build report with the references in [FEL-NOTICE.md](FEL-NOTICE.md). Container tags and toolchains can change. The packaging helper verifies the hashes, applies the two legacy sandbox path changes and checks the result. It copies the modern binary as built. Swapping the inputs or omitting either file stops packaging. For a compatible modified build, update the corresponding expected hashes in your local copy of `fel/plugin.py`. For the legacy build, retain the two path substitutions and update the post-substitution digest too.

Build the standard package from the extracted source directory. It uses the TV’s font for Chinese, Japanese and Korean.

```sh
python3 -IB package.py out "$LEGACY_FEL" "$MODERN_FEL"
```

To include a fallback font for Chinese, Japanese and Korean, use the same compiled files and add `--international`.

```sh
python3 -IB package.py out "$LEGACY_FEL" "$MODERN_FEL" --international
```

The commands write `out/io.github.altheus.luge_0.1.11_arm.ipk` and `out/io.github.altheus.luge_0.1.11_arm_international.ipk` respectively. Each prints its SHA-256. Both use the same app ID and version.

### Launcher artwork

The default is [Straight Diamond compact B](brand/straight-diamond/README.md) with the lowercase wordmark on midnight. The package copies the supplied 80, 130 and 512 px PNGs directly as `icon.png`, `largeIcon.png` and `icon512.png`. The app uses the standalone mark beside its name. The dark splash stays the same for every launcher choice.

For a mark-only launcher on Silo blue, run

```sh
python3 -IB package.py out "$LEGACY_FEL" "$MODERN_FEL" --icon-style text-off --icon-color silo
```

Choose `text-on` or `text-off` and `midnight`, `silo` or `black` (near-black). Changing the artwork overwrites the selected package, so save the previous copy first. Run `sh brand/make.sh` to refresh the loose default icons. It leaves the splash and startup animation alone.

See [LUGE-NOTICES.md](LUGE-NOTICES.md) for attribution and [plyn/THIRD-PARTY-NOTICES.md](plyn/THIRD-PARTY-NOTICES.md) for dependency licences.

The optional [DTS Enabler app](https://repo.webosbrew.org/apps/io.github.josippapez.dtsenabler/) manages its own audio driver. Building and installing Luge leaves audio access unchanged. The bundled [FEL parsers](FEL-NOTICE.md) are independent of audio passthrough.
