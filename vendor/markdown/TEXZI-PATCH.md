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

## Containers (#318, #330)

Eight small corrections of state that the parser kept too long or dropped too
early. All of them bring the reading to CommonMark and GFM. The cases are in
`crates/texzi-markdown/tests/containers.rs`; the published version fails eight
of the nine tests, the ninth guards these corrections themselves.
Among 75,014 random documents, the blocks of 5,576 more agree with markdown-it
than before. The 19 that no longer do have a line directly below a link
definition, which CommonMark reads as the rest of that paragraph. 960,000
random readings end without a panic, and no block behind a blank line depends on
what is above it any more, except for lists that join.

- `construct/list_item.rs`, `item_exit`: the end of an item is its own exit.
  An item that directly follows was counted in, when an unclosed fence, `$$` or
  `<!--` took the line ending between them. A list of the other kind behind it
  then ended in a panic ("mismatched (non-jsx)"), one of the same kind became a
  list in the list.
- `construct/heading_setext.rs`: two headings with underlines, of which the
  second starts with a line of two dashes, ended in a panic ("Cannot push to
  non-parent").
- `construct/heading_setext.rs`, `thematic_break`: three dashes below such a
  heading or below a definition are a rule. They were read as text.
- `construct/document.rs`, `exit_containers`: a container that ends after a line
  leaves the paragraph of that line open. `4.` below a paragraph below a list is
  text, as it is elsewhere.
- `construct/document.rs`, `container_new_after`, and `construct/flow.rs`,
  `start`: only the first marker in a line interrupts the paragraph above.
  `- 2. a`, `1. -` and `-     code` below a paragraph start their inner block.
- `construct/document.rs`, `flow_end`: behind the last line ending nothing is
  lazy any more. An unclosed fence below a list keeps its last line ending.
- `construct/gfm_table.rs`: a table row that ends in a bar and is followed by a
  lazy line no longer adds a cell to the next table, which was read as text.
- `construct/code_indented.rs`: indented code goes on in the next line when its
  first line starts or ends a container.
