//! Fixed-width managed numeric types. Payload words have numeric significance,
//! never native-address, native-endian or host-structure layout significance.
use super::*;
use std::cmp::Ordering;

mod half;
#[rustfmt::skip]
mod catalog;
#[rustfmt::skip]
mod catalog_dev19;
mod binary_primitives;
mod advanced_half;
mod conversions;
mod primitive_parse;
pub(super) use primitive_parse::{accepts as parse_owner, call as parse_scalar};
mod primitive_text;
mod simd;
mod complex;
mod binary_io;
mod operations;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_dev19;
mod text;
pub(super) use operations::{Mode, Source};

pub(super) fn scalar_source(vm: &Runtime, input: &Value, name: &str) -> Result<Source> { operations::source(vm, input, name) }
pub(super) fn scalar_bits(vm: &mut Runtime, name: &str, bits: u128) -> Result<Value> {
    if let Some(kind) = Kind::from_name(name) { Ok(value(vm, Number { kind, bits })) }
    else { operations::primitive_value(name, bits) }
}
pub(super) fn half_bits(vm: &Runtime, input: &Value) -> Result<u16> {
    Ok(operand(vm, input, Kind::Half)?.bits as u16)
}

pub(super) fn half_from_double(vm: &mut Runtime, input: f64) -> Value {
    value(vm, Number { kind: Kind::Half, bits: u128::from(half::from_double(input)) })
}

const LOW: u32 = 0xfa61_0001;
const HIGH: u32 = 0xfa61_0002;

