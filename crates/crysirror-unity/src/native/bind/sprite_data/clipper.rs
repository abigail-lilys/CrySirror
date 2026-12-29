// SPDX-License-Identifier: MPL-2.0
//! Unity U2D integer paths. Linux 2023.2.22f1 0x8882a0, 0x887bc0,
//! 0x887e70 and Linux 6000.7.0f1 0x2da0430, 0x2da0c30.
use super::{Engine, R, Runtime, Shared, Value, count, f32_arg, host, put, scalar};
use crate::native::{
    bind::{
        extras::get_field,
        matches_static_icall,
        player_buffer::{Buffer, read},
    },
    math::bool_arg,
};
use clipper2_rust::{
    ClipType, Clipper64, ClipperOffset, EndType, FillRule, JoinType, Path64, Paths64, Point64,
};
use crysirror_dotnet::clr::metadata::TypeSig;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

const CLIP: &str = "UnityEngine.U2D.Clipper2D";
const OFFSET: &str = "UnityEngine.U2D.ClipperOffset2D";
const EXEC: &str = "UnityEngine.U2D.Clipper2D+ExecuteArguments";
const CLEAN: &str = "Internal_Execute_Cleanup";
const LIMIT: f64 = (1u64 << 50) as f64;
type Outputs = Arc<Mutex<HashMap<(usize, usize), (Buffer, Buffer)>>>;
struct Row {
    path: Path64,
    kind: i32,
    mode: i32,
}

fn scaled(x: f32, scale: f64, round: bool) -> R<i64> {
    let x = f64::from(x) * scale;
    if !x.is_finite() || x.abs() > LIMIT {
        return Err(host("invalid U2D scaled coordinate"));
    }
    Ok(if round { x.round() } else { x.trunc() } as i64)
}

fn inputs(e: &Engine, vm: &mut Runtime, a: &[Value], scale: f64, round: bool) -> R<Vec<Row>> {
    if !scale.is_finite() || scale <= 0. {
        return Err(host("invalid U2D scale"));
    }
    let capacity = count(a[5].as_i32()?)?;
    let paths = count(a[8].as_i32()?)?;
    let sizes = read(e, vm, a[6].as_native_int()? as usize, paths * 4)?;
    let args = read(e, vm, a[7].as_native_int()? as usize, paths * 8)?;
    let word = |s: &[u8]| i32::from_le_bytes(s[..4].try_into().unwrap());
    let mut used = 0;
    for size in sizes.chunks_exact(4) {
        used += count(word(size))?;
        if used > capacity {
            return Err(host("U2D paths exceed input points"));
        }
    }
    let points = read(e, vm, a[4].as_native_int()? as usize, used * 8)?;
    let mut points = points.chunks_exact(8);
    let mut rows = Vec::with_capacity(paths);
    for (n, arg) in sizes.chunks_exact(4).zip(args.chunks_exact(8)) {
        let mut path = Path64::with_capacity(word(n) as usize);
        for p in points.by_ref().take(word(n) as usize) {
            path.push(Point64::new(
                scaled(scalar(p), scale, round)?,
                scaled(scalar(&p[4..]), scale, round)?,
            ));
        }
        path.dedup();
        rows.push(Row {
            path,
            kind: word(arg),
            mode: word(&arg[4..]),
        });
    }
    Ok(rows)
}

fn fill(n: i32) -> R<FillRule> {
    match n {
        0 => Ok(FillRule::EvenOdd),
        1 => Ok(FillRule::NonZero),
        2 => Ok(FillRule::Positive),
        3 => Ok(FillRule::Negative),
        _ => Err(host("unknown U2D fill rule")),
    }
}

fn solve(
    subject: &Paths64,
    clip: &Paths64,
    open: &Paths64,
    op: ClipType,
    rule: FillRule,
    reverse: bool,
    keep: bool,
) -> R<(Paths64, Paths64)> {
    let mut c = Clipper64::new();
    c.set_reverse_solution(reverse);
    c.set_preserve_collinear(keep);
    c.add_subject(subject);
    c.add_clip(clip);
    c.add_open_subject(open);
    let (mut closed, mut lines) = (vec![], vec![]);
    if !c.execute(op, rule, &mut closed, Some(&mut lines)) || c.error_code() != 0 {
        return Err(host("U2D polygon clipping failed"));
    }
    Ok((closed, lines))
}

