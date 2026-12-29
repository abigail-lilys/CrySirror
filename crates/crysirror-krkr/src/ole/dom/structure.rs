// SPDX-License-Identifier: MPL-2.0
//! Build a replacement XML generation and both alias maps before changing
//! the document. A detached branch keeps its own tree, even after reloading.
use super::*;

impl Tree {
    pub(super) fn empty(preserve: bool) -> Self {
        Self {
            preserve,
            source: String::new(),
            fragment: false,
            nodes: vec![Node {
                namespace: None,
                name: "#document".into(),
                ty: 9,
                value: String::new(),
                span: 0..0,
                parent: None,
                children: vec![],
                attrs: vec![],
                end: 1,
            }],
        }
    }
    // Carry inherited XML namespace declarations on the invisible parent.
    // Keeping the original subtree bytes preserves offsets for alias remaps.
    fn branch(&self,id:usize,xml:&str)->Result<Self>{
        let n=&self.nodes[id];
        if n.ty!=1 {return Self::detached(xml)}
        let doc=roxmltree::Document::parse(&self.source).map_err(|e|error(&e.to_string()))?;
        let elt=doc.descendants().find(|v|v.is_element()&&v.range().start==n.span.start).ok_or_else(||error("missing element"))?;
        let mut wrapper=String::from("<f");
        for ns in elt.namespaces(){
            wrapper.push_str(" xmlns");
            if let Some(prefix)=ns.name(){wrapper.push(':');wrapper.push_str(prefix);}
            wrapper.push_str("=\"");
            wrapper.push_str(&edit::escaped(ns.uri(),true)?);
            wrapper.push('"');
        }
        wrapper.push('>');
        let start=wrapper.len();
        let edges=self.nodes[id+1..n.end].iter().filter(|v|matches!(v.ty,3|4)&&v.span.end-n.span.start<=xml.len()).map(|v|start+(v.span.start-n.span.start)).collect();
        wrapper.push_str(xml);
        wrapper.push_str("</f>");
        let mut result=Self::empty(true);
        result.fragment=true;
        result.reparse(wrapper,edges)
    }
    fn detached(xml: &str) -> Result<Self> {
        if xml.len() > MAX_SOURCE - 7 {
            return Err(error("XML fragment too large"));
        }
        let mut tree = Tree::parse(format!("<f>{xml}</f>"), true).map_err(|e| error(&e.reason))?;
        if tree.nodes[1].children.len() != 1 {
            return Err(error("expected a single XML node"));
        }
        tree.fragment = true;
        tree.nodes[2].parent = None;
        Ok(tree)
    }
    // XML readers coalesce neighboring character data. Separate the live
    // DOM nodes while parsing, then map their spans back to the original
    // source. Markers are identified by offset, never by user-visible text.
    pub(super) fn reparse(&self, source:String, mut edges:Vec<usize>)->Result<Self>{
        if source.len()>MAX_SOURCE{return Err(error("XML input too large"))}
        if source.trim().is_empty(){return Ok(Self::empty(self.preserve))}
        edges.sort_unstable();
        edges.dedup();
        let mut input=String::with_capacity(source.len());
        let mut markers=Vec::new();
        let mut last=0;
        for pos in edges{
            if !source.is_char_boundary(pos){return Err(error("invalid XML text position"))}
            input.push_str(&source[last..pos]);
            markers.push(input.len());
            input.push_str("<!---->");
            last=pos;
        }
        input.push_str(&source[last..]);
        let mut tree=Self::parse_parts(input,self.preserve,&markers).map_err(|e|error(&e.reason))?;
        let offset=|p:usize|p-markers.partition_point(|&m|m<p)*7;
        for n in &mut tree.nodes{
            n.span=offset(n.span.start)..offset(n.span.end);
        }
        tree.source=source;
        if self.fragment{
            if tree.nodes.get(1).is_none_or(|n|n.name!="f"||n.children.len()!=1){return Err(error("invalid XML fragment"))}
            tree.fragment=true;
            tree.nodes[2].parent=None;
        }
        Ok(tree)
    }
    fn positions(&self) -> BTreeMap<(usize, i64), usize> {
        self.nodes
            .iter()
            .enumerate()
            .map(|(i, n)| ((n.span.start, n.ty), i))
            .collect()
    }
}

