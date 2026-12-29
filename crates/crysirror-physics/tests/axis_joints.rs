use crysirror_physics::*;
use glam::{Quat, Vec3};
use std::f32::consts::{FRAC_PI_2, FRAC_PI_4};

const DT: f32 = 1. / 60.;
const FREE: AxisMotion = AxisMotion::Free;
const LOCKED: AxisMotion = AxisMotion::Locked;

fn pair(offset: Vec3, gravity: bool) -> (PhysicsWorld, BodyHandle, BodyHandle) {
    let mut w = PhysicsWorld::new(1, WorldConfig::default()).unwrap();
    let key = |id| BodyKey { id, generation: 1 };
    let anchor = w.upsert(key(1), &BodyDesc { mass: Some(1.), ..Default::default() }, &[]).unwrap();
    let ball = ColliderDesc { shape: Shape::Ball { radius: 0.5 }, ..Default::default() };
    let desc = BodyDesc {
        kind: BodyKind::Dynamic, pose: Pose::at(offset), mass: Some(2.), can_sleep: false,
        gravity_scale: gravity as u8 as f32, ..Default::default()
    };
    let body = w.upsert(key(2), &desc, &[ball]).unwrap();
    (w, body, anchor)
}
fn run(w: &mut PhysicsWorld, n: usize) {
    for _ in 0..n {
        w.step_fixed(DT).unwrap();
    }
}
fn drive(target_position: f32, target_velocity: f32, stiffness: f32, damping: f32) -> Option<AxisDrive> {
    Some(AxisDrive { motor: Motor { target_position, target_velocity, stiffness, damping, max_force: f32::MAX }, acceleration: false })
}

#[test]
fn a_locked_joint_carries_the_weight_of_its_body() {
    let (mut w, body, anchor) = pair(Vec3::ZERO, true);
    let j = w.create_axis_joint(body, anchor, &AxisJoint::default()).unwrap();
    run(&mut w, 120);
    assert!(w.state(body).unwrap().pose.translation.length() < 0.01);
    let (force, _) = w.joint_reaction(j).unwrap();
    assert!((force - Vec3::Y * 2. * 9.81).length() < 0.3, "{force}");
}

#[test]
fn a_sprung_distance_settles_where_the_spring_balances_gravity() {
    let (mut w, body, anchor) = pair(Vec3::NEG_Y, true);
    let limit = AxisMotion::Limited { range: [0., 1.], spring: Some([100., 10.]) };
    let desc = AxisJoint { motion: [limit, limit, limit, FREE, FREE, FREE], radial: true, ..Default::default() };
    let j = w.create_axis_joint(body, anchor, &desc).unwrap();
    run(&mut w, 900);
    let y = w.state(body).unwrap().pose.translation.y;
    assert!((y + 1. + 2. * 9.81 / 100.).abs() < 0.02, "{y}");
    let (force, _) = w.joint_reaction(j).unwrap();
    assert!((force - Vec3::Y * 2. * 9.81).length() < 0.5, "{force}");
}

#[test]
fn a_rigid_distance_only_holds_the_body_back() {
    let (mut w, body, anchor) = pair(Vec3::ZERO, true);
    let limit = AxisMotion::Limited { range: [0., 1.], spring: None };
    let desc = AxisJoint { motion: [limit, limit, limit, FREE, FREE, FREE], radial: true, ..Default::default() };
    w.create_axis_joint(body, anchor, &desc).unwrap();
    run(&mut w, 10);
    assert!(w.state(body).unwrap().linear_velocity.y < -1.);
    run(&mut w, 300);
    assert!((w.state(body).unwrap().pose.translation.y + 1.).abs() < 0.03);
}

#[test]
fn a_hinge_limit_and_its_motor_agree_on_the_sign() {
    let (mut w, body, anchor) = pair(Vec3::ZERO, false);
    let limit = AxisMotion::Limited { range: [-FRAC_PI_4, FRAC_PI_2], spring: None };
    let mut desc = AxisJoint { motion: [LOCKED, LOCKED, LOCKED, limit, LOCKED, LOCKED], ..Default::default() };
    desc.drives[3] = drive(0., 2., 0., 50.);
    let j = w.create_axis_joint(anchor, body, &desc).unwrap();
    run(&mut w, 30);
    let state = w.axis_joint_state(j).unwrap();
    assert!((state.velocity[3] - 2.).abs() < 0.1 && state.position[3] > 0.8, "{state:?}");
    run(&mut w, 120);
    let turned = w.state(body).unwrap().pose.rotation;
    assert!(turned.angle_between(Quat::from_rotation_x(FRAC_PI_2)) < 0.05, "{turned}");
    desc.drives[3] = drive(0., -2., 0., 50.);
    w.update_axis_joint(j, &desc).unwrap();
    run(&mut w, 180);
    assert!((w.axis_joint_state(j).unwrap().position[3] + FRAC_PI_4).abs() < 0.05);
}

#[test]
fn a_position_drive_reaches_its_target_and_removal_frees_the_body() {
    let (mut w, body, anchor) = pair(Vec3::ZERO, false);
    let mut desc = AxisJoint { motion: [FREE, LOCKED, LOCKED, LOCKED, LOCKED, LOCKED], ..Default::default() };
    desc.drives[0] = drive(1.5, 0., 200., 40.);
    let j = w.create_axis_joint(anchor, body, &desc).unwrap();
    run(&mut w, 300);
    assert!((w.state(body).unwrap().pose.translation - Vec3::X * 1.5).length() < 0.02);
    w.remove_joint(j).unwrap();
    assert!(w.axis_joint_state(j).is_err());
    w.remove(BodyKey { id: 1, generation: 1 }).unwrap();
    run(&mut w, 2);
}

#[test]
fn a_sprung_axis_limit_gives_way() {
    let (mut w, body, anchor) = pair(Vec3::ZERO, true);
    let mut desc = AxisJoint::default();
    desc.motion[1] = AxisMotion::Limited { range: [-0.5, 0.5], spring: Some([100., 10.]) };
    w.create_axis_joint(anchor, body, &desc).unwrap();
    run(&mut w, 900);
    let y = w.state(body).unwrap().pose.translation.y;
    assert!((y + 0.5 + 2. * 9.81 / 100.).abs() < 0.02, "{y}");
}
