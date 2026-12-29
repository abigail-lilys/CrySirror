// SPDX-License-Identifier: MPL-2.0
// Compile as Unity.Audio.Tests.dll (the 2019.1 test assembly named by
// InternalsVisibleTo) against Windows Mono 2019.1.15f1. No module edits.
using System;
using Unity.Collections;
using Unity.Experimental.Audio;

internal static class GraphHarness {
    public enum Gain { [ParameterRange(0, 2), ParameterDefault(1)] Volume }
    public enum Sources { Clip, [SampleProviderArray] Layers }
    public struct Meter { public int Sequence; }
    static int events, updates;
    static DSPNode expected;

    public struct Voice : IAudioJob<Gain, Sources> {
        public int sequence;
        public float scale;
        public void Init(ParameterData<Gain> parameters) { scale = parameters.GetFloat(Gain.Volume, 0); }
        public void Execute(ref ExecuteContext<Gain, Sources> ctx) {
            sequence++;
            var block = ctx.Outputs.GetSampleBuffer(0);
            var data = block.Buffer;
            if (ctx.SampleRate != 48000 || ctx.DSPBufferSize != 8 || block.Samples != 8 ||
                block.Channels != 2 || ctx.DSPClock != (ulong)(sequence - 1) * 8)
                throw new Exception("wrong kernel layout or clock");
            for (int i = 0; i < 8; i++) {
                float sample = ctx.Parameters.GetFloat(Gain.Volume, (uint)i) * scale;
                data[2*i] = sample;
                data[2*i+1] = -sample;
            }
            ctx.PostEvent(new Meter { Sequence = sequence });
        }
    }
    public struct Change : IAudioJobUpdate<Gain, Sources, Voice> {
        public float scale;
        public int observed;
        public void Update(ref Voice voice, ResourceContext ctx) {
            var temp = ctx.AllocateArray<int>(2);
            temp[1] = voice.sequence;
            observed = temp[1];
            ctx.FreeArray(ref temp);
            voice.scale = scale;
        }
    }
    static void OnEvent(DSPNode n, Meter m) {
        if (!expected.Equals(n) || m.Sequence != events+1) throw new Exception("node event");
        events++;
    }
    static void OnUpdate(DSPNodeUpdateRequest<Change, Gain, Sources, Voice> r) {
        if (r.HasError || !r.Done || !r.Node.Equals(expected) || r.UpdateJob.observed != 1)
            throw new Exception("request callback");
        updates++;
    }
    static void Check(DSPGraph graph, NativeArray<float> buffer, float gain) {
        graph.BeginMix();
        graph.ReadMix(buffer);
        for (int i=0; i<8; i++)
            if (buffer[2*i]!=gain || buffer[2*i+1]!=-gain) throw new Exception("unexpected stereo sample");
    }
    public static int Curves() {
        var graph = DSPGraph.Create(SoundFormat.Stereo, 2, 8, 48000);
        var root = graph.GetRootDSP();
        var block = graph.CreateCommandBlock();
        var node = block.CreateDSPNode<Gain, Sources, Voice>();
        block.AddOutletPort(node, 2, SoundFormat.Stereo);
        var link = block.Connect(node, 0, root, 0);
        block.UpdateAudioJob<Change, Gain, Sources, Voice>(new Change { scale = 1 }, node);
        block.SetFloat<Gain, Sources, Voice>(node, Gain.Volume, 0);
        block.AddFloatKey<Gain, Sources, Voice>(node, Gain.Volume, 4, 1);
        block.SustainFloat<Gain, Sources, Voice>(node, Gain.Volume, 10);
        block.AddAttenuationKey(link, 4, 0.5f);
        block.SustainAttenuation(link, 10);
        block.Complete();
        var output = new NativeArray<float>(16, Allocator.Persistent);
        graph.BeginMix();
        graph.ReadMix(output);
        for (int i=0; i<8; i++) {
            float volume = (i<4 ? i : 4) * 0.25f;
            float value = volume * (1.0f - 0.5f * volume);
            if (output[2*i] != value || output[2*i+1] != -value) throw new Exception("keyed gain");
        }
        Check(graph, output, 0.5f);
        block = graph.CreateCommandBlock();
        bool rejected = false;
        try { block.AddFloatKey<Gain, Sources, Voice>(node, Gain.Volume, 2, 1); }
        catch (ArgumentException) { rejected = true; }
        if (!rejected) throw new Exception("scheduled key in the past");
        rejected = false;
        try { block.ReleaseDSPNode(root); }
        catch (ArgumentException) { rejected = true; }
        if (!rejected) throw new Exception("root accepted as mutable");
        var other = DSPGraph.Create(SoundFormat.Stereo, 2, 8, 48000);
        rejected = false;
        try { block.Connect(node, 0, other.GetRootDSP(), 0); }
        catch (ArgumentException) { rejected = true; }
        if (!rejected) throw new Exception("foreign graph");
        other.Dispose();
        block.SetAttenuation(link, 0.25f, 0.75f, 0);
        block.Complete();
        graph.BeginMix();
        graph.ReadMix(output);
        if (output[0]!=0.25f || output[1]!=-0.75f) throw new Exception("per-channel attenuation");
        block = graph.CreateCommandBlock();
        block.ReleaseDSPNode(node);
        block.Complete();
        Check(graph,output,0);
        output.Dispose();
        int frames=(int)graph.GetDSPClock();
        graph.Dispose();
        return frames;
    }

