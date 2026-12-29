// SPDX-License-Identifier: MPL-2.0
//! Local MSXML DOM dispatch. Native WIN32OLE hands member names to
//! IDispatch. This subset keeps each parse immutable so old node and list
//! handles survive document reload without borrowing the parser or TJS heap.
mod edit;
mod structure;
mod xpath;
use super::*;
use std::{collections::BTreeMap, ops::Range, sync::Arc};
const MAX_SOURCE: usize = 4 << 20;
const MAX_NODES: usize = 32768;
pub(super) const METHODS: &[&str] = &[
    "createElement", "createTextNode", "createCDATASection", "createComment",
    "appendChild", "insertBefore", "replaceChild", "removeChild",
    "getProperty", "setProperty",
    "loadXML",
    "load",
    "selectSingleNode",
    "selectNodes",
    "getElementsByTagName",
    "hasChildNodes",
];
pub(super) const PROPS: &[&str] = &[
    "async",
    "validateOnParse",
    "resolveExternals",
    "preserveWhiteSpace",
    "parseError",
    "readyState",
    "documentElement",
    "childNodes",
    "firstChild",
    "lastChild",
    "xml",
    "text",
    "nodeName",
    "nodeType",
];
#[derive(Default)]
pub(crate) struct DomState {
    docs: BTreeMap<usize, Doc>,
    retained: Vec<(std::sync::Weak<Tree>, usize)>,
    nodes: BTreeMap<usize, (Arc<Tree>, usize)>,
    lists: BTreeMap<usize, List>,
}
impl DomState {
    pub(super) fn attach(&mut self, h: H) -> Result<()> {
        if self.docs.len() >= 64 {
            return Err(error("XML document limit"));
        }
        self.docs.insert(h.0, Doc::default());
        Ok(())
    }
    fn retain(&mut self, tree: Tree) -> Result<Arc<Tree>> {
        // Lists and individual nodes can outlive their document.
        self.retained.retain(|(t, _)| t.strong_count() != 0);
        let cost = tree.source.capacity()
            + tree.nodes.capacity() * std::mem::size_of::<Node>()
            + tree
                .nodes
                .iter()
                .map(|n| {
                    n.name.capacity()
                        + n.value.capacity()
                        + (n.children.capacity() + n.attrs.capacity())
                            * std::mem::size_of::<usize>()
                })
                .sum::<usize>();
        if self.retained.iter().map(|(_, c)| *c).sum::<usize>() + cost > 64 << 20 {
            return Err(error("XML retained data budget"));
        }
        let tree = Arc::new(tree);
        self.retained.push((Arc::downgrade(&tree), cost));
        Ok(tree)
    }
    pub(crate) fn remove(&mut self, id: usize) {
        self.docs.remove(&id);
        self.nodes.remove(&id);
        self.lists.remove(&id);
    }
}
#[derive(Default)]
struct Doc {
    declarations: String,
    namespaces: BTreeMap<String,String>,
    tree: Option<Arc<Tree>>,
    failure: Option<Failure>,
    preserve: bool,
}
struct List {
    tree: Arc<Tree>,
    ids: Vec<usize>,
    pos: usize,
}
struct Failure {
    reason: String,
    line: i64,
    column: i64,
}
impl Failure {
    fn message(reason: impl Into<String>) -> Self {
        Self {
            reason: reason.into(),
            line: 0,
            column: 0,
        }
    }
}
struct Tree {
    fragment: bool,
    preserve: bool,
    source: String,
    nodes: Vec<Node>,
}
struct Node {
    namespace: Option<Arc<str>>,
    name: String,
    ty: i64,
    value: String,
    span: Range<usize>,
    parent: Option<usize>,
    children: Vec<usize>,
    attrs: Vec<usize>,
    end: usize,
}
impl Tree {
    fn parse(source: String, preserve: bool) -> std::result::Result<Self, Failure> {
        Self::parse_parts(source,preserve,&[])
    }
    fn parse_parts(source:String,preserve:bool,markers:&[usize])->std::result::Result<Self,Failure>{
        if source.len() > MAX_SOURCE + markers.len()*7 {
            return Err(Failure::message("XML input too large"));
        }
        let doc = roxmltree::Document::parse_with_options(
            &source,
            roxmltree::ParsingOptions {
                nodes_limit: (MAX_NODES+markers.len()) as u32,
                allow_dtd: false,
                entity_resolver: None,
            },
        )
        .map_err(|e| Failure {
            reason: e.to_string(),
            line: e.pos().row.into(),
            column: e.pos().col.into(),
        })?;
        let mut nodes = Vec::new();
        Self::visit(&source, &mut nodes, doc.root(), None, 0, preserve, preserve,markers)?;
        drop(doc);
        Ok(Self { source, nodes, preserve, fragment:false })
    }
    fn visit(
        source: &str,
        nodes: &mut Vec<Node>,
        n: roxmltree::Node<'_, '_>,
        parent: Option<usize>,
        depth: usize,
        preserve: bool,
        default_space: bool,
        markers: &[usize],
    ) -> std::result::Result<usize, Failure> {
        if depth > 128 || nodes.len() >= MAX_NODES {
            return Err(Failure::message("XML tree limit"));
        }
        let span = if n.is_root() {
            0..source.len()
        } else {
            n.range()
        };
        let (ty, name, value) = if n.is_root() {
            (9, "#document", "")
        } else if n.is_element() {
            let tag = source[span.start + 1..span.end]
                .split([' ', '\t', '\n', '\r', '/', '>'])
                .next()
                .unwrap_or_default();
            (1, tag, "")
        } else if n.is_comment() {
            (8, "#comment", n.text().unwrap_or_default())
        } else if let Some(pi) = n.pi() {
            (7, pi.target, pi.value.unwrap_or_default())
        } else if source[span.clone()].starts_with("<![CDATA[") {
            (4, "#cdata-section", n.text().unwrap_or_default())
        } else {
            (3, "#text", n.text().unwrap_or_default())
        };
        if n.tag_name().namespace().is_some_and(|uri|uri.len()>1024) {
            return Err(Failure::message("XML namespace limit"));
        }
        let id = nodes.len();
        nodes.push(Node {
            namespace: n.tag_name().namespace().map(Arc::from),
            name: name.into(),
            ty,
            value: value.into(),
            span,
            parent,
            children: vec![],
            attrs: vec![],
            end: id + 1,
        });
        for a in n.attributes() {
            let i = nodes.len();
            if i >= MAX_NODES || a.namespace().is_some_and(|uri|uri.len()>1024) {
                return Err(Failure::message("XML attribute limit"));
            }
            nodes.push(Node {
                namespace: a.namespace().map(Arc::from),
                name: source[a.range_qname()].into(),
                ty: 2,
                value: a.value().into(),
                span: a.range(),
                parent: Some(id),
                children: vec![],
                attrs: vec![],
                end: i + 1,
            });
            nodes[id].attrs.push(i);
        }
        let preserve = match n.attribute(("http://www.w3.org/XML/1998/namespace", "space")) {
            Some("preserve") => true,
            Some("default") => default_space,
            _ => preserve,
        };
        for child in n.children() {
            if child.is_comment() && markers.binary_search(&child.range().start).is_ok(){continue}
            if !preserve
                && child.is_text()
                && child
                    .text()
                    .is_some_and(|s| s.trim_matches([' ', '\t', '\r', '\n']).is_empty())
                && !source[child.range()].starts_with("<![CDATA[")
            {
                continue;
            }
            let next = Self::visit(
                source,
                nodes,
                child,
                Some(id),
                depth + 1,
                preserve,
                default_space,
                markers,
            )?;
            nodes[id].children.push(next);
        }
        nodes[id].end = nodes.len();
        Ok(id)
    }
    fn text(&self, id: usize) -> String {
        let node = &self.nodes[id];
        if !matches!(node.ty, 1 | 9) {
            return node.value.clone();
        }
        self.nodes[id + 1..node.end]
            .iter()
            .filter(|n| matches!(n.ty, 3 | 4))
            .map(|n| n.value.as_str())
            .collect()
    }
    fn attribute(&self, id: usize, key: &str) -> Option<&str> {
        self.nodes[id]
            .attrs
            .iter()
            .map(|&i| &self.nodes[i])
            .find(|n| n.name == key)
            .map(|n| n.value.as_str())
    }
    fn query(&self, id: usize, op: &str, query: &str, namespaces: Option<&BTreeMap<String,String>>) -> Result<Vec<usize>> {
        if query.is_empty() || query.len() > 2048 {
            return Err(error("invalid XML selector"));
        }
        if op == "getelementsbytagname" {
            return Ok((id + 1..self.nodes[id].end)
                .filter(|&i| {
                    let n = &self.nodes[i];
                    n.ty == 1 && (query == "*" || n.name == query)
                })
                .collect());
        }
        xpath::select(self,id,query,namespaces)
    }
}

