// SPDX-License-Identifier: MPL-2.0
using System;
using System.Runtime.CompilerServices;
using Sirenix.Serialization;
using Sirenix.Serialization.Utilities;

public class OdinProbe {
    public unsafe struct Inline {
        public fixed int Items[4];
    }
    public int Ordinary;
    [NonSerialized] public int Ignored;

    public static int Check() {
        int bits = 0;
        var field = typeof(OdinProbe).GetField("Ordinary");
        var ignored = typeof(OdinProbe).GetField("Ignored");
        if (typeof(Attribute).IsAssignableFrom(typeof(FixedBufferAttribute))) bits |= 1;
        if (UnitySerializationUtility.GuessIfUnityWillSerialize(field)) bits |= 2;
        if (!UnitySerializationUtility.GuessIfUnityWillSerialize(ignored)) bits |= 4;
        if (typeof(FixedBufferAttribute).BaseType != typeof(Attribute)) return -1;
        if (!typeof(Inline).GetField("Items").IsDefined(typeof(FixedBufferAttribute), false)) return -2;
        if (field.IsDefined(typeof(FixedBufferAttribute), false)) return -3;
        if (UnitySerializationUtility.OdinWillSerialize(field, false, SerializationPolicies.Unity)) return -4;
        return bits;
    }

    public static void Main() { Console.WriteLine(Check()); }
}
