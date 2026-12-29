// SPDX-License-Identifier: MPL-2.0
// Compile against the player modules under test. Define ENTITY where BindProperties
// exposes a separate EntityId stream.
using UnityEngine;
using UnityEngine.Animations;
using Unity.Collections;
using G = UnityEngine.Animations.GenericBindingUtility;

public class BoundSubject : MonoBehaviour
{
    public float alpha;
    public int sequence;
    public UnityEngine.Object other;
}

public static class GenericProperties
{
    public static int Exercise(GameObject root, BoundSubject s, AnimationClip clip)
    {
        GenericBinding a, i, o, active;
        if (!G.CreateGenericBinding(s, "alpha", root, false, out a)) return 1;
        if (!G.CreateGenericBinding(s, "sequence", root, false, out i)) return 2;
        if (!G.CreateGenericBinding(s, "other", root, true, out o)) return 3;
        if (!G.CreateGenericBinding(s.gameObject, "m_IsActive", root, false, out active)) return 4;
        if (a.isDiscrete || !i.isDiscrete || !o.isObjectReference || active.typeID != 1) return 5;
        GenericBinding unused;
        if (G.CreateGenericBinding(s, "missing", root, false, out unused)) return 16;
        if (G.CreateGenericBinding(s, "alpha", root, true, out unused)) return 17;
        if (G.CreateGenericBinding(root, "m_IsActive", s.gameObject, false, out unused)) return 18;
        var curves = G.GetCurveBindings(clip);
        if (curves.Length != 2 || curves[0].transformPathHash != a.transformPathHash ||
            curves[0].typeID != 4 || curves[1].customTypeID != 23 || !curves[1].isObjectReference) return 6;
        int seen = 0;
        foreach (var b in G.GetAnimatableBindings(s.gameObject, root))
        {
            if (b.transformPathHash != a.transformPathHash) continue;
            if (b.propertyNameHash == a.propertyNameHash && b.typeID == a.typeID) seen |= 1;
            if (b.propertyNameHash == i.propertyNameHash && b.isDiscrete) seen |= 2;
            if (b.propertyNameHash == o.propertyNameHash && b.isObjectReference) seen |= 4;
            if (b.propertyNameHash == active.propertyNameHash && b.typeID == active.typeID) seen |= 8;
        }
        if (seen != 15) return 100 + seen;
        var bindings = new NativeArray<GenericBinding>(3, Allocator.Temp);
        bindings[0] = a;
        bindings[1] = i;
        bindings[2] = o;
        NativeArray<BoundProperty> floats, ints;
#if ENTITY
        NativeArray<BoundProperty> ids;
        G.BindProperties(root, bindings, out floats, out ints, out ids, Allocator.Temp);
        if (ids.Length != 1 || ints.Length != 1) return 7;
#else
        G.BindProperties(root, bindings, out floats, out ints, Allocator.Temp);
        if (ints.Length != 2) return 7;
#endif
        // The six-argument player wrapper counts all non-object entries
        // toward float capacity, including discrete entries (IL_0038..0055).
#if ENTITY
        if (floats.Length != 2) return 8;
#else
        if (floats.Length != 1) return 8;
#endif
        var continuous = new NativeArray<BoundProperty>(1, Allocator.Temp);
        continuous[0] = floats[0];
        var index = new NativeArray<int>(1, Allocator.Temp);
        index[0] = 1;
        var single = new NativeArray<float>(1, Allocator.Temp);
        single[0] = 0.125f;
        G.SetValues(continuous, single);
        single[0] = -1f;
        G.GetValues(continuous, single);
        if (single[0] != 0.125f || s.alpha != 0.125f) return 9;
        var values = new NativeArray<float>(2, Allocator.Temp);
        values[0] = -2f;
        values[1] = 0.625f;
        G.SetValues(continuous, index, values);
        values[1] = 0;
        G.GetValues(continuous, index, values);
        if (values[0] != -2f || values[1] != 0.625f) return 10;
        var iv = new NativeArray<int>(ints.Length, Allocator.Temp);
        iv[0] = 0x7ffffff1;
#if !ENTITY
        iv[1] = root.GetInstanceID();
#endif
        G.SetValues(ints, iv);
        iv[0] = 0;
        G.GetValues(ints, iv);
        if (iv[0] != 0x7ffffff1 || s.sequence != iv[0]) return 11;
        var order = new NativeArray<int>(ints.Length, Allocator.Temp);
        var packed = new NativeArray<int>(ints.Length + 1, Allocator.Temp);
        order[0] = 1;
        packed[0] = -3;
        packed[1] = 0x7ffffff9;
#if !ENTITY
        if (iv[1] != root.GetInstanceID() || s.other != root) return 12;
        order[1] = 2;
        packed[2] = root.GetInstanceID();
#endif
        G.SetValues(ints, order, packed);
        packed[1] = 0;
        G.GetValues(ints, order, packed);
        if (packed[0] != -3 || packed[1] != 0x7ffffff9) return 13;
#if ENTITY
        var obj = new NativeArray<EntityId>(1, Allocator.Temp);
        obj[0] = s.GetEntityId();
        G.SetValues(ids, obj);
        obj[0] = default(EntityId);
        G.GetValues(ids, obj);
        if (obj[0] != s.GetEntityId() || s.other != s) return 14;
        var refs = new NativeArray<EntityId>(2, Allocator.Temp);
        refs[0] = s.GetEntityId();
        refs[1] = root.GetEntityId();
        G.SetValues(ids, index, refs);
        refs[1] = default(EntityId);
        G.GetValues(ids, index, refs);
        if (refs[0] != s.GetEntityId() || refs[1] != root.GetEntityId()) return 15;
        G.UnbindProperties(ids);
        refs.Dispose();
        obj.Dispose();
        ids.Dispose();
#endif
        G.UnbindProperties(floats);
        G.UnbindProperties(ints);
        continuous.Dispose();
        floats.Dispose();
        ints.Dispose();
        packed.Dispose();
        order.Dispose();
        iv.Dispose();
        values.Dispose();
        single.Dispose();
        index.Dispose();
        bindings.Dispose();
        return 0;
    }
}
