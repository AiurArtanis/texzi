# Texzi patch to markdown 1.0.0

Source is the published `markdown-1.0.0.crate` from crates.io. SHA-256
`a5cab8f2cadc416a82d2e783a1946388b31654d391d1c7d92cc1f03e295b1deb`.
The upstream MIT license is in `license`.

`src/util/edit_map.rs` indexes pending edits by original event position.
Positions are consumed in the same order, and additions and removals at
the same position retain their original prepend, append, and sum rules.

For Texzi #256, `ParseOptions::empty_child_marker` opts the rich reader into
one exception to blank-marker interruption in `src/construct/list_item.rs`.
Only a list-only parent stack and a single space after the marker qualify.
The next line must be blank, absent or dedented beyond the parent. Existing
nested siblings keep the regular GFM separator requirement (#265).
Bare setext underlines and top-level markers retain the ordinary rules.
The default, CommonMark and GFM presets leave this option disabled.
