// SPDX-License-Identifier: MPL-2.0
using System;
using System.Collections;
using System.Collections.Generic;
using UnityEngine;

public class Recorder : MonoBehaviour {
    public List<string> log = new List<string>();
    public Collision collision;
    public Collision2D collision2D;
    public Collider other;
    public Collider2D other2D;
    public ControllerColliderHit hit;
    public Vector3 normal, relative;
    public Vector2 normal2D;
    public int contacts;

    void OnCollisionEnter(Collision c) {
        log.Add("enter"); collision = c; contacts = c.contacts.Length;
        normal = c.contacts[0].normal; relative = c.relativeVelocity;
    }
    void OnCollisionStay() { log.Add("stay"); }
    void OnCollisionExit(Collision c) { log.Add("exit"); }
    void OnTriggerEnter(Collider c) { log.Add("tenter"); other = c; }
    void OnTriggerStay(Collider c) { log.Add("tstay"); }
    void OnTriggerExit(Collider c) { log.Add("texit"); }
    void OnControllerColliderHit(ControllerColliderHit h) { log.Add("hit"); hit = h; }
    void OnCollisionEnter2D(Collision2D c) {
        log.Add("enter2"); collision2D = c; contacts = c.contacts.Length; normal2D = c.contacts[0].normal;
    }
    void OnCollisionExit2D(Collision2D c) { log.Add("exit2"); }
    void OnTriggerEnter2D(Collider2D c) { log.Add("tenter2"); other2D = c; }
    void OnTriggerStay2D(Collider2D c) { log.Add("tstay2"); }
    void OnTriggerExit2D(Collider2D c) { log.Add("texit2"); }
    public int Count(string what) { return log.FindAll(x => x == what).Count; }
}

public static class Probe {
    static void Check(bool ok, string what) {
        if (!ok) throw new Exception(what);
    }

    static Recorder Make(string name, Vector3 at, params Type[] types) {
        var go = new GameObject(name, types);
        go.transform.position = at;
        return go.AddComponent<Recorder>();
    }

    static void Step(int n) { for (int i = 0; i < n; i++) Physics.Simulate(0.02f); }
    static void Step2D(int n) { for (int i = 0; i < n; i++) Physics2D.Simulate(0.02f); }

    static void Solid() {
        var floor = Make("floor", new Vector3(0, -0.5f, 0), typeof(BoxCollider));
        floor.GetComponent<BoxCollider>().size = new Vector3(20, 1, 20);
        // The collider sits on a child; the rigidbody's object is told.
        var ball = Make("ball", new Vector3(0, 1, 0), typeof(Rigidbody));
        var shape = new GameObject("shape", typeof(SphereCollider));
        shape.transform.SetParent(ball.transform, false);
        var child = shape.AddComponent<Recorder>();
        Step(60);
        Check(ball.Count("enter") == 1 && floor.Count("enter") == 1, "enter " + ball.Count("enter") + "/" + floor.Count("enter"));
        Check(child.log.Count == 0, "collisions reach the rigidbody's object only");
        Check(ball.Count("stay") > 5, "stay");
        Check(ball.contacts == 1 && ball.normal.y > 0.9f && floor.normal.y < -0.9f, "normal " + ball.normal + floor.normal);
        Check(ball.relative.y > 1 && floor.relative.y < -1, "relative velocity " + ball.relative);
        Check(ball.collision.gameObject == floor.gameObject, "collision object");
        Check(floor.collision.rigidbody == ball.GetComponent<Rigidbody>(), "collision body");
        Check(floor.collision.collider == shape.GetComponent<Collider>(), "collision collider");
        ball.transform.position = new Vector3(0, 9, 0);
        Step(2);
        Check(ball.Count("exit") == 1 && floor.Count("exit") == 1, "exit");
        UnityEngine.Object.DestroyImmediate(ball.gameObject);
        UnityEngine.Object.DestroyImmediate(floor.gameObject);
    }