fn strict(paths: Paths64) -> Paths64 {
    let mut todo = paths;
    let mut out = vec![];
    while let Some(mut p) = todo.pop() {
        let mut seen = HashMap::new();
        let split = p
            .iter()
            .enumerate()
            .find_map(|(i, v)| seen.insert((v.x, v.y), i).map(|j| j..i));
        if let Some(range) = split {
            let other = p.drain(range).collect::<Path64>();
            if other.len() >= 3 {
                todo.push(other)
            }
            if p.len() >= 3 {
                todo.push(p)
            }
        } else {
            out.push(p)
        }
    }
    out.reverse();
    out
}

fn clip(vm: &Runtime, options: &Value, rows: Vec<Row>) -> R<(Paths64, bool)> {
    let field = |name| get_field(vm, options, name)?.as_i32();
    let op = match field("clipType")? {
        0 => ClipType::Intersection,
        1 => ClipType::Union,
        2 => ClipType::Difference,
        3 => ClipType::Xor,
        _ => return Err(host("unknown U2D clip type")),
    };
    let mut rule = fill(field("subjFillType")?)?;
    let clip_rule = fill(field("clipFillType")?)?;
    // 0x8884c2..4e3 overwrites all three constructor flags AFTER AddPath.
    let reverse = field("reverseSolution")? != 0;
    let keep = field("preserveColinear")? != 0;
    let simple = field("strictlySimple")? != 0;
    let mut subject = vec![];
    let mut clips = vec![];
    let mut open = vec![];
    for Row {
        mut path,
        kind,
        mode,
    } in rows
    {
        if mode as u8 == 0 {
            if kind != 0 {
                return Err(host("U2D clip paths must be closed"));
            }
            if path.len() >= 2 {
                open.push(path)
            }
            continue;
        }
        if path.first() == path.last() {
            path.pop();
        }
        if path.len() < 3 || path.iter().all(|p| p.y == path[0].y) {
            continue;
        }
        match kind {
            0 => subject.push(path),
            1 => clips.push(path),
            _ => return Err(host("unknown U2D polygon type")),
        }
    }
    if subject.is_empty() && clips.is_empty() && open.is_empty() {
        return Ok((vec![], false));
    }
    if rule != clip_rule && !clips.is_empty() {
        // Clipper 6 takes independent fill rules. Resolve each region
        // before the combined operation, preserving hole winding.
        let empty = vec![];
        if !subject.is_empty() {
            subject = solve(&subject, &empty, &empty, ClipType::Union, rule, false, keep)?.0;
        }
        clips = solve(
            &clips,
            &empty,
            &empty,
            ClipType::Union,
            clip_rule,
            false,
            keep,
        )?
        .0;
        rule = FillRule::NonZero;
    }
    let (mut closed, lines) = solve(&subject, &clips, &open, op, rule, reverse, keep)?;
    if simple {
        closed = strict(closed)
    }
    closed.extend(lines);
    Ok((closed, true))
}

fn double(v: &Value) -> R<f64> {
    match v {
        Value::F64(x) if x.is_finite() => Ok(*x),
        _ => Err(host("invalid U2D offset parameter")),
    }
}

fn offset(rows: Vec<Row>, delta: f64, miter: f64, arc: f64) -> R<Paths64> {
    if !delta.is_finite() || delta.abs() > LIMIT {
        return Err(host("invalid U2D offset distance"));
    }
    // Unity's constructor takes roundPrecision; the binding then assigns
    // ArcTolerance unconditionally (0x887dc7 / 0x2da0ff1). Neither is scaled.
    let tolerance = if arc <= 0. {
        0.25
    } else {
        arc.min(0.25 * delta.abs())
    };
    let mut engine = ClipperOffset::new(miter, tolerance, false, false);
    let mut groups: Vec<(JoinType, EndType, Paths64)> = vec![];
    for Row { path, kind, mode } in rows {
        let join = match kind {
            0 => JoinType::Square,
            1 => JoinType::Round,
            2 => JoinType::Miter,
            _ => return Err(host("unknown U2D join")),
        };
        let end = match mode {
            0 => EndType::Polygon,
            1 => EndType::Joined,
            2 => EndType::Butt,
            3 => EndType::Square,
            4 => EndType::Round,
            _ => return Err(host("unknown U2D end")),
        };
        if path.is_empty()
            || (end == EndType::Polygon && path.len() < 3)
            || (end != EndType::Polygon && delta <= 0.)
        {
            continue;
        }
        if (join == JoinType::Round || end == EndType::Round) && delta.abs() > tolerance * 1e10 {
            return Err(host("U2D offset arc resolution exceeds limit"));
        }
        if let Some(g) = groups.iter_mut().find(|g| g.0 == join && g.1 == end) {
            g.2.push(path)
        } else {
            groups.push((join, end, vec![path]))
        }
    }
    for (join, end, paths) in groups {
        engine.add_paths(&paths, join, end)
    }
    let mut out = vec![];
    engine.execute(delta, &mut out);
    if engine.error_code() != 0 {
        return Err(host("U2D polygon offset failed"));
    }
    Ok(out)
}

