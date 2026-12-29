.assembly extern mscorlib {
    .publickeytoken = (B7 7A 5C 56 19 34 E0 89)
    .ver 4:0:0:0
}
.assembly TypedObject {}
.module TypedObject.exe

.class public sequential ansi sealed Pair extends [mscorlib]System.ValueType {
    .field public int32 X
    .field public int32 Y
}

.class public sequential ansi sealed Record extends [mscorlib]System.ValueType {
    .field public int32 Prefix
    .field public int32 First
    .field public int32 Second
    .field public int32 Suffix
}

.class public auto ansi Probe extends [mscorlib]System.Object {
    .method public static void* Ptr(int32& src) cil managed {
        ldarg.0
        ret
    }
    .method public static valuetype Pair Read(void* p) cil managed {
        ldarg.0
        ldobj Pair
        ret
    }
    .method public static void Write(void* p, valuetype Pair v) cil managed {
        ldarg.0
        ldarg.1
        stobj Pair
        ret
    }
    .method public static int32 RoundTrip() cil managed {
        .locals init (valuetype Record r, valuetype Pair pair)
        ldloca.s r
        ldc.i4.6
        stfld int32 Record::Prefix
        ldloca.s r
        ldc.i4.3
        stfld int32 Record::First
        ldloca.s r
        ldc.i4.5
        stfld int32 Record::Second
        ldloca.s r
        ldc.i4.7
        stfld int32 Record::Suffix
        ldloca.s r
        ldflda int32 Record::First
        call void* Probe::Ptr(int32&)
        call valuetype Pair Probe::Read(void*)
        stloc.1
        ldloca.s pair
        dup
        ldfld int32 Pair::Y
        ldc.i4.4
        add
        stfld int32 Pair::Y
        ldloca.s r
        ldflda int32 Record::First
        call void* Probe::Ptr(int32&)
        ldloc.1
        call void Probe::Write(void*, valuetype Pair)
        ldloc.0
        ldfld int32 Record::Prefix
        ldc.i4.s 10
        mul
        ldloc.0
        ldfld int32 Record::First
        add
        ldc.i4.s 10
        mul
        ldloc.0
        ldfld int32 Record::Second
        add
        ldc.i4.s 10
        mul
        ldloc.0
        ldfld int32 Record::Suffix
        add
        ret
    }
    // CLR bounds checks only. The Mono comparison entry point never
    // invokes these two methods.
    .method public static void ShortRead() cil managed {
        .locals init (valuetype Record r)
        ldloca.s r
        ldflda int32 Record::Suffix
        call void* Probe::Ptr(int32&)
        call valuetype Pair Probe::Read(void*)
        pop
        ret
    }
    .method public static void ShortWrite() cil managed {
        .locals init (valuetype Record r, valuetype Pair pair)
        ldloca.s r
        ldflda int32 Record::Suffix
        call void* Probe::Ptr(int32&)
        ldloc.1
        call void Probe::Write(void*, valuetype Pair)
        ret
    }
    .method public static void Main() cil managed {
        .entrypoint
        call int32 Probe::RoundTrip()
        call void [mscorlib]System.Console::WriteLine(int32)
        ret
    }
}
