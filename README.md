<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="brand/straight-diamond/luge-on-dark.png">
    <img src="brand/straight-diamond/luge-on-light.png" alt="Luge" width="260">
  </picture>
</p>

<h1 align="center">Your Silo library on LG webOS</h1>

<p align="center">
  <a href="https://github.com/altheus/Luge/releases/download/v0.1.17-rc.2.3/io.github.altheus.luge_0.1.17_arm.ipk"><strong>Download Luge</strong></a> ·
  <a href="#recommended-setup">Install on your TV</a> ·
  <a href="#how-luge-differs-from-hopper-and-other-webos-apps">Compare with Hopper</a> ·
  <a href="#do-i-need-dts-enabler">Lossless audio</a>
</p>

I built Luge to play my 4K Blu-ray remuxes straight from [Silo](https://siloserver.org/) on my LG TV. It pairs a native Rust interface drawn on the GPU with [Płyń](https://github.com/plyn-tv/plyn)’s player and the TV’s hardware decoder. My goal is to keep the original picture and sound whenever your TV and receiver can handle them. **Ordinary playback works without root.**

When Luge opens, two runners pause briefly while the TV prepares the graphics, then move into the Luge logo. The first launch after an update can take longer.

Luge uses your TV's own font for Chinese, Japanese and Korean. If you see empty boxes instead of text, install the [international version](https://github.com/altheus/Luge/releases/download/v0.1.17-rc.2.3/io.github.altheus.luge_0.1.17_arm_international.ipk).

[SHA-256 checksum](https://github.com/altheus/Luge/releases/download/v0.1.17-rc.2.3/io.github.altheus.luge_0.1.17_arm.ipk.sha256) · [Full release notes](https://github.com/altheus/Luge/releases/tag/v0.1.17-rc.2.3) · **Upgrading?** Check the [C1 audio steps](#do-i-need-dts-enabler) or [CX/GX sign-in steps](#recommended-setup) first.

[![Luge Home with Beacon Sound selected and a Continue Watching row showing five films](docs/screenshots/home.png)](docs/screenshots/home.png)

## From the sofa

- **Pick up where you left off.** Switch Silo profiles, resume a series from Continue Watching or browse your collections. Your progress syncs back to Silo.
- **Choose the cut and soundtrack.** Select the edition, file and audio mix before you press Play. Luge tries the original first and tells you if playback loses quality.
- **Watch with two subtitle tracks.** With compatible text tracks, show a second language at the top of the screen and adjust its timing. Luge also supports styled ASS/SSA and draws embedded Blu-ray PGS subtitles locally.

### Picture, sound and streaming

- **Choose a copy automatically.** Luge looks for the highest playable resolution of the same cut within your limit, then favours the higher bitrate between equally suitable copies. Your own selection wins.
- **HDR and Dolby Vision.** Luge can use both layers of a Profile 7 film on a compatible TV. A recognised minimal layer plays as Dolby Vision 8.1.
- **Keep the 4K picture.** On a supported rooted TV with [DTS Enabler and compatible eARC](#do-i-need-dts-enabler), send Dolby TrueHD with Atmos or DTS-HD including DTS:X to your receiver. Luge can also convert just the audio to Dolby Digital 5.1 or stereo on the TV.
- **Buffering and seeking.** Luge can read ahead over several connections on compatible streams. It limits extra reads during index lookups and can seek in large MKVs with sparse indexes.

### Browsing and watching together

- **Browse your library.** Home focuses on nearby posters and skips loading backdrops as you move quickly across a row. Search and filters skip unused catalogue counts.
- **Set up each viewer.** Choose a Silo profile, protect it with a PIN and use one of 39 interface languages, including English.
- **Watch together.** Approve your phone as a remote. With a signed-in adult profile, create a room or join with a code to watch in sync.

| Browse and filter your movies | Choose a version, audio and subtitles |
| --- | --- |
| [![Movies sorted by title with Sort and Filter controls above the poster grid](docs/screenshots/library.png)](docs/screenshots/library.png) | [![Beacon Sound details with playback choices and related movies](docs/screenshots/details.png)](docs/screenshots/details.png) |

[Artwork credits](#artwork-credits)

## What “bit for bit” means

Pick an edition, choose the file and select your soundtrack and subtitles. Luge asks Silo for the original bytes of that file. On direct play, Silo doesn’t re-encode the picture, convert the soundtrack or burn subtitles into the video.

For example, play a 4K MKV with Dolby TrueHD Atmos and Blu-ray PGS subtitles. With [compatible eARC audio](#do-i-need-dts-enabler), Luge can send the soundtrack to your receiver while it draws the subtitles on the TV.

“Bit for bit” describes the file Silo delivers. The TV can still decode a soundtrack or adapt a Dolby Vision picture. For example, if the receiver can’t play the original soundtrack, Luge can convert the sound on the TV while keeping the original 4K picture.

When an original won’t play, Luge can ask Silo automatically to repackage the selected file or convert it for this play. The **Direct Play Only** preference prevents server conversion. A full picture conversion currently produces SDR video and can replace lossless audio with AAC. Luge tells you when you lose picture or sound quality.

## How Luge differs from Hopper and other webOS apps

Luge and [Hopper](https://github.com/wjbeckett/hopper-webos#features) both play compatible files directly from Silo. The differences matter when you choose a soundtrack or turn on image subtitles.

| | Luge | Hopper |
| --- | --- | --- |
| Dolby TrueHD | Uses DTS Enabler’s driver on a supported rooted TV with a compatible eARC receiver | Supports direct passthrough to an eARC soundbar that advertises TrueHD with LG output set to Auto or Pass Through |
| Image subtitles | Draws embedded Blu-ray PGS on the TV | Uses HLS for image subtitles |
| When audio can’t play directly | Can convert audio locally while preserving the original video | Can use a compatible stream from Silo over HLS |

## Silo feature coverage

- **Sign in and switch viewers.** Scan a QR code, enter a sign-in code or enter your username or email and password. Switch between saved accounts and servers, choose a household profile and use profile PINs and child restrictions.
- **Use your preferred language.** Luge supports 39 interface languages, including English, and follows your Silo profile. If Silo doesn’t send a supported language, Luge checks the TV language. Missing translations use English. Arabic and Hebrew keep the same layout as English.
- **Make Home your own.** Choose which rows appear on Home and in each library and rearrange them. Change poster badges in **Poster Badges**. If your profile and server leave the layout open, Luge starts with 75% Custom Square badges.
- **Browse movies and series.** Search across your library, sort and filter titles, manage collections, browse seasons and episodes, and check the release calendar.
- **Find something to watch.** Browse For You, open Favorites and Watchlist, or use Pick Something for Us. Shuffle a library or collection. Where your server allows requests, ask for missing titles or just one season.
- **Keep your place.** Resume from Continue Watching, review your history, mark titles watched or unwatched and sync progress with Silo.
- **Choose what plays.** Pick an edition or file version, audio track and subtitles. **Playback Options → Version** shows a library name when Silo identifies the file’s library and your profile can see it. Jump to chapters, skip intros, recaps and credits, and choose when the next episode prompt appears.
- **Use subtitles without burning them in.** Choose embedded or external tracks, including SRT, WebVTT and styled ASS/SSA. Embedded image formats include Blu-ray PGS, DVD and DVB subtitles. Save preferences by profile and search for downloadable subtitles where your server offers them.
- **Use your phone as a remote.** Approve a Silo phone connection on the TV to control playback.
- **Recover from a connection problem.** If a delivery node fails before the first frame, Luge can ask your main Silo server for the same original file.

### Playback formats

Luge requests H.264 and HEVC video in MKV, MP4, MOV and M4V files. It can also read compatible HEVC transport streams. Audio options include AAC, Dolby Digital, Dolby Digital Plus, Dolby TrueHD and DTS. The local player can unpack mono and stereo FLAC and ALAC to PCM. For multichannel sound, it can encode Dolby Digital 5.1 at 640 kb/s when the output supports it. Otherwise it can play stereo.

### What you need

You'll need an LG webOS TV and access to a Silo server.

### Do I need DTS Enabler?

You can watch with Luge without root or DTS Enabler. For DTS-HD or Dolby TrueHD passthrough over eARC, Luge needs access to DTS Enabler’s active driver and a compatible receiver. Plain DTS goes to the TV, where DTS Enabler can pass it on. Dolby Digital and Dolby Digital Plus use LG’s sound settings.

If you already use [DTS Restore Plus (DTS Enabler)](https://repo.webosbrew.org/apps/io.github.josippapez.dtsenabler/), keep your setup. Use DTS Enabler to install, activate, update, repair or remove its driver. Luge checks the active audio path and leaves your TV settings alone.

**Upgrading from Luge’s experimental C1 audio setup?** If you used that setup, the update leaves the old permission and cached files in place. To remove them, open **Settings → Playback → Advanced → Remove Luge audio access** in the old version **before updating**. This option is unavailable afterwards. A shared driver can remain active until the TV restarts.

Luge no longer loads or repairs the driver after a restart. Use DTS Enabler on a supported TV, then check **Sound now** in Luge.

### Choosing picture and sound

Open **Settings → Playback → Picture & Sound**. Start with **Picture now** to check your display and the HDR and Dolby Vision settings. Luge chooses the best playable original of the same cut within your quality limit. A saved or manual choice takes priority.

Leave **Passthrough** on **Automatic** to check the receiver, format, channel count and driver access when you press Play. Open **Sound now** to see the audio report for your current setup. The receiver decides how to render Atmos or DTS:X.

**Always, All Formats** tries lossless passthrough for Dolby TrueHD and DTS-HD. **Always DTS-HD and DTS:X** tries it for DTS-HD and DTS:X only. Both need a working eARC connection and driver. Always tries a 7.1 track even when the receiver reports 5.1. On a reported failure, Luge continues with compatible sound and tells you what changed. If the receiver stays silent without reporting a failure, switch to **Automatic**. **Decode on TV** can lose surround or object audio. A playback fallback leaves your saved choice intact.

### Dolby Vision Profile 7 FEL

Luge bundles two builds of the [**Full Enhancement Layer (FEL)** parser](FEL-NOTICE.md) from DTS Restore Plus. Under **Settings → Playback → Picture & Sound**, enable **HDR** and **Dolby Vision**. Leave **Dolby Vision Profile 7** on **Automatic** to use both layers when the TV confirms support. Choose **Always** to try both layers even when support is unclear.

A film with a minimal enhancement layer (MEL) plays in Dolby Vision 8.1 without losing picture detail. If the TV refuses the full layer, Luge tells you what changed and tries again on the next film. **Profile 7 Details** shows the last playback check. Detecting the parser alone cannot confirm how the screen processes a film.

**No root, separate DTS Enabler installation or additional FEL switch is required for this feature.**

### Checking video and motion

During playback, open **More → Signal Information**. Compare the original frame rate with the stream and the rate sent to LG. When available, the panel also shows decoder readings, displayed frames, drops and the TV’s current motion settings. **Unknown** means there’s no current reading. **OSD timing (est.)** estimates the timing of the on-screen display when the TV provides a steady reading. **Cadence at OSD** compares this estimate with the delivered video rate. For example, **5:5 compatible** means the graphics clock allows five ticks per video frame. Luge leaves this comparison **Unknown** if the readings are too uncertain or disagree. These readings cannot verify physical panel refresh or actual frame repetition. Open the same menu to hide the panel.

### Recommended setup

**Upgrading an LG OLED CX or GX on webOS 5**

Install the same Luge package as on other TVs. Install 0.1.17 over the existing app to keep a valid sign-in and PIN from 0.1.6, 0.1.8 or 0.1.9. Sign in again if prompted.

If you’re coming from 0.1.5 RC1 or earlier, revoke this TV’s old sessions in Silo before signing in again. Set up your server and preferences again and approve your phone when prompted. Luge skips the old credentials but leaves their files in place. **Do not downgrade.** Older versions could read those files.

After signing in, enter your previous children’s PIN if asked. If no PIN is in place, set a new PIN before children use the TV. Silo’s profile restrictions still apply.

Luge asks webOS to encrypt a new sign-in. If the TV’s key manager is unavailable, the TV stores the sign-in and PIN verifier **unencrypted** in its database. webOS limits access to Luge’s storage service. Anyone with privileged access to the database could read your session. On a shared TV you don’t trust, choose **Close Luge** before signing in.

**Other models, including C1**

From 0.1.5 RC1 or earlier, install over the existing app and sign in if prompted.

**Installing Luge**

**Without root** — Follow the [webOS Dev Manager guide](https://github.com/webosbrew/dev-manager-desktop) to connect your TV in Developer Mode. Download the .ipk from [GitHub Releases](https://github.com/altheus/Luge/releases), verify its SHA-256 checksum and install it.

**For lossless passthrough on a supported rooted TV**

1. Connect the receiver to your TV’s eARC port. Select **HDMI ARC**, enable **eARC** and set **Digital Sound Output** to **Pass Through**.
2. If you need DTS Enabler, the primary adult viewer can open **Settings → Playback → Picture & Sound → DTS Enabler** in Luge. Choose **Open Homebrew** and select **DTS Enabler** in Homebrew Channel. You can also find it in the [Homebrew catalogue](https://repo.webosbrew.org/apps/io.github.josippapez.dtsenabler/).
3. After installation, open DTS Enabler to activate it. Check **DTS-HD** and **Full-rate** where offered. Luge needs its own access to the eARC device. Access for another app doesn’t carry over.
4. Return to **Picture & Sound** and open **Sound now**. Leave **Passthrough** on **Automatic** for compatible playback if a format is unavailable. Your receiver’s display can confirm which format arrived.

### Privacy and security

Use the bug report form for playback and interface issues. Remove identifying details about your account, server and TV. Report security issues privately.

### Help maintain Luge

**I’m actively looking for maintainers.** I want Luge to be the best Silo client for LG TVs, with the best possible picture and sound. I’d love to share the work, and for the right person I’d happily hand over the project, name and all. If you’d like to help, [open a GitHub issue](https://github.com/altheus/Luge/issues/new) and tell me what you’d like to work on.

### Source and credits

Luge is a modified version of [Płyń](https://github.com/plyn-tv/plyn). Thank you to Płyń’s developers for the player, to Silo and its translation contributors for the interface translations, and to josippapez for DTS Restore Plus. See the [source and build instructions](BUILD.md) for the TV package.

Luge is independent of Płyń, Silo, LG, Dolby and DTS.

### Artwork credits

- [Spring](https://studio.blender.org/projects/spring/) (frame 1669) © Blender Foundation | cloud.blender.org/spring · [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/)
- [Tears of Steel](https://media.xiph.org/tearsofsteel/tearsofsteel-4k-tiff/README.txt) (4K frame 560) (CC) Blender Foundation | mango.blender.org · [CC BY 3.0](https://creativecommons.org/licenses/by/3.0/)

Both stills were resized and cropped. The remaining posters, backdrops and Beacon Sound lettering were created for Luge.