// Bounds are measured on the quantized solution, with signed 32-bit
// accumulators. Successful empty intersections retain the extrema sentinels
// (0x88820d), distinct from a failed Execute returning a zero Rect.
fn encode(paths: &Paths64, scale: f64) -> R<(Vec<u8>, Vec<u8>, [f32; 4])> {
    let mut lo = [i32::MAX; 2];
    let mut hi = [i32::MIN; 2];
    let mut points = vec![];
    let mut sizes = vec![];
    let unpack = |v: i64| (v as f64 * scale.recip()) as f32;
    for path in paths {
        if path.is_empty() {
            continue;
        }
        if points.len() / 8 + path.len() > 1_048_576 {
            return Err(host("U2D output too large"));
        }
        sizes.extend((path.len() as i32).to_le_bytes());
        for p in path {
            for (i, v) in [p.x, p.y].into_iter().enumerate() {
                lo[i] = i64::from(lo[i]).min(v) as i32;
                hi[i] = i64::from(hi[i]).max(v) as i32;
                points.extend(unpack(v).to_le_bytes());
            }
        }
    }
    let rect = [
        lo[0],
        lo[1],
        hi[0].wrapping_sub(lo[0]),
        hi[1].wrapping_sub(lo[1]),
    ]
    .map(|x| unpack(x as i64));
    Ok((points, sizes, rect))
}