fn allocate(rt: &mut Rt, xml: &str) -> Result<V> {
    let t = rt.host_mut().ole_dom.retain(Tree::detached(xml)?)?;
    node(rt, t, Some(2))
}

pub(super) fn create(rt: &mut Rt, op: &str, text: &str) -> Result<V> {
    if text.len() > MAX_SOURCE {
        return Err(error("XML value too large"));
    }
    let xml = match op {
        "createelement"
            if !text.is_empty()
                && !text
                    .chars()
                    .any(|c| c.is_whitespace() || "<>/=\"'".contains(c)) =>
        {
            format!("<{text}/>")
        }
        "createtextnode" => edit::escaped(text, false)?,
        "createcdatasection" if !text.contains("]]>") => format!("<![CDATA[{text}]]>"),
        "createcomment" if !text.contains("--") => format!("<!--{text}-->"),
        _ => return Err(error("invalid XML node")),
    };
    allocate(rt, &xml)
}

pub(super) fn copy(rt: &mut Rt, t: &Tree, id: usize, deep: bool) -> Result<V> {
    let n = &t.nodes[id];
    let xml = &t.source[n.span.clone()];
    let clone=|rt:&mut Rt,xml:&str| {
        let branch=rt.host_mut().ole_dom.retain(t.branch(id,xml)?)?;
        node(rt,branch,Some(2))
    };
    if deep || n.ty != 1 || xml.ends_with("/>") {
        return clone(rt, xml);
    }
    let mut quote = None;
    for (i, ch) in xml.char_indices() {
        if quote == Some(ch) {
            quote = None
        } else if quote.is_none() {
            match ch {
                '"' | '\'' => quote = Some(ch),
                '>' => return clone(rt, &format!("{}/>", &xml[..i])),
                _ => (),
            }
        }
    }
    Err(error("invalid start tag"))
}
fn lookup(rt: &Rt, v: &V) -> Result<(Arc<Tree>, usize)> {
    let h = v
        .object_handle()
        .ok_or_else(|| error("expected XML node"))?;
    rt.host()
        .ole_dom
        .nodes
        .get(&h.0)
        .cloned()
        .ok_or_else(|| error("released XML node"))
}
fn subtree_map(from: &Tree, id: usize, to: &Tree, start: usize) -> Result<Vec<Option<usize>>> {
    let index = to.positions();
    let mut map = vec![None; from.nodes.len()];
    let root = &from.nodes[id];
    for i in id..root.end {
        let n = &from.nodes[i];
        let at = start + (n.span.start - root.span.start);
        let Some(&j) = index.get(&(at, n.ty)) else {
            return Err(error("XML edit would merge or discard a node"));
        };
        map[i] = Some(j);
    }
    Ok(map)
}
pub(super) fn modify(rt: &mut Rt, old: &Arc<Tree>, parent: usize, op: &str, a: &[V]) -> Result<V> {
    let dest = &old.nodes[parent];
    if !matches!(dest.ty, 1 | 9) {
        return Err(error("XML parent must be a document or element"));
    }
    let first = arg(a, 0)?;
    let moving = if op == "removechild" {
        None
    } else {
        Some(lookup(rt, first)?)
    };
    let reference = match op {
        "removechild" => Some(first),
        "replacechild" => Some(arg(a, 1)?),
        "insertbefore" => a.get(1).filter(|v| !matches!(v, V::Void | V::Null)),
        _ => None,
    };
    let target = if let Some(v) = reference {
        let (tree, id) = lookup(rt, v)?;
        if !Arc::ptr_eq(&tree, old) || !dest.children.contains(&id) {
            return Err(error("reference is not a child"));
        }
        Some(id)
    } else {
        None
    };
    let removed = target.filter(|_| op != "insertbefore");
    let mut placed = String::new();
    let mut cut = None;
    if let Some((tree, id)) = &moving {
        let n = &tree.nodes[*id];
        if !matches!(n.ty, 1 | 3 | 4 | 7 | 8) {
            return Err(error("node cannot be inserted"));
        }
        if Arc::ptr_eq(tree, old) {
            if Some(*id) == target {
                return Ok(first.clone());
            }
            if (*id..n.end).contains(&parent) {
                return Err(error("cyclic XML edit"));
            }
            if removed.is_some_and(|i| (i..old.nodes[i].end).contains(id)) {
                return Err(error("overlapping XML replacement"));
            }
            cut = Some(n.span.clone());
        } else if !tree.fragment || n.parent.is_some() {
            return Err(error(
                "detach or clone the source node before moving it between documents",
            ));
        }
        placed.push_str(&tree.source[n.span.clone()]);
    }
    let mut prefix = 0;
    let range = if let Some(i) = target {
        let span = old.nodes[i].span.clone();
        if removed.is_some() {
            span
        } else {
            span.start..span.start
        }
    } else if dest.ty == 9 {
        dest.span.end..dest.span.end
    } else if old.source[dest.span.clone()].ends_with("/>") {
        placed = format!(">{placed}</{}>", dest.name);
        prefix = 1;
        dest.span.end - 2..dest.span.end
    } else {
        let i = old.source[dest.span.clone()]
            .rfind("</")
            .ok_or_else(|| error("invalid XML parent"))?
            + dest.span.start;
        i..i
    };
    let shift = |at: usize| at - cut.as_ref().filter(|r| r.end <= at).map_or(0, |r| r.len());
    let start = shift(range.start);
    let mut xml = old.source.clone();
    if let Some(r) = &cut {
        xml.replace_range(r.clone(), "")
    }
    xml.replace_range(start..shift(range.end), &placed);
    let mut edges=Vec::new();
    for n in old.nodes.iter().filter(|n|matches!(n.ty,3|4)){
        if range.contains(&n.span.start)||cut.as_ref().is_some_and(|r|r.contains(&n.span.start)){continue}
        let at=shift(n.span.start);
        edges.push(if at>=shift(range.end){at-range.len()+placed.len()}else{at});
    }
    if let Some((tree,id))=&moving{
        let base=tree.nodes[*id].span.start;
        for n in &tree.nodes[*id..tree.nodes[*id].end]{
            if matches!(n.ty,3|4){edges.push(start+prefix+n.span.start-base);}
        }
    }
    let next = old.reparse(xml,edges)?;
    let by_position = next.positions();
    let mut map = vec![None; old.nodes.len()];
    map[0] = Some(0);
    for (i, n) in old.nodes.iter().enumerate().skip(1) {
        let mut at = n.span.start;
        if range.contains(&at) || cut.as_ref().is_some_and(|r| r.contains(&at)) {
            continue;
        }
        at = shift(at);
        if at >= shift(range.end) {
            at = at - range.len() + placed.len();
        }
        map[i] = by_position.get(&(at, n.ty)).copied();
    }
    let moved = if let Some((tree, id)) = &moving {
        let aliases = subtree_map(tree, *id, &next, start + prefix)?;
        if Arc::ptr_eq(tree, old) {
            for (entry, to) in map.iter_mut().zip(aliases) {
                if to.is_some() {
                    *entry = to
                }
            }
            None
        } else {
            Some((tree, aliases))
        }
    } else {
        None
    };
    let state = &mut rt.host_mut().ole_dom;
    let detached = if let Some(i) = removed {
        let branch = state.retain(old.branch(i,&old.source[old.nodes[i].span.clone()])?)?;
        let aliases = subtree_map(old, i, &branch, branch.nodes[2].span.start)?;
        Some((branch, aliases))
    } else {
        None
    };
    let next = state.retain(next)?;
    if let Some((branch, aliases)) = detached {
        // Only handles under the removed branch move to its detached tree.
        // The document itself must keep following the edited generation.
        rebind(state, old, &branch, &aliases);
    }
    if let Some((tree, aliases)) = moved {
        rebind(state, tree, &next, &aliases)
    }
    edit::publish(state, old, &next, &map);
    Ok(if op == "replacechild" {
        arg(a, 1)?.clone()
    } else {
        first.clone()
    })
}
pub(super) fn rebind(
    state: &mut DomState,
    old: &Arc<Tree>,
    next: &Arc<Tree>,
    map: &[Option<usize>],
) {
    for (tree, id) in state.nodes.values_mut() {
        if Arc::ptr_eq(tree, old)
            && let Some(mapped) = map[*id]
        {
            *tree = next.clone();
            *id = mapped;
        }
    }
    for list in state.lists.values_mut() {
        if Arc::ptr_eq(&list.tree, old) && list.ids.iter().all(|&i| map[i].is_some()) {
            for i in &mut list.ids {
                *i = map[*i].unwrap()
            }
            list.tree = next.clone();
        }
    }
}
