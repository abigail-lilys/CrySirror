// SPDX-License-Identifier: MPL-2.0
.assembly extern mscorlib {
    .publickeytoken = (B7 7A 5C 56 19 34 E0 89)
    .ver 4:0:0:0
}
.assembly HostFloat {}
.module HostFloat.dll

.class public auto ansi Probe extends [mscorlib]System.Object {
    .method public static void Check(float32, float64, float32&) cil managed internalcall {}
    .method public static float32 Run(float64 a, float32 b) cil managed {
        .maxstack 3
        .locals init (float32 result)
        ldarg.0
        ldarg.1
        ldloca.s 0
        call void Probe::Check(float32, float64, float32&)
        ldloc.0
        ret
    }
}