fn node(rt: &mut Rt, tree: Arc<Tree>, id: Option<usize>) -> Result<V> {
    let Some(id) = id else { return Ok(V::Null) };
    if rt.host().ole_dom.nodes.len() >= 8192 {
        return Err(error("XML node handle limit"));
    }
    let h = rt.alloc_ordinary_object();
    rt.add_object_class_info(h, "IXMLDOMNode");
    rt.host_mut().ole_dom.nodes.insert(h.0, (tree, id));
    for op in [
        "selectSingleNode",
        "selectNodes",
        "getElementsByTagName",
        "cloneNode", "appendChild", "insertBefore", "replaceChild", "removeChild",
        "getAttribute",
        "setAttribute",
        "removeAttribute",
        "hasChildNodes",
    ] {
        rt.register_object_native(h, op, move |rt: &mut Rt, t, a: Vec<V>| {
            let h = this_of(rt, t, op)?;
            let (tree, id) = rt
                .host()
                .ole_dom
                .nodes
                .get(&h.0)
                .cloned()
                .ok_or_else(|| error("released XML node"))?;
            member(rt, tree, id, &op.to_ascii_lowercase(), &a)
        });
    }
    for prop in [
        "nodeName",
        "tagName",
        "nodeType",
        "nodeValue",
        "text",
        "xml",
        "childNodes",
        "firstChild",
        "lastChild",
        "parentNode",
        "attributes",
        "nextSibling",
        "previousSibling",
    ] {
        instance_property(
            rt,
            h,
            prop,
            move |rt, t| {
                let h = this_of(rt, t, prop)?;
                let (tree, id) = rt
                    .host()
                    .ole_dom
                    .nodes
                    .get(&h.0)
                    .cloned()
                    .ok_or_else(|| error("released XML node"))?;
                member(rt, tree, id, &prop.to_ascii_lowercase(), &[])
            },
            move |rt, t, value| {
                if !matches!(prop, "nodeValue" | "text") {
                    return crate::natives::read_only(rt, t, value);
                }
                let h = this_of(rt, t, prop)?;
                edit::value(rt, h, prop, &value.to_tjs_string()?)
            },
        );
    }
    Ok(V::Object(h))
}
fn list(rt: &mut Rt, tree: Arc<Tree>, ids: Vec<usize>) -> Result<V> {
    let lists = &rt.host().ole_dom.lists;
    if lists.len() >= 1024
        || lists.values().map(|l| l.ids.len()).sum::<usize>() + ids.len() > 262144
    {
        return Err(error("XML list limit"));
    }
    let h = rt.alloc_ordinary_object();
    rt.set_object_member(h, "length", V::Integer(ids.len() as i64));
    rt.host_mut()
        .ole_dom
        .lists
        .insert(h.0, List { tree, ids, pos: 0 });
    for op in ["item", "nextNode", "reset", "getNamedItem"] {
        rt.register_object_native(h, op, move |rt: &mut Rt, t, a: Vec<V>| {
            let h = this_of(rt, t, op)?;
            let l = rt
                .host_mut()
                .ole_dom
                .lists
                .get_mut(&h.0)
                .ok_or_else(|| error("released XML list"))?;
            let id = match op {
                "reset" => {
                    l.pos = 0;
                    return Ok(V::Void);
                }
                "nextNode" => {
                    let id = l.ids.get(l.pos).copied();
                    l.pos += usize::from(id.is_some());
                    id
                }
                "getNamedItem" => {
                    let key = arg(&a, 0)?.to_tjs_string()?;
                    l.ids.iter().copied().find(|&i| l.tree.nodes[i].name == key)
                }
                _ => usize::try_from(arg(&a, 0)?.to_integer()?)
                    .ok()
                    .and_then(|j| l.ids.get(j).copied()),
            };
            let tree = l.tree.clone();
            node(rt, tree, id)
        });
    }
    Ok(V::Object(h))
}
fn member(rt: &mut Rt, tree: Arc<Tree>, id: usize, op: &str, a: &[V]) -> Result<V> {
    let n = &tree.nodes[id];
    Ok(match op {
        "clonenode" => structure::copy(rt, &tree, id, a.first().is_some_and(V::is_truthy))?,
        "appendchild" | "insertbefore" | "replacechild" | "removechild" => structure::modify(rt, &tree, id, op, a)?,
        "nodename" | "tagname" => V::String(n.name.clone()),
        "nodetype" => V::Integer(n.ty),
        "nodevalue" if matches!(n.ty, 1 | 9) => V::Null,
        "nodevalue" => V::String(n.value.clone()),
        "text" => V::String(tree.text(id)),
        "xml" => V::String(tree.source[n.span.clone()].into()),
        "haschildnodes" => V::Integer((!n.children.is_empty()).into()),
        "setattribute" | "removeattribute" => {
            let key = arg(a, 0)?.to_tjs_string()?;
            let value = if op == "setattribute" { Some(arg(a, 1)?.to_tjs_string()?) } else { None };
            edit::attribute(rt, &tree, id, &key, value.as_deref())?;
            V::Void
        }
        "getattribute" => tree
            .attribute(id, &arg(a, 0)?.to_tjs_string()?)
            .map_or(V::Null, |s| V::String(s.into())),
        "attributes" => list(rt, tree.clone(), n.attrs.clone())?,
        "childnodes" => list(rt, tree.clone(), n.children.clone())?,
        "firstchild" => node(rt, tree.clone(), n.children.first().copied())?,
        "lastchild" => node(rt, tree.clone(), n.children.last().copied())?,
        "parentnode" => node(rt, tree.clone(), n.parent)?,
        "nextsibling" | "previoussibling" => {
            let sibling = n.parent.and_then(|p| {
                let siblings = &tree.nodes[p].children;
                let pos = siblings.binary_search(&id).ok()?;
                let pos = if op == "nextsibling" {
                    pos + 1
                } else {
                    pos.checked_sub(1)?
                };
                siblings.get(pos).copied()
            });
            node(rt, tree, sibling)?
        }
        "documentelement" => node(
            rt,
            tree.clone(),
            n.children.iter().copied().find(|&i| tree.nodes[i].ty == 1),
        )?,
        "selectsinglenode" | "selectnodes" | "getelementsbytagname" => {
            let namespaces=rt.host().ole_dom.docs.values().find(|d|d.tree.as_ref().is_some_and(|t|Arc::ptr_eq(t,&tree))).map(|d|&d.namespaces);
            let ids = tree.query(id, op, &arg(a, 0)?.to_tjs_string()?,namespaces)?;
            if op == "selectsinglenode" {
                node(rt, tree, ids.first().copied())?
            } else {
                list(rt, tree, ids)?
            }
        }
        _ => return Err(error("unknown DOM member")),
    })
}
pub(super) fn dispatch(rt: &mut Rt, h: H, op: &str, set: bool, a: &[V]) -> Result<V> {
    let doc = rt
        .host_mut()
        .ole_dom
        .docs
        .get_mut(&h.0)
        .ok_or_else(|| error("released XML document"))?;
    if set {
        let flag = arg(a, 0)?.is_truthy();
        match op {
            "preservewhitespace" => doc.preserve = flag,
            "async" | "validateonparse" | "resolveexternals" if !flag => (),
            _ => return Err(error("unsupported DOM setting")),
        }
        return Ok(V::Void);
    }
    match op {
        "getproperty" | "setproperty" => {
            let key=arg(a,0)?.to_tjs_string()?.to_ascii_lowercase();
            match (op,key.as_str()) {
                ("getproperty","selectionlanguage")=>Ok(V::String("XPath".into())),
                ("getproperty","selectionnamespaces")=>Ok(V::String(doc.declarations.clone())),
                ("setproperty","selectionlanguage") if arg(a,1)?.to_tjs_string()?.eq_ignore_ascii_case("xpath")=>Ok(V::Void),
                ("setproperty","selectionnamespaces")=>{
                    let declarations=arg(a,1)?.to_tjs_string()?;
                    doc.namespaces=xpath::declarations(&declarations)?;
                    doc.declarations=declarations;
                    Ok(V::Void)
                }
                _=>Err(error("unsupported MSXML property")),
            }
        }
        "createelement" | "createtextnode" | "createcdatasection" | "createcomment" => {
            structure::create(rt, op, &arg(a,0)?.to_tjs_string()?)
        }
        "load" | "loadxml" => {
            let preserve = doc.preserve;
            let input = arg(a, 0)?.to_tjs_string()?;
            let source = if op == "load" {
                if input.contains(':') || input.starts_with(['/', '\\']) {
                    return Err(error("expected local XML path"));
                }
                match rt.read_storage_text(&input, "") {
                    Err(e) if e.kind == crysirror_tjs2::TjsErrorKind::ResourcePending => {
                        return Err(e);
                    }
                    result => result.map_err(|e| Failure::message(e.to_string())),
                }
            } else {
                Ok(input)
            };
            let parsed = match source.and_then(|s| Tree::parse(s, preserve)) {
                Ok(tree) => Ok(rt.host_mut().ole_dom.retain(tree)?),
                Err(e) => Err(e),
            };
            let doc = rt
                .host_mut()
                .ole_dom
                .docs
                .get_mut(&h.0)
                .ok_or_else(|| error("released XML document"))?;
            match parsed {
                Ok(tree) => {
                    doc.tree = Some(tree);
                    doc.failure = None;
                    Ok(V::Integer(1))
                }
                Err(e) => {
                    doc.tree = None;
                    doc.failure = Some(e);
                    Ok(V::Integer(0))
                }
            }
        }
        "async" | "validateonparse" | "resolveexternals" => Ok(V::Integer(0)),
        "preservewhitespace" => Ok(V::Integer(doc.preserve.into())),
        "readystate" => Ok(V::Integer(if doc.tree.is_some() || doc.failure.is_some() {
            4
        } else {
            0
        })),
        "parseerror" => {
            let (reason, line, col) = doc
                .failure
                .as_ref()
                .map(|e| (e.reason.clone(), e.line, e.column))
                .unwrap_or_default();
            let code = if doc.failure.is_some() { -1 } else { 0 };
            let h = rt.alloc_ordinary_object();
            rt.set_object_member(h, "errorCode", V::Integer(code));
            rt.set_object_member(h, "reason", V::String(reason));
            rt.set_object_member(h, "line", V::Integer(line));
            rt.set_object_member(h, "linepos", V::Integer(col));
            Ok(V::Object(h))
        }
        _ => {
            let tree = doc.tree.clone().unwrap_or_else(|| {
                Arc::new(Tree::empty(doc.preserve))
            });
            if matches!(op,"appendchild"|"insertbefore") && doc.tree.is_none() {
                doc.tree=Some(tree.clone());
            }
            member(rt, tree, 0, op, a)
        }
    }
}
