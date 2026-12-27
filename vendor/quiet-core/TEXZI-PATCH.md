# Quiet core emoji table

Based on [Quiet.md fdl_core 0.2.1](https://github.com/s1dashu/quiet-md/tree/a3a866c4aa0c1e43437369b64827ec8c6ae1c52e/crates/core).
See NOTICE for the original integration and LICENSE-Emoji-Mart for the data.

For [Texzi #200](https://github.com/AiurArtanis/texzi/issues/200), src/emoji.rs
declares TSV as a single immutable static string reference. The original const
embedded three identical 225,276-byte payloads in the Windows GUI. The three
readers (by_id, HTML paste and Texzi callout editing) all borrow the table at
runtime. The TSV, its order and tab-separated fields, and lookups are unchanged.

On update, check for new const-context consumers before carrying the change.
Keep it only while the release GUI contains fewer copies of the exact TSV and
the package improves without a runtime regression. Recheck shortcodes,
pasted callouts, emoji markers, licenses and the dependency inventory.
