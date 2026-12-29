// SPDX-License-Identifier: MPL-2.0
// Reference Physics2DModule in 6000.3/4, PhysicsCore2DModule from 6000.5 (CORE2D).
// From 6000.6 define WIND_INPUT.
// From 6000.7 define COUNTS and also reference UnityEngine.ManagedKernelModule.
using UnityEngine;
#if CORE2D
using Unity.U2D.Physics;
#else
using UnityEngine.LowLevelPhysics2D;
#endif

public static class PhysicsCoreBodies {
    static bool Near(float a, float b) { return Mathf.Abs(a - b) < 0.0002f; }
    static bool Near(Vector2 a, float x, float y) { return Near(a.x, x) && Near(a.y, y); }
    public static UnityEngine.Object ProjectSettings(int variant) {
#if CORE2D
        var cfg = ScriptableObject.CreateInstance<PhysicsCoreSettings2D>();
        cfg.usePhysicsLayers = true;
        cfg.contactFilterMode = PhysicsShape.ContactFilterMode.Either;
        cfg.contactFilterGroupMode = (PhysicsShape.ContactFilterGroupMode)1;
        cfg.renderingMode = (PhysicsWorld.RenderingMode)variant;
        cfg.alwaysDrawWorlds = true;
        cfg.disableSimulation = variant == 2;
#if COUNTS
        cfg.sceneLoadMode = PhysicsWorld.SceneLoadMode.Manual;
#endif
#else
        var cfg = ScriptableObject.CreateInstance<PhysicsLowLevelSettings2D>();
        cfg.useFullLayers = true;
        cfg.bypassLowLevel = variant == 2;
        cfg.drawInBuild = variant == 2;
#endif
        var names = new string[64];
        names[0] = "Default";
        names[42] = "Wind Zone";
        var layers = cfg.physicsLayerNames;
        layers.GetType().GetField("m_Names", System.Reflection.BindingFlags.NonPublic |
            System.Reflection.BindingFlags.Instance).SetValue(layers,names);
        ((ISerializationCallbackReceiver)layers).OnAfterDeserialize();
        var world = cfg.physicsWorldDefinition;
        world.maximumLinearSpeed = 123;
        world.contactFrequency = 9;
        world.contactDamping = 0.25f;
        world.contactSpeed = 1.5f;
#if COUNTS
        world.bounceIterations = 5;
        world.bouncePropagation = true;
#endif
        world.gravity = new Vector2(1,-5);
        cfg.physicsWorldDefinition = world;
        var body = cfg.physicsBodyDefinition;
        body.gravityScale = 3.5f;
        cfg.physicsBodyDefinition = body;
        var shape = cfg.physicsShapeDefinition;
        shape.density = 4;
        cfg.physicsShapeDefinition = shape;
        var chain = cfg.physicsChainDefinition;
        chain.isLoop = false;
        cfg.physicsChainDefinition = chain;
#if CORE2D
        var joint = cfg.physicsDistanceJointDefinition;
        joint.springFrequency = 37;
        cfg.physicsDistanceJointDefinition = joint;
#endif
        cfg.concurrentSimulations = 3;
        cfg.lengthUnitsPerMeter = 2.5f;
        return cfg;
    }

    static PhysicsWorld projectWorld;
    static PhysicsBody projectBody;
    public static int ProjectChecks(int variant) {
        bool custom = variant!=0;
        var basic = new PhysicsWorldDefinition(false);
        if (!Near(basic.gravity,0,-9.81f) || basic.simulationSubSteps!=4 ||
            !Near(basic.maximumLinearSpeed,custom ? 1000 : 400) ||
            !Near(basic.contactFrequency,30) || !Near(basic.contactDamping,10) ||
            !Near(basic.contactSpeed,custom ? 7.5f : 3) ||
            !Near(basic.contactRecycleDistance,custom ? 0.125f : 0.05f)) return 645;
        if (!Near(basic.drawColors.transformAxisX.g,1) || !Near(basic.drawColors.bodyStatic.b,144f/255f)) return 646;
        var active = PhysicsWorldDefinition.defaultDefinition;
        if (!Near(active.maximumLinearSpeed,custom ? 123 : 400) ||
            !Near(active.gravity,custom ? 1 : 0,custom ? -5 : -9.81f)) return 647;
        if (custom) {
            if (!Near(PhysicsBodyDefinition.defaultDefinition.gravityScale,3.5f) ||
                !Near(new PhysicsBodyDefinition(false).gravityScale,1)) return 648;
            if (!Near(PhysicsShapeDefinition.defaultDefinition.density,4) ||
                !Near(new PhysicsShapeDefinition(false).density,1)) return 649;
            if (PhysicsChainDefinition.defaultDefinition.isLoop || !new PhysicsChainDefinition(false).isLoop) return 650;
#if CORE2D
            if (!Near(PhysicsDistanceJointDefinition.defaultDefinition.springFrequency,37) ||
                Near(new PhysicsDistanceJointDefinition(false).springFrequency,37)) return 651;
#endif
        }
        if (!Near(PhysicsWorld.lengthUnitsPerMeter,custom ? 2.5f : 1f) ||
            PhysicsWorld.concurrentSimulations!=(custom ? 3 : 2)) return 630;
        // Compare with binary32 results, including the intermediate rounding
        // of 2.5f * 0.005f before multiplying the speculative distance by 4.
        if (PhysicsWorld.hugeWorldExtent != (custom ? 250000f : 100000f)) return 665;
        if (PhysicsWorld.linearSlop != (custom ? 0.01249999925494194f : 0.005f)) return 662;
        if (PhysicsWorld.speculativeContactDistance != (custom ? 0.04999999701976776f : 0.02f)) return 663;
        if (PhysicsWorld.aabbMargin != (custom ? 0.125f : 0.05f)) return 664;
        if (PhysicsWorld.isRenderingAllowed!=(variant==2)) return 631;
#if CORE2D
        if (PhysicsWorld.disableSimulation!=(variant==2) ||
            PhysicsWorld.alwaysDrawWorlds!=custom || PhysicsWorld.usePhysicsLayers!=custom) return 632;
        if ((int)PhysicsWorld.renderingMode!=variant ||
            (int)PhysicsWorld.contactFilterMode!=(custom ? 1 : 0) ||
            (int)PhysicsWorld.contactFilterGroupMode!=(custom ? 1 : 0)) return 633;
#if COUNTS
        if ((int)PhysicsWorld.sceneLoadMode!=(custom ? 1 : 0)) return 634;
#endif
#else
        if (PhysicsWorld.bypassLowLevel!=(variant==2) || PhysicsWorld.useFullLayers!=custom) return 635;
#endif
        if (custom && (!Near(PhysicsWorld.defaultWorld.gravity,1,-5) ||
            !Near(PhysicsWorld.defaultWorld.maximumLinearSpeed,123))) return 652;
        if (custom && (!Near(PhysicsWorld.defaultWorld.contactFrequency,9) ||
            !Near(PhysicsWorld.defaultWorld.contactDamping,0.25f) ||
            !Near(PhysicsWorld.defaultWorld.contactSpeed,1.5f))) return 765;
#if COUNTS
        if (PhysicsWorld.defaultWorld.bounceIterations!=(custom ? 5 : 2) ||
            PhysicsWorld.defaultWorld.bouncePropagation!=custom) return 766;
#endif
        if (custom && (PhysicsLayers.GetLayerOrdinal("Wind Zone")!=42 ||
            PhysicsLayers.GetLayerName(42)!="Wind Zone")) return 653;
        if (custom && (PhysicsLayers.GetLayerOrdinal("Default")!=0 ||
            PhysicsLayers.GetLayerName(0)!="Default" || PhysicsLayers.GetLayerOrdinal("absent")!=-1)) return 636;
        if (custom) {
            var cfg = default(PhysicsWorldDefinition);
            cfg.simulationSubSteps = 1;
            cfg.maximumLinearSpeed = 10;
            var scaledTOI=ImpactQueries(true);
            if (scaledTOI!=0) return scaledTOI;
            int scaled = MoverQueries(cfg, 3.0125f);
            if (scaled!=0) return scaled;
#if CORE2D
            // A gap between 0.005 and 0.0125 is invalid only in this project.
            if (SmallLoop()!=0) return 667;
#endif
            projectWorld = PhysicsWorld.Create(cfg);
            projectWorld.simulationType = PhysicsWorld.SimulationType.Update;
            var def = PhysicsBodyDefinition.defaultDefinition;
            def.type = PhysicsBody.BodyType.Kinematic;
            def.linearVelocity = new Vector2(2,0);
            projectBody = projectWorld.CreateBody(def);
        }
        return 0;
    }

    public static int CheckProjectFrame(int variant) {
        float x = variant==1 ? 0.04f : 0;
        if (!Near(projectBody.position,x,0)) return 643;
        projectWorld.simulationType = PhysicsWorld.SimulationType.Script;
        projectWorld.Simulate(0.1f);
        if (!Near(projectBody.position,x+0.2f,0)) return 644;
        projectWorld.Destroy();
        return 0;
    }

#if CORE2D
    public static int ProjectContacts() {
        var cfg = default(PhysicsWorldDefinition);
        cfg.simulationSubSteps = 1;
        cfg.maximumLinearSpeed = 10;
        var w = PhysicsWorld.Create(cfg);
        var def = PhysicsBodyDefinition.defaultDefinition;
        var a = w.CreateBody(def);
        def.type = PhysicsBody.BodyType.Dynamic;
        var b = w.CreateBody(def);
        var trigger = a.CreateShape(CircleGeometry.Create(1));
        trigger.isTrigger = true;
        var solid = b.CreateShape(CircleGeometry.Create(1));
        var right = solid.contactFilter;
        right.contacts = 0UL;
        solid.contactFilter = right;
        if (!trigger.contactFilter.CanContact(right)) return 637;
        w.Simulate(0.016f);
        var first = trigger.GetTriggerVisitors();
        if (first.Length!=1 || !first[0].Equals(solid)) return 638;
        first.Dispose();
        right.groupIndex = 4;
        solid.contactFilter = right;
        if (trigger.contactFilter.CanContact(right)) return 639;
        w.Simulate(0.016f);
        if (trigger.GetTriggerVisitors().Length!=0) return 640;
#if COUNTS
        w.contactFilterGroupModeOverride = PhysicsShape.ContactFilterGroupModeOverride.Group;
        w.Simulate(0.016f);
        var second = trigger.GetTriggerVisitors();
        if (second.Length!=1) return 641;
        second.Dispose();
        w.contactFilterModeOverride = PhysicsShape.ContactFilterModeOverride.Both;
        w.Simulate(0.016f);
        if (trigger.GetTriggerVisitors().Length!=0) return 642;
#endif
        w.Destroy();
        return 0;
    }
#endif

#if CORE2D
    static int HandlePool() {
        if (default(PhysicsHandle).isValid) return 672;
        var one = PhysicsHandle.Create();
        if (!one.isValid || !one.isPoolHandle || one.index!=1 || one.generation!=0) return 673;
        var batch = PhysicsHandle.CreateBatch(3, Unity.Collections.Allocator.Persistent);
        if (batch.Length!=3) return 674;
        var a = batch[0]; var b = batch[1]; var c = batch[2];
        batch.Dispose();
        if (!a.isValid || !b.isValid || !c.isValid || a.index!=2 || b.index!=3 || c.index!=4) return 675;
        PhysicsHandle.DestroyBatch(new[]{a,default(PhysicsHandle),b,a});
        if (a.isValid || b.isValid || !one.isValid || !c.isValid) return 676;
        var reuse = PhysicsHandle.CreateBatch(2);
        if (reuse[0].index!=b.index || reuse[1].index!=a.index ||
            reuse[0].generation!=1 || reuse[1].generation!=1) return 677;
        a.Destroy();
        if (!reuse[1].isValid || a.isValid) return 678;
        PhysicsHandle.DestroyBatch(new[]{reuse[0],reuse[1],c});
        reuse.Dispose();
        one.Destroy();
        if (one.isValid || c.isValid) return 679;
        if (PhysicsHandle.CreateBatch(0).Length!=0 || PhysicsHandle.CreateBatch(-1).Length!=0 ||
            PhysicsHandle.CreateBatch(100001).Length!=0 ||
            PhysicsHandle.CreateBatch(1,Unity.Collections.Allocator.None).Length!=0) return 680;
        var x = PhysicsHandle.Create();
        if (x.index!=one.index || x.generation!=1 || !x.isValid) return 681;
        x.Destroy();
        return 0;
    }
#endif
    public static int Run() {
#if CORE2D
        int poolResult = HandlePool();
        if (poolResult!=0) return poolResult;
#endif
        int globals = ProjectChecks(0);
        if (globals!=0) return globals;
        PhysicsWorld w = PhysicsWorld.defaultWorld;
        if (!w.isValid || !w.isDefaultWorld || !w.isEmpty || PhysicsWorld.worldCount != 1) return 1;
        var def = PhysicsBodyDefinition.defaultDefinition;
        if (def.type != PhysicsBody.BodyType.Static || !def.enabled || !def.awake || !def.sleepingAllowed) return 2;
        def.position = new Vector2(3, 2);
        var wall = w.CreateBody(def);
        def.type = PhysicsBody.BodyType.Dynamic;
        def.rotation = new PhysicsRotate(Vector2.up);
        var b = w.CreateBody(def);
        if (!b.isValid || !b.world.isDefaultWorld || w.isEmpty || b.type != PhysicsBody.BodyType.Dynamic) return 3;
        if (!Near(b.GetWorldPoint(new Vector2(2, 1)), 2, 4) ||
            !Near(b.GetLocalPoint(new Vector2(2, 4)), 2, 1) ||
            !Near(b.GetWorldVector(new Vector2(0, 2)), -2, 0) ||
            !Near(b.GetLocalVector(new Vector2(-2, 0)), 0, 2)) return 4;
        if (!PhysicsWorld.safetyLocksEnabled) return 666;
        PhysicsWorld.safetyLocksEnabled = false;
        if (PhysicsWorld.safetyLocksEnabled) return 654;
        b.gravityScale = 0.125f;
        PhysicsWorld.safetyLocksEnabled = true;
        if (!PhysicsWorld.safetyLocksEnabled || b.gravityScale != 0.125f) return 655;
        b.gravityScale = 1;
        b.mass = 2;
        b.rotationalInertia = 4;
        b.linearVelocity = new Vector2(1, 0);
        b.ApplyLinearImpulse(new Vector2(0, 4), new Vector2(5, 2), true);
        if (!Near(b.linearVelocity, 1, 2) || !Near(b.angularVelocity, 2)) return 5;
        if (!Near(b.GetWorldPointVelocity(new Vector2(4, 2)), 1, 4) ||
            !Near(b.GetLocalPointVelocity(new Vector2(0, -1)), 1, 4)) return 6;
        b.angularVelocity = 0;
        b.ApplyForceToCenter(new Vector2(4, 0), true);
        w.gravity = new Vector2(0, -8);
        w.simulationSubSteps = 2;
        if (!Near(w.gravity, 0, -8) || w.simulationSubSteps != 2) return 7;
        w.Simulate(0.5f);
        if (!Near(b.linearVelocity, 2, -2) || !Near(b.position, 3.875f, 1.5f)) return 8;
        if (!Near(wall.position, 3, 2)) return 9;
        b.gravityScale = 0;
        w.Simulate(0.25f);
        if (!Near(b.linearVelocity, 2, -2)) return 10;
        b.awake = false;
        b.ApplyLinearImpulseToCenter(new Vector2(10, 0), false);
        if (b.awake || !Near(b.linearVelocity, 0, 0)) return 11;
        b.ApplyLinearImpulseToCenter(new Vector2(4, 0), true);
        if (!b.awake || !Near(b.linearVelocity, 2, 0)) return 12;
        b.enabled = false;
        w.Simulate(0.25f);
        if (!Near(b.position, 4.375f, 1)) return 13;
        if (!b.Destroy() || b.isValid || !wall.isValid) return 14;
        def.type = PhysicsBody.BodyType.Kinematic;
        def.linearVelocity = new Vector2(-2, 0);
        var k = w.CreateBody(def);
        k.ApplyForceToCenter(new Vector2(1000, 0), true);
        w.Simulate(0.5f);
        if (!Near(k.position, 2, 2) || b.isValid) return 15;
        if (!k.Destroy() || !wall.Destroy() || !w.isEmpty) return 16;
        return Extra();
    }

    public static int Extra() {
        var w = PhysicsWorld.defaultWorld;
        w.gravity = Vector2.zero;
        w.simulationSubSteps = 1;
        var def = PhysicsBodyDefinition.defaultDefinition;
        def.type = PhysicsBody.BodyType.Dynamic;
        def.sleepingAllowed = false;
        def.position = new Vector2(-1, 2);
        var b = w.CreateBody(def);
        var mass = b.massConfiguration;
        mass.mass = 4;
        mass.rotationalInertia = 8;
        mass.center = new Vector2(1, 0);
        b.massConfiguration = mass;
        if (!Near(b.mass, 4) || !Near(b.rotationalInertia, 8) ||
            !Near(b.worldCenterOfMass, 0, 2) || !Near(b.localCenterOfMass, 1, 0)) return 21;
        b.ApplyAngularImpulse(4, true);
        b.ApplyForce(new Vector2(0, 8), new Vector2(2, 2), true);
        b.ApplyTorque(-4, true);
#if CORE2D
        if (!Near(b.totalForce, 0, 8) || !Near(b.totalTorque, 12)) return 22;
#endif
        w.Simulate(0.25f);
        if (!Near(b.angularVelocity, 0.875f) || !Near(b.linearVelocity, 0, 0.5f)) return 23;
        if (!Near(b.worldCenterOfMass, 0, 2.125f) || !Near(w.lastSimulationDeltaTime, 0.25f)) return 24;
        b.angularVelocity = 0;
        b.rotation = new PhysicsRotate(Vector2.right);
        b.position = Vector2.zero;
        b.ApplyForceToCenter(Vector2.up, true);
        b.ClearForces();
        b.constraints = PhysicsBody.BodyConstraints.PositionX;
        b.linearVelocity = new Vector2(2, 4);
        b.linearDamping = 2;
        w.Simulate(0.5f);
        if (!Near(b.position, 0, 1) || !Near(b.linearVelocity, 0, 2)) return 25;
        if (b.constraints != PhysicsBody.BodyConstraints.PositionX || !Near(b.linearDamping, 2)) return 26;
        if (!b.Destroy() || !w.isEmpty) return 27;
        return Worlds();
    }

    static int Worlds() {
        var cfg = default(PhysicsWorldDefinition);
        cfg.gravity = new Vector2(8, 0);
        cfg.maximumLinearSpeed = 3;
        cfg.simulationSubSteps = 1;
        cfg.sleepingAllowed = true;
        var left = PhysicsWorld.Create(cfg);
        cfg.gravity = new Vector2(0, -8);
        var right = PhysicsWorld.Create(cfg);
        if (!left.isValid || left.isDefaultWorld || !left.isEmpty || !right.isValid ||
            PhysicsWorld.worldCount != 3 || !Near(left.gravity, 8, 0) ||
            !Near(right.gravity, 0, -8) || !left.sleepingAllowed) return 31;
        var def = PhysicsBodyDefinition.defaultDefinition;
        def.type = PhysicsBody.BodyType.Dynamic;
        var a = left.CreateBody(def);
        var b = right.CreateBody(def);
        a.mass = 1;
        b.mass = 1;
        left.Simulate(0.5f);
        if (!Near(a.linearVelocity, 3, 0) || !Near(b.position, 0, 0)) return 32;
        b.awake = false;
        left.sleepingAllowed = false;
        if (b.awake || left.sleepingAllowed) return 33;
        right.sleepingAllowed = false;
        if (!b.awake || right.awakeBodyCount != 1) return 34;
        right.Simulate(0.25f);
        if (!Near(b.position, 0, -0.5f) || !Near(a.position, 1.5f, 0)) return 35;
        left.Reset();
        if (!Near(left.lastSimulationDeltaTime,0.5f) || !a.isValid || !Near(a.position,1.5f,0)) return 706;
        if (left.Destroy(123) || !left.isValid || !a.isValid) return 36;
        if (!left.Destroy() || left.isValid || a.isValid || !b.isValid ||
            !right.isValid || PhysicsWorld.worldCount != 2) return 37;
        var fresh = PhysicsWorld.Create(cfg);
        var c = fresh.CreateBody(def);
        if (!fresh.isValid || left.isValid || a.isValid || !c.isValid) return 38;
        var worlds = PhysicsWorld.GetWorlds();
        var bodies = right.GetBodies();
        if (worlds.Length != 3 || bodies.Length != 1 || !bodies[0].Equals(b)) return 39;
        worlds.Dispose();
        bodies.Dispose();
        if (!right.Destroy() || !fresh.Destroy() || c.isValid || b.isValid ||
            PhysicsWorld.worldCount != 1 || !PhysicsWorld.defaultWorld.isEmpty) return 40;
        return Batch();
    }

    static int Batch() {
        var w = PhysicsWorld.defaultWorld;
        w.gravity = Vector2.zero;
        var def = PhysicsBodyDefinition.defaultDefinition;
        def.type = PhysicsBody.BodyType.Dynamic;
        var a = w.CreateBody(def);
        var b = w.CreateBody(def);
        a.mass = 2;
        b.mass = 2;
        a.rotationalInertia = 4;
        a.angularVelocity = 1;
        b.linearVelocity = Vector2.up;
        var va = new PhysicsBody.BatchVelocity(a);
        va.linearVelocity = Vector2.right;
        var vb = new PhysicsBody.BatchVelocity(b);
        vb.angularVelocity = -1;
#if COUNTS
        if (PhysicsBody.SetBatchVelocity(new [] {va, vb}) != 0 ||
            PhysicsBody.SetBatchVelocity(new [] {va, default(PhysicsBody.BatchVelocity), vb}) != 1) return 41;
#else
        PhysicsBody.SetBatchVelocity(new [] {va, vb});
#endif
        if (!Near(a.linearVelocity, 1, 0) || !Near(a.angularVelocity, 1) ||
            !Near(b.linearVelocity, 0, 1) || !Near(b.angularVelocity, -1)) return 42;
        var ta = new PhysicsBody.BatchTransform(a);
        ta.position = new Vector2(2, 3);
        var tb = new PhysicsBody.BatchTransform(b);
        tb.rotation = new PhysicsRotate(Vector2.up);
        PhysicsBody.SetBatchTransform(new [] {ta, tb});
        if (!Near(a.position, 2, 3) || !Near(b.GetWorldVector(Vector2.right), 0, 1)) return 43;
        var impulse = new PhysicsBody.BatchImpulse(a);
        impulse.ApplyLinearImpulse(new Vector2(0, 4), new Vector2(3, 3), true);
        PhysicsBody.SetBatchImpulse(new [] {impulse});
        if (!Near(a.linearVelocity, 1, 2) || !Near(a.angularVelocity, 2)) return 44;
        var force = new PhysicsBody.BatchForce(b);
        force.ApplyForceToCenter(new Vector2(4, 0), true);
        PhysicsBody.SetBatchForce(new [] {force});
        w.Simulate(0.5f);
        if (!Near(b.linearVelocity, 1, 1)) return 45;
#if CORE2D
        var velocities = PhysicsBody.GetBatchVelocity(new [] {b, a});
        var transforms = PhysicsBody.GetBatchTransform(new [] {a, b});
        if (velocities.Length != 2 || transforms.Length != 2) return 461;
        if (!velocities[0].physicsBody.Equals(b)) return 462;
        if (!Near(velocities[1].linearVelocity, 1, 2)) return 463;
        if (!Near(velocities[1].angularVelocity, Mathf.PI * 0.5f)) return 464;
        if (!Near(transforms[0].position, 2.5f, 4)) return 465;
        if (!transforms[1].physicsBody.Equals(b)) return 466;
        velocities.Dispose();
        transforms.Dispose();
#endif
        PhysicsBody.DestroyBatch(new [] {b, a});
        if (!w.isEmpty || a.isValid || b.isValid) return 47;
        if (!Near(PhysicsWorld.bodyMaxRotation, 45) || !Near(PhysicsWorld.bodyTimeToSleep, 0.5f)) return 48;
        var many = w.CreateBodyBatch(def, 3, Unity.Collections.Allocator.Persistent);
        if (many.Length != 3 || !many[0].isValid || many[0].Equals(many[1])) return 49;
        var first = many[0];
        var second = many[1];
        first.mass = 1;
        second.mass = 1;
        first.linearVelocity = Vector2.right;
        w.Simulate(0.25f);
        if (!Near(first.position, 0.25f, 0) || !Near(second.position, 0, 0)) return 50;
        many.Dispose();
        if (!first.isValid || !second.isValid) return 51;
        w.Simulate(0.25f);
        if (second.awake || !first.awake) return 52;
        var free = def;
        free.fastRotationAllowed = true;
        // Keep the shape-free body awake through a full sleep interval.
        free.sleepingAllowed = false;
        free.position = new Vector2(2, 4);
        var mixed = w.CreateBodyBatch(new [] {def, free});
        if (mixed.Length != 2 || !Near(mixed[1].position, 2, 4)) return 53;
        var fast = mixed[1];
        fast.rotationalInertia = 1;
        fast.angularVelocity = 3;
        w.Simulate(0.5f);
        if (!fast.awake || !fast.fastRotationAllowed || !Near(fast.angularVelocity, 3)) return 54;
        mixed.Dispose();
        var all = w.GetBodies();
        if (all.Length != 5) return 55;
        PhysicsBody.DestroyBatch(new [] {all[0],all[1],all[2],all[3],all[4]});
        all.Dispose();
        if (!w.isEmpty || fast.isValid || first.isValid) return 56;
        return Properties();
    }