    static void Trigger() {
        var zone = Make("zone", Vector3.zero, typeof(BoxCollider));
        zone.GetComponent<BoxCollider>().isTrigger = true;
        // Disabled behaviours still receive physics events.
        zone.enabled = false;
        var mover = Make("mover", new Vector3(3, 0, 0), typeof(BoxCollider), typeof(Rigidbody));
        mover.GetComponent<Rigidbody>().isKinematic = true;
        Step(1);
        Check(zone.log.Count == 0, "early trigger");
        mover.transform.position = new Vector3(0.5f, 0, 0);
        Step(3);
        Check(zone.Count("tenter") == 1 && mover.Count("tenter") == 1, "trigger enter " + zone.Count("tenter"));
        Check(zone.other == mover.GetComponent<Collider>() && mover.other == zone.GetComponent<Collider>(), "trigger collider");
        Check(zone.Count("tstay") >= 2, "trigger stay");
        mover.transform.position = new Vector3(3, 0, 0);
        Step(1);
        Check(zone.Count("texit") == 1 && mover.Count("texit") == 1, "trigger exit");
        UnityEngine.Object.DestroyImmediate(mover.gameObject);

        // A character controller enters triggers without a rigidbody.
        var walker = Make("walker", new Vector3(4, 0, 0), typeof(CharacterController));
        var wall = Make("wall", new Vector3(8, 0, 0), typeof(BoxCollider));
        var controller = walker.GetComponent<CharacterController>();
        controller.Move(new Vector3(10, 0, 0));
        Check(walker.Count("hit") >= 1, "controller hit");
        Check(walker.hit.collider == wall.GetComponent<Collider>() && walker.hit.controller == controller, "hit collider");
        Check(walker.hit.normal.x < -0.9f && walker.hit.moveDirection.x > 0.9f, "hit normal " + walker.hit.normal);
        walker.transform.position = Vector3.zero;
        Step(1);
        Check(walker.Count("tenter") == 1, "controller trigger");
        foreach (var r in new[] { zone, walker, wall }) UnityEngine.Object.DestroyImmediate(r.gameObject);
        Step(1);
    }

    static void Planar() {
        var floor = Make("floor2", new Vector3(0, -0.5f, 0), typeof(BoxCollider2D));
        floor.GetComponent<BoxCollider2D>().size = new Vector2(20, 1);
        var ball = Make("ball2", new Vector3(0, 1, 0), typeof(CircleCollider2D), typeof(Rigidbody2D));
        var zone = Make("zone2", new Vector3(0, 0.5f, 0), typeof(BoxCollider2D));
        zone.GetComponent<BoxCollider2D>().isTrigger = true;
        zone.GetComponent<BoxCollider2D>().size = new Vector2(1, 0.2f);
        Step2D(60);
        Check(ball.Count("enter2") == 1 && floor.Count("enter2") == 1, "2D enter " + ball.Count("enter2"));
        Check(ball.contacts == 1 && ball.normal2D.y > 0.9f && floor.normal2D.y < -0.9f, "2D normal " + ball.normal2D + ball.contacts);
        Check(ball.collision2D.collider == floor.GetComponent<Collider2D>(), "2D collider");
        Check(ball.collision2D.otherCollider == ball.GetComponent<Collider2D>(), "2D other collider");
        Check(floor.collision2D.rigidbody == ball.GetComponent<Rigidbody2D>(), "2D body");
        Check(ball.collision2D.relativeVelocity.y > 1, "2D relative velocity");
        Check(zone.Count("tenter2") == 1 && zone.other2D == ball.GetComponent<Collider2D>(), "2D trigger");
        ball.transform.position = new Vector3(0, 9, 0);
        Step2D(2);
        Check(ball.Count("exit2") == 1 && zone.Count("texit2") == 1, "2D exit");
        UnityEngine.Object.DestroyImmediate(ball.gameObject);
        UnityEngine.Object.DestroyImmediate(floor.gameObject);
        UnityEngine.Object.DestroyImmediate(zone.gameObject);
    }

#if R2021_2
    static void Shapes() {
        var go = new GameObject("shapes", typeof(BoxCollider2D), typeof(CustomCollider2D));
        go.transform.position = new Vector3(5, 0, 0);
        var group = new PhysicsShapeGroup2D();
        Check(go.GetComponent<BoxCollider2D>().GetShapes(group) == 1, "box shapes");
        Check(group.GetShape(0).shapeType == PhysicsShapeType2D.Polygon && group.vertexCount == 4, "box polygon");
        group.Clear();
        group.AddCircle(new Vector2(0, 3), 0.5f);
        group.AddBox(new Vector2(0, -3), new Vector2(1, 1));
        var custom = go.GetComponent<CustomCollider2D>();
        custom.SetCustomShapes(group);
        Check(custom.customShapeCount == 2 && custom.customVertexCount == 5, "custom counts");
        Check(Physics2D.OverlapPoint(new Vector2(5, 3.2f)) == custom, "custom circle");
        Check(Physics2D.OverlapPoint(new Vector2(5.3f, -3.3f)) == custom, "custom box");
        custom.ClearCustomShapes(0, 1);
        Check(custom.customShapeCount == 1 && Physics2D.OverlapPoint(new Vector2(5, 3)) == null, "custom clear");
        var read = new PhysicsShapeGroup2D();
        Check(custom.GetCustomShapes(read) == 1 && read.vertexCount == 4, "custom read");
        UnityEngine.Object.DestroyImmediate(go);
    }
#endif

    public static int Run() {
#if R2022_2
        Physics.simulationMode = SimulationMode.Script;
#else
        Physics.autoSimulation = false;
#endif
        Solid();
        Trigger();
        Planar();
#if R2021_2
        Shapes();
#endif
        return 1;
    }
}
