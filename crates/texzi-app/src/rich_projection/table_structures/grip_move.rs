//! Source edits for a confirmed row/column grip permutation of a GFM table.
use super::{Projection, SourceEdit, SourceRow, SourceTable};
use nsh_base::rich_editor::{
    model::Node,
    state::Transaction,
    tables::commands::{TABLE_GRIP_MOVE, TableGripMove},
};

pub(in crate::rich_projection) fn verified(
    p: &Projection,
    next: &Node,
    trs: &[Transaction],
) -> Result<Option<(Vec<SourceEdit>, Projection)>, String> {
    let mut tagged = trs.iter().filter_map(|tr| tr.get_meta(TABLE_GRIP_MOVE));
    let Some(meta) = tagged.next() else {
        return Ok(None);
    };
    if tagged.next().is_some() {
        return Err("表格移动包含重复请求".into());
    }
    let movement: TableGripMove =
        serde_json::from_value(meta.clone()).map_err(|_| "表格移动范围无效")?;
    let index = p
        .doc
        .resolve(movement.table)
        .map_err(|_| "原表格位置无效")?;
    if index.depth != 0 {
        return Err("只能移动普通 Markdown 表格的行列".into());
    }
    let block = p
        .blocks
        .get(index.index(0))
        .filter(|b| !b.opaque && b.node.ty().name() == "table")
        .ok_or("原表格已变化")?;
    let table = SourceTable::parse(block, &p.source, None)?;
    let size = if movement.columns {
        table.columns
    } else {
        table.rows.len()
    };
    let order = movement.order(size).ok_or("表格移动的起止范围已变化")?;
    let mut edits = Vec::new();
    let mut replace = |dst: &std::ops::Range<usize>, src: &std::ops::Range<usize>| {
        if p.source[dst.clone()] != p.source[src.clone()] {
            edits.push((dst.clone(), p.source[src.clone()].to_owned()));
        }
    };
    if movement.columns {
        // Cell ranges include authored padding. Pipes, row wrappers and physical line endings stay in place.
        let mut row = |r: &SourceRow| {
            for (dst, &src) in order.iter().enumerate().filter(|(i, j)| *i != **j) {
                replace(&r.cells[dst], &r.cells[src]);
            }
        };
        row(&table.rows[0]);
        row(&table.separator);
        for r in &table.rows[1..] {
            row(r);
        }
    } else {
        if order[0] != 0 {
            return Err("移动数据行时保留 Markdown 表头，请选择表头以下的位置".into());
        }
        for (dst, &src) in order.iter().enumerate().filter(|(i, j)| *i != **j) {
            replace(&table.rows[dst].range, &table.rows[src].range);
        }
    }
    let mut raw = String::with_capacity(p.source.len());
    let mut last = 0;
    for (range, text) in &edits {
        raw.push_str(&p.source[last..range.start]);
        raw.push_str(text);
        last = range.end;
    }
    raw.push_str(&p.source[last..]);
    let parsed = Projection::parse_live(next, raw)?;
    if parsed.doc != *next {
        return Err("移动后的表格未能按原文格式往返，文件未变".into());
    }
    Ok(Some((edits, parsed)))
}
