// SPDX-License-Identifier: MPL-2.0
// Compile against each original Unity 6000.5–7 player module set.
using UnityEngine;

public sealed class AnimationInfoProbe : MonoBehaviour
{
    public int calls, number;
    public float amount, time;
    public bool legacy, animator;
    public string function, text;
    public UnityEngine.Object target, victim;
    public AnimationState sender;

    // AnimationEventInfo is byref-like. Copy its properties, never retain
    // the struct itself or box it.
    public void Receive(AnimationEventInfo info)
    {
        calls++;
        function = info.functionName;
        text = info.stringParameter;
        time = info.time;
        amount = info.floatParameter;
        number = info.intParameter;
        target = info.objectReferenceParameter;
        sender = info.animationState;
        legacy = info.isFiredByLegacy;
        animator = info.isFiredByAnimator;
    }

    public void Reject(AnimationEventInfo info)
    {
        Receive(info);
        throw new System.InvalidOperationException("event rejected");
    }

    public void RemoveNext(AnimationEventInfo info)
    {
        Receive(info);
        UnityEngine.Object.DestroyImmediate(victim);
    }
}