    public struct Feed : IAudioJob<Gain, Sources> {
        public int sequence;
        public void Init(ParameterData<Gain> parameters) {}
        public void Execute(ref ExecuteContext<Gain,Sources> ctx) {
            var stereo = ctx.Outputs.GetSampleBuffer(0).Buffer;
            var source = ctx.Providers.GetSampleProvider(Sources.Clip);
            if (source.ChannelCount!=2 || source.SampleRate!=48000) throw new Exception("provider format");
            int expectedCount = sequence==0 ? 1 : 0;
            if (ctx.Providers.GetCount(Sources.Layers)!=expectedCount) throw new Exception("provider list");
            if (sequence==0 && ctx.Providers.GetSampleProvider(Sources.Layers).SampleRate!=24000)
                throw new Exception("inserted source");
            if (source.Read(new NativeSlice<float>(stereo)) != (sequence==0?8:0))
                throw new Exception("provider frame count");
            sequence++;
        }
    }

    public static int Providers() {
        var clip = UnityEngine.Experimental.Audio.AudioSampleProvider.Create(2,48000);
        var layer = UnityEngine.Experimental.Audio.AudioSampleProvider.Create(1,24000);
        var output = new NativeArray<float>(16, Allocator.Persistent);
        for (int i=0; i<8; i++) { output[2*i]=0.5f; output[2*i+1]=-0.5f; }
        if (clip.QueueSampleFrames(output)!=8) throw new Exception("provider queue");
        var graph = DSPGraph.Create(SoundFormat.Stereo, 2, 8, 48000);
        var block = graph.CreateCommandBlock();
        var node = block.CreateDSPNode<Gain,Sources,Feed>();
        block.AddOutletPort(node,2,SoundFormat.Stereo);
        block.Connect(node,0,graph.GetRootDSP(),0);
        block.SetSampleProvider<Gain,Sources,Feed>(clip,node,Sources.Clip,0);
        block.InsertSampleProvider<Gain,Sources,Feed>(layer,node,Sources.Layers,0);
        block.Complete();
        Check(graph,output,0.5f);
        if (clip.availableSampleFrameCount != 0) throw new Exception("queue not consumed");
        block=graph.CreateCommandBlock();
        block.RemoveSampleProvider<Gain,Sources,Feed>(node,Sources.Layers,0);
        block.Complete();
        Check(graph,output,0);
        Check(graph,output,0);
        block=graph.CreateCommandBlock();
        block.ReleaseDSPNode(node);
        block.Complete();
        Check(graph,output,0);
        int frames=(int)graph.GetDSPClock();
        graph.Dispose();
        if (!clip.valid || !layer.valid) throw new Exception("provider ownership");
        clip.Dispose();
        layer.Dispose();
        output.Dispose();
        return frames;
    }

    public static int Run() {
        events = updates = 0;
        var graph = DSPGraph.Create(SoundFormat.Stereo, 2, 8, 48000);
        var root = graph.GetRootDSP();
        var handler = graph.AddNodeEventHandler<Meter>(OnEvent);
        var block = graph.CreateCommandBlock();
        var node = block.CreateDSPNode<Gain, Sources, Voice>();
        expected = node;
        block.AddOutletPort(node, 2, SoundFormat.Stereo);
        block.AddInletPort(node, 2, SoundFormat.Stereo);
        var link = block.Connect(node, 0, root, 0);
        block.SetFloat<Gain, Sources, Voice>(node, Gain.Volume, 0.5f);
        block.SetAttenuation(link, 0.5f);
        block.UpdateAudioJob<Change, Gain, Sources, Voice>(new Change { scale = 1 }, node);
        block.Complete();
        var output = new NativeArray<float>(16, Allocator.Persistent);
        Check(graph, output, 0.25f);
        if (events != 0) throw new Exception("early event");
        graph.Update();
        block = graph.CreateCommandBlock();
        var request = block.CreateUpdateRequest<Change, Gain, Sources, Voice>(
            new Change { scale = 2 }, node, OnUpdate);
        if (request.Done || request.Fence.IsCompleted) throw new Exception("early request");
        block.Complete();
        Check(graph, output, 0.5f);
        graph.Update();
        if (events != 2 || updates != 1 || !request.Fence.IsCompleted) throw new Exception("update");
        request.Dispose();
        graph.RemoveNodeEventHandler(handler);
        block = graph.CreateCommandBlock();
        block.Disconnect(link);
        block.Complete();
        Check(graph, output, 0);
        block = graph.CreateCommandBlock();
        block.Connect(node, 0, root, 0);
        block.Disconnect(node, 0, root, 0);
        block.ReleaseDSPNode(node);
        block.Complete();
        Check(graph, output, 0);
        graph.Update();
        output.Dispose();
        int frames = (int)graph.GetDSPClock();
        graph.Dispose();
        return frames;
    }
}
