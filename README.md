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

For example, play a 4K MKV with Dolby TrueHD Atmos and Blu-ray PGS subtitles. With [compatible eARC audio](#do-i-need-dts-enabler), Luge can send the soundtrack to your receiver while it draws the subtitles on the TV.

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

RC2 adds automatic picture and sound selection to Silo’s core movie and series features on webOS.

- **Sign in and switch viewers.** Scan a QR code, enter a sign-in code or enter your username or email and password. Switch between saved accounts and servers, choose a household profile and use profile PINs and child restrictions.
- **Make Home your own.** Choose which rows appear on Home and in each library and rearrange them. Change poster badges in **Poster Badges**. If your profile and server leave the layout open, Luge starts with 75% Custom Square badges.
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

### Do I need DTS Enabler?

You can watch with Luge without root or DTS Enabler. For DTS-HD or Dolby TrueHD passthrough over eARC, Luge needs an active audio driver it can access and a receiver that supports the selected soundtrack.

If you already use [DTS Restore Plus (DTS Enabler)](https://repo.webosbrew.org/apps/io.github.josippapez.dtsenabler/), keep your setup. Use DTS Enabler to install, activate, update, repair or remove its driver. Luge checks the active audio path and leaves your TV settings alone.

**Upgrading from Luge’s experimental C1 audio setup?** If you used that setup, the update leaves the old permission and cached files in place. To remove them, open **Settings → Playback → Advanced → Remove Luge audio access** in the old version before updating. A shared driver can remain active until the TV restarts.

Luge no longer loads or repairs the driver after a restart. For DTS-HD or Dolby TrueHD passthrough, use DTS Enabler on a supported TV and check **Audio output** in Luge.

### Enabling advanced playback

Open **Settings → Playback → Advanced** in Luge. **Picture output** explains the display capabilities and your HDR and Dolby Vision settings. Auto chooses the highest playable resolution of the same cut within your quality limit. When resolutions match, it prefers the higher bitrate. For audio, Auto prefers the highest known compatible bitrate for your language and track type. A saved or manual choice takes priority. Selecting a specific version keeps your choice.

Leave **Force Audio Passthrough** on **Auto** to check the current receiver, format, channel count and app access at Play. Select **Auto** to see how Luge can play each format and the channel limits it found. Reopen the report from **Audio output**. The report lists TV decoders, the connected receiver and HDMI inputs separately. The receiver still decides how to render Atmos or DTS:X. **Off** uses the TV or player to decode sound. **DTS** requires passthrough for DTS tracks. **DTS + TrueHD** requires it for both formats.

Forcing a format cannot grant eARC access. If a required format is unavailable, choose **Play with decoded audio** for this play or **Back** to return. Decoding can produce stereo. Your saved setting stays the same.

### Dolby Vision Profile 7 FEL

Luge bundles two builds of the [**Full Enhancement Layer (FEL)** parser](FEL-NOTICE.md) from DTS Restore Plus. Enable **HDR** and **Dolby Vision** under **Settings → Playback → Advanced**. For compatible Profile 7 remuxes, Luge automatically selects the FEL playback path on supported TVs and firmware. Open **Dolby Vision Profile 7 FEL** in **Advanced** to check availability. Detecting the parser alone cannot confirm how the screen processes a film.

**No root, separate DTS Enabler installation or additional FEL switch is required for this feature.**

### Checking video and motion

During playback, open **More → Signal Information**. Compare the original frame rate with the stream and the rate sent to LG. When available, the panel also shows decoder readings, displayed frames, drops and the TV’s current motion settings. **Unknown** means there’s no current reading. **OSD timing (est.)** estimates the timing of the on-screen display when the TV provides a steady reading. **Cadence at OSD** compares this estimate with the delivered video rate. For example, **5:5 compatible** means the graphics clock allows five ticks per video frame. Luge leaves this comparison **Unknown** if the readings are too uncertain or disagree. These readings cannot verify physical panel refresh or actual frame repetition. Open the same menu to hide the panel.

### Recommended setup

**Upgrading an LG OLED CX or GX on webOS 5**

Install the same Luge package as on other TVs. Install it over the existing app to keep a valid sign-in and PIN from 0.1.6.

If you’re coming from 0.1.5 or earlier, revoke this TV’s old sessions in Silo before signing in again. Set up your server and preferences again and approve your phone when prompted. Luge leaves the old files in place and skips their credentials. Avoid downgrading, as older versions could read those files.

If Luge asks for your previous children’s PIN, enter it after signing in. Otherwise, set a new PIN before children use the TV. Silo’s profile restrictions still apply.

Luge asks webOS to encrypt a new sign-in. If the TV’s key manager is unavailable, the TV stores the sign-in and PIN verifier unencrypted in its database. webOS limits access to Luge’s storage service. Anyone with privileged access to the database could read your session. On a shared TV you don’t trust, choose **Close Luge** before signing in.

**Installing Luge**

**Without root** — Follow the [webOS Dev Manager guide](https://github.com/webosbrew/dev-manager-desktop) to connect your TV in Developer Mode. Download the .ipk from [GitHub Releases](https://github.com/altheus/Luge/releases), verify its SHA-256 checksum and install it.

**For lossless passthrough on a supported rooted TV**

1. Connect the receiver to your TV’s eARC port. Select **HDMI ARC**, enable **eARC** and set **Digital Sound Output** to **Pass Through**.
2. If you need DTS Enabler, the primary adult viewer can open **Settings → Playback → Advanced → DTS Enabler** in Luge. Choose **Open Homebrew** and select **DTS Enabler** in Homebrew Channel. You can also find it in the [Homebrew catalogue](https://repo.webosbrew.org/apps/io.github.josippapez.dtsenabler/).
3. After installation, open DTS Enabler to activate it. Check **DTS-HD** and **Full-rate** where offered. Luge needs its own access to the eARC device. Access for another app doesn’t carry over.
4. Return to Luge and check **Audio output** in Advanced. Press **OK** to check again. Leave passthrough on **Auto** for compatible playback if a format is unavailable. Your receiver’s display can confirm which format arrived.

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
