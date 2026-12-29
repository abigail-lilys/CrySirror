// SPDX-License-Identifier: MPL-2.0
//! CMAP supplies points on the ground plane. EGLD1's e3dSelectPlaceOnMap
//! orbits between midpoints of the unmasked points and looks at the selection.
use super::{controls::POINTS, scenario::Scene};
use anyhow::Result;
use crysirror_scene::{
    animation::ScalarTween,
    projected_mesh::{MeshFrame, Part, Vertex},
};
use glam::{Mat4, Vec3};

pub(super) const VIEWPORT: [i32; 4] = [0, 64, 640, 352];
// The plate's bottom pointer (73, 63) identifies the selected point.
pub(super) const PLATE: [i32; 4] = [319 - 73, 64 + 175 - 63, 147, 64];

#[derive(Clone, Copy)]
struct Camera {
    eye: Vec3,
    target: Vec3,
}

impl Camera {
    fn new(scene: &Scene, orbit: usize, zoom: u8) -> Self {
        let point = |i: usize| POINTS[scene.options[i].0 as usize - 1];
        let [x, z] = point(scene.cursor);
        let [ax, az] = point(orbit);
        let [bx, bz] = point((orbit + 1) % scene.options.len());
        Self {
            target: Vec3::new(x as f32, 0., z as f32),
            eye: Vec3::new(
                ((ax + bx) / 2) as f32,
                -352. * (1 << zoom) as f32 / 16.,
                ((az + bz) / 2) as f32,
            ),
        }
    }

    fn projection(self) -> Mat4 {
        let direction = self.target - self.eye;
        let up = if direction.x == 0. && direction.z == 0. {
            Vec3::NEG_Z
        } else {
            Vec3::Y
        };
        let view = Mat4::look_at_lh(self.eye, self.target, up);
        // EGLD1 uses a focal length of 352 and an inclusive RECT midpoint.
        let mut projection = Mat4::perspective_lh(2. * 0.5f32.atan(), 640. / 352., 0.1, 8192.);
        projection.y_axis.y *= -1.;
        projection.z_axis.x = -2. / 640.;
        projection.z_axis.y = 2. / 352.;
        projection * view
    }
}

struct Travel {
    from: Camera,
    time: ScalarTween,
    confirm: bool,
    hide_plate: bool,
}

pub(super) struct View {
    orbit: usize,
    pointer: [i32; 2],
    camera: Camera,
    travel: Option<Travel>,
}

impl View {
    pub fn new(scene: &Scene, zoom: u8, pointer: [i32; 2]) -> Self {
        let n = scene.options.len();
        let orbit = (scene.cursor + 2 * n - 2) % n;
        Self {
            orbit,
            pointer,
            camera: Camera::new(scene, orbit, zoom),
            travel: None,
        }
    }

    // EGLD1 emits keypad directions after 32 pixels of mouse travel.
    // Rebase each axis here instead of warping the user's system cursor.
    pub fn pointer_step(&mut self, point: [i32; 2]) -> [i32; 2] {
        let mut delta = [0; 2];
        for i in 0..2 {
            let distance = point[i].saturating_sub(self.pointer[i]);
            if distance.unsigned_abs() > 32 {
                delta[i] = distance.signum();
                self.pointer[i] = point[i];
            }
        }
        [delta[0], -delta[1]]
    }

    pub fn navigate(
        &mut self,
        scene: &mut Scene,
        zoom: &mut u8,
        dx: i32,
        dy: i32,
        now: u64,
    ) -> Result<()> {
        let level = i32::from(*zoom) + dy;
        if !(0..=6).contains(&level) {
            return Ok(());
        }
        let n = scene.options.len() as i32;
        scene.cursor = (scene.cursor as i32 + dx).rem_euclid(n) as usize;
        self.orbit = (self.orbit as i32
            + match dx {
                -1 => 1,
                1 => -2,
                _ => 0,
            })
        .rem_euclid(n) as usize;
        *zoom = level as u8;
        self.travel = Some(Travel {
            from: self.camera,
            time: ScalarTween::new(0., 1., now, 1000, Default::default())?,
            confirm: false,
            hide_plate: dx != 0,
        });
        self.camera = Camera::new(scene, self.orbit, *zoom);
        Ok(())
    }

