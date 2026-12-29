// SPDX-License-Identifier: MPL-2.0
using UnityEngine;
using UnityEngine.Rendering;

// Compile against the original CoreModule corresponding to the test run.
public static class ReadbackCommands {
    static int calls;
    static int result;
    static void Done(AsyncGPUReadbackRequest r) {
        calls++;
        result = r.done && !r.hasError ? r.layerDataSize : -1;
    }
    public static int Calls() { return calls; }
    public static int Result() { return result; }
    public static void Record(CommandBuffer cb, ComputeBuffer src) {
        cb.RequestAsyncReadback(src, 4, 4, Done);
    }
    public static void Immediate(ComputeBuffer src) {
        AsyncGPUReadback.Request(src, Done);
    }
}
