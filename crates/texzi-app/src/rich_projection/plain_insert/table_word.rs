//! A body row in an ordinary pipe table is parsed independently of the other
//! rows, using the original header and alignment. Never infer cell ownership
//! from visible text (neighbouring rows may be identical).
use super::super::{import_format, parse_options, text_map::Unit};
use super::{Projection, SourceEdit, TextMap};
use nsh_base::rich_editor::{
    formats::DocFormat,
    model::{Node, ResolvedPos},
};
use texzi_markdown::{incremental::TableRow, mapping::shifted_range};

fn witness(
    table: &Node,
    row: usize,
    rich: usize,
    site: &TableRow,
    input: &str,
) -> Option<Vec<Unit>> {
    let ast = import_format().parse_mdast(input, &parse_options()).ok()?;
    let [markdown::mdast::Node::Table(t)] = ast.children()?.as_slice() else {
        return None;
    };
    let [_, body] = t.children.as_slice() else {
        return None;
    };
    let span = body.position()?;
    if span.start.offset != site.heading.end || span.end.offset != input.len() {
        return None;
    }
    let doc = import_format().parse(table.ty().schema(), input).ok()?;
    if doc.child_count() != 1 {
        return None;
    }
    let mini = doc.child(0);
    if !mini.same_markup(table)
        || mini.child_count() != 2
        || mini.child(0) != table.child(0)
        || mini.child(1) != table.child(row)
    {
        return None;
    }
    let map = TextMap::build(
        mini.child(1),
        body,
        input,
        false,
        site.heading.end..input.len(),
        false,
    );
    if map.units.is_empty() || map.inline_start != map.units.len() {
        return None;
    }
    map.units
        .iter()
        .map(|unit| {
            Some(Unit {
                rich: shifted_range(&unit.rich, 0, rich)?,
                source: shifted_range(&unit.source, site.heading.end, site.line.start)?,
            })
        })
        .collect()
}

/// The caller has checked a single nonstructural insertion without marks.
/// The rest of this document must be the same table, row for row.
pub(super) fn insert(
    current: &Projection,
    next: &Node,
    pos: &ResolvedPos,
    text: &str,
) -> Option<(SourceEdit, Projection)> {
    let [block] = current.blocks.as_slice() else {
        return None;
    };
    let table = &block.node;
    let map = &block.text_map;
    if pos.depth != 4
        || pos.node(1) != table
        || pos.node(2).ty().name() != "tableRow"
        || pos.node(3).ty().name() != "tableCell"
        || pos.parent().ty().name() != "paragraph"
        || pos.text_offset() == 0
        || !pos.parent().child(pos.index(4)).marks().is_empty()
        || block.source.start != 0
        || !matches!(current.source.get(block.source.end..)?, "" | "\n")
        || !current.literal_footnotes.is_empty()
        || !current.generated_spaces.is_empty()
        || !map.wiki.is_empty()
        || map.inline_start != map.units.len()
    {
        return None;
    }
    let row = pos.index(1);
    let at = block.unique_text_source(pos.pos)?;
    let raw = &current.source[..block.source.end];
    let site = TableRow::for_insert(raw, row, at, text)?;
    let target = next.child(0);
    if !table.same_markup(target)
        || table.child_count() != target.child_count()
        || (0..table.child_count()).any(|i| i != row && table.child(i) != target.child(i))
    {
        return None;
    }

    let line = raw.get(site.line.clone())?;
    let byte = at - site.line.start;
    let mut edited = line.to_owned();
    edited.insert_str(byte, text);
    if !super::boundary(line, byte)
        || !super::boundary(&edited, byte)
        || !super::boundary(&edited, byte + text.len())
    {
        return None;
    }
    let header = &raw[site.heading.clone()];
    let rich = pos.before(2);
    let old = witness(table, row, rich, &site, &[header, line].concat())?;
    let first = map
        .units
        .partition_point(|u| u.source.end <= site.line.start);
    let last = map
        .units
        .partition_point(|u| u.source.start < site.line.end);
    if map.units.get(first..last)? != old {
        return None;
    }
    let new = witness(target, row, rich, &site, &[header, &edited].concat())?;
    // Text units are ordered in both coordinate spaces. There are no inline
    // objects or Wiki labels in this path. The suffix moves by two different
    // deltas and must not retain raw unit positions from the previous revision.
    let width = text.encode_utf16().count();
    let mut units = Vec::with_capacity(map.units.len() - old.len() + new.len());
    units.extend_from_slice(&map.units[..first]);
    units.extend(new);
    for unit in &map.units[last..] {
        units.push(Unit {
            rich: shifted_range(&unit.rich, 0, width)?,
            source: shifted_range(&unit.source, 0, text.len())?,
        });
    }
    let next_map = TextMap {
        inline_start: units.len(),
        units: units.into(),
        wiki: Vec::new(),
    };
    if next_map.rich_position(at + text.len()) != Some(pos.pos + width)
        || next_map.source_positions(pos.pos + width) != [at + text.len()]
    {
        return None;
    }
    let mut changed = block.clone();
    changed.node = target.clone();
    changed.text_map = next_map;
    changed.source.end += text.len();
    changed.table_cells.take();

    let mut source = String::with_capacity(current.source.len() + text.len());
    source.push_str(&current.source[..at]);
    source.push_str(text);
    source.push_str(&current.source[at..]);
    Some((
        (at..at, text.into()),
        super::rebuilt(next, source, vec![changed], Vec::new()),
    ))
}
