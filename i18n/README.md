# Luge interface translations

The interface reuses translations by the [Silo translation contributors](https://github.com/Silo-Server/silo-translations/tree/d1e2a8ba673ccf77efc3e71e9ac0fa026284eb69), under the [GNU Affero General Public License, version 3](LICENSE). The package also carries the upstream licence in `licenses/Silo-translations.txt`.

On 30 December 2026 Luge selected interface keys from the Silo ARB catalogues and converted them into an offline Rust table. The table contains the original strings and expands the episode count pattern into cardinal plural forms. Luge chooses the form with ICU4X for the selected locale. Missing messages use English for that key. The server name, season number and remaining time are substituted once at display time. Each language can put its hour and minute fields in either order. The card type follows the interface language. A supplied title or caption stays as written.

The effective profile setting `ui.app_language` takes precedence. An unset or unsupported language uses the TV’s interface locale. English is the last fallback. This setting only affects the interface. Audio, subtitle and metadata languages keep their own preferences.

## Rebuild

From the repository root, use Python 3 to check the bundled source or regenerate the Rust file without a network connection.

```sh
python3 i18n/generate.py --check
python3 i18n/generate.py
```

To verify extraction from a local Silo translations Git checkout containing the pinned revision, run the following command.

```sh
python3 i18n/generate.py --source /path/to/silo-translations --check
```

`source.json` records the commit, original input hashes, ordered language tags, directions and selected keys. `catalog.json` holds the corresponding Silo text. `luge.json` contains the separate Luge wording for pairing instructions, keyboard controls, PIN help, watchlist state, recent searches and Picture & Sound. Each entry uses the same language tags and fallback rules. Without `--check`, the source option refreshes the selected catalogue and the generated table. The generator rejects a different licence, changed pinned input, duplicate fields, unknown plural syntax and mismatched placeholders. Add a new key to the ordered selection before re-extracting. Keep local wording separate from the Silo text.

Additional groups of interface labels may live in `luge-*.json` beside `luge.json`.
Use the same language order and include every label in every language. The generator
reads the base file first, then the groups in filename order. Keys must be unique
across groups. Regenerate the Rust table after combining changes from different groups.

The four profile limit labels in `luge-limits.json` come from the [Silo Apple catalogue](https://github.com/Silo-Server/silo-apple/blob/0903a9641cf44346a47e76fccb9fdc88aa580cd3/iosApp/iosApp/Localizable.xcstrings) under the same GNU Affero General Public License. They correspond to `profiles.edit.age`, `profiles.edit.quality`, `profiles.edit.requireAge` and `profiles.edit.noLimit`.

The four Watch Together labels in `luge-rooms.json` come from the same [Silo Apple TV catalogue](https://github.com/Silo-Server/silo-apple/blob/0903a9641cf44346a47e76fccb9fdc88aa580cd3/iosApp/iosApp/Localizable.xcstrings) under the same licence. They use `watchParty.end.confirm`, `watchParty.end.confirmTitle`, `watchParty.leave.hostBody` and `watchParty.options.leave`. The hub, code keypad and title picker labels use `watchParty.page.start`, `watchParty.page.unavailable`, `watchParty.code.joinParty`, `watchParty.button.chooseTitle`, `watchParty.picker.recentMovies`, `watchParty.picker.emptyTitle`, `watchParty.error.titleUnavailable`, `collections.delete`, `setup.connecting`, `settings.saving` and `settings.notInterested.loading` from the same catalogue. Replacing a chosen title adds `watchParty.button.changeTitle`, `watchParty.confirm.choose`, `watchParty.picker.close`, `common.retry` and `curation.currentBadge`. The device setting `luge.roomsSetting` also adapts translations from that Silo Apple catalogue under the same licence.

The five labels in `luge-rooms-original.json` (an unknown room code, playback still running, a room that changed or ended, an unconfirmed update, and a version chosen by the server) are Luge's own wording, not Silo or upstream text. They were machine written and have had no native review.

`luge-player.json` holds the player controls' words: Pause, Audio, Stats, Chapters, the finish time and a numbered
chapter. They come from the Silo Apple TV app's own string catalogue, whose translations have the same contributors
and licence as above.
