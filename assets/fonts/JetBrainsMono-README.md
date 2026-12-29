# JetBrains Mono without ligatures

Source: [JetBrains Mono 2.304](https://github.com/JetBrains/JetBrainsMono), SIL Open Font License 1.1.
Full notice: [JetBrainsMono-LICENSE.txt](JetBrainsMono-LICENSE.txt). The licence names no reserved font name.

`JetBrainsMono-Regular.ttf` is the upstream file (SHA-256 a0bf60ef...138f) with one change: the feature `calt`, which
holds the ligatures, has no lookups. So `==`, `~=` and `<=` are drawn as two signs, as they are typed. Five bytes
differ (the lookup count and the two checksums); glyphs, widths and hints are untouched, and text keeps its place.
The change is in the file because egui 0.36 shapes text with the default features and offers no switch.

To rebuild: `python3 tool/font-no-ligatures.py UPSTREAM.ttf assets/fonts/JetBrainsMono-Regular.ttf`. The script checks
the hash of the upstream file, which is the version of this file before the change in the history of the repository.
