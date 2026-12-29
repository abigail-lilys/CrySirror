// SPDX-License-Identifier: MPL-2.0
// Compile against the version's own UnityEngine.CoreModule.dll.
// Define SNAPSHOT_2019_1 only with the nondevelopment Windows Mono build.
using System;
#if LEGACY_TYPE
using P = UnityEngine.Profiler;
#else
using P = UnityEngine.Profiling.Profiler;
#endif
#if SNAPSHOT_2019_1
using UnityEngine.Profiling.Memory.Experimental;
#endif

public static class ProfilerMemory
{
    static byte[] retained;
    public static void Allocate() { retained = new byte[131072]; retained[0] = 42; }
    public static void Release() { retained = null; }
#if LEGACY_SIZES
    public static long UsedHeap() { return P.usedHeapSize; }
#if HAS_MONO
    public static long Used() { return P.GetMonoUsedSize(); }
    public static long Heap() { return P.GetMonoHeapSize(); }
#endif
#if HAS_TOTALS
    public static long Allocated() { return P.GetTotalAllocatedMemory(); }
    public static long Reserved() { return P.GetTotalReservedMemory(); }
    public static long Unused() { return P.GetTotalUnusedReservedMemory(); }
#endif
#else
    public static long Used() { return P.GetMonoUsedSizeLong(); }
    public static long Heap() { return P.GetMonoHeapSizeLong(); }
    public static long Allocated() { return P.GetTotalAllocatedMemoryLong(); }
    public static long Reserved() { return P.GetTotalReservedMemoryLong(); }
    public static long Unused() { return P.GetTotalUnusedReservedMemoryLong(); }
    public static long UsedHeap() { return P.usedHeapSizeLong; }
#if HAS_SHORT_HEAP
    public static long ShortHeap() { return P.usedHeapSize; }
#endif
#endif
#if FRAGMENTATION
    public static long Fragmentation() {
        var bins = new Unity.Collections.NativeArray<int>(32, Unity.Collections.Allocator.Persistent);
        var pair = new Unity.Collections.NativeArray<int>(2, Unity.Collections.Allocator.Persistent);
        try {
            for (int i = 0; i < bins.Length; ++i) bins[i] = -1;
            pair[0] = pair[1] = -1;
            P.GetTotalFragmentationInfo(bins); // warm the managed wrapper
            long total = P.GetTotalFragmentationInfo(bins);
            long sum = 0;
            for (int i = 0; i < bins.Length; ++i) {
                if (bins[i] < 0) return -1;
                sum += bins[i];
            }
            if (sum != total || total < 1) return -2;
            if (P.GetTotalFragmentationInfo(pair) != total) return -3;
            if (pair[0] != bins[0] || pair[1] != total - bins[0]) return -4;
            return total;
        } finally {
            pair.Dispose();
            bins.Dispose();
        }
    }
#endif
#if SNAPSHOT_2019_1
    static int first, second;
    static void First(string path, bool ok) { first += ok ? 10 : 1; }
    static void Second(string path, bool ok) { second += !ok && path == "b.snap" ? 1 : 10; }
    public static int Duplicate() {
        MemoryProfiler.TakeSnapshot("a.snap", First, CaptureFlags.ManagedObjects);
        MemoryProfiler.TakeSnapshot("b.snap", Second, CaptureFlags.NativeObjects);
        return first * 100 + second;
    }
#endif
}
