// SPDX-License-Identifier: MPL-2.0
// Compile with -unsafe -target:library against each matching CoreModule.
using System;
using Unity.Collections;
using Unity.Collections.LowLevel.Unsafe;
using UnityEngine;

public static class SpritePositions2019
{
    public static unsafe NativeArray<Vector3> View(IntPtr address, int count)
    {
        return NativeArrayUnsafeUtility.ConvertExistingDataToNativeArray<Vector3>(
            address.ToPointer(), count, Allocator.None);
    }
}
