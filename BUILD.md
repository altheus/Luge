# Build Luge

Use Docker on an ARM64 machine, Python 3 and the matching source archive for v0.1.2-alpha.3. The webOS package version is 0.1.2. The app ID is `io.github.altheus.luge`. Luge stores its settings separately from Plyn.

Run these commands from the extracted source directory. The first build downloads the compiler and dependencies.

```sh
docker build --platform linux/arm64 -t luge-build .
mkdir -p out
docker run --rm --platform linux/arm64 -v "$PWD:/source:ro" -v "$PWD/out:/out" luge-build bash /source/build-tv.sh
```

For the FEL parser, use the original `libgstdovifel.so` from the revision in [FEL-NOTICE.md](FEL-NOTICE.md). The original file has SHA-256 `e008b8d8b3c95b2a5f9031eb89872472172a88cc849b4999eec233a6dc1a8373`. The packaging script checks the file and applies the two path changes in `fel/plugin.py`.

```sh
python3 -IB package.py out /path/to/libgstdovifel.so
```

The script writes `out/io.github.altheus.luge_0.1.2_arm.ipk` and prints its SHA-256. See [LUGE-NOTICES.md](LUGE-NOTICES.md) for attribution and [plyn/THIRD-PARTY-NOTICES.md](plyn/THIRD-PARTY-NOTICES.md) for dependency licences.