    static int Properties() {
        var w = PhysicsWorld.defaultWorld;
        w.maximumLinearSpeed = 4;
        w.paused = true;
        if (!w.paused || !Near(w.maximumLinearSpeed, 4)) return 61;
        w.paused = false;
        var b = w.CreateBody(PhysicsBodyDefinition.defaultDefinition);
        b.type = PhysicsBody.BodyType.Dynamic;
        b.angularDamping = 2;
        b.gravityScale = 0;
        b.mass = 1;
        b.rotationalInertia = 1;
        b.sleepingAllowed = false;
        b.fastRotationAllowed = true;
        b.sleepThreshold = 0.125f;
        if (!b.enabled || b.sleepingAllowed || !b.fastRotationAllowed ||
            !Near(b.sleepThreshold, 0.125f) || !Near(b.gravityScale, 0) ||
            !Near(b.angularDamping, 2)) return 62;
        b.localCenterOfMass = new Vector2(2, 0);
        var pose = b.transform;
        pose.position = new Vector2(1, 1);
        pose.rotation = new PhysicsRotate(Vector2.up);
        b.transform = pose;
        if (!Near(b.worldCenterOfMass, 1, 3) || !Near(b.rotation.direction, 0, 1)) return 63;
        b.localCenterOfMass = Vector2.zero;
        b.angularVelocity = 2;
#if CORE2D
        b.totalForce = new Vector2(2, 0);
        b.totalTorque = 4;
#else
        b.ApplyForceToCenter(new Vector2(2, 0), true);
        b.ApplyTorque(4, true);
#endif
        w.simulationSubSteps = 1;
#if COUNTS
        if (PhysicsWorld.Simulate(new [] { default(PhysicsWorld), w, default(PhysicsWorld) }, 0.5f) != 2) return 66;
#else
        PhysicsWorld.Simulate(new [] { w }, 0.5f);
#endif
        if (!Near(b.angularVelocity, 3) || !Near(b.linearVelocity, 1, 0)) return 64;
        if (!b.Destroy()) return 65;
        return Lifetime();
    }

    static int Lifetime() {
        var w = PhysicsWorld.defaultWorld;
        var empty = w.GetBodies();
        if (empty.Length != 0 || empty.IsCreated) return 71;
        var def = PhysicsBodyDefinition.defaultDefinition;
        var b = w.CreateBody(def);
        var snapshot = w.GetBodies(Unity.Collections.Allocator.TempJob);
        if (!snapshot.IsCreated || snapshot.Length != 1 || !snapshot[0].Equals(b)) return 72;
        if (!b.Destroy()) return 73;
        var live = w.CreateBody(def);
        if (snapshot[0].isValid || snapshot[0].Equals(live) || !live.isValid) return 74;
        snapshot.Dispose();
        if (snapshot.IsCreated || !live.isValid) return 75;
        var temp = w.GetBodies();
        // Leave the Temp allocation for the frame allocator. It contains
        // only a copied handle and must not keep a destroyed body alive.
        if (temp.Length != 1 || !temp[0].Equals(live) || !live.Destroy() ||
            temp[0].isValid || !w.isEmpty) return 76;
        return Shapes();
    }

    static int Shapes() {
        var world = PhysicsWorld.defaultWorld;
        world.gravity = Vector2.zero;
        var def = PhysicsBodyDefinition.defaultDefinition;
        def.type = PhysicsBody.BodyType.Dynamic;
        def.position = new Vector2(5, 2);
        def.rotation = new PhysicsRotate(Vector2.up);
        var b = world.CreateBody(def);
        var sd = PhysicsShapeDefinition.defaultDefinition;
        if (!Near(sd.density,1) || !Near(sd.surfaceMaterial.friction,0.6f) ||
            !sd.startMassUpdate || !sd.startStaticContacts || sd.isTrigger) return 81;
        var a = b.CreateShape(CircleGeometry.Create(1, Vector2.right), sd);
        if (!a.isValid || !a.body.Equals(b) || !a.world.isDefaultWorld || b.shapeCount != 1 ||
            !a.startMassUpdate || !a.startStaticContacts || a.isTrigger || a.isChainSegment) return 82;
        if (a.shapeType != PhysicsShape.ShapeType.Circle || !Near(a.localCenter,1,0) ||
            !Near(a.circleGeometry.radius,1) || !Near(a.GetPerimeter(), 2*Mathf.PI)) return 83;
        if (!Near(b.mass, Mathf.PI) || !Near(b.localCenterOfMass,1,0) ||
            !Near(a.massConfiguration.rotationalInertia,0.5f*Mathf.PI)) return 84;
        if (!a.OverlapPoint(new Vector2(5,3)) || a.OverlapPoint(new Vector2(3,3)) ||
            !Near(a.ClosestPoint(new Vector2(5,6)),5,4) || !Near(a.aabb.lowerBound,4,2) ||
            !Near(a.aabb.upperBound,6,4)) return 85;
        var ray = a.CastRay(new PhysicsQuery.CastRayInput(new Vector2(2,3), new Vector2(4,0)));
        if (!Near(ray.fraction,0.5f) || !Near(ray.normal,-1,0) || !Near(ray.point,4,3)) return 86;
        var sweep = a.CastShape(new PhysicsQuery.CastShapeInput(CircleGeometry.Create(0.25f,new Vector2(2,3)),new Vector2(4,0)));
        if (sweep.fraction < 0.43f || sweep.fraction > 0.45f || !Near(sweep.normal,-1,0)) return 87;
        var other = b.CreateShape(CircleGeometry.Create(1, Vector2.left), sd);
        if (!Near(b.mass,2*Mathf.PI) || !Near(b.localCenterOfMass,0,0) ||
            !Near(b.rotationalInertia,3*Mathf.PI)) return 88;
        var box = b.GetAABB();
        if (!Near(box.lowerBound,4,0) || !Near(box.upperBound,6,4)) return 89;
        a.SetDensity(3,false);
        if (!Near(a.GetDensity(),3) || !Near(b.mass,2*Mathf.PI)) return 90;
        b.ApplyMassFromShapes();
        if (!Near(b.mass,4*Mathf.PI) || !Near(b.localCenterOfMass,0.5f,0) ||
            !Near(b.rotationalInertia,5*Mathf.PI)) return 91;
        other.SetDensity(3,true);
        if (!Near(b.mass,6*Mathf.PI) || !Near(b.worldCenterOfMass,5,2)) return 92;
        if (!other.Destroy(true) || other.isValid || !Near(b.mass,3*Mathf.PI)) return 93;
        a.circleGeometry = CircleGeometry.Create(2);
        b.ApplyMassFromShapes();
        if (!Near(a.GetPerimeterProjected(Vector2.right),4) || !Near(b.mass,12*Mathf.PI)) return 94;
        a.friction = 0.25f;
        a.bounciness = 0.7f;
        a.rollingResistance = 0.1f;
        a.tangentSpeed = -2;
        a.customColor = new Color32(12,34,56,78);
        a.frictionPriority = 42;
        a.bouncinessPriority = 43;
        a.frictionMixing = PhysicsShape.SurfaceMaterial.MixingMode.Minimum;
        a.bouncinessMixing = PhysicsShape.SurfaceMaterial.MixingMode.Average;
        if (!Near(a.friction,0.25f) || !Near(a.bounciness,0.7f) ||
            !Near(a.tangentSpeed,-2) || !Near(a.rollingResistance,0.1f) ||
            a.customColor.b != 56 || a.frictionPriority != 42 || a.bouncinessPriority != 43 ||
            a.frictionMixing != PhysicsShape.SurfaceMaterial.MixingMode.Minimum ||
            a.bouncinessMixing != PhysicsShape.SurfaceMaterial.MixingMode.Average) return 95;
        var changed = a.definition;
        if (!Near(changed.surfaceMaterial.friction,0.25f) || !Near(changed.density,3)) return 96;
        changed.density = 1;
#if COUNTS
        var scripting = typeof(PhysicsShape).Assembly.GetType("Unity.U2D.Physics.Scripting2D");
        var write = scripting.GetMethod("PhysicsShape_WriteDefinition",
            System.Reflection.BindingFlags.Static | System.Reflection.BindingFlags.NonPublic |
            System.Reflection.BindingFlags.Public);
        write.Invoke(null, new object[] {a, changed, true});
        if (!Near(a.GetDensity(),3)) return 122;
#endif
        a.definition = changed;
        a.isTrigger = true;
        if (!a.isTrigger || !Near(a.GetDensity(),1)) return 97;
        a.surfaceMaterial = sd.surfaceMaterial;
        if (!Near(a.surfaceMaterial.friction,0.6f)) return 98;
        var handles = b.GetShapes();
        if (handles.Length != 1 || !handles[0].Equals(a)) return 99;
        if (!b.Destroy() || a.isValid || handles[0].isValid) return 100;
        handles.Dispose();
        return Geometry();
    }

    static int Geometry() {
        var world = PhysicsWorld.defaultWorld;
        var def = PhysicsBodyDefinition.defaultDefinition;
        def.type = PhysicsBody.BodyType.Dynamic;
        var b = world.CreateBody(def);
        var sd = PhysicsShapeDefinition.defaultDefinition;
#if CORE2D
        var surface = PhysicsShape.SurfaceMaterial.defaultMaterial;
#else
        var surface = PhysicsShape.SurfaceMaterial.Default;
#endif
        if (!Near(surface.friction,0.6f)) return 101;
        var cap = b.CreateShape(CapsuleGeometry.Create(Vector2.left,Vector2.right,1),sd);
        if (!Near(cap.GetPerimeter(),4 + 2*Mathf.PI) || !Near(cap.GetPerimeterProjected(Vector2.right),4) ||
            !Near(cap.GetPerimeterProjected(Vector2.up),2) || !Near(b.mass,4 + Mathf.PI)) return 102;
        cap.capsuleGeometry = CapsuleGeometry.Create(Vector2.zero,new Vector2(0,2),0.5f);
        if (!Near(cap.capsuleGeometry.radius,0.5f) || !Near(cap.localCenter,0,1) ||
            cap.OverlapPoint(new Vector2(1,1)) || !cap.OverlapPoint(new Vector2(0,2))) return 103;
        var seg = b.CreateShape(SegmentGeometry.Create(Vector2.left,Vector2.right),sd);
        seg.segmentGeometry = SegmentGeometry.Create(Vector2.right, new Vector2(1,4));
        if (!Near(seg.segmentGeometry.point2,1,4) || !Near(seg.GetPerimeter(),8) ||
            !Near(seg.ClosestPoint(new Vector2(2,3)),1,3)) return 104;
        var chain = b.CreateShape(new ChainSegmentGeometry(SegmentGeometry.Create(Vector2.zero,
            Vector2.right),Vector2.left,new Vector2(2,0)),sd);
#if CORE2D
        chain.chainSegmentGeometry = new ChainSegmentGeometry(SegmentGeometry.Create(Vector2.zero,
            Vector2.right),Vector2.left,new Vector2(3,0));
#endif
        if (!chain.isChainSegment || !Near(chain.chainSegmentGeometry.segment.point2,1,0)) return 105;
        var polygon = b.CreateShape(PolygonGeometry.CreateBox(new Vector2(2,2)),sd);
        polygon.polygonGeometry = PolygonGeometry.CreateBox(new Vector2(2,4));
        if (polygon.polygonGeometry.count != 4 || !Near(polygon.GetPerimeter(),12) ||
            !Near(polygon.massConfiguration.mass,8) || !Near(polygon.ClosestPoint(new Vector2(4,0)),1,0) ||
            !Near(polygon.aabb.upperBound,1,2)) return 106;
        var filter = polygon.contactFilter;
        filter.groupIndex = -4;
        polygon.contactFilter = filter;
        if (polygon.contactFilter.groupIndex != -4 || cap.contactFilter.groupIndex != 0) return 107;
        PhysicsShape.DestroyBatch(new [] {cap,seg,chain},true);
        if (cap.isValid || chain.isValid || seg.isValid || !polygon.isValid ||
            !Near(b.mass,8) || b.shapeCount != 1) return 108;
        if (!b.Destroy() || polygon.isValid) return 109;
        return ShapeBatches();
    }

    static int ShapeBatches() {
        var w = PhysicsWorld.defaultWorld;
        var def = PhysicsBodyDefinition.defaultDefinition;
        def.type = PhysicsBody.BodyType.Dynamic;
        var b = w.CreateBody(def);
        var sd = PhysicsShapeDefinition.defaultDefinition;
        sd.density = 2;
        var circles = b.CreateShapeBatch(new [] {CircleGeometry.Create(1,Vector2.left),
            CircleGeometry.Create(2,Vector2.right)}, sd, Unity.Collections.Allocator.Persistent);
        if (circles.Length != 2 || !Near(circles[0].circleGeometry.radius,1) ||
            !Near(circles[1].circleGeometry.radius,2) || !Near(b.mass,10*Mathf.PI) ||
            !Near(b.localCenterOfMass,0.6f,0)) return 123;
        sd.startMassUpdate = false;
        var boxes = b.CreateShapeBatch(new [] {PolygonGeometry.CreateBox(new Vector2(2,4))},sd);
        if (boxes.Length != 1 || !Near(b.mass,10*Mathf.PI)) return 124;
        var capsules = b.CreateShapeBatch(new [] {CapsuleGeometry.Create(Vector2.left,Vector2.right,1)},sd);
        var segments = b.CreateShapeBatch(new [] {SegmentGeometry.Create(Vector2.left,Vector2.right)},sd);
        var chains = b.CreateShapeBatch(new [] {new ChainSegmentGeometry(SegmentGeometry.Create(Vector2.zero,
            Vector2.right),Vector2.left,new Vector2(3,0))},sd);
        if (b.shapeCount != 6 || !chains[0].isChainSegment ||
            !Near(segments[0].GetPerimeter(),4) || !Near(capsules[0].capsuleGeometry.radius,1)) return 125;
#if COUNTS
        var both = new [] {circles[0],circles[1]};
        if (PhysicsShape.SetBatchGeometry(both,new [] {CircleGeometry.Create(3),CircleGeometry.Create(4)}) != 0 ||
            !Near(circles[0].circleGeometry.radius,3) || !Near(circles[1].circleGeometry.radius,4)) return 128;
        if (PhysicsShape.SetBatchGeometry(new [] {circles[1],default(PhysicsShape),circles[0]},
            CircleGeometry.Create(5)) != 1 || !Near(circles[1].circleGeometry.radius,5) ||
            !Near(circles[0].circleGeometry.radius,5)) return 129;
        if (PhysicsShape.SetBatchGeometry(new [] {segments[0]}, SegmentGeometry.Create(Vector2.left,Vector2.up)) != 0 ||
            !Near(segments[0].segmentGeometry.point2,0,1)) return 130;
        if (PhysicsShape.SetBatchGeometry(new [] {chains[0]}, new ChainSegmentGeometry(
            SegmentGeometry.Create(Vector2.zero,Vector2.up),Vector2.down,new Vector2(0,3))) != 0 ||
            !Near(chains[0].chainSegmentGeometry.segment.point2,0,1)) return 131;
        if (PhysicsShape.SetBatchGeometry(new [] {capsules[0]}, CapsuleGeometry.Create(Vector2.left,Vector2.right,2)) != 0 ||
            !Near(capsules[0].capsuleGeometry.radius,2)) return 132;
        if (PhysicsShape.SetBatchGeometry(new [] {boxes[0]}, PolygonGeometry.CreateBox(new Vector2(4,2))) != 0 ||
            !Near(boxes[0].GetPerimeterProjected(Vector2.right),4)) return 133;
#endif
        PhysicsShape.DestroyBatch(new [] {circles[0],circles[1],capsules[0]},true);
        if (circles[0].isValid || capsules[0].isValid || !boxes[0].isValid ||
            b.shapeCount != 3 || !Near(b.mass,16)) return 126;
        if (!b.Destroy() || boxes[0].isValid || segments[0].isValid || chains[0].isValid) return 127;
        boxes.Dispose(); circles.Dispose(); capsules.Dispose(); segments.Dispose(); chains.Dispose();
        return Contact();
    }

#if COUNTS
    static int BounceGraph() {
        var cfg=new PhysicsWorldDefinition(false);
        if (cfg.bounceIterations!=2 || cfg.bouncePropagation) return 755;
        cfg.simulationSubSteps=1;
        cfg.gravity=Vector2.zero;
        cfg.bounceIterations=1;
        cfg.bouncePropagation=true;
        for (int mode=0;mode<3;mode++) {
            var w=PhysicsWorld.Create(cfg);
            if (w.bounceIterations!=1 || !w.bouncePropagation) return 756;
            w.bounceIterations=0;
            w.bounceIterations=64;
            if (w.bounceIterations!=1) return 757;
            w.bouncePropagation=mode!=0;
            if (mode==2) w.bounceIterations=2;
            if (w.bouncePropagation!=(mode!=0) || w.bounceIterations!=(mode==2 ? 2 : 1)) return 758;
            var def=new PhysicsBodyDefinition(false);
            def.type=PhysicsBody.BodyType.Dynamic;
            var a=w.CreateBody(def);
            def.position=new Vector2(2.1f,0);
            var b=w.CreateBody(def);
            def.position=new Vector2(4.1f,0);
            var c=w.CreateBody(def);
            var left=a.CreateShape(CircleGeometry.Create(1));
            left.bounciness=1;
            b.CreateShape(CircleGeometry.Create(1));
            c.CreateShape(CircleGeometry.Create(1));
            a.mass=b.mass=c.mass=1;
            a.linearVelocity=new Vector2(2,0);
            w.Simulate(0.1f);
            // The first compression pass yields (1, 0.5, 0.5). Only the
            // first pair has restitution. Propagation constrains the second
            // pair as well, then the next iteration revisits the first.
            float va=a.linearVelocity.x, vb=b.linearVelocity.x, vc=c.linearVelocity.x;
            if (!Near(va+vb+vc,2) || !Near(va,mode==2 ? -0.5f : -0.25f) ||
                !Near(vc,mode==0 ? 0.5f : (mode==1 ? 1.125f : 1.25f))) return 759+mode;
            var list=left.GetContacts();
            if (list.Length!=1 || !Near(list[0].contactId.contact.manifold.points[0].normalImpulse,2-va))
                return 762;
            list.Dispose();
            if (!w.Destroy()) return 763;
            if (w.bounceIterations!=0 || w.bouncePropagation) return 764;
        }
        return 0;
    }
#endif

#if COUNTS
    static int definitionEvents;
    static void DefinitionPlane(PhysicsWorld w,PhysicsWorld.TransformPlane from,PhysicsWorld.TransformPlane to) {
        // Extension writes precede gravity. This read also re-enters the world.
        var d=w.definition;
        definitionEvents += from==PhysicsWorld.TransformPlane.XY &&
            to==PhysicsWorld.TransformPlane.XZ && d.transformPlane==to &&
            d.simulationSubSteps==2 && Near(d.gravity,0,-2) ? 1 : 100;
    }
#endif
    static int BodyDefinitionWrite() {
        var cfg=new PhysicsWorldDefinition(false);
        cfg.gravity=Vector2.zero;
        cfg.simulationSubSteps=1;
        var w=PhysicsWorld.Create(cfg);
        var d=new PhysicsBodyDefinition(false);
        var wall=w.CreateBody(d);
        wall.CreateShape(CircleGeometry.Create(1));
        d.type=PhysicsBody.BodyType.Dynamic;
        d.position=new Vector2(4,0);
        var b=w.CreateBody(d);
        var shape=b.CreateShape(CircleGeometry.Create(1));
        shape.contactEvents=true;
        var anchor=w.CreateBody(d);
        var filter=PhysicsIgnoreJointDefinition.defaultDefinition;
        filter.bodyA=anchor;
        filter.bodyB=b;
        var joint=PhysicsIgnoreJoint.Create(w,filter);
        b.gravityScale=0.5f;
        b.linearVelocity=new Vector2(1,0);
        w.Simulate(0.25f);
        var row=b.definition;
        if (!Near(row.position,4.25f,0) || !Near(row.linearVelocity,1,0) ||
            !Near(row.gravityScale,0.5f) || row.type!=PhysicsBody.BodyType.Dynamic) return 781;
        row.position=new Vector2(2.1f,0);
        row.linearVelocity=new Vector2(-2,0);
        row.fastRotationAllowed=true;
#if CORE2D
        row.contactRecyclingAllowed=false;
        row.worldDrawing=false;
#endif
#if COUNTS
        row.drawDepth=3;
        var mass=row.massConfiguration;
        mass.mass=4;
        mass.rotationalInertia=17;
        row.massConfiguration=mass;
        row.massOverride=PhysicsBody.MassOverride.Mass;
#endif
        if (!Near(b.position,4.25f,0)) return 782;
        b.definition=row;
        if (!shape.isValid || !Near(b.position,2.1f,0) ||
            !b.fastRotationAllowed || !Near(b.linearVelocity,-2,0)) return 783;
#if CORE2D
        if (b.contactRecyclingAllowed || b.definition.worldDrawing) return 784;
#endif
#if COUNTS
        if (!Near(b.mass,4) || !Near(b.rotationalInertia,2) ||
            !Near(b.definition.massConfiguration.rotationalInertia,17) ||
            !Near(b.definition.drawDepth,3)) return 785;
#endif
        w.Simulate(0.1f);
        if (!Near(b.position,2,0) || !Near(b.linearVelocity,0,0) || w.contactBeginEvents.Length!=1)
            return 786;
        var touch=w.contactBeginEvents[0].contactId;
        row=b.definition;
        row.type=PhysicsBody.BodyType.Static;
        row.position=new Vector2(8,0);
        row.transformWriteMode=PhysicsBody.TransformWriteMode.Off;
#if COUNTS
        row.massOverride=PhysicsBody.MassOverride.RotationalInertia;
#endif
#if CORE2D
        var scripting = typeof(PhysicsBody).Assembly.GetType("Unity.U2D.Physics.Scripting2D");
#else
        var scripting = typeof(PhysicsBody).Assembly.GetType("UnityEngine.LowLevelPhysics2D.PhysicsLowLevelScripting2D");
#endif
        var write=scripting.GetMethod("PhysicsBody_WriteDefinition",
            System.Reflection.BindingFlags.Static | System.Reflection.BindingFlags.NonPublic |
            System.Reflection.BindingFlags.Public);
        write.Invoke(null,new object[]{b,row,true});
        if (!touch.isValid || !Near(b.position,2,0) || b.type!=PhysicsBody.BodyType.Dynamic ||
            b.transformWriteMode!=PhysicsBody.TransformWriteMode.Off) return 787;
#if COUNTS
        if (!Near(b.mass,Mathf.PI) || !Near(b.rotationalInertia,17)) return 788;
#endif
        b.definition=row;
        if (touch.isValid || !shape.isValid || b.type!=PhysicsBody.BodyType.Static ||
            b.awake || !Near(b.position,8,0)) return 789;
        row.type=PhysicsBody.BodyType.Dynamic;
        row.awake=false;
        row.linearVelocity=new Vector2(8,0);
        b.definition=row;
        if (b.awake || !Near(b.linearVelocity,0,0) || !Near(b.mass,Mathf.PI)) return 790;
        row.awake=true;
        row.constraints=(PhysicsBody.BodyConstraints)1;
        row.linearVelocity=new Vector2(3,2);
        b.definition=row;
        w.Simulate(0.25f);
        if (!Near(b.position,8,0.5f) || !Near(b.linearVelocity,0,2)) return 791;
        if (!joint.isValid || b.jointCount!=1 || anchor.jointCount!=1) return 797;
        if (!b.Destroy() || shape.isValid || joint.isValid || anchor.jointCount!=0) return 792;
        var next=w.CreateBody(d);
        b.definition=row;
        if (b.definition.type!=PhysicsBody.BodyType.Static || !Near(next.position,4,0)) return 793;
        return w.Destroy() ? 0 : 794;
    }

    static int LiveDefinition() {
        var cfg=new PhysicsWorldDefinition(false);
        cfg.gravity=Vector2.zero;
        cfg.simulationSubSteps=1;
        cfg.simulationWorkers=1;
        cfg.drawThickness=2;
        var w=PhysicsWorld.Create(cfg);
        var d=new PhysicsBodyDefinition(false);
        d.type=PhysicsBody.BodyType.Dynamic;
        var b=w.CreateBody(d);
        b.mass=1;
        w.Simulate(0.125f);
        b.awake=false;
        w.gravity=new Vector2(0,-2);
        w.contactDamping=0.625f;
        var row=w.definition;
        if (!Near(row.contactDamping,0.625f) || !Near(row.gravity,0,-2) ||
            !Near(row.drawThickness,2) || row.simulationWorkers!=1) return 767;
        row.gravity=new Vector2(0,-4);
        row.simulationSubSteps=2;
        row.maximumLinearSpeed=1.5f;
        row.drawThickness=3;
        row.sleepingAllowed=false;
        row.contactFilterCallbacks=true;
        row.transformPlane=PhysicsWorld.TransformPlane.XZ;
        if (b.awake || w.simulationSubSteps!=1 || !Near(w.gravity,0,-2)) return 768;
#if COUNTS
        definitionEvents=0;
        PhysicsEvents.WorldTransformPlaneChange+=DefinitionPlane;
        row.bouncePropagation=true;
        row.bounceIterations=7;
#endif
        w.definition=row;
#if COUNTS
        PhysicsEvents.WorldTransformPlaneChange-=DefinitionPlane;
        if (definitionEvents!=1 || !w.bouncePropagation || w.bounceIterations!=7) return 769;
#endif
        var after=w.definition;
        if (!b.isValid || !b.awake || w.sleepingAllowed || !w.contactFilterCallbacks ||
            !Near(w.lastSimulationDeltaTime,0.125f) || !Near(after.drawThickness,3) ||
            !Near(after.maximumLinearSpeed,1.5f) || after.simulationSubSteps!=2 ||
            after.transformPlane!=PhysicsWorld.TransformPlane.XZ) return 770;
        w.Simulate(0.5f);
        if (!Near(b.linearVelocity,0,-1.5f) || !Near(b.position,0,-0.625f)) return 771;
        if (!Near(cfg.gravity,0,0) || !Near(cfg.drawThickness,2)) return 772;
        // The snapshot restoration helper writes extensions without replacing
        // the restored solver configuration or the live body collection.
#if CORE2D
        var scripting = typeof(PhysicsWorld).Assembly.GetType("Unity.U2D.Physics.Scripting2D");
#else
        var scripting = typeof(PhysicsWorld).Assembly.GetType("UnityEngine.LowLevelPhysics2D.PhysicsLowLevelScripting2D");
#endif
        var write=scripting.GetMethod("PhysicsWorld_WriteDefinition",
            System.Reflection.BindingFlags.Static | System.Reflection.BindingFlags.NonPublic |
            System.Reflection.BindingFlags.Public);
        write.Invoke(null,new object[]{w,cfg,true});
        if (w.simulationSubSteps!=1 || !Near(w.definition.drawThickness,2) ||
            w.transformPlane!=PhysicsWorld.TransformPlane.XY || w.contactFilterCallbacks ||
            !Near(w.gravity,0,-4) || !Near(w.maximumLinearSpeed,1.5f) ||
            w.sleepingAllowed || !Near(w.contactDamping,0.625f) ||
            !b.isValid || !Near(b.position,0,-0.625f)) return 780;
        if (!w.Destroy() || b.isValid) return 773;
        var replacement=PhysicsWorld.Create(cfg);
        w.definition=row;
        if (w.isValid || !Near(w.definition.gravity,0,-9.81f) ||
            !Near(replacement.gravity,0,0) || !replacement.Destroy()) return 774;
        return WorkerMotion(cfg);
    }

