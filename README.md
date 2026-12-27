# Luge

Luge is a Silo client for LG webOS TVs, built on Plyn. Plyn's amazing developers showed me what was possible. I want to get the original picture and sound to your hardware without converting either along the way.

**First public alpha.** Expect bugs. Use Luge at your own risk. LG doesn't support it. Luge isn't in Homebrew Channel yet. I plan to submit it.

**Take it further.** My goal is the best possible Silo client with the best possible playback, and I'd love help getting there. Report a bug, send a fix, fork it or rewrite it. I'd welcome co-maintainers, and for the right person I'd happily hand over the project, name and all. If that's you, please get in touch.

### What you need

You'll need an LG webOS TV and access to a Silo server.

### LG C1

Runs without root. Lossless audio to your receiver needs a rooted TV with DTS Restore Plus and some extra setup.

### Do I need DTS Enabler?

**For ordinary playback, no.** Luge runs without root or DTS Enabler.

**For lossless audio on the LG C1, yes.** Dolby TrueHD Atmos and DTS-HD Master Audio passthrough require a rooted C1, DTS Restore Plus (DTS Enabler) with DTS-HD and Full-rate enabled, and a compatible eARC receiver.

Luge uses Plyn to deliver the original audio track. DTS Enabler provides the underlying high-bitrate eARC support.

**Dolby Vision FEL is separate.** Luge includes its own copy of the FEL parser from DTS Restore Plus. FEL support is experimental.

### Recommended setup

For the LG C1 setup above, start with a rooted TV running [Homebrew Channel](https://github.com/webosbrew/webos-homebrew-channel). Rooting can damage your TV. Proceed at your own risk.

1. Install [Glasshouse](https://github.com/rorygallagher2024/glasshouse) using its guide.
2. In Glasshouse, install [DTS Restore Plus](https://github.com/josippapez/dts_restore_plus) if you haven't already. Enable DTS-HD and Full-rate.
3. Download the Luge .ipk from GitHub Releases and check its SHA-256 checksum against the release. In Glasshouse, open **Apps**, enable **Install app from a URL or file**, install the verified file, then turn the setting off again.

**Without root** — Follow the [webOS Dev Manager guide](https://github.com/webosbrew/dev-manager-desktop) to connect your TV in Developer Mode and install the same verified .ipk.

### Privacy and security

GitHub Issues are public. Use the bug report form and leave out anything that identifies you, your server or your TV. If you find a security problem, report it privately. Please don't post details in an issue.

### Source and credits

Luge is a modified version of Plyn. Thank you to Plyn's developers for the player, and to josippapez for DTS Restore Plus. The source and build instructions for this alpha are linked from the release.

Luge is independent of Plyn, Silo, LG, Dolby and DTS. None of them endorses or supports Luge.
