// SPDX-License-Identifier: MPL-2.0
// Compile against each tested player's own Core, Physics and ParticleSystem modules.
using System.Collections.Generic;
using UnityEngine;

public sealed class ParticleContacts : MonoBehaviour
{
    static int callbacks;
    static GameObject first;
    static GameObject second;

    void OnParticleCollision(GameObject other)
    {
        if (callbacks++ == 0) first = other;
        else second = other;
    }

    public static int Check(ParticleSystem system, GameObject target, Collider collider)
    {
        var rows = new List<ParticleCollisionEvent>();
        if (system.GetSafeCollisionEventSize() < 2) return 1;
        if (system.GetCollisionEvents(target, rows) != 2 || rows.Count != 2) return 2;
        var hit = rows[0];
        if (hit.intersection.y < 0.499f || hit.intersection.y > 0.501f) return 3;
        if (hit.normal.y < 0.99f || hit.velocity.y != -60f) return 4;
        if (!object.ReferenceEquals(hit.colliderComponent, collider)) return 5;
        if (system.GetCollisionEvents(system.gameObject, rows) != 0 || rows.Count != 0) return 6;
        if (callbacks != 2 || !object.ReferenceEquals(first, target) ||
            !object.ReferenceEquals(second, system.gameObject)) return 7;
#pragma warning disable 618
        var single = new ParticleCollisionEvent[1];
        if (system.GetCollisionEvents(target, single) != 1 || single[0].velocity.y != -60f) return 8;
#pragma warning restore 618
        return 0;
    }

    public static int After(ParticleSystem system, GameObject target)
    {
        var rows = new List<ParticleCollisionEvent>();
        rows.Add(new ParticleCollisionEvent());
        return system.GetCollisionEvents(target, rows) + rows.Count + callbacks;
    }
}