    static int WorkerMotion(PhysicsWorldDefinition cfg) {
        var w=PhysicsWorld.Create(cfg);
        w.simulationWorkers=2;
        int n=w.simulationWorkers;
        if (n<1 || n>2 || w.definition.simulationWorkers!=n) return 775;
#if POOL_1
        if (n!=1) return 795;
#elif POOL_2
        if (n!=2) return 796;
#endif
        w.simulationWorkers=65;
        if (w.simulationWorkers!=n) return 776;
        w.simulationWorkers=0;
        if (w.simulationWorkers!=1) return 777;
        var d=new PhysicsBodyDefinition(false);
        d.type=PhysicsBody.BodyType.Dynamic;
        var bodies=new PhysicsBody[517];
        for (int i=0;i<bodies.Length;i++) {
            d.position=new Vector2(i,0);
            var b=w.CreateBody(d);
            b.linearVelocity=new Vector2(1,i%3);
            bodies[i]=b;
        }
        w.Simulate(0.125f);
        w.simulationWorkers=n;
        w.Simulate(0.125f);
        for (int i=0;i<bodies.Length;i++)
            if (!Near(bodies[i].position,i+0.25f,0.25f*(i%3))) return 778;
        if (!w.Destroy() || w.simulationWorkers!=0) return 779;
        return 0;
    }

    static int ContactTuning() {
        var cfg = new PhysicsWorldDefinition(false);
        cfg.gravity = Vector2.zero;
        cfg.simulationSubSteps = 1;
        cfg.contactFrequency = 4;
        cfg.contactDamping = 0.4f;
        cfg.contactSpeed = 20;
        // Radius-one pair with a 0.2 overlap and h=1/40. For x=2*pi*f*h
        // the fraction removed from rest is x^2/(1+2*damping*x+x^2).
        float[] motion = {0.08811049f,0.04161232f,0.02085287f,0.14231991f,
                          0.005f,0,0,0.08113592f,0.01f};
        for (int mode=0;mode<motion.Length;mode++) {
            var w = PhysicsWorld.Create(cfg);
            if (!Near(w.contactFrequency,4) || !Near(w.contactDamping,0.4f) ||
                !Near(w.contactSpeed,20)) return 740;
            if (mode==0) {
                w.contactFrequency=-1;
                w.contactDamping=float.NaN;
                w.contactSpeed=float.PositiveInfinity;
                if (!Near(w.contactFrequency,4) || !Near(w.contactDamping,0.4f) ||
                    !Near(w.contactSpeed,20)) return 741;
            }
            if (mode==2) w.contactDamping=5;
            if (mode==3) {
                w.contactFrequency=16;
                w.contactDamping=0;
                if (!Near(w.contactFrequency,16) || !Near(w.contactDamping,0)) return 742;
            }
            if (mode==4 || mode==8) w.contactSpeed=0.2f;
            if (mode==5) w.contactSpeed=0;
            if (mode==6) w.contactFrequency=0;
            if (mode==8) w.simulationSubSteps=2;
            var def=new PhysicsBodyDefinition(false);
            if (mode==1) def.type=PhysicsBody.BodyType.Dynamic;
            var a=w.CreateBody(def);
            a.CreateShape(CircleGeometry.Create(1));
            def.type=PhysicsBody.BodyType.Dynamic;
            def.position=new Vector2(1.8f,0);
            var b=w.CreateBody(def);
            b.CreateShape(CircleGeometry.Create(1));
            if (mode==7) b.linearVelocity=new Vector2(-1,0);
            w.Simulate(mode==8 ? 0.05f : 0.025f);
            if (!Near(b.position.x-a.position.x,1.8f+motion[mode]) ||
                !Near(a.position,mode==1 ? -motion[mode]*0.5f : 0,0)) return 743+mode;
            // Bias moves transforms only. It must not launch a resting pair.
            if (!Near(a.linearVelocity,0,0) || !Near(b.linearVelocity,0,0)) return 752;
            if (!w.Destroy()) return 753;
            w.contactFrequency=1;
            w.contactDamping=2;
            w.contactSpeed=3;
            if (w.contactFrequency!=0 || w.contactDamping!=0 || w.contactSpeed!=0) return 754;
        }
        return 0;
    }

    static int WarmStarts() {
        var cfg=new PhysicsWorldDefinition(false);
        cfg.simulationSubSteps=1;
        cfg.gravity=new Vector2(0,-10);
        float coldContact=0, coldJoint=0;
        for (int i=0;i<2;i++) {
            var w=PhysicsWorld.Create(cfg);
            if (!w.warmStartingAllowed) return 727;
            w.warmStartingAllowed=i==1;
            if (w.warmStartingAllowed!=(i==1)) return 728;
            var d=new PhysicsBodyDefinition(false);
            var ground=w.CreateBody(d);
            // Different radii give a stable sweep order across handle reuse.
            ground.CreateShape(CircleGeometry.Create(1.5f));
            d.type=PhysicsBody.BodyType.Dynamic;
            d.position=new Vector2(0,2.5f);
            var lower=w.CreateBody(d);
            lower.CreateShape(CircleGeometry.Create(1));
            lower.mass=1;
            d.position=new Vector2(0,4);
            var upper=w.CreateBody(d);
            upper.CreateShape(CircleGeometry.Create(0.5f));
            upper.mass=1;

            // A hanging chain and a stack share the world but no bodies.
            d.type=PhysicsBody.BodyType.Static;
            d.position=new Vector2(5,0);
            var end=w.CreateBody(d);
            d.type=PhysicsBody.BodyType.Dynamic;
            for(int n=1;n<=6;n++) {
                d.position=new Vector2(5,-n);
                var link=w.CreateBody(d);
                link.mass=1;
                var joint=PhysicsDistanceJointDefinition.defaultDefinition;
                joint.bodyA=end;
                joint.bodyB=link;
                joint.distance=1;
                PhysicsDistanceJoint.Create(w,joint);
                end=link;
            }
            w.Simulate(0.01f);
            w.Simulate(0.01f);
            if(i==0) {
                coldContact=Mathf.Abs(upper.linearVelocity.y);
                coldJoint=Mathf.Abs(end.linearVelocity.y);
            } else {
                if (Mathf.Abs(upper.linearVelocity.y)>=coldContact-0.001f) return 729;
                if (Mathf.Abs(end.linearVelocity.y)>=coldJoint-0.001f) return 730;
                // Removing the top body must not leave an impulse on the lower body.
                upper.Destroy();
                w.Simulate(0.01f);
                if (!Near(lower.linearVelocity,0,0)) return 731;
            }
            if (!w.Destroy()) return 732;
        }
        return 0;
    }

    static int ContactReuse() {
        var cfg = new PhysicsWorldDefinition(false);
        cfg.gravity = Vector2.zero;
        cfg.simulationSubSteps = 1;
        cfg.contactRecycleDistance = 0.04f;
        for (int mode=0;mode<10;mode++) {
            var w = PhysicsWorld.Create(cfg);
            if (!Near(w.contactRecycleDistance,0.04f)) return 713;
            w.contactRecycleDistance = -2;
            if (!Near(w.contactRecycleDistance,0.04f)) return 714;

            var def = new PhysicsBodyDefinition(false);
            var wall = w.CreateBody(def);
            var a = wall.CreateShape(CircleGeometry.Create(1));
            a.contactEvents = true;
            def.type = PhysicsBody.BodyType.Dynamic;
            def.position = new Vector2(2,0);
#if CORE2D
            def.contactRecyclingAllowed = mode!=2;
            if (mode==3) wall.contactRecyclingAllowed=false;
#else
            if (mode==2 || mode==3) w.contactRecycleDistance=0;
#endif
            var ball=w.CreateBody(def);
            ball.CreateShape(CircleGeometry.Create(1));
#if CORE2D
            if (wall.contactRecyclingAllowed!=(mode!=3) || ball.contactRecyclingAllowed!=(mode!=2)) return 715;
#endif
            w.Simulate(0.1f);
            if (w.contactBeginEvents.Length!=1) return 716;
            var id=w.contactBeginEvents[0].contactId;
            if (mode==7) {
                // The AABBs separate before the original reference expires.
                // A stored positive separation must not act like a spring.
                ball.linearVelocity=new Vector2(0.25f,0);
                w.Simulate(0.1f);
                if (!id.isValid || !Near(id.contact.manifold.points[0].separation,0.025f) ||
                    !Near(ball.position,2.025f,0) || !Near(ball.linearVelocity,0.25f,0)) return 733;
                w.Simulate(0.1f);
                if (id.isValid || w.contactEndEvents.Length!=1 || !Near(ball.position,2.05f,0)) return 734;
                if (!w.Destroy()) return 735;
                continue;
            }
            if (mode==1) w.contactRecycleDistance = 0;
            if (mode==4) w.contactRecycleDistance = 0.01f;
            if (mode==5) {
                // Rotation alone invalidates the reference even if distance
                // plus angular sweep remains under the travel limit.
                w.contactRecycleDistance=1;
                ball.angularVelocity=3;
            }
            if (mode==8 || mode==9) ball.angularVelocity=0.3f;
            if (mode==9) w.contactRecycleDistance=0.07f;
            // Centre spacing 2 and rotation ~0.03 rad. Moving by 0.03
            // along the tangent makes the translation magnitude ~0.03
            // in either shape's frame. Angular sweep adds another 0.03.
            ball.linearVelocity=new Vector2(-0.02f,mode>=8 ? 0.3f : 0.2f);
            w.Simulate(0.1f);
            if (!id.isValid || w.contactBeginEvents.Length!=0) return 717;
            var patch=id.contact.manifold;
            if (mode==9) {
                if (Mathf.Abs(patch.normal.y)>1e-5f || !patch.points[0].persisted) return 737;
            } else if (mode==0 || mode==6) {
                if (Mathf.Abs(patch.normal.y)>1e-5f || !Near(patch.points[0].separation,-0.002f) ||
                    !patch.points[0].persisted) return 718;
                // Small increments add up relative to the original manifold.
                ball.linearVelocity=new Vector2(-0.02f,0.25f);
                if (mode==6) w.contactRecycleDistance=0.08f;
                w.Simulate(0.1f);
                if (!id.isValid || (Mathf.Abs(id.contact.manifold.normal.y)>0.02f)!=(mode==0)) return 719;
            } else if (Mathf.Abs(patch.normal.y)<0.009f) return mode==8 ? 736 : 720+mode;
            if (!w.Destroy()) return 726;
        }
        return 0;
    }

    static int ContinuousMotion() {
        var cfg = new PhysicsWorldDefinition(false);
        if (!cfg.continuousAllowed) return 682;
        cfg.gravity = Vector2.zero;
        cfg.simulationSubSteps = 1;
        cfg.continuousAllowed = false;
        var w = PhysicsWorld.Create(cfg);
        if (w.continuousAllowed) return 683;
        var body = new PhysicsBodyDefinition(false);
        var barrier = w.CreateBody(body);
        var solid = barrier.CreateShape(PolygonGeometry.CreateBox(new Vector2(0.1f,4)));
        body.type = PhysicsBody.BodyType.Dynamic;
        body.position = new Vector2(-4,0);
        body.collisionThreshold = 0.75f;
        var ball = w.CreateBody(body);
        var shell = ball.CreateShape(CircleGeometry.Create(0.25f));
        shell.contactEvents = shell.hitEvents = true;
        if (ball.fastCollisionsAllowed || ball.collisionThreshold!=0.75f) return 684;
        ball.collisionThreshold = 0.5f;
        ball.collisionThreshold = -1;
        ball.collisionThreshold = 1.5f;
        if (ball.collisionThreshold!=0.5f) return 685;
        ball.linearVelocity = new Vector2(80,0);
        w.Simulate(0.1f);
        if (!Near(ball.position,4,0)) return 686;
        w.continuousAllowed = true;
        ball.position = new Vector2(-4,0);
        w.Simulate(0.1f);
        // The fast pass limits the transform. The following solver step
        // handles penetration and velocity.
        if (!w.continuousAllowed || !Near(ball.position,-0.295f,0) ||
            !Near(ball.linearVelocity,80,0)) return 687;
        w.Simulate(0.1f);
        if (!Near(ball.linearVelocity,0,0) || ball.position.x > -0.294f ||
            w.contactBeginEvents.Length!=1 || w.contactHitEvents.Length!=1) return 704;
        var nearer = new PhysicsBodyDefinition(false);
        nearer.position = new Vector2(2,0);
        var other = w.CreateBody(nearer);
        other.CreateShape(PolygonGeometry.CreateBox(new Vector2(0.1f,4)));
        ball.position = new Vector2(4,0);
        ball.linearVelocity = new Vector2(-80,0);
        w.Simulate(0.1f);
        if (!Near(ball.position,2.295f,0)) return 705;
        other.Destroy();
        ball.linearVelocity = new Vector2(80,0);
        ball.position = new Vector2(-4,0);
        barrier.type = PhysicsBody.BodyType.Kinematic;
        w.Simulate(0.1f);
        if (!Near(ball.position,4,0)) return 688;
        ball.position = new Vector2(-4,0);
        ball.fastCollisionsAllowed = true;
        barrier.linearVelocity = new Vector2(-20,0);
        w.Simulate(0.1f);
        if (!ball.fastCollisionsAllowed || !Near(ball.position,-1.036f,0) ||
            !Near(barrier.position,-2,0)) return 689;
        barrier.linearVelocity = Vector2.zero;
        barrier.position = Vector2.zero;
        ball.position = new Vector2(-4,0);
        barrier.fastCollisionsAllowed = true;
        w.Simulate(0.1f);
        if (!Near(ball.position,4,0)) return 690;
        barrier.fastCollisionsAllowed = false;
        ball.position = new Vector2(-4,0);
        var filter = solid.contactFilter;
        filter.groupIndex = -35;
        solid.contactFilter = filter;
        shell.contactFilter = filter;
        w.Simulate(0.1f);
        if (!Near(ball.position,4,0)) return 691;
        filter.groupIndex = 0;
        solid.contactFilter = filter;
        solid.isTrigger = true;
        solid.triggerEvents = shell.triggerEvents = true;
        ball.position = new Vector2(-4,0);
        w.Simulate(0.1f);
        if (!Near(ball.position,4,0) || w.triggerBeginEvents.Length!=1 ||
            !w.triggerBeginEvents[0].visitorShape.Equals(shell)) return 692;
        w.Simulate(0.1f);
        if (w.triggerEndEvents.Length!=1 || w.triggerBeginEvents.Length!=0) return 693;
        if (!w.Destroy()) return 694;
        cfg.continuousAllowed=true;
        cfg.contactFilterCallbacks=true;
        w=PhysicsWorld.Create(cfg);
        var obstacle = new PhysicsBodyDefinition(false);
        var stop = w.CreateBody(obstacle).CreateShape(PolygonGeometry.CreateBox(new Vector2(0.1f,4)));
        stop.contactFilterCallbacks=true;
        obstacle.position=new Vector2(2,0);
        var behind = w.CreateBody(obstacle).CreateShape(CircleGeometry.Create(0.2f));
        behind.isTrigger=true;
        behind.triggerEvents=true;
        body.fastCollisionsAllowed=true;
        ball=w.CreateBody(body);
        shell=ball.CreateShape(CircleGeometry.Create(0.25f));
        shell.triggerEvents=true;
        var dec = new Decision();
        shell.callbackTarget=dec;
        ball.linearVelocity=new Vector2(80,0);
        w.Simulate(0.1f);
        if (!ball.fastCollisionsAllowed || !Near(ball.position,4,0) || dec.filters!=1 ||
            dec.seen!=w || dec.a!=stop || dec.b!=shell || w.triggerBeginEvents.Length!=1) return 695;
        ball.position=new Vector2(-4,0);
        dec.allow=true;
        dec.cancel=true;
#if COUNTS
        w.preContactCallbacks=true;
        shell.preContactCallbacks=true;
#else
        w.preSolveCallbacks=true;
        shell.preSolveCallbacks=true;
#endif
        w.Simulate(0.1f);
        if (!Near(ball.position,4,0) || dec.filters!=2 || dec.solves!=1 || !Near(dec.normal,-1,0)) return 696;
        dec.cancel=false;
        ball.position=new Vector2(-4,0);
        w.Simulate(0.1f);
        if (!Near(ball.position,-0.295f,0) || dec.solves!=2 || w.triggerBeginEvents.Length!=0) return 697;
        if (!w.Destroy()) return 698;

        // One glancing pass travels less than the radius but more than half
        // of it. Both endpoints lie outside the two circles.
        w=PhysicsWorld.Create(cfg);
        obstacle.position=Vector2.zero;
        w.CreateBody(obstacle).CreateShape(CircleGeometry.Create(0.5f));
        body.position=new Vector2(-0.2f,0.99f);
        body.collisionThreshold=1f;
        body.fastCollisionsAllowed=false;
        ball=w.CreateBody(body);
        ball.CreateShape(CircleGeometry.Create(0.5f));
        ball.linearVelocity=new Vector2(4,0);
        w.Simulate(0.1f);
        if (!Near(ball.position,0.2f,0.99f)) return 699;
        ball.position=body.position;
        ball.collisionThreshold=0.5f;
        w.Simulate(0.1f);
        if (ball.position.x>=-0.07f || ball.position.x<=-0.12f) return 700;
        if (!w.Destroy()) return 701;

        // A long capsule rotating around an offset centre crosses a circle
        // halfway through the step, without overlap at either endpoint.
        w=PhysicsWorld.Create(cfg);
        obstacle.position=new Vector2(1.2990381f,0.75f);
        w.CreateBody(obstacle).CreateShape(CircleGeometry.Create(0.1f));
        body.position=Vector2.left;
        body.fastRotationAllowed=true;
        ball=w.CreateBody(body);
        ball.CreateShape(CapsuleGeometry.Create(Vector2.left,new Vector2(3,0),0.12f));
        ball.angularVelocity=10;
        w.Simulate(0.1f);
        if (!Near(ball.worldCenterOfMass,0,0) || ball.rotation.direction.y<0.34f ||
            ball.rotation.direction.y>0.41f) return 702;
        if (!w.Destroy()) return 703;

        // A left-to-right segment is solid below, transparent from above.
        w=PhysicsWorld.Create(cfg);
        obstacle.position=Vector2.zero;
        var edge = new ChainSegmentGeometry(SegmentGeometry.Create(
            new Vector2(-3,0),new Vector2(3,0)),new Vector2(-4,0),new Vector2(4,0));
        w.CreateBody(obstacle).CreateShape(edge,PhysicsShapeDefinition.defaultDefinition);
        body.position=new Vector2(0,4);
        ball=w.CreateBody(body);
        ball.CreateShape(CircleGeometry.Create(0.25f));
        ball.linearVelocity=new Vector2(0,-80);
        w.Simulate(0.1f);
        if (!Near(ball.position,0,-4)) return 709;
        ball.linearVelocity=new Vector2(0,80);
        w.Simulate(0.1f);
        if (!Near(ball.position,0,-0.245f)) return 710;
        w.Simulate(0.1f);
        if (ball.position.y > -0.244f || !Near(ball.linearVelocity,0,0)) return 711;
        if (!w.Destroy()) return 712;
        return 0;
    }

    // Static contact at the frequency cap (omega*h=pi/2), damping 10.
    // Repeated gravity loads form a geometric series of spring compression.
    static float GravityCompression(float h, int steps) {
        float x=Mathf.PI/2;
        float residual=1-x*x/(1+x*(20+x));
        return 10*h*h/(x*x)*(1-Mathf.Pow(residual,steps));
    }

    static int Contact() {
        int ccd=ContactReuse();
        if (ccd!=0) return ccd;
        ccd=BodyDefinitionWrite();
        if(ccd!=0) return ccd;
        ccd=LiveDefinition();
        if (ccd!=0) return ccd;
        ccd=ContactTuning();
        if (ccd!=0) return ccd;
#if COUNTS
        ccd=BounceGraph();
        if (ccd!=0) return ccd;
#endif
        ccd=WarmStarts();
        if (ccd!=0) return ccd;
        ccd=ContinuousMotion();
        if (ccd!=0) return ccd;
        var w = PhysicsWorld.defaultWorld;
        w.simulationSubSteps = 1;
        w.maximumLinearSpeed = 100;
        w.bounceThreshold = 0.5f;
        if (!Near(w.bounceThreshold, 0.5f)) return 111;
        var def = PhysicsBodyDefinition.defaultDefinition;
        var floor = w.CreateBody(def);
        var solid = floor.CreateShape(PolygonGeometry.CreateBox(new Vector2(8,1)));
        solid.bounciness = 1;
        def.type = PhysicsBody.BodyType.Dynamic;
        def.position = new Vector2(0,1.25f);
        var ball = w.CreateBody(def);
        var skin = ball.CreateShape(CircleGeometry.Create(0.5f));
        ball.linearVelocity = new Vector2(0,-2);
        w.Simulate(0.2f);
        if (!Near(ball.position,0,1) || !Near(ball.linearVelocity,0,2) ||
            !Near(floor.position,0,0)) return 112;
        var filter = solid.contactFilter;
        filter.groupIndex = -5;
        skin.contactFilter = filter;
        solid.contactFilter = filter;
#if CORE2D
        if (filter.CanContact(skin.contactFilter)) return 113;
#endif
        ball.position = new Vector2(0,1.25f);
        ball.linearVelocity = new Vector2(0,-2);
        w.Simulate(0.2f);
        if (!Near(ball.position,0,0.85f) || !Near(ball.linearVelocity,0,-2)) return 114;
        filter.groupIndex = 0;
        solid.contactFilter = filter;
        skin.contactFilter = filter;
        solid.isTrigger = true;
        w.Simulate(0.1f);
        var visitors = solid.GetTriggerVisitors();
        if (visitors.Length != 1 || !visitors[0].Equals(skin) ||
            !Near(ball.position,0,0.65f) || !Near(ball.linearVelocity,0,-2)) return 115;
        visitors.Dispose();
        ball.position = new Vector2(0,3);
        w.Simulate(0.1f);
        if (solid.GetTriggerVisitors().Length != 0) return 116;
#if COUNTS
        w.contactFilterModeOverride = PhysicsShape.ContactFilterModeOverride.Either;
        w.contactFilterGroupModeOverride = PhysicsShape.ContactFilterGroupModeOverride.Isolate;
        if (w.contactFilterModeOverride != PhysicsShape.ContactFilterModeOverride.Either ||
            w.contactFilterGroupModeOverride != PhysicsShape.ContactFilterGroupModeOverride.Isolate) return 117;
        var oneWay = filter;
        oneWay.contacts = 0UL;
        if (oneWay.CanContact(filter)) return 118;
        skin.contactFilter = oneWay;
        ball.position = new Vector2(0,0.8f);
        w.Simulate(0.1f);
        var hits = solid.GetTriggerVisitors();
        if (hits.Length != 1) return 119;
        hits.Dispose();
        oneWay.groupIndex = 3;
        skin.contactFilter = oneWay;
        w.Simulate(0.1f);
        if (solid.GetTriggerVisitors().Length != 0) return 120;
        w.contactFilterModeOverride = PhysicsShape.ContactFilterModeOverride.Global;
        w.contactFilterGroupModeOverride = PhysicsShape.ContactFilterGroupModeOverride.Global;
#endif
        if (!ball.Destroy() || !floor.Destroy() || !w.isEmpty) return 121;
        // Equal masses approaching each other exchange velocities, including
        // when the collision is in the first half of the simulated frame.
        w.simulationSubSteps = 2;
        var left = w.CreateBody(def);
        var right = w.CreateBody(def);
        left.position = new Vector2(-0.6f,0);
        right.position = new Vector2(0.6f,0);
        var rubber = left.CreateShape(CircleGeometry.Create(0.5f));
        rubber.bounciness = 1;
        right.CreateShape(CircleGeometry.Create(0.5f));
        left.linearVelocity = new Vector2(2,0);
        right.linearVelocity = new Vector2(-2,0);
        w.Simulate(0.2f);
        if (!Near(left.linearVelocity,-2,0) || !Near(right.linearVelocity,2,0) ||
            !Near(left.position,-0.7f,0) || !Near(right.position,0.7f,0)) return 134;
        left.Destroy();
        right.Destroy();

        // With h=1/120 and capped static omega*h=pi/2, gravity compresses the
        // spring by g*h^2/(pi/2)^2 at equilibrium. After 60 substeps the
        // geometric residual is (1-x^2/(1+x*(20+x)))^60 with x=pi/2.
        var ground = w.CreateBody(PhysicsBodyDefinition.defaultDefinition);
        ground.CreateShape(SegmentGeometry.Create(new Vector2(-3,0),new Vector2(3,0)));
        var resting = w.CreateBody(def);
        resting.position = new Vector2(0,0.5f);
        var sole = resting.CreateShape(CircleGeometry.Create(0.5f));
        sole.bounciness = 1;
        w.gravity = new Vector2(0,-10);
        for (int frame=0;frame<30;frame++) w.Simulate(1f/60);
        if (!Near(resting.position,0,0.5f-GravityCompression(1f/120,60)) || !Near(resting.linearVelocity,0,0)) return 135;
        w.gravity = Vector2.zero;
        if (!resting.Destroy() || !ground.Destroy() || !w.isEmpty) return 136;
        // The last resting pair was destroyed before the next simulation.
        // The player reports one end with the original (now stale) handles.
        w.Simulate(1f/60);
        if (w.contactEndEvents.Length!=1 || w.contactEndEvents[0].contactId.isValid ||
            w.contactEndEvents[0].shapeA.isValid || w.contactEndEvents[0].shapeB.isValid) return 163;
        w.gravity = new Vector2(0,-3);
        w.simulationSubSteps = 2;
        w.Reset();
        if (!w.isValid || !w.isDefaultWorld || !w.isEmpty || w.contactEndEvents.Length!=0 ||
            w.bodyUpdateEvents.Length!=0 || w.lastSimulationTimestamp!=0 || w.lastSimulationDeltaTime!=0 ||
            !Near(w.gravity,0,-3) || w.simulationSubSteps!=2) return 707;
        var live=w.CreateBody(def);
        if (resting.isValid || ground.isValid || !live.isValid || !live.Destroy()) return 708;
        return ContactEvents();
    }

