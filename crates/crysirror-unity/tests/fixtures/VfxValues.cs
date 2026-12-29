// SPDX-License-Identifier: MPL-2.0
using UnityEngine;
#if VFX_EXPERIMENTAL
using UnityEngine.Experimental.VFX;
#else
using UnityEngine.VFX;
#endif
public static class VfxValues {
    public static int Run(VisualEffect a, VisualEffect b, VisualEffectAsset asset,Texture t,Mesh s,Texture t2,Mesh s2) {
        a.visualEffectAsset=asset;
        b.visualEffectAsset=asset;
        a.startSeed=0xfeedabcd;
        a.resetSeedOnPlay=false;
        if (a.startSeed!=0xfeedabcd||a.resetSeedOnPlay||!object.ReferenceEquals(a.visualEffectAsset,asset)) return 1;
        if (!a.HasFloat("spawnCount") || !a.HasVector2("uv") || !a.HasVector3("position") ||
            !a.HasVector4("tint") || !a.HasMatrix4x4("matrix") || !a.HasInt("index") ||
            !a.HasBool("flag") || !a.HasUInt("mask") || a.HasUInt("index") || a.HasFloat("unknown")) return 2;
#if !VFX_EXPERIMENTAL
        if(a.initialEventName!="Boot") return 8;
        a.initialEventName="Go";
        if(a.initialEventID!=Shader.PropertyToID("Go")) return 9;
        a.initialEventID=Shader.PropertyToID("End");
        if(a.initialEventName!="End" || b.initialEventName!="Boot") return 10;
#endif
        if(a.GetMatrix4x4("matrix").m13!=7 || a.GetMatrix4x4("matrix").m31!=13)return 22;
        var m=new Matrix4x4(); m.m02=3; m.m31=-8;
        a.SetFloat("spawnCount",10.5f);
        a.SetVector2("uv",new Vector2(1,2)); a.SetVector3("position",new Vector3(1,2,3));
        a.SetVector4("tint",new Vector4(1,2,3,4));a.SetMatrix4x4("matrix",m);
        a.SetInt("index",-3);a.SetBool("flag",true);a.SetUInt("mask",0xffffff01);
        if (a.GetFloat("spawnCount")!=10.5f || a.GetVector2("uv").y!=2 || a.GetVector3("position").z!=3 ||
            a.GetVector4("tint").w!=4 || a.GetMatrix4x4("matrix").m31!=-8 || a.GetInt("index")!=-3 ||
            !a.GetBool("flag") || a.GetUInt("mask")!=0xffffff01 || b.GetFloat("spawnCount")!=5) return 3;
        a.ResetOverride("spawnCount");
        if(a.GetFloat("spawnCount")!=5 || a.GetInt("index")!=-3) return 4;
        var ev=a.CreateVFXEventAttribute();
        if (!ev.HasFloat("spawnCount") || !ev.HasVector2("uv") || !ev.HasVector3("position") ||
            !ev.HasVector4("tint") || !ev.HasMatrix4x4("matrix") || !ev.HasInt("index") ||
            !ev.HasBool("flag") || !ev.HasUint("mask") || ev.HasUint("index") ||
            ev.HasFloat("unknown") || ev.GetFloat("spawnCount")!=2.25f) return 5;
        ev.SetFloat("spawnCount",6.75f);ev.SetBool("flag",true);ev.SetInt("index",-12);ev.SetUint("mask",0xc0000001);
        ev.SetVector2("uv",new Vector2(3,4));ev.SetVector3("position",new Vector3(4,5,6));
        ev.SetVector4("tint",new Vector4(2,3,4,5));ev.SetMatrix4x4("matrix",m);
        var copy=new VFXEventAttribute(ev);
        ev.SetFloat("spawnCount",1);
        if (copy.GetFloat("spawnCount")!=6.75f || !copy.GetBool("flag") || copy.GetInt("index")!=-12 ||
            copy.GetUint("mask")!=0xc0000001 || copy.GetVector2("uv").y!=4 || copy.GetVector3("position").x!=4 ||
            copy.GetVector4("tint").w!=5 || copy.GetMatrix4x4("matrix").m02!=3) return 6;
        copy.CopyValuesFrom(ev);
        if (copy.GetFloat("spawnCount")!=1) return 7;
        if(!a.HasTexture("map")||!a.HasMesh("shape")||a.HasMesh("map")||a.HasTexture("shape"))return 11;
        if(!object.ReferenceEquals(a.GetTexture("map"),t)||!object.ReferenceEquals(a.GetMesh("shape"),s))return 12;
        a.SetTexture("map",t2);a.SetMesh("shape",s2);
        if(!object.ReferenceEquals(a.GetTexture("map"),t2)||!object.ReferenceEquals(a.GetMesh("shape"),s2))return 13;
        if((int)a.GetTextureDimension("map")!=2)return 14;
#if !VFX_EXPERIMENTAL
        if((int)asset.GetTextureDimension("map")!=2)return 14;
#endif
        a.ResetOverride("map");a.ResetOverride("shape");
        if(!object.ReferenceEquals(a.GetTexture("map"),t)||!object.ReferenceEquals(a.GetMesh("shape"),s))return 15;
        if(!a.HasGradient("ramp")||!a.HasAnimationCurve("speed"))return 16;
        var curve=AnimationCurve.Linear(0,1,1,5);
        a.SetAnimationCurve("speed",curve);
        curve.AddKey(2,7);
        var c=a.GetAnimationCurve("speed");
        if(c.length!=2 || c.Evaluate(.5f)!=3)return 17;
        var ramp=new Gradient();
        ramp.SetKeys(new[]{new GradientColorKey(Color.black,0),new GradientColorKey(Color.red,1)},
            new[]{new GradientAlphaKey(0,0),new GradientAlphaKey(1,1)});
        a.SetGradient("ramp",ramp);
        var color=a.GetGradient("ramp").Evaluate(.5f);
        if(color.r<.49f||color.r>.51f||color.b!=0||color.a<.49f||color.a>.51f)return 18;
#if !VFX_EXPERIMENTAL
        var events=new System.Collections.Generic.List<string>();
        events.Add("stale");
        asset.GetEvents(events);
        if(events.Count!=2 || events[0]!="Fire" || events[1]!="Stop") return 19;
        var props=new System.Collections.Generic.List<VFXExposedProperty>();
        asset.GetExposedProperties(props);
        if(props.Count!=12 || props[0].name!="spawnCount" || props[0].type!=typeof(float)
          || props[2].type!=typeof(Vector3) || props[6].type!=typeof(Matrix4x4)
          || props[9].type!=typeof(Mesh) || props[11].type!=typeof(AnimationCurve))return 20;
#endif
        if(VFXManager.GetComponents().Length!=2)return 21;
        ev.Dispose();
        copy.Dispose();
        return 0;
    }
}

