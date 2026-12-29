// SPDX-License-Identifier: MPL-2.0
// Compile against the target player's HierarchyCoreModule. Only 2023.2
// needs -define:LEGACY. The hierarchy, commands and callbacks are Unity's.
using Unity.Hierarchy;

public sealed class HierarchyNodeTypeProbe : HierarchyNodeTypeHandlerBase
{
    public int Initialized;
    public int Disposed;
    public int Created;

#if LEGACY
    public HierarchyNodeTypeProbe(Hierarchy hierarchy) : base(hierarchy) { ++Created; }
    static int Internal_GetNodeType() { return 37; }
    protected override bool ChangesPending() { return Created > 1; }
    protected override bool IntegrateChanges(HierarchyCommandList commands) { return ChangesPending(); }
#else
    public HierarchyNodeTypeProbe() { ++Created; }
    static int GetStaticNodeType() { return 37; }
    protected override void Initialize() { ++Initialized; }
    public HierarchyCommandList GetCommands() { return CommandList; }
#endif
    public override string GetNodeTypeName() { return "枝"; }
    protected override void Dispose(bool disposing) { if (disposing) ++Disposed; }
}
