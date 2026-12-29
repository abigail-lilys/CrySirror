// SPDX-License-Identifier: MPL-2.0
// The experimental navigation query without a baked mesh: every call answers
// and none finds a polygon.
#pragma warning disable 0618
using System;
using Unity.Collections;
using UnityEngine;
using UnityEngine.AI;
using UnityEngine.Experimental.AI;

public static class Probe {
    static void Check(bool ok, string what) {
        if (!ok) throw new Exception(what);
    }

    public static int Run() {
        var query = new NavMeshQuery(NavMeshWorld.GetDefaultWorld(), Allocator.Persistent, 16);
        var from = query.MapLocation(Vector3.zero, Vector3.one, 0);
        var to = query.MapLocation(Vector3.right, Vector3.one, 0);
        Check(!query.IsValid(from) && from.polygon.IsNull(), "location without a mesh");
        Check(!query.IsValid(to.polygon), "polygon without a mesh");
        Check((query.BeginFindPath(from, to) & PathQueryStatus.Failure) != 0, "path without a mesh");
        int done, count;
        Check((query.UpdateFindPath(8, out done) & PathQueryStatus.Failure) != 0, "path update");
        Check((query.EndFindPath(out count) & PathQueryStatus.Failure) != 0 && count == 0, "path end");
        query.Dispose();
        return 1;
    }
}
