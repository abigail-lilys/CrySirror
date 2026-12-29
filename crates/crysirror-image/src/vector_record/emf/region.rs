// SPDX-License-Identifier: MPL-2.0
//! Keep the EMF+ region tree immutable across graphics saves. Its geometry
//! is frozen in device space when selected, before later world transforms.
use super::*;
use crysirror_core::vector_scene::{VectorBlend, VectorMask, VectorMaskKind};

#[derive(Clone)]
pub(crate) struct Region {
    pub(super) node: Arc<Node>,
    pub(super) transform: Affine2,
    depth: usize,
    count: usize,
    commands: usize,
}

pub(super) enum Node {
    Path(Vec<Cmd>, bool),
    Empty,
    Infinite,
    Binary(u32, Region, Region),
}

impl Region {
    pub(super) fn read(input: &mut Input) -> Result<Self> {
        input.version()?;
        let mut left = input.count(1022)? + 1;
        fn node(r: &mut Input, left: &mut usize, depth: usize) -> Result<Region> {
            ensure!(depth <= 14 && *left > 0, "invalid region tree");
            *left -= 1;
            match r.dword()? {
                op @ 1..=5 => {
                    let a = node(r, left, depth + 1)?;
                    let b = node(r, left, depth + 1)?;
                    a.combine(op, b)
                }
                0x10000000 => Region::path(geo::gdi_rectangle(r.floats()?), false),
                0x10000001 => {
                    let n = r.count(MAX_BYTES)?;
                    let (commands, odd) = objects::path(&mut Input(r.take(n)?))?;
                    Region::path(commands, odd)
                }
                0x10000002 => Ok(Region::leaf(Node::Empty, 0)),
                0x10000003 => Ok(Region::infinite()),
                other => bail!("unsupported region node {other:#x}"),
            }
        }
        let region = node(input, &mut left, 0)?;
        ensure!(left == 0, "incorrect region node count");
        Ok(region)
    }
    fn leaf(node: Node, commands: usize) -> Self {
        Self {
            node: Arc::new(node),
            transform: IDENTITY,
            depth: 0,
            count: 1,
            commands,
        }
    }
    pub(super) fn infinite() -> Self {
        Self::leaf(Node::Infinite, 5)
    }
    pub(super) fn path(commands: Vec<Cmd>, odd: bool) -> Result<Self> {
        let n = commands.len();
        ensure!(n <= 8192, "region path limit");
        Ok(if n == 0 {
            Self::leaf(Node::Empty, 0)
        } else {
            Self::leaf(Node::Path(commands, odd), n)
        })
    }
    pub(super) fn mapped(mut self, m: Affine2) -> Result<Self> {
        self.transform = geo::append_affine(self.transform, m)?;
        Ok(self)
    }
    pub(super) fn combine(self, op: u32, other: Self) -> Result<Self> {
        if op == 0 {
            return Ok(other);
        }
        ensure!(op <= 5, "unknown clip operation");
        let depth = 1 + self.depth.max(other.depth);
        let count = 1 + self.count + other.count;
        let commands = self.commands + other.commands;
        ensure!(
            depth <= 14 && count <= 1023 && commands <= MAX_COMMANDS,
            "region complexity limit"
        );
        Ok(Self {
            node: Arc::new(Node::Binary(op, self, other)),
            transform: IDENTITY,
            depth,
            count,
            commands,
        })
    }
    pub(super) fn children(&self) -> u32 {
        (self.count - 1) as u32
    }
    fn coverage(&self, parent: Affine2) -> Result<VectorNode> {
        let m = geo::append_affine(self.transform, parent)?;
        let (commands, even_odd, transform) = match self.node.as_ref() {
            Node::Path(path, odd) => (path.clone(), *odd, m),
            Node::Empty => return Ok(group(vec![], VectorBlend::SourceOver, None)),
            Node::Infinite => (plane(), false, IDENTITY),
            Node::Binary(op, left, right) => {
                let (a, b, mode) = match *op {
                    1 => (left, right, VectorBlend::Alpha),
                    2 => (left, right, VectorBlend::SourceOver),
                    3 => (left, right, VectorBlend::Xor),
                    4 => (left, right, VectorBlend::Erase),
                    5 => (right, left, VectorBlend::Erase),
                    _ => unreachable!(),
                };
                let b = group(vec![b.coverage(m)?], mode, None);
                return Ok(group(
                    vec![a.coverage(m)?, b],
                    VectorBlend::SourceOver,
                    None,
                ));
            }
        };
        Ok(VectorNode::Path {
            commands,
            transform,
            fill: Some(Brush::Solid { color: [255; 4] }),
            stroke: None,
            even_odd,
            anti_alias: true,
        })
    }
    pub(crate) fn apply(&self, node: VectorNode) -> Result<VectorNode> {
        // Axis-aligned rectangles only need the renderer's coverage plane.
        // Avoid allocating an extra full-size colour surface for text boxes.
        if self.transform[1] == 0.
            && self.transform[2] == 0.
            && let Node::Path(path, _) = self.node.as_ref()
            && let [
                Cmd::Move { to: a },
                Cmd::Line { to: b },
                Cmd::Line { to: c },
                Cmd::Line { to: d },
                Cmd::Close,
            ] = path.as_slice()
            && a[1] == b[1]
            && b[0] == c[0]
            && c[1] == d[1]
            && d[0] == a[0]
            && a[0] != c[0]
            && a[1] != c[1]
        {
            let mut out = group(vec![node], VectorBlend::SourceOver, None);
            if let VectorNode::Group { clip, .. } = &mut out {
                *clip = Some(geo::transform_rect(
                    self.transform,
                    [a[0], a[1], c[0] - a[0], c[1] - a[1]],
                ));
            }
            return Ok(out);
        }
        let mask = VectorMask {
            nodes: vec![self.coverage(IDENTITY)?],
            kind: VectorMaskKind::Alpha,
            invert: false,
        };
        Ok(group(vec![node], VectorBlend::SourceOver, Some(mask)))
    }
    pub(super) fn cost(&self) -> (usize, usize) {
        (self.count * 2 + 1, self.commands)
    }
}

fn group(nodes: Vec<VectorNode>, blend: VectorBlend, mask: Option<VectorMask>) -> VectorNode {
    VectorNode::Group {
        nodes,
        transform: IDENTITY,
        opacity: 1.,
        blend,
        color_transform: None,
        filters: vec![],
        clip: None,
        mask,
    }
}

/// Cover the full coordinate range admitted by vector_scene.
pub(super) fn plane() -> Vec<Cmd> {
    vec![
        Cmd::Move { to: [-1e6, -1e6] },
        Cmd::Line { to: [1e6, -1e6] },
        Cmd::Line { to: [1e6, 1e6] },
        Cmd::Line { to: [-1e6, 1e6] },
        Cmd::Close,
    ]
}