public sealed class CallbackProbe : VFXSpawnerCallbacks {
    static VFXSpawnerState expired;
    static VFXExpressionValues expiredValues;
    static int plays,updates,stops,failure;
    static float lastTime,lastDelta,atPlay;
    public override void OnPlay(VFXSpawnerState state,VFXExpressionValues values,VisualEffect component){
        plays++;
        expired=state;
        expiredValues=values;
#if VFX_EXPERIMENTAL
        if(!state.playing)failure=31;
#else
        if(!state.playing || !state.newLoop)failure=31;
#endif
        atPlay=state.vfxEventAttribute.GetFloat("spawnCount");
        state.vfxEventAttribute.SetInt("index",67);
#if !VFX_EXPERIMENTAL
        state.loopIndex=3;
        state.loopCount=5;
        state.loopDuration=100;
        state.delayBeforeLoop=.25f;
        state.delayAfterLoop=.5f;
#endif
        state.totalTime=0;
        state.deltaTime=.125f;
        state.spawnCount=9;
        if(state.spawnCount!=9 || state.deltaTime!=.125f || state.totalTime!=0)failure=32;
        if(values.GetFloat("rate")!=8.5f || !values.GetBool("flag") ||
           values.GetUInt("mask")!=0xffffff01 || values.GetInt("index")!=-3)failure=33;
        if(values.GetVector2("uv").y!=2 || values.GetVector3("position").z!=3 ||
           values.GetVector4("tint").w!=4 || values.GetMatrix4x4("matrix").m31!=-8)failure=34;
        if(!object.ReferenceEquals(values.GetTexture("map"),component.GetTexture("map")) ||
           !object.ReferenceEquals(values.GetMesh("shape"),component.GetMesh("shape")))failure=35;
        if(values.GetAnimationCurve("speed").Evaluate(.5f)!=3 ||
           values.GetGradient("ramp").Evaluate(1).r!=1)failure=36;
    }
    public override void OnUpdate(VFXSpawnerState state,VFXExpressionValues values,VisualEffect component){
#if !VFX_EXPERIMENTAL
        if(state.newLoop!=(state.totalTime==state.deltaTime))failure=37;
        if(state.loopIndex!=3 || state.loopCount!=5 || state.loopDuration!=100 ||
           state.delayBeforeLoop!=.25f || state.delayAfterLoop!=.5f)failure=38;
#endif
        if(state.vfxEventAttribute.GetInt("index")!=67)failure=39;
        state.spawnCount+=values.GetFloat("rate")*state.deltaTime;
        lastTime=state.totalTime;
        lastDelta=state.deltaTime;
        updates++;
    }
    public override void OnStop(VFXSpawnerState state,VFXExpressionValues values,VisualEffect component){
        state.playing=false;
#if VFX_EXPERIMENTAL
        if(state.playing)failure=40;
#else
        if(state.loopState!=VFXSpawnerLoopState.Finished)failure=40;
#endif
        stops++;
    }
    public static int Begin(VisualEffect a) {
        a.SetFloat("spawnCount",8.5f);
#if !VFX_EXPERIMENTAL
        a.initialEventName="Boot";
#endif
        VFXManager.fixedTimeStep=.125f;
        VFXManager.maxDeltaTime=.25f;
        if(VFXManager.fixedTimeStep!=.125f || VFXManager.maxDeltaTime!=.25f)return 41;
        a.pause=true;
        var e=a.CreateVFXEventAttribute();
        e.SetFloat("spawnCount",7.25f);
#if VFX_EXPERIMENTAL
        a.Play(e);
#else
        a.SendEvent("Fire",e);
#endif
        e.SetFloat("spawnCount",999);
        e.Dispose();
        a.Simulate(.25f,2);
        if(failure!=0)return failure;
        if(atPlay!=7.25f || plays!=1 || updates!=2 || lastTime!=.5f)return 42;
        a.AdvanceOneFrame();
        if(updates!=3 || lastDelta!=.125f || lastTime!=.625f)return 43;
#if VFX_EXPERIMENTAL
        a.Stop();
#else
        a.SendEvent("Stop");
#endif
        a.Simulate(.25f,1);
        if(stops!=1 || updates!=3)return 44;
#if VFX_EXPERIMENTAL
        a.Reinit();
        a.Play();
#else
        a.initialEventName="Fire";
        a.Reinit();
#endif
        a.Simulate(.125f,1);
        if(plays!=2 || atPlay!=2.25f || updates!=4 || lastTime!=.125f)return 45;
        a.playRate=.5f;
        return failure;
    }
    public static int Resume(VisualEffect a) {
        if(updates!=4 || !a.pause || a.playRate!=.5f)return 46;
        a.pause=false;
        return 0;
    }
    public static int Check() {
        if(updates!=5 || lastTime!=.25f || lastDelta!=.125f)return 47;
        return failure;
    }
#if VFX_2023_2
    public static int Warmup(VisualEffect a) {
        a.pause=true;
        a.Reinit(false);
        a.Simulate(.125f,1);
        if(plays!=2 || updates!=5 || a.time!=.125f)return 48;
        a.Reinit(true);
        a.Simulate(.125f,1);
        if(plays!=3 || updates!=8 || a.time!=.25f || lastTime!=.25f)return 49;
        a.Simulate(.125f,1);
        if(updates!=9 || a.time!=.375f || lastTime!=.375f)return 50;
        return failure;
    }
#endif
    public static float StaleState(){return expired.spawnCount;}
    public static float StaleValues(){return expiredValues.GetFloat("rate");}
}