    static int ContactEvents() {
        var w = PhysicsWorld.defaultWorld;
        w.simulationSubSteps = 1;
        w.gravity = Vector2.zero;
        w.contactHitEventThreshold = 1.5f;
        if (!Near(w.contactHitEventThreshold,1.5f)) return 141;
        var def = PhysicsBodyDefinition.defaultDefinition;
        var wall = w.CreateBody(def);
        var a = wall.CreateShape(CircleGeometry.Create(1));
        def.type = PhysicsBody.BodyType.Dynamic;
        def.position = new Vector2(2.1f,0);
        var ball = w.CreateBody(def);
        var b = ball.CreateShape(CircleGeometry.Create(1));
        wall.SetContactEvents(false);
        wall.SetHitEvents(true);
        b.hitEvents = false;
        b.contactEvents = true;
        if (a.contactEvents || !a.hitEvents || !b.contactEvents || b.hitEvents) return 142;
        ball.linearVelocity = new Vector2(-2,0);
        w.Simulate(0.1f);
        var contacts = a.GetContacts(Unity.Collections.Allocator.Persistent);
        var fromBody = ball.GetContacts();
        if (contacts.Length!=1) return 143;
        if (fromBody.Length!=1) return 159;
        if (w.contactBeginEvents.Length!=1) return 160;
        if (w.contactEndEvents.Length!=0) return 161;
        if (w.contactHitEvents.Length!=1) return 162;
        var c = contacts[0];
        var key = c.contactId;
        var begin = w.contactBeginEvents[0];
        if (!key.isValid || !key.Equals(fromBody[0].contactId) || !key.Equals(begin.contactId) ||
            !begin.shapeA.Equals(c.shapeA) || !begin.shapeB.Equals(c.shapeB)) return 144;
        var normal = c.shapeA.Equals(a) ? 1 : -1;
        var manifold = key.contact.manifold;
        if (!Near(manifold.normal,normal,0) || manifold.pointCount!=1) return 145;
        var p = manifold.points[0];
        if (p.persisted || !Near(p.separation,-0.1f) || !Near(p.normalVelocity,-2) ||
            !Near(p.normalImpulse,2*Mathf.PI) || !Near(p.totalNormalImpulse,p.normalImpulse)) return 146;
#if !COUNTS
        if (!Near(p.point,0.95f,0)) return 158;
#endif
        var hit = w.contactHitEvents[0];
        if (!key.Equals(hit.contactId) || !Near(hit.approachSpeed,2) ||
            !Near(hit.normal,normal,0) || !Near(hit.point,0.95f,0)) return 147;
#if COUNTS
        if (!begin.firstGroup || !Near(p.pointA,0.95f+normal*0.05f,0) ||
            !Near(p.pointB,0.95f-normal*0.05f,0)) return 148;
#endif
        fromBody.Dispose();
        if (!Near(ball.position,2,0) || !Near(ball.linearVelocity,0,0)) return 168;
        w.Simulate(0.1f);
        if (!key.isValid) return 149;
        if (!key.contact.manifold.points[0].persisted) return 164;
        if (contacts[0].manifold.points[0].persisted) return 165;
        if (w.contactBeginEvents.Length!=0 || w.contactHitEvents.Length!=0) return 166;
        ball.position = new Vector2(5,0);
        if (key.isValid || a.GetContacts().Length!=0) return 167;
        w.Simulate(0.1f);
        if (key.isValid || a.GetContacts().Length!=0 || w.contactEndEvents.Length!=1 ||
            !key.Equals(w.contactEndEvents[0].contactId)) return 150;
#if COUNTS
        if (!w.contactEndEvents[0].lastGroup) return 151;
#endif
        contacts.Dispose();
        b.contactEvents = false;
        ball.position = new Vector2(2.05f,0);
        ball.linearVelocity = Vector2.left;
        w.Simulate(0.1f);
        var muted = b.GetContacts();
        if (muted.Length!=1 || key.Equals(muted[0].contactId) || w.contactBeginEvents.Length!=0 ||
            w.contactEndEvents.Length!=0 || w.contactHitEvents.Length!=0) return 152;
        muted.Dispose();
        a.isTrigger = true;
        a.triggerEvents = true;
        b.triggerEvents = false;
        ball.position = Vector2.right;
        w.Simulate(0.1f);
        if (!a.triggerEvents || b.triggerEvents || w.triggerBeginEvents.Length!=0 ||
            b.GetContacts().Length!=0 || a.GetTriggerVisitors().Length!=1) return 153;
        ball.position = new Vector2(4,0);
        w.Simulate(0.1f);
        if (w.triggerEndEvents.Length!=0) return 154;
        b.triggerEvents = true;
        ball.position = Vector2.right;
        w.Simulate(0.1f);
        if (w.triggerBeginEvents.Length!=1 || !w.triggerBeginEvents[0].triggerShape.Equals(a) ||
            !w.triggerBeginEvents[0].visitorShape.Equals(b)) return 155;
        ball.position = new Vector2(4,0);
        w.Simulate(0.1f);
        if (w.triggerEndEvents.Length!=1 || w.triggerBeginEvents.Length!=0 ||
            !w.triggerEndEvents[0].visitorShape.Equals(b)) return 156;
        if (!ball.Destroy() || !wall.Destroy()) return 157;
        return WorldEvents();
    }

    static PhysicsQuery.ShapeSweep Travel(Vector2 from, Vector2 to) {
        var s=default(PhysicsQuery.ShapeSweep);
        s.positionStart=from;
        s.positionEnd=to;
        s.rotationStart=new PhysicsRotate(Vector2.right);
        s.rotationEnd=s.rotationStart;
        return s;
    }

    static int ImpactQueries(bool scaled=false) {
        var input=default(PhysicsQuery.TimeOfImpactInput);
        var circle=new PhysicsShape.ShapeProxy(CircleGeometry.Create(0.5f));
        input.shapeProxyA=circle;
        input.shapeProxyB=circle;
        input.shapeSweepA=Travel(Vector2.zero,new Vector2(2,0));
        input.shapeSweepB=Travel(new Vector2(6,0),new Vector2(-2,0));
        input.maxFraction=1;
        var hit=PhysicsQuery.ShapeTimeOfImpact(input);
        if (scaled) return (int)hit.impactState==3 && Near(hit.fraction,0.50125f) ? 0 : 704;
        if ((int)hit.impactState!=3 || !Near(hit.fraction,0.5005f) ||
            !Near(hit.normal,1,0) || !Near(hit.point,1.4985f,0)) return 289;
        input.maxFraction=0.25f;
        var early=PhysicsQuery.ShapeTimeOfImpact(input);
        if ((int)early.impactState!=4 || !Near(early.fraction,0.25f)) return 290;
        input.maxFraction=1;
        input.shapeSweepB=Travel(Vector2.zero,Vector2.left);
        var overlap=PhysicsQuery.ShapeTimeOfImpact(input);
        if ((int)overlap.impactState!=2 || !Near(overlap.fraction,0)) return 291;
        input.shapeProxyA=new PhysicsShape.ShapeProxy(PolygonGeometry.CreateBox(new Vector2(4,0.5f)));
        var spin=Travel(Vector2.zero,Vector2.zero);
        spin.rotationEnd=new PhysicsRotate(Vector2.up);
        input.shapeSweepA=spin;
        var offset=Travel(new Vector2(3,1.5f),new Vector2(3,1.5f));
        offset.localCOM=new Vector2(3,0);
        input.shapeSweepB=offset;
        var turned=PhysicsQuery.ShapeTimeOfImpact(input);
        if ((int)turned.impactState!=3 || turned.fraction<0.62f || turned.fraction>0.65f ||
            turned.normal.x>-0.85f || turned.normal.y<0.48f || turned.normal.y>0.51f) return 292;
        input.shapeSweepA=offset;
        input.shapeSweepB=spin;
        input.shapeProxyB=input.shapeProxyA;
        input.shapeProxyA=circle;
        var flipped=PhysicsQuery.ShapeTimeOfImpact(input);
        if ((int)flipped.impactState!=3 || !Near(flipped.fraction,turned.fraction) ||
            !Near(flipped.normal,-turned.normal.x,-turned.normal.y)) return 293;
        return 0;
    }

    static int PairQueries(PhysicsShape ball,PhysicsShape block) {
        var a=PhysicsTransform.identity;
        var b=PhysicsTransform.identity;
        a.position=new Vector2(1,3);
        b.position=new Vector2(1,3.75f);
        var c=CircleGeometry.Create(0.5f);
        var cap=CapsuleGeometry.Create(Vector2.left,Vector2.right,0.5f);
        var box=PolygonGeometry.CreateBox(new Vector2(2,1));
        var seg=SegmentGeometry.Create(new Vector2(2,0),new Vector2(-2,0));
        var edge=new ChainSegmentGeometry(seg,new Vector2(3,0),new Vector2(-3,0));
        var hit=PhysicsQuery.CircleAndCircle(c,a,c,b);
        if (hit.pointCount!=1 || !Near(hit.normal,0,1)) return 274;
        var pt=hit.points[0];
        if (!Near(pt.separation,-0.25f) ||
            !Near(pt.anchorA,0,0.375f) || !Near(pt.anchorB,0,-0.375f) ||
            pt.persisted || !Near(pt.totalNormalImpulse,0)) return 275;
#if COUNTS
        if (!Near(pt.pointA,1,3.5f) || !Near(pt.pointB,1,3.25f)) return 276;
#else
        if (!Near(pt.point,1,3.375f)) return 276;
#endif
        if (PhysicsQuery.CapsuleAndCircle(cap,a,c,b).pointCount!=1 ||
            PhysicsQuery.PolygonAndCircle(box,a,c,b).pointCount!=1) return 277;
        var parallel=PhysicsQuery.PolygonAndPolygon(box,a,box,b);
        if (parallel.pointCount!=2 || !Near(parallel.normal,0,1) ||
            !Near(parallel.points[1].separation,-0.25f)) return 278;
        if (PhysicsQuery.PolygonAndCapsule(box,a,cap,b).pointCount!=2 ||
            PhysicsQuery.CapsuleAndCapsule(cap,a,cap,b).pointCount!=2) return 279;
        b.position=new Vector2(1,4.01f);
        var almost=PhysicsQuery.CircleAndCircle(c,a,c,b);
        if (almost.pointCount!=1 || !Near(almost.points[0].separation,0.01f)) return 280;
        b.position=new Vector2(1,4.03f);
        if (PhysicsQuery.CircleAndCircle(c,a,c,b).pointCount!=0) return 281;
        b.position=new Vector2(1,3.25f);
        if (PhysicsQuery.SegmentAndCircle(seg,a,c,b).pointCount!=1 ||
            PhysicsQuery.SegmentAndCapsule(seg,a,cap,b).pointCount!=2 ||
            PhysicsQuery.SegmentAndPolygon(seg,a,box,b).pointCount!=2) return 282;
        if (PhysicsQuery.ChainSegmentAndCircle(edge,a,c,b).pointCount!=1 ||
            PhysicsQuery.ChainSegmentAndCapsule(edge,a,cap,b).pointCount!=2 ||
            PhysicsQuery.ChainSegmentAndPolygon(edge,a,box,b).pointCount!=2) return 283;
#if COUNTS
        if (!Near(PhysicsQuery.CircleAndSegment(c,b,seg,a).normal,0,-1) ||
            !Near(PhysicsQuery.PolygonAndSegment(box,b,seg,a).normal,0,-1) ||
            !Near(PhysicsQuery.CapsuleAndSegment(cap,b,seg,a).normal,0,-1) ||
            !Near(PhysicsQuery.CircleAndPolygon(c,b,box,a).normal,0,-1) ||
            !Near(PhysicsQuery.CircleAndCapsule(c,b,cap,a).normal,0,-1) ||
            !Near(PhysicsQuery.CapsuleAndPolygon(cap,b,box,a).normal,0,-1)) return 284;
#endif
        b.position=new Vector2(1,2.8f);
        if (PhysicsQuery.ChainSegmentAndCircle(edge,a,c,b).pointCount!=0 ||
            PhysicsQuery.SegmentAndCircle(seg,a,c,b).pointCount!=1) return 285;
        b.position=new Vector2(3.1f,3.2f);
        if (PhysicsQuery.ChainSegmentAndCircle(edge,a,c,b).pointCount!=0 ||
            PhysicsQuery.SegmentAndCircle(seg,a,c,b).pointCount!=1) return 286;
        b.position=new Vector2(2.5f,3);
        var attached=PhysicsQuery.ShapeAndShape(ball,a,block,b);
        if (attached.pointCount!=1 || !Near(attached.normal,1,0) ||
            !Near(attached.points[0].separation,-0.5f) || ball.GetContacts().Length!=0) return 287;
        a.rotation=new PhysicsRotate(Vector2.up);
        b.position=new Vector2(0.75f,3);
        if (!Near(PhysicsQuery.SegmentAndCircle(seg,a,c,b).normal,-1,0)) return 288;
        return 0;
    }

    sealed class Receiver : PhysicsCallbacks.IBodyUpdateCallback, PhysicsCallbacks.IJointThresholdCallback,
        PhysicsCallbacks.IContactCallback, PhysicsCallbacks.ITriggerCallback {
        public int moves, begins, ends, enters, exits, breaks;
        public PhysicsBody body;
        public PhysicsJoint joint;
        public PhysicsShape first, second;
        public float x;
        public bool detachSecond;
        public void OnBodyUpdate2D(PhysicsEvents.BodyUpdateEvent update) {
            ++moves;
            body=update.body;
            x=update.transform.position.x;
        }
        public void OnJointThreshold2D(PhysicsEvents.JointThresholdEvent hit) {
            ++breaks;
            joint=hit.joint;
        }
        public void OnContactBegin2D(PhysicsEvents.ContactBeginEvent hit) {
            ++begins;
            first=hit.shapeA;
            second=hit.shapeB;
            if (detachSecond) second.callbackTarget=null;
        }
        public void OnContactEnd2D(PhysicsEvents.ContactEndEvent hit) { ++ends; }
        public void OnTriggerBegin2D(PhysicsEvents.TriggerBeginEvent hit) {
            ++enters;
            first=hit.triggerShape;
            second=hit.visitorShape;
        }
        public void OnTriggerEnd2D(PhysicsEvents.TriggerEndEvent hit) { ++exits; }
    }
    static int phase;
    static PhysicsBody tracked;
    static void BeforeStep(PhysicsWorld w, float dt) {
        if (tracked.world==w && Near(dt,0.1f) && phase==0) {
            phase=1;
            tracked.linearVelocity=new Vector2(2,0);
        }
    }
    static void AfterStep(PhysicsWorld w, float dt) {
        if (phase==1 && tracked.world==w && Near(dt,0.1f) && Near(tracked.position,0.2f,0))
            phase=2;
    }
    sealed class Decision : PhysicsCallbacks.IContactFilterCallback,
#if COUNTS
        PhysicsCallbacks.IPreContactCallback
#else
        PhysicsCallbacks.IPreSolveCallback
#endif
    {
        public int filters, solves;
        public bool allow, cancel;
        public PhysicsWorld seen;
        public PhysicsShape a,b;
        public Vector2 normal;
        public bool OnContactFilter2D(PhysicsEvents.ContactFilterEvent ev) {
            ++filters;
            seen=ev.physicsWorld;
            a=ev.shapeA;
            b=ev.shapeB;
            return allow && a.isValid && b.isValid;
        }
#if COUNTS
        public bool rotate;
        public void OnPreContact2D(ref PhysicsEvents.PreContactEvent ev) {
            ++solves;
            normal=ev.manifold.normal;
            if (cancel) ev.Cancel();
            if (rotate) ev.manifold.normal=Vector2.up;
        }
#else
        public bool OnPreSolve2D(PhysicsEvents.PreSolveEvent ev) {
            ++solves;
            normal=ev.normal;
            return !cancel;
        }
#endif
    }

