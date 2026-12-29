// SPDX-License-Identifier: MPL-2.0
using System;
using UnityEngine;
using Unity.Hierarchy;

public sealed class HierarchyCallbackProbe : HierarchyNodeTypeHandlerBase
{
    public int Begins, Ends, CountBefore, CountAfter, Disposals, Lookups;
    public HierarchyNode Child;
    public EntityId Known;
    static int GetStaticNodeType() { return 47; }
    public void Enqueue() { CommandList.Add(Hierarchy.Root, out Child); }
    protected override void UpdateBegin() {
        ++Begins;
        CountBefore = Hierarchy.Count;
        if (Begins == 1) Enqueue();
    }
    protected override void UpdateEnd() {
        ++Ends;
        CountAfter = Hierarchy.Count;
    }
    protected override void Dispose(bool disposing) { if (disposing) ++Disposals; }
    public override HierarchyNode GetNodeFromEntityId(EntityId id) {
        ++Lookups;
        return id.Equals(Known) ? Child : default;
    }
    public override EntityId GetEntityIdFromNode(in HierarchyNode node) {
        ++Lookups;
        return node.Equals(Child) ? Known : default;
    }
    public override int GetNodesFromEntityIds(ReadOnlySpan<EntityId> ids, Span<HierarchyNode> nodes) {
        int missing = 0;
        for (int i = 0; i < ids.Length; ++i) {
            if (ids[i].Equals(Known)) nodes[i] = Child;
            else ++missing;
        }
        return missing;
    }
    public override int GetEntityIdsFromNodes(ReadOnlySpan<HierarchyNode> nodes, Span<EntityId> ids) {
        int missing = 0;
        for (int i = 0; i < nodes.Length; ++i) {
            if (nodes[i].Equals(Child)) ids[i] = Known;
            else ++missing;
        }
        return missing;
    }
    public int Batch() {
        EntityId[] ids = { Known, default };
        HierarchyNode[] nodes = { default, Child };
        int left = Hierarchy.GetNodesFromEntityIds(ids, nodes);
        if (left != 1 || !nodes[0].Equals(Child) || nodes[1].Equals(Child)) return -1;
        ids[0] = default;
        ids[1] = Known;
        left = Hierarchy.GetEntityIdsFromNodes(nodes, ids);
        if (left != 1 || !ids[0].Equals(Known) || ids[1].Equals(Known)) return -2;
        return left;
    }
}

public sealed class HierarchyViewProbe : HierarchyNodeTypeHandlerBase
{
    public int InitialFlags, Published;
    public HierarchyNode Child;
    public HierarchyViewModel LastView;
    static int GetStaticNodeType() { return 51; }
    public void Enqueue() { CommandList.Add(Hierarchy.Root, out Child); }
    public override HierarchyNodeFlags GetDefaultNodeFlags(in HierarchyNode node, HierarchyNodeFlags defaults) {
        ++InitialFlags;
        return defaults | (HierarchyNodeFlags)2;
    }
    protected override void ViewModelPostUpdate(HierarchyViewModel model) {
        ++Published;
        LastView = model;
    }
}
