// SPDX-License-Identifier: MPL-2.0
//! ECSStack places a return PC immediately before each callee's first
//! block. The interpreter keeps return PCs in Frame and locals in Fiber.
use super::*;

const CALL: u32 = 1;
const TRY: u32 = 2;

pub(super) struct Packed {
    pub values: Vec<Value>,
    markers: Vec<usize>,
}
impl Packed {
    pub fn new(f: &Fiber, limit: usize) -> Result<Self> {
        let mut packed = Self {
            values: Vec::new(),
            markers: Vec::new(),
        };
        let mut from = 0;
        for (parent, child) in f
            .callers
            .iter()
            .zip(f.callers.iter().skip(1).chain([&f.frame]))
        {
            ensure!(
                parent.args.is_empty()
                    && !parent.scopes.is_empty()
                    && child.scopes.first().is_some_and(|s| s.base == child.base),
                "unentered Cotopha call"
            );
            ensure!(child.resume > 0, "invalid return pc");
            packed
                .values
                .extend_from_slice(f.stack.get(from..child.base).context("call stack order")?);
            packed.markers.push(child.base);
            packed.values.push(Value::Int(child.resume.try_into()?));
            from = child.base;
        }
        packed.values.extend_from_slice(&f.stack[from..]);
        ensure!(packed.values.len() < limit, "context stack limit");
        Ok(packed)
    }
    pub fn index(&self, i: usize) -> usize {
        i + self.markers.partition_point(|&base| base <= i)
    }
    pub fn scopes(&self, b: &mut Vec<u8>, f: &Fiber) -> Result<()> {
        let count = f
            .callers
            .iter()
            .chain([&f.frame])
            .map(|fr| fr.scopes.len())
            .sum::<usize>();
        ensure!(count <= 65536, "context block count");
        word(b, count as u32);
        for (n, fr) in f.callers.iter().chain([&f.frame]).enumerate() {
            for (i, scope) in fr.scopes.iter().enumerate() {
                let call = n < f.callers.len() && i + 1 == fr.scopes.len();
                word(
                    b,
                    if call { CALL } else { 0 } | if scope.catch.is_some() { TRY } else { 0 },
                );
                string(b, &scope.label);
                word(b, (scope.base + n).try_into()?);
                word(b, scope.names.len().try_into()?);
                word(b, scope.catch.unwrap_or(0).try_into()?);
                let mut ordered = vec!["".into(); scope.names.len()];
                for (name, &idx) in &scope.names {
                    *idx.checked_sub(scope.base)
                        .and_then(|j| ordered.get_mut(j))
                        .context("local index")? = name.clone();
                }
                names(b, &ordered);
                ensure!(b.len() <= LIMIT, "stack size");
            }
        }
        Ok(())
    }
}

pub(super) fn unpack(r: &mut Reader<'_>, f: &mut Fiber, code: usize) -> Result<Vec<usize>> {
    let count = r.word()?;
    ensure!(count <= 65536, "scope count");
    let mut markers = vec![];
    let mut call = false;
    let mut last = 0;
    for _ in 0..count {
        let flags = r.word()?;
        ensure!(flags & !(CALL | TRY) == 0, "unsupported scope flags");
        let label = read_str(r)?;
        let raw = r.word()? as usize;
        let n = r.word()? as usize;
        ensure!(
            raw >= last && raw <= f.stack.len() && n <= f.stack.len() - raw,
            "scope bounds"
        );
        if call {
            ensure!(raw > last && markers.len() < 256, "missing return pc");
            let Value::Int(pc) = f.stack[raw - 1] else {
                bail!("invalid return type")
            };
            let resume = usize::try_from(pc)?;
            ensure!(resume < code, "invalid return pc");
            markers.push(raw - 1);
            f.callers.push(std::mem::replace(
                &mut f.frame,
                Frame {
                    base: raw - markers.len(),
                    resume,
                    ..Default::default()
                },
            ));
        }
        let base = raw - markers.len();
        last = raw + n;
        call = flags & CALL != 0;
        let addr = r.word()? as usize;
        let catch = (flags & TRY != 0).then_some(addr);
        ensure!(
            catch.is_none_or(|v| v < code) && f.frame.scopes.len() < 256,
            "catch address or nested scope"
        );
        ensure!(r.word()? as usize == n, "local count");
        let mut names = BTreeMap::new();
        for i in base..base + n {
            ensure!(names.insert(read_str(r)?, i).is_none(), "duplicate local");
        }
        f.frame.scopes.push(Scope {
            label,
            names,
            base,
            catch,
        });
    }
    ensure!(!call, "truncated call frame");
    let mut i = 0;
    f.stack.retain(|_| {
        let keep = markers.binary_search(&i).is_err();
        i += 1;
        keep
    });
    Ok(markers)
}
