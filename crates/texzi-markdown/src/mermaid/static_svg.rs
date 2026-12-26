//! A strict subset for read-only preview, on top of NSH's resolver and budgets.
//! No SVGZ, DTDs, scripts, handlers, document-level inclusion or navigable links.
//! Internal paint and shape references may still point at local fragment IDs.
pub fn is_static_svg(bytes: &[u8]) -> bool {
    if bytes.len() > 16 * 1024 * 1024 {
        return false;
    }
    let Ok(xml) = std::str::from_utf8(bytes) else {
        return false;
    };
    let Ok(doc) = roxmltree::Document::parse_with_options(
        xml,
        roxmltree::ParsingOptions {
            nodes_limit: 100_000,
            ..Default::default()
        },
    ) else {
        return false;
    };
    if doc.root_element().tag_name().name() != "svg" {
        return false;
    }
    for node in doc.descendants() {
        if node.is_pi() {
            return false;
        }
        if !node.is_element() {
            continue;
        }
        let element = node.tag_name().name().to_ascii_lowercase();
        if matches!(
            element.as_str(),
            "a" | "image"
                | "feimage"
                | "script"
                | "foreignobject"
                | "iframe"
                | "audio"
                | "video"
                | "object"
                | "embed"
                | "handler"
                | "set"
                | "discard"
        ) || element.starts_with("animate")
        {
            return false;
        }
        if element == "style" {
            let css: String = node
                .children()
                .filter(|n| n.is_text())
                .filter_map(|n| n.text())
                .collect();
            if !local_styles(&css) {
                return false;
            }
        }
        for attr in node.attributes() {
            let key = attr.name().to_ascii_lowercase();
            if key.starts_with("on")
                || matches!(key.as_str(), "src" | "base")
                || (key == "href" && !attr.value().starts_with('#'))
            {
                return false;
            }
            if matches!(
                key.as_str(),
                "style"
                    | "filter"
                    | "fill"
                    | "stroke"
                    | "mask"
                    | "clip-path"
                    | "cursor"
                    | "color-profile"
                    | "marker"
                    | "marker-start"
                    | "marker-mid"
                    | "marker-end"
            ) && !local_styles(attr.value())
            {
                return false;
            }
        }
    }
    true
}

fn local_styles(css: &str) -> bool {
    if css.contains(['\\', '@']) || css.contains("/*") {
        return false;
    }
    let lower = css.to_ascii_lowercase();
    lower.split("url").skip(1).all(|rest| {
        rest.trim_start().strip_prefix('(').is_none_or(|url| {
            url.trim_start()
                .trim_start_matches(['\'', '"'])
                .starts_with('#')
        })
    })
}
