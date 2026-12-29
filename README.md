<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="brand/straight-diamond/luge-on-dark.png">
    <img src="brand/straight-diamond/luge-on-light.png" alt="Luge" width="260">
  </picture>
</p>

<h1 align="center">Your Silo library on LG webOS</h1>

<p align="center">
  <a href="https://github.com/altheus/Luge/releases/tag/v0.1.3-rc.1"><strong>Download Luge 0.1.3 RC1</strong></a> ·
  <a href="#recommended-setup">Install on your TV</a> ·
  <a href="#speed-on-the-lg-c1">Load times</a> ·
  <a href="#do-i-need-dts-enabler">Lossless audio</a>
</p>

I built Luge to play my 4K Blu-ray remuxes straight from [Silo](https://siloserver.org/) on my LG TV. It pairs a native Rust interface drawn on the GPU with [Płyń](https://github.com/plyn-tv/plyn)’s player and the TV’s hardware decoder. **Ordinary playback works without root.**

[![Luge Home with Beacon Sound selected and a Continue Watching row showing five films](docs/screenshots/home.png)](docs/screenshots/home.png)

**RC1 is a prerelease.** Expect bugs. This exact package hasn’t been tested on a physical TV. LG doesn’t support it. Use it at your own risk.

## From the sofa

- **Pick up where you left off.** Switch Silo profiles, resume a series from Continue Watching or browse your collections. Your progress syncs back to Silo.
- **Choose the cut and soundtrack.** Select the edition, file and audio mix before you press Play. Luge tries the original file first and asks before converting it for a single play.
- **Watch with two subtitle tracks.** Show a second language at the top of the screen and adjust its timing. Luge can also draw Blu-ray PGS subtitles locally without a server-side video transcode.

| Browse and filter your movies | Choose a version, audio and subtitles |
| --- | --- |
| [![Movies sorted by title with Sort and Filter controls above the poster grid](docs/screenshots/library.png)](docs/screenshots/library.png) | [![Beacon Sound details with playback choices and related movies](docs/screenshots/details.png)](docs/screenshots/details.png) |

Captured in the native RC1 simulator with a demo library. Titles, 4K badges and progress are illustrative. [Artwork credits](#artwork-credits)

## Speed on the LG C1

Luge loads Home while the launch animation plays. During playback it reads ahead, so a jump within the buffered part of a movie can reuse data already on the TV. A longer seek may need a fresh request to Silo.

| What we measured on earlier C1 development builds | Time |
| --- | --- |
| App startup to first animation frame submitted, two cold starts | 174 and 221 ms |
| App startup to Home drawn, same two starts | 2.79 and 2.85 s |
| Play or Resume to first picture reported by the player, six starts of one 4K Dolby Vision Profile 7 remux | 4.36 s median |

The startup clock begins inside Luge. The playback clock starts when Luge receives the button press. Audio can take longer to lock on. We verified that seeks landed on keyframes but haven’t measured seek latency on the TV yet. Results vary with the file, server, network and TV.

## What “bit for bit” means

Pick an edition, choose the file and select your soundtrack and subtitles. Luge asks Silo for the original bytes of that file. On direct play, Silo doesn’t re-encode the picture, convert the soundtrack or burn subtitles into the video.

Take a 4K MKV with Dolby TrueHD Atmos and Blu-ray PGS subtitles. On a suitably equipped LG C1, Luge can send the original lossless soundtrack over eARC to your receiver and draw the subtitles on the TV. Turning on subtitles doesn’t require your server to encode a new video.

Luge tries the best available original that fits your settings first. If it can’t play directly, you can ask Silo to convert it for this play only. Luge never transcodes automatically. Conversion can reduce picture quality and won’t preserve lossless audio.

“Bit for bit” describes the file delivered by Silo. What reaches the screen and speakers depends on your hardware and settings. Luge can decode audio locally or adapt Dolby Vision Profile 7 to Profile 8.1 or HDR10. Lossless passthrough needs the setup below. Full Enhancement Layer (FEL) support is experimental.

## How Luge differs from Hopper and other webOS apps

[Hopper](https://github.com/wjbeckett/hopper-webos#features) can direct play compatible files too. The difference is what happens when the TV’s web player can’t handle a track.

| | Luge | Hopper |
| --- | --- | --- |
| Interface | Native Rust interface drawn on the GPU | Web interface running in the TV’s browser engine |
| Playback | Płyń feeds the TV’s hardware decoder directly | The webOS video player handles playback |
| When a file won’t play directly | Asks before converting for this play only | Silo can repackage or convert the stream for HLS playback |
| TrueHD and Blu-ray image subtitles | Can pass TrueHD Atmos to a compatible receiver on the configured C1 and render PGS locally | Hopper documents HLS playback for TrueHD or image subtitles |
| Libraries | Movies and series | Movies, series, music and audiobooks |

Web-based LG apps can use hardware decoding too. Luge’s advantage is control over how the file is opened, which tracks reach the decoder and receiver, and how subtitles are drawn. Other webOS apps vary in the formats and fallback options they offer.

## Silo feature coverage

RC1 covers the core movie and series features of Silo’s TV apps. It doesn’t have full feature parity with every Silo client.

- **Sign in and switch viewers.** Scan a QR code, enter a sign-in code or use your username and password. Switch between saved accounts and servers, choose a household profile and use profile PINs and child restrictions.
- **Make Home your own.** Choose which rows appear on Home and in each library and rearrange them. Poster badges follow your Silo profile settings.
- **Browse movies and series.** Search across your library, sort and filter titles, manage collections, browse seasons and episodes, and check the release calendar.
- **Find something to watch.** Browse For You, open Favorites and Watchlist, or use Pick Something for Us. Request missing titles and follow requests where your server allows it.
- **Keep your place.** Resume from Continue Watching, review your history, mark titles watched or unwatched and sync progress with Silo.
- **Choose what plays.** Pick an edition or file version, audio track and subtitles. Jump to chapters, skip intros, recaps and credits, and choose when the next episode prompt appears.
- **Use subtitles without burning them in.** Choose embedded or external tracks, including SRT, WebVTT and styled ASS/SSA. Embedded image formats include Blu-ray PGS, DVD and DVB subtitles. Save preferences by profile and search for downloadable subtitles where your server offers them.
- **Use your phone as a remote.** Approve a Silo phone connection on the TV to control playback.
- **Recover from a connection problem.** If a delivery node fails before the first frame, Luge can ask your main Silo server for the same original file.

Some features depend on your Silo server version, library metadata and profile permissions. This release candidate focuses on movies and series. It doesn’t include dedicated music, audiobook or Live TV browsing.

### Playback formats

Luge requests H.264 and HEVC video in MKV, MP4, MOV and M4V files. Audio options include AAC, Dolby Digital, Dolby Digital Plus, Dolby TrueHD and DTS. For formats such as FLAC, ALAC and Opus, the player can decode to stereo locally. The TV model, firmware and connected audio equipment determine which combinations work.

### What you need

You'll need an LG webOS TV and access to a Silo server.

### LG C1

Runs without root. Lossless audio to your receiver needs a rooted TV with DTS Restore Plus and some extra setup.

### Do I need DTS Enabler?

**For ordinary playback, no.** Luge runs without root or DTS Enabler.

**For lossless audio on the LG C1, yes.** Dolby TrueHD Atmos and DTS-HD Master Audio passthrough require a rooted C1, DTS Restore Plus (DTS Enabler) with DTS-HD and Full-rate enabled, and a compatible eARC receiver.

Luge uses Plyn to deliver the original audio track. DTS Enabler provides the underlying high-bitrate eARC support.

### Enabling advanced playback

Open **Settings → Playback → Advanced** in Luge. Enable HDR and Dolby Vision for compatible displays. For lossless audio on a rooted LG C1, install [DTS Enabler](https://github.com/josippapez/dts_restore_plus), enable **DTS-HD** and **Full-rate**, connect a compatible receiver over eARC and set the TV’s Digital Sound Output to **Pass Through**. In Luge, set **Force Audio Passthrough → DTS + TrueHD** to send both formats directly to your receiver. Only force formats your receiver supports. For ordinary playback, leave this setting on **Auto**.

### Dolby Vision Profile 7 FEL

Luge bundles two builds of the [**Full Enhancement Layer (FEL)** parser](FEL-NOTICE.md) from DTS Restore Plus. Enable **HDR** and **Dolby Vision** under **Settings → Playback → Advanced**. When you play a compatible Profile 7 FEL remux, Luge automatically attempts to preserve both video layers rather than discard the enhancement layer during conversion to Profile 8.1.

**No root, separate DTS Enabler installation or additional FEL switch is required for this feature.** FEL support remains experimental and depends on your TV and firmware.

### Recommended setup

**Without root** — Follow the [webOS Dev Manager guide](https://github.com/webosbrew/dev-manager-desktop) to connect your TV in Developer Mode. Download the .ipk from [GitHub Releases](https://github.com/altheus/Luge/releases/tag/v0.1.3-rc.1), verify its SHA-256 checksum and install it.

**For lossless passthrough on the LG C1**, start with a rooted TV running [Homebrew Channel](https://github.com/webosbrew/webos-homebrew-channel). Rooting can damage your TV. Proceed at your own risk.

1. Install [Glasshouse](https://github.com/rorygallagher2024/glasshouse) using its guide.
2. In Glasshouse, install [DTS Restore Plus](https://github.com/josippapez/dts_restore_plus) if you haven't already. Enable DTS-HD and Full-rate.
3. Download the Luge .ipk from GitHub Releases and check its SHA-256 checksum against the release. In Glasshouse, open **Apps**, enable **Install app from a URL or file**, install the verified file, then turn the setting off again.

### Privacy and security

GitHub Issues are public. Use the bug report form and leave out anything that identifies you, your server or your TV. If you find a security problem, report it privately. Please don't post details in an issue.

### Help maintain Luge

**I’m actively looking for maintainers.** I want Luge to be the best Silo client for LG TVs, with the best possible picture and sound. I’d love to share the work, and for the right person I’d happily hand over the project, name and all. If you’d like to help, [open a GitHub issue](https://github.com/altheus/Luge/issues/new) and tell me what you’d like to work on.

### Source and credits

Luge is a modified version of Plyn. Thank you to Plyn's developers for the player, and to josippapez for DTS Restore Plus. The [source and build instructions](BUILD.md) for this release candidate are linked from the release.

Luge is independent of Plyn, Silo, LG, Dolby and DTS. None of them endorses or supports Luge.

### Artwork credits

- [Spring](https://studio.blender.org/projects/spring/) (frame 1669) © Blender Foundation | cloud.blender.org/spring · [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/)
- [Tears of Steel](https://media.xiph.org/tearsofsteel/tearsofsteel-4k-tiff/README.txt) (4K frame 560) (CC) Blender Foundation | mango.blender.org · [CC BY 3.0](https://creativecommons.org/licenses/by/3.0/)

Both stills were resized and cropped for the demo. The other posters and backdrops were generated for this example library. The Beacon Sound title art was designed for the demo.
