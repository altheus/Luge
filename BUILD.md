# Build Luge

Use Docker on an ARM64 machine, Python 3 and the matching source for v0.1.7-rc.2. The webOS package version is 0.1.7. The app ID is `io.github.altheus.luge`. Luge stores its settings separately from Plyn.

The same IPK covers all supported models. It includes the native storage service `io.github.altheus.luge.storage` for LG OLED CX and GX TVs running webOS 5. The build compiles `plxnative-storage` alongside the player and checks the service descriptor during packaging. Other models keep their existing storage path.

Run these commands from the extracted source directory. The first build downloads the compiler and dependencies.

```sh
docker build --platform linux/arm64 -t luge-build .
mkdir -p out
docker run --rm --platform linux/arm64 -v "$PWD:/source:ro" -v "$PWD/out:/out" luge-build bash /source/build-tv.sh
```

### Package both FEL parsers

Use the two original ARM plugins linked in [FEL-NOTICE.md](FEL-NOTICE.md). Keep them in different directories outside the source tree. Set `LEGACY_FEL` and `MODERN_FEL` to their respective file paths. The older parser must come from its own pinned revision. The newer revision also has a legacy build with a different digest.

The packaging helper checks both SHA-256 values, applies the legacy sandbox path changes and checks the resulting digest. It copies the modern parser unchanged. Swapping the inputs or omitting either file stops packaging.

To rebuild the parsers from source, use Bash with Docker or Podman and network access to the upstream toolchains. Run from the extracted source directory and keep the output directories separate.

```sh
bash fel/build-fel-114.sh "$PWD/out/fel-legacy"
bash fel/gst124/build-fel.sh "$PWD/out/fel-modern"
```

Compare each `libgstdovifel.so` and its build report with the references in [FEL-NOTICE.md](FEL-NOTICE.md). Container tags and toolchains can change. If the hashes match, use these outputs as the two inputs above. For a compatible modified build, update the corresponding expected hashes in your local copy of `fel/plugin.py`. For the legacy build, retain the two path substitutions and update the post-substitution digest too.

Package the selected files from the extracted source directory.

```sh
python3 -IB package.py out "$LEGACY_FEL" "$MODERN_FEL"
```

### Launcher artwork

The default is [Straight Diamond compact B](brand/straight-diamond/README.md) with the lowercase wordmark on midnight. The package copies the supplied 80, 130 and 512 px PNGs directly as `icon.png`, `largeIcon.png` and `icon512.png`. The app uses the standalone mark beside its name. The dark splash stays the same for every launcher choice.

For a mark-only launcher on Silo blue, run

```sh
python3 -IB package.py out "$LEGACY_FEL" "$MODERN_FEL" --icon-style text-off --icon-color silo
```

Choose `text-on` or `text-off` and `midnight`, `silo` or `black` (near-black). Each invocation writes the same package filename in the output directory. Save the previous package before building another variant. Run `sh brand/make.sh` to refresh the loose default icons. It leaves the splash and startup animation alone.

The script writes `out/io.github.altheus.luge_0.1.7_arm.ipk` and prints its SHA-256. See [LUGE-NOTICES.md](LUGE-NOTICES.md) for attribution and [plyn/THIRD-PARTY-NOTICES.md](plyn/THIRD-PARTY-NOTICES.md) for dependency licences.

The optional [DTS Enabler app](https://repo.webosbrew.org/apps/io.github.josippapez.dtsenabler/) manages its own audio driver. Building and installing Luge leaves audio access unchanged. The bundled [FEL parsers](FEL-NOTICE.md) are independent of audio passthrough.
