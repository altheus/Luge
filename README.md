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

Luge runs without root. Sending DTS-HD or Dolby TrueHD to a receiver over eARC also needs a compatible audio driver and permission for Luge to use it.

### Do I need DTS Enabler?

**No separate DTS installer is required for the experimental lossless audio setup.** Luge checks for compatible audio access first. If DTS Restore Plus is already running with DTS-HD and Full-rate enabled, Luge can reuse it and request access for this app. If the driver is absent, Luge can download and load a [verified version of the Native Jelly audio driver](LUGE-NOTICES.md#optional-lossless-audio). Luge leaves other providers and your LG sound settings alone.

Automatic setup is limited to already rooted LG C1 TVs with firmware **03.53.45**, webOS 6, kernel **4.4.84** and [Homebrew Channel](https://github.com/webosbrew/webos-homebrew-channel) with root access. It requires a working eARC connection and a receiver that reports support for the format. The driver runs with kernel privileges and may affect the TV until restart. Choose **Maybe later** to keep ordinary playback. Automatic setup still needs testing on a physical TV.

### Enabling advanced playback

Open **Settings → Playback → Advanced** in Luge. Leave **Force Audio Passthrough** on **Auto** to check the current receiver, format, channel count and app access at Play. **Audio output** shows what Luge detected. **Off** uses the TV or player to decode sound. **DTS** requires passthrough for DTS tracks. **DTS + TrueHD** requires it for both formats.

On the C1, Luge also needs access to the eARC device inside its own app sandbox. Forcing a format cannot grant access. If passthrough is unavailable, choose **Play with decoded audio** for this play or **Back** to return. Decoding can produce stereo. Your saved setting stays the same.

### Dolby Vision Profile 7 FEL

Luge bundles two builds of the [**Full Enhancement Layer (FEL)** parser](FEL-NOTICE.md) from DTS Restore Plus. Enable **HDR** and **Dolby Vision** under **Settings → Playback → Advanced**. For compatible Profile 7 remuxes, Luge automatically selects the FEL playback path on supported TVs and firmware.

**No root, separate DTS Enabler installation or additional FEL switch is required for this feature.**

### Recommended setup

**LG OLED CX and GX on webOS 5** · Use [0.1.6 RC1](https://github.com/altheus/Luge/releases/tag/v0.1.6-rc.1) if Luge forgets your Silo sign-in after a restart. For other models, use [0.1.5 RC1](https://github.com/altheus/Luge/releases/tag/v0.1.5-rc.1).

Install the update over Luge. Before signing in again, revoke this TV’s old sessions in Silo. The update leaves the old files in place and skips their credentials. Avoid reinstalling an older version, which could read those files again. Set up your server and preferences again and approve your phone when prompted.

If Luge finds your previous children’s PIN in private storage, enter it after signing in. Otherwise, set a new PIN before children use the TV. Silo’s profile restrictions still apply.

Luge asks webOS to encrypt a new sign-in. If the TV’s key manager is unavailable, the TV stores the sign-in and PIN verifier unencrypted in its database. webOS limits access to Luge’s storage service. Anyone with privileged access to the database could read your session. On a shared TV you don’t trust, choose **Close Luge** before signing in.

**Without root** — Follow the [webOS Dev Manager guide](https://github.com/webosbrew/dev-manager-desktop) to connect your TV in Developer Mode. Download the .ipk from [GitHub Releases](https://github.com/altheus/Luge/releases), verify its SHA-256 checksum and install it.

**For lossless passthrough on a supported C1**, connect your receiver to the eARC port. Select HDMI ARC on the TV, enable eARC and set **Digital Sound Output** to **Pass Through**.

1. As the primary adult viewer, open a film with a compatible soundtrack. Choose **Enable lossless audio** on the TV or open **Settings → Playback → Advanced → Lossless audio**. This permits Homebrew Channel to set up, check and automatically repair access for Luge. A download needs an internet connection.
2. Luge checks that the public app (`io.github.altheus.luge`) can open the audio device. Access for another app doesn’t carry over. If webOS hides the driver settings, an approved local Play uses Homebrew Channel to check them again before passthrough. If Luge can’t confirm the settings, it avoids that audio route. Your receiver’s display can confirm which format arrived.
3. After a restart or reinstall, Luge checks access again. It can repair access at the next eligible Play while both records of your permission remain. If the app lost its approval, it asks again before setup.
4. To withdraw permission, choose **Remove Luge audio access** in Advanced. This removes Luge’s own grant and cached setup files. A shared driver stays loaded until the next TV restart. If cleanup is pending, try Remove again with Homebrew Channel available.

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
