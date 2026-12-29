<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="brand/straight-diamond/luge-on-dark.png">
    <img src="brand/straight-diamond/luge-on-light.png" alt="Luge" width="260">
  </picture>
</p>

<h1 align="center">Your Silo library on LG webOS</h1>

<p align="center">
  <a href="https://github.com/altheus/Luge/releases"><strong>Download Luge</strong></a> ·
  <a href="#recommended-setup">Install on your TV</a> ·
  <a href="#how-luge-differs-from-hopper-and-other-webos-apps">Compare with Hopper</a> ·
  <a href="#do-i-need-dts-enabler">Lossless audio</a>
</p>

I built Luge to play my 4K Blu-ray remuxes straight from [Silo](https://siloserver.org/) on my LG TV. It pairs a native Rust interface drawn on the GPU with [Płyń](https://github.com/plyn-tv/plyn)’s player and the TV’s hardware decoder. **Ordinary playback works without root.**

[![Luge Home with Beacon Sound selected and a Continue Watching row showing five films](docs/screenshots/home.png)](docs/screenshots/home.png)

## From the sofa

- **Pick up where you left off.** Switch Silo profiles, resume a series from Continue Watching or browse your collections. Your progress syncs back to Silo.
- **Choose the cut and soundtrack.** Select the edition, file and audio mix before you press Play. Luge tries the original file first and asks before converting it for a single play.
- **Watch with two subtitle tracks.** Show a second language at the top of the screen and adjust its timing. Luge can also draw Blu-ray PGS subtitles locally without a server-side video transcode.

| Browse and filter your movies | Choose a version, audio and subtitles |
| --- | --- |
| [![Movies sorted by title with Sort and Filter controls above the poster grid](docs/screenshots/library.png)](docs/screenshots/library.png) | [![Beacon Sound details with playback choices and related movies](docs/screenshots/details.png)](docs/screenshots/details.png) |

[Artwork credits](#artwork-credits)

## What “bit for bit” means

Pick an edition, choose the file and select your soundtrack and subtitles. Luge asks Silo for the original bytes of that file. On direct play, Silo doesn’t re-encode the picture, convert the soundtrack or burn subtitles into the video.

Play a 4K MKV with Dolby TrueHD Atmos and Blu-ray PGS subtitles. With the [lossless audio setup](#do-i-need-dts-enabler) on an LG C1, Luge sends the soundtrack over eARC to your receiver and draws the subtitles on the TV.

Luge picks the best original that fits your settings. You decide whether to convert a file for a single play. Direct play delivers the original audio track to the TV.

“Bit for bit” describes the file delivered by Silo. On the TV, Luge supports local audio decoding and Dolby Vision Profile 7 conversion to Profile 8.1 or HDR10.

## How Luge differs from Hopper and other webOS apps

[Hopper](https://github.com/wjbeckett/hopper-webos#features) can direct play compatible files too. The difference is what happens when the TV’s web player can’t handle a track.

| | Luge | Hopper |
| --- | --- | --- |
| Interface | Native Rust interface drawn on the GPU | Web interface running in the TV’s browser engine |
| Playback | Płyń feeds the TV’s hardware decoder directly | The webOS video player handles playback |
| When a file won’t play directly | Asks before converting for this play only | Silo can repackage or convert the stream for HLS playback |
| TrueHD and Blu-ray image subtitles | Can pass TrueHD Atmos to a compatible receiver on the configured C1 and render PGS locally | Hopper documents HLS playback for TrueHD or image subtitles |
| Libraries | Movies and series | Movies, series, music and audiobooks |

Luge controls how the file opens, which tracks reach the decoder and receiver, and how subtitles appear.

## Silo feature coverage

RC1 brings Silo’s core movie and series features to webOS.

- **Sign in and switch viewers.** Scan a QR code, enter a sign-in code or use your username and password. Switch between saved accounts and servers, choose a household profile and use profile PINs and child restrictions.
- **Make Home your own.** Choose which rows appear on Home and in each library and rearrange them. Poster badges follow your Silo profile settings.
- **Browse movies and series.** Search across your library, sort and filter titles, manage collections, browse seasons and episodes, and check the release calendar.
- **Find something to watch.** Browse For You, open Favorites and Watchlist, or use Pick Something for Us. Request missing titles and follow requests where your server allows it.
- **Keep your place.** Resume from Continue Watching, review your history, mark titles watched or unwatched and sync progress with Silo.
- **Choose what plays.** Pick an edition or file version, audio track and subtitles. Jump to chapters, skip intros, recaps and credits, and choose when the next episode prompt appears.
- **Use subtitles without burning them in.** Choose embedded or external tracks, including SRT, WebVTT and styled ASS/SSA. Embedded image formats include Blu-ray PGS, DVD and DVB subtitles. Save preferences by profile and search for downloadable subtitles where your server offers them.
- **Use your phone as a remote.** Approve a Silo phone connection on the TV to control playback.
- **Recover from a connection problem.** If a delivery node fails before the first frame, Luge can ask your main Silo server for the same original file.

### Playback formats

Luge requests H.264 and HEVC video in MKV, MP4, MOV and M4V files. Audio options include AAC, Dolby Digital, Dolby Digital Plus, Dolby TrueHD and DTS. Luge decodes FLAC, ALAC and Opus to stereo on the TV.

### What you need

You'll need an LG webOS TV and access to a Silo server.

### LG C1

Runs without root. Lossless audio to your receiver needs a rooted TV with DTS Restore Plus and some extra setup.

### Do I need DTS Enabler?

**For ordinary playback, no.** Luge runs without root or DTS Enabler.

**For lossless audio on the LG C1, yes.** Dolby TrueHD Atmos and DTS-HD Master Audio passthrough require a rooted C1, DTS Restore Plus (DTS Enabler) with DTS-HD and Full-rate enabled, and a compatible eARC receiver.

Luge uses Plyn to deliver the original audio track. DTS Enabler provides the underlying high-bitrate eARC support.

### Enabling advanced playback

Open **Settings → Playback → Advanced** in Luge. Enable HDR and Dolby Vision for compatible displays. Leave **Force Audio Passthrough** on **Auto** for ordinary playback. **Off** uses the TV or player to decode sound. **DTS** requests DTS-HD and **DTS + TrueHD** requests both formats. Only choose formats your receiver can decode.

On the C1, Luge also needs access to the eARC device inside its own app sandbox. Forcing a format cannot grant access. If passthrough is unavailable, choose **Play with decoded audio** for this play or **Back** to return. Decoding can produce stereo. Your saved setting stays the same.

### Dolby Vision Profile 7 FEL

Luge bundles two builds of the [**Full Enhancement Layer (FEL)** parser](FEL-NOTICE.md) from DTS Restore Plus. Enable **HDR** and **Dolby Vision** under **Settings → Playback → Advanced**. For compatible Profile 7 remuxes, Luge automatically selects the FEL playback path on supported TVs and firmware.

**No root, separate DTS Enabler installation or additional FEL switch is required for this feature.**

### Recommended setup

**Without root** — Follow the [webOS Dev Manager guide](https://github.com/webosbrew/dev-manager-desktop) to connect your TV in Developer Mode. Download the .ipk from [GitHub Releases](https://github.com/altheus/Luge/releases), verify its SHA-256 checksum and install it.

**For lossless passthrough on the LG C1**, follow these steps if your TV is already rooted and running [Homebrew Channel](https://github.com/webosbrew/webos-homebrew-channel).

1. Install [Glasshouse](https://github.com/rorygallagher2024/glasshouse) using its guide.
2. In Glasshouse, install [DTS Restore Plus](https://github.com/josippapez/dts_restore_plus). Enable DTS-HD and Full-rate.
3. Download the Luge .ipk from GitHub Releases and check its SHA-256 checksum against the release. In Glasshouse, open **Apps**, enable **Install app from a URL or file**, install the verified file, then turn the setting off again.
4. Connect an eARC receiver and select HDMI ARC as the TV’s sound output. Enable eARC and set **Digital Sound Output** to **Pass Through**.
5. Launch Luge once so webOS creates its sandbox. Check that your DTS Restore Plus setup supports giving `io.github.altheus.luge` access to `/dev/earc_route`. Access granted to another player or a development build does not carry over. The Luge installer cannot grant this access itself.
6. After setup, close and reopen Luge. Check the receiver’s format display with a supported track. If access is missing after installation, a TV restart or a reinstall, use **Auto** or **Off** and check public app support with the DTS Restore Plus maintainer. Enabling DTS-HD on the TV alone does not confirm that Luge can use it.

### Privacy and security

Use the bug report form for playback and interface issues. Remove identifying details about your account, server and TV. Report security issues privately.

### Help maintain Luge

**I’m actively looking for maintainers.** I want Luge to be the best Silo client for LG TVs, with the best possible picture and sound. I’d love to share the work, and for the right person I’d happily hand over the project, name and all. If you’d like to help, [open a GitHub issue](https://github.com/altheus/Luge/issues/new) and tell me what you’d like to work on.

### Source and credits

Luge is a modified version of Plyn. Thank you to Plyn's developers for the player, and to josippapez for DTS Restore Plus. The [source and build instructions](BUILD.md) for this release candidate are linked from the release.

Luge is independent of Plyn, Silo, LG, Dolby and DTS.

### Artwork credits

- [Spring](https://studio.blender.org/projects/spring/) (frame 1669) © Blender Foundation | cloud.blender.org/spring · [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/)
- [Tears of Steel](https://media.xiph.org/tearsofsteel/tearsofsteel-4k-tiff/README.txt) (4K frame 560) (CC) Blender Foundation | mango.blender.org · [CC BY 3.0](https://creativecommons.org/licenses/by/3.0/)

Both stills were resized and cropped. The remaining posters, backdrops and Beacon Sound lettering were created for Luge.