    static int ContactDecisions(PhysicsWorldDefinition cfg) {
        cfg.contactFilterCallbacks=true;
        var w=PhysicsWorld.Create(cfg);
        var bd=PhysicsBodyDefinition.defaultDefinition;
        var wall=w.CreateBody(bd);
        var a=wall.CreateShape(CircleGeometry.Create(1));
        bd.type=PhysicsBody.BodyType.Dynamic;
        bd.position=new Vector2(2.1f,0);
        var ball=w.CreateBody(bd);
        var b=ball.CreateShape(CircleGeometry.Create(1));
        var dec=new Decision();
        b.callbackTarget=dec;
        a.contactFilterCallbacks=true;
        if (!w.contactFilterCallbacks || !a.contactFilterCallbacks || b.contactFilterCallbacks) return 390;
        ball.linearVelocity=new Vector2(-2,0);
        w.Simulate(0.1f);
        if (dec.filters!=1 || dec.seen!=w || !(dec.a==a && dec.b==b || dec.a==b && dec.b==a)) return 391;
        if (w.contactBeginEvents.Length!=0 || !Near(ball.position,1.9f,0) || !Near(ball.linearVelocity,-2,0)) return 392;
        w.contactFilterCallbacks=false;
#if COUNTS
        w.preContactCallbacks=true;
        b.preContactCallbacks=true;
        if (!w.preContactCallbacks || !b.preContactCallbacks || a.preContactCallbacks) return 393;
#else
        w.preSolveCallbacks=true;
        b.preSolveCallbacks=true;
        if (!w.preSolveCallbacks || !b.preSolveCallbacks || a.preSolveCallbacks) return 393;
#endif
        dec.cancel=true;
        w.Simulate(0.1f);
        if (dec.filters!=1 || dec.solves!=1 || !Near(Mathf.Abs(dec.normal.x),1)) return 394;
        if (w.contactBeginEvents.Length!=0 || !Near(ball.position,1.7f,0) || !Near(ball.linearVelocity,-2,0)) return 395;
        dec.cancel=false;
        dec.allow=true;
        w.contactFilterCallbacks=true;
#if COUNTS
        dec.rotate=true;
        w.Simulate(0.1f);
        if (w.contactBeginEvents.Length!=1 || !Near(ball.linearVelocity.x,-2) ||
            !Near(w.contactBeginEvents[0].contactId.contact.manifold.normal,0,1)) return 396;
        ball.position=new Vector2(1.7f,0);
        dec.rotate=false;
#endif
        w.Simulate(0.1f);
        // The allowed step starts overlapped by 0.3 with velocity -2.
        // Displacement = (0.3*x^2 - 0.2)/(1+x*(20+x)), x=pi/2.
        if (dec.filters<2 || dec.solves<2 || w.contactBeginEvents.Length!=1 ||
            !Near(ball.position.x,1.7154865f) || !Near(ball.linearVelocity.x,0)) return 397;
        ball.position=Vector2.right;
        a.isTrigger=true;
        dec.allow=false;
        var previous=dec.solves;
        w.Simulate(0.1f);
        if (w.triggerBeginEvents.Length!=0 || dec.solves!=previous) return 398;
        dec.allow=true;
        w.Simulate(0.1f);
        if (w.triggerBeginEvents.Length!=1 || dec.solves!=previous) return 399;
        w.Destroy();
        return 0;
    }
    public static void BindEphemeral() {
        tracked=PhysicsWorld.defaultWorld.CreateBody(PhysicsBodyDefinition.defaultDefinition);
        tracked.callbackTarget=new Receiver();
    }
    public static int CheckEphemeral() {
        if (!tracked.isValid || tracked.callbackTarget!=null) return 401;
        return tracked.Destroy()?0:402;
    }
    static int CallbackTest(PhysicsWorldDefinition cfg) {
        var w=PhysicsWorld.Create(cfg);
        var d=PhysicsBodyDefinition.defaultDefinition;
        var floor=w.CreateBody(d);
        d.type=PhysicsBody.BodyType.Dynamic;
        var b=w.CreateBody(d);
        b.mass=1;
        var sink=new Receiver();
        b.callbackTarget=sink;
        if (!object.ReferenceEquals(b.callbackTarget,sink) || w.autoBodyUpdateCallbacks || w.autoJointThresholdCallbacks) return 360;
        tracked=b;
        phase=0;
        PhysicsEvents.PreSimulate+=BeforeStep;
        PhysicsEvents.PostSimulate+=AfterStep;
        w.Simulate(0.1f);
        PhysicsEvents.PreSimulate-=BeforeStep;
        PhysicsEvents.PostSimulate-=AfterStep;
        if (phase!=2 || sink.moves!=0) return 361;
        var moved=w.GetBodyUpdateCallbackTargets();
        if (moved.bodyUpdateCallbackTargets.Length!=1 || !object.ReferenceEquals(moved.bodyUpdateCallbackTargets[0].bodyTarget,sink)) return 362;
        moved.Dispose();
        w.SendBodyUpdateCallbacks();
        if (sink.moves!=1 || sink.body!=b || !Near(sink.x,0.2f)) return 363;
        w.autoBodyUpdateCallbacks=true;
        w.Simulate(0.1f);
        if (!w.autoBodyUpdateCallbacks || sink.moves!=2 || !Near(sink.x,0.4f)) return 364;
        w.autoBodyUpdateCallbacks=false;
        b.position=Vector2.zero;
        var jd=PhysicsFixedJointDefinition.defaultDefinition;
        jd.bodyA=floor;
        jd.bodyB=b;
        jd.forceThreshold=1;
        PhysicsJoint pin=PhysicsFixedJoint.Create(w,jd);
        pin.callbackTarget=sink;
        if (!object.ReferenceEquals(pin.callbackTarget,sink)) return 365;
        w.autoJointThresholdCallbacks=true;
        w.Simulate(0.1f);
        if (!w.autoJointThresholdCallbacks || sink.breaks!=1 || sink.joint!=pin) return 366;
        var thresholds=w.GetJointThresholdCallbackTargets();
        if (thresholds.jointThresholdCallbackTargets.Length!=1 || !object.ReferenceEquals(thresholds.jointThresholdCallbackTargets[0].jointTarget,sink)) return 367;
        thresholds.Dispose();
        w.SendJointThresholdCallbacks();
        if (sink.breaks!=2) return 368;
#if COUNTS
        if (w.callbackTargetCount!=1 || PhysicsJoint.SetCallbackTarget(new[]{pin,default(PhysicsJoint)},null)!=1 ||
            pin.callbackTarget!=null || w.callbackTargetCount!=1) return 369;
        if (PhysicsBody.SetCallbackTarget(new[]{b},null)!=0 || w.callbackTargetCount!=0) return 370;
#endif
        pin.Destroy();
        b.callbackTarget=null;
        var a=floor.CreateShape(CircleGeometry.Create(1));
        var s=b.CreateShape(CircleGeometry.Create(1));
        b.position=Vector2.right;
        a.callbackTarget=sink;
        var other=new Receiver();
        s.callbackTarget=other;
        if (!object.ReferenceEquals(a.callbackTarget,sink) || !object.ReferenceEquals(s.callbackTarget,other)) return 371;
#if COUNTS
        if (w.callbackTargetCount!=2) return 372;
#else
        if (w.autoContactCallbacks || w.autoTriggerCallbacks) return 373;
        w.autoContactCallbacks=true;
        w.autoTriggerCallbacks=true;
        if (!w.autoContactCallbacks || !w.autoTriggerCallbacks) return 374;
#endif
        w.Simulate(0.1f);
        if (w.contactBeginEvents.Length!=1) return 387;
        if (sink.begins!=1 || other.begins!=1) return 375;
        var contact=w.contactBeginEvents[0];
        if (sink.first!=contact.shapeA || sink.second!=contact.shapeB || other.first!=sink.first ||
            other.second!=sink.second || !(sink.first==a && sink.second==s || sink.first==s && sink.second==a)) return 388;
        bool order=sink.first==a;
        var pairs=w.GetContactCallbackTargets();
        if (pairs.BeginCallbackTargets.Length!=1 || pairs.EndCallbackTargets.Length!=0 ||
            !object.ReferenceEquals(pairs.BeginCallbackTargets[0].shapeTargetB,order?other:sink) ||
            !object.ReferenceEquals(pairs.BeginCallbackTargets[0].shapeTargetA,order?sink:other)) return 376;
        s.callbackTarget=null;
        if ((order?pairs.BeginCallbackTargets[0].shapeTargetB:pairs.BeginCallbackTargets[0].shapeTargetA)!=null) return 377;
        pairs.Dispose();
        w.SendContactCallbacks();
        if (sink.begins!=2 || other.begins!=1) return 378;
        b.position=new Vector2(5,0);
        w.Simulate(0.1f);
        if (sink.ends!=1 || other.ends!=0) return 379;
        // Rebinding the second endpoint during the first callback must take
        // effect before the second lookup, even for an existing event.
        s.callbackTarget=other;
        var lead=order?sink:other;
        var tail=order?other:sink;
        int leadBefore=lead.begins;
        int tailBefore=tail.begins;
        lead.detachSecond=true;
        b.position=Vector2.right;
        w.Simulate(0.1f);
        if (lead.begins!=leadBefore+1 || tail.begins!=tailBefore || lead.second.callbackTarget!=null) return 400;
        lead.detachSecond=false;
        a.callbackTarget=sink;
        a.isTrigger=true;
        a.triggerEvents=true;
        s.triggerEvents=true;
#if COUNTS
        if (PhysicsShape.SetCallbackTarget(new[]{a,s,default(PhysicsShape)},sink)!=1 || w.callbackTargetCount!=1) return 380;
#else
        s.callbackTarget=sink;
#endif
        b.position=Vector2.right;
        w.Simulate(0.1f);
        if (sink.enters!=2 || sink.first!=a || sink.second!=s) return 381;
        var triggers=w.GetTriggerCallbackTargets();
        if (triggers.BeginCallbackTargets.Length!=1 || triggers.EndCallbackTargets.Length!=0 ||
            !object.ReferenceEquals(triggers.BeginCallbackTargets[0].triggerShapeTarget,sink)) return 382;
        triggers.Dispose();
        w.SendTriggerCallbacks();
        if (sink.enters!=4) return 383;
        b.Destroy();
        w.Simulate(0.1f);
        if (sink.exits!=1) return 384;
        w.Destroy();
        return 0;
    }
    static int JointPairs(PhysicsWorldDefinition cfg) {
        var w=PhysicsWorld.Create(cfg);
        var def=PhysicsBodyDefinition.defaultDefinition;
        def.type=PhysicsBody.BodyType.Dynamic;
        var left=w.CreateBody(def);
        def.position=new Vector2(2,0);
        var right=w.CreateBody(def);
        left.mass=1;
        right.mass=3;
        left.rotationalInertia=1;
        right.rotationalInertia=1;
        var d=PhysicsDistanceJointDefinition.defaultDefinition;
        d.bodyA=left;
        d.bodyB=right;
        d.distance=2;
        var link=PhysicsDistanceJoint.Create(w,d);
        left.linearVelocity=new Vector2(4,0);
        w.Simulate(0.1f);
        if (!Near(left.linearVelocity,1,0) || !Near(right.linearVelocity,1,0) ||
            !Near(link.currentDistance,2) || !Near(link.currentConstraintForce,30,0)) return 352;
        // Offset the two anchors by one metre. The same impulse now causes
        // opposite angular velocities while preserving total linear momentum.
        var offset=PhysicsTransform.identity;
        offset.position=Vector2.up;
        link.localAnchorA=offset;
        link.localAnchorB=offset;
        left.linearVelocity=new Vector2(4,0);
        right.linearVelocity=Vector2.zero;
        w.Simulate(0.1f);
        if (!Near(left.angularVelocity,1.2f) || !Near(right.angularVelocity,-1.2f) ||
            !Near(left.linearVelocity,2.8f,0) || !Near(right.linearVelocity,0.4f,0)) return 353;
        link.Destroy();
        left.position=Vector2.zero;
        left.linearVelocity=Vector2.zero;
        left.angularVelocity=0;
        left.rotation=PhysicsRotate.identity;
        right.position=new Vector2(0,2);
        right.linearVelocity=Vector2.zero;
        right.angularVelocity=0;
        right.rotation=PhysicsRotate.identity;
#if COUNTS
        var fd=PhysicsFixedJointDefinition.defaultDefinition;
        fd.bodyA=left;
        fd.bodyB=right;
        fd.autoAnchorA=true;
        var locked=PhysicsFixedJoint.Create(w,fd);
        if (!Near(locked.localAnchorA.position,0,2) || !Near(locked.currentLinearSeparationError,0)) return 354;
        locked.Destroy();
        var sd=PhysicsSliderJointDefinition.defaultDefinition;
        sd.bodyA=left;
        sd.bodyB=right;
        if (!sd.autoAxis) return 355;
        var rail=PhysicsSliderJoint.Create(w,sd);
        if (!Near(rail.currentTranslation,2) || !Near(rail.localAnchorA.rotation.direction,0,1) ||
            !Near(rail.localAnchorB.rotation.direction,0,1)) return 356;
        rail.Destroy();
#endif
        var h=PhysicsHingeJointDefinition.defaultDefinition;
        h.bodyA=left;
        h.bodyB=right;
        h.enableUnpinned=true;
        h.enableMotor=true;
        h.motorSpeed=90;
        h.maxMotorTorque=1;
        var solo=PhysicsHingeJoint.Create(w,h);
        w.Simulate(0.1f);
        if (!Near(left.angularVelocity,0.1f) || !Near(right.angularVelocity,0) ||
            !Near(left.position,0,0) || !Near(right.position,0,2)) return 357;
        w.Destroy();
        if (solo.isValid || link.isValid) return 358;
        return 0;
    }
    static int JointMotion(PhysicsWorldDefinition cfg) {
        var w = PhysicsWorld.Create(cfg);
        var def = PhysicsBodyDefinition.defaultDefinition;
        var ground = w.CreateBody(def);
        def.type = PhysicsBody.BodyType.Dynamic;
        def.position = new Vector2(2,0);
        var b = w.CreateBody(def);
        b.mass = 1;
        b.rotationalInertia = 1;
        var d = PhysicsDistanceJointDefinition.defaultDefinition;
        if (!Near(d.distance,1) || d.enableMotor || d.enableSpring || d.collideConnected) return 304;
        d.bodyA = ground;
        d.bodyB = b;
#if COUNTS
        if (!d.autoDistance) return 305;
#else
        d.distance = 2;
#endif
        var rope = PhysicsDistanceJoint.Create(w,d);
        if (!rope.isValid || rope.world!=w || rope.bodyA!=ground || rope.bodyB!=b ||
            !Near(rope.distance,2) || !Near(rope.currentDistance,2)) return 306;
        if (rope.jointType!=PhysicsJoint.JointType.DistanceJoint || b.jointCount!=1) return 324;
        rope.WakeBodies();
        var joints = w.GetJoints();
        var attached = b.GetJoints();
        if (joints.Length!=1 || attached.Length!=1 || joints[0]!=attached[0]) return 307;
        joints.Dispose();
        attached.Dispose();
        rope.forceThreshold=1;
        b.linearVelocity = new Vector2(3,0);
        w.Simulate(0.1f);
        if (!Near(b.position,2,0) || !Near(b.linearVelocity,0,0) ||
            !Near(rope.currentConstraintForce,-30,0) || !Near(rope.currentLinearSeparationError,0)) return 308;
        if (w.jointThresholdEvents.Length!=1 || w.jointThresholdEvents[0].joint!= (PhysicsJoint)rope) return 309;
        rope.distance=1;
        rope.enableSpring=true;
        rope.springFrequency=2;
        rope.springDamping=0.8f;
        rope.springLowerForce=-2;
        w.Simulate(0.1f);
        if (!Near(b.linearVelocity,-0.2f,0) || !Near(b.position,1.98f,0)) return 310;
#if COUNTS
        if (!Near(rope.currentSpringForce,-2)) return 325;
#endif
        rope.springUpperForce=4;
        rope.enableMotor=true;
        rope.motorSpeed=3;
        rope.maxMotorForce=10;
        rope.minDistanceLimit=1;
        rope.maxDistanceLimit=2;
        rope.enableLimit=true;
        if (!rope.enableSpring || !Near(rope.springFrequency,2) || !Near(rope.springDamping,0.8f) ||
            !Near(rope.springLowerForce,-2) || !Near(rope.springUpperForce,4) || !rope.enableLimit ||
            !Near(rope.minDistanceLimit,1) || !Near(rope.maxDistanceLimit,2) || !rope.enableMotor ||
            !Near(rope.motorSpeed,3) || !Near(rope.maxMotorForce,10) || !Near(rope.forceThreshold,1)) return 326;
        w.Simulate(0.1f);
        if (!Near(rope.currentMotorForce,10) || b.position.x>2.0001f) return 327;
#if CORE2D
        var dr=rope.definition;
        dr.distance=1.4f;
        rope.definition=dr;
        if (!Near(rope.distance,1.4f)) return 328;
#endif
        if (!rope.Destroy() || rope.isValid) return 311;

        b.position=Vector2.zero;
        b.linearVelocity=Vector2.up;
        b.angularVelocity=1;
        var f=PhysicsFixedJointDefinition.defaultDefinition;
        f.bodyA=ground;
        f.bodyB=b;
        var weld=PhysicsFixedJoint.Create(w,f);
        w.Simulate(0.1f);
        if (!Near(b.position,0,0) || !Near(b.angularVelocity,0) || !Near(weld.currentConstraintTorque,-10)) return 312;
        weld.linearFrequency=4;
        weld.angularFrequency=5;
        weld.linearDamping=0.6f;
        weld.angularDamping=0.3f;
        weld.tuningFrequency=40;
        weld.tuningDamping=1;
        weld.torqueThreshold=3;
        weld.collideConnected=true;
        if (!Near(weld.linearFrequency,4) || !Near(weld.angularFrequency,5) ||
            !Near(weld.linearDamping,0.6f) || !Near(weld.angularDamping,0.3f) ||
            !Near(weld.tuningFrequency,40) || !Near(weld.tuningDamping,1) ||
            !Near(weld.torqueThreshold,3) || !weld.collideConnected) return 329;
        var frame=PhysicsTransform.identity;
        frame.position=Vector2.right;
        weld.localAnchorA=frame;
        frame.position=Vector2.up;
        weld.localAnchorB=frame;
        if (!Near(weld.localAnchorA.position,1,0) || !Near(weld.localAnchorB.position,0,1) ||
            !Near(weld.currentAngularSeparationError,0)) return 330;
#if CORE2D
        var saved=weld.definition;
        saved.linearFrequency=3;
        weld.definition=saved;
        if (!Near(weld.linearFrequency,3) || saved.bodyB!=b) return 313;
#endif
        weld.Destroy();
        var s=PhysicsSliderJointDefinition.defaultDefinition;
        s.bodyA=ground;
        s.bodyB=b;
        s.enableMotor=true;
        s.maxMotorForce=10;
        s.motorSpeed=3;
        var slide=PhysicsSliderJoint.Create(w,s);
        b.linearVelocity=Vector2.up;
        w.Simulate(0.1f);
        if (!Near(b.position,0.1f,0) || !Near(slide.currentSpeed,1) ||
            !Near(slide.currentTranslation,0.1f) || !Near(slide.currentMotorForce,10)) return 314;
        slide.lowerTranslationLimit=-1;
        slide.upperTranslationLimit=0.15f;
        slide.enableLimit=true;
        w.Simulate(0.1f);
        if (!Near(b.position,0.15f,0)) return 315;
        slide.enableMotor=false;
        slide.motorSpeed=-3;
        slide.maxMotorForce=7;
        slide.enableSpring=true;
        slide.springFrequency=3;
        slide.springDamping=0.4f;
        slide.springTargetTranslation=-0.5f;
        if (slide.enableMotor || !Near(slide.motorSpeed,-3) || !Near(slide.maxMotorForce,7) ||
            !slide.enableLimit || !Near(slide.lowerTranslationLimit,-1) || !Near(slide.upperTranslationLimit,0.15f) ||
            !slide.enableSpring || !Near(slide.springFrequency,3) || !Near(slide.springDamping,0.4f) ||
            !Near(slide.springTargetTranslation,-0.5f)) return 331;
        w.Simulate(0.1f);
        if (b.linearVelocity.x>=0) return 332;
#if CORE2D
        var sd=slide.definition;
        sd.motorSpeed=1.5f;
        slide.definition=sd;
        if (!Near(slide.motorSpeed,1.5f)) return 333;
#endif
#if COUNTS
        if (slide.currentSpringForce>=0) return 334;
#endif
        slide.Destroy();

        b.position=Vector2.zero;
        b.linearVelocity=Vector2.right;
        var h=PhysicsHingeJointDefinition.defaultDefinition;
        h.bodyA=ground;
        h.bodyB=b;
        h.enableMotor=true;
        h.maxMotorTorque=100;
        h.motorSpeed=90;
        var hinge=PhysicsHingeJoint.Create(w,h);
        w.Simulate(0.1f);
        if (!Near(b.position,0,0) || !Near(b.angularVelocity,Mathf.PI/2) ||
            hinge.angle<8 || hinge.angle>10) return 316;
#if COUNTS
        if (!Near(hinge.currentSpeed,90)) return 323;
#endif
        if (hinge.currentMotorTorque<=0) return 335;
        hinge.motorSpeed=-30;
        hinge.maxMotorTorque=5;
        hinge.enableMotor=false;
        hinge.enableSpring=true;
        hinge.springDamping=0.5f;
        hinge.springFrequency=3;
        hinge.springTargetAngle=-15;
        hinge.lowerAngleLimit=-30;
        hinge.upperAngleLimit=30;
        hinge.enableLimit=true;
        if (hinge.enableMotor || !Near(hinge.motorSpeed,-30) || !Near(hinge.maxMotorTorque,5) ||
            !hinge.enableSpring || !Near(hinge.springDamping,0.5f) || !Near(hinge.springFrequency,3) ||
            !Near(hinge.springTargetAngle,-15) || !hinge.enableLimit || !Near(hinge.lowerAngleLimit,-30) ||
            !Near(hinge.upperAngleLimit,30)) return 336;
        w.Simulate(0.1f);
        if (b.angularVelocity>=0) return 337;
#if COUNTS
        if (hinge.currentSpringTorque>=0) return 338;
#endif
#if CORE2D
        var hd=hinge.definition;
        hd.enableLimit=false;
        hinge.definition=hd;
        if (hinge.enableLimit) return 339;
#endif
        hinge.enableUnpinned=true;
        if (!hinge.enableUnpinned) return 340;
        hinge.Destroy();

        b.position=new Vector2(1,0);
        b.angularVelocity=0;
        b.linearVelocity=Vector2.up;
        var wd=PhysicsWheelJointDefinition.defaultDefinition;
        wd.bodyA=ground;
        wd.bodyB=b;
        wd.enableMotor=true;
        wd.maxMotorTorque=2;
        wd.motorSpeed=90;
        var wheel=PhysicsWheelJoint.Create(w,wd);
        w.Simulate(0.1f);
        if (!wheel.enableSpring || b.position.x>=1 || !Near(b.position.y,0) ||
            !Near(b.angularVelocity,0.2f) || !Near(wheel.currentMotorTorque,2)) return 317;
#if COUNTS
        if (wheel.currentSpringForce>=0) return 341;
#endif
        wheel.enableMotor=false;
        wheel.motorSpeed=-100;
        wheel.maxMotorTorque=1;
        wheel.enableSpring=false;
        wheel.springFrequency=7;
        wheel.springDamping=0.2f;
        wheel.enableLimit=true;
        wheel.lowerTranslationLimit=-2;
        wheel.upperTranslationLimit=2;
        if (wheel.enableMotor || !Near(wheel.motorSpeed,-100) || !Near(wheel.maxMotorTorque,1) ||
            wheel.enableSpring || !Near(wheel.springFrequency,7) || !Near(wheel.springDamping,0.2f) ||
            !wheel.enableLimit || !Near(wheel.lowerTranslationLimit,-2) ||
            !Near(wheel.upperTranslationLimit,2)) return 342;
#if CORE2D
        wd=wheel.definition;
        wd.motorSpeed=-5;
        wheel.definition=wd;
        if (!Near(wheel.motorSpeed,-5)) return 343;
#endif
        wheel.Destroy();

        b.linearVelocity=Vector2.zero;
        var rd=PhysicsRelativeJointDefinition.defaultDefinition;
        rd.bodyA=ground;
        rd.bodyB=b;
        rd.linearVelocity=new Vector2(3,4);
        rd.maxForce=10;
        var drive=PhysicsRelativeJoint.Create(w,rd);
        w.Simulate(0.1f);
        if (!Near(b.linearVelocity,0.6f,0.8f)) return 318;
        drive.linearVelocity=new Vector2(-1,0);
        drive.maxForce=100;
        w.Simulate(0.1f);
        if (!Near(b.linearVelocity,-1,0)) return 319;
        drive.maxTorque=10;
        drive.angularVelocity=-0.5f;
        drive.springMaxForce=3;
        drive.springMaxTorque=4;
        drive.springLinearFrequency=2;
        drive.springAngularFrequency=5;
        drive.springLinearDamping=0.3f;
        drive.springAngularDamping=0.6f;
        if (!Near(drive.linearVelocity,-1,0) || !Near(drive.maxForce,100) || !Near(drive.maxTorque,10) ||
            !Near(drive.angularVelocity,-0.5f) || !Near(drive.springMaxForce,3) || !Near(drive.springMaxTorque,4) ||
            !Near(drive.springLinearFrequency,2) || !Near(drive.springAngularFrequency,5) ||
            !Near(drive.springLinearDamping,0.3f) || !Near(drive.springAngularDamping,0.6f)) return 344;
#if CORE2D
        rd=drive.definition;
        rd.maxForce=5;
        drive.definition=rd;
        if (!Near(drive.maxForce,5)) return 345;
#endif
        b.Destroy();
        if (drive.isValid) return 320;
        ground.CreateShape(CircleGeometry.Create(1));
        def.position=Vector2.right;
        b=w.CreateBody(def);
        b.CreateShape(CircleGeometry.Create(1));
        var ig=PhysicsIgnoreJointDefinition.defaultDefinition;
        ig.bodyA=ground;
        ig.bodyB=b;
        var ignore=PhysicsIgnoreJoint.Create(w,ig);
        w.Simulate(0.1f);
        if (!ignore.isValid || !Near(b.position,1,0) || w.contactBeginEvents.Length!=0) return 321;
#if CORE2D
        ig=ignore.definition;
        if (ig.bodyA!=ground || ig.bodyB!=b) return 346;
        ignore.definition=ig;
#endif
        PhysicsJoint.DestroyBatch(new PhysicsJoint[]{ignore});
        if (ignore.isValid || b.jointCount!=0) return 347;
        w.Simulate(0.1f);
        if (w.contactBeginEvents.Length!=1 || b.position.x<=1) return 322;
        w.Destroy();
        return 0;
    }
    static int MoverQueries(PhysicsWorldDefinition cfg, float expectedX = 3.005f) {
        var w=PhysicsWorld.Create(cfg);
        var def=PhysicsBodyDefinition.defaultDefinition;
        def.position=new Vector2(4,0);
        var wall=w.CreateBody(def).CreateShape(PolygonGeometry.CreateBox(new Vector2(1,12)));
        var settings=wall.moverData;
        if (!settings.clipVelocity || settings.pushLimit<100) return 294;
        var query=PhysicsQuery.WorldMoverInput.defaultInput;
        query.geometry=CapsuleGeometry.Create(Vector2.down,Vector2.up,0.5f);
        query.transform=PhysicsTransform.identity;
        query.targetPosition=new Vector2(6,2);
        query.velocity=new Vector2(12,4);
        query.overlapFilter=PhysicsQuery.QueryFilter.Everything;
        query.castFilter=PhysicsQuery.QueryFilter.Everything;
        query.collisionResults=true;
        var result=w.CastMover(query);
        var hits=result.collisionResults;
        if (hits.Length<2 || !hits[0].shape.Equals(wall) || !Near(hits[0].normal,-1,0) ||
            !Near(hits[0].point.x,3.5f)) return 295;
        if (!Near(result.transform.position,expectedX,2) || !Near(result.velocity,0,4)) return 296;
        result.Dispose();
        settings.clipVelocity=false;
        wall.moverData=settings;
        if (wall.moverData.clipVelocity) return 297;
        query.collisionResults=false;
        var freeVelocity=w.CastMover(query);
        if (!Near(freeVelocity.velocity,12,4) || !Near(freeVelocity.transform.position,expectedX,2) ||
            freeVelocity.collisionResults.Length!=0) return 298;
        freeVelocity.Dispose();
        // Ignore the wall only on casts. Overlap correction still applies.
        var skip=PhysicsQuery.QueryFilter.Everything;
        skip.hitCategories=0UL;
        query.castFilter=skip;
        var unrestricted=w.CastMover(query);
        if (!Near(unrestricted.transform.position,6,2)) return 299;
        unrestricted.Dispose();
        var start=PhysicsTransform.identity;
        start.position=new Vector2(3.2f,0);
        query.transform=start;
        query.targetPosition=start.position;
        query.maxIterations=1;
        settings.pushLimit=0.05f;
        settings.clipVelocity=true;
        wall.moverData=settings;
        if (!Near(wall.moverData.pushLimit,0.05f)) return 300;
        var limited=w.CastMover(query);
        if (!Near(limited.transform.position,3.15f,0) || !Near(limited.velocity,0,4)) return 301;
        limited.Dispose();
        query.overlapFilter=skip;
        var untouched=w.CastMover(query);
        if (!Near(untouched.transform.position,3.2f,0) || !Near(untouched.velocity,12,4)) return 302;
        untouched.Dispose();
        if (!w.Destroy()) return 303;
        return 0;
    }

    static int WorldQueries(PhysicsWorldDefinition cfg) {
        var w = PhysicsWorld.Create(cfg);
        var def = PhysicsBodyDefinition.defaultDefinition;
        // Far first to distinguish Closest and AllSorted from encounter order.
        def.position = new Vector2(8,2);
        var farBody = w.CreateBody(def);
        var far = farBody.CreateShape(PolygonGeometry.CreateBox(new Vector2(2,2)));
        def.position = new Vector2(4,2);
        def.type = PhysicsBody.BodyType.Dynamic;
        var actor = w.CreateBody(def);
        var near = actor.CreateShape(CircleGeometry.Create(1));
        int impactCheck=ImpactQueries();
        if (impactCheck!=0) return impactCheck;
        int pairCheck=PairQueries(near,far);
        if (pairCheck!=0) return pairCheck;
        var centre = new Vector2(4,2);
        var all = PhysicsQuery.QueryFilter.Everything;
        var ray = new PhysicsQuery.CastRayInput(new Vector2(0,2), new Vector2(10,0));
        var first = w.CastRay(ray,all);
        if (first.Length!=1 || !first[0].shape.Equals(near) || !Near(first[0].fraction,0.3f)
            || !Near(first[0].normal,-1,0) || !Near(first[0].point,3,2)) return 252;
        var both = w.CastRay(ray,all,PhysicsQuery.WorldCastMode.AllSorted,Unity.Collections.Allocator.Persistent);
        if (both.Length!=2 || !both[1].shape.Equals(far) || !Near(both[1].fraction,0.7f)
            || !both[0].shape.Equals(near)) return 253;
        both.Dispose();
        var miss = new PhysicsQuery.CastRayInput(new Vector2(0,2),new Vector2(2,0));
        if (w.CastRay(miss,all).Length!=0) return 254;
        var box = new PhysicsAABB(new Vector2(4.91f,2.91f),new Vector2(5.1f,3.1f));
        var candidates = w.OverlapAABB(box,all);
        if (candidates.Length!=1 || !candidates[0].shape.Equals(near) || !w.TestOverlapAABB(box,all)
            || w.TestOverlapPoint(new Vector2(4.93f,2.93f),all)) return 255;
        var p = w.OverlapPoint(centre,all);
        if (!w.TestOverlapPoint(centre,all) || p.Length!=1 || !p[0].shape.Equals(near)) return 256;
        var proxy = new PhysicsShape.ShapeProxy(CircleGeometry.Create(0.5f,new Vector2(0,2)));
        var sweep = w.CastShapeProxy(proxy,new Vector2(10,0),all,PhysicsQuery.WorldCastMode.AllSorted);
        if (sweep.Length!=2 || sweep[0].fraction<0.249f || sweep[0].fraction>0.252f ||
            !sweep[0].shape.Equals(near) || !sweep[1].shape.Equals(far)) return 257;
        var self = w.CastShape(near,new Vector2(4,0),all);
        if (self.Length!=1 || !self[0].shape.Equals(far) || self[0].fraction<0.49f ||
            self[0].fraction>0.51f) return 258;
        if (w.TestOverlapShape(near,all) || w.OverlapShape(near,all).Length!=0) return 259;
        var probe = new PhysicsShape.ShapeProxy(CircleGeometry.Create(0.5f,centre));
        if (!w.TestOverlapShapeProxy(probe,all) || w.OverlapShapeProxy(probe,all).Length!=1) return 260;
        var circle=CircleGeometry.Create(0.5f,centre);
        var cap=CapsuleGeometry.Create(centre-Vector2.right,centre+Vector2.right,0.25f);
        var seg=SegmentGeometry.Create(centre-Vector2.right,centre+Vector2.right);
        var edge=new ChainSegmentGeometry(seg,centre-2*Vector2.right,centre+2*Vector2.right);
        var polygon=PolygonGeometry.CreateBox(new Vector2(2,2));
        if (!w.TestOverlapGeometry(circle,all) || w.OverlapGeometry(circle,all).Length!=1 ||
            !w.TestOverlapGeometry(cap,all) || w.OverlapGeometry(cap,all).Length!=1 ||
            !w.TestOverlapGeometry(seg,all) || w.OverlapGeometry(seg,all).Length!=1 ||
            !w.TestOverlapGeometry(edge,all) || w.OverlapGeometry(edge,all).Length!=1 ||
            w.TestOverlapGeometry(polygon,all) || w.OverlapGeometry(polygon,all).Length!=0) return 261;
        var reject=all;
        reject.hitCategories=0UL;
        if (w.TestOverlapPoint(centre,reject) || w.CastRay(ray,reject).Length!=0) return 262;
        reject=all;
        reject.categories=0UL;
        if (w.TestOverlapGeometry(circle,reject)) return 263;
#if CORE2D
        var subset=all;
        subset.ignoreFilter=PhysicsWorld.IgnoreFilter.IgnoreStaticBodies;
        var dynamicOnly=w.CastRay(ray,subset,PhysicsQuery.WorldCastMode.All);
        if (dynamicOnly.Length!=1 || !dynamicOnly[0].shape.Equals(near)) return 264;
        subset.ignoreFilter=PhysicsWorld.IgnoreFilter.IgnoreCircleShapes;
        if (w.TestOverlapPoint(centre,subset) || w.CastRay(ray,subset).Length!=1) return 265;
        subset.ignoreFilter=PhysicsWorld.IgnoreFilter.IgnoreNonTriggerShapes;
        if (w.TestOverlapPoint(centre,subset)) return 266;
        var repeated=w.OverlapPoint(new [] {centre, new Vector2(4,2.1f),Vector2.zero},all);
        if (repeated.Length!=2 || !repeated[0].shape.Equals(near) || !repeated[1].shape.Equals(near))
            return 267;
#endif
#if COUNTS
        if (!w.TestOverlapGeometry(polygon,centre,all) ||
            w.OverlapGeometry(polygon,centre,all).Length!=1 ||
            !w.TestOverlapShapeProxy(proxy,new Vector2(4,0),all) ||
            w.OverlapShapeProxy(proxy,new Vector2(4,0),all).Length!=1) return 268;
        var initial=w.CastShapeProxy(proxy,new Vector2(5,0),new Vector2(6,0),all);
        if (initial.Length!=1 || !initial[0].shape.Equals(near) || !Near(initial[0].fraction,0)) return 273;
        var originCast=w.CastShapeProxy(proxy,new Vector2(6,0),new Vector2(6,0),all);
        if (originCast.Length!=1 || !originCast[0].shape.Equals(far) ||
            originCast[0].fraction<0.083f || originCast[0].fraction>0.085f) return 269;
#endif
        actor.enabled=false;
        if (w.TestOverlapPoint(centre,all) || w.CastRay(ray,all).Length!=1) return 270;
        actor.enabled=true;
        actor.position=new Vector2(8,2);
        var other=w.OverlapShape(near,all);
        if (!w.TestOverlapShape(near,all) || other.Length!=1 || !other[0].shape.Equals(far)) return 271;
        if (!w.Destroy()) return 272;
        return 0;
    }

