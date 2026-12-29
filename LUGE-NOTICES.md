# What this package adds to Plyn

Luge modifies Plyn revision f7a4da94bad123ea01294d8629acbd1917632e88 (27 December 2026). This is the player of Luge, a changed copy of Plyn (Copyright (c) 2026 Gleb Linnik and contributors, GPL-3.0-or-later).
It isn't made or supported by Plyn's authors. It has another name, icon and opening picture, plays what the Luge app
asks for, and leaves out Plyn's screens, accounts and reports. `THIRD-PARTY-NOTICES.md` and `LICENSING.md` are Plyn's own.
They also name parts that this package doesn't hold: the crash reporter, libswscale, the Asian font (unless
`appfont-cjk.ttf` is here), the sample pictures, the storage helper and the Tizen package.

| Part | Where | Licence |
| --- | --- | --- |
| Plyn, as changed for Luge | `plxnative` | GPL-3.0-or-later, `licenses/LICENSE` |
| Reading ahead over several connections | in `plxnative` | GPL-3.0-or-later |
| The agreement with the Luge app | in `plxnative` | GPL-3.0-or-later |
| Dolby Vision Profile 7 FEL parser (`dovifelparse`) from DTS Restore Plus, with two sandbox path changes for GStreamer 1.16 | `libgstdovifel.so` | LGPL-2.1-or-later, `licenses/LGPL-2.1.txt` |
| The same project’s unmodified GStreamer 1.24 parser | `fel/gst124/libgstdovifel.so` | LGPL-2.1-or-later, `licenses/LGPL-2.1.txt` |

See [FEL-NOTICE.md](FEL-NOTICE.md) for the corresponding sources and instructions for replacing either parser.

Luge's icon and opening picture are Luge's own.

## Optional lossless audio

After the owner approves setup, Luge can obtain two separate, unmodified files from Native Jelly by sostk, revision `dd309e3a1c4d4c85a3b2687594dc05c16f402a24`. The IPK contains neither file. The [earc_route source, build instructions and notices](https://github.com/sostk/native-jelly/tree/dd309e3a1c4d4c85a3b2687594dc05c16f402a24/companion/hbr/earc_route) credit DTS Restore Plus, Glasshouse and lg-g5-dts. These components use [GPL-2.0-only](https://github.com/sostk/native-jelly/blob/dd309e3a1c4d4c85a3b2687594dc05c16f402a24/companion/hbr/earc_route/LICENSE).

| File | SHA-256 |
| --- | --- |
| `out/earc_route-4.4.ko` | `f0795a347d5a504bf999b01e6df00a31f3c1d7a66f5cfcb3bab8379bc3ee064d` |
| `earc-route-load.sh` | `709777ec9a690b58cea9b0273101503dc94aa3498ba94c8eb72f0bbf37355df9` |
