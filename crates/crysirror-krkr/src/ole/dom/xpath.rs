// SPDX-License-Identifier: MPL-2.0
//! Build an XPath view from the already validated DOM. No external entity
//! loader or file resolver is involved. Results retain the caller's node IDs.
use super::*;
use sxd_document::{Package, QName};
use sxd_xpath::{Context, Factory, Value, nodeset::Node as X};

pub(super) fn declarations(attrs: &str) -> Result<BTreeMap<String, String>> {
    if attrs.len() > 16384 || attrs.contains(['<', '>']) {
        return Err(error("invalid SelectionNamespaces"));
    }
    let xml = format!("<n {attrs}/>");
    let d = roxmltree::Document::parse(&xml).map_err(|_| error("invalid SelectionNamespaces"))?;
    let n = d.root_element();
    if n.attributes().len() != 0 {
        return Err(error("expected xmlns declarations"));
    }
    Ok(n.namespaces()
        .filter_map(|ns| Some((ns.name()?.to_owned(), ns.uri().to_owned())))
        .collect())
}

pub(super) fn select(
    tree: &Tree,
    id: usize,
    query: &str,
    namespaces: Option<&BTreeMap<String, String>>,
) -> Result<Vec<usize>> {
    // Limit nested predicates and repeated global traversals before parsing.
    let traversals = query.matches("//").count() + query.matches("::").count();
    if query.matches(['(', '[']).count() > 48
        || query.matches('/').count() > 128
        || (traversals > 1
            && tree
                .nodes
                .len()
                .saturating_mul(tree.nodes.len())
                .saturating_mul(traversals)
                > 32 << 20)
    {
        return Err(error("XML query budget"));
    }
    let xpath = Factory::new()
        .build(query)
        .map_err(|e| error(&e.to_string()))?
        .ok_or_else(|| error("empty XPath"))?;
    let pkg = Package::new();
    let doc = pkg.as_document();
    let mut cx = Context::new();
    let mut view = Vec::with_capacity(tree.nodes.len());
    view.push(X::Root(doc.root()));
    for n in tree.nodes.iter().skip(1) {
        let parent = view[n.parent.unwrap_or(if tree.fragment { 1 } else { 0 })];
        let (prefix, name) = n
            .name
            .split_once(':')
            .map_or((None, n.name.as_str()), |(p, s)| (Some(p), s));
        let uri = n.namespace.as_deref();
        if let (Some(p), Some(u)) = (prefix, uri) {
            cx.set_namespace(p, u)
        }
        let qname = QName::with_namespace_uri(uri, name);
        let item = match n.ty {
            1 => {
                let e = doc.create_element(qname);
                e.set_preferred_prefix(prefix);
                if let (Some(p), Some(u)) = (prefix, uri) {
                    e.register_prefix(p, u)
                }
                match parent {
                    X::Root(r) => r.append_child(e),
                    X::Element(p) => p.append_child(e),
                    _ => return Err(error("invalid element parent")),
                }
                X::Element(e)
            }
            2 => {
                let X::Element(p) = parent else {
                    return Err(error("invalid attribute parent"));
                };
                let a = p.set_attribute_value(qname, &n.value);
                a.set_preferred_prefix(prefix);
                X::Attribute(a)
            }
            3 | 4 => {
                let X::Element(p) = parent else {
                    return Err(error("invalid text parent"));
                };
                let t = doc.create_text(&n.value);
                p.append_child(t);
                X::Text(t)
            }
            7 => {
                let pi = doc.create_processing_instruction(&n.name, Some(&n.value));
                match parent {
                    X::Root(r) => r.append_child(pi),
                    X::Element(p) => p.append_child(pi),
                    _ => return Err(error("invalid PI parent")),
                }
                X::ProcessingInstruction(pi)
            }
            8 => {
                let comment = doc.create_comment(&n.value);
                match parent {
                    X::Root(r) => r.append_child(comment),
                    X::Element(p) => p.append_child(comment),
                    _ => return Err(error("invalid comment parent")),
                }
                X::Comment(comment)
            }
            _ => return Err(error("invalid XPath node")),
        };
        view.push(item);
    }
    if let Some(overrides) = namespaces {
        for (prefix, uri) in overrides {
            cx.set_namespace(prefix, uri);
        }
    }
    let Value::Nodeset(found) = xpath
        .evaluate(&cx, view[id])
        .map_err(|e| error(&e.to_string()))?
    else {
        return Err(error("selector must yield nodes"));
    };
    let found: std::collections::HashSet<_> = found.iter().collect();
    Ok(view
        .iter()
        .enumerate()
        .filter_map(|(i, x)| found.contains(x).then_some(i))
        .collect())
}