    static void WindOn(PhysicsShape shape, Vector2 air, float drag, float lift) {
#if WIND_INPUT || COUNTS
        var input=default(PhysicsBody.WindInput);
        input.force=air;
        input.mask=1UL;
        input.drag=drag;
        input.lift=lift;
        shape.ApplyWind(input);
#else
        shape.ApplyWind(air,drag,lift,true);
#endif
    }

    static int WindLoads(PhysicsWorldDefinition cfg) {
        var w=PhysicsWorld.Create(cfg);
        var def=PhysicsBodyDefinition.defaultDefinition;
        def.type=PhysicsBody.BodyType.Dynamic;
        var b=w.CreateBody(def);
        var c=b.CreateShape(CircleGeometry.Create(1,Vector2.up));
        var m=b.massConfiguration;
        m.center=Vector2.zero;
        m.mass=1;
        m.rotationalInertia=1;
        b.massConfiguration=m;
        b.awake=false;
#if !WIND_INPUT && !COUNTS
        c.ApplyWind(Vector2.right,0,0,false);
        if (b.awake) return 410;
#endif
        WindOn(c,new Vector2(2,0),0,0);
        if (!b.awake) return 411;
#if CORE2D
        if (!Near(b.totalForce,4.9f,0) || !Near(b.totalTorque,-4.9f)) return 412;
#endif
        w.Simulate(0.1f);
        if (!Near(b.linearVelocity,0.49f,0) || !Near(b.angularVelocity,-0.49f)) return 413;
        b.rotation=new PhysicsRotate(Vector2.right);
        b.position=Vector2.zero;
        b.linearVelocity=Vector2.right;
        b.angularVelocity=1;
        WindOn(c,Vector2.zero,1,0);
#if CORE2D
        if (!Near(b.totalForce,0,0)) return 414;
#endif
        w.Simulate(0.1f);
        if (!Near(b.linearVelocity,1,0) || !Near(b.angularVelocity,1)) return 415;
        if (!b.Destroy()) return 416;
        b=w.CreateBody(def);
        var box=b.CreateShape(PolygonGeometry.CreateBox(new Vector2(2,1)));
        WindOn(box,new Vector2(2,0),0,1);
#if CORE2D
        if (!Near(b.totalForce,2.45f,0) || !Near(b.totalTorque,0)) return 417;
#endif
        w.Simulate(0.1f);
        if (!Near(b.linearVelocity,0.1225f,0)) return 418;
        if (!b.Destroy()) return 419;
        b=w.CreateBody(def);
        var cap=b.CreateShape(CapsuleGeometry.Create(Vector2.left,Vector2.right,0.5f));
        WindOn(cap,new Vector2(1,1),0,1);
        float load=1.225f*(1+Mathf.Sqrt(2))/Mathf.Sqrt(2);
        float fx=load*(1-1/Mathf.Sqrt(2));
        float fy=load*(1+1/Mathf.Sqrt(2));
#if CORE2D
        if (!Near(b.totalForce,fx,fy) || !Near(b.totalTorque,fx*0.5f)) return 420;
#endif
        float mass=b.mass;
        w.Simulate(0.1f);
        if (!Near(b.linearVelocity,fx*0.1f/mass,fy*0.1f/mass)) return 421;
        if (!b.Destroy()) return 422;
#if WIND_INPUT || COUNTS
        b=w.CreateBody(def);
        var left=b.CreateShape(CircleGeometry.Create(1,Vector2.left));
        var right=b.CreateShape(CircleGeometry.Create(1,Vector2.right));
        var input=default(PhysicsBody.WindInput);
        input.force=Vector2.up;
        input.mask=2UL;
        b.ApplyWind(input);
        if (!Near(b.totalForce,0,0)) return 423;
        input.mask=1UL;
        b.ApplyWind(input);
        if (!Near(b.totalForce,0,2.45f) || !Near(b.totalTorque,0)) return 424;
        b.ClearForces();
        PhysicsBody.ApplyWind(w,new PhysicsAABB(new Vector2(1,-1),new Vector2(2,1)),input);
        if (!Near(b.totalForce,0,1.225f) || !Near(b.totalTorque,1.225f)) return 425;
        left.isTrigger=true;
        b.ClearForces();
        PhysicsShape.ApplyWind(input,new PhysicsShape[]{left,right});
        if (!Near(b.totalForce,0,1.225f)) return 426;
        input.useTriggers=true;
        left.ApplyWind(input);
        if (!Near(b.totalForce,0,2.45f)) return 427;
        b.ClearForces();
        var outside=w.CreateBody(def);
        outside.position=new Vector2(8,0);
        outside.CreateShape(CircleGeometry.Create(1));
        PhysicsBody.ApplyWind(w,new PhysicsAABB(Vector2.left,Vector2.right),input);
        if (!Near(b.totalForce,0,2.45f) || !Near(outside.totalForce,0,0)) return 429;
        b.ClearForces();
        b.linearVelocity=new Vector2(0,3);
        input.drag=1;
        PhysicsBody.ApplyWind(input,new PhysicsBody[]{b,outside});
        if (!Near(b.totalForce,0,-9.8f) || !Near(outside.totalForce,0,1.225f)) return 430;
        b.ClearForces();
        input.mask=0UL;
        try {
            b.ApplyWind(input);
            return 431;
        } catch (System.ArgumentException ex) {
            if (ex.ParamName!="input" || !Near(b.totalForce,0,0)) return 432;
        }
#endif
        return w.Destroy()?0:428;
    }

#if WIND_INPUT || COUNTS
    static int FluidLoads(PhysicsWorldDefinition cfg) {
        var w=PhysicsWorld.Create(cfg);
        w.gravity=new Vector2(0,-2);
        var def=PhysicsBodyDefinition.defaultDefinition;
        def.type=PhysicsBody.BodyType.Dynamic;
        var b=w.CreateBody(def);
        var disk=b.CreateShape(CircleGeometry.Create(1));
        var fluid=default(PhysicsBody.BuoyancyInput);
        fluid.surfaceNormal=new Vector2(0,3);
        fluid.density=2;
        fluid.flowDirection=new PhysicsRotate(Vector2.right);
        fluid.mask=1UL;
        disk.ApplyBuoyancy(fluid,0.1f);
        if (!Near(b.totalForce,0,2*Mathf.PI) || !Near(b.totalTorque,0)) return 440;
        w.Simulate(0.1f);
        if (!Near(b.linearVelocity,0,0) || !Near(b.position,0,0)) return 441;
        fluid.surfacePosition=Vector2.down;
        b.ApplyBuoyancy(fluid,0.1f);
        if (!Near(b.totalForce,0,0)) return 442;
        fluid.surfacePosition=Vector2.up;
        b.ApplyBuoyancy(fluid,0.1f);
        if (!Near(b.totalForce,0,4*Mathf.PI)) return 443;
        w.Simulate(0.1f);
        if (!Near(b.linearVelocity,0,0.2f)) return 444;
        b.position=Vector2.zero;
        b.linearVelocity=Vector2.zero;
        fluid.surfacePosition=Vector2.zero;
        fluid.surfaceNormal=Vector2.right;
        b.gravityScale=0.5f;
        b.ApplyBuoyancy(fluid,0.1f);
        if (!Near(b.totalForce,0,Mathf.PI) || !Near(b.totalTorque,-4f/3)) return 445;
        b.ClearForces();
        b.awake=false;
        fluid.surfaceNormal=Vector2.up;
        b.ApplyBuoyancy(fluid,0.1f);
        if (b.awake || !Near(b.totalForce,0,0)) return 446;
        fluid.surfacePosition=Vector2.up;
        b.ApplyBuoyancy(fluid,0.1f);
        if (!b.awake || !Near(b.totalForce,0,2*Mathf.PI)) return 447;
        if (!b.Destroy()) return 448;

        b=w.CreateBody(def);
        b.CreateShape(PolygonGeometry.CreateBox(new Vector2(2,2)));
        fluid.surfaceNormal=Vector2.one;
        fluid.surfacePosition=Vector2.zero;
        b.ApplyBuoyancy(fluid,0.1f);
        if (!Near(b.totalForce,0,8) || !Near(b.totalTorque,-8f/3)) return 449;
        b.ClearForces();
        b.rotation=new PhysicsRotate(Vector2.up);
        b.ApplyBuoyancy(fluid,0.1f);
        if (!Near(b.totalForce,0,8) || !Near(b.totalTorque,-8f/3)) return 450;
        if (!b.Destroy()) return 451;

        b=w.CreateBody(def);
        b.CreateShape(CapsuleGeometry.Create(Vector2.left,Vector2.right,1));
        fluid.surfaceNormal=Vector2.up;
        b.ApplyBuoyancy(fluid,0.1f);
        if (!Near(b.totalForce,0,8+2*Mathf.PI) || !Near(b.totalTorque,0)) return 452;
        if (!b.Destroy()) return 453;

        b=w.CreateBody(def);
        var left=b.CreateShape(CircleGeometry.Create(1,Vector2.left));
        var right=b.CreateShape(CircleGeometry.Create(1,Vector2.right));
        fluid.surfacePosition=Vector2.up;
        PhysicsBody.ApplyBuoyancy(w,new PhysicsAABB(new Vector2(-2,-1),new Vector2(-1,1)),fluid,0.1f);
        if (!Near(b.totalForce,0,4*Mathf.PI) || !Near(b.totalTorque,-4*Mathf.PI)) return 454;
        b.ClearForces();
        left.isTrigger=true;
        fluid.mask=2UL;
        b.ApplyBuoyancy(fluid,0.1f);
        if (!Near(b.totalForce,0,0)) return 455;
        fluid.mask=1UL;
        b.ApplyBuoyancy(fluid,0.1f);
        if (!Near(b.totalForce,0,4*Mathf.PI) || !Near(b.totalTorque,4*Mathf.PI)) return 456;
        b.ClearForces();
        fluid.useTriggers=true;
        b.ApplyBuoyancy(fluid,0.1f);
        if (!Near(b.totalForce,0,8*Mathf.PI) || !Near(b.totalTorque,0)) return 457;
        b.ClearForces();
        w.gravity=Vector2.zero;
        fluid.angularDamping=1000;
        fluid.linearDamping=1000;
        b.linearVelocity=new Vector2(3,0);
        b.angularVelocity=2;
        PhysicsShape.ApplyBuoyancy(fluid,new[]{left,right},0.25f);
        if (!Near(b.totalForce,-12*b.mass,0) || !Near(b.totalTorque,-8*b.rotationalInertia)) return 458;
        w.Simulate(0.25f);
        if (!Near(b.linearVelocity,0,0) || !Near(b.angularVelocity,0)) return 459;
        fluid.angularDamping=0;
        fluid.linearDamping=2;
        fluid.flowSpeed=2;
        b.ApplyBuoyancy(fluid,0);
        if (!Near(b.totalForce,0,0)) return 460;
        PhysicsBody.ApplyBuoyancy(fluid,new[]{b},0.1f);
        if (!Near(b.totalForce,12*Mathf.PI,0)) return 461;
        b.ClearForces();
        fluid.mask=0UL;
        try {
            b.ApplyBuoyancy(fluid,0.1f);
            return 462;
        } catch (System.ArgumentException ex) {
            if (ex.ParamName!="input" || !Near(b.totalForce,0,0)) return 463;
        }
        return w.Destroy()?0:464;
    }
#endif

    static int TransformTargets(PhysicsWorldDefinition cfg) {
        var w=PhysicsWorld.Create(cfg);
        w.gravity=Vector2.zero;
        var def=PhysicsBodyDefinition.defaultDefinition;
        def.type=PhysicsBody.BodyType.Dynamic;
        var b=w.CreateBody(def);
        b.CreateShape(CircleGeometry.Create(1,Vector2.right));
        var pose=new PhysicsTransform(new Vector2(3,1),new PhysicsRotate(Vector2.up));
        b.SetTransformTarget(pose,2);
        if (!Near(b.position,0,0) || !Near(b.linearVelocity,1,1) ||
            !Near(b.angularVelocity,Mathf.PI/4)) return 510;
        b.SetTransformTarget(new PhysicsTransform(Vector2.zero,new PhysicsRotate(Vector2.right)),1);
        if (!Near(b.linearVelocity,0,0) || !Near(b.angularVelocity,0)) return 511;
        b.awake=false;
        b.sleepThreshold=0.1f;
        pose.position=Vector2.zero;
        pose.rotation=new PhysicsRotate(Vector2.right);
        pose.position=Vector2.right*0.01f;
        b.SetTransformTarget(pose,1);
        if (b.awake || !Near(b.linearVelocity,0,0)) return 512;
        pose.position=Vector2.right;
        b.SetTransformTarget(pose,0.5f);
        if (!b.awake || !Near(b.linearVelocity,2,0)) return 513;
        w.Simulate(0.5f);
        if (!Near(b.position,1,0)) return 514;
        def.type=PhysicsBody.BodyType.Kinematic;
        def.rotation=new PhysicsRotate(Vector2.up);
        var moving=w.CreateBody(def);
        moving.SetTransformTarget(pose,0.5f);
        if (!Near(moving.angularVelocity,-Mathf.PI) || !Near(moving.linearVelocity,2,0)) return 515;
        moving.SetTransformTarget(pose,0);
        if (!Near(moving.linearVelocity,2,0) || !Near(moving.angularVelocity,-Mathf.PI)) return 527;
        def.type=PhysicsBody.BodyType.Static;
        var wall=w.CreateBody(def);
        wall.SetTransformTarget(pose,1);
        if (!Near(wall.position,0,0) || !Near(wall.linearVelocity,0,0)) return 528;
        def.type=PhysicsBody.BodyType.Dynamic;
        def.rotation=new PhysicsRotate(Vector2.right);
        var spinner=w.CreateBody(def);
        spinner.CreateShape(CircleGeometry.Create(2));
        spinner.sleepThreshold=0.1f;
        spinner.awake=false;
        pose.position=Vector2.zero;
        pose.rotation=new PhysicsRotate(Vector2.up);
        spinner.SetTransformTarget(pose,20);
        if (!spinner.awake || !Near(spinner.angularVelocity,Mathf.PI/40)) return 529;
        return w.Destroy()?0:516;
    }

    static int Blast(PhysicsWorldDefinition cfg) {
        var w=PhysicsWorld.Create(cfg);
        w.gravity=Vector2.zero;
        var blast=PhysicsWorld.ExplosionDefinition.defaultDefinition;
        if ((ulong)blast.hitCategories!=ulong.MaxValue || !Near(blast.radius,0) ||
            !Near(blast.position,0,0) || !Near(blast.falloff,0) || !Near(blast.impulsePerLength,0)) return 517;
        blast.radius=1;
        blast.falloff=2;
        blast.impulsePerLength=4;
        var def=PhysicsBodyDefinition.defaultDefinition;
        def.type=PhysicsBody.BodyType.Dynamic;
        def.position=Vector2.right*3;
        var b=w.CreateBody(def);
        var s=b.CreateShape(CircleGeometry.Create(1));
        b.mass=2;
        b.awake=false;
        blast.hitCategories=2UL;
        w.Explode(blast);
        if (b.awake || !Near(b.linearVelocity,0,0)) return 518;
        blast.hitCategories=1UL;
        w.Explode(blast);
        if (!b.awake || !Near(b.linearVelocity,2,0) || !Near(b.angularVelocity,0)) return 519;
        blast.impulsePerLength=-4;
        w.Explode(blast);
        if (!Near(b.linearVelocity,0,0)) return 520;
        s.isTrigger=true;
        w.Explode(blast);
        if (!Near(b.linearVelocity,0,0)) return 521;
#if COUNTS
        if (blast.useTriggers) return 522;
        blast.useTriggers=true;
        w.Explode(blast);
        if (!Near(b.linearVelocity,-2,0)) return 523;
#endif
        def.position=Vector2.up*4;
        var box=w.CreateBody(def);
        box.CreateShape(PolygonGeometry.CreateBox(new Vector2(4,2)));
        var mass=box.massConfiguration;
        mass.center=Vector2.right;
        mass.mass=4;
        mass.rotationalInertia=8;
        box.massConfiguration=mass;
        blast.impulsePerLength=3;
        blast.falloff=0;
        blast.radius=2.99f;
        w.Explode(blast);
        if (!Near(box.linearVelocity,0,0)) return 524;
        blast.radius=3;
        w.Explode(blast);
        if (!Near(box.linearVelocity,0,3) || !Near(box.angularVelocity,-1.5f)) return 525;
        var separate=PhysicsWorld.Create(cfg);
        def.position=Vector2.zero;
        def.rotation=new PhysicsRotate(Vector2.up);
        var compound=separate.CreateBody(def);
        compound.CreateShape(CircleGeometry.Create(1,Vector2.left));
        compound.CreateShape(CircleGeometry.Create(1,Vector2.right));
        compound.mass=4;
        blast.radius=0;
        blast.position=Vector2.zero;
        separate.Explode(blast);
        if (!Near(compound.linearVelocity,0,0)) return 530;
        blast.position=Vector2.up;
        separate.Explode(blast);
        // The blast is at the center of the top disk. The native direction
        // in this case is local +X, which the body rotates into world +Y.
        if (!Near(compound.linearVelocity,0,1.5f) || !Near(compound.angularVelocity,0) ||
            !Near(box.linearVelocity,0,3)) return 531;
        if (!separate.Destroy()) return 532;
        return w.Destroy()?0:526;
    }

    static int WakeContacts(PhysicsWorldDefinition cfg) {
        var w=PhysicsWorld.Create(cfg);
        var wall=w.CreateBody(PhysicsBodyDefinition.defaultDefinition);
        var a=wall.CreateShape(CircleGeometry.Create(1));
        var def=PhysicsBodyDefinition.defaultDefinition;
        def.type=PhysicsBody.BodyType.Dynamic;
        def.position=Vector2.right;
        var b=w.CreateBody(def);
        var s=b.CreateShape(CircleGeometry.Create(1));
        def.position=new Vector2(10,0);
        var other=w.CreateBody(def);
        other.CreateShape(CircleGeometry.Create(1));
        s.contactEvents=false;
        a.contactEvents=false;
        w.Simulate(0.01f);
        if (w.contactBeginEvents.Length!=0 || wall.GetContacts().Length!=1) return 470;
        b.awake=false;
        other.awake=false;
        b.WakeTouching();
        if (b.awake) return 471;
        wall.WakeTouching();
        if (!b.awake || other.awake || wall.awake) return 472;
        s.isTrigger=true;
        b.awake=false;
        wall.WakeTouching();
        if (b.awake) return 473;
        b.awake=true;
        w.Simulate(0.01f);
        if (wall.GetContacts().Length!=0) return 474;
        b.awake=false;
        wall.WakeTouching();
        if (b.awake) return 475;
        return w.Destroy()?0:476;
    }
#if COUNTS
    static int OverrideMass(PhysicsWorldDefinition cfg) {
        var w=PhysicsWorld.Create(cfg);
        var def=PhysicsBodyDefinition.defaultDefinition;
        def.type=PhysicsBody.BodyType.Dynamic;
        var m=def.massConfiguration;
        m.mass=4;
        m.center=Vector2.right;
        m.rotationalInertia=17;
        def.massConfiguration=m;
        def.massOverride=PhysicsBody.MassOverride.Mass;
        var b=w.CreateBody(def);
        b.CreateShape(CircleGeometry.Create(1));
        if (b.massOverride!=PhysicsBody.MassOverride.Mass || !Near(b.mass,4) ||
            !Near(b.rotationalInertia,2) || !Near(b.localCenterOfMass,0,0)) return 480;
        b.angularVelocity=2;
        b.massOverride|=PhysicsBody.MassOverride.CenterOfMass;
        if (!Near(b.rotationalInertia,6) || !Near(b.localCenterOfMass,1,0) ||
            !Near(b.linearVelocity,0,2)) return 481;
        b.massOverride=(PhysicsBody.MassOverride)15;
        if (b.massOverride!=PhysicsBody.MassOverride.All || !Near(b.rotationalInertia,17)) return 482;
        b.mass=6;
        b.rotationalInertia=21;
        b.localCenterOfMass=Vector2.left;
        b.ApplyMassFromShapes();
        if (!Near(b.mass,6) || !Near(b.rotationalInertia,21) ||
            !Near(b.localCenterOfMass,-1,0) || !Near(b.linearVelocity,0,-2)) return 483;
        b.massOverride=PhysicsBody.MassOverride.None;
        if (!Near(b.mass,Mathf.PI) || !Near(b.rotationalInertia,Mathf.PI*0.5f) ||
            !Near(b.localCenterOfMass,0,0) || !Near(b.linearVelocity,0,0)) return 484;
        b.massOverride=PhysicsBody.MassOverride.Mass;
        if (!Near(b.mass,6) || !Near(b.rotationalInertia,3)) return 485;
        b.massConfiguration=m;
        if (!Near(b.mass,4) || !Near(b.rotationalInertia,2)) return 486;
        b.massOverride=PhysicsBody.MassOverride.All;
        if (!Near(b.localCenterOfMass,1,0) || !Near(b.rotationalInertia,17)) return 487;
        return w.Destroy()?0:488;
    }
#endif

#if CORE2D
    static int SmallLoop() {
        var tiny = ChainSegmentGeometry.CreateSegments(
            new[]{Vector2.zero, new Vector2(0.008f,0), Vector2.up},
            PhysicsTransform.identity,true,Unity.Collections.Allocator.Persistent);
        int count = tiny.Length;
        if (count > 0) tiny.Dispose();
        return count;
    }
    static int BuildEdges() {
        if (SmallLoop()!=3) return 668;
        var tr = new PhysicsTransform(new Vector2(4,5), new PhysicsRotate(Vector2.up));
        var alloc = Unity.Collections.Allocator.Persistent;
        var src = new[]{Vector2.left,Vector2.zero,Vector2.right,Vector2.one,Vector2.up};
        var strip = ChainSegmentGeometry.CreateSegments(src,tr,false,alloc);
        if (strip.Length!=2 || !Near(strip[0].ghost1,4,4) || !Near(strip[0].segment.point1,4,5) ||
            !Near(strip[0].segment.point2,4,6) || !Near(strip[0].ghost2,3,6) ||
            !Near(strip[1].segment.point1,4,6) || !Near(strip[1].ghost2,3,5)) return 490;
        strip.Dispose();
        var tri = new[]{Vector2.zero,Vector2.right,Vector2.up};
        var loop = ChainSegmentGeometry.CreateSegments(tri,PhysicsTransform.identity,true,alloc);
        if (loop.Length!=3 || !Near(loop[0].ghost1,0,1) || !Near(loop[2].segment.point1,0,1) ||
            !Near(loop[2].segment.point2,0,0) || !Near(loop[2].ghost2,1,0)) return 491;
        loop.Dispose();
        if (ChainSegmentGeometry.CreateSegments(tri,tr,false,alloc).Length!=0 ||
            ChainSegmentGeometry.CreateSegments(new[]{Vector2.zero,Vector2.right,Vector2.zero},tr,true,alloc).Length!=0 ||
            ChainSegmentGeometry.CreateSegments(new[]{Vector2.zero,new Vector2(0.004f,0),Vector2.one},tr,true,alloc).Length!=0 ||
            ChainSegmentGeometry.CreateSegments(tri,default(PhysicsTransform),true,alloc).Length!=0) return 492;
#if COUNTS
        var dest=new ChainSegmentGeometry[2];
        ChainSegmentGeometry.UpdateSegments(dest,src,tr,false);
        if (!Near(dest[0].ghost1,4,4) || !Near(dest[1].ghost2,3,5)) return 493;
        ChainSegmentGeometry.UpdateSegments(dest,tri,PhysicsTransform.identity,true);
        if (!Near(dest[0].ghost1,4,4) || !Near(dest[1].ghost2,3,5)) return 494;
        src[1]=Vector2.left;
        ChainSegmentGeometry.UpdateSegments(dest,src,PhysicsTransform.identity,false);
        if (!Near(dest[0].ghost1,4,4) || !Near(dest[1].ghost2,3,5)) return 495;
        dest=new ChainSegmentGeometry[3];
        ChainSegmentGeometry.UpdateSegments(dest,tri,tr,true);
        if (!Near(dest[0].ghost1,3,5) || !Near(dest[2].segment.point2,4,5) || !Near(dest[2].ghost2,4,6)) return 496;
#endif
        return 0;
    }
#endif

