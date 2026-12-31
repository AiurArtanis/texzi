//! The links in one block. A block that did not change keeps what was read for
//! it, so that a key in a long text does not read all of it again (#129, #226).
use super::{
    Block, Projection, import_format, line_end, line_start, parse_options,
    resources::{self, ResourceTarget},
};
use std::{
    cell::Cell,
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering::Relaxed},
    },
};

#[cfg(test)]
thread_local! {
    /// How many blocks were read for their links.
    static BLOCKS_READ: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Links and images, by their bytes from the start of the block's first line.
pub(super) struct Links {
    pub(super) targets: Vec<ResourceTarget>,
    /// What the parser read for them.
    text: String,
    /// The projection that last had the same text for the block.
    checked: AtomicU64,
}

/// The definitions of links in a document, as they are written.
pub(super) struct Names {
    /// Different for each projection.
    id: u64,
    /// `None` if one can be inside of another block.
    text: Option<String>,
    /// How many blocks were read together with them.
    used: Cell<usize>,
}

/// Definitions are read again with each block. Beyond this many blocks it is
/// less work to read the whole text once.
const BLOCKS_WITH_NAMES: usize = 4;

#[derive(Default)]
pub(super) struct Cache(Mutex<Option<Arc<Links>>>);

impl Clone for Cache {
    fn clone(&self) -> Self {
        Self(Mutex::new(self.get()))
    }
}

impl Cache {
    fn get(&self) -> Option<Arc<Links>> {
        self.0.lock().ok()?.clone()
    }
}

impl Projection {
    fn link_names(&self) -> &Names {
        static LAST: AtomicU64 = AtomicU64::new(0);
        self.link_names.get_or_init(|| Names {
            id: 1 + LAST.fetch_add(1, Relaxed),
            text: self.own_definitions(),
            used: Cell::new(0),
        })
    }

    fn own_definitions(&self) -> Option<String> {
        let mut names = String::new();
        if self.source.contains("]:") {
            for block in &self.blocks {
                let raw = &self.source[block.source.clone()];
                if !raw.contains("]:") || block.frontmatter.is_some() {
                    continue;
                }
                if block.opaque && raw.starts_with('[') && !raw.starts_with("[^") {
                    names.push_str(raw);
                    names.push_str("\n\n");
                } else if block.opaque
                    || !matches!(
                        block.node.ty().name(),
                        "paragraph" | "heading" | "table" | "codeBlock"
                    )
                {
                    return None;
                }
            }
        }
        Some(names)
    }

    /// The links in a block and the byte that they count from. Without an
    /// answer the complete document has to be asked.
    pub(super) fn block_links(&self, block: &Block) -> Option<(usize, Arc<Links>)> {
        let Names { id, text, used } = self.link_names();
        let names = text.as_deref()?;
        let start = line_start(&self.source, block.source.start);
        let end = line_end(&self.source, block.source.end);
        let known = block.links.get();
        if let Some(known) = &known
            && known.checked.load(Relaxed) == *id
        {
            return Some((start, known.clone()));
        }
        let raw = self.source.get(start..end)?;
        // The end of the text can be read in another way than that of a line.
        let below = &self.source[end..];
        let breaks = below.bytes().take(2).take_while(|&b| b == b'\n').count();
        // Directly below another line, text and the heading of a table are what
        // cannot end a paragraph. On their own they might begin something else.
        // A line that marks what is above it is never one of these.
        let above = start
            .checked_sub(1)
            .map_or("", |end| &self.source[line_start(&self.source, end)..end]);
        let marks = |line: &str| {
            line.trim_matches(['|', ':', '-', '=', ' ', '\t'])
                .is_empty()
        };
        let open = matches!(block.node.ty().name(), "paragraph" | "table")
            && !above.trim().is_empty()
            && !marks(raw.lines().next().unwrap_or_default());
        let before = [names, if open { "x\n" } else { "" }].concat();
        let text = [&before, raw, &below[..breaks]].concat();
        if let Some(known) = known.filter(|known| known.text == text) {
            #[cfg(test)]
            self.assert_like_the_complete_index(block, start, &known);
            known.checked.store(*id, Relaxed);
            return Some((start, known));
        }
        used.set(used.get() + 1);
        let mut targets = Vec::new();
        let own = if !names.is_empty() && used.get() > BLOCKS_WITH_NAMES {
            let all = self.resource_entries().ok()?;
            let from = all.partition_point(|target| target.source.start < start);
            let inside = all[from..].iter();
            targets.extend(
                inside
                    .take_while(|target| target.source.start < end)
                    .cloned(),
            );
            start..end
        } else {
            #[cfg(test)]
            BLOCKS_READ.set(BLOCKS_READ.get() + 1);
            let tree = import_format().parse_mdast(&text, &parse_options()).ok()?;
            let mut defined = HashMap::new();
            resources::definitions(&tree, &mut defined);
            resources::targets(&tree, &defined, &mut targets);
            before.len()..before.len() + raw.len()
        };
        targets.retain(|target| own.start <= target.source.start && target.source.end <= own.end);
        for target in &mut targets {
            target.source.start -= own.start;
            target.source.end -= own.start;
        }
        let links = Arc::new(Links {
            targets,
            text,
            checked: AtomicU64::new(*id),
        });
        #[cfg(test)]
        self.assert_like_the_complete_index(block, start, &links);
        *block.links.0.lock().ok()? = Some(links.clone());
        Some((start, links))
    }

    #[cfg(test)]
    fn assert_like_the_complete_index(&self, block: &Block, start: usize, links: &Links) {
        // Long texts are compared in tests of their own.
        if self.source.len() > 60_000 {
            return;
        }
        let all = self.uncounted_resource_entries();
        assert!(all.is_sorted_by_key(|target| target.source.start));
        let inside = all.iter().filter(|target| {
            target.source.start >= block.source.start && target.source.end <= block.source.end
        });
        let mut moved = links.targets.clone();
        for target in &mut moved {
            target.source = start + target.source.start..start + target.source.end;
        }
        assert!(
            inside.eq(&moved),
            "{moved:?} for {:?} of {:?}",
            block.source,
            self.source
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rich_projection::manager;

    /// How many blocks were read to know the links of all.
    fn read(projection: &Projection) -> usize {
        let before = BLOCKS_READ.get();
        for block in projection.blocks.iter().filter(|block| !block.opaque) {
            projection.block_links(block);
        }
        BLOCKS_READ.get() - before
    }

    fn urls(projection: &Projection) -> Vec<String> {
        let blocks = projection.blocks.iter().filter(|block| !block.opaque);
        let links = blocks.filter_map(|block| projection.block_links(block));
        links
            .flat_map(|(_, links)| links.targets.clone())
            .map(|target| target.values.url)
            .collect()
    }

    #[test]
    fn a_change_reads_only_the_links_of_its_own_block() {
        let manager = manager();
        let part = |i: usize| {
            format!("- [item {i}](a{i}.md)\n\n第 {i} 段 [b](b{i}.md) 与 ![c](c.png)\n\n")
        };
        let text: String = (0..50).map(part).collect();
        let text = text.trim_end();
        let first = Projection::parse(manager.schema(), text.into()).unwrap();
        assert_eq!(read(&first), 100);
        assert_eq!(read(&first), 0);
        for (from, to, blocks) in [
            ("第 7 段", "第 7 段落", 1),
            ("(b30.md)", "(other.md)", 1),
            ("第 0 段", "甲\n\n第 0 段", 2),
            ("第 49 段 [b](b49.md)", "第 49 段", 1),
        ] {
            let next = first
                .follow(text.replacen(from, to, 1), Vec::new(), None)
                .unwrap();
            assert_eq!(read(&next), blocks, "{to:?}");
        }
    }

    #[test]
    fn names_are_known_in_every_block_and_change_with_their_definition() {
        let manager = manager();
        let text = "[a] and [b][a]\n\n- [A][]\n\n| x |\n| - |\n| [a] |\n\n[a]: /one \"T\"\n\nend";
        let first = Projection::parse(manager.schema(), text.into()).unwrap();
        assert_eq!(urls(&first), ["/one"; 4]);
        let next = text.replace("/one", "/two");
        let next = first.follow(next, Vec::new(), None).unwrap();
        assert_eq!(urls(&next), ["/two"; 4]);
        // Many blocks take their names from one reading of the whole text.
        let many = "[a]: /u\n\n".to_owned() + &"- [a]\n\n> [a]\n\n".repeat(30);
        let many = Projection::parse(manager.schema(), many).unwrap();
        assert_eq!(read(&many), BLOCKS_WITH_NAMES);
        assert_eq!(urls(&many), ["/u"; 60]);
        // One inside of another block belongs to the whole text just as well.
        let inside = Projection::parse(manager.schema(), "[a]\n\n> [a]: /x\n".into()).unwrap();
        assert!(inside.block_links(&inside.blocks[0]).is_none());
    }
}