    pub fn confirm(&mut self, now: u64) -> Result<()> {
        self.travel = Some(Travel {
            from: self.camera,
            time: ScalarTween::new(0., 1., now, 1000, Default::default())?,
            confirm: true,
            hide_plate: true,
        });
        self.camera.eye = self.camera.target.lerp(self.camera.eye, 0.1);
        Ok(())
    }

    pub fn moving(&self) -> bool {
        self.travel.is_some()
    }

    pub fn finish(&mut self, now: u64) -> bool {
        if self.travel.as_ref().is_some_and(|t| t.time.complete(now)) {
            return self.travel.take().unwrap().confirm;
        }
        false
    }

    pub fn show_plate(&self) -> bool {
        !self.travel.as_ref().is_some_and(|t| t.hide_plate)
    }

    pub fn frame(&self, asset: &str, now: u64) -> Result<(MeshFrame, u8)> {
        let mut camera = self.camera;
        let mut fade = 0;
        if let Some(travel) = &self.travel {
            let t = travel.time.sample(now);
            camera.eye = travel.from.eye.lerp(camera.eye, t);
            camera.target = travel.from.target.lerp(camera.target, t);
            if travel.confirm {
                fade = (t * 256.) as u8;
            }
        }
        let vertices = [[0., 0.], [1., 0.], [1., 1.], [0., 1.]]
            .into_iter()
            .map(|[u, v]| Vertex {
                position: [u * 1599., 0., v * 1599., 1.],
                uv: [u, v],
                color: [1.; 4],
                varyings: vec![],
            })
            .collect();
        let ground = MeshFrame {
            size: [640., 352.],
            parts: vec![Part {
                vertices,
                indices: vec![0, 1, 2, 0, 2, 3],
                texture: Some(asset.to_owned()),
                blend: None,
                add: [0.; 3],
                linear: true,
                program: None,
                depth_test: false,
                depth_write: false,
            }],
        };
        Ok((
            ground.project_homogeneous(camera.projection(), false)?,
            fade,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn map_camera_tracks_masked_destinations_and_wraps() -> Result<()> {
        let mut s = Scene::default();
        s.options = [1, 3, 8, 9, 10, 14].map(|id| (id, String::new())).into();
        let mut zoom = 3;
        let mut v = View::new(&s, zoom, [320, 240]);
        assert_eq!(v.pointer_step([352, 208]), [0, 0]);
        assert_eq!(v.pointer_step([353, 207]), [1, 1]);
        assert_eq!(v.pointer_step([353, 207]), [0, 0]);
        assert_eq!(v.pointer_step([320, 240]), [-1, -1]);
        assert_eq!(v.camera.eye, Vec3::new(391., -176., 694.));
        for cursor in 0..s.options.len() {
            assert_eq!(s.cursor, cursor);
            let p = v.camera.projection().project_point3(v.camera.target);
            assert!(((p.x + 1.) * 320. - 319.).abs() < 0.01);
            assert!(((1. - p.y) * 176. - 175.).abs() < 0.01);
            v.navigate(&mut s, &mut zoom, 1, 0, 100)?;
            assert!(!v.show_plate());
            for time in [100, 600, 1100] {
                let (f, fade) = v.frame("map.bmp", time)?;
                assert_eq!(fade, 0);
                assert!(!f.parts.is_empty());
                f.validate()?;
                for point in &f.parts[0].vertices {
                    let [x, y, _, w] = point.position;
                    assert!(
                        (-0.01..=640.01).contains(&x) && (-0.01..=352.01).contains(&y) && w > 0.
                    );
                }
            }
            assert!(!v.finish(1100));
            assert!(v.show_plate());
        }
        assert_eq!(s.cursor, 0);
        v.navigate(&mut s, &mut zoom, 0, 1, 1200)?;
        assert_eq!((zoom, s.cursor), (4, 0));
        assert!(v.show_plate());
        assert!(!v.finish(2200));
        v.confirm(2300)?;
        assert_eq!(v.frame("map.bmp", 2800)?.1, 128);
        assert!(!v.finish(3299));
        assert!(v.finish(3300));
        Ok(())
    }

    #[test]
    fn one_visible_location_has_a_finite_camera() -> Result<()> {
        let mut s = Scene::default();
        s.options.push((10, String::new()));
        for level in 0..=6 {
            let (frame, _) = View::new(&s, level, [320, 240]).frame("map.bmp", 0)?;
            assert!(!frame.parts.is_empty());
            frame.validate()?;
        }
        Ok(())
    }
}
