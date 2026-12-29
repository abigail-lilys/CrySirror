// SPDX-License-Identifier: MPL-2.0
using System;
using System.Collections.Generic;
using UnityEngine;

public class BreakRecorder : MonoBehaviour {
    public float force = -1;
    public bool present;
    void OnJointBreak(float f) { force = f; present = GetComponent<Joint>() != null; }
}

public static class Probe {
    static void Check(bool ok, string what) {
        if (!ok) throw new Exception(what);
    }
    static void Near(float got, float want, float slack, string what) {
        Check(Mathf.Abs(got - want) <= slack, what + ": " + got + " != " + want);
    }
    static void Step(int n) { for (int i = 0; i < n; i++) Physics.Simulate(0.02f); }

    static Rigidbody Body(string name, Vector3 at) {
        var body = new GameObject(name, typeof(SphereCollider)).AddComponent<Rigidbody>();
        body.transform.position = at;
        body.sleepThreshold = 0;
        return body;
    }

    static void Hinge() {
        var door = Body("door", new Vector3(100, 0, 0));
        door.useGravity = false;
        door.angularDrag = 0;
        var hinge = door.gameObject.AddComponent<HingeJoint>();
        hinge.axis = Vector3.up;
        hinge.anchor = new Vector3(-1, 0, 0);
        hinge.useMotor = true;
        hinge.motor = new JointMotor { targetVelocity = 45, force = 1000 };
        Step(50);
        Near(hinge.velocity, 45, 2, "hinge velocity");
        Near(hinge.angle, 45, 4, "hinge angle");
        Check(Quaternion.Angle(door.transform.rotation, Quaternion.Euler(0, 45, 0)) < 4, "door turned about its axis");
        Check((door.transform.TransformPoint(hinge.anchor) - new Vector3(99, 0, 0)).magnitude < 0.02f, "door hinge slipped");
        hinge.limits = new JointLimits { min = -10, max = 60 };
        hinge.useLimits = true;
        Step(100);
        Near(hinge.angle, 60, 2, "hinge limit");
        hinge.useMotor = false;
        hinge.spring = new JointSpring { spring = 50, damper = 20, targetPosition = 10 };
        hinge.useSpring = true;
        Step(300);
        Near(hinge.angle, 10, 1, "hinge spring");
        UnityEngine.Object.DestroyImmediate(door.gameObject);
    }

    static void FixedAndBreak() {
        var top = Body("top", new Vector3(200, 5, 0));
        top.isKinematic = true;
        var weight = Body("weight", new Vector3(200, 3, 0));
        weight.mass = 2;
        var joint = weight.gameObject.AddComponent<FixedJoint>();
        joint.connectedBody = top;
        Step(50);
        Check((weight.position - new Vector3(200, 3, 0)).magnitude < 0.02f, "fixed joint sags");
        Near(joint.currentForce.magnitude, 2 * 9.81f, 1, "carried weight");
        Check((joint.connectedAnchor - new Vector3(0, -2, 0)).magnitude < 0.01f, "connected anchor");
        top.MovePosition(new Vector3(201, 5, 0));
        Step(30);
        Near(weight.position.x, 201, 0.05f, "follows its connected body");
        var recorder = weight.gameObject.AddComponent<BreakRecorder>();
        joint.breakForce = 10;
        Step(2);
        Check(recorder.force > 10 && recorder.present, "OnJointBreak " + recorder.force);
        Check(weight.GetComponent<FixedJoint>() == null, "broken joint remains");
        Step(20);
        Check(weight.position.y < 2.7f, "broken joint still holds");
        UnityEngine.Object.DestroyImmediate(weight.gameObject);
        UnityEngine.Object.DestroyImmediate(top.gameObject);
    }

    static void Springs() {
        var bob = Body("bob", new Vector3(300, -1, 0));
        var spring = bob.gameObject.AddComponent<SpringJoint>();
        spring.autoConfigureConnectedAnchor = false;
        spring.anchor = Vector3.zero;
        spring.connectedAnchor = new Vector3(300, 0, 0);
        spring.maxDistance = 1;
        spring.spring = 100;
        spring.damper = 10;
        Step(500);
        Near(bob.position.y, -1 - 9.81f / 100, 0.02f, "spring length");
        UnityEngine.Object.DestroyImmediate(bob.gameObject);
    }