fn execute(
    e: &Engine,
    vm: &mut Runtime,
    a: &[Value],
    is_offset: bool,
    outputs: &Outputs,
) -> R<Option<Value>> {
    if !a[..4].iter().all(|v| matches!(v, Value::ByRef(_))) {
        return Err(host("missing U2D output references"));
    }
    let (scale, round) = if is_offset {
        (double(&a[13])?, bool_arg(&a[14])?)
    } else {
        (f64::from(f32_arg(&a[10])?), bool_arg(&a[11])?)
    };
    let rows = inputs(e, vm, a, scale, round)?;
    let (paths, success) = if is_offset {
        (
            offset(
                rows,
                double(&a[9])? * scale,
                double(&a[10])?,
                double(&a[12])?,
            )?,
            true,
        )
    } else {
        clip(vm, &a[9], rows)?
    };
    let (points, sizes, rect) = encode(&paths, scale)?;
    if !is_offset {
        e.layouts
            .put_rect(vm, &a[12], if success { rect } else { [0.; 4] })?;
    }
    let mut outputs = outputs.lock().map_err(|_| host("U2D buffers lock"))?;
    let (p, s) = if sizes.is_empty() {
        (0, 0)
    } else {
        let p = Buffer::copy(e, vm, &points)?;
        let s = match Buffer::copy(e, vm, &sizes) {
            Ok(s) => s,
            Err(err) => {
                p.release(e, vm)?;
                return Err(err);
            }
        };
        let key = (p.address(), s.address());
        outputs.insert(key, (p, s));
        key
    };
    let values = [
        Value::NativeInt(p as isize),
        Value::I32((points.len() / 8) as i32),
        Value::NativeInt(s as isize),
        Value::I32((sizes.len() / 4) as i32),
    ];
    for (slot, value) in a.iter().zip(values) {
        if let Err(err) = put(vm, slot, value) {
            if let Some((p, s)) = outputs.remove(&(p, s)) {
                p.release(e, vm)?;
                s.release(e, vm)?;
            }
            return Err(err);
        }
    }
    Ok(None)
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    use TypeSig::{Bool, ByRef, I, I4, R4, R8, ValueType, Void};
    let byref = |t| ByRef(Box::new(t));
    for (owner, is_offset) in [(CLIP, false), (OFFSET, true)] {
        let Ok(Some(ty)) = e.managed_type_if_loaded(vm, owner) else {
            continue;
        };
        let mut params = vec![byref(I), byref(I4), byref(I), byref(I4), I, I4, I, I, I4];
        let name = if is_offset {
            params.extend([R8, R8, R8, R8, R8, Bool]);
            "Internal_Execute"
        } else {
            let (Ok(args), Ok(rect)) = (
                vm.find_type(ty.assembly, EXEC),
                vm.find_type(ty.assembly, "UnityEngine.Rect"),
            ) else {
                continue;
            };
            params.extend([
                byref(ValueType(args.token)),
                R4,
                Bool,
                byref(ValueType(rect.token)),
            ]);
            "Internal_Execute_Injected"
        };
        let matches = |name, params: &[TypeSig]| {
            vm.find_method(ty.assembly, owner, name, params.len())
                .and_then(|m| vm.assembly(ty.assembly)?.method(m.token))
                .is_ok_and(|m| m.owner == ty.token && matches_static_icall(m, params, &Void))
        };
        if !matches(name, &params) || !matches(CLEAN, &[I, I]) {
            continue;
        }
        let outputs = Outputs::default();
        let table = outputs.clone();
        let engine = e.clone();
        vm.bind_named(owner, name, params.len(), true, move |vm, a| {
            execute(&engine, vm, a, is_offset, &table)
        });
        let engine = e.clone();
        vm.bind_named(owner, CLEAN, 2, true, move |vm, a| {
            let key = (
                a[0].as_native_int()? as usize,
                a[1].as_native_int()? as usize,
            );
            if key == (0, 0) {
                return Ok(None);
            }
            let (p, s) = outputs
                .lock()
                .map_err(|_| host("U2D buffers lock"))?
                .remove(&key)
                .ok_or_else(|| host("foreign or released U2D output pair"))?;
            p.release(&engine, vm)?;
            s.release(&engine, vm)?;
            Ok(None)
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native::{
        bind::{self, extras::put_fields},
        math::deref,
        session,
    };
    use crysirror_dotnet::clr::value::ManagedByRef;
    use std::{env, fs, path::PathBuf};

    fn slot(vm: &mut Runtime, name: &str, value: Value) -> R<Value> {
        let ty = vm.builtin(name);
        let array = vm.new_array(ty, vec![value])?;
        Ok(Value::ByRef(ManagedByRef::ArrayElement { array, index: 0 }))
    }
    fn structure(vm: &mut Runtime, asm: usize, name: &str) -> R<Value> {
        let ty = vm.find_type(asm, name)?;
        let initial = vm.default_value(&ty)?;
        Ok(Value::ByRef(ManagedByRef::Boxed(
            vm.box_value(initial, &ty)?.as_object()?,
        )))
    }
    fn run(vm: &mut Runtime, asm: usize, owner: &str, a: &[Value]) -> anyhow::Result<Paths64> {
        let name = if owner == CLIP {
            "Internal_Execute_Injected"
        } else {
            "Internal_Execute"
        };
        vm.invoke_static(asm, owner, name, a)?;
        let p = deref(vm, &a[0])?.as_native_int()? as usize;
        let n = deref(vm, &a[1])?.as_i32()? as usize;
        let b = deref(vm, &a[2])?.as_native_int()? as usize;
        let m = deref(vm, &a[3])?.as_i32()? as usize;
        let mut paths = vec![];
        if n > 0 {
            let bytes = vm.read_native(p, 8 * n)?;
            let mut points = bytes.chunks_exact(8);
            for size in vm.read_native(b, m * 4)?.chunks_exact(4) {
                let n = u32::from_le_bytes(size.try_into().unwrap()) as usize;
                let path = points
                    .by_ref()
                    .take(n)
                    .map(|v| Point64::new(scalar(v) as i64, scalar(&v[4..]) as i64))
                    .collect::<Path64>();
                assert_eq!(path.len(), n);
                paths.push(path);
            }
            assert!(points.next().is_none());
        }
        let pair = [Value::NativeInt(p as isize), Value::NativeInt(b as isize)];
        vm.invoke_static(asm, owner, CLEAN, &pair)?;
        if n > 0 {
            assert!(vm.read_native(p, 1).is_err());
            assert!(vm.read_native(b, 1).is_err());
            assert!(vm.invoke_static(asm, owner, CLEAN, &pair).is_err());
        }
        Ok(paths)
    }

    #[test]
    #[ignore = "requires original Unity CoreModule 2023.1 through 6000.7"]
    fn original_u2d_clipper_geometry() -> anyhow::Result<()> {
        let version = env::var("UNITY_FRAMEWORK_VERSION")?;
        let dir = PathBuf::from(env::var("UNITY_FRAMEWORK_DIR")?);
        let mut vm = Runtime::with_game_config(Default::default());
        for file in [
            "mscorlib.dll",
            "netstandard.dll",
            "UnityEngine.ManagedKernelModule.dll",
            "UnityEngine.ScriptingModule.dll",
        ] {
            let file = dir.join(file);
            if file.is_file() {
                vm.load_assembly(&fs::read(file)?)?;
            }
        }
        let asm = vm.load_assembly(&fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
        let e = session::empty_engine_for_target(&version, [320, 180], Some(24));
        bind::install(&mut vm, &e);
        let p = vm.allocate_domain_storage(96, 16)?;
        let f = |bytes: &[f32]| {
            bytes
                .iter()
                .copied()
                .flat_map(f32::to_le_bytes)
                .collect::<Vec<_>>()
        };
        let ints = |bytes: &[i32]| {
            bytes
                .iter()
                .copied()
                .flat_map(i32::to_le_bytes)
                .collect::<Vec<_>>()
        };
        vm.write_native(
            p,
            &f(&[
                0., 0., 8., 0., 8., 8., 0., 8., 2., 2., 6., 2., 6., 6., 2., 6.,
            ]),
        )?;
        vm.write_native(p + 64, &ints(&[4, 4]))?;
        vm.write_native(p + 72, &ints(&[0, 1, 1, 1]))?;
        let mut a = vec![
            slot(&mut vm, "System.IntPtr", Value::NativeInt(0))?,
            slot(&mut vm, "System.Int32", Value::I32(0))?,
            slot(&mut vm, "System.IntPtr", Value::NativeInt(0))?,
            slot(&mut vm, "System.Int32", Value::I32(0))?,
            Value::NativeInt(p as isize),
            Value::I32(8),
            Value::NativeInt((p + 64) as isize),
            Value::NativeInt((p + 72) as isize),
            Value::I32(2),
            structure(&mut vm, asm, EXEC)?,
            Value::F32(1024.),
            Value::I32(0),
            structure(&mut vm, asm, "UnityEngine.Rect")?,
        ];
        for (op, area, rect) in [
            (0, 16., [2., 2., 4., 4.]),
            (1, 64., [0., 0., 8., 8.]),
            (2, 48., [0., 0., 8., 8.]),
            (3, 48., [0., 0., 8., 8.]),
        ] {
            put_fields(
                &mut vm,
                &a[9],
                &[
                    ("clipType", Value::I32(op)),
                    ("clipFillType", Value::I32(1)),
                ],
            )?;
            let paths = run(&mut vm, asm, CLIP, &a)?;
            assert_eq!(clipper2_rust::area_paths(&paths), area);
            assert_eq!(e.layouts.rect(&mut vm, &a[12])?, rect);
            if op >= 2 {
                assert_eq!(paths.len(), 2);
                assert!(paths.iter().any(|p| clipper2_rust::area(p) < 0.));
            }
        }
        put_fields(&mut vm, &a[9], &[("reverseSolution", Value::I32(1))])?;
        assert_eq!(
            clipper2_rust::area_paths(&run(&mut vm, asm, CLIP, &a)?),
            -48.
        );
        a[5] = Value::I32(7);
        assert!(
            vm.invoke_static(asm, CLIP, "Internal_Execute_Injected", &a)
                .is_err()
        );
        a[5] = Value::I32(8);
        a[8] = Value::I32(1);
        a[10] = Value::F32(1.);
        put_fields(&mut vm, &a[9], &[("clipType", Value::I32(1))])?;
        vm.write_native(p, &f(&[-1.5, -1.5, 2.5, -1.5, 2.5, 2.5, -1.5, 2.5]))?;
        for (round, rect) in [(0, [-1., -1., 3., 3.]), (1, [-2., -2., 5., 5.])] {
            a[11] = Value::I32(round);
            run(&mut vm, asm, CLIP, &a)?;
            assert_eq!(e.layouts.rect(&mut vm, &a[12])?, rect);
        }
        a.truncate(9);
        a.extend([
            Value::F64(1.),
            Value::F64(2.),
            Value::F64(0.25),
            Value::F64(0.),
            Value::F64(1024.),
            Value::I32(1),
        ]);
        vm.write_native(p, &f(&[0., 0., 8., 0., 8., 8., 0., 8.]))?;
        vm.write_native(p + 72, &ints(&[2, 0]))?;
        for (delta, area) in [(1., 100.), (-1., 36.), (-5., 0.)] {
            a[9] = Value::F64(delta);
            assert_eq!(
                clipper2_rust::area_paths(&run(&mut vm, asm, OFFSET, &a)?),
                area
            );
        }
        vm.write_native(p + 64, &ints(&[2]))?;
        vm.write_native(p + 72, &ints(&[2, 2]))?;
        a[9] = Value::F64(1.);
        assert_eq!(
            clipper2_rust::area_paths(&run(&mut vm, asm, OFFSET, &a)?),
            16.
        );
        vm.release_domain_storage(p)?;
        Ok(())
    }
}