/// Fixed CoreCLR value layout for binary codecs. UInt128/Int128 are two
/// UInt64 fields with the CLR's special 16-byte alignment (8 on ARM32), not
/// the host Rust u128 ABI. The word order follows target endianness.
pub(super) fn native_value_layout(
    ty: &TypeHandle,
    name: &str,
) -> Option<crate::heap::NativeValueLayout> {
    use crate::heap::{NativeScalar, NativeValueKind, NativeValueLayout};
    let kind = Kind::from_name(name)?;
    if kind == Kind::Half {
        let scalar = NativeScalar::U16.layout();
        return Some(NativeValueLayout {
            size: scalar.size,
            align: scalar.align,
            kind: NativeValueKind::Fields(vec![(field(ty, LOW), 0, scalar)]),
        });
    }
    let scalar = NativeScalar::I64.layout();
    let align = if cfg!(target_arch = "arm") {
        8
    } else if cfg!(target_pointer_width = "64") || cfg!(target_arch = "x86") {
        16
    } else {
        // The fixed CoreCLR source defines no Int128 ABI for this target.
        // Do not infer a managed field layout from Rust's integer layout.
        return None;
    };
    let words = if cfg!(target_endian = "little") {
        [LOW, HIGH]
    } else {
        [HIGH, LOW]
    };
    Some(NativeValueLayout {
        size: 16,
        align,
        kind: NativeValueKind::Fields(vec![
            (field(ty, words[0]), 0, scalar.clone()),
            (field(ty, words[1]), 8, scalar),
        ]),
    })
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Kind {
    Signed,
    Unsigned,
    Half,
}
impl Kind {
    fn from_name(name: &str) -> Option<Self> {
        match name {
            "System.Int128" => Some(Self::Signed),
            "System.UInt128" => Some(Self::Unsigned),
            "System.Half" => Some(Self::Half),
            _ => None,
        }
    }
    fn name(self) -> &'static str {
        match self {
            Self::Signed => "System.Int128",
            Self::Unsigned => "System.UInt128",
            Self::Half => "System.Half",
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct Number {
    kind: Kind,
    bits: u128,
}
impl Number {
    fn signed(self) -> i128 {
        self.bits as i128
    }
    fn float(self) -> f32 {
        half::to_single(self.bits as u16)
    }
    fn zero(kind: Kind) -> Self {
        Self { kind, bits: 0 }
    }
    fn equal(self, other: Self) -> bool {
        self.kind == other.kind
            && if self.kind == Kind::Half {
                self.float() == other.float() || self.float().is_nan() && other.float().is_nan()
            } else {
                self.bits == other.bits
            }
    }
    fn compare(self, other: Self) -> Ordering {
        match self.kind {
            Kind::Signed => self.signed().cmp(&other.signed()),
            Kind::Unsigned => self.bits.cmp(&other.bits),
            Kind::Half => {
                let (a, b) = (self.float(), other.float());
                if a.is_nan() {
                    if b.is_nan() {
                        Ordering::Equal
                    } else {
                        Ordering::Less
                    }
                } else if b.is_nan() {
                    Ordering::Greater
                } else {
                    a.partial_cmp(&b).unwrap()
                }
            }
        }
    }
    fn hash(self) -> i32 {
        if self.kind == Kind::Half {
            let bits = self.bits as u16;
            if bits & 0x7fff == 0 {
                0
            } else if bits & 0x7fff > 0x7c00 {
                0x7c00
            } else {
                i32::from(bits)
            }
        } else {
            (self.bits as u32
                ^ (self.bits >> 32) as u32
                ^ (self.bits >> 64) as u32
                ^ (self.bits >> 96) as u32) as i32
        }
    }
}

fn field(ty: &TypeHandle, token: u32) -> FieldHandle {
    FieldHandle::new(usize::MAX, token, ty.clone())
}
fn overflow() -> Error {
    managed(
        "System.OverflowException",
        "numeric conversion or arithmetic overflow",
    )
}
fn format_error() -> Error {
    managed("System.FormatException", "invalid invariant numeric text")
}
fn unsupported(e: &ExternalMethod) -> Trap {
    Error::Unsupported(format!("numeric type method {} {:?}", e.name, e.signature)).into()
}
fn charge(vm: &mut Runtime, count: usize) -> Result<()> {
    vm.steps = vm
        .steps
        .checked_add(
            u64::try_from(count)
                .map_err(|_| Error::ResourceLimit("numeric work overflow".into()))?,
        )
        .ok_or_else(|| Error::ResourceLimit("numeric work overflow".into()))?;
    if vm.config.max_steps.is_some_and(|limit| vm.steps > limit) {
        return Err(Error::ResourceLimit("numeric type execution budget".into()));
    }
    Ok(())
}
pub(crate) fn is_value_type(name: &str) -> bool {
    Kind::from_name(name).is_some() || simd::is_value_type(name) || name == complex::NAME
}

pub(crate) fn simd_size(vm: &Runtime, ty: &TypeHandle) -> Result<Option<i32>> { if complex::identity(vm,ty)? { Ok(Some(16)) } else { simd::size(vm, ty) } }

/// Actual interface identities are independent of the currently executable
/// intrinsic slots. Unimplemented slots continue to return Unsupported.
pub(crate) fn parents(name: &str, ty: &TypeHandle) -> Vec<(&'static str, Vec<TypeHandle>)> {
    if name == complex::NAME && ty.generic_args.is_empty() { return complex::parents(ty); }
    if simd::is_value_type(name) { return simd::parents(name, ty); }
    if name == "System.Numerics.BigInteger" { return big_integer::numeric_parents(ty); }
    let Some(kind) = Kind::from_name(name) else {
        // True source-type identities are needed by Create<TSource> constraint
        // validation; they do not enable primitive static math dispatch here.
        return if ty.generic_args.is_empty()
            && matches!(
                name,
                "System.SByte"
                    | "System.Byte"
                    | "System.Char"
                    | "System.Int16"
                    | "System.UInt16"
                    | "System.Int32"
                    | "System.UInt32"
                    | "System.Int64"
                    | "System.UInt64"
                    | "System.IntPtr"
                    | "System.UIntPtr"
                    | "System.Single"
                    | "System.Double"
                    | "System.Decimal"
            ) {
            vec![("System.Numerics.INumberBase`1", vec![ty.clone()])]
        } else {
            Vec::new()
        };
    };
    let mut result = vec![
        ("System.ValueType", vec![]),
        ("System.IComparable", vec![]),
        ("System.IFormattable", vec![]),
        ("System.ISpanFormattable", vec![]),
        ("System.IUtf8SpanFormattable", vec![]),
    ];
    for name in [
        "System.IComparable`1",
        "System.IEquatable`1",
        "System.IParsable`1",
        "System.ISpanParsable`1",
        "System.IUtf8SpanParsable`1",
        "System.Numerics.INumberBase`1",
        "System.Numerics.INumber`1",
        "System.Numerics.IMinMaxValue`1",
        "System.Numerics.IIncrementOperators`1",
        "System.Numerics.IDecrementOperators`1",
    ] {
        result.push((name, vec![ty.clone()]));
    }
    for name in [
        "System.Numerics.IUnaryPlusOperators`2",
        "System.Numerics.IUnaryNegationOperators`2",
        "System.Numerics.IAdditiveIdentity`2",
        "System.Numerics.IMultiplicativeIdentity`2",
    ] {
        result.push((name, vec![ty.clone(), ty.clone()]));
    }
    for name in [
        "System.Numerics.IAdditionOperators`3",
        "System.Numerics.ISubtractionOperators`3",
        "System.Numerics.IMultiplyOperators`3",
        "System.Numerics.IDivisionOperators`3",
        "System.Numerics.IModulusOperators`3",
    ] {
        result.push((name, vec![ty.clone(), ty.clone(), ty.clone()]));
    }
    for name in [
        "System.Numerics.IEqualityOperators`3",
        "System.Numerics.IComparisonOperators`3",
    ] {
        result.push((name, vec![ty.clone(), ty.clone(), TypeHandle::builtin(2)]));
    }
    if kind != Kind::Half {
        for name in [
            "System.Numerics.IBinaryInteger`1",
            "System.Numerics.IBinaryNumber`1",
        ] {
            result.push((name, vec![ty.clone()]));
        }
        result.push((
            "System.Numerics.IBitwiseOperators`3",
            vec![ty.clone(), ty.clone(), ty.clone()],
        ));
        result.push((
            "System.Numerics.IShiftOperators`3",
            vec![ty.clone(), TypeHandle::builtin(8), ty.clone()],
        ));
    } else {
        for name in [
            "System.Numerics.IBinaryFloatingPointIeee754`1",
            "System.Numerics.IFloatingPointIeee754`1",
            "System.Numerics.IFloatingPoint`1",
            "System.Numerics.IFloatingPointConstants`1",
            "System.Numerics.ISignedNumber`1",
            "System.Numerics.IBinaryNumber`1",
            "System.Numerics.IExponentialFunctions`1",
            "System.Numerics.IHyperbolicFunctions`1",
            "System.Numerics.ILogarithmicFunctions`1",
            "System.Numerics.IPowerFunctions`1",
            "System.Numerics.IRootFunctions`1",
            "System.Numerics.ITrigonometricFunctions`1",
        ] {
            result.push((name, vec![ty.clone()]));
        }
    }
    if kind == Kind::Half {
        result.push((
            "System.Numerics.IBitwiseOperators`3",
            vec![ty.clone(), ty.clone(), ty.clone()],
        ));
    }
    if kind == Kind::Signed {
        result.push(("System.Numerics.ISignedNumber`1", vec![ty.clone()]));
    }
    if kind == Kind::Unsigned {
        result.push(("System.Numerics.IUnsignedNumber`1", vec![ty.clone()]));
    }
    result
}

fn value_for(ty: TypeHandle, number: Number) -> Value {
    let mut value = StructValue::new(ty.clone());
    if number.kind == Kind::Half {
        value
            .fields
            .insert(field(&ty, LOW), Value::I32(number.bits as u16 as i32));
    } else {
        value
            .fields
            .insert(field(&ty, LOW), Value::I64(number.bits as u64 as i64));
        value.fields.insert(
            field(&ty, HIGH),
            Value::I64((number.bits >> 64) as u64 as i64),
        );
    }
    Value::Struct(Box::new(value))
}
fn value(vm: &mut Runtime, number: Number) -> Value {
    value_for(vm.builtin_type(number.kind.name()), number)
}
fn read(vm: &Runtime, input: &Value) -> Result<Option<Number>> {
    let input = vm.deref(input)?;
    if let Value::Object(object) = &input {
        return match vm.heap.get(*object)? {
            ObjectData::Boxed { ty, value }
                if ty.is_builtin() && Kind::from_name(&vm.base_type_name(ty)?).is_some() =>
            {
                let Value::Struct(inner) = value else {
                    return Err(invalid("numeric box payload must be a struct"));
                };
                if inner.ty != *ty {
                    return Err(invalid("numeric box payload type differs"));
                }
                read(vm, value)
            }
            _ => Ok(None),
        };
    }
    let Value::Struct(structure) = &input else {
        return Ok(None);
    };
    if !structure.ty.is_builtin() || !structure.ty.generic_args.is_empty() {
        return Ok(None);
    }
    let Some(kind) = Kind::from_name(&vm.base_type_name(&structure.ty)?) else {
        return Ok(None);
    };
    let low = structure
        .fields
        .get(&field(&structure.ty, LOW))
        .ok_or_else(|| invalid("numeric payload lacks low word"))?;
    let bits = if kind == Kind::Half {
        if structure.fields.len() != 1 {
            return Err(invalid("Half payload field count"));
        }
        let bits = low.as_i32()?;
        if !(0..=u16::MAX as i32).contains(&bits) {
            return Err(invalid("Half payload exceeds 16 bits"));
        }
        bits as u128
    } else {
        if structure.fields.len() != 2 {
            return Err(invalid("128-bit payload field count"));
        }
        let high = structure
            .fields
            .get(&field(&structure.ty, HIGH))
            .ok_or_else(|| invalid("numeric payload lacks high word"))?;
        u128::from(low.as_i64()? as u64) | (u128::from(high.as_i64()? as u64) << 64)
    };
    Ok(Some(Number { kind, bits }))
}
fn operand(vm: &Runtime, input: &Value, kind: Kind) -> Result<Number> {
    read(vm, input)?
        .filter(|value| value.kind == kind)
        .ok_or_else(|| invalid("numeric operand type differs"))
}
fn output_ref(vm: &Runtime, input: &Value, kind: Option<Kind>) -> Result<ManagedByRef> {
    let Value::ByRef(address) = input else {
        return Err(invalid("numeric output requires a managed reference"));
    };
    let expected_count = kind.is_none().then(|| TypeHandle::builtin(8));
    vm.validate_memory_view_output(address, expected_count.as_ref())?;
    let mut root = address;
    while let ManagedByRef::StructField { parent, .. } = root {
        root = parent;
    }
    if matches!(root, ManagedByRef::StringElement { .. })
        || matches!(root,ManagedByRef::Static(field) if field.owner.is_builtin())
    {
        return Err(invalid("numeric output reference is readonly"));
    }
    if let ManagedByRef::ArrayElement { array, .. } = address {
        let ObjectData::Array { element_type, .. } = vm.heap.get(*array)? else {
            return Err(invalid("numeric output array shape"));
        };
        let correct = if let Some(kind) = kind {
            element_type.is_builtin()
                && element_type.generic_args.is_empty()
                && vm.base_type_name(element_type)? == kind.name()
        } else {
            *element_type == TypeHandle::builtin(8)
        };
        if !correct {
            return Err(invalid("numeric output array element type"));
        }
    }
    if let ManagedByRef::MemoryView(view) = address {
        let MemoryView { target_element, .. } = &**view;
        let correct = if let Some(kind) = kind {
            target_element.is_builtin()
                && target_element.generic_args.is_empty()
                && vm.base_type_name(target_element)? == kind.name()
        } else {
            *target_element == TypeHandle::builtin(8)
        };
        if !correct {
            return Err(invalid("numeric output byte-view element type"));
        }
    }
    let current = vm.read_byref(address)?;
    if let Some(kind) = kind {
        operand(vm, &current, kind)?;
    } else if !matches!(current, Value::I32(_)) {
        return Err(invalid("numeric count output must contain Int32"));
    }
    Ok(address.clone())
}

fn interface_kind(vm: &Runtime, e: &ExternalMethod) -> Result<Option<Kind>> {
    let owner = vm.base_type_name(&e.owner)?;
    if !e.signature.has_this && static_family(&owner, &e.name) {
        return e
            .owner
            .generic_args
            .first()
            .filter(|ty| ty.is_builtin() && ty.generic_args.is_empty())
            .map(|ty| vm.base_type_name(ty).map(|name| Kind::from_name(&name)))
            .transpose()
            .map(Option::flatten);
    }
    Ok(None)
}
fn static_family(owner: &str, name: &str) -> bool {
    match owner {
        "System.IParsable`1" | "System.ISpanParsable`1" | "System.IUtf8SpanParsable`1" => {
            matches!(name, "Parse" | "TryParse")
        }
        "System.Numerics.IAdditionOperators`3" => {
            matches!(name, "op_Addition" | "op_CheckedAddition")
        }
        "System.Numerics.ISubtractionOperators`3" => {
            matches!(name, "op_Subtraction" | "op_CheckedSubtraction")
        }
        "System.Numerics.IMultiplyOperators`3" => {
            matches!(name, "op_Multiply" | "op_CheckedMultiply")
        }
        "System.Numerics.IDivisionOperators`3" => {
            matches!(name, "op_Division" | "op_CheckedDivision")
        }
        "System.Numerics.IModulusOperators`3" => name == "op_Modulus",
        "System.Numerics.IBitwiseOperators`3" => matches!(
            name,
            "op_BitwiseAnd" | "op_BitwiseOr" | "op_ExclusiveOr" | "op_OnesComplement"
        ),
        "System.Numerics.IShiftOperators`3" => matches!(
            name,
            "op_LeftShift" | "op_RightShift" | "op_UnsignedRightShift"
        ),
        "System.Numerics.IEqualityOperators`3" => matches!(name, "op_Equality" | "op_Inequality"),
        "System.Numerics.IComparisonOperators`3" => matches!(
            name,
            "op_LessThan" | "op_LessThanOrEqual" | "op_GreaterThan" | "op_GreaterThanOrEqual"
        ),
        "System.Numerics.IUnaryPlusOperators`2" => name == "op_UnaryPlus",
        "System.Numerics.IUnaryNegationOperators`2" => {
            matches!(name, "op_UnaryNegation" | "op_CheckedUnaryNegation")
        }
        "System.Numerics.IIncrementOperators`1" => {
            matches!(name, "op_Increment" | "op_CheckedIncrement")
        }
        "System.Numerics.IDecrementOperators`1" => {
            matches!(name, "op_Decrement" | "op_CheckedDecrement")
        }
        "System.Numerics.IAdditiveIdentity`2" => name == "get_AdditiveIdentity",
        "System.Numerics.IMultiplicativeIdentity`2" => name == "get_MultiplicativeIdentity",
        "System.Numerics.IMinMaxValue`1" => matches!(name, "get_MinValue" | "get_MaxValue"),
        "System.Numerics.ISignedNumber`1" => name == "get_NegativeOne",
        "System.Numerics.IRootFunctions`1"
        | "System.Numerics.IExponentialFunctions`1"
        | "System.Numerics.IHyperbolicFunctions`1"
        | "System.Numerics.ILogarithmicFunctions`1"
        | "System.Numerics.IPowerFunctions`1"
        | "System.Numerics.ITrigonometricFunctions`1" => true,
        "System.Numerics.INumberBase`1"
        | "System.Numerics.INumber`1"
        | "System.Numerics.IBinaryInteger`1"
        | "System.Numerics.IBinaryNumber`1"
        | "System.Numerics.IFloatingPointConstants`1"
        | "System.Numerics.IFloatingPointIeee754`1"
        | "System.Numerics.IFloatingPoint`1" => true,
        _ => false,
    }
}

fn sig_valid(vm: &mut Runtime, e: &ExternalMethod, sig: &TypeSig) -> bool {
    match sig {
        TypeSig::Class(_) | TypeSig::ValueType(_) => vm
            .resolve_sig(e.assembly, sig, &e.owner.generic_args, &e.method_args)
            .and_then(|ty| {
                Ok(ty.is_builtin()
                    && vm.is_value_type(&ty)? == matches!(sig, TypeSig::ValueType(_)))
            })
            .unwrap_or(false),
        TypeSig::GenericInst {
            is_value_type,
            args,
            ..
        } => {
            vm.resolve_sig(e.assembly, sig, &e.owner.generic_args, &e.method_args)
                .and_then(|ty| Ok(ty.is_builtin() && vm.is_value_type(&ty)? == *is_value_type))
                .unwrap_or(false)
                && args.iter().all(|arg| sig_valid(vm, e, arg))
        }
        TypeSig::ByRef(inner) | TypeSig::SzArray(inner) => sig_valid(vm, e, inner),
        TypeSig::Var(index) => (*index as usize) < e.owner.generic_args.len(),
        TypeSig::MVar(index) => (*index as usize) < e.method_args.len(),
        TypeSig::Void
        | TypeSig::Bool
        | TypeSig::Char
        | TypeSig::I1
        | TypeSig::U1
        | TypeSig::I2
        | TypeSig::U2
        | TypeSig::I4
        | TypeSig::U4
        | TypeSig::I8
        | TypeSig::U8
        | TypeSig::R4
        | TypeSig::R8
        | TypeSig::I
        | TypeSig::U
        | TypeSig::String
        | TypeSig::Object => true,
        _ => false,
    }
}
fn shape(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
) -> Result<Option<(Vec<String>, String)>> {
    let s = &e.signature;
    if s.explicit_this
        || s.calling_convention != 0
        || s.sentinel.is_some()
        || args.len() != s.params.len() + usize::from(s.has_this)
        || s.generic_arity as usize != e.method_args.len()
        || !sig_valid(vm, e, &s.return_type)
        || !s.params.iter().all(|sig| sig_valid(vm, e, sig))
    {
        return Ok(None);
    }
    let key = vm.external_key(e)?;
    let result = vm.resolve_sig(
        e.assembly,
        &s.return_type,
        &e.owner.generic_args,
        &e.method_args,
    )?;
    Ok(Some((key.parameter_types.clone(), vm.type_name(&result)?)))
}

fn catalog_match(
    vm: &Runtime,
    e: &ExternalMethod,
    kind: Kind,
    p: &[String],
    result: &str,
) -> Result<bool> {
    let owner = vm.base_type_name(&e.owner)?;
    if e.owner
        .generic_args
        .iter()
        .chain(&e.method_args)
        .any(|ty| !ty.is_builtin() || !ty.generic_args.is_empty())
    {
        return Ok(false);
    }
    if e.signature.has_this && !e.owner.generic_args.is_empty() {
        if e.owner.generic_args.len() != 1
            || vm.base_type_name(&e.owner.generic_args[0])? != kind.name()
        {
            return Ok(false);
        }
    }
    let lookup = if e.signature.has_this
        && matches!(
            e.name.as_str(),
            "ToString" | "GetHashCode" | "Equals" | "CompareTo" | "TryFormat"
        )
        && matches!(owner.as_str(), "System.Object" | "System.ValueType")
    {
        if !((matches!(e.name.as_str(), "ToString" | "GetHashCode") && p.is_empty())
            || e.name == "Equals" && p == ["System.Object"])
        {
            return Ok(false);
        }
        kind.name().to_owned()
    } else {
        vm.type_name(&e.owner)?
    };
    let other = e
        .method_args
        .first()
        .map(|ty| vm.type_name(ty))
        .transpose()?;
    let matches = |expected: &str, actual: &str| {
        if expected == "@0" {
            other.as_deref() == Some(actual)
        } else {
            expected == actual
        }
    };
    let key = (lookup.as_str(), e.name.as_str());
    let start = catalog::API.partition_point(|row| (row.0, row.1) < key);
    Ok(catalog::API[start..]
        .iter()
        .take_while(|row| (row.0, row.1) == key)
        .any(|&(declared, name, instance, arity, output, params)| {
            declared == lookup
                && name == e.name
                && instance == e.signature.has_this
                && arity == e.method_args.len()
                && matches(output, result)
                && params.len() == p.len()
                && params
                    .iter()
                    .zip(p)
                    .all(|(expected, actual)| matches(expected, actual))
        }))
}

/// New reference schemas are separate from the frozen dev18 inventory.
pub(super) fn dev19_schema(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
) -> Result<Option<(Vec<String>, String)>> {
    let Some((parameters, result)) = shape(vm, e, args)? else { return Ok(None); };
    if !e.owner.is_builtin() || e.method_args.len() > 1 { return Ok(None); }
    let owner = vm.type_name(&e.owner)?;
    let other = e.method_args.first().map(|ty| vm.type_name(ty)).transpose()?;
    let matches = |expected: &str, actual: &str| {
        if let Some(other) = &other { expected.replace("@0", other) == actual } else { expected == actual }
    };
    let key = (owner.as_str(), e.name.as_str());
    let start = catalog_dev19::API.partition_point(|row| (row.0, row.1) < key);
    let found = catalog_dev19::API[start..].iter().take_while(|row| (row.0, row.1) == key)
        .any(|&(_, _, instance, arity, output, params)| {
            instance == e.signature.has_this && arity == e.method_args.len()
                && matches(output, &result) && params.len() == parameters.len()
                && params.iter().zip(&parameters).all(|(a,b)| matches(a,b))
        });
    Ok(found.then_some((parameters, result)))
}

impl Runtime {
    pub(crate) fn numeric_types_default(&mut self, ty: &TypeHandle) -> Result<Option<Value>> {
        if complex::identity(self,ty)? { return Ok(Some(complex::value(self,complex::C{re:0.0,im:0.0}))); }
        if let Some(value) = simd::default_value(self, ty)? { return Ok(Some(value)); }
        if !ty.is_builtin() || !ty.generic_args.is_empty() {
            return Ok(None);
        }
        Ok(Kind::from_name(&self.base_type_name(ty)?)
            .map(|kind| value_for(ty.clone(), Number::zero(kind))))
    }
    pub(crate) fn numeric_types_equal(&self, left: &Value, right: &Value) -> Result<Option<bool>> {
        if let Some(equal) = complex::equal(self,left,right)? { return Ok(Some(equal)); }
        if let Some(equal) = simd::equal(self, left, right)? { return Ok(Some(equal)); }
        Ok(match (read(self, left)?, read(self, right)?) {
            (None, None) => None,
            (Some(a), Some(b)) => Some(a.equal(b)),
            _ => Some(false),
        })
    }
    pub(crate) fn numeric_types_hash(&self, input: &Value) -> Result<Option<i32>> {
        if let Some(hash) = complex::hash(self,input)? { return Ok(Some(hash)); }
        if let Some(hash) = simd::hash(self, input)? { return Ok(Some(hash)); }
        Ok(read(self, input)?.map(Number::hash))
    }
    pub(crate) fn numeric_types_text(&mut self, input: &Value) -> Result<Option<String>> {
        if let Some(text) = complex::display(self,input)? { return Ok(Some(text)); }
        if let Some(text) = simd::display(self, input)? { return Ok(Some(text)); }
        let Some(number) = read(self, input)? else {
            return Ok(None);
        };
        charge(self, 1)?;
        text::format(number, "").map(Some)
    }
    pub(crate) fn numeric_types_static_target(
        &mut self,
        target: &CallTarget,
        constraint: &TypeHandle,
    ) -> Result<Option<CallTarget>> {
        if let Some(target) = conversions::static_target(self, target, constraint)? { return Ok(Some(target)); }
        if let Some(target) = complex::static_target(self,target,constraint)? { return Ok(Some(target)); }
        let CallTarget::External(e) = target else {
            return Ok(None);
        };
        if !constraint.is_builtin()
            || !constraint.generic_args.is_empty()
            || e.signature.has_this
            || !e.owner.is_builtin()
            || e.owner.generic_args.first() != Some(constraint)
        {
            return Ok(None);
        }
        if Kind::from_name(&self.base_type_name(constraint)?).is_some()
            && interface_kind(self, e)?.is_some()
        {
            Ok(Some(target.clone()))
        } else {
            Ok(None)
        }
    }
    pub(crate) fn numeric_types_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> Option<VmResult<Option<Value>>> {
        if !e.owner.is_builtin() {
            return None;
        }
        let owner = match self.base_type_name(&e.owner) {
            Ok(name) => name,
            Err(error) => return Some(Err(error.into())),
        };
        if let Some(result) = simd::call(self, e, args, &owner) { return Some(result); }
        if let Some(result) = conversions::call(self, e, args, &owner) { return Some(result); }
        if let Some(result) = complex::call(self,e,args,&owner) { return Some(result); }
        if let Some(result) = primitive_text::call(self, e, args, &owner) { return Some(result); }
        if owner == "System.Buffers.Binary.BinaryPrimitives" {
            return Some(binary_primitives::call(self, e, args));
        }
        if owner == "System.BitConverter"
            && matches!(
                e.name.as_str(),
                "HalfToInt16Bits" | "HalfToUInt16Bits" | "Int16BitsToHalf" | "UInt16BitsToHalf"
            )
        {
            return Some(operations::bit_converter(self, e, args));
        }
        let kind = Kind::from_name(&owner)
            .or_else(|| interface_kind(self, e).ok().flatten())
            .or_else(|| {
                if e.signature.has_this
                    && matches!(
                        e.name.as_str(),
                        "ToString"
                            | "GetHashCode"
                            | "Equals"
                            | "CompareTo"
                            | "TryFormat"
                            | "GetByteCount"
                            | "GetShortestBitLength"
                            | "TryWriteBigEndian"
                            | "TryWriteLittleEndian"
                            | "WriteBigEndian"
                            | "WriteLittleEndian"
                            | "GetExponentByteCount"
                            | "GetExponentShortestBitLength"
                            | "GetSignificandByteCount"
                            | "GetSignificandBitLength"
                            | "TryWriteExponentBigEndian"
                            | "TryWriteExponentLittleEndian"
                            | "TryWriteSignificandBigEndian"
                            | "TryWriteSignificandLittleEndian"
                            | "WriteExponentBigEndian"
                            | "WriteExponentLittleEndian"
                            | "WriteSignificandBigEndian"
                            | "WriteSignificandLittleEndian"
                    )
                    && matches!(
                        owner.as_str(),
                        "System.Object"
                            | "System.ValueType"
                            | "System.IComparable"
                            | "System.IComparable`1"
                            | "System.IEquatable`1"
                            | "System.IFormattable"
                            | "System.ISpanFormattable"
                            | "System.IUtf8SpanFormattable"
                            | "System.Numerics.IBinaryInteger`1"
                            | "System.Numerics.IFloatingPoint`1"
                    )
                {
                    args.first()
                        .and_then(|value| read(self, value).ok().flatten())
                        .map(|n| n.kind)
                } else {
                    None
                }
            })?;
        Some((|| {
            let Some((parameters, result)) = shape(self, e, args)? else {
                return Err(unsupported(e));
            };
            if !catalog_match(self, e, kind, &parameters, &result)? {
                return Err(unsupported(e));
            }
            charge(self, 1)?;
            if let Some(result) = advanced_half::call(self, e, args, kind, &parameters, &result) {
                return result;
            }
            if let Some(result) = binary_io::call(self, e, args, kind, &parameters, &result) {
                return result;
            }
            if let Some(result) = text::call(self, e, args, kind, &parameters, &result) {
                return result;
            }
            operations::call(self, e, args, kind, &parameters, &result)
        })())
    }
}

/// Shared existing invariant scalar formatter for composite/interpolated text.
pub(crate) fn format_float(number: f64, single: bool, format: &str) -> Result<String> { simd::scalar_float_text_kind(number, single, format) }