    static void Configurable() {
        var slider = Body("slider", new Vector3(400, 0, 0));
        slider.useGravity = false;
        var joint = slider.gameObject.AddComponent<ConfigurableJoint>();
        joint.anchor = Vector3.zero;
        joint.xMotion = ConfigurableJointMotion.Limited;
        joint.yMotion = joint.zMotion = ConfigurableJointMotion.Locked;
        joint.angularXMotion = joint.angularYMotion = joint.angularZMotion = ConfigurableJointMotion.Locked;
        joint.linearLimit = new SoftJointLimit { limit = 2 };
        Step(1);
        slider.velocity = new Vector3(5, 5, 0);
        Step(100);
        Near(slider.position.x, 402, 0.05f, "linear limit");
        Near(slider.position.y, 0, 0.02f, "locked axis");
        joint.xDrive = new JointDrive { positionSpring = 200, positionDamper = 30, maximumForce = float.MaxValue };
        Step(300);
        Near(slider.position.x, 400, 0.02f, "drive home");
        Check(joint.xMotion == ConfigurableJointMotion.Limited && joint.linearLimit.limit == 2, "stored values");
        UnityEngine.Object.DestroyImmediate(slider.gameObject);
    }

    static void Ragdoll() {
        var chest = Body("chest", new Vector3(500, 5, 0));
        chest.isKinematic = true;
        var head = Body("head", new Vector3(500, 7, 0));
        var neck = head.gameObject.AddComponent<CharacterJoint>();
        neck.connectedBody = chest;
        neck.anchor = new Vector3(0, -1, 0);
        neck.axis = Vector3.right;
        neck.swingAxis = Vector3.forward;
        neck.lowTwistLimit = new SoftJointLimit { limit = -20 };
        neck.highTwistLimit = new SoftJointLimit { limit = 20 };
        neck.swing1Limit = new SoftJointLimit { limit = 30 };
        neck.swing2Limit = new SoftJointLimit { limit = 30 };
        head.AddForce(new Vector3(0, 0, 3), ForceMode.VelocityChange);
        Step(200);
        float tilt = Vector3.Angle(head.transform.up, Vector3.up);
        Near(tilt, 20, 3, "head tilt");
        Check((head.transform.TransformPoint(neck.anchor) - new Vector3(500, 6, 0)).magnitude < 0.05f, "neck came off");
        UnityEngine.Object.DestroyImmediate(head.gameObject);
        UnityEngine.Object.DestroyImmediate(chest.gameObject);
    }

#if R2020_1
    static void Articulation() {
        var root = new GameObject("base", typeof(BoxCollider)).AddComponent<ArticulationBody>();
        root.transform.position = new Vector3(600, 0, 0);
        root.immovable = true;
        var arm = new GameObject("arm", typeof(BoxCollider));
        arm.transform.SetParent(root.transform, false);
        arm.transform.localPosition = new Vector3(2, 0, 0);
        var link = arm.AddComponent<ArticulationBody>();
        link.jointType = ArticulationJointType.RevoluteJoint;
        link.useGravity = false;
        link.anchorPosition = new Vector3(-1, 0, 0);
        link.anchorRotation = Quaternion.Euler(0, 0, 90);
        var drive = link.xDrive;
        drive.stiffness = 1000; drive.damping = 200; drive.forceLimit = float.MaxValue; drive.target = 30;
        link.xDrive = drive;
        Check(root.isRoot && !link.isRoot && link.dofCount == 1 && root.dofCount == 0, "articulation shape");
        Step(300);
        Near(link.jointPosition[0] * Mathf.Rad2Deg, 30, 1, "articulation drive");
        Near(Quaternion.Angle(arm.transform.localRotation, Quaternion.identity), 30, 1, "arm turned");
        Check((arm.transform.TransformPoint(link.anchorPosition) - new Vector3(601, 0, 0)).magnitude < 0.03f, "arm came off");
        Check((root.transform.position - new Vector3(600, 0, 0)).magnitude < 1e-3f, "immovable root moved");
#if R2020_2
        var positions = new List<float>();
        Check(root.GetJointPositions(positions) == 1 && positions.Count == 1, "joint positions");
#endif
        link.jointPosition = new ArticulationReducedSpace(0.2f);
        Near(link.jointPosition[0], 0.2f, 0.01f, "set joint position");
        Check(arm.GetComponent<Collider>().attachedRigidbody == null, "articulation as rigidbody");
        Check(arm.GetComponent<Collider>().attachedArticulationBody == link, "attached articulation");
        UnityEngine.Object.DestroyImmediate(root.gameObject);
    }
#endif

    public static int Run() {
        Physics.autoSimulation = false;
        Hinge();
        FixedAndBreak();
        Springs();
        Configurable();
        Ragdoll();
#if R2020_1
        Articulation();
#endif
        return 1;
    }
}