    static int WorldEvents() {
        var cfg = default(PhysicsWorldDefinition);
        cfg.maximumLinearSpeed = 8;
        cfg.simulationSubSteps = 1;
        cfg.contactHitEventThreshold = 4.5f;
        cfg.contactFrequency=30;
        cfg.contactDamping=10;
        cfg.contactSpeed=3;
        var w = PhysicsWorld.Create(cfg);
        var wall = w.CreateBody(PhysicsBodyDefinition.defaultDefinition);
        var a = wall.CreateShape(CircleGeometry.Create(1));
        var def = PhysicsBodyDefinition.defaultDefinition;
        def.type = PhysicsBody.BodyType.Dynamic;
        def.position = Vector2.right;
        var body = w.CreateBody(def);
        var b = body.CreateShape(CircleGeometry.Create(1));
        w.Simulate(0.1f);
        if (w.contactBeginEvents.Length!=1 || !Near(w.contactHitEventThreshold,4.5f) ||
            PhysicsWorld.defaultWorld.contactBeginEvents.Length!=0) return 170;
        var key = w.contactBeginEvents[0].contactId;
        if (!key.isValid) return 171;
        var filter = b.contactFilter;
        filter.groupIndex=7;
        b.contactFilter=filter;
        if (key.isValid || a.GetContacts().Length!=0) return 172;
        w.Simulate(0.1f);
        if (w.contactBeginEvents.Length!=1 || w.contactEndEvents.Length!=1 ||
            !key.Equals(w.contactEndEvents[0].contactId)) return 173;
        var replacement = w.contactBeginEvents[0].contactId;
        if (key.Equals(replacement) || !replacement.isValid || !w.Destroy() ||
            replacement.isValid || b.isValid) return 174;
        var reused = PhysicsWorld.Create(cfg);
        if (reused.contactBeginEvents.Length!=0 || reused.contactEndEvents.Length!=0 ||
            replacement.isValid || !reused.Destroy()) return 175;
#if WIND_INPUT || COUNTS
        int fluidCheck=FluidLoads(cfg);
        if (fluidCheck!=0) return fluidCheck;
#endif
#if CORE2D
        int edgeCheck=BuildEdges();
        if (edgeCheck!=0) return edgeCheck;
#endif
        int targetCheck=TransformTargets(cfg);
        if (targetCheck!=0) return targetCheck;
        int blastCheck=Blast(cfg);
        if (blastCheck!=0) return blastCheck;
        int wakeCheck=WakeContacts(cfg);
        if (wakeCheck!=0) return wakeCheck;
#if COUNTS
        int massCheck=OverrideMass(cfg);
        if (massCheck!=0) return massCheck;
#endif
        int windCheck=WindLoads(cfg);
        if (windCheck!=0) return windCheck;
        int decisionCheck=ContactDecisions(cfg);
        if (decisionCheck!=0) return decisionCheck;
        int cbCheck = CallbackTest(cfg);
        if (cbCheck!=0) return cbCheck;
        int pairCheck = JointPairs(cfg);
        if (pairCheck!=0) return pairCheck;
        int jointCheck = JointMotion(cfg);
        if (jointCheck!=0) return jointCheck;
        int moverCheck = MoverQueries(cfg);
        if (moverCheck!=0) return moverCheck;
        int queryCheck = WorldQueries(cfg);
        if (queryCheck!=0) return queryCheck;
        int chainCheck = Chains();
        if (chainCheck!=0) return chainCheck;
        return FaceContacts();
    }

#if COUNTS
    static int planeChanges;
    static void PlaneChanged(PhysicsWorld w, PhysicsWorld.TransformPlane from, PhysicsWorld.TransformPlane to) {
        planeChanges += (from == PhysicsWorld.TransformPlane.XY && to == PhysicsWorld.TransformPlane.XZ &&
                         w.transformPlane == to) ? 1 : 100;
    }
#endif
#if CORE2D
    sealed class Writer : PhysicsCallbacks.ITransformWriteCallback {
        public int calls;
        public void OnTransformTweenWrite(PhysicsEvents.TransformTweenWriteEvent evt) { calls = -30; }
        public void OnTransformWrite(PhysicsEvents.TransformWriteEvent evt) {
            if (evt.tweens.Length != 1 || evt.simulationType != PhysicsWorld.SimulationType.Script ||
                evt.transformPlane != PhysicsWorld.TransformPlane.XY) { calls = -20; return; }
            var row = evt.tweens[0];
            if (!Near(row.linearVelocity.x,2) || !Near(row.positionFrom.z,-3) ||
                !Near(row.physicsTransform.position.x,11) || row.transformDepth != 0) { calls = -10; return; }
            row.transform.position = new Vector3(20,30,40);
            calls++;
        }
    }
#endif
#if CORE2D
    sealed class TweenObserver : PhysicsCallbacks.ITransformWriteCallback {
        public void OnTransformWrite(PhysicsEvents.TransformWriteEvent evt) {
            // Only tween playback uses this target.
            tickTarget.position = Vector3.zero;
        }
        public void OnTransformTweenWrite(PhysicsEvents.TransformTweenWriteEvent evt) {
            var row = evt.tweens[0];
            var p = row.positionFrom;
            p.x += (row.physicsTransform.position.x - p.x) * evt.interpolationTime;
            p.y = evt.extrapolationTime * 1000;
            row.transform.position = p;
        }
    }
#endif
    static PhysicsWorld tickWorld, updateWorld, manualWorld;
    static PhysicsBody ticking, updating, manual;
    static Transform tickTarget, predicted;
    static int fixedCount, updateCount;
    static float beforeSecond, scriptSecond;
    public static void OnFixedTick() {
#if CORE2D
        if (fixedCount==0) atFixedScript = clockProbe.count;
#endif
        if (fixedCount==1) scriptSecond = tickTarget.position.x;
    }
    static void ObserveBefore(PhysicsWorld world, float dt) {
        if (world.Equals(tickWorld) && fixedCount==1) beforeSecond = tickTarget.position.x;
    }
    static void ObserveTick(PhysicsWorld world, float dt) {
#if CORE2D
        if (world.Equals(tickWorld) && fixedCount==0) atFixedWorld = clockProbe.count;
#endif
        if (world.Equals(tickWorld)) fixedCount++;
        if (world.Equals(updateWorld)) updateCount++;
    }
    // The Rust harness pumps real clock phases at 20ms with a 16ms fixed step.
    public static int PrepareClock(UnityEngine.Object owner, int mode) {
        // Exercise both the built-in frame path and a managed loop based
        // on this exact release's PlayerLoop phase types.
        if (mode == 1)
            UnityEngine.LowLevel.PlayerLoop.SetPlayerLoop(UnityEngine.LowLevel.PlayerLoop.GetDefaultPlayerLoop());
        tickTarget = ((GameObject)owner).transform;
#if CORE2D
        clockProbe = new ChangeProbe();
        PhysicsWorld.RegisterTransformChange(tickTarget,clockProbe);
        atFixedScript = atFixedWorld = -1;
#endif
        tickTarget.position = new Vector3(0,0,9);
        tickTarget.rotation = Quaternion.identity;
        fixedCount = updateCount = 0;
        beforeSecond = scriptSecond = -1;
        if (mode==0) ((GameObject)owner).AddComponent<PhysicsClockProbe>();
        var cfg = default(PhysicsWorldDefinition);
        cfg.simulationSubSteps = 1;
        cfg.maximumLinearSpeed = 32;
        cfg.transformWriteMode = PhysicsWorld.TransformWriteMode.Fast2D;
#if CORE2D
        cfg.simulationType = PhysicsWorld.SimulationType.FixedUpdate;
#else
        cfg.simulateType = PhysicsWorld.SimulationType.FixedUpdate;
#endif
        tickWorld = PhysicsWorld.Create(cfg);
#if CORE2D
        cfg.simulationType = PhysicsWorld.SimulationType.Update;
#else
        cfg.simulateType = PhysicsWorld.SimulationType.Update;
#endif
        updateWorld = PhysicsWorld.Create(cfg);
        manualWorld = PhysicsWorld.Create(cfg);
        manualWorld.simulationType = PhysicsWorld.SimulationType.Script;
        if (manualWorld.simulationType != PhysicsWorld.SimulationType.Script ||
            tickWorld.simulationType != PhysicsWorld.SimulationType.FixedUpdate ||
            updateWorld.simulationType != PhysicsWorld.SimulationType.Update) return 560;
#if CORE2D
        tickWorld.transformTweenMode = (PhysicsWorld.TransformTweenMode)mode;
        if (mode==3) tickWorld.transformWriteCallbackTarget = new TweenObserver();
        tickWorld.syncInterpolation = mode==2;
        if ((int)tickWorld.transformTweenMode != mode || tickWorld.syncInterpolation != (mode==2)) return 561;
#else
        tickWorld.transformTweening = mode != 0;
        if (tickWorld.transformTweening != (mode != 0)) return 561;
#endif
        var def = PhysicsBodyDefinition.defaultDefinition;
        def.type = PhysicsBody.BodyType.Kinematic;
        def.linearVelocity = new Vector2(10,0);
        def.transformWriteMode = PhysicsBody.TransformWriteMode.Interpolate;
        ticking = tickWorld.CreateBody(def);
        ticking.transformObject = tickTarget;
        if (mode==1 || mode==2) {
            predicted = new GameObject("Predicted pose").transform;
            predicted.position = new Vector3(-10,8,6);
            def.transformWriteMode = PhysicsBody.TransformWriteMode.Extrapolate;
            var forward = tickWorld.CreateBody(def);
            forward.transformObject = predicted;
        }
        updating = updateWorld.CreateBody(def);
        manual = manualWorld.CreateBody(def);
        PhysicsEvents.PreSimulate += ObserveBefore;
        PhysicsEvents.PostSimulate += ObserveTick;
        return 0;
    }
    public static int CheckClock(int phase, int mode) {
#if CORE2D
        if (phase==0) {
            if (clockProbe.count!=1 || !object.ReferenceEquals(clockProbe.last,tickTarget)) return 619;
            if (atFixedScript!=(mode==2 ? 1 : 0)) return 621;
            if (atFixedWorld!=(mode==3 ? 0 : 1)) return 622;
            PhysicsWorld.UnregisterTransformChange(tickTarget,clockProbe);
        }
#endif
        if (fixedCount != (phase == 0 ? 1 : phase == 1 ? 1 : 3) || updateCount != phase+1) return 562;
        if (!Near(ticking.position.x,0.16f*fixedCount) ||
            !Near(updating.position.x,phase == 0 ? 0.20f : phase == 1 ? 0.24f : 0.56f) ||
            !Near(manual.position.x,0)) return 563;
        if (!Near((float)tickWorld.lastSimulationTimestamp,0.016f*fixedCount) ||
            !Near((float)updateWorld.lastSimulationTimestamp,phase == 0 ? 0.020f : phase == 1 ? 0.024f : 0.056f)) return 564;
        var samples = tickWorld.GetTransformWriteTweens();
        if (mode!=0 && (samples.Length!=(mode==3 ? 1 : 2) || !Near(samples[0].physicsTransform.position.x,ticking.position.x))) return 565;
        if ((mode==1 || mode==2) && (!Near(predicted.position.x,updating.position.x) ||
            !Near(predicted.position.y,0) || !Near(predicted.position.z,6))) return 570;
        if (!Near(tickTarget.position.x,mode == 0 ? ticking.position.x : phase == 0 ? 0.04f : phase == 1 ? 0.08f : 0.40f) ||
            !Near(tickTarget.position.z,9)) return 566;
        if (mode==3 && !Near(tickTarget.position.y,phase == 0 ? 4 : 8)) return 568;
        if (phase==2) {
            PhysicsEvents.PreSimulate -= ObserveBefore;
            PhysicsEvents.PostSimulate -= ObserveTick;
            if (mode==2 && !Near(beforeSecond,0.16f)) return 573;
            if (mode==1 && !Near(beforeSecond,0.08f)) return 574;
            if (!Near(scriptSecond,beforeSecond) || scriptSecond < 0) return 575;
#if COUNTS
            if (mode==2) {
                tickWorld.simulationType = PhysicsWorld.SimulationType.Script;
                if (tickWorld.GetTransformWriteTweens().Length!=2) return 571;
                tickWorld.transformTweenMode = PhysicsWorld.TransformTweenMode.Sequential;
                if (tickWorld.GetTransformWriteTweens().Length!=0) return 572;
            }
#endif
            if (mode!=0) {
                var clear = typeof(PhysicsWorld).GetMethod("ClearTransformWriteTweens",
                    System.Reflection.BindingFlags.NonPublic|System.Reflection.BindingFlags.Instance);
                clear.Invoke(tickWorld,null);
                if (tickWorld.GetTransformWriteTweens().Length != 0) return 569;
            }
            manualWorld.Simulate(0.1f);
            if (!Near(manual.position.x,1)) return 567;
            tickWorld.Destroy();
            manualWorld.Destroy();
            updateWorld.Destroy();
            tickTarget = null;
            predicted = null;
        }
        return 0;
    }

#if CORE2D
    sealed class ChangeProbe : PhysicsCallbacks.ITransformChangedCallback {
        public int count;
        public Transform last, write;
        public PhysicsWorld.TransformChangeReason reason;
        public void OnTransformChanged(PhysicsEvents.TransformChangeEvent change) {
            last = change.transform;
            reason = change.changeReason;
            ++count;
            if (!object.ReferenceEquals(write,null)) {
                write.localScale = new Vector3(2,3,4);
                write = null;
            }
        }
    }
    static ChangeProbe clockProbe;
    static int atFixedScript, atFixedWorld;
    public static void PrepareManualWatch(UnityEngine.Object owner) {
        tickTarget = ((GameObject)owner).transform;
        clockProbe = new ChangeProbe();
        PhysicsWorld.RegisterTransformChange(tickTarget,clockProbe);
        tickTarget.localPosition = new Vector3(8,1,2);
    }
    public static int CheckManualWatch() {
        if (PhysicsWorld.transformChangeMode!=PhysicsWorld.TransformChangeMode.Off ||
            clockProbe.count!=0 || PhysicsWorld.CheckTransformChanges()!=1 ||
            clockProbe.count!=1 || (int)clockProbe.reason!=9) return 623;
        PhysicsWorld.UnregisterTransformChange(tickTarget,clockProbe);
        return 0;
    }
    static int CheckWatchers(Transform root) {
        if (PhysicsWorld.transformChangeMode != PhysicsWorld.TransformChangeMode.FixedUpdate ||
            PhysicsWorld.CheckTransformChanges()!=0) return 611;
        var child = new GameObject("Watched child").transform;
        child.SetParent(root,false);
        var a = new ChangeProbe();
        var b = new ChangeProbe();
        var c = new ChangeProbe();
        PhysicsWorld.RegisterTransformChange(root,a);
        PhysicsWorld.RegisterTransformChange(root,a);
        PhysicsWorld.RegisterTransformChange(root,b);
        PhysicsWorld.RegisterTransformChange(child,c);
        if (PhysicsWorld.CheckTransformChanges()!=0) return 612;
        root.localPosition = new Vector3(1,2,3);
        root.position = new Vector3(4,5,6);
        root.hasChanged = false;
        if (a.count!=0 || PhysicsWorld.CheckTransformChanges()!=2) return 613;
        if (a.count!=1 || b.count!=1 || c.count!=1 || !object.ReferenceEquals(a.last,root) ||
            !object.ReferenceEquals(c.last,child) || root.hasChanged) return 614;
        if (a.reason!=(PhysicsWorld.TransformChangeReason.WorldPosition|PhysicsWorld.TransformChangeReason.LocalPosition) ||
            c.reason!=PhysicsWorld.TransformChangeReason.WorldPosition) return 615;
        PhysicsWorld.UnregisterTransformChange(root,a);
        b.write = child;
        root.localRotation = new Quaternion(0,0,0.6f,0.8f);
        root.localScale = new Vector3(3,2,1);
        if (PhysicsWorld.CheckTransformChanges()!=2 || a.count!=1 || b.count!=2 ||
            (int)b.reason!=54 || c.count!=2 || (int)c.reason!=7) return 616;
        if (PhysicsWorld.CheckTransformChanges()!=1 || c.count!=3 || (int)c.reason!=36 ||
            PhysicsWorld.CheckTransformChanges()!=0) return 617;
        child.SetParent(null,false);
        if (c.count!=4 || c.reason!=PhysicsWorld.TransformChangeReason.ParentHierarchy) return 620;
        child.localPosition = Vector3.one;
        PhysicsWorld.UnregisterTransformChange(child,c);
        PhysicsWorld.UnregisterTransformChange(root,b);
        root.localScale = Vector3.one;
        if (PhysicsWorld.CheckTransformChanges()!=0 || c.count!=4 || b.count!=2) return 618;
        return 0;
    }
#endif
    static Transform observed;
    static float afterWrite;
    static void ObserveWrite(PhysicsWorld w, float dt) { afterWrite = observed.position.x; }

    static int TransformWrites(Transform tr) {
        var cfg = default(PhysicsWorldDefinition);
        cfg.maximumLinearSpeed = 7;
        cfg.simulationSubSteps = 1;
        cfg.transformWriteMode = PhysicsWorld.TransformWriteMode.Fast2D;
        var w = PhysicsWorld.Create(cfg);
        var def = PhysicsBodyDefinition.defaultDefinition;
        def.type = PhysicsBody.BodyType.Kinematic;
        def.transformWriteMode = PhysicsBody.TransformWriteMode.Current;
        def.position = new Vector2(3, 2);
        def.rotation = new PhysicsRotate(Vector2.up);
        def.linearVelocity = new Vector2(2, 0);
        var b = w.CreateBody(def);
        if (w.transformWriteMode != PhysicsWorld.TransformWriteMode.Fast2D ||
            b.transformWriteMode != PhysicsBody.TransformWriteMode.Current ||
            !object.ReferenceEquals(b.transformObject,null)) return 533;
        tr.position = new Vector3(10, 9, 8);
        tr.rotation = new Quaternion(0.6f,0,0,0.8f);
        b.transformObject = tr;
        if (!object.ReferenceEquals(b.transformObject,tr)) return 534;
        w.paused = true;
        w.Simulate(0.5f);
        if (!Near(tr.position.x,10) || !Near(b.position.x,3)) return 548;
        w.paused = false;
        observed = tr;
        afterWrite = -1;
        PhysicsEvents.PostSimulate += ObserveWrite;
        w.Simulate(0.5f);
        PhysicsEvents.PostSimulate -= ObserveWrite;
        observed = null;
        if (!Near(afterWrite,4)) return 549;
        var p = tr.position;
        var r = tr.rotation;
        if (!Near(p.x,4) || !Near(p.y,2) || !Near(p.z,8) ||
            !Near(r.z,0.707107f) || !Near(r.w,0.707107f) || !Near(r.x,0)) return 535;
        b.transformWriteMode = PhysicsBody.TransformWriteMode.Off;
        w.Simulate(0.5f);
        if (!Near(tr.position.x,4) || !Near(b.position.x,5)) return 536;
        b.transformWriteMode = PhysicsBody.TransformWriteMode.Interpolate;
        w.transformWriteMode = PhysicsWorld.TransformWriteMode.Off;
        w.Simulate(0.5f);
        if (!Near(tr.position.x,4) || !Near(b.position.x,6)) return 537;
#if COUNTS
        planeChanges = 0;
        PhysicsEvents.WorldTransformPlaneChange += PlaneChanged;
#endif
        w.transformPlane = PhysicsWorld.TransformPlane.XZ;
        w.transformPlane = PhysicsWorld.TransformPlane.XZ;
#if COUNTS
        PhysicsEvents.WorldTransformPlaneChange -= PlaneChanged;
        if (planeChanges != 1) return 538;
#endif
        w.transformWriteMode = PhysicsWorld.TransformWriteMode.Fast2D;
        tr.position = new Vector3(10, 9, 8);
        w.Simulate(0.5f);
        p = tr.position;
        if (w.transformPlane != PhysicsWorld.TransformPlane.XZ ||
            !Near(p.x,7) || !Near(p.y,9) || !Near(p.z,2) || !Near(tr.rotation.y,-0.707107f)) return 539;
        w.transformPlane = PhysicsWorld.TransformPlane.ZY;
        w.transformWriteMode = PhysicsWorld.TransformWriteMode.Slow3D;
        tr.rotation = new Quaternion(0,0,0.6f,0.8f);
        w.Simulate(0.5f);
        p = tr.position;
        r = tr.rotation;
        if (!Near(p.x,7) || !Near(p.y,2) || !Near(p.z,8) || Near(r.z,0)) return 540;
        b.transformObject = null;
        w.Simulate(0.5f);
        if (!object.ReferenceEquals(b.transformObject,null) || !Near(tr.position.z,8)) return 541;
#if CORE2D
        var custom = new PhysicsWorld.TransformPlaneCustom(new Vector3(1,4,-3), Vector3.zero);
        w.transformPlaneCustom = custom;
        if (!Near(w.transformPlaneCustom.translate.z,-3)) return 542;
        w.transformPlane = PhysicsWorld.TransformPlane.Custom;
        b.transformObject = tr;
        w.Simulate(0.5f);
        p = tr.position;
        if (!Near(p.x,11) || !Near(p.y,6) || !Near(p.z,-3)) return 543;
        var writer = new Writer();
        w.transformPlane = PhysicsWorld.TransformPlane.XY;
        w.transformWriteCallbackTarget = writer;
        w.transformWriteMode = PhysicsWorld.TransformWriteMode.Custom;
        if (!object.ReferenceEquals(w.transformWriteCallbackTarget,writer)) return 545;
        w.Simulate(0.5f);
        if (writer.calls != 1 || !Near(tr.position.y,30)) return 546;
        w.transformWriteCallbackTarget = null;
        if (w.transformWriteCallbackTarget != null) return 547;
        var targetPos = new Vector3(3,4,5);
        var targetRot = new Quaternion(0.6f,0,0,0.8f);
        PhysicsWorld.SetTransform(tr,ref targetPos,ref targetRot);
        targetPos = new Vector3(12,13,14);
        PhysicsWorld.SetTransform(tr,ref targetPos);
        if (!Near(tr.position.x,12) || !Near(tr.rotation.x,0.6f)) return 550;
#endif
        // Force the child to precede the parent in the update list. Both
        // world-space poses must survive, including the child's old Z.
        w.transformPlane = PhysicsWorld.TransformPlane.XY;
        w.transformWriteMode = PhysicsWorld.TransformWriteMode.Fast2D;
        var child = new GameObject("Physics child").transform;
        child.SetParent(tr,false);
        child.position = new Vector3(-1,-2,15);
        b.transformObject = child;
        def.position = new Vector2(2,3);
        var parent = w.CreateBody(def);
        parent.transformObject = tr;
        w.Simulate(0.5f);
        p = child.position;
        if (!Near(p.x,b.position.x) || !Near(p.y,2) || !Near(p.z,15) ||
            !Near(tr.position.x,3) || !Near(tr.position.y,3)) return 544;
        // A stationary body has no update event. Leave external edits alone.
        b.linearVelocity = Vector2.zero;
        parent.linearVelocity = Vector2.zero;
        child.position = new Vector3(11,12,13);
        w.Simulate(0.5f);
        if (!Near(child.position.y,12)) return 551;
#if COUNTS
        // Invalid entries do not consume a TransformAccessArray slot.
        var pose = new PhysicsBody.BatchTransform(b);
        pose.position = new Vector2(8, 9);
        if (PhysicsBody.SetBatchTransform(new [] {default(PhysicsBody.BatchTransform), pose}, true) != 1 ||
            !Near(child.position.x,8) || !Near(child.position.y,9) || !Near(child.position.z,13) ||
            !Near(b.position,8,9)) return 570;
        pose.position = new Vector2(14, 15);
        try {
            PhysicsBody.SetBatchTransform(new [] {pose, pose}, true);
            return 571;
        } catch (System.ArgumentException) {}
        if (!Near(b.position,8,9) || !Near(child.position.x,8)) return 572;
        var other = PhysicsWorld.Create(cfg);
        var foreign = other.CreateBody(def);
        var extra = new GameObject("Physics foreign").transform;
        foreign.transformObject = extra;
        try {
            PhysicsBody.SetBatchTransform(new [] {pose, new PhysicsBody.BatchTransform(foreign)}, true);
            return 575;
        } catch (System.ArgumentException) {}
        if (!Near(b.position,8,9)) return 576;
        // Unity walks GetBodies order, which can differ from creation order
        // after recycling a body slot.
        var order = w.GetBodies();
        var owned = w.GetOwnedTransforms();
        try {
            if (owned.length != 2 || order.Length != 2) return 577;
            for (int i=0; i<order.Length; i++)
                if (!object.ReferenceEquals(owned[i],order[i].transformObject)) return 580;
        } finally { owned.Dispose(); order.Dispose(); }
        other.Destroy();
        b.transformObject = null;
        try {
            PhysicsBody.SetBatchTransform(new [] {pose}, true);
            return 573;
        } catch (System.ArgumentException) {}
        if (!Near(b.position,8,9)) return 574;
#endif
        b.Destroy();
        var reused = w.CreateBody(def);
        if (!object.ReferenceEquals(reused.transformObject,null)) return 552;
        w.Destroy();
        return 0;
    }

