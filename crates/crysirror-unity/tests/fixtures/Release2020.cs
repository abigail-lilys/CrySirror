// SPDX-License-Identifier: MPL-2.0
using System;
using UnityEngine;
using UnityEngine.Experimental.Rendering;
using UnityEngine.Rendering;

public static class Probe {
    static void Check(bool ok, string what) {
        if (!ok) throw new Exception(what);
    }

#if R2020_1
    static void Buffers() {
        var buffer = new GraphicsBuffer(GraphicsBuffer.Target.Structured, 4, 4);
        buffer.SetData(new[] { 1, 2, 3, 4 });
        var read = new int[2];
        buffer.GetData(read, 0, 2, 2);
        Check(read[0] == 3 && read[1] == 4, "buffer data");
        Check(buffer.IsValid() && buffer.count == 4 && buffer.stride == 4, "buffer state");
#if R2021_2
        Check(buffer.target == GraphicsBuffer.Target.Structured, "buffer target");
#endif
        buffer.Release();
        Check(!buffer.IsValid(), "released buffer");
    }
#endif

    public static int Run() {
#if R2020_1
        if (SystemInfo.supportsComputeShaders) Buffers();
#endif

        Check(GraphicsFormatUtility.IsCompressedFormat(GraphicsFormat.RGBA_BC7_UNorm), "bc7");
        Check(SystemInfo.maxTextureSize >= 2048, "texture size");
#if R2021_2
        var a = GlobalKeyword.Create("_PROBE_A");
        Check(a.name == "_PROBE_A", "keyword name");
        Check(!Shader.IsKeywordEnabled(ref a), "keyword starts disabled");
        Shader.SetKeyword(ref a, true);
        Check(Shader.IsKeywordEnabled("_PROBE_A"), "keyword enabled by handle");
        bool found = false;
        foreach (var k in Shader.enabledGlobalKeywords) found |= k.name == "_PROBE_A";
        Check(found, "enabled keyword list");
        Shader.DisableKeyword("_PROBE_A");
        Check(!Shader.IsKeywordEnabled(ref a), "keyword disabled by name");
        Check(new ShaderKeyword("_PROBE_B").IsValid(), "legacy keyword handle");
        Check(GraphicsFormatUtility.GetDepthBits(GraphicsFormat.D32_SFloat_S8_UInt) == 32, "depth bits");
        Check(SystemInfo.maxGraphicsBufferSize > 1 << 20, "buffer limit");
#elif R2019_3
        Shader.EnableKeyword("_PROBE_A");
        Check(ShaderKeyword.GetGlobalKeywordName(new ShaderKeyword("_PROBE_A")) == "_PROBE_A", "keyword name");
#endif
        var block = new MaterialPropertyBlock();
#if R2021_1
        block.SetInteger("_Probe", 7);
        Check(block.HasInteger("_Probe") && block.GetInteger("_Probe") == 7, "block integer");
#endif
        block.SetFloat("_Other", 2);
        Check(block.GetFloat("_Other") == 2, "block float");
#if R2022_2
        Check(GraphicsFormatUtility.IsCrunchFormat(TextureFormat.DXT1Crunched), "crunch");
        Check(GraphicsFormatUtility.HasAlphaChannel(TextureFormat.RGBA32), "alpha");
        Check(GraphicsFormatUtility.ComputeMipChainSize(4, 4, GraphicsFormat.R8G8B8A8_UNorm) == 84, "mip chain");
#endif
        return 1;
    }
}
