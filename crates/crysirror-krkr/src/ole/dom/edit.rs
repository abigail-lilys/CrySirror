// SPDX-License-Identifier: MPL-2.0
//! Validate the whole edit before publishing a generation to document,
//! node and list aliases. Reloaded documents have distinct tree identities.
use super::*;

pub(super) fn escaped(value: &str, attr: bool) -> Result<String> {
    if value.len() > MAX_SOURCE {
        return Err(error("XML value too large"));
    }
    let mut out = String::new();
    for c in value.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' if attr => out.push_str("&quot;"),
            '\r' => out.push_str("&#13;"),
            '\n' if attr => out.push_str("&#10;"),
            '\t' if attr => out.push_str("&#9;"),
            _ => out.push(c),
        }
        if out.len() > MAX_SOURCE {
            return Err(error("XML value too large"));
        }
    }
    Ok(out)
}

fn replace(
    rt: &mut Rt,
    old: &Arc<Tree>,
    range: Range<usize>,
    replacement: &str,
    keep: Option<usize>,
) -> Result<()> {
    let size = old.source.len() - range.len() + replacement.len();
    if size > MAX_SOURCE {
        return Err(error("XML input too large"));
    }
    let mut source = String::with_capacity(size);
    source.push_str(&old.source[..range.start]);
    source.push_str(replacement);
    source.push_str(&old.source[range.end..]);
    let edges=old.nodes.iter().enumerate().filter(|(_,n)|matches!(n.ty,3|4)).filter_map(|(id,n)|{
        let start=n.span.start;
        if start<range.start || keep==Some(id){Some(start)}
        else if start>=range.end{Some(start-range.len()+replacement.len())}
        else{None}
    }).collect();
    let next = old.reparse(source,edges)?;
    let by_position: BTreeMap<_, _> = next
        .nodes
        .iter()
        .enumerate()
        .map(|(i, n)| ((n.span.start, n.ty), i))
        .collect();
    let map: Vec<_> = old
        .nodes
        .iter()
        .enumerate()
        .map(|(id, n)| {
            let start = n.span.start;
            let at = if id == 0 || start < range.start || Some(id) == keep {
                start
            } else if start >= range.end {
                start - range.len() + replacement.len()
            } else {
                return None;
            };
            by_position.get(&(at, n.ty)).copied()
        })
        .collect();
    let state = &mut rt.host_mut().ole_dom;
    let next = state.retain(next)?;
    publish(state, old, &next, &map);
    Ok(())
}

pub(super) fn publish(
    state: &mut DomState,
    old: &Arc<Tree>,
    next: &Arc<Tree>,
    map: &[Option<usize>],
) {
    for doc in state.docs.values_mut() {
        if doc.tree.as_ref().is_some_and(|t| Arc::ptr_eq(t, old)) {
            doc.tree = Some(next.clone());
        }
    }
    structure::rebind(state, old, next, map);
}

pub(super) fn attribute(
    rt: &mut Rt,
    tree: &Arc<Tree>,
    id: usize,
    key: &str,
    value: Option<&str>,
) -> Result<()> {
    let node = &tree.nodes[id];
    if node.ty != 1
        || key.is_empty()
        || key.len() > MAX_SOURCE
        || key == "xmlns"
        || key.starts_with("xmlns:")
        || key
            .chars()
            .any(|c| c.is_whitespace() || "<>/&=\"'".contains(c))
    {
        return Err(error("invalid XML attribute"));
    }
    let found = node
        .attrs
        .iter()
        .copied()
        .find(|&i| tree.nodes[i].name == key);
    match (found, value) {
        (None, None) => Ok(()),
        (Some(i), None) => replace(rt, tree, tree.nodes[i].span.clone(), "", None),
        (i, Some(text)) => {
            let value = escaped(text, true)?;
            let attr = format!("{key}=\"{value}\"");
            if let Some(i) = i {
                replace(rt, tree, tree.nodes[i].span.clone(), &attr, Some(i))
            } else {
                let at = node.span.start + 1 + node.name.len();
                replace(rt, tree, at..at, &format!(" {attr}"), None)
            }
        }
    }
}

pub(super) fn value(rt: &mut Rt, h: H, prop: &str, text: &str) -> Result<()> {
    let (tree, id) = rt
        .host()
        .ole_dom
        .nodes
        .get(&h.0)
        .cloned()
        .ok_or_else(|| error("released XML node"))?;
    let n = &tree.nodes[id];
    if text.len() > MAX_SOURCE {
        return Err(error("XML value too large"));
    }
    match n.ty {
        1 if prop == "text" => {
            let content = escaped(text, false)?;
            let xml = &tree.source[n.span.clone()];
            if xml.ends_with("/>") {
                return replace(
                    rt,
                    &tree,
                    n.span.end - 2..n.span.end,
                    &format!(">{content}</{}>", n.name),
                    None,
                );
            }
            // A '>' inside a quoted attribute does not close the start tag.
            let mut quote = None;
            let mut start = None;
            for (offset, c) in xml.char_indices() {
                if Some(c) == quote {
                    quote = None;
                } else if quote.is_none() {
                    if c == '"' || c == '\'' {
                        quote = Some(c);
                    } else if c == '>' {
                        start = Some(offset + 1);
                        break;
                    }
                }
            }
            let left = start.ok_or_else(|| error("invalid XML start tag"))?;
            let right = xml
                .rfind("</")
                .ok_or_else(|| error("invalid XML end tag"))?;
            if left > right {
                return Err(error("invalid XML content range"));
            }
            replace(
                rt,
                &tree,
                n.span.start + left..n.span.start + right,
                &content,
                None,
            )
        }
        2 => attribute(
            rt,
            &tree,
            n.parent.ok_or_else(|| error("detached attribute"))?,
            &n.name,
            Some(text),
        ),
        3 => replace(rt, &tree, n.span.clone(), &escaped(text, false)?, Some(id)),
        4 if !text.contains("]]>") => replace(
            rt,
            &tree,
            n.span.clone(),
            &format!("<![CDATA[{text}]]>"),
            Some(id),
        ),
        8 if !text.contains("--") => replace(
            rt,
            &tree,
            n.span.clone(),
            &format!("<!--{text}-->"),
            Some(id),
        ),
        _ => Err(error("invalid XML node value assignment")),
    }
}