    public static int Owners(UnityEngine.Object owner) {
#if CORE2D
        int watchers = CheckWatchers(((GameObject)owner).transform);
        if (watchers!=0) return watchers;
#endif
        int writeCheck = TransformWrites(((GameObject)owner).transform);
        if (writeCheck != 0) return writeCheck;
        var cfg = default(PhysicsWorldDefinition);
        cfg.maximumLinearSpeed = 7;
        cfg.simulationSubSteps = 1;
        var w = PhysicsWorld.Create(cfg);
        var b = w.CreateBody(PhysicsBodyDefinition.defaultDefinition);
        var a = b.CreateShape(CircleGeometry.Create(1));
        var pts = new[]{Vector2.zero,Vector2.right,Vector2.up};
        var cd = PhysicsChainDefinition.defaultDefinition;
#if CORE2D
        var c = b.CreateChain(pts,cd);
#else
        var buf = new Unity.Collections.NativeArray<Vector2>(pts,Unity.Collections.Allocator.Persistent);
        PhysicsChain c;
        try { c=b.CreateChain(new ChainGeometry(buf),cd); } finally { buf.Dispose(); }
#endif
        if (w.isOwned || b.isOwned || a.isOwned || c.isOwned ||
            !object.ReferenceEquals(a.GetOwner(),null)) return 235;
        var shared = PhysicsWorld.defaultWorld;
        shared.SetOwner(owner);
        if (shared.isOwned || !object.ReferenceEquals(shared.GetOwner(),null)) return 248;
        var wk = w.SetOwner(owner);
        var bk = b.SetOwner(owner);
        var ak = a.SetOwner(owner);
        var ck = c.SetOwner(owner);
        if (!w.isOwned || !b.isOwned || !a.isOwned || !c.isOwned ||
            wk==0 || bk==0 || ak==0 || ck==0) return 236;
        if (!object.ReferenceEquals(w.GetOwner(),owner) || !object.ReferenceEquals(b.GetOwner(),owner) ||
            !object.ReferenceEquals(a.GetOwner(),owner) || !object.ReferenceEquals(c.GetOwner(),owner)) return 237;
        var tag = new PhysicsUserData();
        tag.intValue = 619;
        var jd=PhysicsIgnoreJointDefinition.defaultDefinition;
        jd.bodyA=b;
        var endpoint=PhysicsBodyDefinition.defaultDefinition;
        endpoint.type=PhysicsBody.BodyType.Dynamic;
        jd.bodyB=w.CreateBody(endpoint);
        PhysicsJoint joint=PhysicsIgnoreJoint.Create(w,jd);
        var jk=joint.SetOwner(owner);
        joint.userData=tag;
        joint.SetOwnerUserData(tag,jk);
        if (!joint.isOwned || !object.ReferenceEquals(joint.GetOwner(),owner) ||
            joint.userData.intValue!=619 || joint.ownerUserData.intValue!=619 || joint.Destroy()) return 348;
#if COUNTS
        // GameObjects are not Component owners. Shape and joint Components
        // contribute their transforms once each, in first-seen order.
        var beforeOwners = w.GetOwnedTransforms();
        try { if (beforeOwners.length != 0) return 578; }
        finally { beforeOwners.Dispose(); }
        var ownedShape = b.CreateShape(CircleGeometry.Create(1));
        var first = ((GameObject)owner).transform;
        var second = new GameObject("Joint owner").transform;
        var shapeKey = ownedShape.SetOwner(first);
        var another = b.CreateShape(CircleGeometry.Create(1));
        var anotherKey = another.SetOwner(first);
        var joint2 = (PhysicsJoint)PhysicsIgnoreJoint.Create(w,jd);
        var jointKey = joint2.SetOwner(second);
        var group = w.GetOwnedTransforms();
        try {
            if (group.length != 2 || !object.ReferenceEquals(group[0],first) ||
                !object.ReferenceEquals(group[1],second)) return 579;
        } finally { group.Dispose(); }
        joint2.Destroy(jointKey);
        another.Destroy(true, anotherKey);
        ownedShape.Destroy(true, shapeKey);
        var jt=new PhysicsUserData();
        jt.intValue=24;
        var set=new[]{joint,default(PhysicsJoint)};
        PhysicsJoint.SetOwnerUserData(set,jt,jk);
        if (PhysicsJoint.SetUserData(set,jt)!=1 || joint.ownerUserData.intValue!=24 || joint.userData.intValue!=24) return 349;
        PhysicsJoint.SetOwnerUserData(set,new[]{tag,jt},jk);
        if (PhysicsJoint.SetUserData(set,new[]{tag,jt})!=1 || joint.ownerUserData.intValue!=619 || joint.userData.intValue!=619) return 350;
#endif
        if (!joint.Destroy(jk)) return 351;
        b.SetOwnerUserData(tag);
        if (b.ownerUserData.intValue!=0) return 238;
        b.SetOwnerUserData(tag,bk);
        if (b.ownerUserData.intValue!=619) return 239;
#if CORE2D
        if (wk!=PhysicsWorld.CreateOwnerKey(owner) || ak!=wk || bk!=wk || ck!=wk) return 240;
        b.SetOwner(null,17);
        if (!object.ReferenceEquals(b.GetOwner(),owner) || b.Destroy(17)) return 241;
#endif
#if COUNTS
        var reserved = PhysicsWorld.defaultWorld;
        if (reserved.GetName()!="Default World") return 669;
        reserved.SetName("unexpected");
        if (reserved.GetName()!="Default World") return 670;
        var invalid = default(PhysicsWorld);
        invalid.SetName("bad");
        if (invalid.GetName()!="World #0") return 671;
        string fallback = w.GetName();
        if (!fallback.StartsWith("World #")) return 656;
        w.SetName("ignored", wk^1);
        if (w.GetName()!=fallback) return 657;
        string marker = "\u65e5\u672c\u8a9e\U0001f310";
        w.SetName(marker, wk);
        if (w.GetName()!=marker || w.GetName()!=marker) return 658;
        string limit = new string('a',63);
        w.SetName(limit+"\U0001f310", wk);
        if (w.GetName()!=limit) return 659;
        w.SetName("",wk);
        if (w.GetName()!=fallback) return 660;
        w.SetName(marker,wk);
        w.SetName(null,wk);
        if (w.GetName()!=fallback) return 661;
#endif
        if (w.Destroy() || b.Destroy() || a.Destroy(true) || c.Destroy()) return 242;
        if (!a.Destroy(true,ak) || !c.Destroy(ck) || !b.Destroy(bk) || !w.Destroy(wk)) return 243;
#if COUNTS
        var world=PhysicsWorld.defaultWorld;
        var free=world.CreateBody(PhysicsBodyDefinition.defaultDefinition);
        var owned=world.CreateBody(PhysicsBodyDefinition.defaultDefinition);
        var left=owned.CreateShape(CircleGeometry.Create(1));
        var right=owned.CreateShape(CircleGeometry.Create(2));
        PhysicsShape.SetOwner(new[]{right},owner,79);
        PhysicsShape.DestroyBatch(new[]{left,right},true);
        if (left.isValid || !right.isValid) return 244;
        PhysicsShape.DestroyBatch(new[]{right},true,79);
        if (right.isValid) return 245;
        PhysicsBody.SetOwner(new[]{owned},owner,81);
        PhysicsBody.DestroyBatch(new[]{free,owned});
        if (free.isValid || !owned.isValid) return 246;
        PhysicsBody.DestroyBatch(new[]{owned},81);
        if (owned.isValid) return 247;
#endif
        return 0;
    }

    static int Chains() {
        var w = PhysicsWorld.defaultWorld;
        w.gravity = Vector2.zero;
        w.simulationSubSteps = 1;
        var bd = PhysicsBodyDefinition.defaultDefinition;
        bd.position = new Vector2(4,3);
        var b = w.CreateBody(bd);
        var cd = PhysicsChainDefinition.defaultDefinition;
        if (!cd.isLoop || !cd.triggerEvents || !Near(cd.surfaceMaterial.friction,0.6f)) return 207;
        cd.isLoop = false;
        var pts = new[]{new Vector2(8,4),new Vector2(2,0),Vector2.zero,
            new Vector2(-2,0), new Vector2(-7,1)};
#if CORE2D
        var line = b.CreateChain(pts,cd);
#else
        // ChainGeometry holds a raw pointer. Keep the storage live through
        // the engine call even when the managed collector moves its arrays.
        var openBuffer = new Unity.Collections.NativeArray<Vector2>(pts,Unity.Collections.Allocator.Persistent);
        PhysicsChain line;
        try { line = b.CreateChain(new ChainGeometry(openBuffer),cd); }
        finally { openBuffer.Dispose(); }
#endif
        if (!line.isValid || line.segmentCount!=2 || b.shapeCount!=2 || line.body!=b ||
            line.world!=w || !Near(line.aabb.lowerBound,2,3) || !Near(line.aabb.upperBound,6,3)) return 208;
        var segs = line.GetSegments();
        if (segs.Length!=2 || !segs[0].isChainSegment || !segs[1].triggerEvents ||
            segs[0].chain!=line || line.GetSegmentIndex(segs[1])!=1) return 209;
        var geom = segs[0].chainSegmentGeometry;
        if (!Near(geom.ghost1,8,4) || !Near(geom.ghost2,-2,0) ||
            !Near(geom.segment.point1,2,0) || !Near(geom.segment.point2,0,0)) return 210;
        PhysicsShape hit;
        var closest = line.ClosestPoint(new Vector2(3,7),out hit);
        if (!Near(closest,3,3) || hit!=segs[1]) return 211;
        var ray = line.CastRay(new PhysicsQuery.CastRayInput(new Vector2(5,5),new Vector2(0,-4)),out hit);
        if (hit!=segs[0] || !Near(ray.fraction,0.5f) || !Near(ray.normal,0,1)) return 212;
        line.CastRay(new PhysicsQuery.CastRayInput(new Vector2(5,1),new Vector2(0,4)),out hit);
        if (hit.isValid) return 213;
        var sweep = line.CastShape(new PhysicsQuery.CastShapeInput(
            CircleGeometry.Create(0.25f,new Vector2(3,5)),new Vector2(0,-4)),out hit);
        if (hit!=segs[1] || sweep.fraction<0.43f || sweep.fraction>0.45f) return 214;
        line.friction = 0.24f;
        line.bounciness = 0.4f;
        line.frictionMixing = PhysicsShape.SurfaceMaterial.MixingMode.Minimum;
        line.bouncinessMixing = PhysicsShape.SurfaceMaterial.MixingMode.Average;
        if (!Near(line.friction,0.24f) || !Near(line.bounciness,0.4f) ||
            !Near(segs[1].friction,0.24f) || !Near(segs[1].bounciness,0.4f) ||
            line.frictionMixing!=PhysicsShape.SurfaceMaterial.MixingMode.Minimum ||
            line.bouncinessMixing!=PhysicsShape.SurfaceMaterial.MixingMode.Average ||
            segs[1].frictionMixing!=line.frictionMixing) return 215;
        bd.type = PhysicsBody.BodyType.Dynamic;
        bd.position = new Vector2(3,3.55f);
        var ball = w.CreateBody(bd);
        var child = ball.CreateShape(CircleGeometry.Create(0.5f));
        child.contactEvents = true;
        ball.linearVelocity = Vector2.down;
        w.Simulate(0.1f);
        if (ball.linearVelocity.y<0.39f || w.contactBeginEvents.Length!=1) return 216;
        if (!ball.Destroy()) return 217;
#if CORE2D
        line.UpdateVertices(new[]{Vector2.zero,Vector2.right,Vector2.up},true);
        if (!Near(line.aabb.upperBound,6,3)) return 218;
        for (int i=0;i<pts.Length;i++) pts[i] += Vector2.up;
        line.UpdateVertices(pts,false);
        if (!Near(line.aabb.upperBound,6,4) || !segs[1].isValid ||
            !Near(segs[1].chainSegmentGeometry.segment.point1,0,1)) return 219;
#endif
        if (line.Destroy(17) || !line.Destroy() || line.isValid || segs[0].isValid ||
            segs[1].isValid || b.shapeCount!=0) return 220;
        segs.Dispose();
        cd.isLoop = true;
        cd.triggerEvents = false;
        var triangle = new[]{Vector2.zero,Vector2.right,Vector2.up};
#if CORE2D
        var degenerate=b.CreateChain(new[]{Vector2.zero,Vector2.right,Vector2.right,Vector2.up},cd);
        if (degenerate.isValid || b.shapeCount!=0) return 249;
        var loop = b.CreateChain(triangle,cd);
#else
        var closedBuffer = new Unity.Collections.NativeArray<Vector2>(triangle,Unity.Collections.Allocator.Persistent);
        PhysicsChain loop;
        try { loop = b.CreateChain(new ChainGeometry(closedBuffer),cd); }
        finally { closedBuffer.Dispose(); }
#endif
        if (!loop.isValid || loop==line || loop.segmentCount!=3 || b.shapeCount!=3) return 221;
        var tri = loop.GetSegments();
        var chainReceiver=new Receiver();
        loop.callbackTarget=chainReceiver;
        if (!object.ReferenceEquals(loop.callbackTarget,chainReceiver) ||
            !object.ReferenceEquals(tri[2].callbackTarget,chainReceiver)) return 385;
        loop.callbackTarget=null;
        if (tri[2].callbackTarget!=null) return 386;
        var last = tri[2].chainSegmentGeometry;
        if (tri[2].triggerEvents || !Near(last.segment.point1,0,1) ||
            !Near(last.segment.point2,0,0) || !Near(last.ghost1,1,0) || !Near(last.ghost2,1,0)) return 222;
#if CORE2D
        loop.UpdateVertices(new[]{Vector2.zero,2*Vector2.right,3*Vector2.up},true);
        if (!Near(loop.aabb.upperBound,6,6) || !Near(tri[2].chainSegmentGeometry.ghost2,2,0) ||
            loop.GetSegmentIndex(tri[2])!=2) return 250;
#endif
        int dataCheck = UserData(w,b,loop,tri[0],tri[1]);
        if (dataCheck!=0) return dataCheck;
        if (!b.Destroy() || loop.isValid || tri[1].isValid) return 223;
        tri.Dispose();
        return 0;
    }

    static int UserData(PhysicsWorld w,PhysicsBody wall,PhysicsChain chain,PhysicsShape a,PhysicsShape b) {
        var tag = new PhysicsUserData();
        tag.intValue = -47;
        tag.floatValue = 1.25f;
        tag.int64Value = 0xfedcba9876543210UL;
        tag.boolValue = true;
#if COUNTS
        tag.vector3IntValue = new Vector3Int(-10,45,214);
#endif
        var other = tag;
        other.intValue = 300;
        other.int64Value = 0;
        other.boolValue = false;
        w.userData = tag;
        w.SetOwnerUserData(other);
        wall.userData = other;
        wall.SetOwnerUserData(tag);
        chain.userData = tag;
        chain.SetOwnerUserData(other);
        a.userData = other;
        a.SetOwnerUserData(tag);
        a.SetOwnerUserData(other,91);
        if (w.userData.int64Value!=tag.int64Value || w.ownerUserData.intValue!=300 ||
            wall.userData.boolValue || wall.ownerUserData.intValue!=-47 ||
            chain.userData.intValue!=-47 || chain.ownerUserData.intValue!=300 ||
            a.userData.intValue!=300 || !a.ownerUserData.boolValue || !Near(a.ownerUserData.floatValue,1.25f) ||
            b.userData.intValue!=0) return 224;
        var bd = PhysicsBodyDefinition.defaultDefinition;
        bd.type = PhysicsBody.BodyType.Dynamic;
        bd.position = new Vector2(50,5);
        var mover = w.CreateBody(bd);
        mover.userData = tag;
        mover.SetOwnerUserData(other);
#if COUNTS
        if (w.userData.vector3IntValue.z!=214) return 225;
        var bodies = new[]{wall,default(PhysicsBody),mover};
        var shapes = new[]{a,default(PhysicsShape),b};
        if (PhysicsBody.SetUserData(bodies,other)!=1 || mover.userData.intValue!=300 ||
            PhysicsShape.SetUserData(shapes,tag)!=1 || !b.userData.boolValue) return 226;
        if (PhysicsBody.SetUserData(bodies,new[]{other,other,tag})!=1 || mover.userData.intValue!=-47 ||
            PhysicsShape.SetUserData(shapes,new[]{tag,tag,other})!=1 || b.userData.boolValue) return 227;
        PhysicsBody.SetOwnerUserData(bodies,tag);
        PhysicsShape.SetOwnerUserData(shapes,tag);
        if (mover.ownerUserData.intValue!=-47 || b.ownerUserData.intValue!=-47) return 228;
        PhysicsBody.SetOwnerUserData(bodies,new[]{tag,tag,other});
        PhysicsShape.SetOwnerUserData(shapes,new[]{tag,tag,other});
        if (mover.ownerUserData.intValue!=300 || b.ownerUserData.intValue!=300) return 229;
#endif
        w.sleepingAllowed = true;
        mover.linearVelocity = new Vector2(2,0);
        w.Simulate(0.125f);
        var events = w.bodyUpdateEvents;
        if (events.Length!=1 || events[0].body!=mover || events[0].fellAsleep ||
            !Near(events[0].transform.position,50.25f,5)) return 230;
        // User data and the event pose are values. A later change to the
        // caller's struct must not mutate a previously returned snapshot.
        var users = w.GetBodyUpdateUserData();
        var owners = w.GetBodyUpdateOwnerUserData();
        if (users.Length!=1 || owners.Length!=1 || users[0].int64Value!=tag.int64Value ||
            owners[0].intValue!=300) return 231;
        mover.userData = other;
        if (users[0].intValue!=-47 || !Near(events[0].transform.position,50.25f,5)) return 251;
        users.Dispose();
        owners.Dispose();
        mover.linearVelocity = Vector2.zero;
        for (int i=0;i<3;i++) w.Simulate(0.125f);
        w.Simulate(0.125f);
        events = w.bodyUpdateEvents;
        if (events.Length!=1 || events[0].body!=mover || !events[0].fellAsleep) return 232;
        w.Simulate(0.125f);
        if (w.bodyUpdateEvents.Length!=0 || !mover.Destroy()) return 233;
        var fresh = w.CreateBody(bd);
        if (fresh.userData.intValue!=0 || fresh.ownerUserData.int64Value!=0 || !fresh.Destroy()) return 234;
        return 0;
    }

    static int FaceContacts() {
        var w = PhysicsWorld.defaultWorld;
        w.gravity = Vector2.zero;
        w.simulationSubSteps = 1;
        var ground = w.CreateBody(PhysicsBodyDefinition.defaultDefinition);
        var floor = ground.CreateShape(SegmentGeometry.Create(new Vector2(-5,0), new Vector2(5,0)));
        var def = PhysicsBodyDefinition.defaultDefinition;
        def.type = PhysicsBody.BodyType.Dynamic;
        def.position = new Vector2(0,1.1f);
        var box = w.CreateBody(def);
        var s = box.CreateShape(PolygonGeometry.CreateBox(new Vector2(2,2)));
        s.hitEvents = true;
        s.friction = 0;
        floor.friction = 0;
        box.linearVelocity = new Vector2(1,-2);
        w.Simulate(0.1f);
        var list = s.GetContacts();
        if (list.Length!=1 || w.contactHitEvents.Length!=1 || w.contactBeginEvents.Length!=1) return 181;
        var m = list[0].manifold;
        var key = list[0].contactId;
        list.Dispose();
        if (m.pointCount!=2 || !Near(box.linearVelocity,1,0) ||
            !Near(box.angularVelocity,0) || !Near(box.position,0.1f,1)) return 182;
        var p = m.points[0];
        var q = m.points[1];
        if (p.id==q.id || p.persisted || q.persisted ||
            !Near(p.normalImpulse,4) || !Near(q.normalImpulse,4) ||
            !Near(p.separation,-0.1f) || !Near(q.separation,-0.1f)) return 183;
#if COUNTS
        var d = p.pointA - q.pointA;
#else
        var d = p.point - q.point;
#endif
        if (!Near(Mathf.Abs(d.x),2) || !Near(d.y,0)) return 184;
        w.gravity = new Vector2(0,-10);
        for (int i=0;i<20;i++) w.Simulate(0.05f);
        if (!key.isValid || !Near(box.position,1.1f,1-GravityCompression(0.05f,20)) || !Near(box.angularVelocity,0)) return 185;
        var live = key.contact.manifold;
        if (live.pointCount!=2 || !live.points[0].persisted || !live.points[1].persisted ||
            live.points[0].id!=p.id || live.points[1].id!=q.id ||
            !Near(live.points[0].normalImpulse+live.points[1].normalImpulse,2)) return 186;
        // A shallow tilt raises the right corner clear of the ground. Only
        // the left corner gets an impulse, producing clockwise rotation.
        w.gravity = Vector2.zero;
        box.rotation = new PhysicsRotate(new Vector2(0.8f,0.6f));
        box.position = new Vector2(0,1.45f);
        box.linearVelocity = Vector2.down;
        w.Simulate(0.1f);
        var corner = s.GetContacts();
        if (corner.Length!=1 || corner[0].manifold.pointCount!=1 ||
            box.angularVelocity>=0 || key.isValid) return 187;
        corner.Dispose();
        if (!box.Destroy() || !ground.Destroy()) return 188;
#if COUNTS
        return EventGroups();
#else
        return 0;
#endif
    }

#if COUNTS
    static int EventGroups() {
        var w = PhysicsWorld.defaultWorld;
        if (!w.eventGroupingAllowed) return 189;
        var g = PhysicsWorld.CreateGroup();
        var h = PhysicsWorld.CreateGroup();
        if (g.groupIndex==0 || h.groupIndex==0 || g.groupIndex==h.groupIndex) return 190;
        var def = PhysicsBodyDefinition.defaultDefinition;
        var wall = w.CreateBody(def);
        def.type = PhysicsBody.BodyType.Dynamic;
        def.position = new Vector2(0,0.9f);
        var mover = w.CreateBody(def);
        var left = CircleGeometry.Create(0.5f,new Vector2(-2,0));
        var right = CircleGeometry.Create(0.5f,new Vector2(2,0));
        var a = wall.CreateShape(left);
        var b = wall.CreateShape(right);
        var c = mover.CreateShape(left);
        var d = mover.CreateShape(right);
        var span = new[]{a,default(PhysicsShape),b};
        if (a.physicsGroup.groupIndex!=0 || PhysicsShape.SetPhysicsGroup(span,g)!=1 ||
            a.physicsGroup.groupIndex!=g.groupIndex || b.physicsGroup.groupIndex!=g.groupIndex) return 191;
        c.physicsGroup = h;
        d.physicsGroup = h;
        var f = a.contactFilter;
        var f1 = f; f1.groupIndex = -1;
        var f2 = f; f2.groupIndex = -2;
        if (PhysicsShape.SetContactFilter(span,new[]{f1,f,f2})!=1 ||
            a.contactFilter.groupIndex!=-1 || b.contactFilter.groupIndex!=-2) return 192;
        if (PhysicsShape.SetContactFilter(span,f)!=1 ||
            a.contactFilter.groupIndex!=0 || b.contactFilter.groupIndex!=0) return 193;
        var dm = new[]{c,default(PhysicsShape),d,c};
        var shapeDef = c.definition;
        shapeDef.density = 2;
        if (PhysicsShape.SetBatchDefinition(dm,shapeDef)!=1 ||
            !Near(mover.mass,Mathf.PI) || !Near(c.GetDensity(),2) || !Near(d.GetDensity(),2) ||
            c.physicsGroup.groupIndex!=h.groupIndex) return 201;
        var surface = a.surfaceMaterial;
        var one = surface; one.friction = 0.2f;
        var two = surface; two.friction = 0.8f;
        if (PhysicsShape.SetSurfaceMaterial(span,new[]{one,surface,two})!=1 ||
            !Near(a.friction,0.2f) || !Near(b.friction,0.8f)) return 202;
        if (PhysicsShape.SetSurfaceMaterial(span,surface)!=1 ||
            !Near(a.friction,surface.friction) || !Near(b.friction,surface.friction)) return 203;
        a.contactEvents = true;
        b.contactEvents = true;
        w.Simulate(0.05f);
        var starts = w.contactBeginEvents;
        if (starts.Length!=2 || starts[0].firstGroup==starts[1].firstGroup) return 194;
        mover.position = new Vector2(0,3);
        w.Simulate(0.05f);
        var ends = w.contactEndEvents;
        if (ends.Length!=2 || ends[0].lastGroup==ends[1].lastGroup) return 195;
        a.isTrigger = true;
        b.isTrigger = true;
        a.triggerEvents = true;
        b.triggerEvents = true;
        c.triggerEvents = true;
        d.triggerEvents = true;
        mover.position = Vector2.zero;
        w.Simulate(0.05f);
        var entered = w.triggerBeginEvents;
        if (entered.Length!=2 || entered[0].firstGroup==entered[1].firstGroup) return 196;
        mover.position = new Vector2(0,3);
        w.Simulate(0.05f);
        var exited = w.triggerEndEvents;
        if (exited.Length!=2 || exited[0].lastGroup==exited[1].lastGroup) return 197;
        w.eventGroupingAllowed = false;
        mover.position = Vector2.zero;
        w.Simulate(0.05f);
        entered = w.triggerBeginEvents;
        if (w.eventGroupingAllowed || entered.Length!=2 ||
            !entered[0].firstGroup || !entered[1].firstGroup) return 198;
        mover.position = new Vector2(0,3);
        w.Simulate(0.05f);
        exited = w.triggerEndEvents;
        if (exited.Length!=2 || !exited[0].lastGroup || !exited[1].lastGroup) return 200;
        w.eventGroupingAllowed = true;
        mover.position = Vector2.zero;
        w.Simulate(0.05f);
        if (!a.Destroy(true)) return 204;
        w.Simulate(0.05f);
        exited = w.triggerEndEvents;
        if (exited.Length!=1 || exited[0].lastGroup || w.triggerBeginEvents.Length!=0) return 205;
        if (!mover.Destroy() || !wall.Destroy()) return 199;
        w.Simulate(0.05f);
        exited = w.triggerEndEvents;
        if (exited.Length!=1 || !exited[0].lastGroup) return 206;
        return 0;
    }
#endif
}

public sealed class PhysicsClockProbe : MonoBehaviour {
    void FixedUpdate() { PhysicsCoreBodies.OnFixedTick(); }
}
