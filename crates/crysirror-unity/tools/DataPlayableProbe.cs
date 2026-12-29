// SPDX-License-Identifier: MPL-2.0
// PlayableSystems has an internal delegate type. Create the contravariant
// method from the player-provided System.Type and only use public interfaces.
using System;
using System.Collections;

public sealed class DataPlayableProbe
{
    public int calls, count;
    public Delegate Listener(Type delegateType)
    {
        return Delegate.CreateDelegate(delegateType, this, GetType().GetMethod(nameof(OnStage)));
    }
    public void OnStage(object outputs)
    {
        calls++;
        count = 0;
        foreach (object output in (IEnumerable)outputs)
        {
            if (output != null)
                count++;
        }
    }
}
