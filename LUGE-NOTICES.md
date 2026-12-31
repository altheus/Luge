# What this package adds to Plyn

Luge modifies Plyn revision f7a4da94bad123ea01294d8629acbd1917632e88 (27 December 2026). This is the player of Luge, a changed copy of Plyn (Copyright (c) 2026 Gleb Linnik and contributors, GPL-3.0-or-later).
It isn't made or supported by Plyn's authors. It has another name, icon and opening picture, plays what the Luge app
asks for, and leaves out Plyn's screens, accounts and reports. `THIRD-PARTY-NOTICES.md` and `LICENSING.md` are Plyn's own.
They also name parts that this package doesn't hold: the crash reporter, libswscale, the sample pictures and the Tizen package.

| Part | Where | Licence |
| --- | --- | --- |
| [Silo interface translations](https://github.com/Silo-Server/silo-translations/tree/d1e2a8ba673ccf77efc3e71e9ac0fa026284eb69), selected and converted to Rust tables by Luge on 30 December 2026 | `plxnative` | AGPL-3.0, `licenses/Silo-translations.txt` |
| Plyn, as changed for Luge | `plxnative` | GPL-3.0-or-later, `licenses/LICENSE` |
| Plyn native storage service | `plxnative-storage` | GPL-3.0-or-later, `licenses/LICENSE` |
| Reading ahead over several connections | in `plxnative` | GPL-3.0-or-later |
| The agreement with the Luge app | in `plxnative` | GPL-3.0-or-later |
| Dolby Vision Profile 7 FEL parser (`dovifelparse`) from DTS Restore Plus, with the reference-picture fix and two sandbox path changes for GStreamer 1.16 | `libgstdovifel.so` | LGPL-2.1-or-later, `licenses/LGPL-2.1.txt` |
| The same project’s GStreamer 1.24 parser with the reference-picture fix | `fel/gst124/libgstdovifel.so` | LGPL-2.1-or-later, `licenses/LGPL-2.1.txt` |

See [FEL-NOTICE.md](FEL-NOTICE.md) for the corresponding sources and instructions for replacing either parser.

Luge's icon and opening picture are Luge's own.
